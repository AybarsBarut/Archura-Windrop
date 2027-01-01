// SPDX-License-Identifier: GPL-2.0-only
#pragma once

namespace mtk {

enum class ScanVisit { Start, Probe, Station, Awdl, Done };

// A connected station must be serviced between probe channels. Visiting only
// AWDL for a whole scan left the AP without traffic for 14 s and it deauthenticated
// the station. Keep AWDL visits after every three probes as well.
inline ScanVisit next_scan_visit(ScanVisit previous, bool connected, bool first,
                                 bool probes_done, unsigned probes_since_awdl) {
  if (connected && (previous == ScanVisit::Probe ||
                    (previous == ScanVisit::Start && first && !probes_done)))
    return ScanVisit::Station;
  if (probes_done) return ScanVisit::Done;
  if (previous != ScanVisit::Awdl && probes_since_awdl >= 3)
    return ScanVisit::Awdl;
  return ScanVisit::Probe;
}

} // namespace mtk
