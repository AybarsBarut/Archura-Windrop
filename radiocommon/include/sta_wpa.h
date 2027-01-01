// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include <cstdint>
#include <cstddef>
#include <cstring>
#include <vector>

namespace sta_wpa {
enum class Profile { None, WpaTkip, WpaCcmp, RsnTkip, RsnCcmpAllowTkipGroup };
constexpr bool wpa1(Profile p) { return p == Profile::WpaTkip || p == Profile::WpaCcmp; }
constexpr bool tkip(Profile p) { return p == Profile::WpaTkip || p == Profile::RsnTkip; }

// WPA vendor IE or RSN payload without the IE header. Only accept PSK and
// the pairwise cipher of the active association, never an inferred fallback.
inline bool matches(const std::vector<uint8_t> &ie, Profile p, uint8_t &group) {
  const bool vendor = wpa1(p);
  const uint8_t wpa[] = {0, 0x50, 0xf2, 1}, rsn[] = {0, 0x0f, 0xac};
  const auto *oui = vendor ? wpa : rsn;
  size_t pos = vendor ? 4 : 0;
  if (p == Profile::None || ie.size() < pos + 18 || (vendor && std::memcmp(ie.data(), wpa, 4)) ||
      ie[pos] != 1 || ie[pos + 1] != 0 || std::memcmp(ie.data() + pos + 2, oui, 3)) return false;
  group = ie[pos + 5];
  if (group != 2 && (group != 4 || tkip(p))) return false;
  pos += 6;
  const auto contains = [&](uint8_t type) {
    if (pos + 2 > ie.size()) return false;
    const size_t count = ie[pos] | (ie[pos + 1] << 8);
    pos += 2;
    if (!count || count > (ie.size() - pos) / 4) return false;
    bool found = false;
    for (size_t i = 0; i < count; ++i, pos += 4)
      if (!std::memcmp(ie.data() + pos, oui, 3) && ie[pos + 3] == type) found = true;
    return found;
  };
  if (!contains(tkip(p) ? 2 : 4) || !contains(2)) return false;
  if (pos == ie.size()) return true;
  if (pos + 2 > ie.size()) return false;
  return vendor ? pos + 2 == ie.size() : !(ie[pos] & 0x40); // no required PMF on legacy TKIP
}

inline std::vector<uint8_t> association(uint8_t group, uint8_t pair) {
  return {221, 22, 0, 0x50, 0xf2, 1, 1, 0, 0, 0x50, 0xf2, group, 1, 0,
          0, 0x50, 0xf2, pair, 1, 0, 0, 0x50, 0xf2, 2};
}

inline bool authenticated_ie(const uint8_t *data, size_t len, bool vendor, const std::vector<uint8_t> &expected) {
  bool seen = false;
  for (size_t pos = 0; pos + 2 <= len;) {
    const uint8_t id = data[pos], n = data[pos + 1];
    if (id == 221 && n == 0) break;
    pos += 2;
    if (n > len - pos) return false;
    if (vendor ? id == 221 && n >= 4 && !std::memcmp(data + pos, "\x00\x50\xf2\x01", 4) : id == 48) {
      if (seen || !n || n != expected.size() || std::memcmp(data + pos, expected.data(), n)) return false;
      seen = true;
    }
    pos += n;
  }
  return seen;
}
} // namespace sta_wpa
