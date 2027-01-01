// SPDX-License-Identifier: GPL-2.0-only
/*
 * AWDL radio policy, ported from ForbiddenItlwm 0.6.0 (retropineaple,
 * GPL-2.0): include/AWDLBlockAck.hpp, include/AWDLProbePolicy.hpp,
 * include/AWDLChannels.hpp and the awdlCoex* helpers in ItlIwx.cpp. The logic
 * and constants are upstream's; the names are shortened and the macOS state
 * around them is replaced by plain structs.
 */
#pragma once
#include "airtime.h"
#include "awdl_policy.h"
#include <chrono>
#include <map>
#include <array>

namespace awdl {

/* MediaTek-specific AWDL extensions layered cleanly on top of iwxradio's
 * canonical awdl_policy.h so stashared (wifi_sta.cpp) and radio_mt_main.cpp
 * share one definition of namespace awdl without ODR conflicts. */

/* Peers with <= 5 slots on our channel (Home-screen Idle = 5, Infra Priority = 2)
 * doze after the first ~4.5 ms of each 16 TU AW unless data arrived recently
 * (ported from iwxradio/src/awdl_schedule.h SendGate::Doze). */
constexpr unsigned kPeerDozeMaxEntries = 5;

struct SyncAnchor {
  using Clock = std::chrono::steady_clock;
  Clock::time_point sampled{};
  std::chrono::microseconds remaining{};
  std::chrono::microseconds eaw_period{64 * 1024};
  unsigned slot = 0;

  bool parse_tlv4(const uint8_t *frame, size_t length, Clock::time_point now) {
    if (!frame || length < 40) return false;
    for (size_t i = 40; i + 3 <= length;) {
      const size_t size = size_t(frame[i + 1]) | size_t(frame[i + 2]) << 8;
      if (i + 3 + size > length) break;
      if (frame[i] == 4 && size >= 31) {
        const auto *value = frame + i + 3;
        const unsigned down_tu = value[1] | (unsigned(value[2]) << 8);
        unsigned aw_period_tu = value[5] | (unsigned(value[6]) << 8);
        if (aw_period_tu == 0) aw_period_tu = 16;
        const unsigned presence = value[27] ? value[27] : 4u;
        const unsigned eaw_tu = aw_period_tu * presence;
        const unsigned counter = value[29] | (unsigned(value[30]) << 8);
        if (aw_period_tu >= 8 && aw_period_tu <= 64 && presence >= 1 && presence <= 8 &&
            down_tu <= eaw_tu + 2) {
          sampled = now;
          eaw_period = std::chrono::microseconds(uint64_t(eaw_tu) * 1024);
          remaining = std::chrono::microseconds(
              uint64_t(down_tu <= eaw_tu ? down_tu : eaw_tu) * 1024);
          slot = (counter / presence) % 16;
          return true;
        }
        break;
      }
      i += 3 + size;
    }
    return false;
  }
};

/* OWL's synchronization (TLV 4, in PSF/MIF) and channel-sequence (TLV 18, in
 * MIF) TLVs often arrive in separate frames: merge them per peer so every PSF
 * keeps the EAW phase fresh while the latest MIF sequence stays active. */
struct PeerTxWindow {
  using Clock = std::chrono::steady_clock;
  Clock::time_point sampled{};
  Clock::time_point seq_updated{};
  Clock::time_point last_data_rx{};
  std::chrono::microseconds remaining{};
  std::chrono::microseconds eaw_period{64 * 1024};
  uint8_t channels[16]{};
  unsigned slot = 0;
  bool has_seq = false;

  bool valid(Clock::time_point now) const {
    const auto period = eaw_period.count() > 0 ? eaw_period : std::chrono::microseconds(64 * 1024);
    return has_seq && sampled != Clock::time_point{} && now >= sampled &&
           now - sampled < 3 * 16 * period;
  }

  unsigned present_entries(unsigned channel) const {
    if (!has_seq) return 0;
    unsigned count = 0;
    for (uint8_t c : channels)
      if (c == channel) ++count;
    return count;
  }

  bool has_channel(unsigned channel) const { return present_entries(channel) > 0; }

  void note_data_rx(Clock::time_point now, bool power_save) {
    last_data_rx = power_save ? Clock::time_point{} : now;
  }

  bool is_dozing(Clock::time_point now, unsigned channel) const {
    const uint64_t idle = last_data_rx == Clock::time_point{} || now < last_data_rx
        ? UINT64_MAX : static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::microseconds>(now - last_data_rx).count());
    return nd_asleep(present_entries(channel), idle);
  }

