// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <deque>
#include <utility>

#include "awdl_schedule.h"
#include "mtk_caps.h"

namespace awdl_tx {

/* Backoff schedule for unanswered proactive TX ADDBA_REQ frames per peer:
 * 0 -> 2 s -> 8 s -> 30 s (prevents spamming peers that decline/ignore TX BA). */
inline uint64_t tx_addba_backoff_us(uint32_t unanswered) {
  if (unanswered == 0u) return 0ULL;
  if (unanswered == 1u) return 2000000ULL;
  if (unanswered == 2u) return 8000000ULL;
  return 30000000ULL;
}

inline bool is_addba_response_frame(const uint8_t *frame, size_t len,
                                    uint8_t *out_tid = nullptr) {
  if (!frame || len < 33u) return false;
  if ((frame[0] & 0xfcu) != 0xd0u) return false;
  if (frame[24] != 3u || frame[25] != 1u) return false;
  if (out_tid) {
    const uint16_t params = static_cast<uint16_t>(frame[29] | (frame[30] << 8));
    *out_tid = static_cast<uint8_t>((params >> 2) & 0x0fu);
  }
  return true;
}

/* Queue an ADDBA Response ahead of queued Data frames so the sender's RX BA
 * window opens promptly on the next Open slot, deduplicating any stale queued
 * ADDBA_RSP for the same (peer, tid) and evicting a Data frame if full. */
template <typename QueueEntry>
void enqueue_addba_response_dedup(std::deque<QueueEntry> &q, size_t max_size,
                                  QueueEntry &&entry) {
  uint8_t tid = 0;
  if (is_addba_response_frame(entry.frame.data(), entry.frame.size(), &tid)) {
    for (auto it = q.begin(); it != q.end();) {
      uint8_t qtid = 0;
      if (is_addba_response_frame(it->frame.data(), it->frame.size(), &qtid) &&
          qtid == tid && std::memcmp(it->frame.data() + 4, entry.frame.data() + 4, 6) == 0) {
        it = q.erase(it);
      } else {
        ++it;
      }
    }
  }
  if (max_size > 0 && q.size() >= max_size) {
    bool evicted = false;
    for (auto it = q.end(); it != q.begin();) {
      --it;
      if (!is_addba_response_frame(it->frame.data(), it->frame.size())) {
        q.erase(it);
        evicted = true;
        break;
      }
    }
    if (!evicted && !q.empty()) q.pop_back();
  }
  /* Keep queued ADDBA_RSP frames FIFO relative to one another ahead of Data. */
  auto insert_pos = q.begin();
  while (insert_pos != q.end() &&
         is_addba_response_frame(insert_pos->frame.data(), insert_pos->frame.size())) {
    ++insert_pos;
  }
  q.insert(insert_pos, std::forward<QueueEntry>(entry));
}

/* Multi-peer AWDL schedule, per-peer QoS sequence, RX activity, and TX/RX BA
 * state table. Eliminates single-slot sched_peer hijacking when multiple Apple
 * devices (or distant neighbors) share the AWDL channel, and prevents cross-peer
 * QoS sequence gaps and ADDBA/DELBA cooldown interference. */
class AwdlPeerTable {
 public:
  static constexpr size_t kMaxPeers = 8;
  static constexpr uint64_t kRecentReplyWindowUs = 10000000ULL;
  static constexpr uint64_t kDefaultGateMaxPauseUs = 16000ULL;

  struct Entry {
    bool used = false;
    std::array<uint8_t, 6> mac{};
    awdl_sched::PeerSchedule sched{};
    uint64_t last_heard_us = 0;
    uint64_t last_rx_data_us = 0;
    int8_t last_rssi = -127;
    uint16_t tx_qos_seq = 0;
    uint64_t last_tx_addba_us = 0;
    uint32_t tx_addba_unanswered = 0;
    uint64_t last_rx_delba_us = 0;
    uint64_t gate_since_us = 0;
    uint64_t gate_limit_us = 0;
    uint8_t gate_kind = 0;
    uint16_t max_mpdu = 0; /* what it says it receives, 0 until it does */
  };

