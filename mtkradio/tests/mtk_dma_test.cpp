// SPDX-License-Identifier: GPL-2.0-only
#include "mtk_dma_stop.h"
#include <cassert>
#include <map>
#include <vector>

struct Operation {
  char kind;
  uint32_t address, value;
  bool operator==(const Operation &) const = default;
};

struct Registers {
  bool idle;
  std::map<uint32_t, uint32_t> values;
  std::vector<Operation> operations;

  void check_reset(uint32_t address) {
    if (address != mtk::MT_WFDMA0_RST) return;
    assert((values[mtk::MT_WFDMA0_GLO_CFG_EXT0] & mtk::MT_WFDMA0_GLO_CFG_EXT0_CSR_TX_DMASHDL_EN) == 0);
    assert(values[mtk::MT_DMASHDL_SW_CONTROL] & mtk::MT_DMASHDL_DMASHDL_BYPASS);
  }
  void clear(uint32_t address, uint32_t mask) {
    check_reset(address);
    operations.push_back({'c', address, mask});
    values[address] &= ~mask;
  }
  void set(uint32_t address, uint32_t mask) {
    check_reset(address);
    operations.push_back({'s', address, mask});
    values[address] |= mask;
  }
  void wr(uint32_t address, uint32_t value) {
    operations.push_back({'w', address, value});
    values[address] = value;
  }
  bool poll_reg(uint32_t address, uint32_t mask, uint32_t want, unsigned timeout) {
    assert(address == mtk::MT_WFDMA0_GLO_CFG);
    assert(mask == (mtk::MT_WFDMA0_GLO_CFG_TX_DMA_BUSY | mtk::MT_WFDMA0_GLO_CFG_RX_DMA_BUSY));
    assert(want == 0 && timeout == 500);
    operations.push_back({'p', address, mask});
    return idle;
  }
};

int main() {
  using namespace mtk;
  for (bool idle : {false, true}) {
    for (bool force : {false, true}) {
      Registers regs{idle, {{MT_WFDMA0_GLO_CFG, 0xffffffffu},
                           {MT_WFDMA0_GLO_CFG_EXT0, 0xc0000040u},
                           {MT_DMASHDL_SW_CONTROL, 0x00000081u},
                           {MT_WFDMA0_RST, 0x00000130u}}, {}};
      const bool result = disable_wfdma(regs, force);
      assert(result == idle);
      if (!idle) {
        // A busy DMA engine must never reach scheduler or logic reset writes.
        assert(regs.operations.size() == 2);
        assert(regs.values[MT_WFDMA0_GLO_CFG_EXT0] == 0xc0000040u);
        assert(regs.values[MT_DMASHDL_SW_CONTROL] == 0x81u);
        assert(regs.values[MT_WFDMA0_RST] == 0x130u);
        continue;
      }
      assert(regs.values[MT_WFDMA0_GLO_CFG_EXT0] == 0xc0000000u);
      assert(regs.values[MT_DMASHDL_SW_CONTROL] == (0x81u | MT_DMASHDL_DMASHDL_BYPASS));
      assert(regs.values[MT_WFDMA0_RST] == 0x130u);
      assert(regs.values[MT_WFDMA0_GLO_CFG] & MT_WFDMA0_GLO_CFG_CLK_GAT_DIS);
      assert(regs.values[MT_WFDMA0_HOST_INT_ENA] == 0 && regs.values[MT_PCIE_MAC_INT_ENABLE] == 0);
      std::vector<Operation> tail(regs.operations.begin() + 4, regs.operations.end());
      std::vector<Operation> expected{
          {'c', MT_WFDMA0_GLO_CFG_EXT0, MT_WFDMA0_GLO_CFG_EXT0_CSR_TX_DMASHDL_EN},
          {'s', MT_DMASHDL_SW_CONTROL, MT_DMASHDL_DMASHDL_BYPASS}};
      if (force) {
        expected.push_back({'c', MT_WFDMA0_RST, MT_WFDMA0_RST_DMASHDL_ALL_RST | MT_WFDMA0_RST_LOGIC_RST});
        expected.push_back({'s', MT_WFDMA0_RST, MT_WFDMA0_RST_DMASHDL_ALL_RST | MT_WFDMA0_RST_LOGIC_RST});
      }
      assert(tail == expected);
    }
  }
}
