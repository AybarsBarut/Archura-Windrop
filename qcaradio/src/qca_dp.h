// SPDX-License-Identifier: GPL-2.0-only
/* Minimal WCN7850 datapath ring setup (REO/TCL/WBM/CMEM) required before WMI_INIT
 * and subsequent RXDMA/TX management operation. Matches QcProbe QcDpSetup/QcDpPreInit
 * and Linux ath12k_dp_setup / ath12k_wifi7_hal_cc_config. */
#pragma once

#include "qca_bringup.h"

#include <cstdint>
#include <string>

namespace qca {

struct DpRing {
  const char *name = "";
  DmaRegion buf{};
  uint32_t ring_id = 0;
  uint32_t entry_dw = 0;
  uint32_t nent = 0;
  uint32_t r0 = 0;
  uint32_t r2 = 0;
  uint32_t shadow = 0;
  uint32_t hp = 0;
  uint32_t tp = 0;
  bool is_dst = false;
};

struct DpRuntime {
  static constexpr uint32_t kMaxRings = 24;
  static constexpr uint32_t kReoBase = 0x00A38000u;
  static constexpr uint32_t kTclBase = 0x00A44000u;
  static constexpr uint32_t kWbmBase = 0x00A34000u;
  static constexpr uint32_t kHalShadowBase = 0x8FCu;
  static constexpr uint32_t kNumSptPages = 64u * 4u + 24u; /* 280 pages (1.12 MiB) */

  DmaRegion rdp_buf{}; /* 256 x u32 writeback pointer slots indexed by ring_id */
  DmaRegion link_bank[3]{};
  DmaRegion spt_buf{};
  DpRing rings[kMaxRings]{};
  uint32_t ring_count = 0;
  uint32_t cmem_base = 0;
  bool common_ready = false;
  bool pre_init_ready = false;

  /* Called after CE init (before or right after HTC READY, before WMI_INIT). */
  bool setup_common(IQcaMmio &bus, IDmaHost &dma, uint32_t cmem_base_addr, uint64_t dma_limit,
                    std::string &error, const LogFn &log = {});

  /* Called after WMI SERVICE_READY/EXT/EXT2, immediately before WMI_INIT. */
  bool setup_pre_init(IQcaMmio &bus, IDmaHost &dma, uint64_t dma_limit, std::string &error,
                      const LogFn &log = {});

  volatile uint32_t *rdp_slot(uint32_t ring_id) const;
  DpRing *find_ring(uint32_t ring_id);
};

} // namespace qca
