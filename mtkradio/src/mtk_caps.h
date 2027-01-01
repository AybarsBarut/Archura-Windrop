// SPDX-License-Identifier: GPL-2.0-only
/*
 * Pure Connac2 (MT7922 / MT7920 / MT7921) chip capability predicates and
 * header-only 802.11 QoS / A-MSDU helpers (no Windows dependencies).
 */
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <vector>

namespace mtk {

/* All three Connac2 chips move together as an atomic unit: INFRA BSS + QBSS +
 * RLM + INFRA peer + HW TX BA + 256-token pacing + SPE_IDX=0 + proactive TX
 * ADDBA + TX 2-pack A-MSDU + unicast_q back-pressure break + stale RX BA DELBA. */
inline bool chip_uses_infra_tx_ba(uint32_t chip_id) {
  return chip_id == 0x7922u || chip_id == 0x7920u || chip_id == 0x7961u;
}

/* Connac2 RXD4 split A-MSDU reassembly + RX amsdu=1 under --he80. */
inline bool chip_uses_split_rx_amsdu(uint32_t chip_id) {
  return chip_id == 0x7922u || chip_id == 0x7961u;
}

/* Two-stage silent RX lockup recovery. */
inline bool chip_uses_rx_stall_recovery(uint32_t chip_id) {
  return chip_id == 0x7922u || chip_id == 0x7961u;
}

/* BSS 0 carries its own HE_BASIC TLV (MT7922 / MT7920 not tested with one). */
inline bool chip_uses_he_basic_bss(uint32_t chip_id) {
  return chip_id == 0x7961u;
}

/* Peers are registered with a 64 KiB HT A-MPDU limit (16 KiB on MT7922 / MT7920). */
inline bool chip_uses_64k_ht_ampdu(uint32_t chip_id) {
  return chip_id == 0x7961u;
}

/* TX A-MSDUs past one DMA page, for peers that take 7991-byte MPDUs. */
inline bool chip_uses_long_tx_amsdu(uint32_t chip_id) {
  return chip_id == 0x7961u;
}

/* Preserve the original queue age and accept each explicitly skipped
 * sequence once when it arrives late. Do not change the MT7920 policy. */
inline bool chip_uses_late_rx_delivery(uint32_t chip_id) {
  return chip_id == 0x7961u || chip_id == 0x7922u;
}

/* The radio follows an iPhone between two channels (awdl_follow.h). */
inline bool chip_follows_phone(uint32_t chip_id) {
  return chip_id == 0x7961u;
}

/* Scan-scoped sniffer mode (MT7921 / MT7920 keep permanent sniffer enabled). */
inline bool chip_uses_scan_scoped_sniffer(uint32_t chip_id) {
  return chip_id == 0x7922u;
}

/* Byte offset of the 2-byte QoS Control field in an 802.11 QoS Data header. */
inline size_t qos_ctrl_offset(uint16_t fc) {
  return ((fc & 0x0300u) == 0x0300u) ? 30u : 24u;
}

/* The A-MSDU length every HT peer takes. */
constexpr size_t kPairAmsduBytes = 3839u;

/* Coalesce 2 consecutive unicast Data frames to the same peer into a single
 * 802.11 QoS A-MSDU (<= 3839 B) with TID 0 and A-MSDU Present set. */
inline bool coalesce_tx_amsdu_pair(const uint8_t *f1, size_t l1,
                                   const uint8_t *f2, size_t l2,
                                   uint16_t qos_seq,
                                   std::vector<uint8_t> &out) {
  if (!f1 || !f2 || l1 < 24u || l2 < 24u) return false;
  if ((f1[0] & 0x0cu) != 0x08u || (f2[0] & 0x0cu) != 0x08u) return false;
  if ((f1[4] & 1u) != 0u || (f2[4] & 1u) != 0u) return false;
  if (std::memcmp(f1 + 4, f2 + 4, 6) != 0 || std::memcmp(f1 + 10, f2 + 10, 6) != 0) {
    return false;
  }
  const size_t h1 = ((f1[0] & 0x80u) != 0u) ? 26u : 24u;
  const size_t h2 = ((f2[0] & 0x80u) != 0u) ? 26u : 24u;
  if (l1 <= h1 || l2 <= h2) return false;
  const size_t pay1 = l1 - h1;
  const size_t pay2 = l2 - h2;
  const size_t sub1 = 14u + pay1;
  const size_t pad1 = (4u - (sub1 & 3u)) & 3u;
  const size_t total = 26u + sub1 + pad1 + 14u + pay2;
  if (pay1 < 800u || pay2 < 800u || total > kPairAmsduBytes) return false;

  out.resize(total);
  std::memcpy(out.data(), f1, 24u);
  out[0] = 0x88u; /* QoS Data */
  out[22] = static_cast<uint8_t>((qos_seq << 4) & 0xf0u);
  out[23] = static_cast<uint8_t>((qos_seq >> 4) & 0xffu);
  out[24] = 0x80u; /* TID 0 | A-MSDU Present (bit 7) */
  out[25] = 0x00u;

  uint8_t *dst = out.data() + 26u;
  /* Subframe 1 */
  std::memcpy(dst, f1 + 4, 6);  /* DA */
  std::memcpy(dst + 6, f1 + 10, 6); /* SA */
  dst[12] = static_cast<uint8_t>((pay1 >> 8) & 0xffu);
  dst[13] = static_cast<uint8_t>(pay1 & 0xffu);
  std::memcpy(dst + 14, f1 + h1, pay1);
  dst += sub1;
  for (size_t i = 0; i < pad1; ++i) *dst++ = 0u;

  /* Subframe 2 (no trailing pad) */
  std::memcpy(dst, f2 + 4, 6);  /* DA */
  std::memcpy(dst + 6, f2 + 10, 6); /* SA */
  dst[12] = static_cast<uint8_t>((pay2 >> 8) & 0xffu);
  dst[13] = static_cast<uint8_t>(pay2 & 0xffu);
  std::memcpy(dst + 14, f2 + h2, pay2);
  return true;
}

/* The longest A-MSDU frame sent to a peer that takes 7991-byte MPDUs (no FCS). */
constexpr uint16_t kLongAmsduMpdu = 7991u;
constexpr size_t kLongAmsduBytes = kLongAmsduMpdu - 4u;

/* A link too weak for the rates that carry long A-MSDUs loses many of them: once more than a
 * third are lost, or 16 in a row, the peer gets pairs for a while, which every rate carries. */
class LongAmsduGuard {
public:
  static constexpr unsigned kPerLoss = 2, kLimit = 32;
  static constexpr uint64_t kPauseMs = 5000;

