// SPDX-License-Identifier: GPL-2.0-only
#pragma once
#include "sta_tx_policy.h"
#include <cstdint>

namespace ma_yield {

/* Give AWDL one uninterrupted host TX hold while the AP rings drain.
 * Wait for both STA rings to drain before sending the final PM=1 null so
 * in-flight PM=0 data or aggregate frames cannot wake the AP back up, and do
 * not commit firmware power save until PM=1 is accepted and both rings drain.
 * Limit a host-only turn to the duration of one Ma AP visit. */
constexpr uint64_t kVisitUS = 250000;
constexpr bool enabled(bool ma_gf, bool sta_yield, bool forced) {
  return ma_gf && sta_yield && !forced;
}

constexpr bool host_only(uint64_t now, uint64_t deadline, bool pm_sent,
                         unsigned queued, unsigned aggregated) {
  if (!pm_sent) return queued || aggregated;
  return deadline && now >= deadline && (queued || aggregated);
}

constexpr bool bounded_turn(uint64_t now, uint64_t deadline, bool pm_sent,
                            unsigned queued, unsigned aggregated) {
  return !pm_sent || host_only(now, deadline, pm_sent, queued, aggregated);
}

/* One TAP producer and one radio consumer. Reserve room even for frames
 * already in the mailbox when a pause starts. Each frame handed to the
 * station can add at most one entry to its host queue. */
constexpr uint64_t tap_limit(uint64_t consumed, unsigned buffered) {
  return consumed + (buffered < sta_tx::kHostQueueLimit ? sta_tx::kHostQueueLimit - buffered : 0);
}

} // namespace ma_yield
