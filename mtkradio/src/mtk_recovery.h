// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "mtk_regs.h"

namespace mtk {

enum class RecoveryCleanup { Verified, RegisterIo, Unreadable, DmaActive, CloseOpsFailed };

// A readable chip ID alone cannot establish a safe hand-back after failed
// cleanup. Do not disarm the emergency operations while DMA may still run.
template <class Registers>
RecoveryCleanup check_recovery_dma(Registers &regs) {
  const uint32_t dma = regs.dma_config();
  if (regs.failed()) return RecoveryCleanup::RegisterIo;
  if (dma == 0xffffffffu || dma == 0xdeadfeedu) return RecoveryCleanup::Unreadable;
  constexpr uint32_t active = MT_WFDMA0_GLO_CFG_TX_DMA_EN | MT_WFDMA0_GLO_CFG_RX_DMA_EN |
                              MT_WFDMA0_GLO_CFG_TX_DMA_BUSY | MT_WFDMA0_GLO_CFG_RX_DMA_BUSY;
  if (dma & active) return RecoveryCleanup::DmaActive;
  return RecoveryCleanup::Verified;
}

template <class Registers>
RecoveryCleanup verify_recovery_cleanup(Registers &regs) {
  const auto dma = check_recovery_dma(regs);
  if (dma != RecoveryCleanup::Verified) return dma;
  if (!regs.clear_close_ops() || regs.failed()) return RecoveryCleanup::CloseOpsFailed;
  return RecoveryCleanup::Verified;
}

} // namespace mtk