  AwdlPeerTable() { reset_all(); }

  void reset_all() {
    for (auto &e : _slots) {
      e = Entry{};
      e.sched.assumeZero = true;
    }
  }

  /* Local AWDL MAC changed: keep peer schedules/RSSI (which belong to the peer),
   * but reset session-scoped RX/seq/BA/gate state. */
  void on_local_mac_changed() {
    for (auto &e : _slots) {
      if (!e.used) continue;
      e.last_rx_data_us = 0;
      e.tx_qos_seq = 0;
      e.last_tx_addba_us = 0;
      e.tx_addba_unanswered = 0;
      e.last_rx_delba_us = 0;
      e.gate_since_us = 0;
      e.gate_limit_us = 0;
      e.gate_kind = 0;
    }
  }

  Entry *find(const uint8_t mac[6]) {
    if (!mac) return nullptr;
    for (auto &e : _slots) {
      if (e.used && std::memcmp(e.mac.data(), mac, 6) == 0) return &e;
    }
    return nullptr;
  }

  const Entry *find(const uint8_t mac[6]) const {
    if (!mac) return nullptr;
    for (const auto &e : _slots) {
      if (e.used && std::memcmp(e.mac.data(), mac, 6) == 0) return &e;
    }
    return nullptr;
  }

  Entry *note_action(const uint8_t from[6], const uint8_t *frame, size_t len, uint64_t heard_us,
                     uint8_t cur_awdl_ch, int8_t rssi) {
    if (!from || !frame) return nullptr;
    awdl_sched::PeerSyncInfo info{};
    bool bad = false;
    if (awdl_sched::peerSyncFromAction(frame, len, &info, &bad)) {
      Entry &e = find_or_alloc(from, heard_us, rssi);
      if (const uint16_t max_mpdu = mtk::awdl_peer_max_mpdu(frame, len)) e.max_mpdu = max_mpdu;
      e.last_heard_us = heard_us;
      if (rssi > -127) e.last_rssi = rssi;
      e.sched.notePeerFrame(heard_us);
      e.sched.note(info, heard_us, cur_awdl_ch);
      return &e;
    }
    Entry *e = find(from);
    if (e) {
      e->last_heard_us = heard_us;
      if (rssi > -127) e->last_rssi = rssi;
      if (bad) e->sched.invalidate();
      else e->sched.notePeerFrame(heard_us);
    }
    return e;
  }

  void note_other_frame(const uint8_t from[6], uint64_t heard_us, int8_t rssi) {
    Entry *e = find(from);
    if (!e) return;
    e->last_heard_us = heard_us;
    if (rssi > -127) e->last_rssi = rssi;
    e->sched.notePeerFrame(heard_us);
  }

  void note_unicast_rx(const uint8_t from[6], uint64_t heard_us, int8_t rssi) {
    if (!from) return;
    Entry &e = find_or_alloc(from, heard_us, rssi);
    e.last_heard_us = heard_us;
    e.last_rx_data_us = heard_us;
    if (rssi > -127) e.last_rssi = rssi;
    e.sched.notePeerFrame(heard_us);
  }

  bool any_fresh(uint64_t now_us) const {
    for (const auto &e : _slots) {
      if (e.used && e.sched.fresh(now_us)) return true;
    }
    return false;
  }

  bool has_known_schedule(const uint8_t dst[6], uint64_t now_us) const {
    const Entry *e = find(dst);
    return e && e->sched.known() && e->sched.fresh(now_us);
  }

  bool peer_recently_replied(const uint8_t dst[6], uint64_t now_us,
                             uint64_t max_age_us = kRecentReplyWindowUs) const {
    const Entry *e = find(dst);
    return e && e->last_rx_data_us != 0 && now_us >= e->last_rx_data_us &&
           (now_us - e->last_rx_data_us) <= max_age_us;
  }

