// SPDX-License-Identifier: GPL-2.0-only
/* Checks that need no card: the firmware ABI struct sizes the driver depends
 * on, that each bundled Qu/QuZ firmware parses into the section layout
 * and command versions the bring-up expects, and the radio backend contract
 * (tests/radio_backend_test.h).
 * Usage: iwx_selftest <firmware dir> */
#include <cstdio>
#include <deque>
#include <string>

#include "../src/iwxreg.h"
#include "../src/iwx_igtk_cmd.h"
#include "../src/iwx_mld_cmd.h"
#include "../src/be201_tx_agg.h"
#include "../src/iwx_channel.h"
#include "../src/iwx_pci.h"
#include "../src/iwx_soc.h"
#include "../src/iwx_listener.h"
#include "dma_runs.h"
#include "../src/cards.h"
#include "../src/so_gf_ba.h"
#include "../src/fw.h"
#include "awdl_policy.h"
#include "coex_plan.h"
#include "sta_yield.h"
#include "ma_yield_test.h"
#include "../src/iwx_input.h"
#include "crypto.h"
#include "rx_reorder.h"
#include "wpa3.h"
#include "sta_he.h"
#include "wifi_sta.h"
#include "sta_mac_nat.h"
#include "sta_tx_policy.h"
#include "radio_backend_test.h"
#include <cstring>
#include <vector>

static int failures = 0;

