// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include <cstdint>

// ABI only. All policy calculations live in radiocommon/src/airtime.rs.
struct NdRate {
  uint32_t step = 0, ok = 0, failed = 0, consec_fail = 0;
  uint32_t ups = 0, downs = 0, probation = 0;
};
static_assert(sizeof(NdRate) == 7 * sizeof(uint32_t));
extern "C" {
void nd_rate(NdRate *, uint32_t, uint32_t, uint32_t);
uint64_t nd_retry_us(uint32_t, uint32_t);
uint32_t nd_air_budget(uint64_t, uint32_t);
uint32_t nd_agg_depth(uint32_t, uint64_t, uint32_t, uint32_t);
uint64_t nd_drain_us(uint32_t);
uint32_t nd_phase(const uint8_t *, const uint32_t *, uint8_t, uint32_t);
bool nd_asleep(uint32_t, uint64_t);
bool nd_ba_expired(uint64_t, uint64_t, uint64_t);
uint64_t nd_reorder_wait(uint32_t, uint32_t);
bool nd_acked(uint32_t, uint32_t, uint8_t, uint32_t);
uint64_t nd_ap_pause(bool, bool, uint64_t, uint64_t);
bool nd_defer_scan(bool, uint64_t, uint64_t);
bool nd_batch_ready(uint32_t, uint32_t, uint32_t);
bool nd_ring_fits(uint32_t, uint32_t, uint32_t);
}
