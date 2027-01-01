// SPDX-License-Identifier: GPL-2.0-only
/* Small, testable policy for the station's host TX queue: whether frames may
 * leave the host now, and whether the radio main loop should treat the station
 * as busy. Keeping this pure makes the yield/pause and BA-teardown cases
 * testable without a card. */
#pragma once

#include <cstddef>
#include <cstdint>

namespace sta_tx {

inline constexpr unsigned kHostQueueLimit = 512;

inline bool can_send(bool running, bool yielded, bool paused) {
  return running && !yielded && !paused;
}

inline bool host_queue_full(unsigned queued) {
  return queued >= kHostQueueLimit;
}

inline bool pending(bool running, bool yielded, bool paused, bool host_queue, unsigned firmware_queue) {
  return can_send(running, yielded, paused) && (host_queue || firmware_queue > 0);
}

/* Control/signaling Ethernet frames (ARP, EAPOL, DHCP, DNS, ICMP/NDP, and small
 * TCP control packets) prioritized ahead of bulk uploads when _tx_wait fills. */
inline bool is_priority_eth(const uint8_t *f, size_t len) {
  if (!f || len < 14) return false;
  const uint16_t eth = static_cast<uint16_t>((unsigned(f[12]) << 8) | f[13]);
  if (eth == 0x0806 || eth == 0x888e) return true;
  if (eth == 0x0800 && len >= 34) {
    const size_t ihl = static_cast<size_t>(f[14] & 0x0f) * 4;
    if (ihl < 20 || 14 + ihl > len) return false;
    const uint16_t ip_len = static_cast<uint16_t>((unsigned(f[16]) << 8) | f[17]);
    const uint8_t proto = f[23];
    if (proto == 1) return true;
    if (proto == 6) return ip_len <= 96 || len <= 110;
    if (proto == 17 && 14 + ihl + 4 <= len) {
      const uint8_t *u = f + 14 + ihl;
      const uint16_t sp = static_cast<uint16_t>((unsigned(u[0]) << 8) | u[1]);
      const uint16_t dp = static_cast<uint16_t>((unsigned(u[2]) << 8) | u[3]);
      return sp == 53 || dp == 53 || sp == 67 || dp == 67 || sp == 68 || dp == 68;
    }
    return false;
  }
  if (eth == 0x86dd && len >= 54) {
    const uint8_t nh = f[20];
    if (nh == 58) return true;
    if (nh == 6) return len <= 130;
    if (nh == 17 && len >= 62) {
      const uint8_t *u = f + 54;
      const uint16_t sp = static_cast<uint16_t>((unsigned(u[0]) << 8) | u[1]);
      const uint16_t dp = static_cast<uint16_t>((unsigned(u[2]) << 8) | u[3]);
      return sp == 53 || dp == 53 || sp == 546 || dp == 546 || sp == 547 || dp == 547;
    }
  }
  return false;
}

/* STBC TX requires two active TX chains plus AP RX STBC capability (HT Cap
 * bits 8-9, VHT Cap bits 8-10). Setting STBC_MSK with a single TX chain
 * (e.g. Intel 9462 1x1, tx_ant=0x1) asserts UMAC on TLC_MNG_CONFIG_CMD (#336). */
inline bool allow_stbc_tx(uint8_t tx_ant, bool vht, uint16_t ap_ht_cap, uint32_t ap_vht_cap) {
  if ((tx_ant & 3u) != 3u) return false;
  return vht ? (((ap_vht_cap >> 8) & 7u) != 0) : (((ap_ht_cap >> 8) & 3u) != 0);
}

} // namespace sta_tx
