// SPDX-License-Identifier: GPL-2.0-only
/* Pure user-mode MT7925/MT7902 peer maintenance, station recovery retry, and
 * background Wi-Fi scan policy helpers shared between radio_mt_main.cpp and
 * unit tests. */
#pragma once

#include <cctype>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <vector>

namespace mt_policy {

constexpr uint64_t kPeerIdleEvictUs = 45000000ull; /* 45 s */
constexpr uint64_t kBgScanQuietUs = 10000000ull;   /* 10 s after last unicast AWDL data */
constexpr uint64_t kStaAddRetryBaseUs = 500000ull; /* 500 ms -> 1 s -> 2 s -> 4 s -> 5 s, then 30 s */
constexpr uint64_t kStaAddRetryMaxUs = 5000000ull;
constexpr uint64_t kStaAddRetrySlowUs = 30000000ull;
constexpr unsigned kStaAddRetrySlowThreshold = 6;

enum class ScanCommand : uint8_t { None, Foreground, Background };

/* Parses "scan [SSID hex]" and "scan-bg [SSID hex]" stdin commands.
 * Must check "scan-bg" before "scan" because they share the "scan" prefix. */
inline ScanCommand parse_scan_command(const char *line, std::vector<uint8_t> &ssid) {
  ssid.clear();
  if (!line) return ScanCommand::None;
  ScanCommand kind = ScanCommand::None;
  const char *rest = nullptr;
  if (std::strncmp(line, "scan-bg", 7) == 0 && (line[7] == '\0' || line[7] == ' ')) {
    kind = ScanCommand::Background;
    rest = line + 7;
  } else if (std::strncmp(line, "scan", 4) == 0 && (line[4] == '\0' || line[4] == ' ')) {
    kind = ScanCommand::Foreground;
    rest = line + 4;
  } else {
    return ScanCommand::None;
  }
  for (const char *h = rest; *h;) {
    if (*h == ' ') {
      ++h;
      continue;
    }
    if (!std::isxdigit(static_cast<unsigned char>(h[0])) ||
        !std::isxdigit(static_cast<unsigned char>(h[1]))) {
      break;
    }
    const char b[3] = {h[0], h[1], 0};
    if (ssid.size() < 32) ssid.push_back(static_cast<uint8_t>(std::strtoul(b, nullptr, 16)));
    h += 2;
  }
  return kind;
}

/* Monotonic elapsed check that never underflows when `now_us < since_us`
 * (e.g. when a nested poll loop updates `since_us` after `now_us` was sampled). */
inline bool elapsed_at_least(uint64_t now_us, uint64_t since_us, uint64_t limit_us) {
  return since_us != 0 && now_us >= since_us && (now_us - since_us) >= limit_us;
}

inline bool peer_idle_expired(uint64_t last_active_us, uint64_t now_us,
                              uint64_t idle_us = kPeerIdleEvictUs) {
  return elapsed_at_least(now_us, last_active_us, idle_us);
}

/* A background 5 GHz scan sweeps ~25 channels (~10 s off AWDL). Yield whenever
 * unicast AirDrop data is queued, inflight, pending retry, or recently active. */
inline bool awdl_busy_for_bg_scan(uint64_t now_us, uint64_t last_awdl_data_us, bool data_queued,
                                  unsigned inflight_unicast, size_t retries_queued,
                                  uint64_t quiet_us = kBgScanQuietUs) {
  if (data_queued || inflight_unicast > 0 || retries_queued > 0) return true;
  if (last_awdl_data_us == 0) return false;
  if (now_us < last_awdl_data_us) return true;
  return (now_us - last_awdl_data_us) < quiet_us;
}

/* Bounded exponential backoff for retrying a transiently failed `sta_add()` so
 * a single firmware command timeout never locks a peer permanently on fixed-rate
 * ALTX fallback (~230 KB/s). */
struct StaAddRetry {
  unsigned fail_count = 0;
  uint64_t retry_after_us = 0;

  uint64_t cooldown_us() const {
    if (fail_count == 0) return 0;
    if (fail_count >= kStaAddRetrySlowThreshold) return kStaAddRetrySlowUs;
    const unsigned shift = fail_count > 4 ? 4u : (fail_count - 1u);
    const uint64_t raw = kStaAddRetryBaseUs << shift;
    return raw < kStaAddRetryMaxUs ? raw : kStaAddRetryMaxUs;
  }

  bool in_slow_backoff() const { return fail_count >= kStaAddRetrySlowThreshold; }

  bool can_retry(uint64_t now_us) const { return now_us >= retry_after_us; }

  void note_failed(uint64_t now_us) {
    if (fail_count < kStaAddRetrySlowThreshold) ++fail_count;
    retry_after_us = now_us + cooldown_us();
  }

  void note_ok() {
    fail_count = 0;
    retry_after_us = 0;
  }
};

/* Returns the most recent PM=1 timestamp among peers that currently have
 * inflight WCID frames, so an unrelated nearby peer's PM=1 frame never
 * lowers the stall-flush threshold of the active transfer peer. */
template <typename PeerRange, typename InflightMap>
inline uint64_t latest_inflight_pm_us(const PeerRange &peers,
                                      const InflightMap &inflight_wcid) {
  uint64_t latest = 0;
  for (const auto &kv : inflight_wcid) {
    const uint8_t wcid = kv.second;
    if (wcid == 0) continue;
    for (const auto &p : peers) {
      if (p.wcid == wcid && p.last_pm_us > latest) latest = p.last_pm_us;
    }
  }
  return latest;
}

} // namespace mt_policy
