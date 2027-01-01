// SPDX-License-Identifier: GPL-2.0-only
/*
 * 64-slot 802.11 RX Block Ack reordering buffer for MediaTek MT7922 / MT7921.
 *
 * Connac2 delivers A-MPDU MPDUs in hardware reception order (with retransmitted
 * MPDUs arriving after later sequence numbers). Without host-side reordering,
 * TCP sees spurious out-of-order segments and collapses its congestion window.
 *
 * Adapted from the 802.11-2020 scoreboard algorithm (and YiHoooong/owly's
 * ba_reorder): in-order fast path with zero copies, duplicate suppression,
 * ADDBA/DELBA/BAR tracking, and 40 ms stall-flush timeout.
 */
#pragma once
#include "airtime.h"

#include <array>
#include <bitset>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <vector>

namespace mtk {

class RxBaReorder {
public:
  static constexpr uint16_t kMaxWin = 64;
  static constexpr uint64_t kStallTimeoutUs = 40000; /* 40 ms */
  /* A session silent this long starts again at its next frame (the sender
   * may have ended it, or numbered on from elsewhere, while we were away). */
  static constexpr uint64_t kIdleResyncUs = 5000000; /* 5 s */
  static constexpr size_t kMaxSessions = 8;
  // Keep known gaps separate from duplicates of a late delivery.
  static constexpr uint16_t kLateSpan = 1024;

  struct BufferedFrame {
    bool present = false;
    uint16_t seq = 0;
    uint64_t queued_us = 0;
    uint8_t channel = 0;
    int8_t dbm = -127;
    std::vector<uint8_t> data;
  };

  struct Session {
    bool active = false;
    std::array<uint8_t, 6> peer{};
    uint8_t tid = 0;
    uint16_t head_seq = 0;
    uint16_t win_size = kMaxWin;
    uint32_t buffered = 0;
    uint64_t oldest_us = 0;
    uint64_t last_used_us = 0;
    std::array<BufferedFrame, kMaxWin> slots{};
    std::bitset<4096> delivered_late{};
    std::bitset<4096> skipped{}; /* numbers the window moved past without their frame */
  };

  /* Pass on, once, a frame that comes after the window gave up waiting for it, instead of
   * dropping it as a duplicate: TCP takes it as reordering, not as a loss. */
  void set_deliver_late(bool on) { _deliver_late = on; }

  /* Connac2: multiple gaps in a burst share the wait the buffered frames
   * have already spent. Other backends retain the original per-gap timer. */
  void set_frame_deadlines(bool on) { _frame_deadlines = on; }

  template <typename EmitFn>
  void on_addba(const uint8_t peer[6], uint8_t tid, uint16_t ssn, uint16_t win,
                uint64_t now_us, EmitFn &&emit) {
    if (tid >= 8) return;
    Session *s = find_or_alloc(peer, tid, now_us, emit);
    if (s->active) flush_all(*s, emit);
    s->active = true;
    std::memcpy(s->peer.data(), peer, 6);
    s->tid = tid;
    s->head_seq = static_cast<uint16_t>(ssn & 0x0fffu);
    s->win_size = (win == 0 || win > kMaxWin) ? kMaxWin : win;
    s->buffered = 0;
    s->oldest_us = 0;
    s->last_used_us = now_us;
    s->delivered_late.reset();
    s->skipped.reset();
  }

  template <typename EmitFn>
  void on_delba(const uint8_t peer[6], uint8_t tid, EmitFn &&emit) {
    Session *s = find(peer, tid);
    if (!s) return;
    flush_all(*s, emit);
    s->active = false;
    s->delivered_late.reset();
    s->skipped.reset();
  }

