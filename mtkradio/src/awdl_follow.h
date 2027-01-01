// SPDX-License-Identifier: GPL-2.0-only
/*
 * Following an iPhone between two channels (MT7921, mtk_main.cpp).
 *
 * An iPhone joined to a 5 GHz network spends many of its 16 AWDL entries on that network's
 * channel. During a transfer it takes AWDL data there too, so the card goes where the phone's
 * sequence says the phone is and sends in both places. awdld (OWL) sends unicast to a peer
 * only in the entries where the peer's sequence names awdld's own channel. It therefore gets
 * the phone's frames with the second channel written as AWDL's.
 *
 * Beside a station the second channel is the router's, and the plan follows the phone while
 * AirDrop is idle too: with a fixed phase of its own it can miss the phone's few entries on
 * AWDL's channel for good.
 */
#pragma once

#include <array>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <deque>
#include <map>
#include <string>
#include <utility>

#include "awdl_tx_window.h"
#include "coex_plan.h"

namespace awdl_follow {

using Clock = std::chrono::steady_clock;

/* In a 16-entry channel sequence (count, encoding, duplicate, step, fill, entries), the
 * entries naming `from` name `to`. True when any changed. */
inline bool map_chanseq(uint8_t *p, size_t n, uint8_t from, uint8_t to) {
  if (n < 6 || p[0] != 15 || p[2] != 0 || p[4] != 0xff || p[5] != 0xff) return false;
  const uint8_t enc = p[1];
  const size_t elen = enc == 0 ? 1 : (enc == 1 || enc == 3) ? 2 : 0;
  if (!elen || n < 6 + 16 * elen) return false;
  bool any = false;
  for (unsigned k = 0; k < 16; k++) {
    uint8_t &ch = p[6 + k * elen + (enc == 1 ? 1 : 0)];
    if (ch != from) continue;
    ch = to;
    any = true;
  }
  return any;
}

/* The same for the sequences of a peer's AWDL action frame: TLV 18, and the one TLV 4
 * carries after its fixed fields (32 bytes in from Apple, 33 from OWL). */
inline bool map_peer_frame(uint8_t *f, size_t len, uint8_t from, uint8_t to) {
  if (len < 40 || f[0] != 0xd0 || f[24] != 0x7f || f[28] != 0x08) return false;
  bool any = false;
  for (size_t i = 40; i + 3 <= len;) {
    const size_t n = size_t(f[i + 1]) | size_t(f[i + 2]) << 8;
    if (i + 3 + n > len) break;
    uint8_t *v = f + i + 3;
    if (f[i] == 18) any |= map_chanseq(v, n, from, to);
    else if (f[i] == 4 && n > 33)
      any |= map_chanseq(v + 32, n - 32, from, to) || map_chanseq(v + 33, n - 33, from, to);
    i += 3 + n;
  }
  return any;
}

/* Keep the station responsive while a nearby phone sends periodic unicast discovery
 * traffic. A burst can start before the peer has advertised a schedule. Count only
 * frames actually accepted for TX or addressed to us, not retries of a full queue. */
class StationActivity {
public:
  void note_frame(uint64_t now_us) {
    if (!_frames || now_us - _start_us >= kWindowUs) {
      _start_us = now_us;
      _frames = 0;
    }
    if (++_frames == kBurstFrames) {
      _last_burst_us = now_us;
      _frames = 0;
    }
  }

  bool moving(uint64_t now_us) const {
    return _last_burst_us && now_us - _last_burst_us < awdl_plan::kDataHoldUS;
  }

private:
  static constexpr uint64_t kWindowUs = 500000;
  static constexpr unsigned kBurstFrames = 16;
  uint64_t _start_us = 0, _last_burst_us = 0;
  unsigned _frames = 0;
};

/* Tells a transfer from the short exchanges around it (Bonjour, the accept question): it
 * starts after two half-seconds in a row with 40 or more unicast data frames each, and ends
 * after 8 s without data. With a station, only busy windows extend the transfer so that
 * discovery traffic cannot keep the card away from the router. */
class TransferDetector {
public:
  static constexpr uint64_t kWindowUs = 500000, kIdleUs = 8000000;
  static constexpr unsigned kFrames = 40, kWindows = 2;