  void note(bool acked, uint64_t now_ms) {
    if (!acked) _score += kPerLoss;
    else if (_score) _score--;
    if (_score < kLimit) return;
    _score = 0;
    _until_ms = now_ms + kPauseMs;
  }
  bool allows(uint64_t now_ms) const { return now_ms >= _until_ms; }

private:
  unsigned _score = 0;
  uint64_t _until_ms = 0;
};

/* Only a Block Ack session carries a long A-MSDU; one whose session ended while it was queued
 * would hold up everything behind it. */
inline bool long_amsdu_stranded(size_t len, bool tx_ba_active) {
  return len > kPairAmsduBytes && !tx_ba_active;
}

/* Add one more Data frame to the A-MSDU coalesce_tx_amsdu_pair() put in `out`, under the
 * same rules, if the whole then stays within `max_len`. */
inline bool append_tx_amsdu(const uint8_t *f, size_t len, size_t max_len,
                            std::vector<uint8_t> &out) {
  if (!f || len < 24u || out.size() < 26u || (f[0] & 0x0cu) != 0x08u) return false;
  if (std::memcmp(f + 4, out.data() + 4, 6) != 0 || std::memcmp(f + 10, out.data() + 10, 6) != 0) {
    return false;
  }
  const size_t h = ((f[0] & 0x80u) != 0u) ? 26u : 24u;
  if (len < h + 800u) return false;
  const size_t pay = len - h;
  const size_t start = out.size() + ((4u - ((out.size() - 26u) & 3u)) & 3u);
  if (start + 14u + pay > max_len) return false;

  out.resize(start + 14u + pay, 0u); /* pads the previous subframe */
  uint8_t *dst = out.data() + start;
  std::memcpy(dst, f + 4, 6);      /* DA */
  std::memcpy(dst + 6, f + 10, 6); /* SA */
  dst[12] = static_cast<uint8_t>((pay >> 8) & 0xffu);
  dst[13] = static_cast<uint8_t>(pay & 0xffu);
  std::memcpy(dst + 14, f + h, pay);
  return true;
}

/* The largest MPDU a peer says it receives, from the VHT Capabilities element in TLV 17
 * (802.11 container) of its AWDL action frame; 0 if the frame does not say. */
inline uint16_t awdl_peer_max_mpdu(const uint8_t *f, size_t len) {
  if (!f || len < 40u || f[24] != 0x7fu || f[28] != 0x08u) return 0;
  for (size_t i = 40; i + 3 <= len;) {
    const size_t n = size_t(f[i + 1]) | size_t(f[i + 2]) << 8;
    if (i + 3 + n > len) break;
    const uint8_t *v = f + i + 3;
    for (size_t k = 0; f[i] == 17 && k + 2 <= n && k + 2 + v[k + 1] <= n; k += 2u + v[k + 1]) {
      if (v[k] != 191 || v[k + 1] < 4) continue;
      static constexpr uint16_t kVhtMpdu[4] = {3895, 7991, 11454, 3895};
      return kVhtMpdu[v[k + 2] & 3u];
    }
    i += 3 + n;
  }
  return 0;
}

/* Pending 802.11 ADDBA handshake entry used to correlate ADDBA Responses with
 * their originating ADDBA Requests so retransmitted/unsolicited responses
 * cannot reprogram hardware BA with ssn=0. */
struct PendingAddbaEntry {
  bool valid = false;
  std::array<uint8_t, 6> peer_mac{};
  uint8_t tid = 0;
  uint8_t token = 0;
  uint16_t ssn = 0;
  bool amsdu = true;
  uint64_t ts_ms = 0;
};

template <size_t N>
inline void record_pending_addba(std::array<PendingAddbaEntry, N> &table,
                                 const uint8_t peer_mac[6], uint8_t tid, uint8_t token,
                                 uint16_t ssn, bool amsdu, uint64_t ts_ms) {
  static_assert(N > 0, "pending ADDBA table must be non-empty");
  if (!peer_mac || tid >= 8) return;
  size_t match_slot = N;
  size_t empty_slot = N;
  size_t oldest_slot = 0;
  uint64_t oldest_ts = ~0ULL;
  /* Scan the entire table first so an earlier free slot never causes a
   * retransmitted ADDBA_REQ to create a duplicate entry alongside an existing
   * (peer, tid, token) entry. */
  for (size_t i = 0; i < N; i++) {
    const auto &e = table[i];
    if (e.valid && e.tid == tid && e.token == token &&
        std::memcmp(e.peer_mac.data(), peer_mac, 6) == 0) {
      match_slot = i;
      break;
    }
    if (!e.valid) {
      if (empty_slot == N) empty_slot = i;
      continue;
    }
    if (e.ts_ms < oldest_ts) {
      oldest_ts = e.ts_ms;
      oldest_slot = i;
    }
  }
  const size_t slot =
      (match_slot < N) ? match_slot : (empty_slot < N ? empty_slot : oldest_slot);
  auto &dst = table[slot];
  dst.valid = true;
  std::memcpy(dst.peer_mac.data(), peer_mac, 6);
  dst.tid = tid;
  dst.token = token;
  dst.ssn = ssn;
  dst.amsdu = amsdu;
  dst.ts_ms = ts_ms;
}

template <size_t N>
inline bool consume_pending_addba(std::array<PendingAddbaEntry, N> &table,
                                  const uint8_t peer_mac[6], uint8_t tid, uint8_t token,
                                  uint16_t &ssn_out, bool &amsdu_inout) {
  if (!peer_mac || tid >= 8) return false;
  for (auto &e : table) {
    if (e.valid && e.tid == tid && e.token == token &&
        std::memcmp(e.peer_mac.data(), peer_mac, 6) == 0) {
      ssn_out = e.ssn;
      amsdu_inout = amsdu_inout && e.amsdu;
      e.valid = false;
      return true;
    }
  }
  return false;
}

} // namespace mtk
