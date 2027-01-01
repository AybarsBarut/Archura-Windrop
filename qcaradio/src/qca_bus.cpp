// SPDX-License-Identifier: GPL-2.0-only
#include "qca_bus.h"
#include "qca_regs.h"

#include "proxy.h"

#include <chrono>
#include <cstdio>
#include <thread>
#include <vector>

namespace qca {

namespace {
constexpr uint8_t kOpRead = 0;
constexpr uint8_t kOpWrite = 1;
constexpr uint8_t kOpSetBits = 2;
constexpr uint8_t kOpClearBits = 3;
} // namespace

RegProxyBus::RegProxyBus(RegProxy &proxy) : _proxy(proxy) {}

uint32_t RegProxyBus::bar_len() const { return _proxy.bar_len(); }

bool RegProxyBus::read32(uint32_t soc_addr, uint32_t &out) {
  uint32_t bar_off = 0, win_val = 0;
  bool needs_win = false;
  if (!translate_soc_addr(soc_addr, _proxy.bar_len(), bar_off, needs_win, win_val)) return false;

  if (!needs_win) {
    out = _proxy.read32(bar_off);
    return !_proxy.failed();
  }

  std::vector<RegOp> ops;
  if (!_win_valid || _last_win != win_val) {
    ops.push_back({kWindowRegAddress, win_val, kOpWrite});
    ops.push_back({kWindowRegAddress, 0u, kOpRead}); /* flush write */
  }
  ops.push_back({bar_off, 0u, kOpRead});
  if (!_proxy.batch(ops) || _proxy.failed()) {
    _win_valid = false;
    return false;
  }
  _last_win = win_val;
  _win_valid = true;
  out = ops.back().value;
  return true;
}

bool RegProxyBus::write32(uint32_t soc_addr, uint32_t value) {
  uint32_t bar_off = 0, win_val = 0;
  bool needs_win = false;
  if (!translate_soc_addr(soc_addr, _proxy.bar_len(), bar_off, needs_win, win_val)) return false;

  if (!needs_win) return _proxy.write32(bar_off, value);

  std::vector<RegOp> ops;
  if (!_win_valid || _last_win != win_val) {
    ops.push_back({kWindowRegAddress, win_val, kOpWrite});
    ops.push_back({kWindowRegAddress, 0u, kOpRead}); /* flush write */
  }
  ops.push_back({bar_off, value, kOpWrite});
  if (!_proxy.batch(ops) || _proxy.failed()) {
    _win_valid = false;
    return false;
  }
  _last_win = win_val;
  _win_valid = true;
  return true;
}

bool RegProxyBus::arm_close_ops() {
  /* Replay MHI reset + global reset pulse if the user-mode handle closes or crashes,
   * preventing the card from continuing to DMA into freed host pages without leaving
   * PCIE_SOC_GLOBAL_RESET latched high (which can cause qcwlan CM_PROB_FAILED_START). */
  const std::vector<RegOp> close_ops = {
      {kPcieTxVecDb, 0u, kOpWrite},
      {kPcieRxVecDb, 0u, kOpWrite},
      {kMhiCtrl, kMhiCtrlResetBit, kOpSetBits},
      {kPcieSocGlobalReset, 1u, kOpSetBits},
      {kPcieSocGlobalReset, 1u, kOpClearBits},
  };
  return _proxy.set_close_ops(close_ops);
}

bool RegProxyBus::disarm_close_ops() { return _proxy.set_close_ops({}); }

void RegProxyBus::sleep_ms(uint32_t ms) {
  std::this_thread::sleep_for(std::chrono::milliseconds(ms));
}

uint64_t RegProxyBus::now_ms() const {
  using namespace std::chrono;
  return static_cast<uint64_t>(duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count());
}

bool RegProxyBus::probe_identity(uint32_t &hw_version, uint32_t &bhi_off, std::string &error) {
  if (_proxy.bar_len() < kMinBarBytes) {
    error = "BAR0 length " + std::to_string(_proxy.bar_len()) + " is below WCN7850 minimum (2 MiB)";
    return false;
  }
  if (!read32(kMhiBhiOff, bhi_off) || bhi_off == 0u || bhi_off == 0xFFFFFFFFu ||
      bhi_off + 0x100u > _proxy.bar_len() || bhi_off >= kWindowStart) {
    error = "invalid BHIOFF register value";
    return false;
  }
  if (!read32(kTcsrSocHwVersion, hw_version) || hw_version == 0xFFFFFFFFu) {
    error = "failed to read TCSR_SOC_HW_VERSION over windowed BAR0";
    return false;
  }
  return true;
}

SwResetReport sw_reset_power_on(IQcaMmio &bus, uint32_t pbl_timeout_ms) {
  SwResetReport r;
  if (bus.bar_len() < kMinBarBytes) {
    r.error = "BAR0 smaller than 2 MiB";
    return r;
  }

  /* 1. Enable LTSSM. */
  if (!bus.read32(kPcieParfLtssm, r.ltssm)) {
    r.error = "read PCIE_PARF_LTSSM failed";
    return r;
  }
  for (uint32_t i = 0; r.ltssm != kParfLtssmValue && i < 5; ++i) {
    if (r.ltssm == 0xFFFFFFFFu) bus.sleep_ms(5);
    if (!bus.write32(kPcieParfLtssm, kParfLtssmValue) || !bus.read32(kPcieParfLtssm, r.ltssm)) {
      r.error = "write/read PCIE_PARF_LTSSM failed";
      return r;
    }
  }

  /* 2. Assert GCC PCIe hot reset bit, clear interrupts and QFPROM blow power. */
  if (!bus.read32(kGccPcieHotRst, r.hot_rst) ||
      !bus.write32(kGccPcieHotRst, r.hot_rst | kGccPcieHotRstVal) ||
      !bus.read32(kGccPcieHotRst, r.hot_rst)) {
    r.error = "GCC_PCIE_HOT_RST update failed";
    return r;
  }
  bus.sleep_ms(5);

  if (!bus.write32(kPcieIntAllClear, 0xFFFFFFFFu)) {
    r.error = "PCIE_INT_ALL_CLEAR failed";
    return r;
  }

  uint32_t pwr = 0;
  if (!bus.read32(kWlaonQfpromPwrCtrl, pwr) ||
      !bus.write32(kWlaonQfpromPwrCtrl, pwr & ~kQfpromPwrCtrlVdd4Blow)) {
    r.error = "WLAON_QFPROM_PWR_CTRL update failed";
    return r;
  }

  /* 3. Clear vector doorbells/statuses. */
  if (!bus.write32(kPcieTxVecDb, 0) || !bus.write32(kPcieTxVecStatus, 0) ||
      !bus.write32(kPcieRxVecDb, 0) || !bus.write32(kPcieRxVecStatus, 0)) {
    r.error = "clearing vector registers failed";
    return r;
  }

  /* 4. Clear warm-boot entry & latch read-clear reset cause. */
  bus.read32(kPcieQ6CookieAddr, r.q6_cookie);
  bus.read32(kWlaonWarmSwEntry, r.warm_sw_entry_before);
  bus.sleep_ms(10);
  if (!bus.write32(kWlaonWarmSwEntry, 0)) {
    r.error = "clearing WLAON_WARM_SW_ENTRY failed";
    return r;
  }
  bus.sleep_ms(10);
  bus.read32(kWlaonWarmSwEntry, r.warm_sw_entry_after);
  bus.read32(kWlaonSocResetCause, r.reset_cause);

  /* 5. Pulse PCIE_SOC_GLOBAL_RESET. */
  uint32_t greset = 0;
  if (!bus.read32(kPcieSocGlobalReset, greset) || !bus.write32(kPcieSocGlobalReset, greset | 1u)) {
    r.error = "asserting PCIE_SOC_GLOBAL_RESET failed";
    return r;
  }
  uint32_t flush = 0;
  bus.read32(kPcieSocGlobalReset, flush);
  bus.sleep_ms(10);
  if (!bus.write32(kPcieSocGlobalReset, greset & ~1u) ||
      !bus.read32(kPcieSocGlobalReset, r.soc_global_reset_after)) {
    r.error = "deasserting PCIE_SOC_GLOBAL_RESET failed";
    return r;
  }
  bus.sleep_ms(10);
  bus.read32(kPcieSocGlobalReset, r.soc_global_reset_after);
  if (r.soc_global_reset_after == 0xFFFFFFFFu) {
    r.error = "PCIe link dropped after SOC_GLOBAL_RESET";
    return r;
  }

  /* 6. Trigger MHI CTRL reset and clear BHI_INTVEC. */
  bus.read32(kMhiStatus, r.mhi_status_after_reset);
  if (!bus.write32(kMhiCtrl, kMhiCtrlResetBit)) {
    r.error = "writing MHICTRL reset failed";
    return r;
  }
  bus.sleep_ms(10);

  if (!bus.read32(kMhiBhiOff, r.bhi_off) || r.bhi_off == 0u || r.bhi_off == 0xFFFFFFFFu ||
      r.bhi_off + 0x100u > bus.bar_len() || r.bhi_off >= kWindowStart) {
    r.error = "invalid BHIOFF after reset";
    return r;
  }
  if (!bus.write32(r.bhi_off + kBhiIntVec, 0u)) {
    r.error = "clearing BHI_INTVEC failed";
    return r;
  }

  /* 7. Poll BHI_EXECENV until PBL (0). */
  const uint64_t t0 = bus.now_ms();
  for (;;) {
    if (!bus.read32(r.bhi_off + kBhiExecEnv, r.exec_env)) {
      r.error = "reading BHI_EXECENV failed";
      return r;
    }
    if (r.exec_env == 0u) {
      r.ok = true;
      return r;
    }
    if (bus.now_ms() - t0 >= pbl_timeout_ms) {
      r.error = "timed out waiting for PBL (BHI_EXECENV != 0)";
      return r;
    }
    bus.sleep_ms(10);
  }
}

} // namespace qca