  void note_frame(uint64_t now_us) {
    _frames++;
    _last_us = now_us;
  }

  void tick(uint64_t now_us, bool with_station = false) {
    const uint64_t last = with_station ? _last_busy_us : _last_us;
    if (_active && now_us - last > kIdleUs) {
      _active = false;
      _busy = 0;
    }
    if (now_us - _window_us < kWindowUs) return;
    _busy = _frames >= kFrames ? _busy + 1 : 0;
    if (_busy) _last_busy_us = _last_us;
    if (_busy >= kWindows) _active = true;
    _frames = 0;
    _window_us = now_us;
  }

  bool active() const { return _active; }
  bool quiet(uint64_t now_us) const { return !_last_us || now_us - _last_us > kIdleUs; }

private:
  uint64_t _window_us = 0, _last_us = 0, _last_busy_us = 0;
  unsigned _frames = 0, _busy = 0;
  bool _active = false;
};

struct Phone {
  std::array<uint8_t, 6> mac{};
  awdl::PeerTxWindow window;
  TransferDetector transfer;
  uint64_t frames = 0;

  /* The phone's channel at `at`, or 0 when unknown. */
  uint8_t channel(Clock::time_point at) const {
    return window.valid(at) ? window.channels[entry(at)] : uint8_t{0};
  }

  /* Its channels in our own 16 entries; `window` must be valid. `our_entry` gives ours a
   * number of microseconds from `at`. The two are compared in the middle of the phone's
   * entry, so a small offset between the clocks does not flip the result. */
  template <class OurEntry>
  std::array<uint8_t, 16> on_our_clock(Clock::time_point at, OurEntry &&our_entry) const {
    const auto to_middle = std::chrono::duration_cast<std::chrono::microseconds>(
        window.eaw_period / 2 - since_anchor(at) % window.eaw_period);
    const unsigned shift = (our_entry(to_middle.count()) - entry(at)) & 15u;
    std::array<uint8_t, 16> out{};
    for (unsigned k = 0; k < 16; k++) out[k] = window.channels[(k - shift) & 15u];
    return out;
  }

private:
  Clock::duration since_anchor(Clock::time_point at) const {
    return at - window.sampled + (window.eaw_period - window.remaining);
  }
  unsigned entry(Clock::time_point at) const {
    return static_cast<unsigned>((window.slot + since_anchor(at) / window.eaw_period) % 16);
  }
};

/* The peers heard lately on any channel, each with its channel sequence and clock, and the
 * one to follow. */
class Phones {
public:
  static constexpr size_t kMax = 8;

  void note_action(const uint8_t mac[6], const uint8_t *frame, size_t len, Clock::time_point at,
                   uint64_t now_us) {
    Phone *p = find(mac);
    if (!p) {
      /* The oldest one goes, but not the followed one or one that moved data lately. */
      for (Phone &q : _phones) {
        if (q.frames && (&q == _followed || !q.transfer.quiet(now_us))) continue;
        if (!p || q.window.sampled < p->window.sampled) p = &q;
      }
      if (!p) return;
      *p = Phone{};
      std::memcpy(p->mac.data(), mac, 6);
    }
    p->window.note_frame(frame, len, at);
    p->frames++;
  }

  /* A unicast data frame from or to a peer. */
  void note_data(const uint8_t mac[6], uint64_t now_us) {
    if (Phone *p = find(mac)) p->transfer.note_frame(now_us);
  }

