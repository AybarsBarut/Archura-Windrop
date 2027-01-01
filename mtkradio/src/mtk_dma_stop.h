// SPDX-License-Identifier: GPL-2.0-only
#pragma once

#include "mtk_regs.h"

namespace mtk {

// Match mt792x_dma_disable: the scheduler must be disabled and bypassed before
// its reset is asserted. Register access also works with an offline test backend.
template <class Registers>
bool disable_wfdma(Registers &regs, bool force) {
  regs.clear(MT_WFDMA0_GLO_CFG,
             MT_WFDMA0_GLO_CFG_TX_DMA_EN | MT_WFDMA0_GLO_CFG_RX_DMA_EN |
                 MT_WFDMA0_GLO_CFG_CSR_DISP_BASE_PTR_CHAIN_EN | MT_WFDMA0_GLO_CFG_OMIT_TX_INFO |
                 MT_WFDMA0_GLO_CFG_OMIT_RX_INFO | MT_WFDMA0_GLO_CFG_OMIT_RX_INFO_PFET2);
  if (!regs.poll_reg(MT_WFDMA0_GLO_CFG,
                     MT_WFDMA0_GLO_CFG_TX_DMA_BUSY | MT_WFDMA0_GLO_CFG_RX_DMA_BUSY, 0, 500))
    return false;

  regs.wr(MT_WFDMA0_HOST_INT_ENA, 0);
  regs.wr(MT_PCIE_MAC_INT_ENABLE, 0);
  regs.clear(MT_WFDMA0_GLO_CFG_EXT0, MT_WFDMA0_GLO_CFG_EXT0_CSR_TX_DMASHDL_EN);
  regs.set(MT_DMASHDL_SW_CONTROL, MT_DMASHDL_DMASHDL_BYPASS);
  if (force) {
    regs.clear(MT_WFDMA0_RST, MT_WFDMA0_RST_DMASHDL_ALL_RST | MT_WFDMA0_RST_LOGIC_RST);
    regs.set(MT_WFDMA0_RST, MT_WFDMA0_RST_DMASHDL_ALL_RST | MT_WFDMA0_RST_LOGIC_RST);
  }
  return true;
}

} // namespace mtk