  void inherit_sync(const SyncAnchor &anchor) {
    if (anchor.sampled != Clock::time_point{} &&
        (sampled == Clock::time_point{} || anchor.sampled > sampled)) {
      sampled = anchor.sampled;
      remaining = anchor.remaining;
      eaw_period = anchor.eaw_period;
      slot = anchor.slot;
    }
  }

  bool can_send(Clock::time_point now, unsigned channel, bool respect_doze = false) const {
    const auto period = eaw_period.count() > 0 ? eaw_period : std::chrono::microseconds(64 * 1024);
    if (!valid(now)) return false;
    const auto elapsed = now - sampled + (period - remaining);
    const auto position = elapsed % period;
    const auto index = static_cast<unsigned>((slot + elapsed / period) % 16);
    if (channels[index] != channel) return false;
    const bool prev_same = channels[(index + 15) % 16] == channel;
    const bool next_same = channels[(index + 1) % 16] == channel;
    const bool dozing = respect_doze && is_dozing(now, channel);
    const auto start_guard = dozing ? std::chrono::milliseconds(1) : std::chrono::milliseconds(3);
    constexpr auto end_guard = std::chrono::milliseconds(4);
    if (!prev_same && position < start_guard) return false;
    if (!next_same && period - position < end_guard) return false;
    if (dozing) {
      const auto aw_period = period / 4;
      if (aw_period.count() > 0 && (position % aw_period) >= std::chrono::microseconds(4500))
        return false;
    }
    return true;
  }

  std::chrono::microseconds remaining_open(Clock::time_point now, unsigned channel,
                                           bool respect_doze = false) const {
    const auto period = eaw_period.count() > 0 ? eaw_period : std::chrono::microseconds(64 * 1024);
    if (!can_send(now, channel, respect_doze)) return std::chrono::microseconds(0);
    const auto elapsed = now - sampled + (period - remaining);
    const auto position = elapsed % period;
    const auto index = static_cast<unsigned>((slot + elapsed / period) % 16);
    if (respect_doze && is_dozing(now, channel)) {
      const auto aw_period = period / 4;
      const auto aw_pos = aw_period.count() > 0 ? (position % aw_period) : Clock::duration::zero();
      return aw_pos < std::chrono::microseconds(4500)
                 ? std::chrono::duration_cast<std::chrono::microseconds>(std::chrono::microseconds(4500) - aw_pos)
                 : std::chrono::microseconds(0);
    }
    unsigned run = 1;
    while (run < 16 && channels[(index + run) % 16] == channel) ++run;
    if (run >= 16) return 16 * period;
    constexpr auto end_guard = std::chrono::milliseconds(4);
    const auto total = run * period - position;
    return total > end_guard
               ? std::chrono::duration_cast<std::chrono::microseconds>(total - end_guard)
               : std::chrono::microseconds(0);
  }

  unsigned recommended_inflight(Clock::time_point now, unsigned channel, unsigned max_slots = 32) const {
    if (!valid(now) || !has_channel(channel)) return max_slots;
    const auto rem = remaining_open(now, channel, false);
    return nd_air_budget(rem.count() > 0 ? static_cast<uint64_t>(rem.count()) : 0, max_slots);
  }

  bool note_frame(const uint8_t *frame, size_t length, Clock::time_point now) {
    if (!frame || length < 40) return false;
    bool updated = false;
    uint8_t seq[16]{};
    if (peer_sequence(frame, length, seq)) {
      std::memcpy(channels, seq, 16);
      has_seq = true;
      seq_updated = now;
      updated = true;
    }
    SyncAnchor anchor;
    if (anchor.parse_tlv4(frame, length, now)) {
      sampled = anchor.sampled;
      remaining = anchor.remaining;
      eaw_period = anchor.eaw_period;
      slot = anchor.slot;
      updated = true;
    }
    return updated && has_seq && sampled != Clock::time_point{};
  }

  static constexpr bool is_non_dfs_5g(uint8_t ch) {
    if (ch >= 36 && ch <= 48) return (ch - 36) % 4 == 0;
    if (ch >= 149 && ch <= 165) return (ch - 149) % 4 == 0;
    return false;
  }

