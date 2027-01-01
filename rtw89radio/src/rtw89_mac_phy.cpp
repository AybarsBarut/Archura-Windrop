// SPDX-License-Identifier: BSD-3-Clause OR GPL-2.0-only
#include "rtw89_mac_phy.h"

#include "rtw89_regs.h"

#include <algorithm>
#include <array>
#include <bit>
#include <chrono>
#include <cstring>
#include <thread>
#include <vector>

namespace rtw89::mac {
namespace {
using namespace rtw89_regs;
using namespace std::chrono_literals;

constexpr std::uint32_t R_FEN_RST_ENABLE = 0x0084;
constexpr std::uint32_t R_AFE_CTRL1 = 0x0024;
constexpr std::uint32_t R_CMAC_CK_EN = 0x10004;
constexpr std::uint32_t R_CMAC_FUNC_EN = 0x10000;
constexpr std::uint32_t R_CMAC0_RX_FLTR_OPT = 0x11420;
constexpr std::uint32_t R_CMAC0_CTRL_FLTR = 0x11424;
constexpr std::uint32_t R_CMAC0_MGNT_FLTR = 0x11428;
constexpr std::uint32_t R_CMAC0_DATA_FLTR = 0x1142c;
constexpr std::uint32_t R_CMAC0_ADDR_CAM_CTRL = 0x11434;
constexpr std::uint32_t R_CMAC0_PLCP_HDR_FLTR = 0x11404;
constexpr std::uint32_t R_CMAC0_RCR = 0x11400;
constexpr std::uint32_t R_MPDU_PROC = 0x9c00;
constexpr std::uint32_t R_CUT_AMSDU_CTRL = 0x9c94;
constexpr std::uint32_t R_HDR_SHCUT_SETTING = 0x9b00;
constexpr std::uint32_t R_RX_HDRTRNS = 0x9cc0;
constexpr std::uint32_t R_BE_LTR_CTRL_0 = 0x8410;
constexpr std::uint32_t R_BE_LTR_CFG_0 = 0x8414;
constexpr std::uint32_t R_BE_LTR_CFG_1 = 0x8418;
constexpr std::uint32_t R_BE_LTR_DECISION_CTRL_V1 = 0x3610;
constexpr std::uint32_t R_BE_LTR_LATENCY_IDX0_V1 = 0x3614;
constexpr std::uint32_t R_BE_LTR_LATENCY_IDX1_V1 = 0x3618;
constexpr std::uint32_t R_BE_LTR_LATENCY_IDX3_V1 = 0x3620;
constexpr std::uint32_t R_BE_PCIE_MIT0_TMR = 0x3330;
constexpr std::uint32_t R_BE_PCIE_MIT0_CNT = 0x3334;
constexpr std::uint32_t R_BE_HW_PPDU_STATUS = 0x9c30;
constexpr std::uint32_t R_BE_PPDU_STAT = 0x11440;
constexpr std::uint32_t R_BE_DRV_INFO_OPTION = 0x11470;

constexpr std::uint32_t FEN_CMAC0 = 1u << 16;
constexpr std::uint32_t FEN_BB_IP_RSTN = 1u << 1;
constexpr std::uint32_t FEN_BBPLAT_RSTB = 1u;
constexpr std::uint32_t FEN_ISO_CMAC0 = 1u << 24;
constexpr std::uint32_t AFE_CMAC0_ALL_EN = 0x1f000000u;
constexpr std::uint32_t CMAC_CK_EN = (1u << 30) | (1u << 8) | (1u << 7) |
                                     (1u << 6) | (1u << 5) | (1u << 4) |
                                     (1u << 3) | (1u << 2) | (1u << 1) | 1u;
constexpr std::uint32_t CMAC_FUNC_EN = (1u << 31) | (1u << 30) | (1u << 29) |
                                        (1u << 28) | (1u << 8) | (1u << 7) |
                                        (1u << 6) | (1u << 5) | (1u << 4) |
                                        (1u << 3) | (1u << 2) | (1u << 1) | 1u;
constexpr std::uint32_t B_BE_ADDR_CAM_RANGE_MASK = 0x00ff0000u;
constexpr std::uint32_t B_BE_ADDR_CAM_EN = 1u << 0;
constexpr std::uint32_t B_BE_ADDR_CAM_CLR = 1u << 8;
constexpr std::uint32_t B_BE_APPEND_FCS = 1u;
constexpr std::uint32_t B_BE_PREC_PAGE_CH011_V1_MASK = 0x3fu;
constexpr std::uint32_t B_BE_PHY_RPT_SZ_MASK = 0x00000030u;
constexpr std::uint32_t B_BE_HDR_CNV_SZ_MASK = 0x000000c0u;
constexpr std::uint32_t B_BE_DRV_INFO_PHYRPT_EN = 1u;
constexpr std::uint32_t B_BE_FWD_PPDU_STAT_MASK = 0x000000ffu;
constexpr std::uint32_t B_BE_PPDU_STAT_RPT_EN = 1u;
constexpr std::uint32_t B_BE_APP_PLCP_HDR_RPT = 1u << 3;
constexpr std::uint32_t B_BE_APP_RX_CNT_RPT = 1u << 2;
constexpr std::uint32_t B_BE_PPDU_STAT_RPT_CRC32 = 1u << 5;
constexpr std::uint32_t B_BE_PPDU_STAT_RPT_DMA = 1u << 6;

constexpr std::uint32_t B_BE_ENABLE_LTR_CTL_DECISION = 1u << 31;
constexpr std::uint32_t B_BE_LTR_HW_DEC_EN_V1 = 1u << 4;
constexpr std::uint32_t B_BE_LTR_HW_EN = 1u;
constexpr std::uint32_t B_BE_LTR_SPACE_IDX_MASK = 0x3u;
constexpr std::uint32_t B_BE_LTR_IDLE_TIMER_IDX_MASK = 0x00000700u;
constexpr std::uint32_t B_BE_LTR_IDX_ACTIVE_MASK = 0x00003000u;
constexpr std::uint32_t B_BE_LTR_IDX_IDLE_MASK = 0x0000c000u;
constexpr std::uint32_t B_BE_LTR_IDX_DISABLE_V1_MASK = 0x00000300u;
constexpr std::uint32_t B_BE_LTR_CMAC0_RX_USE_PG_TH_MASK = 0x00000fffu;
constexpr std::uint32_t B_BE_LTR_CMAC1_RX_USE_PG_TH_MASK = 0x0fff0000u;
constexpr std::uint32_t B_BE_PCIE_MIT0_RX_TMR_MASK = 0x30u;
constexpr std::uint32_t B_BE_PCIE_RX_MIT0_CNT_MASK = 0xff000000u;
constexpr std::uint32_t B_BE_PCIE_RX_MIT0_TMR_CNT_MASK = 0x0000ff00u;

constexpr std::uint32_t DLE_FUNC_EN = B_BE_DLE_WDE_EN | B_BE_DLE_PLE_EN;
constexpr std::uint32_t DLE_CLK_EN = B_BE_DLE_WDE_CLK_EN | B_BE_DLE_PLE_CLK_EN;
constexpr std::uint32_t WDE_READY = B_AX_WDE_Q_MGN_INI_RDY | B_AX_WDE_BUF_MGN_INI_RDY;
constexpr std::uint32_t PLE_READY = B_AX_PLE_Q_MGN_INI_RDY | B_AX_PLE_BUF_MGN_INI_RDY;

constexpr std::uint32_t field(std::uint32_t value, std::uint32_t mask) {
  return (value << std::countr_zero(mask)) & mask;
}

bool set(Rtw89Proxy &proxy, std::uint32_t address, std::uint32_t bits,
         std::string &error, const char *what) {
  if (!proxy.set32(address, bits)) {
    error = std::string(what) + " (write failed)";
    return false;
  }
  return true;
}

bool clear(Rtw89Proxy &proxy, std::uint32_t address, std::uint32_t bits,
           std::string &error, const char *what) {
  if (!proxy.clear32(address, bits)) {
    error = std::string(what) + " (write failed)";
    return false;
  }
  return true;
}

bool write(Rtw89Proxy &proxy, std::uint32_t address, std::uint32_t value,
           std::string &error, const char *what) {
  if (!proxy.write32(address, value)) {
    error = std::string(what) + " (write failed)";
    return false;
  }
  return true;
}

bool update(Rtw89Proxy &proxy, std::uint32_t address, std::uint32_t mask,
            std::uint32_t bits, std::string &error, const char *what) {
  const auto current = proxy.read32(address);
  if (proxy.failed()) {
    error = std::string(what) + " (read failed)";
    return false;
  }
  return write(proxy, address, (current & ~mask) | bits, error, what);
}

bool update(Rtw89Proxy &proxy, RegisterUpdate reg, std::string &error, const char *what) {
  return update(proxy, reg.address, reg.mask, reg.value, error, what);
}

bool poll(Rtw89Proxy &proxy, std::uint32_t address, std::uint32_t mask,
          std::string &error, const char *what) {
  const auto deadline = std::chrono::steady_clock::now() + 2ms;
  for (;;) {
    const auto value = proxy.read32(address);
    if (proxy.failed()) {
      error = std::string(what) + " (read failed)";
      return false;
    }
    if (!invalid_mmio(value) && (value & mask) == mask) return true;
    if (std::chrono::steady_clock::now() >= deadline) {
      error = std::string(what) + " timed out";
      return false;
    }
    std::this_thread::sleep_for(1us);
  }
}

bool poll_clear(Rtw89Proxy &proxy, std::uint32_t address, std::uint32_t mask,
                std::string &error, const char *what) {
  const auto deadline = std::chrono::steady_clock::now() + 2ms;
  for (;;) {
    const auto value = proxy.read32(address);
    if (proxy.failed()) {
      error = std::string(what) + " (read failed)";
      return false;
    }
    if (!invalid_mmio(value) && (value & mask) == 0) return true;
    if (std::chrono::steady_clock::now() >= deadline) {
      error = std::string(what) + " timed out";
      return false;
    }
    std::this_thread::sleep_for(1us);
  }
}

bool configure_dle(Rtw89Proxy &proxy, std::string &error) {
  /* rtw8922a_dle_mem_pcie[QTA_SCC]: WDE 64B/3328 linked pages,
   * PLE 128B/2688 linked pages plus 240 reserved at offset 0x34000. */
  if (!set(proxy, R_BE_DMAC_TABLE_CTRL, B_BE_DMAC_ADDR_MODE, error,
           "enable DMAC address mode") ||
      !clear(proxy, R_BE_DMAC_FUNC_EN, DLE_FUNC_EN, error, "disable DLE") ||
      !set(proxy, R_BE_DMAC_CLK_EN, DLE_CLK_EN, error, "enable DLE clocks"))
    return false;

  if (!update(proxy, R_BE_WDE_PKTBUF_CFG,
              B_BE_WDE_PAGE_SEL_MASK | B_BE_WDE_START_BOUND_MASK | B_BE_WDE_FREE_PAGE_NUM_MASK,
              field(3328, B_BE_WDE_FREE_PAGE_NUM_MASK), error, "configure WDE pages") ||
      !update(proxy, R_BE_PLE_PKTBUF_CFG,
             B_BE_PLE_PAGE_SEL_MASK | B_BE_PLE_START_BOUND_MASK | B_BE_PLE_FREE_PAGE_NUM_MASK,
             field(1, B_BE_PLE_PAGE_SEL_MASK) |
                 field(26, B_BE_PLE_START_BOUND_MASK) |
                 field(2688, B_BE_PLE_FREE_PAGE_NUM_MASK), error,
             "configure PLE pages"))
    return false;

  constexpr std::array<std::uint32_t, 5> wde = {3302, 6, 0, 20, 0};
  constexpr std::array<std::uint32_t, 13> ple_min = {
      320, 320, 32, 16, 13, 13, 292, 292, 64, 18, 1, 4, 0};
  constexpr std::array<std::uint32_t, 13> ple_max = {
      320, 320, 32, 16, 1316, 1316, 1595, 1595, 1367, 1321, 1, 1307, 0};
  std::array<REGPROXY_OP, wde.size() + ple_min.size()> quota{};
  for (std::size_t i = 0; i < wde.size(); ++i) {
    const auto value = field(wde[i], B_BE_WDE_Q0_MIN_SIZE_MASK) |
                       field(wde[i], B_BE_WDE_Q0_MAX_SIZE_MASK);
    quota[i] = {R_BE_WDE_QTA0_CFG + static_cast<std::uint32_t>(i * 4), value, 4, REGPROXY_WRITE, 0};
  }
  for (std::size_t i = 0; i < ple_min.size(); ++i) {
    const auto value = field(ple_min[i], B_BE_PLE_Q0_MIN_SIZE_MASK) |
                       field(ple_max[i], B_BE_PLE_Q0_MAX_SIZE_MASK);
    quota[wde.size() + i] = {R_BE_PLE_QTA0_CFG + static_cast<std::uint32_t>(i * 4),
                             value, 4, REGPROXY_WRITE, 0};
  }
  if (!proxy.batch(quota)) {
    error = "configure SCC WDE/PLE quotas failed";
    return false;
  }
  if (!set(proxy, R_BE_DMAC_FUNC_EN, DLE_FUNC_EN, error, "enable DLE") ||
      !poll(proxy, R_AX_WDE_INI_STATUS, WDE_READY, error, "WDE readiness") ||
      !poll(proxy, R_AX_PLE_INI_STATUS, PLE_READY, error, "PLE readiness"))
    return false;

  return true;
}

bool configure_hfc(Rtw89Proxy &proxy, std::string &error) {
  // mac.c: rtw89_mac_hfc_init. rtw8922a.c: HFC channel and public page quotas.
  constexpr std::uint32_t enable = B_BE_HCI_FC_EN | B_BE_HCI_FC_CH12_EN;
  if (!clear(proxy, R_BE_HCI_FC_CTRL, enable, error, "disable HCI flow control")) return false;
  std::array<REGPROXY_OP, 12> channels{};
  for (size_t ch = 0; ch < channels.size(); ++ch) {
    const bool group1 = (ch >= 4 && ch <= 7) || ch >= 10;
    channels[ch] = {0xb718u + static_cast<std::uint32_t>(ch * 4),
                    2u | (1641u << 16) | (group1 ? 1u << 31 : 0u), 4, REGPROXY_WRITE, 0};
  }
  if (!proxy.batch(channels)) {
    error = "configure HCI data-channel page limits failed";
    return false;
  }
  if (!write(proxy, 0xB790, 1651 | (1651u << 16), error, "configure HCI groups") ||
      !write(proxy, 0xB7A8, 0, error, "configure HCI WP threshold") ||
      !write(proxy, R_BE_CH_PAGE_CTRL,
             field(2, B_BE_PREC_PAGE_CH011_V1_MASK) |
                 field(32, B_BE_PREC_PAGE_CH12_V1_MASK), error,
             "configure HCI page quotas") ||
      !write(proxy, 0xB794, 3302, error, "configure HCI public quota") ||
      !write(proxy, 0xB7A4, 0, error, "configure HCI WP reserve") ||
      !clear(proxy, R_BE_HCI_FC_CTRL, 0xff6, error, "select PCIe packet-on-host flow control") ||
      !set(proxy, R_BE_HCI_FC_CTRL, enable,
           error, "enable HCI flow control")) return false;
  std::this_thread::sleep_for(10us);
  return true;
}

bool configure_preload(Rtw89Proxy &proxy, std::string &error) {
  // preload_init_be: next 1 window, minimum 255, 10*52 total,
  // split into eight AC and two miscellaneous preload entries.
  return update(proxy, 0x9f4c, 0xfff, 0x1ff, error, "configure preload window") &&
         update(proxy, 0x9f48, 0x83ff1f1f, 0x82080208, error, "enable CMAC0 preload");
}

bool configure_dmac(Rtw89Proxy &proxy, std::string &error) {
  // dmac_init_be: STA scheduler, MPDU processor, security, TX packet control
  // and shared MLO table. CMAC1 and its scheduler stay powered down.
  if (!proxy.set8(R_BE_SS_CTRL, 1)) {
    error = "enable BE station scheduler failed";
    return false;
  }
  if (!poll(proxy, R_BE_SS_CTRL, 1u << 31, error, "station scheduler") ||
      !set(proxy, R_BE_SS_CTRL, 1u << 29, error, "warm-init station scheduler") ||
      !clear(proxy, R_BE_SS_CTRL, (1u << 28) | (1u << 9), error, "disable scheduler triggers") ||
      !set(proxy, R_MPDU_PROC, B_BE_APPEND_FCS, error, "append RX FCS") ||
      !write(proxy, R_CUT_AMSDU_CTRL, 0x210e05f0, error, "configure MPDU cut") ||
      !update(proxy, R_HDR_SHCUT_SETTING, 0x17, 7, error, "configure MPDU processor") ||
      !write(proxy, R_RX_HDRTRNS, 8, error, "enable RX address hit") ||
      !update(proxy, 0x8938, 0xff, 0x55, error, "route DMAC WLAN packet types") ||
      !set(proxy, 0x9d00, 0xf3f, error, "enable MAC security processing") ||
      !set(proxy, 0x9d04, 3, error, "configure ICV/MIC handling") ||
      !update(proxy, 0x9f10, 0x8fff003f, 0x8a800012, error, "configure MPDU information pages") ||
      !set(proxy, 0xa114, 1u << 23, error, "reset shared MLO table") ||
      !clear(proxy, 0xa114, 1u << 23, error, "release shared MLO table reset") ||
      !poll(proxy, 0xa114, 1u << 31, error, "shared MLO table") ||
      !set(proxy, R_BE_SS_CTRL, 1u << 10, error, "enable MLO link table") ||
      !set(proxy, R_BE_CMAC_SHARE_ACQCHK_CFG_0, 1, error, "check acquired MAC IDs")) return false;
  return true;
}

bool configure_scheduler(Rtw89Proxy &proxy, std::string &error) {
  // mac_be.c: scheduler_init_be for RTL8922A PCIe packet-on-host mode.
  return set(proxy, 0x1037c, 1u << 18, error, "enable scheduler response period") &&
         write(proxy, R_BE_HE_CTN_CHK_CCA_NAV, 0xf00f, error, "configure contention CCA/NAV") &&
         write(proxy, R_BE_HE_SIFS_CHK_CCA_NAV, 0x100a, error, "configure SIFS CCA/NAV") &&
         write(proxy, R_BE_TB_CHK_CCA_NAV, 0x3008, error, "configure trigger CCA/NAV") &&
         clear(proxy, R_BE_CCA_CFG_0, B_BE_NO_GNT_WL_EN, error, "configure WLAN-grant CCA") &&
         update(proxy, R_BE_PREBKF_CFG_0, 0x1f, 0x18, error, "configure AC pre-backoff") &&
         update(proxy, R_BE_CTN_CFG_0, 0x1f00, 0x1800, error, "configure non-AC pre-backoff") &&
         update(proxy, R_BE_EDCA_BCNQ_PARAM, 0xffff0000, 0x32190000, error, "configure beacon EDCA");
}

bool configure_cmac(Rtw89Proxy &proxy, uint8_t cv, std::string &error) {
  if (!configure_scheduler(proxy, error))
    return false;
  /* Address-CAM reset/search range (addr_cam_init_be). */
  const auto cam = proxy.read32(R_CMAC0_ADDR_CAM_CTRL);
  if (proxy.failed() || !proxy.write32(R_CMAC0_ADDR_CAM_CTRL,
      (cam & ~B_BE_ADDR_CAM_RANGE_MASK) | field(0x7f, B_BE_ADDR_CAM_RANGE_MASK) |
          B_BE_ADDR_CAM_EN | B_BE_ADDR_CAM_CLR)) {
    error = "configure CMAC0 address CAM failed";
    return false;
  }
  if (!poll_clear(proxy, R_CMAC0_ADDR_CAM_CTRL, B_BE_ADDR_CAM_CLR, error,
                  "address CAM reset")) return false;
  for (const auto address : {R_CMAC0_MGNT_FLTR, R_CMAC0_CTRL_FLTR, R_CMAC0_DATA_FLTR})
    if (!write(proxy, address, 0xffffu, error, "accept CMAC frame type")) return false;

  constexpr std::uint32_t plcp = (1u << 6) | (1u << 5) | (1u << 4) |
                                  (1u << 3) | (1u << 2) | (1u << 1) | 1u;
  if (!proxy.write16(R_CMAC0_PLCP_HDR_FLTR, static_cast<std::uint16_t>(plcp))) {
    error = "configure CMAC PLCP filter failed";
    return false;
  }
  if (!update(proxy, rx_filter(RxFilter::Default), error, "configure default RX filter") ||
      !update(proxy, 0x11080, 0x0403ff00, 0x0401c400, error, "configure CMAC NAV") ||
      !clear(proxy, 0x10820, 1u << 26, error, "disable multicast NAV protection") ||
      !set(proxy, R_BE_TRXPTCL_RESP_0, 1u << 16, error, "configure multi-station BA NAV"))
    return false;
  if (!proxy.clear8(0x1144a, 3) || !proxy.set8(0x1144b, 1)) {
    error = "configure CMAC spatial reuse failed";
    return false;
  }
  if (!update(proxy, R_BE_MAC_LOOPBACK, B_BE_MACLBK_PLCP_DLY_MASK | B_BE_MACLBK_EN,
              field(S_BE_MACLBK_PLCP_DLY_DEF, B_BE_MACLBK_PLCP_DLY_MASK),
              error, "disable MAC loopback") ||
      !set(proxy, R_CMAC_FUNC_EN, 1u << 5, error, "enable MAC/PHY interface")) return false;
  for (const auto reg : kProtocolResponses)
    if (!update(proxy, reg, error, "configure CMAC0 protocol response")) return false;
  if (!update(proxy, protocol_response_rates(cv), error, "configure CMAC0 response rates") ||
      !update(proxy, 0x1143c, 3, 2, error, "reset BA CAM") ||
      !poll_clear(proxy, 0x1143c, 3, error, "BA CAM reset") ||
      !update(proxy, R_CMAC0_RX_FLTR_OPT, 0x3f0000, 23u << 16, error, "set RMAC MPDU limit") ||
      !update(proxy, 0x11810, 0x0fff0fff, (108u << 16) | 2690, error, "configure reserved CSI pages"))
    return false;
  const auto dlk = proxy.read16(0x11402);
  if (proxy.failed() || !proxy.write16(0x11402, static_cast<std::uint16_t>((dlk & 0xf) | 0x20f2)) ||
      !proxy.clear8(R_CMAC0_PLCP_HDR_FLTR, 1u << 4) ||
      !proxy.set16(R_CMAC0_RCR, 1u << 15) ||
      !proxy.set16(0x11514, 1u << 8) ||
      !proxy.clear8(0x10800, 0x1c) || !proxy.set8(0x10800, 3)) {
    error = "configure CMAC receive protections and PLCP checks failed";
    return false;
  }
  if (!clear(proxy, 0x1080c, 8, error, "disable QoS null MUEDCA updates") ||
      !update(proxy, 0x10e2c, 0x1f1f0000, 0x120e0000, error, "configure TMAC LTF timers") ||
      !update(proxy, kTxSubbandCounts, error, "configure CMAC0 TX subband counts") ||
      !update(proxy, 0x10824, 0xfffd0000, 0x04050000, error, "configure CTS-to-self thresholds") ||
      !update(proxy, R_BE_PTCL_FSM_MON, 0x7f, 0x3f, error, "configure protocol arbitration timeout") ||
      !update(proxy, 0x10810, 0xff000000, 0x9e000000, error, "configure A-MPDU duration limit") ||
      !update(proxy, 0x10c0c, 0x7efc0000, (10u << 25) | (10u << 18), error, "configure CMAC DMA report routing") ||
      !clear(proxy, 0x11000, 1u << 30, error, "disable static RTS service-band check"))
    return false;
  return true;
}

} // namespace

bool valid_country_code(std::string_view country) noexcept {
  if (country.size() != 2) return false;
  if (country == "00") return true;
  for (const char c : country)
    if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z'))) return false;
  return true;
}

RegulatoryDomain regulatory_domain_for_country(std::string_view country) noexcept {
  if (!valid_country_code(country) || country == "00") return RegulatoryDomain::Worldwide;
  char cc[2]{country[0], country[1]};
  for (char &c : cc)
    if (c >= 'a' && c <= 'z') c = static_cast<char>(c - ('a' - 'A'));
  const std::string_view upper(cc, 2);
  const auto in = [upper](std::string_view choices) {
    for (size_t i = 0; i + 1 < choices.size(); i += 2)
      if (upper == choices.substr(i, 2)) return true;
    return false;
  };

  // GB is intentionally ETSI here.  The firmware has a separate UK table,
  // but the daemon's country policy treats GB with the European domain.
  if (in("EUATBEBGCHCYCZDEDKEEESFIFRGBGRHRHUIEISITLI"
         "LTLULVMTNLNOPLPTROSESISK"))
    return RegulatoryDomain::Etsi;
  if (in("ALAZBHBABGEGGHIQILJOKZKEKWKGLBLSMKMA"
         "MZNANGOMRUSASNRSMEZATRAEYEZWBDHKINID"
         "MYPKPHSGLKVNTNAFDZADAOAIAM"))
    return RegulatoryDomain::Etsi;
  if (upper == "UK") return RegulatoryDomain::Etsi;
  if (in("USGUPRVIASMPUMBOCOCRSVGTHNNIPAPYPEUYVEDO"))
    return RegulatoryDomain::Fcc;
  if (upper == "CA") return RegulatoryDomain::Ic;
  if (upper == "JP") return RegulatoryDomain::Mkk;
  if (upper == "CN") return RegulatoryDomain::Cn;
  if (upper == "KR") return RegulatoryDomain::Kcc;
  if (upper == "AU") return RegulatoryDomain::Acma;
  if (upper == "TW") return RegulatoryDomain::Fcc;
  if (upper == "MX" || upper == "AR") return RegulatoryDomain::Mexico;
  if (upper == "CL") return RegulatoryDomain::Chile;
  if (upper == "UA") return RegulatoryDomain::Ukraine;
  if (upper == "QA") return RegulatoryDomain::Qatar;
  if (upper == "TH") return RegulatoryDomain::Thailand;
  if (upper == "NZ" || in("CXCCNUNFHM")) return RegulatoryDomain::Acma;
  if (upper == "BR") return RegulatoryDomain::Fcc;
  return RegulatoryDomain::Worldwide;
}

const char *regulatory_domain_name(RegulatoryDomain domain) noexcept {
  switch (domain) {
  case RegulatoryDomain::Worldwide: return "WW";
  case RegulatoryDomain::Etsi: return "ETSI";
  case RegulatoryDomain::Fcc: return "FCC";
  case RegulatoryDomain::Mkk: return "MKK";
  case RegulatoryDomain::Na: return "NA";
  case RegulatoryDomain::Ic: return "IC";
  case RegulatoryDomain::Kcc: return "KCC";
  case RegulatoryDomain::Acma: return "ACMA";
  case RegulatoryDomain::Ncc: return "NCC";
  case RegulatoryDomain::Mexico: return "Mexico";
  case RegulatoryDomain::Chile: return "Chile";
  case RegulatoryDomain::Ukraine: return "Ukraine";
  case RegulatoryDomain::Cn: return "CN";
  case RegulatoryDomain::Qatar: return "Qatar";
  case RegulatoryDomain::Uk: return "UK";
  case RegulatoryDomain::Thailand: return "Thailand";
  case RegulatoryDomain::Nz: return "NZ";
  case RegulatoryDomain::Br: return "BR";
  case RegulatoryDomain::Ar: return "AR";
  }
  return "Unknown";
}

bool sys_init_be(Rtw89Proxy &proxy, std::string &error) {
  /* RTL8922A's DMAC function gate is firmware-owned (upstream
   * dmac_func_en_be() is a no-op for this chip). */
  if (!set(proxy, R_AFE_CTRL1, AFE_CMAC0_ALL_EN, error, "power CMAC0 AFE") ||
      !clear(proxy, R_FEN_RST_ENABLE, FEN_ISO_CMAC0, error, "release CMAC0 isolation") ||
      !set(proxy, R_FEN_RST_ENABLE, FEN_CMAC0, error, "power CMAC0") ||
      !set(proxy, R_CMAC_CK_EN, CMAC_CK_EN, error, "enable CMAC0 clocks") ||
      !set(proxy, R_CMAC_FUNC_EN, CMAC_FUNC_EN, error, "enable CMAC0 functions"))
    return false;
  return true;
}

bool trx_init_be(Rtw89Proxy &proxy, uint8_t cv, std::string &error) {
  if (!configure_dle(proxy, error) || !configure_preload(proxy, error) ||
      !configure_hfc(proxy, error) || !configure_dmac(proxy, error) ||
      !configure_cmac(proxy, cv, error)) return false;
  for (const auto reg : kHostReleaseReports)
    if (!update(proxy, reg, error, "configure WDRLS host release reports")) return false;
  return true;
}

bool mac_enable_bb_rf(Rtw89Proxy &proxy, std::string &error) {
  /* Exact rtw8922a_mac_enable_bb_rf() sequence. */
  if (!proxy.set8(R_FEN_RST_ENABLE, FEN_BBPLAT_RSTB | FEN_BB_IP_RSTN)) {
    error = "release BB reset failed";
    return false;
  }
  return write(proxy, R_BE_DMAC_SYS_CR32B, 0x7ff97ff9u, error, "configure BB/DMAC path");
}

bool mac_post_init_be(Rtw89Proxy &proxy, std::string &error) {
  /* pci_be.c: rtw89_pci_ltr_set_v2(RTL8922A). */
  auto ctrl0 = proxy.read32(R_BE_LTR_CTRL_0);
  auto cfg0 = proxy.read32(R_BE_LTR_CFG_0);
  auto cfg1 = proxy.read32(R_BE_LTR_CFG_1);
  auto dec = proxy.read32(R_BE_LTR_DECISION_CTRL_V1);
  if (proxy.failed() || invalid_mmio(ctrl0) || invalid_mmio(cfg0) ||
      invalid_mmio(cfg1) || invalid_mmio(dec)) {
    error = "read PCIe LTR registers failed";
    return false;
  }
  const auto idle_latency = proxy.read32(R_BE_LTR_LATENCY_IDX3_V1);
  const auto active_latency = proxy.read32(R_BE_LTR_LATENCY_IDX1_V1);
  const auto disabled_latency = proxy.read32(R_BE_LTR_LATENCY_IDX0_V1);
  if (proxy.failed() || invalid_mmio(idle_latency) || invalid_mmio(active_latency) ||
      invalid_mmio(disabled_latency)) {
    error = "read PCIe LTR latency registers failed";
    return false;
  }

  dec |= B_BE_ENABLE_LTR_CTL_DECISION | B_BE_LTR_HW_DEC_EN_V1;
  ctrl0 |= B_BE_LTR_HW_EN;
  dec = (dec & ~B_BE_LTR_SPACE_IDX_MASK) | field(2, B_BE_LTR_SPACE_IDX_MASK);
  cfg0 = (cfg0 & ~B_BE_LTR_IDLE_TIMER_IDX_MASK) | field(7, B_BE_LTR_IDLE_TIMER_IDX_MASK);
  cfg0 = (cfg0 & ~B_BE_LTR_IDX_ACTIVE_MASK) | field(1, B_BE_LTR_IDX_ACTIVE_MASK);
  cfg0 = (cfg0 & ~B_BE_LTR_IDX_IDLE_MASK) | field(3, B_BE_LTR_IDX_IDLE_MASK);
  cfg1 = (cfg1 & ~B_BE_LTR_CMAC0_RX_USE_PG_TH_MASK) |
         field(0xc0, B_BE_LTR_CMAC0_RX_USE_PG_TH_MASK);
  cfg1 = (cfg1 & ~B_BE_LTR_CMAC1_RX_USE_PG_TH_MASK) |
         field(0xc0, B_BE_LTR_CMAC1_RX_USE_PG_TH_MASK);
  dec = (dec & ~B_BE_LTR_IDX_DISABLE_V1_MASK) | field(0, B_BE_LTR_IDX_DISABLE_V1_MASK);

  if (!write(proxy, R_BE_LTR_LATENCY_IDX3_V1, 0x90039003u, error,
             "configure LTR idle latency") ||
      !write(proxy, R_BE_LTR_LATENCY_IDX1_V1, 0x880b880bu, error,
             "configure LTR active latency") ||
      !write(proxy, R_BE_LTR_LATENCY_IDX0_V1, 0, error,
             "configure LTR disabled latency") ||
      !write(proxy, R_BE_LTR_DECISION_CTRL_V1, dec, error,
             "configure LTR decision") ||
      !write(proxy, R_BE_LTR_CFG_0, cfg0, error, "configure LTR idle/active") ||
      !write(proxy, R_BE_LTR_CFG_1, cfg1, error, "configure LTR RX thresholds") ||
      !write(proxy, R_BE_LTR_CTRL_0, ctrl0, error, "enable LTR")) return false;

  /* CH12 carries firmware H2C/FWDL, CH0 carries data, CH8 carries mgmt/action.
   * All other unowned TX channels remain stopped; build_close_ops() sets
   * B_BE_TX_STOP1_MASK on exit. */
  constexpr std::uint32_t active_tx = B_BE_STOP_CH0 | B_BE_STOP_CH8 | B_BE_STOP_CH12;
  if (!clear(proxy, R_BE_HAXI_INIT_CFG1, B_BE_STOP_AXI_MST, error, "enable HAXI I/O") ||
      !clear(proxy, R_BE_HAXI_DMA_STOP1, B_BE_STOP_WPDMA, error, "enable WPDMA") ||
      !set(proxy, R_BE_HAXI_DMA_STOP1, B_BE_TX_STOP1_MASK & ~active_tx,
           error, "hold unowned BE TX channels") ||
      !clear(proxy, R_BE_HAXI_DMA_STOP1, active_tx,
             error, "enable BE CH0, CH8 and CH12")) return false;
  /* pci_be.c configure_mit_be: 1 ms timer, RX count 32 (64 RXBD / 2),
   * timer count 2. */
  auto mit_timer = proxy.read32(R_BE_PCIE_MIT0_TMR);
  auto mit_count = proxy.read32(R_BE_PCIE_MIT0_CNT);
  if (proxy.failed()) {
    error = "read PCIe MIT counters failed";
    return false;
  }
  mit_timer = (mit_timer & ~B_BE_PCIE_MIT0_RX_TMR_MASK) | field(0, B_BE_PCIE_MIT0_RX_TMR_MASK);
  mit_count = (mit_count & ~(B_BE_PCIE_RX_MIT0_CNT_MASK | B_BE_PCIE_RX_MIT0_TMR_CNT_MASK)) |
              field(32, B_BE_PCIE_RX_MIT0_CNT_MASK) |
              field(2, B_BE_PCIE_RX_MIT0_TMR_CNT_MASK);
  if (!write(proxy, R_BE_PCIE_MIT0_TMR, mit_timer, error, "configure PCIe MIT timer") ||
      !write(proxy, R_BE_PCIE_MIT0_CNT, mit_count, error, "configure PCIe MIT counters")) {
    error = "configure PCIe MIT counters failed";
    return false;
  }
  return true;
}

bool configure_port0(Rtw89Proxy &proxy, std::string &error, NetType net_type) {
  return update(proxy, port0_config(net_type), error, "configure BE port 0 identity");
}

bool configure_receive_filter(Rtw89Proxy &proxy, RxFilter filter, std::string &error) {
  for (const auto address : {R_CMAC0_MGNT_FLTR, R_CMAC0_CTRL_FLTR, R_CMAC0_DATA_FLTR})
    if (!write(proxy, address, 0xffffu, error, "accept monitor frame type")) return false;
  if (!update(proxy, rx_filter(filter), error, "configure CMAC0 RX filter"))
    return false;
  if (filter != RxFilter::Default) {
    if (!set(proxy, R_CMAC_FUNC_EN, (1u << 28) | 1u, error, "enable CMAC0 receive") ||
        !set(proxy, R_MPDU_PROC, B_BE_APPEND_FCS, error, "retain FCS in monitor RX"))
      return false;
  }
  return true;
}

bool configure_rx_reports(Rtw89Proxy &proxy, bool enable, std::string &error) {
  /* rtw89_mac_cfg_phy_rpt_be(RTW89_MAC_0) -- an 8-byte PHY report follows
   * each RX descriptor, and header conversion remains disabled. */
  auto rcr = proxy.read32(R_CMAC0_RCR);
  auto ppdu = proxy.read32(R_BE_PPDU_STAT);
  auto hw_ppdu = proxy.read32(R_BE_HW_PPDU_STATUS);
  auto drv_info = proxy.read32(R_BE_DRV_INFO_OPTION);
  if (proxy.failed()) {
    error = "read BE RX report registers failed";
    return false;
  }
  rcr = (rcr & ~(B_BE_PHY_RPT_SZ_MASK | B_BE_HDR_CNV_SZ_MASK)) |
        field(enable ? 1u : 0u, B_BE_PHY_RPT_SZ_MASK);
  drv_info = (drv_info & ~B_BE_DRV_INFO_PHYRPT_EN) |
             (enable ? B_BE_DRV_INFO_PHYRPT_EN : 0u);
  if (!write(proxy, R_CMAC0_RCR, rcr, error, "configure BE PHY report size") ||
      !write(proxy, R_BE_DRV_INFO_OPTION, drv_info, error,
             "configure BE PHY report forwarding")) return false;

  if (!enable) {
    ppdu &= ~B_BE_PPDU_STAT_RPT_EN;
    return write(proxy, R_BE_PPDU_STAT, ppdu, error, "disable BE PPDU status");
  }
  hw_ppdu = (hw_ppdu & ~B_BE_FWD_PPDU_STAT_MASK) | 3u;
  if (!write(proxy, R_BE_HW_PPDU_STATUS, hw_ppdu, error,
             "configure BE PPDU status forwarding")) return false;
  ppdu = B_BE_PPDU_STAT_RPT_EN | B_BE_APP_RX_CNT_RPT |
         B_BE_APP_PLCP_HDR_RPT | B_BE_PPDU_STAT_RPT_CRC32 |
         B_BE_PPDU_STAT_RPT_DMA;
  return write(proxy, R_BE_PPDU_STAT, ppdu, error, "enable BE PPDU status");
}

namespace {

constexpr uint8_t kElmByrate = 9;
constexpr uint8_t kElmLimit2g = 10;
constexpr uint8_t kElmLimit5g = 11;
constexpr uint8_t kElmRuLimit2g = 13;
constexpr uint8_t kElmRuLimit5g = 14;
constexpr uint8_t kElmTxShape = 16;
constexpr uint8_t kWorldwide = static_cast<uint8_t>(RegulatoryDomain::Worldwide);
constexpr uint8_t kRsCck = 0;
constexpr uint8_t kRsOfdm = 1;
constexpr uint8_t kRsMcs = 2;
constexpr uint8_t kRsHeDcm = 3;
constexpr uint8_t kRsOffset = 4;

struct TxpwrElm {
  std::span<const uint8_t> entries;
  uint32_t count = 0;
  uint8_t entry_size = 0;
  uint8_t rfe = 0;
};

bool select_txpwr_elm(const FirmwareImage &firmware, uint32_t id, uint16_t aid,
                      uint8_t rfe, size_t minimum_entry_size, TxpwrElm &out,
                      std::string &error, bool required = true) {
  bool selected = false;
  for (size_t i = 0; i < firmware.elements.size(); ++i) {
    const auto &elm = firmware.elements[i];
    if (elm.id != id || (elm.aid != 0 && elm.aid != aid)) continue;
    const auto private_data = firmware.bytes_at(static_cast<size_t>(elm.offset) + 24, 8);
    if (private_data.size() != 8) continue;
    const uint8_t candidate_rfe = private_data[2];
    if (candidate_rfe != rfe && candidate_rfe != 0) continue;
    if (candidate_rfe == 0 && selected && out.rfe != 0) continue;

    const uint8_t entry_size = private_data[3];
    const uint32_t count = static_cast<uint32_t>(private_data[4]) |
                           (static_cast<uint32_t>(private_data[5]) << 8) |
                           (static_cast<uint32_t>(private_data[6]) << 16) |
                           (static_cast<uint32_t>(private_data[7]) << 24);
    const auto entries = firmware.element_data(i);
    if (entry_size < minimum_entry_size || count == 0 ||
        count > entries.size() / entry_size || count * entry_size != entries.size()) {
      error = "malformed TX-power ELM " + std::to_string(id);
      return false;
    }
    out = {entries, count, entry_size, candidate_rfe};
    selected = true;
  }
  if (!selected && required) {
    error = "firmware has no AID/RFE-compatible TX-power ELM " + std::to_string(id);
    return false;
  }
  return true;
}

bool select_ofdm_shape(const FirmwareImage &firmware, uint16_t aid, uint8_t rfe,
                       Band band, RegulatoryDomain requested, bool &triangular,
                       std::string &error) {
  // fw.h: rtw89_fw_tx_shape_lmt_entry. Earlier entries omit reg6_pwr,
  // whose default is zero for 2.4/5 GHz (rtw89_get_tx_shape_idx).
  TxpwrElm shape;
  if (!select_txpwr_elm(firmware, kElmTxShape, aid, rfe, 4, shape, error, false))
    return false;
  const auto find = [&](uint8_t domain) {
    for (uint32_t i = 0; i < shape.count; ++i) {
      const auto e = shape.entries.subspan(static_cast<size_t>(i) * shape.entry_size,
                                          shape.entry_size);
      if (e[0] == static_cast<uint8_t>(band) && e[1] == kRsOfdm && e[2] == domain &&
          (e.size() == 4 || e[4] == 0)) {
        triangular = e[3] != 0;
        return true;
      }
    }
    return false;
  };
  if (!find(static_cast<uint8_t>(requested)) && requested != RegulatoryDomain::Worldwide)
    find(kWorldwide);
  return true;
}

int8_t rf_to_mac(uint8_t raw) {
  const int value = static_cast<int8_t>(raw);
  return static_cast<int8_t>(value >= 0 ? value / 2 : -((-value + 1) / 2));
}

uint32_t pack4(const int8_t *values) {
  return static_cast<uint8_t>(values[0]) |
         (static_cast<uint32_t>(static_cast<uint8_t>(values[1])) << 8) |
         (static_cast<uint32_t>(static_cast<uint8_t>(values[2])) << 16) |
         (static_cast<uint32_t>(static_cast<uint8_t>(values[3])) << 24);
}

int channel_index(Band band, int channel) {
  if (band == Band::Ghz2) return channel >= 1 && channel <= 14 ? channel - 1 : -1;
  if (channel >= 36 && channel <= 64 && (channel & 1) == 0) return (channel - 36) / 2;
  if (channel >= 100 && channel <= 144 && (channel & 1) == 0) return 15 + (channel - 100) / 2;
  if (channel >= 149 && channel <= 177 && (channel & 1) == 1) return 38 + (channel - 149) / 2;
  return -1;
}

struct ByrateValues {
  // band, bandwidth, rate section, OFDMA, NSS, rate index
  std::array<int8_t, 2 * 5 * 5 * 2 * 2 * 16> values{};
  std::array<bool, 2 * 5 * 5 * 2 * 2 * 16> present{};

