// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include "airtime.h"

#include <cstdint>

namespace awdl {

/* Unicast data rate ladder: legacy 24, HT MCS 4, 5, 7 (20 MHz, 1 stream),
 * then VHT 80 MHz 2 streams MCS 4, 7 and 8 (with LDPC + SGI) while on 80 MHz.
 * Down after a window of 16 with over 20% failures (or immediately after 4
 * consecutive failures / an abandoned frame, #91), up after one with under 5%. */
constexpr uint8_t kRateMcs[7] = {0, 4, 5, 7, 4, 7, 8};
struct RateLadder : NdRate {
  void note(bool acked, bool wide80) { note_with_limit(acked, wide80 ? 7u : 4u); }
  /* up_div = the reciprocal of the failure rate it still climbs through: 20 is
   * "under 5%" (the default), 10 is "under 10%" for the one-stream card that
   * would otherwise sit in the gap between the climb and the drop rule. */
  void note_with_limit(bool acked, unsigned top, unsigned up_div = 20) {
    nd_rate(this, acked ? 1u : 0u, top, up_div);
  }
  /* A unicast data frame timed out across all retries: drop quickly so a
   * stalled link (e.g. TCP ACKs failing at VHT80 MCS 8, #91) recovers
   * immediately instead of waiting for 16 first-attempt frames. */
  void note_give_up() {
    nd_rate(this, 2, 0, 0);
  }
};

/* On 80 MHz with strong close-range RSSI from the peer's AWDL sync frames,
 * seed the rate ladder directly into VHT80 2SS (step 4 = MCS 4 at >= -54 dBm,
 * step 5 = MCS 7 at >= -46 dBm) so the very first transfer starts fast;
 * weak signal or 20/40 MHz keeps the conservative base_step. */
inline unsigned rssi_initial_rate_step(int dbm, bool wide80, unsigned base_step) {
  if (!wide80 || dbm <= -120) return base_step;
  unsigned want = base_step;
  if (dbm >= -46) want = 5u;
  else if (dbm >= -54) want = 4u;
  return want > base_step ? want : base_step;
}

/* Per-retry rate fallback (#91): when a unicast data frame (such as a TCP ACK)
 * fails at a high MCS, step down on retry 1 and fall back to robust Legacy 24
 * (step 0) on retry 2+ so brief SNR dips never stall a transfer into HTTP 408. */
inline unsigned retry_rate_step(unsigned current_step, unsigned attempts) {
  if (attempts == 0) return current_step;
  if (attempts == 1) return current_step > 2 ? current_step - 2 : 0u;
  return 0u;
}

} // namespace awdl