  uint8_t secondary_5g_channel(uint8_t primary_ch, uint8_t away_mask[16]) const {
    std::memset(away_mask, 0, 16);
    if (!has_seq) return 0;
    unsigned primary_n = 0;
    uint8_t best_ch = 0;
    unsigned best_n = 0;
    unsigned counts[256] = {};
    for (uint8_t c : channels) {
      if (c == primary_ch) {
        ++primary_n;
      } else if (is_non_dfs_5g(c)) {
        if (++counts[c] > best_n) {
          best_n = counts[c];
          best_ch = c;
        }
      }
    }
    if (primary_n < 2 || best_n < 3 || !best_ch) return 0;
    for (unsigned k = 0; k < 16; ++k) away_mask[k] = (channels[k] == best_ch) ? 1u : 0u;
    return best_ch;
  }

  uint8_t desired_channel_at(Clock::time_point now, uint8_t primary_ch, uint8_t alt_ch,
                             std::chrono::microseconds lead = std::chrono::milliseconds(3)) const {
    if (!alt_ch || !valid(now)) return primary_ch;
    const auto period = eaw_period.count() > 0 ? eaw_period : std::chrono::microseconds(64 * 1024);
    const auto probe = now + lead;
    const auto elapsed = probe - sampled + (period - remaining);
    const auto index = static_cast<unsigned>((slot + elapsed / period) % 16);
    return channels[index] == alt_ch ? alt_ch : primary_ch;
  }
};

inline bool peer_tx_window(const uint8_t *frame, size_t length,
                           PeerTxWindow::Clock::time_point now, PeerTxWindow &out) {
  PeerTxWindow window = out;
  if (!window.note_frame(frame, length, now)) return false;
  out = window;
  return true;
}

struct TcpSegment {
  uint16_t source = 0;
  uint16_t destination = 0;
  uint8_t flags = 0;
  uint32_t payload_bytes = 0;
  uint32_t sequence = 0;
  uint32_t acknowledgment = 0;
  std::array<uint8_t, 16> src_ip{}, dst_ip{};
};

inline bool tcp_seq_leq(uint32_t a, uint32_t b) { return static_cast<int32_t>(a - b) <= 0; }
inline bool tcp_seq_gt(uint32_t a, uint32_t b) { return static_cast<int32_t>(a - b) > 0; }

inline bool unwrap_rfc1042_awdl(const uint8_t *payload, size_t payload_len, size_t &skip_out, size_t &keep_len_out) {
  constexpr uint8_t rfc1042[] = {0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00};
  constexpr uint8_t snap[] = {0xaa, 0xaa, 0x03, 0x00, 0x17, 0xf2, 0x08, 0x00};
  if (!payload || payload_len < 16u || std::memcmp(payload, rfc1042, sizeof(rfc1042)) != 0) return false;
  const uint16_t inner_len = static_cast<uint16_t>((static_cast<uint16_t>(payload[6]) << 8) | payload[7]);
  if (inner_len < 16u || inner_len >= 0x0600u || 8u + inner_len > payload_len) return false;
  if (std::memcmp(payload + 8, snap, sizeof(snap)) == 0) {
    skip_out = 8u;
    keep_len_out = inner_len;
    return true;
  }
  if (inner_len >= 30u && std::memcmp(payload + 22, snap, sizeof(snap)) == 0) {
    skip_out = 22u;
    keep_len_out = inner_len - 14u;
    return true;
  }
  return false;
}

inline bool parse_awdl_tcp(const uint8_t *frame, size_t length, TcpSegment &out) {
  if (!frame || length < 24) return false;
  const uint16_t fc = static_cast<uint16_t>(frame[0] | (static_cast<uint16_t>(frame[1]) << 8));
  if (((fc >> 2) & 3u) != 2u || (frame[4] & 1u) || (fc & 0x4300u)) return false;
  size_t header = (fc & 0x80u) ? ((fc & 0x8000u) ? 30u : 26u) : 24u;
  if (header >= length) return false;
  size_t skip = 0, wrapped_len = 0;
  if (unwrap_rfc1042_awdl(frame + header, length - header, skip, wrapped_len)) {
    header += skip;
    length = header + wrapped_len;
  }
  constexpr uint8_t snap[] = {0xaa, 0xaa, 3, 0, 0x17, 0xf2, 8, 0};
  if (length < header + 16u + 60u ||
      std::memcmp(frame + header, snap, sizeof(snap)) != 0 ||
      frame[header + 14] != 0x86 || frame[header + 15] != 0xdd) return false;
  const auto *ip = frame + header + 16;
  if ((ip[0] >> 4) != 6 || ip[6] != 6) return false;
  const auto be16 = [](const uint8_t *p) -> uint16_t {
    return static_cast<uint16_t>((static_cast<uint16_t>(p[0]) << 8) | p[1]);
  };
  const auto be32 = [&](const uint8_t *p) -> uint32_t {
    return (static_cast<uint32_t>(be16(p)) << 16) | be16(p + 2);
  };
  const auto *tcp = ip + 40;
  const uint32_t tcp_length = be16(ip + 4);
  const uint32_t tcp_header = static_cast<uint32_t>((tcp[12] >> 4) & 0xfu) * 4u;
  if (tcp_header < 20u || tcp_header > tcp_length || tcp_length > length - header - 56u) return false;
  out = TcpSegment{be16(tcp), be16(tcp + 2), tcp[13], tcp_length - tcp_header,
                   be32(tcp + 4), be32(tcp + 8)};
  std::memcpy(out.src_ip.data(), ip + 8, 16);
  std::memcpy(out.dst_ip.data(), ip + 24, 16);
  return true;
}