  /* Chooses the phone to follow: one with a transfer, else the one heard most. It stays until
   * it falls out of step or another one has a transfer and it has none. */
  void tick(Clock::time_point at, uint64_t now_us, bool with_station = false) {
    const Phone *best = nullptr;
    for (Phone &p : _phones) {
      p.transfer.tick(now_us, with_station);
      if (!p.window.valid(at)) continue;
      if (!best || rank(p) > rank(*best)) best = &p;
    }
    if (_followed && _followed->window.valid(at) &&
        (_followed->transfer.active() || !best->transfer.active()))
      return;
    _followed = best;
  }

  /* Null when none is in step. */
  const Phone *followed(Clock::time_point at) const {
    return _followed && _followed->window.valid(at) ? _followed : nullptr;
  }

private:
  static std::pair<bool, uint64_t> rank(const Phone &p) { return {p.transfer.active(), p.frames}; }

  Phone *find(const uint8_t mac[6]) {
    for (Phone &p : _phones)
      if (p.frames && std::memcmp(p.mac.data(), mac, 6) == 0) return &p;
    return nullptr;
  }

  std::array<Phone, kMax> _phones{};
  const Phone *_followed = nullptr;
};

/* Which of 16 entries name `ch`. */
inline std::array<uint8_t, 16> entries_on(const std::array<uint8_t, 16> &channels, uint8_t ch) {
  std::array<uint8_t, 16> out{};
  for (unsigned k = 0; k < 16; k++) out[k] = channels[k] == ch;
  return out;
}

/* Whether 149-161 may be used in this country: the regions of the service's UNII3_REGIONS
 * (radio_backends.rs). An unknown one is not. */
inline bool unii3_allowed(std::string country) {
  for (char &c : country)
    if (c >= 'a' && c <= 'z') c = static_cast<char>(c - 'a' + 'A');
  static constexpr const char *kRegions[] = {"TW", "CN", "HK", "MO", "US", "CA", "MX", "BR",
                                             "AR", "CL", "CO", "PE", "KR", "SG", "MY", "TH",
                                             "VN", "PH", "ID", "IN", "AU", "NZ"};
  for (const char *r : kRegions)
    if (country == r) return true;
  return false;
}

/* Channels the card could not be tuned to. One is tried again after a while: the reason may
 * have been a busy firmware. */
class RefusedChannels {
public:
  static constexpr uint64_t kForUs = 60000000;

  void add(uint8_t ch, uint64_t now_us) { _until_us[ch] = now_us + kForUs; }
  bool has(uint8_t ch, uint64_t now_us) const {
    const auto it = _until_us.find(ch);
    return it != _until_us.end() && now_us < it->second;
  }

private:
  std::map<uint8_t, uint64_t> _until_us;
};

/* Unicast frames for a peer that is not where the card is. They wait here instead of holding
 * up those behind them, and go back in front, so each peer's frames keep their order. */
template <class Frame>
class SetAside {
public:
  /* Moves the first frame of `q` here. True when the oldest one had to go for it. */
  bool take_front(std::deque<Frame> &q, size_t max) {
    _frames.push_back(std::move(q.front()));
    q.pop_front();
    if (_frames.size() <= max) return false;
    _frames.pop_front();
    return true;
  }
  void give_back(std::deque<Frame> &q) {
    for (; !_frames.empty(); _frames.pop_back()) q.push_front(std::move(_frames.back()));
  }

private:
  std::deque<Frame> _frames;
};

/* The channel to use beside AWDL's during a transfer, 0 for none: the one the phone names most
 * (as mtradio on the MT7925), not `refused` and in 149-161 only where `unii3`. A sequence that
 * stops naming `current` leaves its entries empty rather than turning the plan off. */
inline uint8_t second_channel(const Phone &p, uint8_t awdl_ch, uint8_t current,
                              const RefusedChannels &refused, uint64_t now_us, bool unii3) {
  if (awdl_ch <= 14) return 0;
  const auto usable = [&](uint8_t ch) {
    return !refused.has(ch, now_us) && ch != 165 && (ch < 149 || unii3); /* 165 has no 80 MHz */
  };
  awdl::PeerTxWindow w = p.window;
  for (uint8_t &ch : w.channels)
    if (ch != awdl_ch && !usable(ch)) ch = 0;
  uint8_t away[16];
  const uint8_t ch = w.secondary_5g_channel(awdl_ch, away);
  if (ch) return ch;
  return current && usable(current) ? current : uint8_t{0};
}

/* A plan with one router entry gets a second one half a sequence away. */
inline void keep_two_router_entries(uint8_t away[16]) {
  unsigned n = 0, last = 0;
  for (unsigned k = 0; k < 16; k++) {
    if (!away[k]) continue;
    n++;
    last = k;
  }
  if (n == 1) away[(last + 8) % 16] = 1;
}

/* A visit to the router outlasts its entry until the frames for the AP are out. */
class RouterStay {
public:
  static constexpr uint64_t kMaxUs = 15000;

