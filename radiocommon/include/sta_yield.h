// SPDX-License-Identifier: GPL-2.0-only
/*
 * When the station gives the radio to AWDL. With the access point on another
 * channel the firmware keeps visiting it, and an iPhone's unicast frames sent
 * while we are away are lost: TCP on AWDL falls into retransmission timeouts
 * (hardware, AX203: 3-6 KB/s concurrent against 230 KB/s AWDL-only). While
 * AWDL carries a transfer the station link is paused (WifiStation::set_yield)
 * and comes back once AWDL is idle, and at least every kMaxPauseUS for
 * kVisitUS so the access point keeps the association.
 */
#pragma once

#include <cstdint>
#include <deque>
#include <utility>

namespace sta_yield {

/* AWDL unicast data frames (both directions) within kBusyWindowUS that
 * start a pause. Low on purpose: a transfer already starved by the station
 * arrives as bursts of 40-70 frames between TCP retransmission timeouts,
 * 5-10 frames/s on average (hardware, AX203, 2026-11-26). */
constexpr uint64_t kBusyWindowUS = 1000000;
constexpr uint64_t kBusyFrames = 8;
/* Fewer than kIdleFrames within kIdleWindowUS end it; longer than a TCP
 * retransmission backoff, so a stalled transfer does not end the pause. */
constexpr uint64_t kIdleWindowUS = 5000000;
constexpr uint64_t kIdleFrames = 3;
/* Longest pause, then the station is back for kVisitUS. */
constexpr uint64_t kMaxPauseUS = 20000000;
constexpr uint64_t kVisitUS = 2000000;
/* Least time back on the access point's channel between pauses. */
constexpr uint64_t kMinBackUS = 1000000;

/* How much air the access point gets is the station's own decision on a card
 * whose firmware does not time-share the radio (BE211): the driver hands the
 * radio to AWDL by hand, so the duty cycle is what decides whether the link
 * still counts as online. Its own traffic is the only honest signal -- frames
 * in and out of the station mean Windows is really using the network (a page,
 * a download), and a transfer on its own leaves the AP silent.
 *
 * Bytes, not frames: a hotel network and an idle Windows keep ~20 KB/s of
 * chatter going (mDNS, NCSI, ARP, the neighbour's broadcasts), which pinned a
 * frame count above its bar and left the card in 250 ms windows for a whole
 * session (2026-12-14 22:19: 722 pauses, AP "in use" logged once, never
 * "quiet", A-MPDUs down to 6 frames each). A page being loaded runs at
 * hundreds of KB/s, so 64 KB within a second tells the two apart. An idle
 * station link measured 2026-12-15 09:30-10:06: ~1.5 frames/s each way, but a
 * hotel's chatter ran at ~20 KB/s (22:19), so the bar stays high here and a
 * click is caught by click_watch below instead. */
constexpr uint64_t kApWindowUS = 1000000;
constexpr uint64_t kApBytes = 65536;
/* The AP keeps its half of the air this long after the last byte, so a page
 * that loads in bursts is not thrown back to long windows between them. */
constexpr uint64_t kApHoldUS = 8000000;
/* While the AP is in use, it gets a third of the air: 200 ms of AWDL, then
 * 100 ms back on the AP. Apple gives the AP at least a quarter while it is
 * merely associated and half while it transfers (MobiCom'18 "One Billion
 * Apples' Secret Sauce"); a hard half costs the transfer 50 % plus the two
 * 8 ms channel switches of every 500 ms round (2026-12-14 23:16, browsing
 * during a transfer). A third keeps a page responsive and leaves the
 * transfer two thirds. The windows are short on purpose: a request waits at
 * most one AWDL window for its answer, so 200/100 adds ~200 ms to a round
 * trip where 300/150 added ~300 ms, for the same share of the air. */
constexpr uint64_t kApBusyPauseUS = 200000;
constexpr uint64_t kApBusyVisitUS = 100000;
/* What the user asks for: a click is a DNS query, a SYN and a TLS hello --
 * about a kilobyte inside one round trip. The idle background measured
 * 2026-12-15 09:30-10:06 is ~1.5 frames/s both ways, a few hundred bytes a
 * second, so 700 B in half a second is ten times the floor. 4 KB was too
 * high: over an hour and a half of browsing not one click reached it and the
 * pages kept waiting for the next scheduled visit. It keeps the AP its third
 * for 2 s after. */
constexpr uint64_t kClickBytes = 700;
constexpr uint64_t kClickWindowUS = 500000;
constexpr uint64_t kClickHoldUS = 2000000;
/* The phone opens a fresh Block Ack session when its upload begins and then
 * climbs its rate and A-MPDU depth for ~12 s (2026-12-14 22:37:23, ADDBA
 * token 189 ssn 2, then 0.02 -> 15.6 MB/s). Do not chop that run into 300 ms
 * pieces: the first kBaGraceUS after a receive session opens keep the long
 * window, so the peer climbs without being interrupted. */
constexpr uint64_t kBaGraceUS = 1500000;

/* Follows whether the access point is in use, from the station's own byte
 * counts: bytes received from the AP plus bytes Windows asked to send (a
 * page's request counts before it is even on the air, so the station comes
 * back the moment the user clicks, not after the next scheduled visit).
 * Call every tick (~100 ms); true while the AP needs its share. */
class ApWatch {
public:
  ApWatch() = default;
  /* `bar` bytes within `window` mean the AP is in use; it keeps its share for
   * `hold`. The two directions need different bars: a page arriving is
   * hundreds of KB/s, while what Windows asks for when the user clicks is a
   * kilobyte or two -- against ~2 KB/s of background chatter. */
  explicit ApWatch(uint64_t bar, uint64_t window = kApWindowUS, uint64_t hold = kApHoldUS)
      : _bar(bar), _window(window), _hold(hold) {}

