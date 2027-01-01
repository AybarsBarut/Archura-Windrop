// SPDX-License-Identifier: BSD-3-Clause OR GPL-2.0-only
/* RTL8922AE BE MAC bring-up and monitor receive controls.
 *
 * The register order in the implementation follows the pinned rtw89
 * mac_be.c/pci_be.c sources.  This interface deliberately does not own any
 * DMA ring. The adapter programs CH12 for firmware, CH0 for data, CH8 for
 * management, and the RXQ and RPQ receive rings.
 */
#pragma once

#include "rtw89_fw.h"
#include "rtw89_proxy.h"
#include "rtw89_regs.h"
#include "rtw89_stage.h"

#include <array>
#include <cstdint>
#include <string>
#include <string_view>

namespace rtw89::mac {

// core.h: rtw89_regulation_type.  These values are part of the firmware
// table ABI; neither insert new values in the middle nor renumber them.
enum class RegulatoryDomain : uint8_t {
  Worldwide = 0,
  Etsi = 1,
  Fcc = 2,
  Mkk = 3,
  Na = 4,
  Ic = 5,
  Kcc = 6,
  Acma = 7,
  Ncc = 8,
  Mexico = 9,
  Chile = 10,
  Ukraine = 11,
  Cn = 12,
  Qatar = 13,
  Uk = 14,
  Thailand = 15,
  Nz = 16,
  Br = 17,
  Ar = 18,
};
static_assert(static_cast<uint8_t>(RegulatoryDomain::Worldwide) == 0 &&
              static_cast<uint8_t>(RegulatoryDomain::Etsi) == 1 &&
              static_cast<uint8_t>(RegulatoryDomain::Fcc) == 2 &&
              static_cast<uint8_t>(RegulatoryDomain::Mkk) == 3 &&
              static_cast<uint8_t>(RegulatoryDomain::Ic) == 5 &&
              static_cast<uint8_t>(RegulatoryDomain::Cn) == 12 &&
              static_cast<uint8_t>(RegulatoryDomain::Ar) == 18);

[[nodiscard]] bool valid_country_code(std::string_view country) noexcept;
[[nodiscard]] RegulatoryDomain regulatory_domain_for_country(std::string_view country) noexcept;
[[nodiscard]] const char *regulatory_domain_name(RegulatoryDomain domain) noexcept;

bool sys_init_be(Rtw89Proxy &proxy, std::string &error);
bool trx_init_be(Rtw89Proxy &proxy, uint8_t cv, std::string &error);

struct RegisterUpdate {
  uint32_t address;
  uint32_t mask;
  uint32_t value;
};

// mac_be.c: set_host_rpr_be, RTL8922A PCIe packet-on-host mode. Queue 1
// feeds RPQ. Enable TXOK, retry limit, lifetime expiry, and MACID drop.
inline constexpr std::array kHostReleaseReports{
    RegisterUpdate{rtw89_regs::R_BE_WDRLS_CFG, rtw89_regs::B_BE_WDRLS_MODE_MASK, 0},
    RegisterUpdate{rtw89_regs::R_BE_RLSRPT0_CFG0, rtw89_regs::B_BE_RLSRPT0_QID_MASK, 1},
    RegisterUpdate{rtw89_regs::R_BE_RLSRPT0_CFG1, rtw89_regs::B_BE_RLSRPT0_FLTR_MAP_MASK |
                       rtw89_regs::B_BE_RLSRPT0_TO_MASK | rtw89_regs::B_BE_RLSRPT0_AGGNUM_MASK,
                   (0xfu << 24) | (255u << 16) | 30u},
};

// mac_be.c: cmac_com_init_be and trxptcl_init_be, CMAC0 on RTL8922A.
// Channel tuning replaces the reset subband counts with the primary subband.
inline constexpr RegisterUpdate kTxSubbandCounts{rtw89_regs::R_BE_TX_SUB_BAND_VALUE, 0xffff, 0x1248};
inline constexpr std::array kProtocolResponses{
    RegisterUpdate{rtw89_regs::R_BE_TRXPTCL_RESP_0, 0xffff, 0x110a}, // OFDM and CCK SIFS
    RegisterUpdate{rtw89_regs::R_BE_WMAC_ACK_BA_RESP_LEGACY, 1u << 1, 0},
    RegisterUpdate{rtw89_regs::R_BE_WMAC_ACK_BA_RESP_HE, 1u << 1, 0},
    RegisterUpdate{rtw89_regs::R_BE_WMAC_ACK_BA_RESP_EHT_LEG_PUNC, 1u << 1, 0},
    RegisterUpdate{rtw89_regs::R_BE_RXTRIG_TEST_USER_2, 1u << 20, 1u << 20}, // Trigger FCS check
    RegisterUpdate{rtw89_regs::R_BE_TRXPTCL_RESP_1, ~0x1f300fffu, 0}, // Keep FTM, DOPPLEB, DCM, ref rate
};

constexpr RegisterUpdate protocol_response_rates(uint8_t cv) {
  // Keep rate enables, CCK, and RSC. RTL8922A cut A forces RSC to one.
  return cv == 0 ? RegisterUpdate{rtw89_regs::R_BE_PTCL_RRSR1, ~0x1f0fu, 1u << 6}
                 : RegisterUpdate{rtw89_regs::R_BE_PTCL_RRSR1, ~0x1fcfu, 0};
}

enum class NetType : uint8_t { NoLink = 0, AdHoc = 1 };
enum class RxFilter { Default, Monitor, Directed, Awdl };

constexpr RegisterUpdate port0_config(NetType net_type) {
  // reg.h: PORT_CFG_P0 reports, TSF update, beacon BSSID fit/TX, TBTT and break setup.
  constexpr uint32_t port_enable = 1u << 2;
  constexpr uint32_t net_type_mask = 3u << 10;
  constexpr uint32_t beacon_tsf_state = 0x1301bu;
  return {rtw89_regs::R_BE_PORT_CFG_P0, beacon_tsf_state | net_type_mask | port_enable, port_enable |
          (static_cast<uint32_t>(net_type) << 10)};
}

constexpr RegisterUpdate rx_filter(RxFilter filter) {
  // reg.h: B_BE_UID_FILTER_MASK, B_BE_A_FTM_REQ and address acceptance
  // bits in R_BE_RX_FLTR_OPT. The MPDU-limit field is preserved.
  constexpr uint32_t common = (15u << 24) | (1u << 14);
  constexpr uint32_t sniffer = 1u << 0;
  constexpr uint32_t a1_match = 1u << 1;
  constexpr uint32_t group_addresses = (1u << 3) | (1u << 2);
  uint32_t acceptance = 0xbe; // DEFAULT_BE_RX_FLTR
  if (filter == RxFilter::Monitor) acceptance = sniffer | group_addresses;
  if (filter == RxFilter::Directed) acceptance = a1_match | group_addresses;
  // AWDL Data RX needs sniffer mode even with multicast and broadcast enabled.
  // Retain A1 acceptance with the ad-hoc port and address CAM identity.
  if (filter == RxFilter::Awdl) acceptance = sniffer | a1_match | group_addresses;
  return {0x11420, (0xffu << 24) | (1u << 22) | (1u << 14) | 0x3bffu, common | acceptance};
}

bool mac_enable_bb_rf(Rtw89Proxy &proxy, std::string &error);

/* PCIe mac_post_init: LTR, WPDMA, active TX channel enables and MIT. */
bool mac_post_init_be(Rtw89Proxy &proxy, std::string &error);

bool configure_port0(Rtw89Proxy &proxy, std::string &error, NetType net_type = NetType::NoLink);

/* Select CMAC0 address acceptance while forwarding all 802.11 subtypes
 * and retaining the normal FCS/error-drop policy. */
bool configure_receive_filter(Rtw89Proxy &proxy, RxFilter filter, std::string &error);

/* Enable the 8-byte PHY report and PPDU status DMA records consumed by the
 * Phase 1 RX descriptor parser.  This is intentionally separate from
 * configure_monitor_rx: callers run it after PHY setup and before late MAC
 * initialization. */
bool configure_rx_reports(Rtw89Proxy &proxy, bool enable, std::string &error);

/* Pure ELM decoder used by configure_tx_power_be and its offline tests.  Word
 * order exactly follows the three BE TPU register windows in phy_be.c. */
struct TxPowerBeConfig {
  bool ofdm_triangular = false;
  // Domain actually applied to the programmed page.  This is the requested
  // domain when its primary non-BF OFDM row exists, otherwise Worldwide.
  RegulatoryDomain active_regd = RegulatoryDomain::Worldwide;
  std::array<uint32_t, 107> by_rate{};
  std::array<uint32_t, 38> limit{};
  std::array<uint32_t, 40> ru_limit{};
  uint32_t rate_offset = 0;
  uint8_t selected_byrate_rfe = 0;
  uint8_t selected_limit_rfe = 0;
  uint8_t selected_ru_limit_rfe = 0;
};

bool build_tx_power_be(const FirmwareImage &firmware, uint16_t aid,
                       uint8_t rfe_type, const Channel &channel,
                       TxPowerBeConfig &config, std::string &error,
                       RegulatoryDomain requested = RegulatoryDomain::Worldwide);

/* Program CMAC0's channel-dependent TPU tables from the decoded ELM page. */
bool configure_tx_power_be(Rtw89Proxy &proxy, const TxPowerBeConfig &config,
                           std::string &error);

/* Build H2C payloads matching fw.c / cam.c / fw.h for RTL8922AE (0.35.80.3):
 *  - role_maintain (1/8/4, 4 bytes)
 *  - default CMAC control table g7 (1/5/0x11, 132 bytes)
 *  - A-MPDU CMAC table g7 (1/5/0x11, 132 bytes)
 *  - default DMAC control table v2 (1/5/0x0c, 132 bytes)
 *  - macid pause/sleep v1 (1/9/0x28, 256 bytes)
 *  - address+BSSID CAM v0 (1/6/0, 60 bytes)
 *  - RX Block Ack CAM v1 (1/0xc/1, 8 bytes) */
std::array<uint8_t, 4> build_role_maintain_h2c(
    uint8_t mac_id, bool remove, NetType net_type = NetType::NoLink);
/* Build the 12-byte BE v1 JOININFO payload used to disconnect the initial
 * station/no-link role before CAM creation. */
std::array<uint8_t, 12> build_join_info_v1_h2c(
    uint8_t mac_id, bool dis_conn, NetType net_type = NetType::NoLink);
std::array<uint8_t, 132> build_default_cmac_tbl_g7(uint8_t mac_id, bool tx_rpt_en);
/* Linux rtw89_fw_h2c_ampdu_cmac_tbl_g7: agg_num is the minimum negotiated
 * TX BA window across the peer's active TIDs. The returned bytes are the
 * command payload; the transport adds the H2C header. */
std::array<uint8_t, 132> build_ampdu_cmac_tbl_g7(uint8_t mac_id,
                                                 uint16_t agg_num);
std::array<uint8_t, 132> build_default_dmac_tbl_v2(uint8_t mac_id);
std::array<uint8_t, 256> build_macid_pause_sleep_h2c(uint8_t mac_id, bool pause);
/* Build the two-dword RTL8922A RX BA CAM v1 payload.  `entry` is the
 * physical BA CAM slot encoded in W1[31:24]; this helper does not allocate a
 * slot or add the chip's dynamic-entry offset.  For Linux's RTL8922A
 * allocator, static indices 0..23 become physical slots 8..31 because
 * bacam_dynamic_num is 8.  `mac_feat_init` reserves physical slots 0..3 for
 * band 0 and 4..7 for band 1 (the V1 dynamic-init helper itself is a no-op),
 * so entry 0 is not a standard peer slot.  Band 0 and non-MLD are fixed here.
 * `window` follows Linux's BA buffer-size mapping: <=64 -> 0, <=256 -> 4,
 * <=512 -> 8, and >512 -> 10.  The transport adds the H2C header (cat=1,
 * class=0xc, func=1, receive ack=0, done ack=1). */
std::array<uint8_t, 8> build_rx_ba_cam_v1(
    uint8_t mac_id, uint8_t entry, uint8_t tid, uint16_t ssn,
    uint16_t window, bool valid);
std::array<uint8_t, 60> build_addr_cam_v0_h2c(const std::array<uint8_t, 6> &self_mac,
                                              const std::array<uint8_t, 6> &bssid,
                                              uint8_t mac_id, bool valid,
                                              NetType net_type = NetType::NoLink);
/* Build the ad-hoc peer entry at address-CAM index 1 / MACID 1. The shared
 * BSSID-CAM index 0 remains valid even when valid=false invalidates the peer. */
std::array<uint8_t, 60> build_peer_addr_cam_v0_h2c(
    const std::array<uint8_t, 6> &self_mac,
    const std::array<uint8_t, 6> &peer_mac,
    const std::array<uint8_t, 6> &bssid, bool valid);

} // namespace rtw89::mac