  /* `planned`: an entry of the router's. `here`: the station may send, so the sleep frame has
   * not gone out. That frame is pending too: staying for it would wake the AP and start over. */
  bool longer(bool planned, bool on_channel, bool here, bool pending, uint64_t now_us) {
    if (planned || !on_channel) {
      _since_us = 0;
      return false;
    }
    if (!here || !pending) return false;
    if (!_since_us) _since_us = now_us;
    return now_us - _since_us < kMaxUs;
  }

private:
  uint64_t _since_us = 0;
};

/* Search for phones outside the normal idle plan. The service checks the gateway every
 * 15 s with a 1 s timeout. A continuous 1.2 s visit can hide every check indefinitely.
 * Cover complementary groups of four entries on two passes. Each pass spans a full
 * nominal sequence (16 x 64 TU) plus the entries split by its start and end. */
constexpr uint64_t kDiscoveryPassUs = 1200000;
inline bool discovery_on_router(uint64_t elapsed_us, unsigned entry, bool planned) {
  if (elapsed_us >= 2 * kDiscoveryPassUs) return planned;
  const bool second_pass = elapsed_us >= kDiscoveryPassUs;
  return ((entry & 4u) != 0) != second_pass;
}

inline uint64_t dwell_every_us(bool heard, uint64_t unheard_for_us) {
  if (heard) return 30000000;
  return unheard_for_us < 30000000 ? 5000000 : 15000000;
}

struct StationPlan {
  std::array<uint8_t, 16> away{}; /* our entries on the router's channel */
  std::array<uint8_t, 16> data{}; /* those where AWDL data goes out there */
  bool following = false, data_there = false;
};

/* The plan beside a station: `plan`, or the followed phone's sequence (`phone`, its channels
 * in our entries, or null). `moving`: AirDrop moves data. `second_ok`: AWDL data may use the
 * router's channel, and `second_now` whether it does. */
inline StationPlan station_plan(const uint8_t plan[16], const std::array<uint8_t, 16> *phone,
                                uint8_t awdl_ch, uint8_t router_ch, bool moving, bool second_ok,
                                bool second_now) {
  StationPlan r;
  std::memcpy(r.away.data(), plan, 16);
  if (!phone || awdl_ch <= 14) return r;
  unsigned on_awdl = 0, on_router = 0;
  for (uint8_t ch : *phone) {
    on_awdl += ch == awdl_ch;
    on_router += ch == router_ch;
  }
  /* A phone that never comes to AWDL's channel would keep us off it, where other phones look. */
  if (!on_awdl || on_awdl + on_router < 2) return r;
  if (moving) {
    /* Not on a radar channel. The router keeps two entries. */
    if (!second_ok || !awdl_plan::fixed_channel(router_ch) || on_awdl > 14 ||
        (on_router < 2 && !second_now))
      return r;
    r.data_there = true;
    r.data = entries_on(*phone, router_ch);
  } else if (on_awdl > 8) {
    return r; /* the router keeps half */
  }
  r.following = true;
  for (unsigned k = 0; k < 16; k++) r.away[k] = (*phone)[k] != awdl_ch;
  return r;
}

} // namespace awdl_follow