  /* 802.11 BlockAckReq (type=Control 0x04, subtype=0x80 -> fc0 == 0x84). */
  template <typename EmitFn>
  void on_bar(const uint8_t *frame, size_t len, uint64_t now_us, EmitFn &&emit) {
    if (len < 20 || frame[0] != 0x84u) return;
    const uint8_t *src = frame + 10;
    const uint16_t bar_ctrl = static_cast<uint16_t>(frame[16] | (frame[17] << 8));
    const uint8_t tid = static_cast<uint8_t>((bar_ctrl >> 12) & 0x0fu);
    const uint16_t bar_info = static_cast<uint16_t>(frame[18] | (frame[19] << 8));
    const uint16_t ssn = static_cast<uint16_t>((bar_info >> 4) & 0x0fffu);
    Session *s = find(src, tid);
    if (!s) return;
    s->last_used_us = now_us;
    const uint16_t diff = seq_diff(ssn, s->head_seq);
    if (diff > 0 && diff < 2048u) {
      advance_to(*s, ssn, emit);
      drain_in_order(*s, now_us, emit);
    }
  }

  /* Returns true if the frame was consumed/emitted by an active BA session;
   * false if caller should deliver it normally (non-QoS or no active session). */
  template <typename EmitFn>
  bool process(const uint8_t *frame, size_t len, uint8_t channel, int8_t dbm,
               uint64_t now_us, EmitFn &&emit) {
    /* Only QoS Data frames (type=2, subtype=8 => (fc0 & 0xfc) == 0x88; exclude QoS Null 0xc8). */
    if (len < 26 || (frame[0] & 0xfcu) != 0x88u) return false;
    const uint8_t *src = frame + 10;
    const uint16_t seqctl = static_cast<uint16_t>(frame[22] | (frame[23] << 8));
    const uint16_t seq = static_cast<uint16_t>((seqctl >> 4) & 0x0fffu);
    const uint8_t tid = static_cast<uint8_t>(frame[24] & 0x0fu);
    Session *s = find(src, tid);
    if (!s) return false;

    const bool idle = s->last_used_us && now_us - s->last_used_us > kIdleResyncUs;
    s->last_used_us = now_us;
    uint16_t diff = seq_diff(seq, s->head_seq);
    const bool recent_gap = _deliver_late && !idle && diff >= 2048u &&
                            seq_diff(s->head_seq, seq) <= kLateSpan;
    if (recent_gap && s->delivered_late.test(seq)) {
      _duplicates++;
      return true;
    }
    if (recent_gap && s->skipped.test(seq)) {
      s->delivered_late.set(seq);
      s->skipped.reset(seq);
      emit(frame, len, channel, dbm);
      _late++;
      return true;
    }

    /* Behind the window start is a duplicate only within one window of it
     * (iwl_mvm_is_sn_less); further back the sender's numbering moved, and
     * dropping those cut the TID off for 4096 frames (see iwx_rx_ba.h). */
    if (idle || (diff >= 2048u && seq_diff(s->head_seq, seq) > s->win_size)) {
      flush_all(*s, emit);
      s->delivered_late.reset();
      s->skipped.reset();
      s->head_seq = seq;
      diff = 0;
      _resyncs++;
    }

    /* Fast path: exact next sequence number. */
    if (diff == 0) {
      s->delivered_late.reset(seq);
      s->skipped.reset(seq);
      emit(frame, len, channel, dbm);
      s->head_seq = static_cast<uint16_t>((s->head_seq + 1u) & 0x0fffu);
      drain_in_order(*s, now_us, emit);
      return true;
    }

    /* Old / duplicate frame behind window start: drop. */
    if (diff >= 2048u) {
      _duplicates++;
      return true;
    }

    /* Beyond right edge of window: shift window forward. */
    if (diff >= s->win_size) {
      const uint16_t new_head =
          static_cast<uint16_t>((seq - s->win_size + 1u) & 0x0fffu);
      advance_to(*s, new_head, emit);
      /* Drain consecutive frames starting at new_head so slots[head_seq & 63]
       * is never left occupied (otherwise buffered reaches win_size and a
       * subsequent flush_expired() d=1 scan orphans head_seq permanently). */
      drain_in_order(*s, now_us, emit);
    }

    /* Check again in case window shift moved head_seq onto seq. */
    if (seq == s->head_seq) {
      s->delivered_late.reset(seq);
      s->skipped.reset(seq);
      emit(frame, len, channel, dbm);
      s->head_seq = static_cast<uint16_t>((s->head_seq + 1u) & 0x0fffu);
      drain_in_order(*s, now_us, emit);
      return true;
    }

    /* Buffer out-of-order frame in slot. */
    BufferedFrame &slot = s->slots[seq & (kMaxWin - 1u)];
    if (slot.present && slot.seq == seq) {
      _duplicates++;
      return true;
    }
    if (slot.present) {
      /* Stale occupant from an earlier wrap (shouldn't happen, emit safely). */
      emit(slot.data.data(), slot.data.size(), slot.channel, slot.dbm);
      slot.present = false;
      if (s->buffered > 0) s->buffered--;
    }
    slot.present = true;
    slot.seq = seq;
    slot.queued_us = now_us;
    slot.channel = channel;
    slot.dbm = dbm;
    slot.data.assign(frame, frame + len);
    if (s->buffered == 0) s->oldest_us = now_us;
    s->buffered++;
    _reordered++;
    return true;
  }

