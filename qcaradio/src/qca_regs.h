// SPDX-License-Identifier: GPL-2.0-only
/* Qualcomm WCN7850 (FastConnect 7800, PCI 17CB:1107) register & constant map.
 * Cross-checked against Linux ath12k (BSD-3-Clause-Clear), QcProbe-Win10-WCN785
 * (commit 1841fbea, BSD-3-Clause-Clear), and wcn7850-win10-driver (commit 891880ba, ISC). */
#pragma once

#include <cstdint>

namespace qca {

constexpr uint16_t kVendorQualcomm = 0x17CB;
constexpr uint16_t kDeviceWcn7850 = 0x1107;
constexpr uint32_t kMinBarBytes = 0x200000u; /* 2 MiB BAR0 aperture */

/* BAR0 dynamic 512 KiB register window (for SoC addresses >= 0x80000). */
constexpr uint32_t kWindowRegAddress = 0x310Cu;
constexpr uint32_t kWindowEnableBit = 0x40000000u;
constexpr uint32_t kWindowStart = 0x80000u;
constexpr uint32_t kWindowRangeMask = 0x7FFFFu;
constexpr uint32_t kWindowValueShift = 19u;
constexpr uint32_t kWindowValueMask = 0x3Fu;
constexpr uint32_t kMaxWindowedAddr = ((kWindowValueMask + 1u) << kWindowValueShift) - 1u;

/* Direct BAR0 MHI registers (offset 0x00..0xA4). */
constexpr uint32_t kMhiRegLen = 0x00u;
constexpr uint32_t kMhiVer = 0x08u;
constexpr uint32_t kMhiCfg = 0x10u;
constexpr uint32_t kMhiChDbOff = 0x18u;
constexpr uint32_t kMhiErDbOff = 0x20u;
constexpr uint32_t kMhiBhiOff = 0x28u;
constexpr uint32_t kMhiBhieOff = 0x2Cu;
constexpr uint32_t kMhiDebugOff = 0x30u;
constexpr uint32_t kMhiCtrl = 0x38u;
constexpr uint32_t kMhiStatus = 0x48u;
constexpr uint32_t kMhiCcabapLow = 0x58u;
constexpr uint32_t kMhiCcabapHigh = 0x5Cu;
constexpr uint32_t kMhiEcabapLow = 0x60u;
constexpr uint32_t kMhiEcabapHigh = 0x64u;
constexpr uint32_t kMhiCrcbapLow = 0x68u;
constexpr uint32_t kMhiCrcbapHigh = 0x6Cu;
constexpr uint32_t kMhiCrdbLow = 0x70u;
constexpr uint32_t kMhiCtrlBaseLow = 0x80u;
constexpr uint32_t kMhiCtrlBaseHigh = 0x84u;
constexpr uint32_t kMhiCtrlLimitLow = 0x88u;
constexpr uint32_t kMhiCtrlLimitHigh = 0x8Cu;
constexpr uint32_t kMhiDataBaseLow = 0x98u;
constexpr uint32_t kMhiDataBaseHigh = 0x9Cu;
constexpr uint32_t kMhiDataLimitLow = 0xA0u;
constexpr uint32_t kMhiDataLimitHigh = 0xA4u;

constexpr uint32_t kMhiCtrlResetBit = 0x2u;
constexpr uint32_t kMhiStatusReadyBit = 0x1u;
constexpr uint32_t kMhiStatusSysErrBit = 0x4u;
constexpr uint32_t kMhiDevWakeDb = 127u;

/* BHI vector doorbell/status registers in BAR0 direct space. */
constexpr uint32_t kPcieTxVecDb = 0x360u;
constexpr uint32_t kPcieTxVecStatus = 0x368u;
constexpr uint32_t kPcieRxVecDb = 0x394u;
constexpr uint32_t kPcieRxVecStatus = 0x39Cu;

/* BHI offsets relative to kMhiBhiOff. */
constexpr uint32_t kBhiVerMinor = 0x00u;
constexpr uint32_t kBhiVerMajor = 0x04u;
constexpr uint32_t kBhiImgAddrLow = 0x08u;
constexpr uint32_t kBhiImgAddrHigh = 0x0Cu;
constexpr uint32_t kBhiImgSize = 0x10u;
constexpr uint32_t kBhiImgTxDb = 0x18u;
constexpr uint32_t kBhiIntVec = 0x20u;
constexpr uint32_t kBhiExecEnv = 0x28u;
constexpr uint32_t kBhiStatus = 0x2Cu;
constexpr uint32_t kBhiErrCode = 0x30u;
constexpr uint32_t kBhiSerialNum = 0x40u;

/* SoC / PCIe reset registers (ath12k_pci_sw_reset values for WCN7850). */
constexpr uint32_t kPcieSocGlobalReset = 0x3008u;
constexpr uint32_t kTcsrSocHwVersion = 0x01B00000u;
constexpr uint32_t kPcieParfLtssm = 0x01E081B0u;
constexpr uint32_t kParfLtssmValue = 0x111u;
constexpr uint32_t kPcieIntAllClear = 0x01E08228u;
constexpr uint32_t kGccPcieHotRst = 0x01E40304u;
constexpr uint32_t kGccPcieHotRstVal = 0x10u;
constexpr uint32_t kWlaonQfpromPwrCtrl = 0x01F8031Cu;
constexpr uint32_t kQfpromPwrCtrlVdd4Blow = 0x4u;
constexpr uint32_t kPcieQ6CookieAddr = 0x01F80500u;
constexpr uint32_t kWlaonWarmSwEntry = 0x01F80504u;
constexpr uint32_t kWlaonSocResetCause = 0x01F8060Cu;

/* Firmware & memory limits. */
constexpr uint32_t kSblSize = 512u * 1024u;
constexpr uint32_t kBhieSegLen = 512u * 1024u;
constexpr uint32_t kRddmSize = 0x780000u; /* 7.5 MiB */
constexpr uint32_t kDelayedMemChunkLimit = 512u * 1024u; /* WCN7850 hw2.0 fallback threshold */
constexpr uint64_t kDma32Limit = 1ULL << 32; /* 4 GiB coherent limit */
constexpr uint64_t kDma36Limit = 1ULL << 36; /* 64 GiB streaming limit (ath12k patch) */

/* Compute window selector and BAR0 offset for a SoC register address. */
inline bool translate_soc_addr(uint32_t soc_addr, uint32_t bar_len, uint32_t &bar_off,
                               bool &needs_window, uint32_t &win_reg_val) {
  if ((soc_addr & 3u) != 0) return false;
  if (soc_addr < kWindowStart) {
    if (static_cast<uint64_t>(soc_addr) + 4u > bar_len) return false;
    bar_off = soc_addr;
    needs_window = false;
    win_reg_val = 0;
    return true;
  }
  if (soc_addr > kMaxWindowedAddr) return false;
  const uint32_t window = (soc_addr >> kWindowValueShift) & kWindowValueMask;
  const uint32_t mapped = kWindowStart + (soc_addr & kWindowRangeMask);
  if (static_cast<uint64_t>(mapped) + 4u > bar_len) return false;
  bar_off = mapped;
  needs_window = true;
  win_reg_val = kWindowEnableBit | window;
  return true;
}

} // namespace qca