  bool is_gate_open(const uint8_t dst[6], uint64_t now_us,
                    uint64_t max_pause_us = kDefaultGateMaxPauseUs) {
    Entry *e = find(dst);
    if (!e || !e->sched.known() || !e->sched.fresh(now_us)) {
      if (e) {
        e->gate_since_us = 0;
        e->gate_limit_us = 0;
        e->gate_kind = 0;
      }
      return true;
    }
    const auto gate = e->sched.sendGate(now_us, false, 0);
    if (gate != awdl_sched::PeerSchedule::SendGate::Away) {
      e->gate_since_us = 0;
      e->gate_limit_us = 0;
      e->gate_kind = 0;
      return true;
    }
    const uint8_t kind = static_cast<uint8_t>(gate);
    if (!e->gate_since_us || kind != e->gate_kind) {
      e->gate_since_us = now_us;
      e->gate_kind = kind;
      e->gate_limit_us = e->sched.pauseLimitUS(now_us);
      if (e->gate_limit_us > max_pause_us) e->gate_limit_us = max_pause_us;
    }
    if (now_us >= e->gate_since_us && (now_us - e->gate_since_us) < e->gate_limit_us) {
      return false;
    }
    e->gate_limit_us = 0;
    return true;
  }

  uint16_t max_mpdu(const uint8_t dst[6]) const {
    const Entry *e = find(dst);
    return e ? e->max_mpdu : 0u;
  }

  uint16_t current_qos_seq(const uint8_t dst[6]) const {
    const Entry *e = find(dst);
    return e ? e->tx_qos_seq : 0u;
  }

  uint16_t peek_next_qos_seq(const uint8_t dst[6]) const {
    return static_cast<uint16_t>((current_qos_seq(dst) + 1u) & 0x0fffu);
  }

  void commit_qos_seq(const uint8_t dst[6], uint16_t seq, uint64_t now_us) {
    if (!dst) return;
    Entry &e = find_or_alloc(dst, now_us, -127);
    e.tx_qos_seq = static_cast<uint16_t>(seq & 0x0fffu);
  }

  bool can_send_tx_addba(const uint8_t dst[6], uint64_t now_us) const {
    const Entry *e = find(dst);
    if (!e || e->last_tx_addba_us == 0) return true;
    if (now_us < e->last_tx_addba_us) return true;
    const uint64_t backoff = tx_addba_backoff_us(e->tx_addba_unanswered);
    return (now_us - e->last_tx_addba_us) >= backoff;
  }

  void note_tx_addba_sent(const uint8_t dst[6], uint64_t now_us) {
    if (!dst) return;
    Entry &e = find_or_alloc(dst, now_us, -127);
    e.last_tx_addba_us = now_us;
    if (e.tx_addba_unanswered < 8u) e.tx_addba_unanswered++;
  }

  void note_tx_ba_enabled(const uint8_t dst[6]) {
    Entry *e = find(dst);
    if (!e) return;
    e->tx_addba_unanswered = 0u;
  }

  bool can_send_rx_delba(const uint8_t peer[6], uint64_t now_us,
                         uint64_t cooldown_us = 3000000ULL) const {
    const Entry *e = find(peer);
    if (!e || e->last_rx_delba_us == 0 || now_us < e->last_rx_delba_us) return true;
    return (now_us - e->last_rx_delba_us) >= cooldown_us;
  }

  void note_rx_delba_sent(const uint8_t peer[6], uint64_t now_us) {
    if (!peer) return;
    Entry &e = find_or_alloc(peer, now_us, -127);
    e.last_rx_delba_us = now_us;
  }

  size_t active_count() const {
    size_t n = 0;
    for (const auto &e : _slots) {
      if (e.used) n++;
    }
    return n;
  }