  static size_t index(uint8_t band, uint8_t bw, uint8_t rs, uint8_t ofdma,
                      uint8_t nss, uint8_t rate) {
    return (((((band * 5u + bw) * 5u + rs) * 2u + ofdma) * 2u + nss) * 16u + rate);
  }
};

bool decode_byrate(const TxpwrElm &elm, ByrateValues &out, std::string &error) {
  for (uint32_t i = 0; i < elm.count; ++i) {
    const auto e = elm.entries.subspan(static_cast<size_t>(i) * elm.entry_size,
                                       elm.entry_size);
    const uint8_t band = e[0], nss = e[1], rs = e[2], shift = e[3], len = e[4];
    const uint8_t bw = e[9], ofdma = e[10];
    const uint8_t max_rate = rs == kRsCck ? 4 : rs == kRsOfdm ? 8 :
                             rs == kRsMcs ? 16 : rs == kRsHeDcm ? 4 :
                             rs == kRsOffset ? 8 : 0;
    // Firmware also carries 6 GHz values.  The current Channel model is
    // deliberately 2.4/5 GHz only, so retain strict validation for supported
    // bands while ignoring the otherwise-valid 6 GHz records.
    if (band >= 2) continue;
    if (bw >= 5 || rs >= 5 || ofdma >= 2 || nss >= 2 ||
        len > 4 || shift + len > max_rate) {
      error = "invalid by-rate entry in TX-power ELM 9";
      return false;
    }
    for (uint8_t j = 0; j < len; ++j) {
      const size_t slot = ByrateValues::index(band, bw, rs, ofdma, nss, shift + j);
      out.values[slot] = rf_to_mac(e[5 + j]);
      out.present[slot] = true;
    }
  }
  return true;
}

bool get_byrate(const ByrateValues &values, uint8_t band, uint8_t bw, uint8_t rs,
                uint8_t ofdma, uint8_t nss, uint8_t rate, int8_t &out,
                std::string &) {
  // Linux forces CCK to the 2.4 GHz table even while serializing 5 GHz.
  if (rs == kRsCck) band = 0;
  const size_t slot = ByrateValues::index(band, bw, rs, ofdma, nss, rate);
  if (!values.present[slot]) {
    // rtw89's destination table is zero-initialized before the sparse ELM is
    // loaded.  For example, fw-4 omits 2.4 GHz OFDM values above 40 MHz.
    out = 0;
    return true;
  }
  out = values.values[slot];
  return true;
}

bool find_limit(const TxpwrElm &elm, Band band, uint8_t bw, uint8_t ntx,
                uint8_t rs, uint8_t bf, int channel, RegulatoryDomain domain,
                int8_t &value, bool &present, std::string &error,
                bool fallback_worldwide = true) {
  const int wanted_index = channel_index(band, channel);
  if (wanted_index < 0) {
    error = "TX-power limit requested an invalid channel";
    return false;
  }
  const auto find = [&](uint8_t wanted_domain, int8_t &found_value) {
    for (uint32_t i = 0; i < elm.count; ++i) {
      const auto e = elm.entries.subspan(static_cast<size_t>(i) * elm.entry_size,
                                         elm.entry_size);
      if (e[0] == bw && e[1] == ntx && e[2] == rs && e[3] == bf &&
          e[4] == wanted_domain && e[5] == wanted_index) {
        found_value = rf_to_mac(e[6]);
        return true;
      }
    }
    return false;
  };
  present = find(static_cast<uint8_t>(domain), value);
  if (!present && fallback_worldwide && domain != RegulatoryDomain::Worldwide)
    present = find(kWorldwide, value);
  // Firmware power configurations are sparse and Linux leaves absent cells
  // at the zero produced by kzalloc.  The caller checks critical cells using
  // `present`, so an explicit zero remains distinct from an omitted cell.
  if (!present) value = 0;
  return true;
}

bool find_ru_limit(const TxpwrElm &elm, Band band, uint8_t ru, uint8_t ntx,
                   int channel, RegulatoryDomain domain, int8_t &value,
                   bool &present, std::string &error) {
  const int wanted_index = channel_index(band, channel);
  if (wanted_index < 0) {
    error = "RU TX-power limit requested an invalid channel";
    return false;
  }
  const auto find = [&](uint8_t wanted_domain, int8_t &found_value) {
    for (uint32_t i = 0; i < elm.count; ++i) {
      const auto e = elm.entries.subspan(static_cast<size_t>(i) * elm.entry_size,
                                         elm.entry_size);
      if (e[0] == ru && e[1] == ntx && e[2] == wanted_domain &&
          e[3] == wanted_index) {
        found_value = rf_to_mac(e[4]);
        return true;
      }
    }
    return false;
  };
  present = find(static_cast<uint8_t>(domain), value);
  if (!present && domain != RegulatoryDomain::Worldwide)
    present = find(kWorldwide, value);
  if (!present) value = 0;
  return true;
}

template <size_t N>
void bytes_to_words(const std::array<int8_t, N> &bytes,
                    std::span<uint32_t> words) {
  for (size_t i = 0; i < words.size(); ++i) words[i] = pack4(bytes.data() + i * 4);
}

} // namespace

bool build_tx_power_be(const FirmwareImage &firmware, uint16_t aid,
                       uint8_t rfe_type, const Channel &channel,
                       TxPowerBeConfig &config, std::string &error,
                       RegulatoryDomain requested) {
  const uint32_t lmt_id = channel.band == Band::Ghz2 ? kElmLimit2g : kElmLimit5g;
  const uint32_t ru_id = channel.band == Band::Ghz2 ? kElmRuLimit2g : kElmRuLimit5g;
  TxpwrElm byrate_elm, limit_elm, ru_elm;
  if (!select_txpwr_elm(firmware, kElmByrate, aid, rfe_type, 11, byrate_elm, error) ||
      !select_txpwr_elm(firmware, lmt_id, aid, rfe_type, 7, limit_elm, error) ||
      !select_txpwr_elm(firmware, ru_id, aid, rfe_type, 5, ru_elm, error)) return false;

  TxPowerBeConfig built{};
  built.active_regd = requested;
  built.selected_byrate_rfe = byrate_elm.rfe;
  built.selected_limit_rfe = limit_elm.rfe;
  built.selected_ru_limit_rfe = ru_elm.rfe;
  ByrateValues byrate;
  if (!decode_byrate(byrate_elm, byrate, error)) return false;

  const uint8_t band = channel.band == Band::Ghz2 ? 0 : 1;
  std::array<int8_t, 428> byrate_bytes{};
  size_t byrate_pos = 0;
  auto append_rates = [&](uint8_t bw, uint8_t nss, uint8_t rs, uint8_t ofdma,
                          uint8_t first, uint8_t count) {
    for (uint8_t rate = first; rate < first + count; ++rate) {
      if (!get_byrate(byrate, band, bw, rs, ofdma, nss, rate,
                      byrate_bytes[byrate_pos], error)) return false;
      ++byrate_pos;
    }
    return true;
  };
  for (uint8_t bw = 0; bw < 5; ++bw) {
    for (uint8_t nss = 0; nss < 2; ++nss) {
      if (bw <= 1 && nss == 0 && !append_rates(bw, nss, kRsCck, 0, 0, 4)) return false;
      if (nss == 0 && !append_rates(bw, nss, kRsOfdm, 0, 0, 8)) return false;
      if (nss == 0 && !append_rates(bw, nss, kRsMcs, 0, 14, 2)) return false;
      if (nss == 0 && !append_rates(bw, nss, kRsMcs, 1, 14, 2)) return false;
      if (!append_rates(bw, nss, kRsMcs, 0, 0, 14) ||
          !append_rates(bw, nss, kRsHeDcm, 0, 0, 4) ||
          !append_rates(bw, nss, kRsMcs, 1, 0, 14) ||
          !append_rates(bw, nss, kRsHeDcm, 1, 0, 4)) return false;
    }
  }
  if (byrate_pos != byrate_bytes.size()) {
    error = "internal BE by-rate table size mismatch";
    return false;
  }
  bytes_to_words(byrate_bytes, built.by_rate);

  std::array<int8_t, 152> limits{};
  const int center = channel.center;
  const int primary = channel.primary;
  // A missing primary non-BF 1T OFDM row means the firmware has no complete
  // page for the requested domain.  Use Worldwide consistently for all page
  // rows rather than reporting a domain that only partially applied.
  if (requested != RegulatoryDomain::Worldwide) {
    int8_t ignored = 0;
    bool present = false;
    if (!find_limit(limit_elm, channel.band, 0, 0, kRsOfdm, 0, primary,
                    requested, ignored, present, error, false)) return false;
    if (!present) built.active_regd = RegulatoryDomain::Worldwide;
  }
  const RegulatoryDomain active_regd = built.active_regd;
  bool active_ofdm_present = false;
  for (uint8_t ntx = 0; ntx < 2; ++ntx) {
    int8_t *page = limits.data() + ntx * 76;
    auto fill_pair = [&](size_t offset, uint8_t bw, uint8_t rs, int ch) {
      bool present0 = false, present1 = false;
      if (!find_limit(limit_elm, channel.band, bw, ntx, rs, 0, ch, active_regd,
                      page[offset], present0, error) ||
          !find_limit(limit_elm, channel.band, bw, ntx, rs, 1, ch, active_regd,
                      page[offset + 1], present1, error)) return false;
      if (ntx == 0 && offset == 4) active_ofdm_present = present0;
      return true;
    };
    if (channel.bw == 0) {
      if ((channel.band == Band::Ghz2 &&
           (!fill_pair(0, 0, kRsCck, center) || !fill_pair(2, 1, kRsCck, center))) ||
          !fill_pair(4, 0, kRsOfdm, center) || !fill_pair(6, 0, kRsMcs, center)) return false;
    } else if (channel.bw == 1) {
      if ((channel.band == Band::Ghz2 &&
           (!fill_pair(0, 0, kRsCck, center - 2) || !fill_pair(2, 1, kRsCck, center))) ||
          !fill_pair(4, 0, kRsOfdm, primary) ||
          !fill_pair(6, 0, kRsMcs, center - 2) || !fill_pair(8, 0, kRsMcs, center + 2) ||
          !fill_pair(38, 1, kRsMcs, center)) return false;
    } else if (channel.bw == 2) {
      if (!fill_pair(4, 0, kRsOfdm, primary)) return false;
      for (int i = 0; i < 4; ++i)
        if (!fill_pair(6 + i * 2, 0, kRsMcs, center - 6 + i * 4)) return false;
      for (int i = 0; i < 2; ++i)
        if (!fill_pair(38 + i * 2, 1, kRsMcs, center - 4 + i * 8)) return false;
      if (!fill_pair(54, 2, kRsMcs, center)) return false;
      int8_t left[2], right[2];
      for (uint8_t bf = 0; bf < 2; ++bf) {
        bool left_present = false, right_present = false;
        if (!find_limit(limit_elm, channel.band, 1, ntx, kRsMcs, bf, center - 4,
                        active_regd, left[bf], left_present, error) ||
            !find_limit(limit_elm, channel.band, 1, ntx, kRsMcs, bf, center + 4,
                        active_regd, right[bf], right_present, error)) return false;
        page[68 + bf] = std::min(left[bf], right[bf]);
      }
    } else {
      error = "BE TX-power builder supports only 20/40/80 MHz channels";
      return false;
    }
  }
  bytes_to_words(limits, built.limit);

  std::array<int8_t, 160> ru_limits{};
  const int subchannels = 1 << channel.bw;
  bool active_ru_present = false;
  for (uint8_t ntx = 0; ntx < 2; ++ntx) {
    int8_t *page = ru_limits.data() + ntx * 80;
    for (int i = 0; i < subchannels; ++i) {
      const int subchannel = center - (subchannels - 1) * 2 + i * 4;
      for (uint8_t ru = 0; ru < 5; ++ru) {
        bool present = false;
        if (!find_ru_limit(ru_elm, channel.band, ru, ntx, subchannel, active_regd,
                           page[ru * 16 + i], present, error)) return false;
        if (ntx == 0 && i == 0 && ru == 0) active_ru_present = present;
      }
    }
  }
  bytes_to_words(ru_limits, built.ru_limit);

  constexpr std::array<uint8_t, 8> offset_order{4, 3, 2, 1, 0, 7, 6, 5};
  for (size_t i = 0; i < offset_order.size(); ++i) {
    int8_t value = 0;
    if (!get_byrate(byrate, band, 0, kRsOffset, 0, 0, offset_order[i], value,
                    error)) return false;
    built.rate_offset |= (static_cast<uint32_t>(value) & 0xfu) << (i * 4);
  }
  const size_t byrate_slot = ByrateValues::index(band, channel.bw, kRsOfdm, 0, 0, 0);
  if (!byrate.present[byrate_slot] || !active_ofdm_present || !active_ru_present) {
    error = "firmware TX-power ELM lacks an active " +
            std::string(regulatory_domain_name(active_regd)) + " OFDM/RU value";
    return false;
  }
  if (!select_ofdm_shape(firmware, aid, rfe_type, channel.band, active_regd,
                         built.ofdm_triangular, error))
    return false;
  config = built;
  return true;
}

bool configure_tx_power_be(Rtw89Proxy &proxy, const TxPowerBeConfig &config,
                           std::string &error) {
  static_assert(TxPowerBeConfig{}.by_rate.size() == (R_BE_PWR_BY_RATE_MAX - R_BE_PWR_BY_RATE) / 4 + 1);
  static_assert(TxPowerBeConfig{}.limit.size() == (R_BE_PWR_LMT_MAX - R_BE_PWR_LMT) / 4 + 1);
  static_assert(TxPowerBeConfig{}.ru_limit.size() == (R_BE_PWR_RU_LMT_MAX - R_BE_PWR_RU_LMT) / 4 + 1);
  std::vector<REGPROXY_OP> ops;
  ops.reserve(config.by_rate.size() + config.limit.size() + config.ru_limit.size() + 1);
  for (size_t i = 0; i < config.by_rate.size(); ++i)
    ops.push_back({R_BE_PWR_BY_RATE + static_cast<uint32_t>(i * 4),
                   config.by_rate[i], 4, REGPROXY_WRITE, 0});
  for (size_t i = 0; i < config.limit.size(); ++i)
    ops.push_back({R_BE_PWR_LMT + static_cast<uint32_t>(i * 4),
                   config.limit[i], 4, REGPROXY_WRITE, 0});
  for (size_t i = 0; i < config.ru_limit.size(); ++i)
    ops.push_back({R_BE_PWR_RU_LMT + static_cast<uint32_t>(i * 4),
                   config.ru_limit[i], 4, REGPROXY_WRITE, 0});
  ops.push_back({R_BE_PWR_RATE_OFST_CTRL, config.rate_offset, 4, REGPROXY_WRITE, 0});
  if (!proxy.batch(ops)) {
    error = "write firmware-derived BE TX power tables failed";
    return false;
  }
  // rtw8922a_set_tx_shape, R_BEDGE3/B_BEDGE_CFG through the BE PHY0 window.
  return update(proxy, 0x26c04, 3u, config.ofdm_triangular ? 1u : 0u, error,
                "configure OFDM TX shape");
}

namespace {

template <size_t N>
void write_le32_word(std::array<std::uint8_t, N> &buf, size_t dword_index, std::uint32_t value) {
  const size_t byte_off = dword_index * 4;
  buf[byte_off + 0] = static_cast<std::uint8_t>(value & 0xffu);
  buf[byte_off + 1] = static_cast<std::uint8_t>((value >> 8) & 0xffu);
  buf[byte_off + 2] = static_cast<std::uint8_t>((value >> 16) & 0xffu);
  buf[byte_off + 3] = static_cast<std::uint8_t>((value >> 24) & 0xffu);
}

std::uint8_t addr_hash(const std::array<std::uint8_t, 6> &addr) {
  std::uint8_t h = 0;
  for (const auto b : addr) h ^= b;
  return h;
}

} // namespace

std::array<std::uint8_t, 4> build_role_maintain_h2c(std::uint8_t mac_id, bool remove,
                                                    NetType net_type) {
  std::array<std::uint8_t, 4> buf{};
  const std::uint32_t upd_mode = remove ? 1u : 0u; // RTW89_ROLE_REMOVE / CREATE
  // core.c: station=1; NL80211_IFTYPE_ADHOC maps to RTW89_WIFI_ROLE_ADHOC=4.
  const std::uint32_t wifi_role = net_type == NetType::AdHoc ? 4u : 1u;
  const std::uint32_t w0 = static_cast<std::uint32_t>(mac_id) | (upd_mode << 10) |
                           (wifi_role << 13);
  write_le32_word(buf, 0, w0);
  return buf;
}

std::array<std::uint8_t, 12> build_join_info_v1_h2c(std::uint8_t mac_id,
                                                     bool dis_conn,
                                                     NetType net_type) {
  std::array<std::uint8_t, 12> buf{};
  /* fw.c: rtw89_fw_h2c_join_info, BE v1.  The standalone backend has one
   * station/no-link role on band 0 / port 0 and sends the disconnect update
   * before installing the address CAM. */
  // fw.h: NET_TYPE is W0[25:24], WIFI_ROLE is W0[29:26].
  const std::uint32_t wifi_role = net_type == NetType::AdHoc ? 4u : 1u;
  const std::uint32_t w0 = static_cast<std::uint32_t>(mac_id) |
                           (dis_conn ? 1u << 8 : 0u) |
                           (static_cast<std::uint32_t>(net_type) << 24) |
                           (wifi_role << 26);
  // The unassociated single-link VIF has no negotiated HE/EHT capabilities.
  // fw.c: main MACID, MLSR, and the 256 us EMLSR padding/transition defaults.
  const std::uint32_t w1 = (static_cast<std::uint32_t>(mac_id) << 4) |
                           (1u << 12) | (4u << 16) | (5u << 19);
  write_le32_word(buf, 0, w0);
  write_le32_word(buf, 1, w1);
  return buf;
}

std::array<std::uint8_t, 132> build_default_cmac_tbl_g7(std::uint8_t mac_id, bool tx_rpt_en) {
  std::array<std::uint8_t, 132> buf{};
  // Indices: 0=c0, 1..16=w0..w15, 17..32=m0..m15 (fw.h rtw89_h2c_cctlinfo_ud_g7)
  write_le32_word(buf, 0, static_cast<std::uint32_t>(mac_id & 0x7fu) | (1u << 7));
  // fw.c: MGQ_RPT_EN controls optional firmware TX reports. RPQ releases
  // are generated separately by WDRLS for both data and management queues.
  write_le32_word(buf, 1, 4u | (tx_rpt_en ? (1u << 21) : 0u));
  write_le32_word(buf, 1 + 16, 0xfff7ffffu);
  write_le32_word(buf, 2, 4u | (0xau << 16) | (4u << 28));
  write_le32_word(buf, 2 + 16, 0xffffffffu);
  write_le32_word(buf, 3 + 16, 0xffffffffu);
  write_le32_word(buf, 4 + 16, 0xffffffffu);
  write_le32_word(buf, 5, 0xffffu << 16);
  write_le32_word(buf, 5 + 16, 0xffffdfffu);
  write_le32_word(buf, 6, 2u | (2u << 2) | (2u << 4) | (2u << 6) | (2u << 8));
  write_le32_word(buf, 6 + 16, 0xffff7fffu);
  write_le32_word(buf, 7, 0xbu << 12);
  write_le32_word(buf, 7 + 16, 0x80ffffffu);
  write_le32_word(buf, 8, 1u | (1u << 3) | (1u << 8) | (1u << 15) | (0xbu << 16));
  write_le32_word(buf, 8 + 16, 0xefffefffu);
  write_le32_word(buf, 9 + 16, 0x0000ffffu);
  write_le32_word(buf, 15 + 16, 0xffffffffu);
  write_le32_word(buf, 16 + 16, 0x0fffffffu);
  return buf;
}

std::array<std::uint8_t, 132> build_ampdu_cmac_tbl_g7(std::uint8_t mac_id,
                                                       std::uint16_t agg_num) {
  std::array<std::uint8_t, 132> buf{};

  // fw.c: rtw89_fw_h2c_ampdu_cmac_tbl_g7.  The firmware's BA window
  // selector is not the negotiated window itself:
  //   <= 0x20 -> 3, <= 0x40 -> 0, <= 0x80 -> 1, <= 0x100 -> 2,
  //   <= 0x200 -> 4, <= 0x400 -> 5; values above 0x400 retain 0.
  std::uint32_t ba_bmap = 0;
  if (agg_num <= 0x20u)
    ba_bmap = 3u;
  else if (agg_num <= 0x40u)
    ba_bmap = 0u;
  else if (agg_num <= 0x80u)
    ba_bmap = 1u;
  else if (agg_num <= 0x100u)
    ba_bmap = 2u;
  else if (agg_num <= 0x200u)
    ba_bmap = 4u;
  else if (agg_num <= 0x400u)
    ba_bmap = 5u;

  // CCTLINFO_G7_C0_MACID = GENMASK(6, 0), CCTLINFO_G7_C0_OP = BIT(7).
  write_le32_word(buf, 0, static_cast<std::uint32_t>(mac_id & 0x7fu) | (1u << 7));
  // CCTLINFO_G7_W3_BA_BMAP = GENMASK(14, 12); m3 carries the field mask.
  write_le32_word(buf, 1 + 3, ba_bmap << 12);
  write_le32_word(buf, 1 + 16 + 3, 0x00007000u);
  return buf;
}

std::array<std::uint8_t, 132> build_default_dmac_tbl_v2(std::uint8_t mac_id) {
  std::array<std::uint8_t, 132> buf{};
  // Indices: 0=c0, 1..16=w0..w15, 17..32=m0..m15 (cam.h rtw89_h2c_dctlinfo_ud_v2)
  write_le32_word(buf, 0, static_cast<std::uint32_t>(mac_id & 0x7fu) | (1u << 7));
  for (size_t w = 0; w <= 3; ++w) write_le32_word(buf, 17 + w, 0xffffffffu);
  // DCTLINFO_V2_W4_ALL = GENMASK(31, 5); bits 0..4 are reserved.
  write_le32_word(buf, 17 + 4, 0xffffffe0u);
  write_le32_word(buf, 17 + 5, 0xffffff0fu);
  for (size_t w = 6; w <= 11; ++w) write_le32_word(buf, 17 + w, 0xffffffffu);
  write_le32_word(buf, 17 + 12, 0x0000ffffu);
  return buf;
}

std::array<std::uint8_t, 256> build_macid_pause_sleep_h2c(std::uint8_t mac_id, bool pause) {
  std::array<std::uint8_t, 256> buf{};
  const size_t grp = mac_id / 32;
  const std::uint32_t bit = 1u << (mac_id % 32);
  // n[0]: pause_grp[4] (dwords 0..3), pause_mask_grp[4] (4..7),
  // sleep_grp[4] (8..11), sleep_mask_grp[4] (12..15).
  write_le32_word(buf, 4 + grp, bit);
  write_le32_word(buf, 12 + grp, bit);
  if (pause) {
    write_le32_word(buf, grp, bit);
    write_le32_word(buf, 8 + grp, bit);
  }
  return buf;
}

std::array<std::uint8_t, 8> build_rx_ba_cam_v1(std::uint8_t mac_id,
                                                std::uint8_t entry,
                                                std::uint8_t tid,
                                                std::uint16_t ssn,
                                                std::uint16_t window,
                                                bool valid) {
  std::array<std::uint8_t, 8> buf{};

  // fw.c: rtw89_fw_h2c_ba_cam_v1.  This is the RX BA CAM bitmap-size
  // selector, not the literal negotiated window.  Keep the strict Linux
  // boundary: a 64-frame window remains selector 0; selector 4 starts at 65.
  std::uint32_t bmap_size = 0;
  if (window > 512u)
    bmap_size = 10u;
  else if (window > 256u)
    bmap_size = 8u;
  else if (window > 64u)
    bmap_size = 4u;

  // fw.h: RTW89_H2C_BA_CAM_V1_W0_*.  INIT_REQ is required for both adding
  // and invalidating a standard entry; invalidation changes only VALID.
  const std::uint32_t w0 = (valid ? 1u : 0u) | (1u << 1) |
                           ((static_cast<std::uint32_t>(tid) & 0xfu) << 4) |
                           (static_cast<std::uint32_t>(mac_id) << 8) |
                           (bmap_size << 16) |
                           ((static_cast<std::uint32_t>(ssn) & 0xfffu) << 20);
  // Band-select and MLD-enable remain zero for the standalone band-0,
  // non-MLD session.  `entry` is already the physical slot supplied by the
  // caller; Linux adds bacam_dynamic_num before calling this command.  The
  // preceding V1 BA-CAM init-users commands reserve physical slots 0..7.
  const std::uint32_t w1 = (1u << 8) |
                           (static_cast<std::uint32_t>(entry) << 24);
  write_le32_word(buf, 0, w0);
  write_le32_word(buf, 1, w1);
  return buf;
}

namespace {

std::array<std::uint8_t, 60> build_addr_cam_v0_h2c_impl(
    const std::array<std::uint8_t, 6> &self_mac,
    const std::array<std::uint8_t, 6> &tma,
    const std::array<std::uint8_t, 6> &bssid,
    std::uint8_t addr_cam_idx, std::uint8_t mac_id, bool valid,
    NetType net_type, bool bssid_valid) {
  std::array<std::uint8_t, 60> buf{};
  const std::uint32_t v = valid ? 1u : 0u;
  const std::uint32_t sma_h = addr_hash(self_mac);
  const std::uint32_t tma_h = addr_hash(tma);
  const auto u32_4 = [](const std::uint8_t *p) -> std::uint32_t {
    return static_cast<std::uint32_t>(p[0]) | (static_cast<std::uint32_t>(p[1]) << 8) |
           (static_cast<std::uint32_t>(p[2]) << 16) | (static_cast<std::uint32_t>(p[3]) << 24);
  };
  // cam.c: RTL8922A uses a short CAM SRAM entry even with the v0 H2C.
  // FWCMD_SET_ADDR_IDX/OFFSET/LEN occupy word 1; this keeps offset zero.
  write_le32_word(buf, 1, static_cast<std::uint32_t>(addr_cam_idx) |
                              (0x20u << 16)); // ADDR_CAM_ENT_SHORT_SIZE
  write_le32_word(buf, 2, v | (static_cast<std::uint32_t>(net_type) << 1) |
                              (sma_h << 16) | (tma_h << 24));
  write_le32_word(buf, 4, u32_4(self_mac.data()));
  write_le32_word(buf, 5, static_cast<std::uint32_t>(self_mac[4]) |
                              (static_cast<std::uint32_t>(self_mac[5]) << 8) |
                              (static_cast<std::uint32_t>(tma[0]) << 16) |
                              (static_cast<std::uint32_t>(tma[1]) << 24));
  write_le32_word(buf, 6, u32_4(tma.data() + 2));
  write_le32_word(buf, 8, static_cast<std::uint32_t>(mac_id));
  write_le32_word(buf, 9, 2u << 16); // RTW89_ADDR_CAM_SEC_NORMAL; no keys installed
  write_le32_word(buf, 12, (8u << 16)); // bssid_idx=0, offset=0, len=BSSID_CAM_ENT_SIZE(8)
  write_le32_word(buf, 13, (bssid_valid ? 1u : 0u) | (0x3fu << 2) |
                               (static_cast<std::uint32_t>(bssid[0]) << 16) |
                               (static_cast<std::uint32_t>(bssid[1]) << 24));
  write_le32_word(buf, 14, u32_4(bssid.data() + 2));
  return buf;
}

} // namespace

std::array<std::uint8_t, 60> build_addr_cam_v0_h2c(
    const std::array<std::uint8_t, 6> &self_mac,
    const std::array<std::uint8_t, 6> &bssid,
    std::uint8_t mac_id, bool valid, NetType net_type) {
  // Preserve the original self/no-link encoder: address-CAM index 0, with
  // the BSSID also used as TMA and matching BSSID-CAM validity.
  return build_addr_cam_v0_h2c_impl(self_mac, bssid, bssid, 0, mac_id, valid,
                                    net_type, valid);
}

std::array<std::uint8_t, 60> build_peer_addr_cam_v0_h2c(
    const std::array<std::uint8_t, 6> &self_mac,
    const std::array<std::uint8_t, 6> &peer_mac,
    const std::array<std::uint8_t, 6> &bssid, bool valid) {
  // Linux cam.c: peer addr_cam uses link_sta->addr as TMA, while the shared
  // AWDL BSSID-CAM remains index 0 and valid across peer invalidation.
  return build_addr_cam_v0_h2c_impl(self_mac, peer_mac, bssid, 1, 1, valid,
                                    NetType::AdHoc, true);
}

} // namespace rtw89::mac
