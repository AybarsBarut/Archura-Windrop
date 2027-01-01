// SPDX-License-Identifier: GPL-2.0-only
/* Wi-Fi list rules the radio daemons share, apart from the radio so they can be
 * checked without one. */
#pragma once
#include "airtime.h"
#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <string>

namespace wifi_scan {

/* A hidden network's beacon names itself with no bytes, or with zero bytes. Its
 * answer to a probe for it carries the name: the next beacon must not wipe that
 * out, or the network is never found (#503). */
inline void note_ssid(std::string &name, const uint8_t *ssid, size_t len) {
  if (len > 32 || std::all_of(ssid, ssid + len, [](uint8_t c) { return c == 0; })) return;
  name.assign(reinterpret_cast<const char *>(ssid), len);
}

/* A scan takes the radio off the access point's channel. One started while the
 * station is joining made every authentication go unanswered (#503), so it waits
 * for the join and the first seconds after it (DHCP), but never longer than this. */
constexpr uint64_t kJoinHoldUS = 10000000;
constexpr uint64_t kSettleUS = 3000000;

inline bool must_wait(bool joining, bool running, uint64_t running_for_us, uint64_t asked_for_us,
                      bool background = false, uint64_t idle_us = UINT64_MAX) {
  if (asked_for_us >= kJoinHoldUS) return false;
  return joining || (running && running_for_us < kSettleUS) ||
         nd_defer_scan(background, asked_for_us, idle_us);
}

} // namespace wifi_scan