 private:
  Entry &find_or_alloc(const uint8_t mac[6], uint64_t now_us, int8_t rssi) {
    if (Entry *e = find(mac)) return *e;
    for (auto &e : _slots) {
      if (!e.used) {
        init_entry(e, mac, now_us, rssi);
        return e;
      }
    }
    /* Table full: evict stale first, then weakest inactive peer, else oldest. */
    size_t victim = 0;
    int victim_tier = 99;
    int8_t victim_rssi = 127;
    uint64_t victim_heard = ~0ULL;
    for (size_t i = 0; i < kMaxPeers; ++i) {
      const auto &e = _slots[i];
      const bool recent_rx = (e.last_rx_data_us != 0 && now_us >= e.last_rx_data_us &&
                              (now_us - e.last_rx_data_us) <= kRecentReplyWindowUs);
      const bool fresh_sched = e.sched.fresh(now_us);
      int tier = 2;
      if (!recent_rx && !fresh_sched) tier = 0;
      else if (!recent_rx) tier = 1;
      bool better = false;
      if (tier < victim_tier) {
        better = true;
      } else if (tier == victim_tier) {
        if (tier == 1) {
          better = (e.last_rssi < victim_rssi) ||
                   (e.last_rssi == victim_rssi && e.last_heard_us < victim_heard);
        } else {
          better = (e.last_heard_us < victim_heard);
        }
      }
      if (better) {
        victim = i;
        victim_tier = tier;
        victim_rssi = e.last_rssi;
        victim_heard = e.last_heard_us;
      }
    }
    init_entry(_slots[victim], mac, now_us, rssi);
    return _slots[victim];
  }

  static void init_entry(Entry &e, const uint8_t mac[6], uint64_t now_us, int8_t rssi) {
    e = Entry{};
    e.used = true;
    std::memcpy(e.mac.data(), mac, 6);
    e.sched.assumeZero = true;
    e.last_heard_us = now_us;
    e.last_rssi = rssi;
  }

  std::array<Entry, kMaxPeers> _slots{};
};

/* Adaptive two-stage MT7922 silent RX lockup tracker.
 * - Busy classification counts ONLY non-AWDL ambient frames (e.g. nearby AP
 *   beacons) so an AWDL peer locking on an otherwise quiet 5 GHz channel never
 *   misclassifies the channel as busy.
 * - On busy channels (>= 25 ambient frames across 2 consecutive 5 s buckets),
 *   an abrupt drop to 0 RX frames triggers stage-1 at 3 s and stage-2 WFSYS
 *   recovery at +2 s (5 s wait + ~1.7 s reset instead of 19.7 s).
 * - On quiet channels, retains conservative 10 s + 8 s thresholds, 60 s hard
 *   reset cooldown, and single-shot latch until RX resumes. */
class RxStallTracker {
 public:
  enum class Action : uint8_t { None = 0, Stage1Check = 1, Stage2Reset = 2 };

  static constexpr uint64_t kBucketUs = 5000000ULL;
  static constexpr uint64_t kBusyBucketMinFrames = 25ULL;
  static constexpr uint64_t kBusyStage1Us = 3000000ULL;
  static constexpr uint64_t kBusyStage2GapUs = 2000000ULL;
  static constexpr uint64_t kQuietStage1Us = 10000000ULL;
  static constexpr uint64_t kQuietStage2GapUs = 8000000ULL;
  static constexpr uint64_t kHardResetCooldownUs = 60000000ULL;

  void reset_baseline(uint64_t now_us, uint64_t liveness_rx, uint64_t ambient_rx) {
    _last_liveness_rx = liveness_rx;
    _last_ambient_rx = ambient_rx;
    _last_rx_us = now_us;
    _last_ambient_us = 0;
    _bucket_start_us = now_us;
    _bucket_prev2_frames = 0;
    _bucket_prev_frames = 0;
    _bucket_cur_frames = 0;
    _stage = 0;
    _stage1_us = 0;
  }

  void note_stage2_done(uint64_t now_us, uint64_t liveness_rx, uint64_t ambient_rx) {
    _last_liveness_rx = liveness_rx;
    _last_ambient_rx = ambient_rx;
    _last_rx_us = now_us;
    _last_ambient_us = 0;
    _bucket_start_us = now_us;
    _bucket_prev2_frames = 0;
    _bucket_prev_frames = 0;
    _bucket_cur_frames = 0;
    _stage = 0;
    _stage1_us = 0;
    /* Keep _recovered == true until RX frames actually arrive again. */
  }