#define EXPECT_SIZE(type, n)                                                            \
  do {                                                                                  \
    if (sizeof(type) != (n)) {                                                          \
      std::printf("FAIL sizeof(%s) = %zu, expected %d\n", #type, sizeof(type), (n));    \
      failures++;                                                                       \
    } else {                                                                            \
      std::printf("ok   sizeof(%s) = %d\n", #type, (n));                                \
    }                                                                                   \
  } while (0)

int main(int argc, char **argv) {
  EXPECT_SIZE(IgtkCmdV2, 52);
  uint8_t tkip_api[16] = {};
  if (fw_supports_tkip(tkip_api)) {
    std::printf("FAIL TKIP accepted without MIC keys and receive validation\n");
    failures++;
  }
  tkip_api[kFwApiTkipMicKeys / 8] |= 1u << (kFwApiTkipMicKeys % 8);
  tkip_api[kFwApiDeprecateTtak / 8] |= 1u << (kFwApiDeprecateTtak % 8);
  if (!fw_supports_tkip(tkip_api)) {
    std::printf("FAIL TKIP rejected with both required firmware capabilities\n");
    failures++;
  }
  // Compare the entire firmware command against bytes, not a second C++ struct.
  const uint8_t test_igtk[16] = {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16};
  for (unsigned id : {4u, 5u}) {
    const auto cmd = iwx_igtk_cmd_v2(id, test_igtk, 0x060504030201ULL);
    uint8_t expected[52] = {2};
    std::memcpy(expected + 4, test_igtk, 16);
    expected[36] = static_cast<uint8_t>(id);
    // AP station 0 at offset 40; little-endian receive sequence at 44.
    for (unsigned i = 0; i < 6; ++i) expected[44 + i] = static_cast<uint8_t>(i + 1);
    if (std::memcmp(&cmd, expected, sizeof(expected)) != 0) {
      std::printf("FAIL MGMT_MCAST_KEY v2 wire image for slot %u\n", id);
      ++failures;
    }
    uint8_t wide[32];
    for (unsigned i = 0; i < 32; ++i) wide[i] = uint8_t(1 + i);
    const auto gmac = iwx_igtk_cmd_v2(id, wide, 0x060504030201ULL, true);
    expected[0] = 5;
    expected[1] = 0x10;
    std::memcpy(expected + 4, wide, 32);
    if (std::memcmp(&gmac, expected, sizeof(expected))) {
      std::printf("FAIL BIP-GMAC-256 wire image for slot %u\n", id);
      ++failures;
    }
  }
  static_assert(iwx_primary80_position(140) == IWX_PHY_VHT_CTRL_POS_1_ABOVE);
  static_assert(iwx_primary80_position(136) == IWX_PHY_VHT_CTRL_POS_1_BELOW);
  static_assert(iwx_primary80_position(144) == IWX_PHY_VHT_CTRL_POS_2_ABOVE);
  static_assert(iwx_primary80_position(149) == IWX_PHY_VHT_CTRL_POS_2_BELOW);
  static_assert(iwx_primary80_position(14) == -1 && iwx_primary80_position(146) == -1);
  static_assert(cards::ty_tx_ba_offload(0x420, 256, true, 3));
  static_assert(!cards::ty_tx_ba_offload(0x420, 128, true, 3));
  static_assert(!cards::ty_tx_ba_offload(0x430, 256, true, 3));
  static_assert(!cards::ty_tx_ba_offload(0x420, 256, false, 3));
  static_assert(!cards::ty_tx_ba_offload(0x420, 256, true, 4));
  static_assert(cards::so_gf_tx_ba_offload(true, 256, true, 3));
  static_assert(!cards::so_gf_tx_ba_offload(false, 256, true, 3));
  static_assert(!cards::so_gf_tx_ba_offload(true, 128, true, 3));
  static_assert(!cards::so_gf_tx_ba_offload(true, 512, true, 3));
  static_assert(!cards::so_gf_tx_ba_offload(true, 256, false, 3));
  static_assert(!cards::so_gf_tx_ba_offload(true, 256, true, 4));
  static_assert(cards::is_ax201_sof_hr2(0x7AF0, 0x00748086, 0x430, 0x0010a100));
  static_assert(!cards::is_ax201_sof_hr2(0x7AF0, 0x00741028, 0x430, 0x0010a100));
  static_assert(!cards::is_ax201_sof_hr2(0x7AF0, 0x00740000, 0x430, 0x0010a100));
  static_assert(!cards::is_ax201_sof_hr2(0x7AF0, 0x00748086, 0x370, 0x0010a100));
  static_assert(!cards::is_ax201_sof_hr2(0x7AF0, 0x00748086, 0x430, 0x0010d000));
  static_assert(!cards::is_ax201_sof_hr2(0x7AF0, 0x00748086, 0x430, 0x1010a100));
  static_assert(!cards::is_ax201_sof_hr2(0x7AF0, 0x00908086, 0x430, 0x0010a100));
  static_assert(!cards::is_ax201_sof_hr2(0x43F0, 0x00748086, 0x354, 0x0010a100));
  static_assert(iwx_soc_ltr_flags(cards::kLtr200, true, 2) == 0x04);
  static_assert(iwx_soc_ltr_flags(cards::kLtr200, true, 1) == 0);
  static_assert(iwx_soc_ltr_flags(cards::kLtr200, true, IWX_FW_CMD_VER_UNKNOWN) == 0);
  static_assert(iwx_soc_ltr_flags(cards::kLtr200, false, 2) == 0);
  static_assert(iwx_soc_ltr_flags(IWX_SOC_FLAGS_LTR_APPLY_DELAY_2500, false, 2) == 0);
  if (iwx_pci_subsystem_id(L"PCI\\VEN_8086&DEV_7AF0&SUBSYS_00748086&REV_11\\3&1") != 0x00748086 ||
      iwx_pci_subsystem_id(L"PCI\\VEN_8086&DEV_7AF0&SUBSYS_00741028") != 0x00741028 ||
      iwx_pci_subsystem_id(L"PCI\\VEN_8086&DEV_7AF0&SUBSYS_00748086\\3&1") != 0x00748086 ||
      iwx_pci_subsystem_id(L"PCI\\VEN_8086&DEV_7AF0\\SUBSYS_00748086") ||
      iwx_pci_subsystem_id(L"PCI\\VEN_8086&DEV_7AF0&SUBSYS_007480860") ||
      iwx_pci_subsystem_id(L"PCI\\VEN_8086&DEV_7AF0&SUBSYS_0074808") ||
      iwx_pci_subsystem_id(L"PCI\\VEN_8086&DEV_7AF0&SUBSYS_00748086X")) {
    std::printf("FAIL PCI subsystem field or boundary\n");
    failures++;
  }
  {
    /* An early 4-page ring must not consume the only 8-page firmware span,
     * and RX's individual pages cannot take either reservation. */
    DmaRuns runs;
    runs.reset({100,101,102,103,104,105,106,107, 200,201,202,203, 300});
    const bool impossible = runs.reserve({9}).has_value();
    auto planned = runs.reserve({4, 8});
    if (impossible || !planned || planned->count(4) != 1 || planned->count(8) != 1 ||
        planned->find(4)->second != 8 || planned->find(8)->second != 0 ||
        runs.take(1) != std::optional<size_t>{12} || runs.take(1)) {
      std::printf("FAIL fragmented DMA runs (#30)\n");
      failures++;
    } else {
      std::printf("ok   fragmented DMA runs preserve firmware and rings (#30)\n");
    }
  }
  /* Sizes from Linux iwlwifi's fw/api headers for the same API versions. */
  EXPECT_SIZE(iwx_tfh_tb, 10);
  EXPECT_SIZE(iwx_tfh_tfd, 256);
  EXPECT_SIZE(iwx_cmd_header, 4);
  EXPECT_SIZE(iwx_cmd_header_wide, 8);
  EXPECT_SIZE(iwx_device_cmd, 324);
  EXPECT_SIZE(iwx_tx_cmd_gen2, 20);
  EXPECT_SIZE(iwx_rb_status, 12);
  EXPECT_SIZE(iwx_tx_queue_cfg_cmd, 24);
  EXPECT_SIZE(iwx_tx_queue_cfg_rsp, 8);
  EXPECT_SIZE(iwx_binding_cmd, 28);
  EXPECT_SIZE(iwx_phy_context_cmd, 32);
  EXPECT_SIZE(iwx_add_sta_cmd, 48); /* ADD_STA_CMD_API_S_VER_10 */
  EXPECT_SIZE(iwx_mcc_update_cmd, 28);
  EXPECT_SIZE(iwx_alive_resp_v4, 0x74);
  EXPECT_SIZE(iwx_tx_resp, 44);
  {
    // Windows negotiated GCMP-256. Only a mixed AP can offer us CCMP-128.
    WifiBeacon beacon;
    if (beacon.offers_ccmp128()) failures++;
    for (uint8_t group : {uint8_t{4}, uint8_t{9}}) {
      for (uint8_t second : {uint8_t{4}, uint8_t{9}}) {
        std::vector<uint8_t> frame(36);
        frame.insert(frame.end(), {48, 22, 1, 0, 0, 15, 172, group, 2, 0, 0, 15, 172, 9,
                                   0, 15, 172, second, 1, 0, 0, 15, 172, 2});
        beacon.parse(frame.data(), frame.size());
        if (beacon.offers_ccmp128() != (group == 4 && second == 4)) {
          std::printf("FAIL GCMP-256 AP group %u second pairwise %u\n", group, second);
          failures++;
        }
      }
    }
    // Overlong suite counts must not hide later HT and WMM elements.
    for (unsigned count_offset : {6u, 12u}) {
      std::vector<uint8_t> frame(36);
      frame.insert(frame.end(), {48, 18, 1, 0, 0, 15, 172, 4, 1, 0, 0, 15, 172, 4,
                                 1, 0, 0, 15, 172, 2, 45, 26});
      frame[38 + count_offset] = 8;
      frame.resize(frame.size() + 26);
      frame.insert(frame.end(), {221, 6, 0, 0x50, 0xf2, 2, 0, 1});
      WifiBeacon ap;
      ap.parse(frame.data(), frame.size());
      if (!ap._ap_ht || !ap._ap_wmm || ap._ap_pairwise != sta_rsn::Pairwise::Other || ap._ap_akms) {
        std::printf("FAIL malformed RSN count at %u followed by HT/WMM\n", count_offset);
        failures++;
      }
    }
    using sta_rsn::Pairwise;
    const uint8_t suites[] = {0, 0x0f, 0xac, 9, 0, 0x0f, 0xac, 4, 0, 0x50, 0xf2, 9};
    if (sta_rsn::pairwise(suites, 1) != Pairwise::Gcmp256 ||
        sta_rsn::pairwise(suites, 2) != Pairwise::Ccmp128 ||
        sta_rsn::pairwise(suites + 8, 1) != Pairwise::Other) {
      std::printf("FAIL RSN pairwise CCMP selection and GCMP-256 diagnosis\n");
      failures++;
    }
  }
  /* AX210 family */
  EXPECT_SIZE(iwx_tx_cmd_gen3, 28);          /* TX_CMD_API_S_VER_8 */
  EXPECT_SIZE(iwx_rx_transfer_desc, 16);
  EXPECT_SIZE(iwx_rx_completion_desc, 32);
  EXPECT_SIZE(iwx_gen3_bc_tbl, 2048);
  EXPECT_SIZE(iwx_context_info_gen3, 104);   /* IPC_CONTEXT_INFO_S */
  EXPECT_SIZE(iwx_alive_resp_v5, 0x74 + 12); /* v4 + sku_id */
  /* Bz family (BE200) and MLD API */
  EXPECT_SIZE(iwx_rx_completion_desc_bz, 4);
  EXPECT_SIZE(iwx_bz_bc_tbl, 8192);
  EXPECT_SIZE(iwx_prph_scratch_mem_desc_addr_array, 256);
  EXPECT_SIZE(iwx_mac_config_cmd, 52);       /* MAC_CONTEXT_CONFIG_CMD_API_S_VER_2 / _VER_3 */
  EXPECT_SIZE(iwx_link_config_cmd, 208);     /* LINK_CONTEXT_CONFIG_CMD_API_S_VER_1..9 */
  EXPECT_SIZE(iwx_sta_cfg_cmd_v1, 96);       /* STA_CMD_API_S_VER_1 */
  EXPECT_SIZE(iwx_sta_cfg_cmd_v2, 104);      /* STA_CMD_API_S_VER_2 */
  EXPECT_SIZE(iwx_remove_sta_cmd, 4);        /* REMOVE_STA_API_S_VER_1 */
  EXPECT_SIZE(iwx_rlc_config_cmd, 32);       /* RLC_CONFIG_CMD_API_S_VER_2 */
  EXPECT_SIZE(iwx_mcc_update_resp_v8, 24);   /* LAR_UPDATE_MCC_CMD_RESP_S_VER_8 */
  EXPECT_SIZE(iwx_rx_baid_cfg_cmd, 16);      /* RX_BAID_ALLOCATION_CONFIG_CMD_API_S_VER_2 */
  EXPECT_SIZE(iwx_rx_baid_cfg_resp, 4);      /* RX_BAID_ALLOCATION_RESPONSE_API_S_VER_1 */
  EXPECT_SIZE(iwx_scd_queue_cfg_cmd, 36);    /* TX_QUEUE_CFG_CMD_API_S_VER_3 */
  EXPECT_SIZE(iwx_sec_key_cmd, 80);          /* SEC_KEY_CMD_API_S_VER_1 */
  EXPECT_SIZE(iwx_tlc_config_cmd_v4, 28);    /* TLC_MNG_CONFIG_CMD_API_S_VER_4 */
  EXPECT_SIZE(iwx_mac_config_cmd_v4, 56);
  static_assert(offsetof(iwx_mac_config_cmd_v4, nic_not_ack_enabled) == 0x20);
  static_assert(offsetof(iwx_mac_config_cmd_v4, client.is_assoc) == 0x24);
  static_assert(offsetof(iwx_mac_config_cmd_v4, client.assoc_id) == 0x28);
  static_assert(offsetof(iwx_link_config_cmd, modify_mask) == 0x18);
  static_assert(offsetof(iwx_link_config_cmd, cck_rates) == 0x24);
  static_assert(offsetof(iwx_link_config_cmd, ofdm_rates) == 0x28);
  static_assert(offsetof(iwx_link_config_cmd, qos_flags) == 0x38);
  static_assert(offsetof(iwx_link_config_cmd, ac) == 0x3c && sizeof(iwx_ac_qos) == 8);
  static_assert(offsetof(iwx_sta_cfg_cmd_v3, ack_enabled) == 0x30);
  static_assert(offsetof(iwx_sta_cfg_cmd_v3, tx_ampdu_spacing) == 0x38);
  static_assert(offsetof(iwx_sta_cfg_cmd_v3, tx_ampdu_max_size) == 0x3c);
  static_assert(offsetof(iwx_sta_cfg_cmd_v3, sp_length) == 0x40);
  static_assert(offsetof(iwx_tlc_config_cmd_v6, ht_rates) == 0x10);
  static_assert(offsetof(iwx_tlc_config_cmd_v6, max_mpdu_len) == 0x28);
  EXPECT_SIZE(iwx_sta_cfg_cmd_v3, 112);
  EXPECT_SIZE(iwx_tlc_config_cmd_v6, 44);
  EXPECT_SIZE(iwx_mac_power_cmd_v3, 20);
  EXPECT_SIZE(iwx_scan_config, 12);          /* SCAN_CONFIG_DB_CMD_API_S_5 */

  /* Card selection (cards.h), with register values as iwx keeps them. */
  struct CardCase { uint16_t dev; uint32_t hw_rev, rf_id; const char *fw; bool ax210, bz, integrated, late; };
  const CardCase cases[] = {
      {0x43F0, 0x354, 0x0010a100, "iwlwifi-QuZ-a0-hr-b0-68.ucode", false, false, true, false}, /* this project's AX201 */
      {0xA0F0, 0x334, 0x0010a100, "iwlwifi-Qu-b0-hr-b0-68.ucode", false, false, true, false},
      {0x34F0, 0x338, 0x0010a100, "iwlwifi-Qu-c0-hr-b0-68.ucode", false, false, true, false},
      {0x02F0, 0x354, 0x00108000, "iwlwifi-QuZ-a0-jf-b0-68.ucode", false, false, true, false},  /* 9560 on QuZ */
      {0x2723, 0x340, 0x0010a100, "iwlwifi-cc-a0-68.ucode", false, false, false, false},        /* AX200 */
      {0x2725, 0x420, 0x0010d000, "iwlwifi-ty-a0-gf-a0-68.ucode", true, false, false, false},   /* AX210: discrete */
      {0x7AF0, 0x370, 0x0010d000, "iwlwifi-so-a0-gf-a0-68.ucode", true, false, true, false},    /* AX211 */
      {0x7AF0, 0x430, 0x0010a100, "iwlwifi-so-a0-hr-b0-68.ucode", true, false, true, false},
      {0x51F0, 0x370, 0x1010d000, "iwlwifi-so-a0-gf4-a0-68.ucode", true, false, true, false},   /* AX411 */
      {0x272B, 0x470, 0x00112000, "iwlwifi-gl-c0-fm-c0-100.ucode", true, true, false, true},    /* BE200: discrete Gl/Fm, late listener */
      {0x272B, 0x470, 0x0010d000, nullptr, true, true, false, false},                           /* Gl with non-FM radio */
      {0x7740, 0x460, 0x0010a000, "iwlwifi-bz-b0-hr-b0-100.ucode", true, true, true, false},     /* AX203 on Arrow Lake */
      {0x7740, 0x460, 0x2010d000, "iwlwifi-bz-b0-gf-a0-100.ucode", true, true, true, false},     /* AX211 on Arrow Lake (#30) */
      {0x7740, 0x460, 0x00112000, "iwlwifi-bz-b0-fm-c0-c107.ucode", true, true, true, true},    /* BE201 on Arrow Lake (#347): FM, late listener */
      {0x7740, 0x4B0, 0x00112000, "iwlwifi-bz-b0-fm-c0-c107.ucode", true, true, true, true},    /* BE201: Bz_W/FM on Arrow Lake */
      {0x7740, 0x460, 0x00113000, nullptr, true, true, true, false},                            /* Arrow Lake with a WH (BE211) radio */
      {0x7740, 0x4B0, 0x0010a000, nullptr, true, true, true, false},                            /* Bz_W is BE201-only */
      {0xA840, 0x460, 0x00112000, "iwlwifi-bz-b0-fm-c0-c107.ucode", true, true, true, true},    /* BE201: Bz/FM, late listener */
      {0xA840, 0x4B0, 0x00112000, "iwlwifi-bz-b0-fm-c0-c107.ucode", true, true, true, true},    /* BE201: Bz_W/FM */
      {0xA840, 0x460, 0x0010a000, nullptr, true, true, true, false},                            /* BE201 with HR radio */
      {0xA840, 0x460, 0x2010d000, "iwlwifi-bz-b0-gf-a0-100.ucode", true, true, true, false},     /* AX211 on Lunar Lake (#383) */
      {0xA840, 0x4B0, 0x2010d000, nullptr, true, true, true, false},                            /* Bz_W with GF radio */
      {0xE440, 0x480, 0x2010d000, "iwlwifi-sc-a0-gf-a0-100.ucode", true, true, true, false},    /* AX211/BE211 on Panther Lake (E440, GF) */
      {0xE440, 0x480, 0x00113000, "iwlwifi-sc-a0-wh-b0-c102.ucode", true, true, true, true},   /* BE211 on Panther Lake (E440, WH): late listener */
      {0xE440, 0x480, 0x00112000, nullptr, true, true, true, false},                            /* E440 with an FM radio (the WH/FM ids are distinct) */
      {0x7E40, 0x444, 0x0010d000, "iwlwifi-ma-b0-gf-a0-89.ucode", true, false, true, false},    /* AX211 on Meteor Lake (Ma) */
      {0x7E40, 0x441, 0x0010a100, "iwlwifi-ma-b0-hr-b0-89.ucode", true, false, true, false},    /* AX201 on Meteor Lake (Ma/HR2, #331) */
      {0x7E40, 0x444, 0x1010d000, nullptr, true, false, true, false},                           /* Ma with GF4: not yet */
      {0x7E40, 0x370, 0x0010d000, nullptr, true, false, true, false},                           /* So MAC on the Ma ID */
      {0x2726, 0x420, 0x0010d000, nullptr, true, false, true, false},                           /* SnJ: no firmware */
      {0x1234, 0x354, 0x0010a100, nullptr, false, false, true, false},
  };
  for (const auto &k : cases) {
    const CardInfo c = cards::select(k.dev, k.hw_rev, k.rf_id);
    const bool ok = k.fw ? (c.known && c.firmware == k.fw && c.ax210 == k.ax210 && c.bz == k.bz &&
                            c.integrated == k.integrated && c.late_listener == k.late)
                         : (!c.known && !c.late_listener);
    std::printf("%s card %04x rev %03x rf %08x -> %s%s\n", ok ? "ok  " : "FAIL", k.dev, k.hw_rev, k.rf_id,
                c.known ? c.firmware.c_str() : "unsupported: ", c.known ? "" : c.why.c_str());
    if (!ok) failures++;
  }
  {
    /* Both FM-radio Wi-Fi 7 cards (BE200, BE201) defer their listener; AX203
     * and the Qu/So families must not. */
    const CardInfo late_card = cards::select(0xA840, 0x460, 0x00112000);
    const CardInfo late_7740_card = cards::select(0x7740, 0x460, 0x00112000);
    const CardInfo be200_card = cards::select(0x272B, 0x470, 0x00112000);
    const CardInfo ax203_card = cards::select(0x7740, 0x460, 0x0010a000);
    const CardInfo qu_card = cards::select(0x43F0, 0x354, 0x0010a100);
    /* The BE211 (E440 WH) defers too: on its Sc firmware the client's first
     * LINK_CONFIG is never answered while the listener's MAC 0 exists.
     * The E440 GF variant upstream tested does not. */
    const CardInfo so_card = cards::select(0x7AF0, 0x370, 0x0010d000);
    const auto ax101 = cards::select(0x51F0, 0x370, 0x0010c000, 0x02448086);
    if (!ax101.vht_1ss || ax101.tested) {
      std::printf("FAIL AX101 HR1 must stay experimental with one stream\n");
      failures++;
    }
    const CardInfo be211_card = cards::select(0xE440, 0x480, 0x00113000);
    const CardInfo e440_gf_card = cards::select(0xE440, 0x480, 0x2010d000);
    if (!late_card.late_listener || !late_7740_card.late_listener || !be200_card.late_listener || !be211_card.late_listener ||
        ax203_card.late_listener || qu_card.late_listener || so_card.late_listener ||
        e440_gf_card.late_listener) {
      std::printf("FAIL late_listener is BE200/BE201 FM and BE211 WH only\n");
      failures++;
    } else {
      std::printf("ok   late_listener is BE200/BE201 FM and BE211 WH only\n");
    }
    if (!late_7740_card.wait_for_awdl_address || late_card.wait_for_awdl_address ||
        ax203_card.wait_for_awdl_address || cards::select(0x7740, 0x460, 0x0010d000).wait_for_awdl_address ||
        !be200_card.wait_for_awdl_address || be211_card.wait_for_awdl_address) {
      std::printf("FAIL only BE200 and BE201 on 7740 wait for the initial AWDL address\n");
      failures++;
    } else {
      std::printf("ok   only BE200 and BE201 on 7740 wait for the initial AWDL address\n");
    }
    iwx_listener::InitialAddress address;
    bool ok_address = address.admit(false, 4096) && !address.admit(true, 4097);
    address.pending = late_7740_card.wait_for_awdl_address;
    ok_address &= !address.timed_out(false, true, 0) && !address.timed_out(true, false, 20000);
    ok_address &= !address.timed_out(true, true, 40000) && !address.timed_out(true, true, 54999);
    ok_address &= !address.admit(false, 4097) && address.admit(true, 4097) && !address.admit(true, 4097);
    ok_address &= !address.timed_out(true, true, 55000);
    address.pending = true;
    ok_address &= !address.timed_out(true, true, 60000) && !address.timed_out(true, false, 70000);
    ok_address &= !address.timed_out(true, true, 80000) && !address.timed_out(true, true, 94999);
    ok_address &= address.timed_out(true, true, 95000);
    std::printf("%s BE201 initial address gets one reserved slot and a bounded wait\n", ok_address ? "ok  " : "FAIL");
    if (!ok_address) failures++;
    if (!be211_card.vht_1ss || !be211_card.wh || !be211_card.disable_sta_tx_agg ||
        !late_card.vht_1ss || !late_7740_card.vht_1ss || late_card.wh || late_7740_card.wh ||
        !late_card.disable_sta_tx_agg || !late_7740_card.disable_sta_tx_agg ||
        e440_gf_card.vht_1ss || be200_card.vht_1ss || ax203_card.vht_1ss || qu_card.vht_1ss || so_card.vht_1ss) {
      std::printf("FAIL monitor 1SS on BE201/BE211, WH policy on BE211 only\n");
      failures++;
    }
    /* A-MPDU sending on the MLD listener: the BE211 (measured) and the BE200
     * (experimental). BE201 opts in only after the runtime ABI check. E440 GF and AX203 stay single. */
    if (!be211_card.mld_tx_agg || !be200_card.mld_tx_agg || late_card.mld_tx_agg || late_7740_card.mld_tx_agg ||
        e440_gf_card.mld_tx_agg || ax203_card.mld_tx_agg || qu_card.mld_tx_agg || so_card.mld_tx_agg) {
      std::printf("FAIL mld_tx_agg is BE211 WH and BE200 only\n");
      failures++;
    } else {
      std::printf("ok   mld_tx_agg is BE211 WH and BE200 only\n");
    }
    /* BE211 joins BE200: after our own DELBA the peer never answers a new
     * ADDBA on this radio either (cards.h, 2026-12-14). */
    if (!be200_card.mld_agg_keep_session || !be211_card.mld_agg_keep_session || late_card.mld_agg_keep_session ||
        late_7740_card.mld_agg_keep_session || e440_gf_card.mld_agg_keep_session || ax203_card.mld_agg_keep_session ||
        qu_card.mld_agg_keep_session || so_card.mld_agg_keep_session) {
      std::printf("FAIL mld_agg_keep_session is BE200 and BE211 only\n");
      failures++;
    } else {
      std::printf("ok   mld_agg_keep_session is BE200 and BE211 only\n");
    }
    /* Sending A-MPDUs beside a Wi-Fi station (#744). */
    if (!be200_card.be200_shared_tx || be211_card.be200_shared_tx || late_card.be200_shared_tx ||
        late_7740_card.be200_shared_tx || e440_gf_card.be200_shared_tx || ax203_card.be200_shared_tx ||
        qu_card.be200_shared_tx || so_card.be200_shared_tx) {
      std::printf("FAIL be200_shared_tx is BE200 only\n");
      failures++;
    } else {
      std::printf("ok   be200_shared_tx is BE200 only\n");
    }

    using iwx_listener::State;
    using iwx_listener::SuspendAction;
    const struct {
      bool station_beside, spent;
      State listener;
      SuspendAction suspend;
      bool allowed;
    } decisions[] = {
        {true,  false, State::PhyOnly, SuspendAction::Proceed,        true},  // First join/add
        {true,  true,  State::Up,      SuspendAction::RequestRestart, false}, // Next join or live reconfiguration
        {true,  true,  State::PhyOnly, SuspendAction::RequestRestart, false}, // First add rolled back
        {false, true,  State::PhyOnly, SuspendAction::Proceed,        true},
        {false, true,  State::Up,      SuspendAction::Teardown,       true},
    };
    bool ok = true;
    for (const auto &d : decisions) {
      const bool late = late_card.late_listener;
      ok &= iwx_listener::suspend_action(late, d.station_beside, d.spent, d.listener) == d.suspend &&
            iwx_listener::may_create(late, d.station_beside, d.spent) == d.allowed;
    }
    for (const bool late : {ax203_card.late_listener,
                            qu_card.late_listener, so_card.late_listener}) {
      for (const State listener : {State::Absent, State::PhyOnly, State::Up})
        ok &= iwx_listener::suspend_action(late, true, true, listener) == SuspendAction::Proceed;
      ok &= iwx_listener::may_create(late, true, true);
    }
    std::printf("%s BE201 station-beside listener can be created only once per firmware boot\n", ok ? "ok  " : "FAIL");
    if (!ok) failures++;
  }
  {
    using iwx_listener::State;
    using iwx_listener::may_activate_client;
    using iwx_listener::state;
    /* The same flag-derived guard that protects sta_join and sta_pause.
     * A partial add/teardown also counts as Up until the last object is gone. */
    const State events[] = {
        state(false, false), // Absent: before start (or after stop)
        state(true, false),  // PhyOnly: start with station; first activation
        state(true, true),   // Up: listener added; receiver available
        state(true, false),  // PhyOnly: rollback of a partially added listener
        state(true, false),  // PhyOnly: add waiting for the firmware scan
        state(true, true),   // Up: add completed after association/scan
        state(false, false), // Absent: stop
    };
    const State expected[] = {State::Absent, State::PhyOnly, State::Up, State::PhyOnly,
                              State::PhyOnly, State::Up, State::Absent};
    bool ok = !may_activate_client(state(false, true));
    for (size_t i = 0; i < sizeof(events) / sizeof(events[0]); i++)
      ok &= events[i] == expected[i] && may_activate_client(events[i]) == (expected[i] != State::Up);
    std::printf("%s late listener state and client activation guard\n", ok ? "ok  " : "FAIL");
    if (!ok) failures++;
  }
  {
    const CardInfo c = cards::select(0x272B, 0x470, 0x00112000);
    if (!c.known || !c.ax210 || !c.bz || c.integrated || c.xtal_latency != 12000 ||
        !c.low_latency_xtal || c.tested || c.be201_tx_agg ||
        cards::family_device("be200") != 0x272B) {
      std::printf("FAIL BE200 transport parameters or family_device(\"be200\")\n");
      failures++;
    }
  }
  {
    const CardInfo c = cards::select(0x7740, 0x460, 0x0010a000);
    if (!c.known || !c.ax210 || !c.bz || !c.integrated || c.xtal_latency != 12000 ||
        c.ltr_delay != IWX_SOC_FLAGS_LTR_APPLY_DELAY_2500 || !c.low_latency_xtal || !c.tested ||
        c.pnvm != "iwlwifi-bz-b0-hr-b0.pnvm")
      std::printf("FAIL AX203 (8086:7740) transport parameters, PNVM or tested flag\n"), failures++;
    const CardInfo be201_card = cards::select(0xA840, 0x460, 0x00112000);
    if (!be201_card.known || be201_card.ax210 != c.ax210 || be201_card.bz != c.bz ||
        be201_card.integrated != c.integrated || be201_card.xtal_latency != c.xtal_latency ||
        be201_card.ltr_delay != c.ltr_delay || be201_card.low_latency_xtal != c.low_latency_xtal ||
        be201_card.imr != c.imr || !be201_card.pnvm.empty() || be201_card.tested ||
        !be201_card.be201_tx_agg || c.be201_tx_agg ||
        be201_card.name != "Intel(R) Wi-Fi 7 BE201 320MHz") {
      std::printf("FAIL BE201 (8086:A840) transport parameters, PNVM, tested flag or name\n");
      failures++;
    }
    const CardInfo be201_7740 = cards::select(0x7740, 0x460, 0x00112000);
    if (!be201_card.be201_interactive_yield || !be201_7740.be201_interactive_yield ||
        c.be201_interactive_yield) {
      std::printf("FAIL BE201 interactive yield profile selection\n");
      failures++;
    }
    if (!be201_7740.known || !be201_7740.late_listener || be201_7740.tested || !be201_7740.pnvm.empty() ||
        be201_7740.be201_tx_agg ||
        be201_7740.ax210 != be201_card.ax210 || be201_7740.bz != be201_card.bz ||
        be201_7740.integrated != be201_card.integrated || be201_7740.xtal_latency != be201_card.xtal_latency ||
        be201_7740.ltr_delay != be201_card.ltr_delay || be201_7740.low_latency_xtal != be201_card.low_latency_xtal ||
        be201_7740.imr != be201_card.imr || be201_7740.firmware != be201_card.firmware ||
        be201_7740.name != "Intel(R) Wi-Fi 7 BE201 320MHz") {
      std::printf("FAIL BE201 (8086:7740) transport parameters, firmware, PNVM, tested flag or name\n");
      failures++;
    }
  }
  {
    const CardInfo c = cards::select(0x43F0, 0x354, 0x0010a100);
    if (c.xtal_latency != 12000 || c.ltr_delay != IWX_SOC_FLAGS_LTR_APPLY_DELAY_2500 || !c.low_latency_xtal || !c.tested) {
      std::printf("FAIL the tested AX201 lost its transport parameters\n");
      failures++;
    }
  }
  {
    const CardInfo imr = cards::select(0x7A70, 0x430, 0x0010a100, 0x00708086);
    if (!imr.single_frame_awdl_rx() || imr.tested || !imr.imr || imr.xtal_latency != 12000 ||
        iwx_soc_ltr_flags(imr.ltr_delay, imr.ax201_sof_hr2, 2) != 8 ||
        cards::select(0x7A70, 0x430, 0x0010a100, 0x00701028).ax201_sof_hr2 ||
        cards::select(0x7A70, 0x430, 0x0010d000, 0x00708086).ax201_sof_hr2) {
      std::printf("FAIL #517 SoF/HR2 IMR transport or LTR flags\n");
      failures++;
    }
    const CardInfo sof_hr2 = cards::select(0x7AF0, 0x430, 0x0010a100, 0x00748086);
    const CardInfo other_vendor = cards::select(0x7AF0, 0x430, 0x0010a100, 0x00741028);
    if (!sof_hr2.ax201_sof_hr2 || sof_hr2.single_frame_awdl_rx() || !sof_hr2.tested || sof_hr2.name != "Intel(R) Wi-Fi 6 AX201 (SoF/HR2)" ||
        !other_vendor.known || other_vendor.ax201_sof_hr2 || other_vendor.tested || other_vendor.firmware != sof_hr2.firmware ||
        cards::select(0x7AF0, 0x430, 0x0010a100, 0x00908086).tested ||
        cards::select(0x7AF0, 0x430, 0x0010d000, 0x00748086).tested) {
      std::printf("FAIL SoF/HR2 tested status or subsystem match\n");
      failures++;
    }
  }
  {
    // Match the radio family independently of the PCI subsystem.
    if (!cards::select(0x7AF0, 0x370, 0x0010d000).so_gf ||
        !cards::select(0x7A70, 0x430, 0x0010d000).so_gf ||
        !cards::select(0x51F0, 0x430, 0x0010d000, 0x00941028).so_gf ||
        cards::select(0x2725, 0x430, 0x0010d000).so_gf ||
        cards::select(0x7A70, 0x430, 0x0010a100).so_gf ||
        cards::select(0x51F0, 0x370, 0x1010d000).so_gf) {
      std::printf("FAIL AX211 So/GF firmware TX BA family selection\n");
      failures++;
    }
  }
  {
    /* The Raptor Lake AX211 (issue #2): Linux's so_long_latency_imr parameters. */
    const CardInfo c = cards::select(0x7A70, 0x370, 0x0010d000);
    if (!c.known || !c.integrated || !c.imr || !c.low_latency_xtal || c.xtal_latency != 12000) {
      std::printf("FAIL the 7A70 AX211 lost its IMR / long-latency parameters\n");
      failures++;
    }
  }
  std::printf("info IWX_RX_DESC_SIZE_V1 = %zu, sizeof(iwx_context_info) = %zu, "
              "sizeof(iwx_mac_ctx_cmd) = %zu\n",
              (size_t)IWX_RX_DESC_SIZE_V1, sizeof(iwx_context_info), sizeof(iwx_mac_ctx_cmd));

  if (argc > 1) {
    const char *names[] = {"iwlwifi-Qu-b0-hr-b0-68.ucode", "iwlwifi-Qu-c0-hr-b0-68.ucode",
                           "iwlwifi-QuZ-a0-hr-b0-68.ucode", "iwlwifi-Qu-b0-jf-b0-68.ucode",
                           "iwlwifi-Qu-c0-jf-b0-68.ucode", "iwlwifi-QuZ-a0-jf-b0-68.ucode",
                           "iwlwifi-cc-a0-68.ucode", "iwlwifi-so-a0-gf-a0-68.ucode",
                           "iwlwifi-so-a0-gf4-a0-68.ucode", "iwlwifi-so-a0-hr-b0-68.ucode",
                           "iwlwifi-so-a0-jf-b0-68.ucode", "iwlwifi-ty-a0-gf-a0-68.ucode"};
    for (const char *name : names) {
      Firmware fw;
      std::string error;
      const std::string path = std::string(argv[1]) + "\\" + name;
      if (!fw.load(path, error)) {
        std::printf("FAIL %s: %s\n", name, error.c_str());
        failures++;
        continue;
      }
      size_t lmac = 0, umac = 0, paging = 0, seps = 0;
      for (const auto &s : fw.regular) {
        if (s.devoff == IWX_CPU1_CPU2_SEPARATOR_SECTION || s.devoff == IWX_PAGING_SEPARATOR_SECTION)
          seps++;
        else if (seps == 0) lmac++;
        else if (seps == 1) umac++;
        else paging++;
      }
      size_t largest = 0;
      for (const auto &s : fw.regular) largest = s.len > largest ? s.len : largest;
      std::printf("ok   %s: version %s, %zu LMAC / %zu UMAC / %zu paging sections, largest %zu "
                  "bytes, phy_config 0x%x\n",
                  name, fw.version.c_str(), lmac, umac, paging, largest, fw.phy_config);
      std::printf("     cmd versions: TX_CMD %u, PHY_CONTEXT %u, ADD_STA %u, SCAN_REQ_UMAC %u, "
                  "MAC_CONTEXT %u; DQA %d, LAR %d, CDB %d, UHB %d, NVM_INFO_v4 %d\n",
                  fw.cmd_version(IWX_LONG_GROUP, IWX_TX_CMD),
                  fw.cmd_version(IWX_LONG_GROUP, IWX_PHY_CONTEXT_CMD),
                  fw.cmd_version(IWX_LONG_GROUP, IWX_ADD_STA),
                  fw.cmd_version(IWX_LONG_GROUP, IWX_SCAN_REQ_UMAC),
                  fw.cmd_version(IWX_LONG_GROUP, IWX_MAC_CONTEXT_CMD),
                  fw.has_capa(IWX_UCODE_TLV_CAPA_DQA_SUPPORT), fw.has_capa(IWX_UCODE_TLV_CAPA_LAR_SUPPORT),
                  fw.has_capa(IWX_UCODE_TLV_CAPA_CDB_SUPPORT),
                  fw.has_capa(IWX_UCODE_TLV_CAPA_ULTRA_HB_CHANNELS),
                  fw.has_api(IWX_UCODE_TLV_API_REGULATORY_NVM_INFO));
      if (std::strcmp(name, "iwlwifi-cc-a0-68.ucode") == 0 && !fw_supports_tkip(fw.ucode_api)) {
        std::printf("FAIL AX200 firmware lacks the TKIP capabilities its key path requires\n");
        failures++;
      }
      const bool ax210 = std::strncmp(name, "iwlwifi-so-", 11) == 0 || std::strncmp(name, "iwlwifi-ty-", 11) == 0;
      if (std::strcmp(name, "iwlwifi-so-a0-hr-b0-68.ucode") == 0) {
        const auto card = cards::select(0x7AF0, 0x430, 0x0010a100, 0x00748086);
        const auto version = fw.cmd_version(IWX_SYSTEM_GROUP, IWX_SOC_CONFIGURATION_CMD);
        if (card.xtal_latency != 500 || !card.pnvm.empty() || version != 2 ||
            iwx_soc_ltr_flags(card.ltr_delay, card.ax201_sof_hr2, version) != 0x04) {
          std::printf("FAIL SoF/HR2 firmware and SoC latency configuration\n");
          failures++;
        }
      }
      if (ax210 && !fw.iml_len) {
        std::printf("FAIL %s: an AX210-family firmware without an image loader\n", name);
        failures++;
      }
      if (largest > (2u << 20)) {
        std::printf("FAIL a section is larger than one 2 MiB DMA block\n");
        failures++;
      }
    }
    Firmware be200;
    std::string be200_error;
    if (!be200.load(std::string(argv[1]) + "\\iwlwifi-gl-c0-fm-c0-100.ucode", be200_error)) {
      std::printf("FAIL BE200 firmware: %s\n", be200_error.c_str());
      failures++;
    } else if (!be200.has_capa(IWX_UCODE_TLV_CAPA_MLD_API_SUPPORT) ||
               !be200.has_api(IWX_UCODE_TLV_API_SMART_FIFO_OFFLOAD)) {
      std::printf("FAIL BE200 firmware did not advertise MLD and Smart FIFO offload\n");
      failures++;
    } else {
      std::printf("ok   BE200 firmware %s advertises MLD and Smart FIFO offload\n", be200.version.c_str());
    }
    Firmware be201;
    std::string be201_error;
    if (!be201.load(std::string(argv[1]) + "\\iwlwifi-bz-b0-fm-c0-c107.ucode", be201_error)) {
      std::printf("FAIL BE201 firmware: %s\n", be201_error.c_str());
      failures++;
    } else if (!be201.has_capa(IWX_UCODE_TLV_CAPA_MLD_API_SUPPORT)) {
      std::printf("FAIL BE201 firmware did not advertise MLD\n");
      failures++;
    } else {
      const auto mac = be201.cmd_version(IWX_MAC_CONF_GROUP, IWX_MAC_CONFIG_CMD);
      const auto sta = be201.cmd_version(IWX_MAC_CONF_GROUP, IWX_STA_CONFIG_CMD);
      const auto mac_size = [](auto cmd) { return static_cast<int>(sizeof(cmd)); };
      const auto station = [](auto &cmd, size_t size) {
        uint32_t link;
        std::memcpy(&link, reinterpret_cast<const uint8_t *>(&cmd) + 4, sizeof(link));
        return std::pair{size, link};
      };
      const auto eligible = [&](uint16_t device, unsigned rev, bool aggregate) {
        const auto card = cards::select(device, rev, 0x00112000);
        return be201::eligible(card.bz && card.late_listener && card.be201_tx_agg, aggregate,
                               device, card.firmware, be201.version, mac,
                               be201.cmd_version(IWX_MAC_CONF_GROUP, IWX_LINK_CONFIG_CMD), sta,
                               be201.cmd_version(IWX_DATA_PATH_GROUP, IWX_SCD_QUEUE_CONFIG_CMD),
                               be201.cmd_version(IWX_DATA_PATH_GROUP, IWX_TLC_MNG_CONFIG_CMD));
      };
      const bool ok = eligible(0xa840, 0x460, true) && eligible(0xa840, 0x4b0, true) &&
          !eligible(0x7740, 0x460, true) && !eligible(0x7740, 0x4b0, true) &&
          !eligible(0xa840, 0x460, false) && !eligible(0x7740, 0x460, false) &&
          mac == 4 && mld_cmd::mac(mac, mac_size) == 56 && mld_cmd::mac(3, mac_size) == 52 &&
          sta == 3 && mld_cmd::station(sta, 0, station) == std::pair{size_t(112), 1u} &&
          mld_cmd::station(sta, 1, station) == std::pair{size_t(112), 2u} &&
          mld_cmd::station(4, 1, station) == std::pair{size_t(104), 1u} &&
          mld_cmd::station(2, 1, station) == std::pair{size_t(104), 1u} &&
          mld_cmd::station(IWX_FW_CMD_VER_UNKNOWN, 0, station) == std::pair{size_t(96), 0u} &&
          be201.cmd_version(IWX_MAC_CONF_GROUP, IWX_LINK_CONFIG_CMD) == 8 &&
          be201.cmd_version(IWX_DATA_PATH_GROUP, IWX_SCD_QUEUE_CONFIG_CMD) == 3 &&
          mld_cmd::station_tlc_v6(be201.cmd_version(IWX_DATA_PATH_GROUP, IWX_TLC_MNG_CONFIG_CMD), false) &&
          be201.cmd_version(IWX_LONG_GROUP, IWX_MAC_PM_POWER_TABLE) == 3 &&
          be201.has_capa(IWX_UCODE_TLV_CAPA_DYNAMIC_QUOTA) &&
          be201.cmd_version(IWX_MAC_CONF_GROUP, 0x03) == IWX_FW_CMD_VER_UNKNOWN &&
          be201.cmd_version(IWX_LONG_GROUP, IWX_SCAN_REQ_UMAC) == 18;
      std::printf("%s BE201 firmware %s MLD command versions and layouts\n", ok ? "ok  " : "FAIL", be201.version.c_str());
      if (!ok) failures++;
    }
    /* The two Sc images (8086:E440) are what this fork adds: the WH one is the
     * local BE211 port. A wrong or truncated image would otherwise only fail
     * at bring-up on the user's board, so open both here. */
    for (const auto &sc : {std::pair{"iwlwifi-sc-a0-gf-a0-100.ucode", "AX211 (GF)"},
                           std::pair{"iwlwifi-sc-a0-wh-b0-c102.ucode", "BE211 (WH)"}}) {
      Firmware img;
      std::string err;
      if (!img.load(std::string(argv[1]) + "\\" + sc.first, err)) {
        std::printf("FAIL %s firmware %s: %s\n", sc.second, sc.first, err.c_str());
        failures++;
      } else if (!img.has_capa(IWX_UCODE_TLV_CAPA_MLD_API_SUPPORT)) {
        std::printf("FAIL %s firmware %s did not advertise MLD\n", sc.second, sc.first);
        failures++;
      } else {
        if (std::strcmp(sc.second, "BE211 (WH)") == 0) {
          const auto tlc = img.cmd_version(IWX_DATA_PATH_GROUP, IWX_TLC_MNG_CONFIG_CMD);
          if (tlc != 6 || mld_cmd::station_tlc_v6(tlc, true)) {
            std::printf("FAIL BE211 TLC v6 must remain listener-only\n");
            failures++;
          }
        }
        std::printf("ok   %s firmware %s MLD MAC %u STA %u TLC %u PM %u scan %u\n", sc.second, img.version.c_str(),
                    img.cmd_version(IWX_MAC_CONF_GROUP, IWX_MAC_CONFIG_CMD),
                    img.cmd_version(IWX_MAC_CONF_GROUP, IWX_STA_CONFIG_CMD),
                    img.cmd_version(IWX_DATA_PATH_GROUP, IWX_TLC_MNG_CONFIG_CMD),
                    img.cmd_version(IWX_LONG_GROUP, IWX_MAC_PM_POWER_TABLE),
                    img.cmd_version(IWX_LONG_GROUP, IWX_SCAN_REQ_UMAC));
      }
    }
  }

  /* AWDL policy (ported from ForbiddenItlwm), on a captured iPhone frame. */
  {
#define CHECK(cond, what)                                                                   \
  do {                                                                                      \
    if (cond) std::printf("ok   %s\n", what);                                               \
    else {                                                                                  \
      std::printf("FAIL %s\n", what);                                                       \
      failures++;                                                                           \
    }                                                                                       \
  } while (0)
    {
      using Phase = SoGfBaProbe::State;
      SoGfBaProbe probe;
      unsigned calls = 0;
      auto disable = [&] { ++calls; return true; };
      auto burst = [&] {
        for (unsigned i = 0; i < 64; ++i) probe.submitted();
        probe.tick(100, 2, disable);
      };
      for (unsigned i = 0; i < 80; ++i) {
        probe.submitted();
        probe.tick(2000000ull * i, 0, disable);
      }
      CHECK(probe.state() == Phase::Sampling && !calls, "So/GF: sparse traffic does not time out");
      probe = {};
      burst();
      probe.progress(1, 1, 1);
      probe.progress(0, 0, 1);
      probe.progress(0, 1, 0);
      probe.tick(3000099, 0, disable);
      CHECK(probe.state() == Phase::Waiting && !calls, "So/GF: wait for valid TID 0 BA progress");
      probe.tick(3000100, 2, disable);
      CHECK(probe.state() == Phase::Draining && !calls, "So/GF: drain before host ADDBA");
      probe.progress(0, 1, 1);
      probe.tick(5000000, 0, disable);
      CHECK(probe.state() == Phase::Confirmed && !calls, "So/GF: late BA cancels handoff");
      probe = {};
      burst();
      probe.tick(3000100, 2, disable);
      probe.tick(3000200, 0, disable);
      probe.progress(0, 1, 1);
      probe.tick(9000000, 0, disable);
      CHECK(probe.state() == Phase::Host && calls == 1, "So/GF: switch once, no return to firmware");
      probe = {};
      burst();
      probe.tick(3000100, 1, disable);
      probe.tick(4000100, 1, disable);
      probe.tick(5000100, 0, disable);
      CHECK(probe.state() == Phase::Singles && calls == 1, "So/GF: stuck ring prevents host negotiation");
      probe = {};
      burst();
      probe.tick(3000100, 0, [] { return false; });
      CHECK(probe.state() == Phase::Singles, "So/GF: refused disable leaves aggregation off");
      probe = {};
      calls = 0;
      probe.resume(100);
      burst();
      probe.resume(4500100);
      probe.tick(4500100, 0, disable);
      CHECK(probe.state() == Phase::Waiting && !calls, "So/GF: an AirDrop pause does not use up the grace period");
      for (uint64_t t = 4550100; t <= 7500100; t += 50000) {
        probe.resume(t);
        probe.tick(t, 0, disable);
      }
      CHECK(probe.state() == Phase::Host && calls == 1, "So/GF: the grace period still ends on the channel");
      probe = {};
      probe.progress(0, 1, 1);
      burst();
      probe.tick(5000000, 0, disable);
      CHECK(probe.state() == Phase::Confirmed && calls == 1, "So/GF: fresh association can confirm early");
    }
    {
      const int cam = mld_cmd::virtual_mac_power(3, [](const auto &pm) {
        return sizeof(pm) == 20 && pm.id_and_color == 0 && pm.flags == 0 &&
               le16toh(pm.keep_alive_seconds) == 25 && le32toh(pm.rx_data_timeout) == 50000 &&
               le32toh(pm.tx_data_timeout) == 50000 && pm.lprx_rssi_threshold == 0 &&
               pm.skip_dtim_periods == 0 ? 0 : 1;
      });
      CHECK(cam == 0, "BE201 MAC 0 CAM v3 keeps the virtual BSS awake with a 25 s keep-alive");
      const uint16_t yield_flags = IWX_POWER_FLAGS_POWER_SAVE_ENA_MSK |
          IWX_POWER_FLAGS_POWER_MANAGEMENT_ENA_MSK | IWX_POWER_FLAGS_SKIP_OVER_DTIM_MSK;
      const int yield = mld_cmd::mac_power(3, 1, yield_flags, 0, 15, [&](const auto &pm) {
        return sizeof(pm) == 20 && le32toh(pm.id_and_color) == IWX_FW_CMD_ID_AND_COLOR(1, 0) &&
               le16toh(pm.flags) == yield_flags && pm.rx_data_timeout == 0 &&
               pm.tx_data_timeout == 0 && pm.skip_dtim_periods == 15 ? 0 : 1;
      });
      CHECK(yield == 0, "BE201 MAC 1 PM yield retains skip-DTIM 15");
      CHECK(be201::station_timeout_us(true) == 250000 && be201::station_timeout_us(false) == 50000,
            "BE201 bridges short input gaps without changing other MAC timeouts");
      CHECK(!be201::peer_live(0, 1) && !be201::peer_live(100, 99) &&
            be201::peer_live(100, 1800099) && !be201::peer_live(100, 1800100),
            "expired BE201 peer cannot reclaim low latency with a lone packet");
      {
        using be201::Priority;
        bool correct = true;
        for (unsigned state = 0; state < 128; ++state) {
          const bool txagg = (state & 1) != 0, associated = (state & 2) != 0;
          const bool sta_mac = (state & 4) != 0, shared = (state & 8) != 0;
          const bool awdl_mac = (state & 16) != 0, transfer = (state & 32) != 0;
          const bool paused = (state & 64) != 0;
          const auto target = be201::low_latency_target(txagg, associated, sta_mac, shared,
                                                        awdl_mac, transfer, paused);
          // Only BE201 with an associated, separate STA binding competes.
          // Index by listener present, transfer active and PM yield.
          constexpr Priority competing[] = {
              Priority::Station, Priority::Station, Priority::Station, Priority::Awdl,
              Priority::Station, Priority::Awdl, Priority::Station, Priority::Awdl};
          const auto expected = (state & 15) == 7 ? competing[state >> 4] : Priority::None;
          if (target != expected) {
            std::printf("FAIL low-latency state %u\n", state);
            correct = false;
          }
        }
        CHECK(correct, "BE201 MLD quota targets across all 128 binding, transfer and PM states");
      }
      CHECK(be201::probe_direct(4, true, false, false) && !be201::probe_direct(3, true, false, false) &&
            !be201::probe_direct(4, false, false, false) && !be201::probe_direct(4, true, true, false) &&
            !be201::probe_direct(4, true, false, true),
            "BE201 direct probe requires four unanswered requests and the last response interval");
      {
        iwx_mac_config_cmd_v4 mac{};
        mac.action = IWX_FW_CTXT_ACTION_ADD;
        mac.filter_flags = 0x0f;
        mac.nic_not_ack_enabled = 1;
        mac.client.is_assoc = 1;
        mac.client.assoc_id = 7;
        mld_cmd::be201_virtual_mac(mac, false);
        CHECK(mac.mac_type == IWX_FW_MAC_TYPE_BSS_STA && mac.filter_flags == 0x0e &&
              mac.he_support == 1 && !mac.nic_not_ack_enabled && !mac.client.is_assoc &&
              !mac.client.assoc_id,
              "BE201 virtual BSS ADD is unassociated BSS_STA with 0x0e filter and HE support");
        mac.action = IWX_FW_CTXT_ACTION_MODIFY;
        mld_cmd::be201_virtual_mac(mac, true);
        CHECK(mac.client.is_assoc == 1 && mac.client.assoc_id == 1,
              "BE201 virtual BSS MODIFY associates with AID 1");
        iwx_sta_cfg_cmd_v3 peer{};
        mld_cmd::be201_virtual_peer(peer, false);
        CHECK(!peer.assoc_id && !peer.mimo && peer.ack_enabled == 1 &&
              peer.tx_ampdu_spacing == 4 && peer.tx_ampdu_max_size == 7 && !peer.mfp && !peer.sp_length,
              "BE201 placeholder peer starts unassociated with A-MPDU limits");
        peer = {};
        mld_cmd::be201_virtual_peer(peer, true);
        CHECK(peer.assoc_id == 1 && peer.mimo == 1 && peer.ack_enabled == 1 &&
              peer.tx_ampdu_spacing == 4 && peer.tx_ampdu_max_size == 7 && !peer.mfp,
              "BE201 associated peer uses AID 1, MIMO and A-MPDU limits");
        iwx_link_config_cmd link{};
        mld_cmd::listener_edca(link);
        mld_cmd::listener_qos(link, 20, 149);
        CHECK(link.qos_flags == IWX_MAC_QOS_FLG_UPDATE_EDCA, "20 MHz listener omits TGN");
        mld_cmd::listener_qos(link, 40, 6);
        CHECK(link.qos_flags == IWX_MAC_QOS_FLG_UPDATE_EDCA, "2.4 GHz listener omits TGN");
        mld_cmd::listener_qos(link, 80, 149);
        const iwx_ac_qos expected[] = {{15, 1023, 7, 2, 0}, {15, 1023, 3, 4, 0},
                                       {7, 15, 2, 8, 3008}, {3, 7, 2, 16, 1504}};
        CHECK(link.qos_flags == 3 && !std::memcmp(link.ac, expected, sizeof(expected)) &&
              !std::memcmp(link.ibss_bssid_addr, "\0\0\0\0\0\0", 6),
              "BE201 virtual link keeps the IBSS address clear and uses HT QoS/EDCA wire bytes");
        iwx_link_config_cmd rate_link{};
        rate_link.cck_rates = 0;
        rate_link.ofdm_rates = 0x00ff;
        rate_link.short_slot = 1;
        rate_link.qos_flags = 3;
        CHECK(!rate_link.cck_rates && rate_link.ofdm_rates == 0x00ff && rate_link.short_slot &&
              rate_link.qos_flags == 3, "BE201 5 GHz rate wire values");
      }
      {
        iwx_tlc_config_cmd_v6 he6{};
        he6.mode = 0;
        he6.sgi_ch_width_supp = 7;
        mld_cmd::tlc_he(he6, true);
        iwx_tlc_config_cmd_v6 vht6{};
        vht6.mode = 0;
        vht6.sgi_ch_width_supp = 0;
        mld_cmd::tlc_vht(vht6, true);
        CHECK(he6.mode == IWX_TLC_MNG_MODE_HE && !he6.sgi_ch_width_supp &&
              he6.ht_rates[0][IWX_TLC_MCS_PER_BW_80] == 0x0ff0 &&
              he6.ht_rates[1][IWX_TLC_MCS_PER_BW_80] == 0x0ff0,
              "BE201 HE80 TLC uses mode 3, sgi 0 and 2SS MCS 4..11");
        CHECK(vht6.mode == IWX_TLC_MNG_MODE_VHT && vht6.sgi_ch_width_supp == 7 &&
              vht6.ht_rates[0][IWX_TLC_MCS_PER_BW_80] == 0x03f0 &&
              vht6.ht_rates[1][IWX_TLC_MCS_PER_BW_80] == 0x03f0,
              "BE201 VHT80 TLC uses mode 2, sgi 7 and 2SS MCS 4..9");
        iwx_tlc_config_cmd_v6 one{};
        mld_cmd::tlc_he(one, false);
        CHECK(one.ht_rates[0][IWX_TLC_MCS_PER_BW_80] == 0x0ff0 &&
              !one.ht_rates[1][IWX_TLC_MCS_PER_BW_80],
              "BE201 HE80 TLC leaves the second stream empty on a 1SS radio");
      }
      CHECK(be201::rx_amsdu_supported(true, 8192) && !be201::rx_amsdu_supported(true, 4096) &&
            !be201::rx_amsdu_supported(false, 8192),
            "RX A-MSDU is advertised only with --he80 and 8 KiB DMA buffers");
      {
        const uint8_t a[6] = {2, 1}, b[6] = {2, 2};
        be201::TxDemand tx;
        bool early = false;
        for (unsigned i = 1; i <= 23; ++i) {
          early |= tx.note(a, 1500, i);
          early |= tx.note(b, 1500, i);
          early |= tx.note(a, 90, i);
        }
        CHECK(!early && tx.note(a, 1200, 24) && !tx.note(b, 1500, 100002),
              "BE201 TX requires 24 payloads within 100 ms for one MAC");
        tx.failed(a, 100003);
        bool blocked = true, other = false;
        for (unsigned i = 0; i < 24; ++i) {
          blocked &= !tx.note(a, 1500, 2600002);
          other |= tx.note(b, 1500, 2600002);
        }
        for (unsigned i = 0; i < 23; ++i) blocked &= !tx.note(a, 1500, 2600003);
        CHECK(blocked && other && tx.note(a, 1500, 2600003),
              "BE201 TX cooldown is per MAC and requires fresh demand after 2.5 s");
        CHECK(be201::can_switch(500000, 0, 0) && !be201::can_switch(499999, 0, 0) &&
              !be201::can_switch(500000, 1, 0) && !be201::can_switch(500000, 0, 1),
              "BE201 queue preemption requires 500 ms idle and both queues empty");
        CHECK(!be201::can_setup(1, 1000000, 33) && be201::can_setup(1, 1000001, 33) &&
              be201::can_setup(1, 2, 0), "BE201 queue drain has bounded wait before forced removal");
      }
      {
        RadioAggStats stats{};
        stats.frames = 163;
        stats.singles = 130;
        stats.singles_ok = 128;
        stats.singles_fail = 2;
        CHECK(!be201::begin_session(stats, 33) && stats.frames == 163 &&
              be201::begin_session(stats, 0) && !stats.frames && !stats.singles &&
              !stats.singles_ok && !stats.singles_fail,
              "BE201 TX session counters reset only after drain");
        CHECK(!be201::stalled(true, 63, 0) && be201::stalled(true, 64, 0) &&
              !be201::stalled(true, 64, 1) && !be201::stalled(false, 127, 0) &&
              be201::stalled(false, 128, 0) && !be201::stalled(false, 128, 1),
              "BE201 zero acknowledgements stall after 64 HE or 128 VHT completions");
        CHECK(be201::valid_progress(0, 2, 2) && !be201::valid_progress(1, 2, 2) &&
              !be201::valid_progress(0, 0, 2) && !be201::valid_progress(0, 3, 2),
              "BE201 ignores duplicate, wrong TID and out-of-window completions");
        for (unsigned fail = 0; fail < 3; ++fail) {
          std::string order;
          const bool released = be201::release_queue(3,
              [&] { order += 'F'; return fail != 1; },
              [&] { order += 'R'; return fail != 2; });
          CHECK(released == (fail == 0) && order == (fail == 1 ? "F" : "FR"),
                "BE201 failed flush blocks REMOVE and failed REMOVE is never repeated");
        }
        CHECK(be201::release_queue(0, [] { return false; }, [] { return true; }),
              "BE201 empty queue skips flush");
        be201::CompletionWatch watch;
        CHECK(!watch.expired(10, 64, 64) &&
              !watch.expired(5000009, 64, 64) && watch.expired(5000010, 64, 64) &&
              !watch.expired(5000011, 64, 63) && !watch.expired(1, 64, 63) &&
              !watch.expired(6000000, 64, 0),
              "BE201 lost completions time out, progress, clock rollback and idle reset the timer");
        CHECK(!watch.expired(16000000, 65, 1) && !watch.expired(16500000, 65, 1) &&
              !watch.expired(20500000, 66, 1) && !watch.expired(25000000, 67, 1) &&
              !watch.expired(31000000, 67, 0),
              "BE201 idle gap, channel visits and sparse completions do not trip the watchdog");
        CHECK(!be201::unsent_delba_expired(1000099, 100, 0) &&
              be201::unsent_delba_expired(1000100, 100, 0) &&
              !be201::unsent_delba_expired(1000100, 100, 1) &&
              !be201::unsent_delba_expired(99, 100, 0),
              "BE201 DELBA expires even when its first submission never gets a ring slot");
        const uint8_t ap[6] = {2, 1, 2, 3, 4, 5};
        const uint8_t none[6] = {255, 255, 255, 255, 255, 255};
        static_assert(IWX_MAX_PORT_ID_NUM == 2);
        constexpr auto header = sizeof(iwx_rx_packet);
        CHECK(mld_cmd::valid_reply(IWX_DATA_PATH_GROUP, header) &&
              mld_cmd::valid_reply(IWX_DATA_PATH_GROUP, header + sizeof(iwx_rx_baid_cfg_resp)) &&
              !mld_cmd::valid_reply(IWX_DATA_PATH_GROUP | IWX_CMD_FAILED_MSK, header) &&
              !mld_cmd::valid_reply(IWX_DATA_PATH_GROUP, header - 1) &&
              !mld_cmd::valid_reply(IWX_DATA_PATH_GROUP, IWX_CMD_RESP_MAX + 1),
              "MLD key and BAID removal accept header-only success and reject failed or invalid replies");
        alignas(4) uint8_t real_buf[sizeof(iwx_mcast_filter_cmd)]{}, virtual_buf[sizeof(iwx_mcast_filter_cmd)]{};
        auto &real_filter = *reinterpret_cast<iwx_mcast_filter_cmd *>(real_buf);
        auto &virtual_filter = *reinterpret_cast<iwx_mcast_filter_cmd *>(virtual_buf);
        iwx_listener::StationMulticast station;
        unsigned writes = 0;
        auto clear = [&](unsigned port) {
          ++writes;
          mld_cmd::multicast_all(real_filter, none, port);
          return 0;
        };
        CHECK(station.update(true, [](unsigned) { return 1; }) && !station.update(false, clear) && !writes,
              "BE201 rejected AP filter needs no cleanup");
        CHECK(!station.update(true, [&](unsigned port) {
          mld_cmd::multicast_all(real_filter, ap, port);
          return 0;
        }) && station.installed, "BE201 installs AP filter before listener creation");
        mld_cmd::multicast_all(virtual_filter, mld_cmd::kVirtualBssid, be201::filter_port(true));
        CHECK(sizeof(real_filter) == 12 && virtual_filter.port_id == 1 && virtual_filter.filter_own &&
              virtual_filter.pass_all && !virtual_filter.count && !std::memcmp(virtual_filter.bssid, mld_cmd::kVirtualBssid, 6),
              "BE201 virtual multicast command selects a second pass-all BSS");
        mld_cmd::multicast_all(virtual_filter, none, be201::filter_port(true));
        CHECK(!real_filter.port_id && real_filter.pass_all && !std::memcmp(real_filter.bssid, ap, 6) &&
              virtual_filter.port_id == 1 && !std::memcmp(virtual_filter.bssid, none, 6) && !be201::filter_port(false),
              "BE201 Concurrent virtual BSS leaves the Wi-Fi multicast port intact");
        auto uncertain = station;
        CHECK(uncertain.update(false, [](unsigned) { return 1; }) && uncertain.installed,
              "BE201 failed AP filter clear retains ownership until reset");
        CHECK(!station.update(false, clear) && !station.installed && !station.update(false, clear) &&
              writes == 1 && !real_filter.port_id && !std::memcmp(real_filter.bssid, none, 6),
              "BE201 station leave clears port zero exactly once after virtual teardown");
        constexpr auto fw = "iwlwifi-bz-b0-fm-c0-c107.ucode";
        CHECK(be201::eligible(true, true, 0xa840, fw, "107.1", 4, 8, 3, 3, 6) &&
              !be201::eligible(true, true, 0x7740, fw, "107.1", 4, 8, 3, 3, 6) &&
              !be201::eligible(false, true, 0xa840, fw, "107.1", 4, 8, 3, 3, 6) &&
              !be201::eligible(true, false, 0xa840, fw, "107.1", 4, 8, 3, 3, 6) &&
              !be201::eligible(true, true, 0x272b, fw, "107.1", 4, 8, 3, 3, 6) &&
              !be201::eligible(true, true, 0xe440, fw, "107.1", 4, 8, 3, 3, 6) &&
              !be201::eligible(true, true, 0xa840, fw, "100.1", 4, 8, 3, 3, 6) &&
              !be201::eligible(true, true, 0xa840, fw, "107.1", 4, 8, 3, 3, 5),
              "BE201 virtual BSS requires A840 FM, aggregate, c107 and matching command ABI");
      }
      {
        be201::TlcCache cache;
        const uint8_t iphone[6] = {1, 2, 3, 4, 5, 6};
        const uint8_t imac[6] = {6, 5, 4, 3, 2, 1};
        const uint8_t locked[6] = {7, 7, 7, 7, 7, 7};
        const uint8_t late_lock[6] = {8, 8, 8, 8, 8, 8};
        const uint8_t vht_peer[6] = {9, 9, 9, 9, 9, 9};
        uint64_t acked = 0;
        unsigned retires = 0;
        CHECK(!cache.finish_stall(imac, 1, true, acked, [&] { ++retires; return false; }) &&
              !cache.vht_only(imac) &&
              !cache.finish_stall(imac, 2, true, acked, [&] { ++retires; ++acked; return true; }) &&
              cache.he_ok(imac) && !cache.vht_only(imac),
              "BE201 retirement failure or BA during forced queue removal prevents downgrade");
        acked = 0;
        retires = 0;
        const auto retire = [&] { ++retires; return true; };
        CHECK(!cache.finish_stall(imac, 3, true, acked, retire) &&
              retires == 1 && cache.he_ok(imac) && !cache.vht_only(imac),
              "BE201 locked HE peer retires on a later stall without losing HE80");
        CHECK(cache.prefer_he(iphone, 10) && cache.prefer_he(imac, 10) && !cache.vht_only(iphone),
              "BE201 TLC cache allows HE80 for every new peer");
        retires = 0;
        CHECK(cache.finish_stall(iphone, 20, true, acked, retire) &&
              retires == 1 && cache.vht_only(iphone) &&
              !cache.prefer_he(iphone, 30) && cache.prefer_he(imac, 30),
              "BE201 HE80 no-BA stall downgrades only that MAC to VHT80");
        retires = 0;
        CHECK(!cache.finish_stall(iphone, 31, false, acked, retire) &&
              retires == 1 && cache.vht_only(iphone) && !cache.he_ok(iphone),
              "BE201 VHT80 stall retires the station and preserves VHT-only mode");
        acked = 1;
        retires = 0;
        CHECK(!cache.finish_stall(imac, 32, true, acked, retire) &&
              !cache.finish_stall(iphone, 33, false, acked, retire) &&
              !retires && cache.he_ok(imac) && cache.vht_only(iphone),
              "BE201 late BA during drain preserves HE and VHT stations");
        const uint64_t kept = 2614;
        acked = kept;
        CHECK(!cache.finish_stall(imac, 34, true, acked, retire, kept) &&
              retires == 1 && cache.he_ok(imac) && !cache.vht_only(imac),
              "BE201 historical BAs do not prevent retirement on a kept-session stall");
        retires = 0;
        CHECK(!cache.finish_stall(iphone, 35, false, acked, [&] { ++acked; return retire(); }, kept) &&
              retires == 1 && acked > kept && cache.vht_only(iphone),
              "BE201 kept-session BA during retirement remains visible for cooldown decisions");
        retires = 0;
        CHECK(!cache.finish_stall(imac, 36, true, acked, retire, kept) && !retires && cache.he_ok(imac),
              "BE201 new BA during kept-session drain preserves the station");
        CHECK(!cache.note_no_ba(iphone, 40, true, 0) && !cache.note_no_ba(iphone, 40, false, 0),
              "BE201 a downgraded peer stays VHT80 and a VHT80 stall is not an HE downgrade");
        CHECK(cache.prefer_he(locked, 50), "BE201 locked peer starts on HE80");
        cache.note_ba(locked, 60, true);
        CHECK(cache.he_ok(locked) && !cache.vht_only(locked) && cache.prefer_he(locked, 70) &&
              !cache.note_no_ba(locked, 80, true, 0),
              "BE201 a real Block Ack under HE80 locks the MAC to HE80");
        CHECK(cache.prefer_he(late_lock, 90) && !cache.note_no_ba(late_lock, 95, true, 3) &&
              cache.he_ok(late_lock),
              "BE201 HE80 Block Ack observed at a stall check locks instead of downgrading");
        CHECK(cache.prefer_he(vht_peer, 100) && !cache.note_no_ba(vht_peer, 110, false, 0) &&
              !cache.vht_only(vht_peer) && cache.prefer_he(vht_peer, 120),
              "BE201 VHT80 no-BA stall does not mark an HE80-capable peer as VHT-only");
        be201::TlcCache lru;
        uint8_t first[6] = {0xcc, 0, 0, 0, 0, 1};
        CHECK(lru.prefer_he(first, 1), "BE201 TLC cache starts with an empty entry");
        lru.note_no_ba(first, 1, true, 0);
        uint8_t m2[6] = {0xcc, 0, 0, 0, 0, 2};
        uint8_t m3[6] = {0xcc, 0, 0, 0, 0, 3};
        for (unsigned i = 2; i <= 16; ++i) {
          uint8_t m[6] = {0xcc, 0, 0, 0, 0, static_cast<uint8_t>(i)};
          lru.prefer_he(m, i);
        }
        CHECK(lru.vht_only(first) && lru.prefer_he(m2, 50) && lru.prefer_he(m3, 51),
              "BE201 TLC cache retains 16 peers and touches them for LRU order");
        uint8_t m17[6] = {0xcc, 0, 0, 0, 0, 17};
        lru.prefer_he(m17, 60);
        CHECK(!lru.find(first) && lru.find(m17) && lru.find(m2) && lru.find(m3),
              "BE201 TLC cache evicts the least recently used peer after 16 entries");
        uint8_t m4[6] = {0xcc, 0, 0, 0, 0, 4};
        uint8_t m18[6] = {0xcc, 0, 0, 0, 0, 18};
        lru.prefer_he(m18, 70);
        CHECK(lru.find(m2) && lru.find(m3) && lru.find(m17) && lru.find(m18) && !lru.find(m4),
              "BE201 TLC cache keeps recently touched peers on eviction");
      }
      {
        /* Zero-cooldown HE80 -> VHT80 retry, then normal exponential backoff. */
        be201::TxDemand d;
        const uint8_t a[6] = {1}, b[6] = {2};
        bool ready = false;
        for (unsigned i = 0; i < 24; ++i) ready = d.note(a, 1500, 1000 + i);
        CHECK(ready && d.existing(a) && d.existing(a)->failures == 0,
              "BE201 fresh burst starts with an HE80 attempt");
        d.retry_now(a, 2000);
        CHECK(d.existing(a)->retry == 2000 && d.existing(a)->failures == 0,
              "BE201 HE80 downgrade uses zero cooldown and no failure count");
        ready = false;
        for (unsigned i = 0; i < 24; ++i) ready = d.note(a, 1500, 2000);
        CHECK(ready, "BE201 fresh demand retries immediately after zero cooldown");
        d.failed(a, 3000);
        CHECK(d.existing(a)->retry == 3000 + 2500000, "BE201 VHT80 first stall waits 2.5 s");
        bool burst = false;
        for (unsigned i = 0; i < 24; ++i) burst = d.note(a, 1500, 3000 + 2500000);
        CHECK(burst, "BE201 VHT80 retries after the first backoff");
        d.failed(a, 10000000);
        CHECK(d.existing(a)->retry == 10000000 + 10000000, "BE201 VHT80 second stall waits 10 s");
        d.failed(a, 30000000);
        CHECK(d.existing(a)->retry == 30000000 + 30000000, "BE201 VHT80 third stall waits 30 s");
        bool early = false;
        for (unsigned i = 0; i < 24; ++i) early |= d.note(a, 1500, 60000000 - 1);
        CHECK(!early, "BE201 30 s backoff blocks fresh demand early");
        ready = false;
        for (unsigned i = 0; i < 24; ++i) ready = d.note(a, 1500, 60000000);
        CHECK(ready, "BE201 backoff expires after 30 s");
        bool other = false;
        for (unsigned i = 0; i < 24; ++i) other = d.note(b, 1500, 100000000);
        CHECK(other && d.existing(a)->failures == 3,
              "BE201 independent MAC demand preserves another peer's backoff");
        d.retry_now(a, 100000001);
        CHECK(d.note(a, 1200, 100000002) && !d.existing(a)->failures,
              "BE201 downgrade needs no second burst");
        d.failed(a, UINT64_MAX - 10);
        CHECK(!d.note(a, 1500, UINT64_MAX - 1) && !d.note(a, 1500, 1) &&
              !d.existing(a)->retry && !be201::can_setup(100, 1, 1),
              "BE201 cooldown saturates and clock rollback cannot force queue reuse");
      }
      {
        /* Single AWDL TX-TLC slot: retire the previous TLC peer before
         * configuring another, but reuse the same peer at zero cost. */
        struct TlcPeer { bool used = false; bool tlc_active = false; };
        TlcPeer peers[4]{};
        unsigned retired[4]{};
        peers[0].used = true;
        peers[0].tlc_active = true;
        CHECK(be201::tlc_slots_to_retire(peers, 0, retired, 4) == 0,
              "BE201 TLC: same peer reuses its slot without STA_REMOVE");
        CHECK(be201::tlc_slots_to_retire(peers, 1, retired, 4) == 1 && retired[0] == 0,
              "BE201 TLC: previous TLC peer is retired before configuring another peer");
        peers[1].used = true; /* RX-only peer: no TLC_MNG_CONFIG yet */
        CHECK(be201::tlc_slots_to_retire(peers, 2, retired, 4) == 1 && retired[0] == 0,
              "BE201 TLC: RX-only peer holds no TLC slot and is not retired");
        peers[0] = {};
        peers[1].tlc_active = true;
        peers[2].used = true;
        peers[2].tlc_active = true;
        CHECK(be201::tlc_slots_to_retire(peers, 3, retired, 4) == 2 && retired[0] == 1 &&
              retired[1] == 2, "BE201 TLC: every stale TLC peer is collected, never the new slot");
        TlcPeer pool[4]{};
        const auto activate = [&](unsigned slot) -> unsigned {
          unsigned out[4]{};
          const unsigned n = be201::tlc_slots_to_retire(pool, static_cast<int>(slot), out, 4);
          for (unsigned i = 0; i < n; i++) pool[out[i]] = {};
          pool[slot].used = true;
          pool[slot].tlc_active = true;
          return n;
        };
        CHECK(activate(0) == 0 && activate(0) == 0, "BE201 TLC: repeated same-peer TX does not retire");
        CHECK(activate(1) == 1 && !pool[0].used && !pool[0].tlc_active && pool[1].tlc_active,
              "BE201 TLC: switching 0 -> 1 retires 0");
        CHECK(activate(2) == 1 && !pool[1].used && pool[2].tlc_active,
              "BE201 TLC: switching 1 -> 2 retires 1");
        CHECK(activate(3) == 1 && !pool[2].used && pool[3].tlc_active,
              "BE201 TLC: switching 2 -> 3 retires 2");
        CHECK(activate(0) == 1 && !pool[3].used && pool[0].tlc_active,
              "BE201 TLC: switching back 3 -> 0 retires 3");
      }
      {
        /* HE80 -> VHT80 downgrade keeps the same peer address: without an
         * explicit retirement the old HE TLC slot survives the VHT80 retry. */
        struct TlcPeer { bool used = false; bool tlc_active = false; };
        TlcPeer peers[4]{};
        peers[2].used = true;
        peers[2].tlc_active = true;
        unsigned retired[4]{};
        CHECK(be201::tlc_slots_to_retire(peers, 2, retired, 4) == 0 &&
              be201::downgrade_retire_slot(peers, 2, true) == 2,
              "BE201 HE80 -> VHT80 downgrade retires the old peer TLC slot");
        CHECK(be201::downgrade_retire_slot(peers, 2, false) == -1 &&
              be201::downgrade_retire_slot(peers, -1, true) == -1,
              "BE201 non-downgrade or idle peer retires no TLC slot");
        /* bz_agg_queue_drop() + bz_peer_drop() clears the slot; the VHT80
         * rebuild reuses the same slot with no stale HE TLC context. */
        peers[2] = {};
        peers[2].used = true;
        peers[2].tlc_active = true;
        CHECK(be201::tlc_slots_to_retire(peers, 2, retired, 4) == 0 &&
              be201::downgrade_retire_slot(peers, 3, true) == -1,
              "BE201 VHT80 rebuild starts clean on the retired peer slot");
      }
      {
        struct Slot { bool used; uint64_t last_us; };
        Slot slots[] = {{true, 1}, {true, 2}, {true, 9}, {true, 3}};
        CHECK(be201::eviction_slot(slots, false, 1) == 0 &&
              be201::eviction_slot(slots, false, 0) == 1 &&
              be201::eviction_slot(slots, true, 1) == 3 &&
              be201::eviction_slot(slots, false, -1) == 0,
              "BE201 peer reuse protects the associated AP and SCD owner");
      }
      {
        /* MLD RX activity refreshes an existing peer only, keeping it out of
         * the 4-slot LRU eviction. */
        struct RxPeer { bool used = false; uint8_t addr[6] = {}; uint64_t last_us = 0; };
        RxPeer peers[4]{};
        const uint8_t a[6] = {1}, b[6] = {2}, c[6] = {3};
        peers[0].used = true;
        std::memcpy(peers[0].addr, a, 6);
        peers[0].last_us = 10;
        peers[1].used = true;
        std::memcpy(peers[1].addr, b, 6);
        peers[1].last_us = 20;
        CHECK(be201::note_rx_peer(peers, a, 500) && peers[0].last_us == 500,
              "MLD RX note refreshes an existing peer's last_us");
        CHECK(!be201::note_rx_peer(peers, c, 600) && !peers[2].used,
              "MLD RX note does not create a peer for an unknown source");
        CHECK(be201::eviction_slot(peers, false, -1) == 1,
              "MLD RX refresh keeps the active peer out of LRU eviction");
      }
      for (int fail = 0; fail <= 3; ++fail) {
        bool associated = true, queue = true, station = true;
        std::string order;
        const bool ok = iwx_listener::drop_dummy(associated, queue, station,
            [&] { order += 'A'; return fail != 1; },
            [&] { order += 'Q'; return fail != 2; },
            [&] { order += 'S'; return fail != 3; });
        CHECK(ok == !fail && order == std::string("AQS").substr(0, fail ? fail : 3) &&
              associated == (fail == 1) && queue == (fail == 1 || fail == 2) && station == !!fail,
              "BE201 virtual BSS teardown stops on error and preserves live objects");
      }
      CHECK(iwx_listener::suspend_action(true, true, true, iwx_listener::State::Up, true) ==
                iwx_listener::SuspendAction::Teardown &&
            iwx_listener::suspend_action(true, true, true, iwx_listener::State::PhyOnly, true) ==
                iwx_listener::SuspendAction::RequestRestart &&
            !iwx_listener::may_create(true, true, true) && iwx_listener::may_create(true, true, false),
            "BE201 concurrent teardown precedes fresh firmware restore");
      bool associated = true, queue = false, station = true;
      CHECK(iwx_listener::drop_dummy(associated, queue, station, [] { return true; },
                [] { return false; }, [] { return true; }) && !associated && !queue && !station,
            "BE201 queue-less teardown allows restore");
    }
    /* TLV 18 as an iPhone in Japan sent it on 2026-11-16, and TLV 12 "JP". */
    const uint8_t tlv18[] = {0x0f, 0x03, 0x00, 0x03, 0xff, 0xff, 0x2c, 0x80, 0x2c, 0x80, 0x2c, 0x80,
                             0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x80, 0x06, 0x51,
                             0x2c, 0x80, 0x2c, 0x80, 0x2c, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                             0x2c, 0x80, 0x00, 0x00, 0x00};
    std::vector<uint8_t> f(40, 0);
    f[0] = 0xd0; f[24] = 0x7f; f[25] = 0x00; f[26] = 0x17; f[27] = 0xf2; f[28] = 0x08;
    f.push_back(18); f.push_back(sizeof(tlv18)); f.push_back(0);
    f.insert(f.end(), tlv18, tlv18 + sizeof(tlv18));
    const uint8_t tlv12[] = {12, 4, 0, 0, 0, 'J', 'P'};
    f.insert(f.end(), tlv12, tlv12 + sizeof(tlv12));
    CHECK(awdl::is_awdl_action(f.data(), f.size()), "AWDL action frame recognised");
    {
      /* Station pause during AWDL transfers (sta_yield.h), 100 ms ticks. */
      using sta_yield::Action;
      sta_yield::Controller y;
      uint64_t t = 1000000, n = 0;
      Action a = Action::None;
      for (int i = 0; i < 30; i++, t += 100000) a = y.tick(t, n += (i % 3 == 0), true);
      CHECK(!y.paused, "station stays on the air for AWDL discovery's trickle (3 frames/s)");
      for (int i = 0; i < 10 && !y.paused; i++, t += 100000) a = y.tick(t, n += 5, true);
      CHECK(y.paused && a == Action::Pause && y.why == sta_yield::Why::Busy, "an AWDL transfer pauses the station");
      {
        CHECK(ma_yield::enabled(true, true, false) && !ma_yield::enabled(true, false, false),
              "Ma guard follows automatic STA yield");
        CHECK(ma_yield::host_only(1, 0, false, 0, 1) && !ma_yield::host_only(1, 0, false, 0, 0) &&
                  !ma_yield::host_only(29, 30, true, 49, 0) && !ma_yield::host_only(31, 0, true, 49, 0) &&
                  ma_yield::host_only(30, 30, true, 0, 1) && ma_yield::bounded_turn(1, 0, false, 0, 0),
              "Ma respects PM=1 ordering, the deadline, and both STA rings");
        CHECK(MaYieldTest{}.run(1000, 0, true, false), "busy Ma grants an AWDL turn and preserves queued STA frames");
        CHECK(MaYieldTest{}.run(110, 0, true, false), "Ma sends final PM=1 and pauses once STA drains mid-turn");
        CHECK(MaYieldTest{}.run(0, 29, true, false), "Ma waits for late PM=0 aggregates before sending final PM=1");
        CHECK(MaYieldTest{}.run(0, 0, true, false), "idle Ma keeps the 30 ms firmware pause deadline");
        CHECK(MaYieldTest{}.run(0, 0, true, false, 3), "Ma retries rejected PM=1 enqueue before firmware pause");
        CHECK(MaYieldTest{}.run(0, 0, true, false, 1000), "persistently rejected PM=1 safely ends without pausing");
        CHECK(MaYieldTest{}.run(1000, 0, true, true), "forced hold bypasses Ma drain policy");
        CHECK(MaYieldTest{}.run(1000, 0, false, false), "other cards keep their firmware pause deadline");
      }
      sta_yield::Controller z = y;
      CHECK(z.tick(t, n + 50, false) == Action::Resume, "station down or on AWDL's channel ends the pause");
      for (int i = 0; i < 5; i++, t += 100000) a = y.tick(t, n += 5, true);
      CHECK(y.paused, "pause holds while the transfer runs");
      bool resumed = false;
      for (int i = 0; i < 30; i++, t += 100000) a = y.tick(t, i == 0 ? n += 40 : n, true);
      CHECK(y.paused, "a 3 s retransmission gap does not end the pause");
      for (int i = 0; i < 80 && !resumed; i++, t += 100000) resumed = y.tick(t, n, true) == Action::Resume;
      CHECK(resumed && y.why == sta_yield::Why::Idle, "AWDL idle for 5 s brings the station back");
      for (int i = 0; i < 300 && y.why != sta_yield::Why::Visit; i++, t += 100000) y.tick(t, n += 5, true);
      CHECK(y.why == sta_yield::Why::Visit && !y.paused, "a long transfer still visits the access point");
      bool early = false;
      const uint64_t back = t;
      for (; t - back < sta_yield::kVisitUS - 100000; t += 100000) early |= y.tick(t, n += 5, true) == Action::Pause;
      CHECK(!early, "the visit lasts its full time");
    }
    {
      sta_yield::BusyNotice notice;
      CHECK(!notice.begin(false, true, false, 200000, 200000), "same channel cannot report shortened AWDL bursts");
      CHECK(!notice.begin(true, true, false, 200000, 200000), "idle AWDL or refused pause is not a burst");
      CHECK(!notice.begin(true, true, true, 15000000, 200000), "BA hold is not a burst even under 120 s hold");
      CHECK(!notice.begin(true, true, true, 250000, 200000), "bounded Ma turn is not an AP burst");
      CHECK(notice.begin(true, true, true, 200000, 200000), "first applied short burst is reported");
      CHECK(!notice.begin(true, true, false, 200000, 200000) && !notice.begin(true, true, true, 200000, 200000),
            "AP visits do not duplicate a busy period");
      CHECK(!notice.begin(false, true, false, 200000, 200000) && notice.begin(true, true, true, 200000, 200000),
            "reassociation starts a new busy period");
      CHECK(!notice.begin(true, false, true, 4500000, 200000) && notice.begin(true, true, true, 200000, 200000),
            "quiet traffic rearms the notice");
    }
    {
      /* Whether the access point is in use, from the station's own byte counts
       * (sta_yield.h): the BE211 gives it a share of the air only while it is.
       * Bytes, not frames: an idle network still carries mDNS, ARP and other
       * neighbours' broadcast at a few frames a second, and a frame test never
       * goes quiet. 64 KB in a second is a page, not chatter. */
      sta_yield::ApWatch w;
      uint64_t t = 1000000, n = 0;
      bool busy = true;
      for (int i = 0; i < 30; i++, t += 100000) busy = w.tick(t, n); /* an idle PC: nothing in or out */
      CHECK(!busy, "a quiet access point leaves AWDL its long bursts");
      for (int i = 0; i < 30; i++, t += 100000) busy = w.tick(t, n += 2000);
      CHECK(!busy, "20 KB/s of neighbour chatter does not take the air from AWDL");
      for (int i = 0; i < 10; i++, t += 100000) busy = w.tick(t, n += 40000); /* a page loading */
      CHECK(busy, "traffic on the access point takes its share of the air in 200 ms windows");
      for (int i = 0; i < 55; i++, t += 100000) busy = w.tick(t, n); /* page done, 5.5 s of quiet */
      CHECK(busy, "the access point keeps its share between the bursts of one page");
      /* The window is a second long, so the burst still counts for a second
       * after it ends: the hold runs out kApHoldUS plus kApWindowUS later. */
      for (int i = 0; i < 45; i++, t += 100000) busy = w.tick(t, n); /* 10 s of quiet */
      CHECK(!busy, "a quiet access point gets the long bursts back");
      CHECK(w.tick(t, n += 70000), "a page takes the air back at once");
    }
    {
      /* What Windows asks for, with the bar a click needs (sta_yield.h): a
       * click is a DNS query, a SYN and a TLS hello, about a kilobyte inside
       * one round trip; the idle station link measured ~150 B/s each way. */
      sta_yield::ApWatch c(sta_yield::kClickBytes, sta_yield::kClickWindowUS, sta_yield::kClickHoldUS);
      uint64_t t = 1000000, n = 0;
      bool busy = true;
      for (int i = 0; i < 50; i++, t += 100000) busy = c.tick(t, n += 15); /* 150 B/s of chatter */
      CHECK(!busy, "idle telemetry does not bring the station back");
      for (int i = 0; i < 3; i++, t += 100000) busy = c.tick(t, n += 300); /* DNS, SYN, hello */
      CHECK(busy, "one page request brings the station back at once");
      for (int i = 0; i < 30; i++, t += 100000) busy = c.tick(t, n); /* 3 s later */
      CHECK(!busy, "the click is served and AWDL gets its bursts back");
      // Repeated small Windows packets, not one large page request (#695).
      uint8_t packet[300] = {};
      packet[12] = 8; packet[14] = 0x45; packet[17] = 40; packet[23] = 6; packet[46] = 0x50;
      CHECK(!iwx_input::small_data(packet, 60), "padded TCP ACK is not interactive");
      packet[17] = 48;
      CHECK(iwx_input::small_data(packet, 62), "small TCP data counts");
      CHECK(!iwx_input::small_data(packet, 54), "truncated TCP ignored");
      CHECK(!iwx_input::small_data(packet, 300), "large frames ignored");
      packet[0] = 1;
      CHECK(!iwx_input::small_data(packet, 62), "multicast ignored");
      packet[0] = 0; packet[12] = 0x86; packet[13] = 0xdd; packet[14] = 0x60;
      packet[19] = 16; packet[20] = 17; packet[59] = 16;
      CHECK(iwx_input::small_data(packet, 70), "small IPv6 UDP data counts");
      packet[56] = 0x14; packet[57] = 0xe9;
      CHECK(!iwx_input::small_data(packet, 70), "unicast mDNS ignored");
      sta_yield::ApWatch input(iwx_input::kFrames, sta_yield::kClickWindowUS, sta_yield::kClickHoldUS);
      n = 0;
      input.tick(t, n);
      for (int i = 0; i < 6; ++i, t += 50000) busy = input.tick(t, ++n);
      CHECK(busy, "small interactive packets reclaim BE201 airtime");
      for (int i = 0; i < 70; ++i, t += 50000) busy = input.tick(t, n);
      CHECK(!busy, "BE201 returns to long bursts after input stops");
    }
    {
      sta_yield::Controller y;
      y.max_pause_us = be201::kInputBurstUS;
      y.min_back_us = y.visit_us = sta_yield::kApBusyVisitUS;
      y.idle_us = 1500000;
      y.tick(100000, 0, true);
      CHECK(y.tick(200000, 10, true) == sta_yield::Action::Pause, "BE201 transfer starts");
      bool uninterrupted = true;
      for (unsigned i = 1; i < 15; ++i)
        uninterrupted &= y.tick(200000 + i * 100000, 10 + i * 10, true) == sta_yield::Action::None;
      CHECK(uninterrupted && y.tick(1700000, 160, true) == sta_yield::Action::Resume &&
            y.visiting(1799999) && !y.visiting(1800000) &&
            y.tick(1800000, 170, true) == sta_yield::Action::Pause,
            "BE201 interactive traffic allows 1.5 s of AWDL then a 100 ms AP visit");
    }
    {
      awdl::AddbaRequest r{};
      r.token = 9;
      r.tid = 0;
      r.window = 64;
      uint8_t own[6] = {2, 0, 0, 0, 0, 1}, out[awdl::kAddbaResponseLength];
      awdl::build_addba_response(out, r, own, 1, false, awdl::kAddbaDeclined);
      CHECK(out[26] == 9 && out[27] == 37 && out[28] == 0, "ADDBA declined: token kept, status 37");
      awdl::build_addba_response(out, r, own, 1);
      CHECK(out[27] == 0 && out[28] == 0, "ADDBA accepted: status 0");
    }
    {
      /* build_addba_request() and parse_addba_request() must agree. The station
       * sends the request (#88); the parser is what reads a peer's request in
       * the AWDL path, so parse our own frame with the peer as the addressee. */
      uint8_t peer[6] = {0x24, 0x04, 0x25, 0x00, 0x00, 0x72};
      uint8_t station[6] = {0x00, 0xff, 0xff, 0x50, 0xbf, 0xf9};
      uint8_t req[awdl::kAddbaResponseLength];
      const size_t len = awdl::build_addba_request(req, peer, station, peer, 7, 0, 64, 0, 42);
      CHECK(len == 33 && req[0] == 0xd0 && req[24] == 3 && req[25] == 0 && req[26] == 7,
            "ADDBA request: 33 bytes, category 3, action 0, token kept");
      awdl::AddbaRequest back{};
      CHECK(awdl::parse_addba_request(req, len, peer, &back), "ADDBA request round-trips");
      CHECK(back.token == 7 && back.tid == 0 && back.window == 64 && back.immediate && !back.amsdu &&
                back.ssn == 0 && std::memcmp(back.peer, station, 6) == 0 &&
                std::memcmp(back.bssid, peer, 6) == 0,
            "ADDBA request: token, tid, window, policy, sequence and addresses survive");
      /* Bit 0 of the parameter set is the A-MSDU bit; the station sets it. */
      req[27] = static_cast<uint8_t>(req[27] | 0x01);
      CHECK(awdl::parse_addba_request(req, len, peer, &back) && back.amsdu, "ADDBA request: A-MSDU bit");
      /* A frame addressed to someone else must not parse. */
      uint8_t other[6] = {0x02, 0, 0, 0, 0, 0x99};
      CHECK(!awdl::parse_addba_request(req, len, other, &back), "ADDBA request: foreign address refused");
    }
    {
      /* FCS (#24/#25): CRC-32 check value, then a frame with its FCS. */
      const uint8_t nine[] = {'1', '2', '3', '4', '5', '6', '7', '8', '9'};
      CHECK(awdl::crc32_ieee(nine, 9) == 0xCBF43926u, "CRC-32 check value");
      CHECK(awdl::crc32_ieee(nullptr, 0) == 0, "empty CRC-32");
      /* Independent IEEE CRC-32 vectors for unaligned input and every tail length. */
      alignas(8) uint8_t pattern[72];
      for (size_t i = 0; i < sizeof(pattern); ++i) pattern[i] = static_cast<uint8_t>(i * 37 + 11);
      constexpr uint32_t expected[] = {0xA454924Bu, 0x63AD523Bu, 0xE30FCC30u, 0xDF8C8A7Fu,
                                       0x040BC0EFu, 0xE5DEDFBDu, 0x2585660Fu, 0xD3FC1BEDu};
      bool tails_ok = true;
      for (size_t tail = 0; tail < 8; ++tail)
        tails_ok &= awdl::crc32_ieee(pattern + 1, 64 + tail) == expected[tail];
      CHECK(tails_ok, "CRC-32 with unaligned monitor frames and partial final words");
      std::vector<uint8_t> g = f;
      g.push_back(21); g.push_back(2); g.push_back(0); g.push_back(3); g.push_back(2); /* version TLV */
      const size_t bare = g.size();
      CHECK(awdl::strip_valid_fcs(g.data(), bare) == bare, "frame without FCS kept whole");
      const awdl::AwdlTlvFit fit = awdl::awdl_tlv_fit(g.data(), bare);
      CHECK(fit.left == 0 && fit.has_version, "TLVs fill the frame, version TLV found");
      const uint32_t fcs = awdl::crc32_ieee(g.data(), bare);
      for (int i = 0; i < 4; i++) g.push_back(static_cast<uint8_t>(fcs >> (8 * i)));
      CHECK(awdl::strip_valid_fcs(g.data(), g.size()) == bare, "valid FCS removed");
      CHECK(awdl::awdl_tlv_fit(g.data(), g.size()).left == 4, "FCS left on shows as 4 bytes after the TLVs");
      g.back() ^= 1;
      CHECK(awdl::strip_valid_fcs(g.data(), g.size()) == g.size(), "wrong FCS kept");
    }
    {
      /* #4: our DELBA as the session's sender, and when an idle session ends. */
      const uint8_t phone[6] = {2, 1, 1, 1, 1, 1}, pc[6] = {2, 2, 2, 2, 2, 2};
      const uint8_t bss[6] = {0x00, 0x25, 0x00, 0xff, 0x94, 0x73};
      uint8_t d[awdl::kDelbaLength];
      CHECK(awdl::build_delba(d, phone, pc, bss, 0, true, 7) == 30, "DELBA is 30 bytes");
      bool sender = false;
      uint8_t tid = 9;
      CHECK(awdl::parse_delba(d, sizeof(d), phone, &sender, &tid) && sender && tid == 0,
            "DELBA reads back as the sender's, TID 0");
      const be201::RxBaSnapshot rx{0x89, 0x89};
      CHECK(rx.needs_station() && rx.lost_tids(0x89) == 0, "restored RX agreements need no DELBA");
      CHECK(rx.lost_tids(0x09) == 0x80, "only the failed RX TID needs DELBA");
      CHECK(rx.lost_tids(0) == 0x89, "station restore failure loses every RX TID");
      const be201::RxBaSnapshot empty{};
      CHECK(!empty.needs_station() && !empty.lost_tids(0), "TX-only peer skips RX station restore");
      const be201::RxBaSnapshot missing{0x08};
      CHECK(!missing.needs_station() && missing.lost_tids(0) == 0x08,
            "missing reorder state falls back to DELBA without a station");
      be201::PendingRxDelba pending;
      struct Peer {
        bool used;
        uint8_t addr[6], valid;
      } peers[] = {{false, {2, 1, 1, 1, 1, 1}, 0}};
      unsigned emitted = 0;
      bool valid_frames = true;
      const auto receive = [&](const uint8_t *addr, uint8_t t) {
        awdl::build_delba(d, addr, pc, bss, t, false, 8);
        valid_frames &= !std::memcmp(d + 4, phone, 6) && d[26] == 0 && d[27] == (t << 4) &&
                        d[28] == 39 && d[29] == 0 &&
                        awdl::parse_delba(d, sizeof(d), phone, &sender, &tid) && !sender && tid == t;
        emitted += 1u << t;
      };
      pending.record(phone, 0);
      pending.drain(peers, receive);
      CHECK(!emitted, "Bz drop without RX sessions sends no DELBA");
      pending.record(peers[0].addr, 1);
      pending.record(phone, 0x41);
      peers[0].addr[5] = 2;
      pending.drain(peers, receive);
      pending.drain(peers, receive);
      CHECK(valid_frames && emitted == 0x41,
            "Bz slot reuse preserves recipient DELBA address, TIDs 0 and 6 once each, reason 39");
      peers[0] = {true, {2, 1, 1, 1, 1, 1}, 1};
      pending.record(phone, 0x41);
      emitted = 0;
      pending.drain(peers, receive);
      CHECK(emitted == 0x40, "Bz recipient DELBA skips a reopened TID");
      bool overflow_reported = true;
      for (unsigned i = 0; i <= pending.capacity; ++i) {
        uint8_t addr[6] = {2, 0, 0, 0, 0, static_cast<uint8_t>(i)};
        if (pending.record(addr, 1) != (i < pending.capacity)) overflow_reported = false;
      }
      unsigned notices = 0;
      pending.drain(peers, [&](const uint8_t *, uint8_t) { ++notices; });
      CHECK(overflow_reported && notices == pending.capacity, "Bz reports dropped RX DELBA when full");
      struct Queued {
        std::vector<uint8_t> frame;
        awdl::UnicastRetry tx{};
        int rx_ba_tid = -1;
        bool superseded = false, ends_ba = false;
      };
      std::deque<Queued> queued;
      awdl::AddbaRequest request{};
      std::memcpy(request.peer, phone, 6);
      request.tid = 6;
      uint8_t acceptance[awdl::kAddbaResponseLength];
      awdl::build_addba_response(acceptance, request, pc, 8, false, 0);
      be201::queue_rx_ba(queued, acceptance, sizeof(acceptance), 6);
      queued.front().tx.slot = 7;
      be201::queue_rx_ba(queued, acceptance, sizeof(acceptance), 6);
      awdl::build_delba(d, pc, phone, bss, 6, false, 9);
      be201::queue_rx_ba(queued, d, sizeof(d), 6);
      awdl::build_delba(d, phone, pc, bss, 6, false, 10);
      be201::queue_rx_ba(queued, d, sizeof(d), 6);
      CHECK(!queued.front().ends_ba && queued.front().tx.ready(0) &&
            !queued[1].superseded && queued[2].tx.abandon &&
            queued[3].superseded && queued[3].tx.slot == 7 && !queued[3].tx.finished(),
            "Bz recipient DELBA replaces stale retries, keeps in-flight slots and leaves other peers alone");
      CHECK(!awdl::ba_tx_session_idle(true, 0, 0, 1000000, 500000, 9000000), "BA session kept during a bulk send");
      CHECK(!awdl::ba_tx_session_idle(false, 3, 0, 1000000, 500000, 9000000), "BA session kept while frames wait");
      CHECK(!awdl::ba_tx_session_idle(false, 0, 1, 1000000, 500000, 9000000), "BA session kept while frames are queued");
      CHECK(!awdl::ba_tx_session_idle(false, 0, 0, 1000000, 500000, 2000000), "BA session kept 1 s after the last A-MPDU");
      CHECK(!awdl::ba_tx_session_idle(false, 0, 0, 1000000, 500000, 3400000), "BA session kept 2.4 s after the last A-MPDU");
      CHECK(awdl::ba_tx_session_idle(false, 0, 0, 1000000, 500000, 3600000), "BA session ended 2.6 s after the last A-MPDU");
      CHECK(awdl::ba_tx_session_idle(false, 0, 0, 0, 500000, 3100000), "BA session with no A-MPDU ends 2.6 s after agreeing");
      /* BE211 keeps the session through a back-to-back send; other cards do not. */
      CHECK(!awdl::ba_tx_session_idle(false, 0, 0, 1000000, 500000, 4900000, awdl::kBzBaTxIdleEndUS),
            "BE211 keeps BA through a 3.9 s gap between sends");
      CHECK(!awdl::ba_tx_session_idle(false, 0, 0, 1000000, 500000, 7000000, awdl::kBzBaTxIdleEndUS),
            "BE211 keeps BA 6 s after the last A-MPDU");
      CHECK(awdl::ba_tx_session_idle(false, 0, 0, 1000000, 500000, 9200000, awdl::kBzBaTxIdleEndUS),
            "BE211 ends BA 8.2 s after the last A-MPDU");
      /* BE200 keeps the session; each send on it must get a Block Ack. */
      CHECK(awdl::ba_tx_backoff_us(false) == awdl::kBaTxFailBackoffUS, "BA backoff: a minute without a station");
      CHECK(awdl::ba_tx_backoff_us(true) == 10000000, "BA backoff: 10 s when a station shares the radio");
      {
        /* The window the A-MPDU queue is held for (#744), at the BE200's 4.5 s / 0.5 s. */
        sta_yield::Controller y;
        y.max_pause_us = 4500000;
        y.visit_us = y.min_back_us = 500000;
        y.idle_us = 1500000;
        uint64_t t = 1000000, n = 0;
        while (y.tick(t, n += 50, true) != sta_yield::Action::Pause) t += 100000;
        CHECK(!y.visiting(t), "BE200 A-MPDUs flow during the AWDL burst");
        while (y.tick(t, n += 50, true) != sta_yield::Action::Resume) t += 100000;
        CHECK(y.visiting(t) && y.visiting(t + 499999), "BE200 A-MPDUs are held for the whole visit");
        CHECK(!y.visiting(t + 500000), "BE200 A-MPDUs resume when the visit ends");
      }
      CHECK(awdl::ba_tx_kept_send_check(10, 0) == awdl::KeptSendCheck::Wait, "kept BA: waits for the first acks");
      CHECK(awdl::ba_tx_kept_send_check(255, 0) == awdl::KeptSendCheck::Wait, "kept BA: 255 frames unacked still waits");
      CHECK(awdl::ba_tx_kept_send_check(256, 0) == awdl::KeptSendCheck::Stalled, "kept BA: 256 frames unacked ends it");
      CHECK(awdl::ba_tx_kept_send_check(300, 1) == awdl::KeptSendCheck::Acked, "kept BA: one ack clears the send");
    }
    {
      /* --coex-plan (ForbiddenItlwm PR #30). */
      using namespace awdl_plan;
      uint8_t away[16];
      CHECK(!plan_entries(true, 44, 80, 44, false, InfraClass::Idle, away), "plan: station on the AWDL channel, no router entries");
      CHECK(!plan_entries(true, 6, 20, 149, false, InfraClass::Idle, away), "plan: 2.4 GHz station keeps none");
      CHECK(!plan_entries(false, 40, 80, 149, false, InfraClass::Idle, away), "plan: no station, none");
      CHECK(plan_entries(true, 44, 160, 44, false, InfraClass::Idle, away), "plan: 160 MHz station over the AWDL channel");
      CHECK(plan_entries(true, 40, 80, 149, false, InfraClass::Idle, away) && away[6] && away[7] && away[14] &&
                away[15] && !away[0] && !away[13], "plan: AWDL idle: entries 6, 7, 14, 15");
      CHECK(plan_entries(true, 40, 80, 149, true, InfraClass::Idle, away) && away[15] && !away[6],
            "plan: AWDL data, router idle: entry 15 only");
      CHECK(plan_entries(true, 100, 80, 149, true, InfraClass::Data, away) && away[4] && away[12] && !away[11],
            "plan: router on a radar channel allowed; router data: 4, 5, 12-15");
      CHECK(plan_entries(true, 40, 80, 149, true, InfraClass::Streaming, away) && away[11],
            "plan: router streaming adds entry 11");
      InfraMeter m;
      m.note(1000000, 0, 0);
      CHECK(m.note(2000000, 200, 200 * 300) && m.cls == InfraClass::Data, "plan: 200 small packets/s is data");
      CHECK(m.note(3000000, 260, 200 * 300 + 60 * 1500) && m.cls == InfraClass::Streaming, "plan: big packets are streaming");
      CHECK(!m.note(3500000, 999, 0), "plan: sampled once a second");
      /* A frame of ours: TLV 4 (33 bytes, AW counter 0x0123 at 29, then a
       * 16-entry op-class sequence) and TLV 18 (the same sequence). */
      std::vector<uint8_t> g(40, 0);
      g[0] = 0xd0; g[24] = 0x7f; g[25] = 0x00; g[26] = 0x17; g[27] = 0xf2; g[28] = 0x08;
      std::vector<uint8_t> cs = {15, 3, 0, 3, 0xff, 0xff};
      for (int k = 0; k < 16; k++) { cs.push_back(149); cs.push_back(124); }
      std::vector<uint8_t> t4(33, 0);
      t4[29] = 0x23; t4[30] = 0x01;
      t4.insert(t4.end(), cs.begin(), cs.end());
      t4.push_back(0); t4.push_back(0);
      g.push_back(4); g.push_back(uint8_t(t4.size())); g.push_back(0);
      g.insert(g.end(), t4.begin(), t4.end());
      const size_t t18 = g.size();
      g.push_back(18); g.push_back(uint8_t(cs.size() + 3)); g.push_back(0);
      g.insert(g.end(), cs.begin(), cs.end());
      g.push_back(0); g.push_back(0); g.push_back(0);
      CHECK(frame_aw_counter(g.data(), g.size()) == 0x0123, "plan: AW counter read from TLV 4");
      CHECK(in_step(0x0123, 0x0123 / 4) && in_step(0x0123, 0x0123 / 4 + 1) && !in_step(0x0123, 0x0123 / 4 + 3),
            "plan: in step within one extended AW");
      plan_entries(true, 40, 80, 149, false, InfraClass::Idle, away);
      CHECK(rewrite_frame(g.data(), g.size(), away, 40), "plan: frame rewritten");
      const uint8_t *e18 = g.data() + t18 + 3 + 6;
      CHECK(e18[2 * 6] == 40 && e18[2 * 6 + 1] == 115 && e18[2 * 15] == 40 && e18[0] == 149 && e18[2 * 13] == 149,
            "plan: TLV 18 names channel 40 (class 115) in 6/15, 149 elsewhere");
      const uint8_t *e4 = g.data() + 40 + 3 + 33 + 6;
      CHECK(e4[2 * 7] == 40 && e4[2 * 8] == 149, "plan: TLV 4's sequence rewritten the same way");
      CHECK(awdl::awdl_tlv_fit(g.data(), g.size()).left == 0, "plan: rewritten frame keeps its TLV layout");
    }
    uint8_t seq[16];
    CHECK(awdl::peer_sequence(f.data(), f.size(), seq), "channel sequence parsed");
    CHECK(awdl::peer_channel(seq) == 44, "iPhone in Japan: peer 5 GHz channel is 44");
    char c[3];
    CHECK(awdl::peer_country(f.data(), f.size(), c) && std::string(c) == "JP", "peer country JP");
    awdl::PeerCountry pc;
    bool changed = false;
    for (int k = 0; k < 5; k++) changed |= pc.note(c);
    CHECK(changed && std::string(pc.confirmed) == "JP", "country confirmed after 5 frames");
    uint8_t s149[16] = {149, 149, 149, 0, 0, 0, 0, 0, 6, 149, 149, 149, 0, 0, 0, 0};
    CHECK(awdl::peer_channel(s149) == 149, "sequence naming 149 gives 149");
    uint8_t wifi44[16] = {149, 149, 0, 0, 0, 0, 44, 44, 149, 149, 0, 0, 0, 0, 44, 44};
    CHECK(awdl::peer_channel(wifi44) == 149, "44 only in Wi-Fi slots, 149 named: 149");
    uint8_t mostly149[16] = {44, 0, 149, 0, 0, 149, 0, 0, 6, 0, 149, 0, 0, 149, 0, 0};
    CHECK(awdl::peer_channel(mostly149) == 149, "mixed 44/149 sequence picks 149 when 149 has more AWDL slots (#590)");
    uint8_t wifi149[16] = {149, 149, 149, 0, 0, 0, 149, 149, 6, 149, 149, 0, 0, 0, 149, 149};
    CHECK(awdl::peer_channel(wifi149) == 149, "149 shared by AWDL and Wi-Fi slots still resolves to 149 (#590)");
    uint8_t tied[16] = {44, 149, 0, 0, 0, 0, 0, 0, 44, 149, 0, 0, 0, 0, 0, 0};
    CHECK(awdl::peer_channel(tied) == 44, "equal non-Wi-Fi slot counts keep 44 as tie-breaker");

    /* ADDBA request -> response round trip. */
    const uint8_t own[6] = {0x02, 1, 2, 3, 4, 5}, peer[6] = {0x66, 0x71, 0xa5, 0xbe, 0xeb, 0xb3};
    uint8_t req[33] = {};
    req[0] = 0xd0;
    std::memcpy(req + 4, own, 6);
    std::memcpy(req + 10, peer, 6);
    req[24] = 3; req[25] = 0; req[26] = 7;
    const uint16_t params = uint16_t(2 | (5 << 2) | (64 << 6));
    req[27] = uint8_t(params & 0xff); req[28] = uint8_t(params >> 8);
    req[31] = uint8_t((123 << 4) & 0xff); req[32] = uint8_t(123 >> 4);
    awdl::AddbaRequest r;
    CHECK(awdl::parse_addba_request(req, sizeof(req), own, &r) && r.tid == 5 && r.window == 64 &&
              r.ssn == 123 && r.token == 7 && r.immediate,
          "ADDBA request parsed (tid 5, window 64, ssn 123)");
    uint8_t ans[33];
    awdl::build_addba_response(ans, r, own, 9);
    CHECK(ans[25] == 1 && ans[26] == 7 && std::memcmp(ans + 4, peer, 6) == 0 &&
              (((ans[29] | ans[30] << 8) >> 2) & 15) == 5,
          "ADDBA response built for the same token and tid");

    /* Promiscuous policy + RX BA idle teardown (ForbiddenItlwm PR #57). */
    CHECK(awdl::want_promiscuous(false, false, false), "promiscuous stays on during idle discovery");
    CHECK(!awdl::want_promiscuous(false, false, true),
          "opening an RX BA session turns promiscuous off immediately without waiting for traffic");
    CHECK(!awdl::want_promiscuous(false, true, false), "agreed TX BA keeps promiscuous off");
    CHECK(!awdl::want_promiscuous(false, false, false, true), "active peer BA station keeps promiscuous off");
    CHECK(awdl::want_promiscuous(true, false, true), "asking for TX BA keeps promiscuous on for ADDBA response (#4)");
    CHECK(!awdl::want_promiscuous(false, false, false, false, true) &&
              !awdl::want_promiscuous(true, false, false, false, true),
          "same-channel Wi-Fi station keeps continuous listener IN_PROMISC off (iface108)");
    CHECK(radio::can_share_station_binding(true, true, 149, 149, radio::kChannelActiveFlag) &&
              radio::can_share_station_binding(true, true, 6, 6, 0) &&
              !radio::can_share_station_binding(true, true, 44, 44, 0) &&
              !radio::can_share_station_binding(true, true, 149, 36, radio::kChannelActiveFlag) &&
              !radio::can_share_station_binding(false, true, 149, 149, radio::kChannelActiveFlag) &&
              !radio::can_share_station_binding(true, false, 149, 149, radio::kChannelActiveFlag),
          "station shares listener binding only on the same active channel");
    {
      awdl::SameChannelProbe probe;
      CHECK(!probe.active(true, true, 1, 1, 1000), "same-channel probe waits for the first ask before opening");
      CHECK(!probe.active(true, true, 1, 2, 50000, true),
            "same-channel probe defers opening while peer schedule marks peer away");
      CHECK(probe.active(true, true, 1, 2, 100000, false) && probe.active(true, true, 1, 3, 250000, false),
            "same-channel probe opens one <= 250 ms receive window once peer is on-channel at ask #2");
      CHECK(!probe.active(true, true, 1, 3, 260000, true),
            "same-channel probe yields while peer transitions off-channel");
      CHECK(!probe.active(true, true, 1, 4, 100000 + awdl::SameChannelProbe::kWindowUS) &&
                !probe.active(true, true, 1, 5, 500000),
            "same-channel probe closes after 250 ms and stays closed across remaining asks in the bucket");
      CHECK(probe.active(true, true, 1, 2 + awdl::SameChannelProbe::kRetryAsks, 700000),
            "same-channel probe reopens a fresh <= 250 ms window on the next retry bucket (e.g. 2.4 GHz ch 6)");
      CHECK(probe.active(true, true, 2, 2, 1000000), "same-channel probe allows a new window for a new dialog token");
      CHECK(!probe.active(true, false, 2, 2, 1010000), "same-channel probe closes immediately once asking ends");
    }
    CHECK(!awdl::ba_rx_session_idle(1000000, 0, 60000000), "RX BA session stays open across a 59 s pause");
    CHECK(awdl::ba_rx_session_idle(1000000, 0, 61000000), "RX BA session with no data expires after 60 s");
    CHECK(!awdl::ba_rx_session_idle(1000000, 50000000, 109000000), "recent RX unicast data extends RX BA session");
    CHECK(awdl::ba_rx_session_idle(1000000, 50000000, 110000000), "RX BA session expires 60 s after last RX data");
    CHECK(awdl::ba_rx_idle_retire_applicable(false, 1000000, 0, 61000000),
          "60 s idle RX BA retirement runs on single-peer path");
    CHECK(!awdl::ba_rx_idle_retire_applicable(true, 1000000, 0, 61000000),
          "60 s idle RX BA retirement skipped on MLD multi-peer path");

    /* Two Apple devices and one firmware Block Ack station (#377). */
    const uint8_t ba_a[6] = {2, 0, 0, 0, 0, 1}, ba_b[6] = {2, 0, 0, 0, 0, 2};
    awdl::BaRxOwner ba_own;
    CHECK(!ba_own.keeps_out(ba_b, 1000000), "no RX BA owner: any peer may open a session");
    ba_own.opened(ba_a);
    CHECK(!ba_own.keeps_out(ba_b, 1000000), "an idle RX BA owner gives way to another peer");
    for (unsigned k = 0; k < awdl::BaRxOwner::kBulkFrames - 1; k++) ba_own.data(ba_a, 2000000 + k);
    CHECK(!ba_own.keeps_out(ba_b, 2100000), "a few frames (Discover, Ask) do not hold the RX BA station");
    ba_own.data(ba_a, 2100000);
    CHECK(ba_own.keeps_out(ba_b, 2100001), "an upload holds the RX BA station against another peer");
    CHECK(!ba_own.keeps_out(ba_a, 2100001), "the uploading peer may renew its own session");
    for (unsigned k = 0; k < 200; k++) ba_own.data(ba_b, 4000000 + k);
    CHECK(ba_own.keeps_out(ba_b, 2100000 + awdl::BaRxOwner::kHoldUS - 1), "the hold lasts over a short pause");
    CHECK(!ba_own.keeps_out(ba_b, 2100000 + awdl::BaRxOwner::kHoldUS), "another peer's data does not extend the hold");
    ba_own.data(ba_a, 9000000);
    CHECK(!ba_own.keeps_out(ba_b, 9000001), "one late frame does not hold the station again");
    ba_own.opened(ba_b);
    CHECK(!ba_own.keeps_out(ba_a, 9000002), "a new owner starts without a hold");

    awdl::RateLadder rl;
    for (int k = 0; k < 16; k++) rl.note(true, false);
    CHECK(rl.step == 1, "16 clean frames step the rate up");
    for (int k = 0; k < 16; k++) rl.note(k % 3 != 0, false);
    CHECK(rl.step == 0, "a third lost steps it back down");
    for (int k = 0; k < 16 * 8; k++) rl.note(true, false);
    CHECK(rl.step == 3, "20 MHz tops out at HT MCS 7");
    for (int k = 0; k < 16 * 8; k++) rl.note(true, true);
    CHECK(rl.step == 6, "80 MHz reaches VHT 2x2 MCS 8");
    for (int k = 0; k < 4; k++) rl.note(false, true);
    CHECK(rl.step == 5, "4 consecutive failures step down immediately (#91)");
    rl.note_give_up();
    CHECK(rl.step == 3, "abandoned unicast frame steps down by 2 (#91)");
    {
      /* One stream (BE211): 1 frame in 16 lost sits between the 5% climb and
       * the 20% drop rules, so the ladder stood still at legacy 48 Mbps. */
      awdl::RateLadder slow;
      slow.step = 4;
      for (int k = 0; k < 30; k++) slow.note(k % 16 != 0, true);
      CHECK(slow.step == 4 && slow.ups == 0, "1 in 16 lost, 5% rule: VHT MCS 4 does not climb");
      awdl::RateLadder fast;
      fast.step = 4;
      for (int k = 0; k < 30; k++) fast.note_with_limit(k % 16 != 0, 7u, 10u);
      CHECK(fast.step == 5 && fast.ups == 1, "1 in 16 lost, 10% rule: VHT MCS 4 climbs once");
    }
    CHECK(awdl::rssi_initial_rate_step(-42, true, 1) == 5, "strong 80 MHz RSSI (>=-46 dBm) seeds VHT80 MCS 7");
    CHECK(awdl::rssi_initial_rate_step(-52, true, 1) == 4, "good 80 MHz RSSI (>=-54 dBm) seeds VHT80 MCS 4");
    CHECK(awdl::rssi_initial_rate_step(-58, true, 1) == 1, "moderate/weak RSSI keeps conservative base step");
    CHECK(awdl::rssi_initial_rate_step(-40, false, 1) == 1, "20/40 MHz keeps conservative base step");
    CHECK(awdl::retry_rate_step(6, 0) == 6 && awdl::retry_rate_step(6, 1) == 4 && awdl::retry_rate_step(6, 2) == 0,
          "retries fall back two steps then Legacy 24 (#91)");

    awdl::BaTxBulk bulk;
    bulk.note(1000000, 0, false);
    CHECK(!bulk.note(1005000, 5, false) && !bulk.bulk, "BaTxBulk waits for 6 payload frames");
    CHECK(bulk.note(1006000, 6, false) && bulk.bulk, "BaTxBulk triggers immediately at 6+ payload frames");
    for (int k = 1; k <= 3; k++) CHECK(!bulk.note(1006000 + uint64_t(k) * 250000, 6, false) && bulk.bulk, "BaTxBulk holds across brief quiet");
    CHECK(bulk.note(2006000, 6, false) && !bulk.bulk, "BaTxBulk exits after 4 quiet windows (1 s)");
  }

  /* WPA2 crypto against published vectors. */
  {
    const auto hex_eq = [](const uint8_t *p, const char *hex) {
      for (size_t i = 0; hex[2 * i]; i++) {
        unsigned v;
        std::sscanf(hex + 2 * i, "%2x", &v);
        if (p[i] != v) return false;
      }
      return true;
    };
    uint8_t pmk[32];
    CHECK(crypto::pmk_from_passphrase("password", "IEEE", pmk) &&
              hex_eq(pmk, "f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e"),
          "PBKDF2 PMK matches IEEE 802.11i H.4 (\"password\"/\"IEEE\")");
    uint8_t key20[20];
    std::memset(key20, 0x0b, 20);
    uint8_t prf[64];
    const char *hi = "Hi There";
    CHECK(crypto::prf_sha1(key20, 20, "prefix", reinterpret_cast<const uint8_t *>(hi), 8, prf, 64) &&
              hex_eq(prf, "bcd4c650b30b9684951829e0d75f9d54b862175ed9f00606e17d8da35402ffee"
                          "75df78c3d31e0f889f012120c0862beb67753e7439ae242edb8373698356cf5a"),
          "PRF-512 matches IEEE 802.11i H.3 test 1");
    uint8_t kek[16], plain[16];
    for (int i = 0; i < 16; i++) {
      kek[i] = static_cast<uint8_t>(i);
      plain[i] = static_cast<uint8_t>(0x11 * i);
    }
    std::vector<uint8_t> wrapped, back;
    CHECK(crypto::aes_wrap(kek, 16, plain, 16, wrapped) &&
              hex_eq(wrapped.data(), "1fa68b0a8112b447aef34bd8fb5a7b829d3e862371d2cfe5"),
          "AES key wrap matches RFC 3394 4.1");
    CHECK(crypto::aes_unwrap(kek, 16, wrapped.data(), wrapped.size(), back) && back.size() == 16 &&
              std::memcmp(back.data(), plain, 16) == 0,
          "AES key unwrap round-trips");
    wrapped[3] ^= 1;
    CHECK(!crypto::aes_unwrap(kek, 16, wrapped.data(), wrapped.size(), back),
          "AES key unwrap rejects a corrupted key");

    /* WPA3: AES-CMAC (RFC 4493), P-256, SAE (IEEE 802.11-2020 J.10, as hostap's sae_tests), OWE. */
    auto unhex = [](const char *h, uint8_t *out) {
      for (size_t i = 0; h[2 * i]; i++) {
        unsigned b;
        std::sscanf(h + 2 * i, "%2x", &b);
        out[i] = static_cast<uint8_t>(b);
      }
    };
    uint8_t ck[16], cm[64], tag[16];
    unhex("2b7e151628aed2a6abf7158809cf4f3c", ck);
    unhex("6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51"
          "30c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710", cm);
    CHECK(wpa3::aes_cmac(ck, cm, 0, tag) && hex_eq(tag, "bb1d6929e95937287fa37d129b756746"), "AES-CMAC RFC 4493 (empty)");
    CHECK(wpa3::aes_cmac(ck, cm, 40, tag) && hex_eq(tag, "dfa66747de9ae63030ca32611497c827"), "AES-CMAC RFC 4493 (40 bytes)");
    CHECK(wpa3::aes_cmac(ck, cm, 64, tag) && hex_eq(tag, "51f0bebf7e3b9d92fc49741779363cfe"), "AES-CMAC RFC 4493 (64 bytes)");
    uint8_t two[32] = {}, g2[64];
    two[31] = 2;
    CHECK(wpa3::p256_mul_base(two, g2) &&
              hex_eq(g2, "7cf27b188d034f7e8a52380304b51ac3c08969e277f21b35a60b48fc47669978"
                         "07775510db8ed040293d9ac69f7430dbba7dade63ce982299e04b79d227873d1"),
          "P-256 2G");
    const uint8_t sa1[6] = {0x4d, 0x3f, 0x2f, 0xff, 0xe3, 0x87}, sa2[6] = {0xa5, 0xd8, 0xaa, 0x95, 0x8e, 0x3c};
    uint8_t srand[32], smask[32], peer[98];
    unhex("992465fd3daa3c60aa6565b7f62a2a7f2e12dd12f198faf4fbed89d7ff1ace94", srand);
    unhex("9507a90f777a044d6a0830b91ea3d5dd70bece44e1acffb86983b5e1bf9fb322", smask);
    unhex(
        "1300591b96f3397fb945100848e7b550543b6720d88337ee93fc49fd6df7e08b"
        "5223e71b9bb048d3873f20556953a96c91536fd8ee6ca9b4a68a148b056a909b"
        "e03e83ae208f60f8ef5537858074db06687032399862999b511e0a1552a5fea3"
        "17c2",
        peer);
    wpa3::Sae sae;
    const bool sae_ok = sae.prepare(sa1, sa2, "mekmitasdigoat") && sae.commit(srand, smask);
    const std::vector<uint8_t> body = sae.commit_body({});
    CHECK(sae_ok && body.size() == 98 &&
              hex_eq(body.data(),
        "13002e2c0f0db52440ad146d967114ce005ce1eab0aa2c2e5c2871b774f6c257"
        "5c65d5ad9e00829707aa36ba8b859738fc961d08243505f47c035376d7ac4bc8"
        "d7b95083bf43827d0fc31ed778dd3671fd21a46d1091d64b6f9a1e1272621325"
        "dbe1"),
          "SAE commit matches IEEE 802.11-2020 J.10");
    CHECK(sae.process_commit(peer, sizeof(peer)) &&
              hex_eq(sae.kck(), "1e733f6d9bd53256287304338831b09a39406d121017073a5c30db36f36cb81a") &&
              hex_eq(sae.pmk(), "4e4dfab1a2dd8ac1a91790f953faaa452ae5c6873ab75b63605ba663f8a7fe59") &&
              hex_eq(sae.pmkid(), "8747a600eea3f9f22475df58ca1e5498"),
          "SAE KCK, PMK and PMKID match J.10");
    CHECK(!sae.process_commit(body.data(), body.size()), "SAE refuses a reflected commit");
    {
      wpa3::Sae a, b;
      bool ok = a.prepare(sa1, sa2, "correct horse") && b.prepare(sa2, sa1, "correct horse") && a.commit() && b.commit();
      const auto ba = a.commit_body({}), bb = b.commit_body({});
      uint8_t ca[32], cb[32];
      ok = ok && a.process_commit(bb.data(), bb.size()) && b.process_commit(ba.data(), ba.size()) && a.confirm(1, ca) &&
           b.confirm(1, cb);
      CHECK(ok && std::memcmp(a.pmk(), b.pmk(), 32) == 0 && a.verify(1, cb) && b.verify(1, ca),
            "SAE peers with random values agree and confirm");
    }
    wpa3::Owe owe_a, owe_b;
    CHECK(owe_a.generate() && owe_b.generate() && owe_a.derive(owe_b.public_x()), "OWE key agreement");
  }

  /* Radio backends: capability matrix, per-capability policies, and a
   * station-less backend meeting the contract without stubs. */
  failures += radio_backend_test::run();

  /* Out-of-order completion: entries behind an older frame must not go back
   * into the hardware window, regardless of their previous retry deadline. */
  {
    awdl::UnicastRetry head, acked, failed;
    head.slot = 4;
    head.attempts = 1;
    head.first_us = head.sent_us = 100;
    acked.acked = true;
    failed.abandon = true;
    CHECK(!head.ready(101) && !acked.ready(101) && !failed.ready(101),
          "out-of-order completions stay out of the TX window");
    CHECK(!head.status_missing(100 + awdl::kTxStatusTimeoutUS - 1) &&
              head.status_missing(100 + awdl::kTxStatusTimeoutUS) &&
              head.expired(100 + awdl::kTxStatusTimeoutUS),
          "missing TX completion is recognized after the retry window");
    head.slot = -1;
    head.next_us = 2100;
    CHECK(!head.ready(2099) && head.ready(2100) && !head.expired(2100),
          "an unconfirmed frame still retries within its backoff and window");
    CHECK(head.expired(100 + awdl::kResendWindowUS),
          "expired retries cannot be resubmitted after a long pause");
    head.attempts = awdl::kResendMaxAttempts;
    CHECK(head.expired(2100), "unicast also bounds the number of retries");
  }

  /* Experimental A-MPDU send fallback (#4): trip only after two full windows
   * with zero Block Acks and >= 64 single-frame completions. */
  CHECK(!awdl::ba_tx_stalled_as_singles(127, 0, 127), "no-BA fallback waits for 128 frames");
  CHECK(!awdl::ba_tx_stalled_as_singles(128, 0, 63), "no-BA fallback waits for 64 single completions");
  CHECK(!awdl::ba_tx_stalled_as_singles(256, 1, 200), "no-BA fallback stays quiet once any Block Ack arrives");
  CHECK(awdl::ba_tx_stalled_as_singles(128, 0, 64), "no-BA fallback triggers on 128 frames / 0 BA / 64 singles");

  /* Never disable A-MPDU sending for the rest of the radio's life: a first
   * stall retries after a minute, later ones after five, and a session that did
   * produce Block Acks clears the count (#39). */
  CHECK(awdl::ba_tx_retry_us(1, 1000) == 1000 + awdl::kBaTxFailBackoffUS,
        "a first BA stall retries after the short backoff");
  CHECK(awdl::ba_tx_retry_us(2, 1000) == 1000 + awdl::kBaTxLongBackoffUS,
        "the second BA stall backs off for the long interval");
  CHECK(awdl::ba_tx_retry_us(9, 1000) == 1000 + awdl::kBaTxLongBackoffUS,
        "later BA stalls keep the long backoff, never forever");
  CHECK(awdl::kBaTxLongBackoffUS > awdl::kBaTxFailBackoffUS,
        "the long backoff is longer than the short one");

  /* Host TX queue policy: no station frame may leave the host while the
   * station is yielded to AWDL or paused, and a stranded queue must not keep
   * the radio main loop busy after the link leaves Running. */
  {
    CHECK(!sta_tx::can_send(false, false, false), "TX policy: a station that is not Running cannot send");
    CHECK(!sta_tx::can_send(true, true, false), "TX policy: a yielded station cannot send");
    CHECK(!sta_tx::can_send(true, false, true), "TX policy: a paused station cannot send");
    CHECK(sta_tx::can_send(true, false, false), "TX policy: a running, unyielded station can send");
    CHECK(!sta_tx::pending(false, false, false, true, 1), "TX policy: not Running is not busy");
    CHECK(!sta_tx::pending(true, true, false, true, 1), "TX policy: yielded queue is not busy");
    CHECK(!sta_tx::pending(true, false, true, true, 1), "TX policy: paused queue is not busy");
    CHECK(sta_tx::pending(true, false, false, true, 0), "TX policy: host queue is busy");
    CHECK(sta_tx::pending(true, false, false, false, 1), "TX policy: firmware queue is busy");
    CHECK(!sta_tx::host_queue_full(sta_tx::kHostQueueLimit - 1), "TX policy: one below the limit has room");
    CHECK(sta_tx::host_queue_full(sta_tx::kHostQueueLimit), "TX policy: the limit is full");
  }

  /* Intel MQ-RX / BAID hardware descriptor reordering (RxReorder: AWDL + Station). */
  {
    std::vector<uint16_t> out;
    RxReorder ro([&](const RxFrame &f) {
      const uint16_t sc = static_cast<uint16_t>(f.data[22] | (f.data[23] << 8));
      out.push_back(static_cast<uint16_t>((sc >> 4) & 0x0fffu));
    });
    const auto make_qos = [](uint16_t seq) {
      std::vector<uint8_t> buf(32, 0);
      buf[0] = 0x88; /* unicast QoS Data, unencrypted */
      buf[4] = 0x02; /* unicast RA */
      const uint16_t sc = static_cast<uint16_t>(seq << 4);
      buf[22] = static_cast<uint8_t>(sc);
      buf[23] = static_cast<uint8_t>(sc >> 8);
      return buf;
    };
    const auto wrap = [](const std::vector<uint8_t> &b) {
      RxFrame r{};
      r.data = b.data();
      r.len = b.size();
      return r;
    };
    const auto rdata = [](unsigned baid, uint16_t sn, uint16_t nssn, bool old_sn = false) -> uint32_t {
      return (old_sn ? 0x80000000u : 0u) | ((baid & 0x7fu) << 24) | ((uint32_t(sn) & 0xfffu) << 12) |
             (uint32_t(nssn) & 0xfffu);
    };
    auto f100 = make_qos(100), f101 = make_qos(101), f102 = make_qos(102), f104 = make_qos(104), f105 = make_qos(105);
    /* Unopened BAIDs (e.g. invalid 0x7f) pass straight through. */
    CHECK(!ro.frame(wrap(f100), rdata(0x7f, 100, 101), false, true, 1000) &&
              !ro.frame(wrap(f100), rdata(5, 100, 101), false, true, 1000) && out.empty(),
          "RxReorder leaves unopened and invalid BAIDs untouched");
    ro.open(2, 100, 64);
    /* Hardware-split A-MSDU subframes share one SN and must all be delivered without dropping subframe #2. */
    CHECK(ro.frame(wrap(f100), rdata(2, 100, 101), true, false, 1000) &&
              ro.frame(wrap(f100), rdata(2, 100, 101), true, true, 1001) &&
              out.size() == 2 && out[0] == 100 && out[1] == 100 &&
              ro.stats().in_order == 2 && ro.stats().held == 0,
          "RxReorder delivers all hardware-split A-MSDU subframes sharing one SN");
    /* Out-of-order subframe 102 (hole at 101, NSSN still 101) is buffered, and non-A-MSDU duplicate 102 is dropped. */
    CHECK(ro.frame(wrap(f102), rdata(2, 102, 101), false, true, 1100) && out.size() == 2 && ro.stats().held == 1,
          "RxReorder holds out-of-order subframe behind missing SN");
    CHECK(ro.frame(wrap(f102), rdata(2, 102, 101), false, true, 1120) && out.size() == 2 && ro.stats().held == 1 &&
              ro.stats().dropped_old == 1,
          "RxReorder suppresses duplicate non-A-MSDU retransmission in reorder buffer");
    /* Retransmitted missing subframe 101 with NSSN=103 releases 101 and 102 in order. */
    CHECK(ro.frame(wrap(f101), rdata(2, 101, 103), false, true, 1200) && out.size() == 4 && out[2] == 101 &&
              out[3] == 102,
          "RxReorder releases buffered subframes in sequence order once hole fills");
    /* Duplicate L2 retransmission flagged OLD_SN OR behind head_sn without OLD_SN is dropped without rewinding head_sn. */
    CHECK(ro.frame(wrap(f101), rdata(2, 101, 103, true), false, true, 1250) &&
              ro.frame(wrap(f101), rdata(2, 101, 102, false), false, true, 1260) && out.size() == 4 &&
              ro.stats().dropped_old == 3,
          "RxReorder drops stale behind-head retransmissions even without BA_OLD_SN");
    /* BAR / FRAME_RELEASE advances NSSN across a permanently lost frame (103). */
    CHECK(ro.frame(wrap(f104), rdata(2, 104, 103), false, true, 2000) && out.size() == 4,
          "RxReorder buffers 104 behind hole at 103");
    ro.release(2, 105);
    CHECK(out.size() == 5 && out[4] == 104 && ro.stats().notifications == 1,
          "RxReorder flushes up to NSSN on FRAME_RELEASE / BAR_FRAME_RELEASE");
    /* Timeout expiration flushes stalled frames after 100 ms, and close() flushes remaining on DELBA. */
    auto f106 = make_qos(106), f107 = make_qos(107);
    CHECK(ro.frame(wrap(f106), rdata(2, 106, 105), false, true, 3000) && out.size() == 5,
          "RxReorder holds 106 behind gap at 105");
    CHECK(ro.frame(wrap(f107), rdata(2, 107, 105), false, true, 3000) && out.size() == 5,
          "RxReorder holds 107 behind gap at 105");
    ro.expire(3000 + RxReorder::kTimeoutUs + 1);
    CHECK(out.size() == 7 && out[5] == 106 && out[6] == 107 && ro.stats().timed_out == 2,
          "RxReorder expires stalled subframes after 100 ms");
    auto f109 = make_qos(109);
    CHECK(ro.frame(wrap(f109), rdata(2, 109, 108), false, true, 200000) && out.size() == 7,
          "RxReorder holds 109 before session teardown");
    ro.close(2);
    CHECK(out.size() == 8 && out[7] == 109 && !ro.is_open(2),
          "RxReorder flushes remaining frames on session close");
  }

  /* AWDL TLV 18 channel sequence encodings (SIMPLE=0, LEGACY=1, OPCLASS=3). */
  {
    std::vector<uint8_t> mif(40 + 3 + 6 + 32, 0);
    mif[40] = 18;
    mif[41] = 38;
    mif[42] = 0;
    mif[43] = 15; /* count - 1 */
    mif[44] = 1;  /* LEGACY encoding: [flags, channel] */
    mif[45] = 0;
    for (unsigned n = 0; n < 16; ++n) {
      mif[49 + 2 * n] = 0x2b; /* flags byte (= 43, NOT channel!) */
      mif[49 + 2 * n + 1] = (n & 7) < 6 ? 149 : 6;
    }
    uint8_t seq[16] = {};
    CHECK(awdl::peer_sequence(mif.data(), mif.size(), seq) && seq[0] == 149 && seq[6] == 6 &&
              awdl::peer_channel(seq) == 149,
          "AWDL peer_sequence decodes LEGACY [flags, channel] TLV 18 properly");
  }

  /* Experimental Wi-Fi 6 station: our HE Capabilities, the AP's elements and
   * what the firmware gets from them. */
  {
    uint8_t mine[sta_he::kOurCapElementSize];
    CHECK(sta_he::our_cap_element(mine, true) == 24 && mine[0] == 255 && mine[1] == 22 && mine[2] == 35 &&
              mine[3] == 0x01 && (mine[10] & 0x20) && mine[20] == 0xfa && mine[21] == 0xff,
          "HE: our capabilities element (HTC-HE, LDPC, MCS 0-11 on two streams)");
    sta_he::our_cap_element(mine, false);
    CHECK(mine[20] == 0xfe && mine[22] == 0xfe, "HE: one-stream map when the card has one chain");

    /* PPE thresholds: NSS field 1 (two streams), RU 242 and 484; PPET16, PPET8 per pair. */
    const unsigned vals[4][2] = {{1, 2}, {3, 4}, {5, 6}, {0, 7}};
    uint8_t ppe[4] = {0x19, 0, 0, 0};
    unsigned bit = 7;
    for (const auto &v : vals)
      for (unsigned k = 0; k < 2; k++, bit += 3)
        for (unsigned b = 0; b < 3; b++)
          if ((v[k] >> b) & 1) ppe[(bit + b) / 8] |= static_cast<uint8_t>(1u << ((bit + b) % 8));
    std::vector<uint8_t> cap = {0x09, 0, 0x28, 0, 0, 0,                    /* MAC: HTC-HE, BSR, 32-bit BA */
                                0x04, 0x20, 0x08, 0, 0, 0, 0x80, 0, 0, 0, 0, /* PHY: 80 MHz, LDPC, STBC RX, PPE */
                                0xfa, 0xff, 0xfa, 0xff};
    cap.insert(cap.end(), ppe, ppe + 4);
    sta_he::ApHe ap;
    CHECK(sta_he::ppe_size(0x19, cap.data() + 6) == 4, "HE: PPE threshold size for 2 streams x 2 RUs");
    CHECK(sta_he::parse_cap(cap.data(), cap.size(), ap) && ap.cap && ap.ppe_len == 4 && ap.rx_mcs80 == 0xfffa &&
              ap.ldpc(),
          "HE: AP capabilities parsed");
    CHECK(!sta_he::parse_cap(cap.data(), cap.size() - 1, ap), "HE: truncated PPE thresholds rejected");
    sta_he::parse_cap(cap.data(), cap.size(), ap);
    const uint8_t op[6] = {0x44, 0x00, 0x00, 0x05, 0xfc, 0xff}; /* PE 4, RTS 4 (x32 us), color 5 */
    CHECK(sta_he::parse_op(op, sizeof(op), ap) && ap.bss_color() == 5 &&
              (ap.op_params & sta_he::kOpPeDurationMask) == 4 &&
              ((ap.op_params & sta_he::kOpRtsThresholdMask) >> 4) == 4,
          "HE: AP operation parsed (PE duration, RTS threshold, BSS color)");
    const uint8_t op_vht[6] = {0x00, 0x40, 0x00, 0x01, 0xfc, 0xff};
    sta_he::ApHe ap2;
    CHECK(!sta_he::parse_op(op_vht, sizeof(op_vht), ap2), "HE: operation missing its VHT info rejected");
    const uint8_t edca[13] = {0, 0x03, 0xa4, 8, 0x27, 0xa4, 8, 0x42, 0x43, 8, 0x62, 0x32, 8};
    CHECK(sta_he::parse_mu_edca(edca, sizeof(edca), ap) && ap.mu_edca && ap.mu_edca_rec[1] == 0xa4,
          "HE: MU EDCA records parsed");
    CHECK(sta_he::mu_edca_fw_ac(0) == 1 && sta_he::mu_edca_fw_ac(1) == 0 && sta_he::mu_edca_fw_ac(3) == 3,
          "HE: MU EDCA BE/BK/VI/VO map to firmware ACs");

    uint8_t pe[2][4][2];
    CHECK(sta_he::packet_ext(ap, &pe[0][0][0], 4) && pe[0][0][1] == 1 && pe[0][0][0] == 2 && pe[0][1][1] == 3 &&
              pe[0][1][0] == 4 && pe[1][0][1] == 5 && pe[1][0][0] == 6 && pe[1][1][1] == 0 && pe[1][1][0] == 7 &&
              pe[0][2][0] == 7 && pe[1][3][1] == 7,
          "HE: packet extension from PPE thresholds");
    sta_he::ApHe pad = ap;
    pad.phy[6] = 0;
    pad.ppe_len = 0;
    pad.phy[9] = 0x80; /* nominal padding 16 us */
    CHECK(sta_he::packet_ext(pad, &pe[0][0][0], 4) && pe[0][0][0] == 7 && pe[0][0][1] == 0 && pe[1][3][1] == 0,
          "HE: packet extension from nominal padding");
    pad.phy[9] = 0xc0;
    CHECK(!sta_he::packet_ext(pad, &pe[0][0][0], 4), "HE: reserved padding means no packet extension");
    uint8_t pe5[2][5][2];
    CHECK(sta_he::packet_ext(ap, &pe5[0][0][0], 5) && pe5[0][1][0] == 4 && pe5[1][1][1] == 0 && pe5[0][4][0] == 7,
          "HE: packet extension in the MLD layout (5 RU sizes)");

    CHECK(sta_he::tlc_mask(0xfffa, 0, true) == 0x0fff && sta_he::tlc_mask(0xfffa, 1, true) == 0x0fff,
          "HE: TLC MCS 0-11 on both streams");
    CHECK(sta_he::tlc_mask(0xfffa, 0, false) == 0x03ff, "HE: no MCS 10/11 without LDPC");
    CHECK(sta_he::tlc_mask(0xfff4, 0, true) == 0x00ff && sta_he::tlc_mask(0xfff4, 1, true) == 0x03ff,
          "HE: TLC follows the AP's per-stream map");
    CHECK(sta_he::tlc_mask(0xfffe, 1, true) == 0 && sta_he::ap_streams(0xfffe) == 1 && sta_he::ap_streams(0xfffa) == 2,
          "HE: one-stream AP");
    CHECK(sta_he::htc_flags(ap) == (1u | 1u << 4), "HE: HT Control flags (HTC-HE, BSR)");
  }

  /* Station MAC translation at the TAP boundary (#96): ARP, DHCPv4, IPv6 NDP. */
  {
    const uint8_t tap_mac[6] = {0x00, 0xff, 0xb1, 0xc5, 0x24, 0xcc};
    const uint8_t win_mac[6] = {0xa4, 0x6b, 0xb6, 0x12, 0x34, 0x56}; /* universal OUI (bit 1 == 0) */
    uint8_t arp[28] = {0x00, 0x01, 0x08, 0x00, 0x06, 0x04, 0x00, 0x01};
    std::memcpy(arp + 8, tap_mac, 6);
    CHECK(sta_mac_nat::translate_payload(0x0806, arp, sizeof(arp), tap_mac, win_mac, true) &&
              std::memcmp(arp + 8, win_mac, 6) == 0,
          "MAC NAT: ARP TX rewrites sender hardware address");
    std::memcpy(arp + 18, win_mac, 6);
    CHECK(sta_mac_nat::translate_payload(0x0806, arp, sizeof(arp), win_mac, tap_mac, false) &&
              std::memcmp(arp + 18, tap_mac, 6) == 0,
          "MAC NAT: ARP RX rewrites target hardware address");

    /* IPv4 DHCP Discover (20 IPv4 + 8 UDP + 250 BOOTP/options). */
    std::vector<uint8_t> dhcp(20 + 8 + 250, 0);
    dhcp[0] = 0x45;
    dhcp[9] = 17;
    dhcp[16] = 255; dhcp[17] = 255; dhcp[18] = 255; dhcp[19] = 255;
    const uint16_t ulen = 8 + 250;
    dhcp[20] = 0; dhcp[21] = 68; dhcp[22] = 0; dhcp[23] = 67;
    dhcp[24] = static_cast<uint8_t>(ulen >> 8); dhcp[25] = static_cast<uint8_t>(ulen);
    dhcp[26] = 0x12; dhcp[27] = 0x34; /* non-zero so checksum is recomputed */
    uint8_t *bp = dhcp.data() + 28;
    bp[0] = 1; bp[1] = 1; bp[2] = 6;
    std::memcpy(bp + 28, tap_mac, 6);
    bp[236] = 0x63; bp[237] = 0x82; bp[238] = 0x53; bp[239] = 0x63;
    bp[240] = 61; bp[241] = 7; bp[242] = 1;
    std::memcpy(bp + 243, tap_mac, 6);
    CHECK(sta_mac_nat::translate_payload(0x0800, dhcp.data(), dhcp.size(), tap_mac, win_mac, true) &&
              std::memcmp(bp + 28, win_mac, 6) == 0 && std::memcmp(bp + 243, win_mac, 6) == 0,
          "MAC NAT: DHCPv4 TX rewrites chaddr and Option 61");
    uint32_t sum = sta_mac_nat::csum_add(0, dhcp.data() + 12, 8);
    sum += 17u + ulen;
    sum = sta_mac_nat::csum_add(sum, dhcp.data() + 20, ulen);
    CHECK(sta_mac_nat::csum_fold(sum) == 0, "MAC NAT: DHCPv4 TX UDP checksum valid");

    /* DHCPv4 broadcast-flag fallback for campus/captive-portal relays. */
    std::vector<uint8_t> disc(20 + 8 + 256, 0);
    disc[0] = 0x45;
    disc[9] = 17;
    disc[16] = 255; disc[17] = 255; disc[18] = 255; disc[19] = 255;
    const uint16_t ulen2 = 8 + 256;
    disc[20] = 0; disc[21] = 68; disc[22] = 0; disc[23] = 67;
    disc[24] = static_cast<uint8_t>(ulen2 >> 8); disc[25] = static_cast<uint8_t>(ulen2);
    disc[26] = 0xab; disc[27] = 0xcd;
    uint8_t *bp2 = disc.data() + 28;
    bp2[0] = 1; bp2[1] = 1; bp2[2] = 6;
    std::memcpy(bp2 + 28, win_mac, 6);
    bp2[236] = 0x63; bp2[237] = 0x82; bp2[238] = 0x53; bp2[239] = 0x63;
    bp2[240] = 53; bp2[241] = 1; bp2[242] = 1; /* DISCOVER */
    bp2[243] = 255;

    bool ciaddr_zero = false;
    CHECK(sta_mac_nat::dhcp_message_type(disc.data(), disc.size(), true, &ciaddr_zero) == 1 && ciaddr_zero,
          "DHCP fallback: parses DHCPDISCOVER and zero ciaddr");

    sta_mac_nat::DhcpBroadcastFallback fb;
    bool latched = false;
    /* INIT-REBOOT REQUEST #1 followed by DHCPNAK, then DISCOVER #1 (unicast), then DISCOVER #2 (broadcast). */
    CHECK(!fb.on_tx(3, true, latched) && !latched, "DHCP fallback: initial reboot REQUEST stays unicast");
    fb.on_rx(6); /* DHCPNAK */
    CHECK(!fb.on_tx(1, true, latched) && !latched, "DHCP fallback: first DISCOVER stays unicast");
    CHECK(fb.on_tx(1, true, latched) && latched, "DHCP fallback: second DISCOVER without reply latches broadcast");
    CHECK(sta_mac_nat::set_dhcp_broadcast(disc.data(), disc.size()) && (bp2[10] & 0x80) != 0,
          "DHCP fallback: sets BOOTP BROADCAST flag (0x8000)");
    uint32_t sum_b = sta_mac_nat::csum_add(0, disc.data() + 12, 8);
    sum_b += 17u + ulen2;
    sum_b = sta_mac_nat::csum_add(sum_b, disc.data() + 20, ulen2);
    CHECK(sta_mac_nat::csum_fold(sum_b) == 0, "DHCP fallback: UDP checksum valid after BROADCAST flag");
    fb.on_rx(2); /* broadcast DHCPOFFER arrives */
    CHECK(fb.on_tx(3, true, latched) && !latched,
          "DHCP fallback: follow-up REQUEST keeps BROADCAST flag so DHCPACK is broadcast too");
    fb.on_rx(5); /* DHCPACK */
    CHECK(!fb.on_tx(3, false, latched), "DHCP fallback: bound RENEW (ciaddr != 0) stays unicast");

    /* IPv6 NDP Neighbor Solicitation (40 IPv6 + 32 ICMPv6). */
    std::vector<uint8_t> ndp(40 + 32, 0);
    ndp[0] = 0x60;
    ndp[5] = 32;
    ndp[6] = 58;
    ndp[8] = 0xfe; ndp[9] = 0x80;
    ndp[24] = 0xff; ndp[25] = 0x02;
    ndp[40] = 135; /* NS */
    ndp[64] = 1; ndp[65] = 1; /* SLLA */
    std::memcpy(ndp.data() + 66, tap_mac, 6);
    CHECK(sta_mac_nat::translate_payload(0x86dd, ndp.data(), ndp.size(), tap_mac, win_mac, true) &&
              std::memcmp(ndp.data() + 66, win_mac, 6) == 0,
          "MAC NAT: IPv6 NDP rewrites SLLA option");
    uint32_t sum6 = sta_mac_nat::csum_add(0, ndp.data() + 8, 32);
    sum6 += 32u + 58u;
    sum6 = sta_mac_nat::csum_add(sum6, ndp.data() + 40, 32);
    CHECK(sta_mac_nat::csum_fold(sum6) == 0, "MAC NAT: IPv6 NDP ICMPv6 checksum valid");
  }

  /* AWDL peer schedule pre-drain and pause margins across cross-channel away slots. */
  {
    awdl_sched::PeerSchedule s{};
    s.assumeZero = true;
    awdl_sched::PeerSyncInfo info{};
    info.awCounter = 0;      /* anchorEaw = 0 */
    info.downCounterTU = 64; /* anchorEndUS = 1000000 + 65536 */
    info.awPeriodTU = 16;    /* eawUS = 65536 */
    /* Slots 0..3 on ch 149, slots 4..7 away on ch 161, slot 8 on ch 6, slots 9..15 on ch 149. */
    const uint8_t seq[16] = {149, 149, 149, 149, 161, 161, 161, 161, 6, 149, 149, 149, 149, 149, 149, 149};
    std::memcpy(info.channels, seq, sizeof(seq));
    const uint64_t t0 = 1000000;
    s.note(info, t0, 149);
    const uint64_t eaw = 65536;
    const uint64_t end0 = t0 + eaw;         /* end of EAW 0 -> EAW 1 (both 149) */
    const uint64_t end1 = end0 + eaw;       /* end of EAW 1 -> EAW 2 (both 149) */
    const uint64_t end3 = end0 + 3 * eaw;   /* end of EAW 3 (149) -> EAW 4 (161 away) */
    const uint64_t start9 = end0 + 8 * eaw; /* start of EAW 9 (149) after EAW 8 (6 away) */

    CHECK(!s.shouldDrain(end1 - 4000) && !s.shouldPause(end1 - 4000),
          "peer schedule: consecutive present slots neither drain nor pause");
    CHECK(!s.shouldDrain(end3 - 10000) && !s.shouldPause(end3 - 10000),
          "peer schedule: >9 ms before away slot stays open");
    CHECK(s.shouldDrain(end3 - 8000) && !s.shouldPause(end3 - 8000),
          "peer schedule: 6-9 ms before away slot drains hardware ring before pausing");
    CHECK(s.shouldDrain(end3 - 5500) && s.shouldPause(end3 - 5500),
          "peer schedule: <=6 ms before away slot pauses station transmit");
    CHECK(s.shouldPause(start9 + 2000) && s.shouldDrain(start9 + 2000),
          "peer schedule: holds pause during 2.5 ms channel-return settling window");
    CHECK(!s.shouldPause(start9 + 3000) && !s.shouldDrain(start9 + 3000),
          "peer schedule: resumes cleanly after 2.5 ms return settling window");
    /* 5 away slots (4..8) = 327680 us; pauseLimitUS from 5500 us early must cover the full run + 2500 us late. */
    CHECK(s.pauseLimitUS(end3 - 5500) >= 5500 + 5 * eaw + awdl_sched::kPeerResumeLateUS,
          "peer schedule: pauseLimitUS covers early margin, 5-slot away run, and late margin");
  }

  /* Station TX STBC policy: requires 2 TX chains and AP RX STBC support (#336). */
  {
    CHECK(!sta_tx::allow_stbc_tx(0x1, true, 0x01ef, 0x33c279b1),
          "station TLC: 1x1 card (e.g. 9462) never enables VHT TX STBC");
    CHECK(!sta_tx::allow_stbc_tx(0x1, false, 0x01ef, 0),
          "station TLC: 1x1 card never enables HT TX STBC");
    CHECK(sta_tx::allow_stbc_tx(0x3, true, 0x01ef, 0x33c279b1),
          "station TLC: 2x2 card enables VHT TX STBC when AP supports RX STBC");
    CHECK(sta_tx::allow_stbc_tx(0x3, false, 0x01ef, 0),
          "station TLC: 2x2 card enables HT TX STBC when AP supports RX STBC");
    CHECK(!sta_tx::allow_stbc_tx(0x3, true, 0x01ef, 0x33c278b1),
          "station TLC: 2x2 card omits VHT TX STBC when AP lacks RX STBC");
    CHECK(!sta_tx::allow_stbc_tx(0x3, false, 0x00ef, 0),
          "station TLC: 2x2 card omits HT TX STBC when AP lacks RX STBC");
  }

  /* Open-WLAN DHCP broadcast fallback, control-frame priority, 1-hop sync tree
   * demotion, and AWDL 450 ms reorder timeout. */
  {
    sta_mac_nat::DhcpBroadcastFallback open_fb;
    open_fb.reset(true);
    bool latched = false;
    CHECK(open_fb.on_tx(3, true, latched) && !latched,
          "DHCP fallback: open network sets BROADCAST on initial INIT-REBOOT REQUEST");
    CHECK(!open_fb.on_tx(3, false, latched),
          "DHCP fallback: open network keeps bound RENEW unicast");

    uint8_t doze44[16] = {44, 0, 149, 0, 0, 0, 0, 0, 6, 0, 149, 0, 0, 0, 0, 0};
    CHECK(awdl::peer_channel(doze44) == 149,
          "dozing CN peer on Ch-44 router (two 149 social slots vs one 44): 149");

    std::vector<uint8_t> arp(42, 0);
    arp[12] = 0x08; arp[13] = 0x06;
    auto make_ipv4 = [](uint8_t proto, uint16_t ip_len, uint16_t sp, uint16_t dp) {
      std::vector<uint8_t> f(14 + ip_len, 0);
      f[12] = 0x08; f[13] = 0x00; f[14] = 0x45;
      f[16] = static_cast<uint8_t>(ip_len >> 8); f[17] = static_cast<uint8_t>(ip_len & 0xff);
      f[23] = proto;
      if (ip_len >= 24) {
        f[34] = static_cast<uint8_t>(sp >> 8); f[35] = static_cast<uint8_t>(sp & 0xff);
        f[36] = static_cast<uint8_t>(dp >> 8); f[37] = static_cast<uint8_t>(dp & 0xff);
      }
      return f;
    };
    auto dhcp = make_ipv4(17, 300, 68, 67);
    auto dns = make_ipv4(17, 72, 51234, 53);
    auto tcp_syn = make_ipv4(6, 52, 54321, 443);
    auto tcp_bulk = make_ipv4(6, 1400, 54321, 443);
    CHECK(sta_tx::is_priority_eth(arp.data(), arp.size()), "priority eth: ARP");
    CHECK(sta_tx::is_priority_eth(dhcp.data(), dhcp.size()), "priority eth: DHCPv4");
    CHECK(sta_tx::is_priority_eth(dns.data(), dns.size()), "priority eth: DNS");
    CHECK(sta_tx::is_priority_eth(tcp_syn.data(), tcp_syn.size()), "priority eth: small TCP control");
    CHECK(!sta_tx::is_priority_eth(tcp_bulk.data(), tcp_bulk.size()), "priority eth: bulk TCP is non-priority");

    /* 1-hop sync tree demotion during active transfers. */
    const uint8_t active_peer[6] = {0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01};
    const uint8_t bystander_peer[6] = {0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x02};
    auto make_elec_v2 = [](const uint8_t sa[6]) {
      std::vector<uint8_t> f(40, 0);
      f[0] = 0xd0;
      std::memcpy(f.data() + 10, sa, 6);
      f[24] = 0x7f; f[25] = 0x00; f[26] = 0x17; f[27] = 0xf2; f[28] = 0x08;
      f.push_back(24); f.push_back(40); f.push_back(0);
      std::vector<uint8_t> t24(40, 0);
      t24[12] = 9; t24[20] = 0x50; t24[24] = 0x50; t24[36] = 9;
      f.insert(f.end(), t24.begin(), t24.end());
      return f;
    };
    auto f_act = make_elec_v2(active_peer);
    auto f_bys = make_elec_v2(bystander_peer);
    CHECK(!awdl_plan::demote_foreign_sync_tree(f_act.data(), f_act.size(), active_peer),
          "coex sync tree: active transfer peer untouched");
    CHECK(awdl_plan::demote_foreign_sync_tree(f_bys.data(), f_bys.size(), active_peer) &&
              f_bys[43 + 12] == 0 && f_bys[43 + 20] == 1 && f_bys[43 + 24] == 1 && f_bys[43 + 36] == 0,
          "coex sync tree: foreign peer Election v2 demoted to metric=1, counter=0");

    /* RxReorder per-session timeout: 450 ms AWDL session holds across 200 ms gap. */
    unsigned delivered = 0;
    RxReorder ro([&](const RxFrame &) { delivered++; });
    ro.open(5, 10, 64, RxReorder::kAwdlTimeoutUs);
    uint8_t dummy[32] = {};
    dummy[0] = 0x88; /* unicast QoS Data */
    dummy[4] = 0x02;
    RxFrame rf{};
    rf.data = dummy;
    rf.len = sizeof(dummy);
    const uint32_t rd_sn11 = (5u << 24) | (11u << 12) | 10u; /* BAID 5 | SN 11 | NSSN 10 (hole at 10) */
    CHECK(ro.frame(rf, rd_sn11, false, true, 1000000) && ro.stats().held == 1,
          "RxReorder: holds out-of-order frame in 450 ms AWDL session");
    ro.expire(1200000); /* +200 ms: still held under 450 ms AWDL timeout */
    CHECK(delivered == 0 && ro.stats().timed_out == 0,
          "RxReorder: 450 ms AWDL session holds out-of-order frame across 200 ms off-channel gap");
    ro.expire(1500000); /* +500 ms: expires */
    CHECK(delivered == 1 && ro.stats().timed_out == 1,
          "RxReorder: 450 ms AWDL session releases held frame after timeout");
  }

  std::printf(failures ? "%d FAILED\n" : "all passed\n", failures);
  return failures ? 1 : 0;
}
