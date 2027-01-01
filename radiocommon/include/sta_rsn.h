// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include <cstdint>

namespace sta_rsn {
// RSN cipher suite types (00-0f-ac). A 256-bit TK does not change the KCK/KEK.
enum class Pairwise : uint8_t { Other = 0, Tkip = 2, Ccmp128 = 4, Gcmp128 = 8, Gcmp256 = 9 };

// TKIP requires a separate, profile-bound negotiation. Never select it here.
constexpr Pairwise cipher(uint8_t type) {
  return type == 4 ? Pairwise::Ccmp128 : type == 8 ? Pairwise::Gcmp128 :
         type == 9 ? Pairwise::Gcmp256 : Pairwise::Other;
}
constexpr unsigned tk_len(Pairwise c) {
  return c == Pairwise::Other ? 0 : (c == Pairwise::Gcmp256 || c == Pairwise::Tkip) ? 32 : 16;
}
constexpr unsigned mic_len(Pairwise c) {
  return c == Pairwise::Ccmp128 ? 8 : c == Pairwise::Tkip ? 12 : 16;
}

inline Pairwise pairwise(const uint8_t *suites, unsigned count, bool prefer_256 = false) {
  auto result = Pairwise::Other;
  for (unsigned i = 0; i < count; ++i, suites += 4) {
    if (suites[0] != 0 || suites[1] != 0x0f || suites[2] != 0xac) continue;
    const auto c = cipher(suites[3]);
    if (prefer_256 && c == Pairwise::Gcmp256) return c;
    if (c == Pairwise::Ccmp128 || result == Pairwise::Other ||
        (c == Pairwise::Gcmp256 && result != Pairwise::Ccmp128)) result = c;
  }
  return result;
}
} // namespace sta_rsn