  bool is_busy_channel() const {
    if (_last_ambient_us == 0 || _last_rx_us < _last_ambient_us ||
        (_last_rx_us - _last_ambient_us) >= kBucketUs) {
      return false;
    }
    if (_bucket_prev_frames >= kBusyBucketMinFrames && _bucket_cur_frames >= kBusyBucketMinFrames) {
      return true;
    }
    /* Preserve busy classification across a fresh bucket rollover right before stall. */
    if (_bucket_prev2_frames >= kBusyBucketMinFrames &&
        _bucket_prev_frames >= kBusyBucketMinFrames) {
      return true;
    }
    return false;
  }

  bool recovered_latched() const { return _recovered; }
  int stage() const { return _stage; }

  Action poll(uint64_t now_us, uint64_t liveness_rx, uint64_t ambient_rx) {
    if (ambient_rx != _last_ambient_rx) {
      const uint64_t amb_delta =
          (ambient_rx > _last_ambient_rx) ? (ambient_rx - _last_ambient_rx) : 0u;
      if (_bucket_start_us == 0 || now_us < _bucket_start_us) {
        _bucket_start_us = now_us;
        _bucket_prev2_frames = 0;
        _bucket_prev_frames = 0;
        _bucket_cur_frames = 0;
      } else if ((now_us - _bucket_start_us) >= kBucketUs) {
        const uint64_t elapsed = now_us - _bucket_start_us;
        if (elapsed >= 3u * kBucketUs) {
          _bucket_prev2_frames = 0;
          _bucket_prev_frames = 0;
        } else if (elapsed >= 2u * kBucketUs) {
          _bucket_prev2_frames = _bucket_cur_frames;
          _bucket_prev_frames = 0;
        } else {
          _bucket_prev2_frames = _bucket_prev_frames;
          _bucket_prev_frames = _bucket_cur_frames;
        }
        _bucket_cur_frames = 0;
        _bucket_start_us = now_us;
      }
      _bucket_cur_frames += amb_delta;
      _last_ambient_rx = ambient_rx;
      _last_ambient_us = now_us;
    }

    if (liveness_rx != _last_liveness_rx) {
      _last_liveness_rx = liveness_rx;
      _last_rx_us = now_us;
      _stage = 0;
      _stage1_us = 0;
      _recovered = false;
      return Action::None;
    }

    if (_recovered || liveness_rx < 100u || _last_rx_us == 0 || now_us < _last_rx_us) {
      return Action::None;
    }
    const bool busy = is_busy_channel();
    const uint64_t s1_thresh = busy ? kBusyStage1Us : kQuietStage1Us;
    const uint64_t s2_gap = busy ? kBusyStage2GapUs : kQuietStage2GapUs;
    if (_stage == 0 && (now_us - _last_rx_us) >= s1_thresh) {
      _stage = 1;
      _stage1_us = now_us;
      return Action::Stage1Check;
    }
    if (_stage >= 1 && now_us >= _stage1_us && (now_us - _stage1_us) >= s2_gap &&
        (_last_hard_reset_us == 0 ||
         (now_us >= _last_hard_reset_us &&
          (now_us - _last_hard_reset_us) >= kHardResetCooldownUs))) {
      _recovered = true;
      _last_hard_reset_us = now_us;
      _stage = 0;
      _stage1_us = 0;
      return Action::Stage2Reset;
    }
    return Action::None;
  }

 private:
  uint64_t _last_liveness_rx = 0;
  uint64_t _last_ambient_rx = 0;
  uint64_t _last_rx_us = 0;
  uint64_t _last_ambient_us = 0;
  uint64_t _bucket_start_us = 0;
  uint64_t _bucket_prev2_frames = 0;
  uint64_t _bucket_prev_frames = 0;
  uint64_t _bucket_cur_frames = 0;
  uint64_t _stage1_us = 0;
  uint64_t _last_hard_reset_us = 0;
  int _stage = 0;
  bool _recovered = false;
};

} // namespace awdl_tx
