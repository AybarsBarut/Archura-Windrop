// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include <cstdint>

namespace mtk {

// Scans and the station beacon wait use the same radio. A timeout means the
// firmware state is unknown, not that the requested transition succeeded.
class ScopedSniffer {
 public:
  bool due(bool want, uint64_t now_us) const {
    if (confirmed_) return enabled_ != want;
    return want != requested_ || (failures_ < 3 && now_us >= retry_us_);
  }

  void result(bool want, bool ok, uint64_t now_us) {
    if (requested_ != want || ok) failures_ = 0;
    requested_ = want;
    confirmed_ = ok;
    if (ok) {
      enabled_ = want;
    } else {
      ++failures_;
      retry_us_ = now_us + 500000;
    }
  }

  bool off() const { return confirmed_ && !enabled_; }

 private:
  bool confirmed_ = true, requested_ = false, enabled_ = false;
  unsigned failures_ = 0;
  uint64_t retry_us_ = 0;
};

} // namespace mtk
