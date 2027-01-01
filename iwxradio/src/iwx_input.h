// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <cstddef>
#include <cstdint>

namespace iwx_input {
// Count bursts of small, data-bearing unicast frames only (#695). Use IP
// lengths rather than Ethernet padding; never inspect or retain user data.
constexpr uint64_t kFrames = 5;
inline bool small_data(const uint8_t *f, size_t n) {
  if (n < 14 || n > 256 || (f[0] & 1)) return false;
  const auto word = [](const uint8_t *p) { return unsigned(p[0]) * 256u + p[1]; };
  const auto *ip = f + 14;
  size_t hdr, bytes;
  uint8_t proto;
  if (word(f + 12) == 0x0800) {
    if (n < 34 || (ip[0] >> 4) != 4 || (word(ip + 6) & 0x3fff)) return false;
    hdr = (ip[0] & 15u) * 4;
    bytes = word(ip + 2);
    if (hdr < 20 || bytes < hdr || bytes > n - 14) return false;
    proto = ip[9];
  } else if (word(f + 12) == 0x86dd) {
    if (n < 54 || (ip[0] >> 4) != 6) return false;
    hdr = 40;
    bytes = hdr + word(ip + 4);
    if (bytes > n - 14) return false;
    proto = ip[6]; // Skip extension headers and fragments.
  } else {
    return false;
  }
  const auto *transport = ip + hdr;
  const size_t remaining = bytes - hdr;
  if (proto == 6 && remaining >= 20) {
    const size_t tcp = (transport[12] >> 4) * 4;
    return tcp >= 20 && remaining > tcp; // not a pure ACK
  }
  if (proto == 17 && remaining > 8 && word(transport + 4) == remaining) {
    return word(transport) != 5353 && word(transport + 2) != 5353;
  }
  return false;
}
} // namespace iwx_input