  bool tick(uint64_t now, uint64_t bytes) {
    if (!_hist.empty() && (now < _hist.back().first || bytes < _hist.back().second)) {
      _hist.clear();
      _busy_us = 0;
    }
    _hist.emplace_back(now, bytes);
    while (_hist.size() > 2 && now - _hist[1].first >= _hold) _hist.pop_front();
    if (count(now) >= _bar) _busy_us = now;
    return _busy_us != 0 && now - _busy_us < _hold;
  }

private:
  uint64_t count(uint64_t now) const {
    for (const auto &s : _hist)
      if (now - s.first <= _window) return _hist.back().second - s.second;
    return 0;
  }
  uint64_t _bar = kApBytes, _window = kApWindowUS, _hold = kApHoldUS;
  std::deque<std::pair<uint64_t, uint64_t>> _hist;
  uint64_t _busy_us = 0;
};

// AP activity alone does not mean the station yielded (#888). Announce a
// shortened burst once per busy period, not once per scheduled AP visit.
struct BusyNotice {
  bool announced = false;

  // Match the applied busy profile, not just a decrease relative to the
  // default: a 15 s BA hold also looks short against --sta-yield-hold (120 s).
  bool begin(bool eligible, bool busy, bool yielded, uint64_t applied_us, uint64_t busy_us) {
    if (!eligible || !busy) announced = false;
    if (announced || !eligible || !busy || !yielded || applied_us != busy_us) return false;
    announced = true;
    return true;
  }
};

enum class Action { None, Pause, Resume };
enum class Why { None, Busy, Idle, Visit, Ineligible };

class Controller {
public:
  /* `frames`: running count of AWDL unicast data frames; `eligible`: the
   * station is up on a channel other than AWDL's. Call every ~100 ms. */
  Action tick(uint64_t now, uint64_t frames, bool eligible) {
    if (!_hist.empty() && (now < _hist.back().first || frames < _hist.back().second)) {
      _hist.clear();
      _visit_until = since = 0;
    }
    _hist.emplace_back(now, frames);
    while (_hist.size() > 2 && now - _hist[1].first >= idle_us) _hist.pop_front();
    why = Why::None;
    if (!eligible) {
      if (!paused) return Action::None;
      why = Why::Ineligible;
      return toggle(now, false);
    }
    if (paused) {
      if (now - since >= idle_us && frames - since_window(now, idle_us) < kIdleFrames) {
        why = Why::Idle;
        return toggle(now, false);
      }
      if (now - since >= max_pause_us) {
        why = Why::Visit;
        _visit_until = now + visit_us;
        return toggle(now, false);
      }
      return Action::None;
    }
    if (now < _visit_until || (since && now - since < min_back_us)) return Action::None;
    if (frames - since_window(now, kBusyWindowUS) >= busy_frames) {
      why = Why::Busy;
      return toggle(now, true);
    }
    return Action::None;
  }
  /* True while the station is back on the AP channel for a scheduled visit
   * window between pauses (so AWDL unicast TX can hold instead of failing). */
  bool visiting(uint64_t now) const { return !paused && now < _visit_until; }
  /* The pause ended without a Resume (the station failed or could not
   * pause after all). */
  void resumed(uint64_t now) {
    if (paused) toggle(now, false);
  }
  /* The Pause just returned was not carried out. */
  void refused(uint64_t now) {
    if (!paused) return;
    paused = false;
    pauses--;
    since = now;
  }

  /* radio_main holds pauses (30 s and 120 s) unless --sta-yield-short: a
   * pause covers a whole AirDrop session (ask, accept, upload). */
  uint64_t idle_us = kIdleWindowUS, max_pause_us = kMaxPauseUS;
  uint64_t visit_us = kVisitUS, min_back_us = kMinBackUS;
  uint64_t busy_frames = kBusyFrames;
  bool paused = false;
  uint64_t since = 0; /* last change */
  Why why = Why::None;
  uint64_t pauses = 0, paused_us = 0;

private:
  Action toggle(uint64_t now, bool pause) {
    if (paused && !pause) paused_us += now - since;
    if (pause) pauses++;
    paused = pause;
    since = now;
    return pause ? Action::Pause : Action::Resume;
  }
  /* The count at the oldest sample within `window` of now. */
  uint64_t since_window(uint64_t now, uint64_t window) const {
    for (const auto &s : _hist)
      if (now - s.first <= window) return s.second;
    return _hist.back().second;
  }
  std::deque<std::pair<uint64_t, uint64_t>> _hist;
  uint64_t _visit_until = 0;
};

inline const char *why_name(Why w) {
  switch (w) {
  case Why::Busy: return "AWDL transfer";
  case Why::Idle: return "AWDL idle";
  case Why::Visit: return "keeping the access point";
  case Why::Ineligible: return "station down or on the AWDL channel";
  default: return "";
  }
}

} // namespace sta_yield
