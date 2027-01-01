// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "../src/ma_yield.h"
#include "sta_yield.h"
#include "wifi_sta.h"

// Drive the real station queue and timers without an adapter or a TAP device.
struct MaYieldTest final : StaDevice {
  StaParams params{};
  unsigned pm_on = 0, pm_off = 0, pauses = 0, sent = 0, room = 0;
  unsigned reject_pm_on = 0;
  unsigned cur_ms = 0, pm_on_ms = 0, pause_ms = 0;
  bool ordered = true;

  bool sta_join(const StaParams &) override { return true; }
  bool sta_associated(uint16_t, uint8_t) override { return true; }
  void sta_join_update(const StaParams &) override {}
  bool sta_set_key(bool, unsigned, const uint8_t *) override { return true; }
  bool sta_set_mfp(bool) override { return true; }
  bool sta_set_igtk(unsigned, const uint8_t *, uint64_t) override { return true; }
  bool sta_rate_control() override { return true; }
  bool sta_tlc() const override { return false; }
  bool sta_add_rx_ba(unsigned, uint16_t, uint16_t) override { return true; }
  bool sta_remove_rx_ba(unsigned) override { return true; }
  void sta_leave() override {}
  const StaParams &sta_params() const override { return params; }
  bool sta_tx_has_room() const override { return room != 0; }
  bool sta_tx_reports_room() const override { return true; }
  bool sta_pause(bool on) override {
    if (on) {
      ++pauses;
      pause_ms = cur_ms;
    }
    return true;
  }
  int sta_transmit(const uint8_t *f, size_t len, const TxRate &, bool) override {
    if (len == 24 && f[0] == 0x48) {
      if (f[1] & 0x10) {
        if (reject_pm_on) {
          --reject_pm_on;
          return -1;
        }
        ++pm_on;
        pm_on_ms = cur_ms;
      } else {
        ++pm_off;
      }
      return 0;
    }
    // First two payload bytes after the non-QoS header and LLC/SNAP.
    if (!room || len < 34 || f[0] != 8 || (unsigned(f[32]) << 8 | f[33]) != sent) {
      ordered = false;
      return -1;
    }
    --room;
    ++sent;
    return 0;
  }

  bool run(unsigned drain_ms, unsigned agg_drain_ms, bool ma_gf, bool forced, unsigned reject_nulls = 0) {
    using sta_yield::Action;
    reject_pm_on = reject_nulls;
    const bool guard = ma_yield::enabled(ma_gf, true, forced);
    WifiStation sta(*this, [](const std::string &) {});
    sta._state = WifiStation::State::Running;
    sta_yield::Controller y;
    y.visit_us = y.min_back_us = ma_yield::kVisitUS;
    constexpr uint64_t start = 1000000;
    y.tick(start - 100000, 0, true);
    cur_ms = 0;
    sta.tick(start);
    const unsigned init_sta = drain_ms ? 49u : 0u;
    const unsigned init_agg = agg_drain_ms ? 12u : 0u;
    const bool defer_pm = guard && (init_sta || init_agg);
    if (y.tick(start, 16, true) != Action::Pause || !sta.set_yield(true, defer_pm)) return false;

    const unsigned rings_done_ms = guard ? (drain_ms > agg_drain_ms ? drain_ms : agg_drain_ms) : 0;
    const unsigned expected_pm_ms = rings_done_ms + reject_nulls;
    const unsigned expected_pause_ms = expected_pm_ms + 30;
    const bool expect_pause = expected_pause_ms < 300;
    const bool still_pending = !expect_pause && (guard || reject_nulls > 0);

    // A mailbox full of TAP frames is already in flight when yield begins.
    const auto posted = ma_yield::tap_limit(0, 0);
    unsigned consumed = 0;
    for (unsigned ms = 1; ms <= 300; ++ms) {
      cur_ms = ms;
      const auto now = start + ms * 1000;
      const unsigned pending_sta = ms < drain_ms ? 49u : 0u;
      const unsigned pending_agg = ms < agg_drain_ms ? 12u : 0u;
      const bool host =
          guard && ma_yield::host_only(now, sta.pending_yield_deadline(), sta.yield_pm_sent(), pending_sta, pending_agg);
      const bool bounded =
          guard && !sta.yield_paused() &&
          ma_yield::bounded_turn(now, sta.pending_yield_deadline(), sta.yield_pm_sent(), pending_sta, pending_agg);
      if (ms % 100 == 0) {
        y.max_pause_us = bounded ? ma_yield::kVisitUS : 10000000;
        if (y.tick(now, 16 + ms, true) == Action::Resume && !sta.set_yield(false)) return false;
      }
      sta.tick(now, host);
      if (ms < 300 && (!sta.yielded() || !y.paused || y.visiting(now))) return false;
      if (pauses != unsigned(ms >= expected_pause_ms && expect_pause)) return false;
      for (unsigned j = 0; j < 8 && consumed < posted; ++j) {
        uint8_t eth[64]{};
        eth[0] = 2;
        eth[12] = 8;
        eth[14] = static_cast<uint8_t>(consumed >> 8);
        eth[15] = static_cast<uint8_t>(consumed);
        sta.on_ethernet(eth, sizeof(eth));
        ++consumed;
      }
      if (ma_yield::tap_limit(consumed, sta.tx_wait_queued()) != posted) return false;
    }
    if (expect_pause) {
      // Final PM=1 must go out only after both rings (including late PM=0 aggregates) drained,
      // and firmware pause must wait the full 30 ms after that PM=1 was accepted.
      if (pm_on != 1 || pm_on_ms != expected_pm_ms || pause_ms != expected_pause_ms) return false;
    } else if (pauses != 0) {
      return false;
    }
    // Still pending at the first visit? Resume normally without a firmware
    // pause, then check that a clean next request commits at 30 ms.
    if (y.visiting(start + 300000) != still_pending || sta.yielded() == still_pending) return false;
    if (sta.yielded() && !sta.set_yield(false)) return false;
    if (pm_off != pm_on || sent || sta.tx_wait_queued() != posted) return false;
    for (unsigned i = 0; i < posted; i += 16) {
      room = 16;
      sta.flush_tx();
      if (!ordered || ma_yield::tap_limit(consumed, sta.tx_wait_queued()) != posted + sent) return false;
    }
    if (sent != posted || sta.yield_dropped() || sta.tx_wait_dropped()) return false;
    if (still_pending) {
      reject_pm_on = 0;
      const auto retry = start + 600000;
      cur_ms = 600;
      sta.tick(retry);
      if (y.tick(retry, 500, true) != Action::Pause || !sta.set_yield(true, false)) return false;
      cur_ms = 630;
      sta.tick(retry + 30000,
               ma_yield::host_only(retry + 30000, sta.pending_yield_deadline(), sta.yield_pm_sent(), 0, 0));
      if (pauses != 1 || !sta.set_yield(false)) return false;
    }
    return true;
  }
};