  template <typename EmitFn>
  void flush_expired(uint64_t now_us, EmitFn &&emit) {
    for (auto &s : _sessions) {
      if (!s.active || s.buffered == 0) continue;
      /* Defensively drain if head_seq is already buffered so d=1 never orphans d=0. */
      const auto &head_slot = s.slots[s.head_seq & (kMaxWin - 1u)];
      if (head_slot.present && head_slot.seq == s.head_seq) {
        drain_in_order(s, now_us, emit);
        if (s.buffered == 0) continue;
      }
      if (now_us < s.oldest_us) continue;
      const auto wait = nd_reorder_wait(s.buffered, s.win_size);
      if (now_us - s.oldest_us < wait) continue;
      if (_frame_deadlines) {
        flush_due(s, now_us, wait, emit);
        continue;
      }
      /* Find the nearest occupied slot ahead of head_seq and jump to it. */
      uint16_t best_diff = kMaxWin;
      for (uint16_t d = 1; d < s.win_size; d++) {
        const uint16_t cand = static_cast<uint16_t>((s.head_seq + d) & 0x0fffu);
        const auto &slot = s.slots[cand & (kMaxWin - 1u)];
        if (slot.present && slot.seq == cand) {
          best_diff = d;
          break;
        }
      }
      if (best_diff < s.win_size) {
        for (uint16_t d = 0; d < best_diff; d++) {
          s.delivered_late.reset((s.head_seq + d) & 0x0fffu);
          s.skipped.set(static_cast<uint16_t>((s.head_seq + d) & 0x0fffu));
        }
        s.head_seq = static_cast<uint16_t>((s.head_seq + best_diff) & 0x0fffu);
        _timeouts++;
        drain_in_order(s, now_us, emit);
      } else {
        for (auto &sl : s.slots) {
          sl.present = false;
          sl.data.clear();
        }
        s.buffered = 0;
        s.oldest_us = 0;
      }
    }
  }

  void clear() {
    for (auto &s : _sessions) {
      s.active = false;
      s.buffered = 0;
      s.oldest_us = 0;
      s.delivered_late.reset();
      s.skipped.reset();
      for (auto &sl : s.slots) {
        sl.present = false;
        sl.data.clear();
      }
    }
  }

  uint64_t reordered() const { return _reordered; }
  uint64_t duplicates() const { return _duplicates; }
  uint64_t timeouts() const { return _timeouts; }
  uint64_t resyncs() const { return _resyncs; }
  uint64_t late() const { return _late; }

private:
  static uint16_t seq_diff(uint16_t a, uint16_t b) {
    return static_cast<uint16_t>((a - b) & 0x0fffu);
  }

  Session *find(const uint8_t peer[6], uint8_t tid) {
    for (auto &s : _sessions) {
      if (s.active && s.tid == tid && std::memcmp(s.peer.data(), peer, 6) == 0)
        return &s;
    }
    return nullptr;
  }

  template <typename EmitFn>
  Session *find_or_alloc(const uint8_t peer[6], uint8_t tid, uint64_t /*now_us*/, EmitFn &&emit) {
    if (auto *s = find(peer, tid)) return s;
    Session *lru = &_sessions[0];
    for (auto &s : _sessions) {
      if (!s.active) return &s;
      if (s.last_used_us < lru->last_used_us) lru = &s;
    }
    flush_all(*lru, emit);
    lru->active = false;
    return lru;
  }