/* Tracks cumulative TCP ACKs received from the peer per (local_port, peer_port)
 * flow so already-acknowledged outbound data frames are never retransmitted
 * from MAC software retry queues. */
class TcpAckTracker {
public:
  static uint32_t flow_key(uint16_t local_port, uint16_t peer_port) {
    return (static_cast<uint32_t>(local_port) << 16) | peer_port;
  }

  void clear() { _acked.clear(); }

  bool note_peer_rx(const uint8_t *frame, size_t len) {
    TcpSegment rx;
    if (!parse_awdl_tcp(frame, len, rx)) return false;
    const Key key{rx.src_ip, flow_key(rx.destination, rx.source)};
    if (rx.flags & 0x04u) {
      _acked.erase(key);
      return false;
    }
    if (!(rx.flags & 0x10u)) return false;
    auto it = _acked.find(key);
    if (it == _acked.end() || (rx.flags & 0x02u) != 0) {
      if (it == _acked.end() && _acked.size() >= 256) _acked.erase(_acked.begin());
      _acked[key] = rx.acknowledgment;
      return true;
    }
    if (tcp_seq_gt(rx.acknowledgment, it->second)) {
      it->second = rx.acknowledgment;
      return true;
    }
    return false;
  }

  void note_local_tx(const TcpSegment &tx) {
    const Key key{tx.dst_ip, flow_key(tx.source, tx.destination)};
    if ((tx.flags & 0x04u) != 0 || ((tx.flags & 0x02u) != 0 && (tx.flags & 0x10u) == 0))
      _acked.erase(key);
  }

  bool is_outbound_acked(const uint8_t *frame, size_t len) const {
    TcpSegment tx;
    if (!parse_awdl_tcp(frame, len, tx)) return false;
    const auto it = _acked.find(Key{tx.dst_ip, flow_key(tx.source, tx.destination)});
    return it != _acked.end() && nd_acked(tx.sequence, tx.payload_bytes, tx.flags, it->second);
  }

private:
  using Key = std::pair<std::array<uint8_t, 16>, uint32_t>;
  std::map<Key, uint32_t> _acked;
};

/* MT7925 Connac3 freezes a peer's AC queue when it receives an 802.11 frame
 * with FC.PM=1 (such as Apple's Control BlockAck 0x1094 before a slot hop).
 * Flush promptly even with low inflight (1..15 frames during TCP slow-start or
 * RTO backoff) so a frozen WCID never black-holes retransmissions (#193). */
constexpr uint64_t kWcidStallFlushPmUS = 120000;
constexpr uint64_t kWcidStallFlushHeavyUS = 350000;
constexpr uint64_t kWcidStallFlushLowUS = 500000;
constexpr uint64_t kWcidPmRecentUS = 1000000;

inline uint64_t wcid_stall_flush_threshold_us(size_t wcid_inflight, bool queue_empty,
                                              uint64_t now_us, uint64_t last_peer_pm_us) {
  if (wcid_inflight == 0) return 0;
  if (last_peer_pm_us != 0 && now_us >= last_peer_pm_us &&
      now_us - last_peer_pm_us < kWcidPmRecentUS) {
    return kWcidStallFlushPmUS;
  }
  const bool heavy = !queue_empty || wcid_inflight >= 16u;
  return heavy ? kWcidStallFlushHeavyUS : kWcidStallFlushLowUS;
}

} // namespace awdl