  template <typename EmitFn>
  void advance_to(Session &s, uint16_t new_head, EmitFn &&emit) {
    while (s.head_seq != new_head) {
      auto &slot = s.slots[s.head_seq & (kMaxWin - 1u)];
      if (slot.present && slot.seq == s.head_seq) {
        emit(slot.data.data(), slot.data.size(), slot.channel, slot.dbm);
        slot.present = false;
        if (s.buffered > 0) s.buffered--;
        s.skipped.reset(s.head_seq);
      } else {
        s.skipped.set(s.head_seq);
      }
      s.delivered_late.reset(s.head_seq);
      s.head_seq = static_cast<uint16_t>((s.head_seq + 1u) & 0x0fffu);
    }
  }

  template <typename EmitFn>
  void drain_in_order(Session &s, uint64_t now_us, EmitFn &&emit) {
    bool drained = false;
    while (s.buffered > 0) {
      auto &slot = s.slots[s.head_seq & (kMaxWin - 1u)];
      if (!slot.present || slot.seq != s.head_seq) break;
      emit(slot.data.data(), slot.data.size(), slot.channel, slot.dbm);
      slot.present = false;
      s.skipped.reset(s.head_seq);
      s.buffered--;
      s.delivered_late.reset(s.head_seq);
      s.head_seq = static_cast<uint16_t>((s.head_seq + 1u) & 0x0fffu);
      drained = true;
    }
    if (s.buffered == 0) {
      s.oldest_us = 0;
    } else if (!_frame_deadlines && (drained || s.oldest_us == 0)) {
      s.oldest_us = now_us;
    }
  }

  /* oldest_us is a cheap lower bound: a partial drain may have removed the
   * oldest frame. Only scan on expiry, never on the in-order fast path.
   * Advance through the last expired slot, preserving sequence order and
   * leaving any younger tail behind its own gap. advance_to also records
   * exactly which skipped sequence numbers are eligible for late delivery. */
  template <typename EmitFn>
  void flush_due(Session &s, uint64_t now_us, uint64_t wait, EmitFn &&emit) {
    uint16_t through = 0;
    uint64_t next = now_us;
    for (uint16_t d = 1; d < s.win_size; ++d) {
      const uint16_t seq = static_cast<uint16_t>((s.head_seq + d) & 0x0fffu);
      const auto &slot = s.slots[seq & (kMaxWin - 1u)];
      if (!slot.present || slot.seq != seq) continue;
      if (now_us >= slot.queued_us && now_us - slot.queued_us >= wait) {
        through = static_cast<uint16_t>(d + 1);
        next = now_us;
      } else if (slot.queued_us < next) {
        next = slot.queued_us;
      }
    }
    s.oldest_us = next;
    if (through == 0) return;
    advance_to(s, static_cast<uint16_t>((s.head_seq + through) & 0x0fffu), emit);
    ++_timeouts;
    drain_in_order(s, now_us, emit);
  }

  template <typename EmitFn>
  void flush_all(Session &s, EmitFn &&emit) {
    for (uint16_t d = 0; d < s.win_size && s.buffered > 0; d++) {
      const uint16_t cand = static_cast<uint16_t>((s.head_seq + d) & 0x0fffu);
      auto &slot = s.slots[cand & (kMaxWin - 1u)];
      if (slot.present && slot.seq == cand) {
        emit(slot.data.data(), slot.data.size(), slot.channel, slot.dbm);
        slot.present = false;
        s.buffered--;
      }
    }
    for (auto &slot : s.slots) slot.present = false;
    s.buffered = 0;
    s.oldest_us = 0;
  }

  std::array<Session, kMaxSessions> _sessions{};
  uint64_t _reordered = 0;
  uint64_t _duplicates = 0;
  uint64_t _timeouts = 0;
  uint64_t _resyncs = 0;
  uint64_t _late = 0;
  bool _deliver_late = false;
  bool _frame_deadlines = false;
};

} // namespace mtk
