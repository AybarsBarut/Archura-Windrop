// SPDX-License-Identifier: GPL-2.0-only
// Offline Intel Wireless-AC 8265/9560/9260 firmware TLV, paging, and
// hardware wire-format self-test.
#include "iwm_fw.h"
#include "iwmreg.h"

#include <array>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <string>
#include <vector>

namespace {

int run_selftest(const std::filesystem::path &fw_dir, const std::filesystem::path &fw_8265) {
  int failures = 0;
  const auto check = [&failures](bool condition, const char *message) {
    if (!condition) {
      std::cout << "FAIL " << message << '\n';
      ++failures;
    } else {
      std::cout << "ok   " << message << '\n';
    }
  };

  // 1. Hardware descriptor and MVM wire-struct ABI checks.
  check(sizeof(iwm_rx_mpdu_desc) == 48 && sizeof(iwm_rx_mpdu_desc_v1) == 28,
        "MQ-RX MPDU descriptor matches 9000-series 48-byte wire ABI");
  check(sizeof(iwm_tx_cmd) == 56, "TX command header matches 56-byte API 46 ABI");
  check(sizeof(iwm_mcast_filter_cmd) == 12, "MCAST_FILTER_CMD matches 12-byte ABI");
  check(IWM_UCODE_TLV_CAPA_CT_KILL_BY_FW == 74u,
        "CT_KILL_BY_FW capability bit index is 74 (matches Linux iwlwifi)");
  check(iwm_get_dma_hi_addr(0x0000000F12345678ULL) == 0xFu &&
            iwm_get_dma_hi_addr(0x0000000087654321ULL) == 0x0u,
        "36-bit FH/TFD DMA high-address extraction preserves bits 35..32");

  // RX packet length masking helper.
  iwm_rx_packet rx_pkt{};
  rx_pkt.len_n_flags = htole32(128u | (1u << 29));
  check(iwm_rx_packet_len(&rx_pkt) == 128u &&
            iwm_rx_packet_payload_len(&rx_pkt) == (128u - sizeof(rx_pkt.hdr)),
        "iwm_rx_packet_len masks flag bits and computes payload length");
  rx_pkt.len_n_flags = htole32(2u);
  check(iwm_rx_packet_payload_len(&rx_pkt) == 0u,
        "iwm_rx_packet_payload_len clamps short frames to 0");

  // SCD byte-count table encoding & reset + 2SS HT MCS 15 rate_n_flags checks.
  check(iwm_scd_bc_entry(IWM_MONITOR_STA_ID, 1500u) == htole16(static_cast<uint16_t>(377u | (2u << 12))),
        "iwm_scd_bc_entry encodes dwords + monitor STA ID");
  check(iwm_scd_bc_reset(IWM_MONITOR_STA_ID) == htole16(static_cast<uint16_t>(1u | (2u << 12))),
        "iwm_scd_bc_reset writes 1 dword + monitor STA ID");
  check((0x0Fu | IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_ANT_AB_MSK) == 0xC10Fu &&
            (0x0Fu | IWM_RATE_MCS_HT_MSK | IWM_RATE_MCS_SGI_MSK | IWM_RATE_MCS_ANT_AB_MSK) == 0xE10Fu,
        "2SS HT MCS 15 rate_n_flags match verified 9560 values (0xC10F / 0xE10F)");
  check(IWM_TX_CMD_LIFE_TIME_PROBE_RESP == 40000u &&
            IWM_MAC_FLG_SHORT_SLOT == (1u << 4) &&
            IWM_MAC_QOS_FLG_UPDATE_EDCA == 1u,
        "AWDL TX lifetime and MAC EDCA/short-slot flags match 9000-series ABI");
  check(iwm_is_8265(0x24FD) && iwm_uses_legacy_rx(0x24FD) &&
            iwm_is_discrete(0x24FD) && !iwm_uses_legacy_rx(0xA370) &&
            IWM_RX_LEGACY_RING_COUNT == 256u,
        "8265 is routed to the discrete 8000-family legacy RX ring");

  // Legacy 8000-family MPDU response has a byte-count prefix and trailing status.
  {
    std::array<uint8_t, 40> packet{};
    packet[0] = 24;
    packet[4] = 0x08;
    const uint32_t status = IWM_RX_MPDU_RES_STATUS_CRC_OK | IWM_RX_MPDU_RES_STATUS_OVERRUN_OK;
    std::memcpy(packet.data() + 28, &status, sizeof(status));
    iwm_legacy_rx_mpdu_view view{};
    check(iwm_parse_legacy_rx_mpdu(packet.data(), 32, view) &&
              view.frame == packet.data() + sizeof(iwm_rx_mpdu_res_start) &&
              view.frame_len == 24 && view.status == status,
          "legacy RX MPDU parser extracts bounded frame and trailing status");
    check(!iwm_parse_legacy_rx_mpdu(packet.data(), 31, view),
          "legacy RX MPDU parser rejects a truncated trailing status");
  }

  // 2. Real pinned linux-firmware 9000-series TLV + paging parse.
  std::string err;
  for (const char *name : {"iwlwifi-9000-pu-b0-jf-b0-46.ucode", "iwlwifi-9260-th-b0-jf-b0-46.ucode"}) {
  const auto fw_path = fw_dir / name;
  std::cout << "     " << name << '\n';
  IwmFwImage fw;
  err.clear();
  const bool loaded = iwm_load_firmware_file(fw_path.string(), fw, err);
  check(loaded, "load pinned firmware");
  if (!loaded) {
    std::cout << "     detail: " << err << '\n';
  } else {
    check(fw.api_ver == 46u, "firmware API version is 46");
    check(fw.version_str.find("core43") != std::string::npos,
          "firmware version string identifies core43 build");
    check(fw.init.size() >= 4 && fw.regular.size() >= 6,
          "INIT and REGULAR firmware section tables are populated");
    check(fw.phy_config != 0u, "TLV PHY SKU configuration is non-zero");

    bool has_cpu_sep = false;
    bool has_paging_sep = false;
    size_t paging_img_len = 0;
    for (size_t i = 0; i < fw.regular.size(); ++i) {
      if (fw.regular[i].devoff == IWM_CPU1_CPU2_SEPARATOR_SECTION) {
        has_cpu_sep = true;
      }
      if (fw.regular[i].devoff == IWM_PAGING_SEPARATOR_SECTION && i + 2 < fw.regular.size()) {
        has_paging_sep = true;
        paging_img_len = fw.regular[i + 2].len;
      }
    }
    check(has_cpu_sep, "REGULAR image contains CPU1/CPU2 separator section");
    check(has_paging_sep && paging_img_len >= 4096u && fw.paging_mem_size >= paging_img_len,
          "REGULAR image contains CSS + paging image with valid paging_mem_size");
    check(fw.has_capa(IWM_UCODE_TLV_CAPA_DQA_SUPPORT),
          "firmware advertises DQA_SUPPORT capability");
    check(fw.has_capa(IWM_UCODE_TLV_CAPA_MULTI_QUEUE_RX_SUPPORT),
          "firmware advertises MULTI_QUEUE_RX_SUPPORT capability (bit 68)");
    check(fw.has_capa(IWM_UCODE_TLV_CAPA_CT_KILL_BY_FW),
          "firmware advertises CT_KILL_BY_FW (bit 74)");
    check(fw.has_capa(IWM_UCODE_TLV_CAPA_DYNAMIC_QUOTA),
          "firmware advertises DYNAMIC_QUOTA (bit 44) for multi-binding concurrency");
  }
  }
  check(IWM_NUM_PHY_CTX >= 2u && IWM_MAX_BINDINGS >= 2u && sizeof(iwm_time_quota_cmd) == 64u,
        "multi-PHY/binding quota constants and TIME_QUOTA_CMD match 64-byte ABI");
  check(iwm_is_discrete(0x2526) && iwm_is_discrete(0x24FD) && !iwm_is_discrete(0xA370),
        "8265 and 9260 are discrete cards while the 9560 is CNVi");

  // Pinned 8265 firmware is API 36 and must be parsed separately from API 46.
  {
    const auto fw_path = fw_8265;
    std::cout << "     " << fw_path.filename().string() << '\n';
    IwmFwImage fw;
    err.clear();
    const bool loaded = iwm_load_firmware_file(fw_path.string(), fw, err);
    check(loaded, "load pinned 8265 firmware");
    if (!loaded) {
      std::cout << "     detail: " << err << '\n';
    } else {
      check(fw.api_ver == 36u, "8265 firmware API version is 36");
      check(fw.version_str.find("core33") != std::string::npos,
            "8265 firmware version string identifies core33 build");
      check(!fw.init.empty() && !fw.regular.empty() && fw.phy_config != 0u,
            "8265 INIT/REGULAR sections and PHY SKU are populated");
    }
  }

  // 3. Reject missing, bad-magic, and truncated firmware files.
  IwmFwImage bad_fw;
  err.clear();
  check(!iwm_load_firmware_file((fw_dir / "does-not-exist.ucode").string(), bad_fw, err) &&
            !err.empty(),
        "missing firmware file is rejected with error message");

  const auto tmp_bad = std::filesystem::temp_directory_path() / "iwm_selftest_bad.ucode";
  {
    std::ofstream out(tmp_bad, std::ios::binary | std::ios::trunc);
    std::array<uint8_t, 96> bogus{};
    bogus[4] = 'B';
    bogus[5] = 'A';
    bogus[6] = 'D';
    bogus[7] = '!';
    out.write(reinterpret_cast<const char *>(bogus.data()), static_cast<std::streamsize>(bogus.size()));
  }
  err.clear();
  check(!iwm_load_firmware_file(tmp_bad.string(), bad_fw, err) && !err.empty(),
        "corrupt magic header is rejected");

  {
    std::ofstream out(tmp_bad, std::ios::binary | std::ios::trunc);
    std::array<uint8_t, 92> trunc{};
    trunc[4] = 'I';
    trunc[5] = 'W';
    trunc[6] = 'L';
    trunc[7] = '\n';
    // TLV at offset 80: type=19, len=999999 (exceeds file size).
    const uint32_t t = 19u;
    const uint32_t l = 999999u;
    std::memcpy(trunc.data() + 80, &t, 4);
    std::memcpy(trunc.data() + 84, &l, 4);
    out.write(reinterpret_cast<const char *>(trunc.data()), static_cast<std::streamsize>(trunc.size()));
  }
  err.clear();
  check(!iwm_load_firmware_file(tmp_bad.string(), bad_fw, err) && !err.empty(),
        "truncated TLV payload is rejected");

  std::error_code ec;
  std::filesystem::remove(tmp_bad, ec);

  // Verify RX Block Ack (ADDBA) wire constants & BAID status extraction
  check(sizeof(iwm_rm_sta_cmd) == 4 && sizeof(iwm_frame_release) == 4 && sizeof(iwm_bar_frame_release) == 8,
        "RX Block Ack wire struct sizes match Intel 9000 firmware ABI");
  check(IWM_STA_MODIFY_ADD_BA_TID == (1u << 3) && IWM_STA_MODIFY_REMOVE_BA_TID == (1u << 4),
        "ADD_STA BA modify mask bits match hal_iwm");
  {
    const uint32_t ba_status = IWM_ADD_STA_SUCCESS | IWM_ADD_STA_BAID_VALID_MASK | (5u << IWM_ADD_STA_BAID_SHIFT);
    check((ba_status & IWM_ADD_STA_STATUS_MASK) == IWM_ADD_STA_SUCCESS &&
              (ba_status & IWM_ADD_STA_BAID_VALID_MASK) != 0 &&
              ((ba_status & IWM_ADD_STA_BAID_MASK) >> IWM_ADD_STA_BAID_SHIFT) == 5u,
          "ADD_STA response BAID extraction decodes valid BAID");
  }

  // Verify TX A-MPDU (LQ_CMD, BA_NOTIF, TXPATH_FLUSH, VHT80 2SS MCS 9) ABI
  check(sizeof(iwm_lq_cmd) == 88 && sizeof(iwm_ba_notif) == 28 && sizeof(iwm_tx_path_flush_cmd_v1) == 8,
        "TX A-MPDU wire struct sizes match Intel 9000 firmware ABI");
  {
    const uint32_t vht80_mcs9_2ss = 9u | (1u << IWM_RATE_VHT_MCS_NSS_POS) | IWM_RATE_MCS_VHT_MSK |
                                    IWM_RATE_MCS_LDPC_MSK | IWM_RATE_MCS_CHAN_WIDTH_80 |
                                    IWM_RATE_MCS_SGI_MSK | IWM_RATE_MCS_ANT_AB_MSK;
    check(vht80_mcs9_2ss == 0x0C00F019u,
          "VHT80 2SS MCS 9 SGI+LDPC rate_n_flags equals 0x0C00F019 (866.7 Mbps)");
  }

  return failures;
}

} // namespace

int main(int argc, char **argv) {
  std::filesystem::path fw_dir = "third_party/linux-firmware-iwm9000";
  std::filesystem::path fw_8265 = "third_party/linux-firmware-iwm8000/iwlwifi-8265-36.ucode";
  for (int i = 1; i < argc; ++i) {
    const std::string arg = argv[i];
    if (arg == "--fw-dir" && i + 1 < argc) {
      fw_dir = argv[++i];
    } else if (arg == "--fw-8265" && i + 1 < argc) {
      fw_8265 = argv[++i];
    } else {
      std::cerr << "usage: iwm_selftest [--fw-dir <dir>] [--fw-8265 <file>]\n";
      return 2;
    }
  }
  const int failures = run_selftest(fw_dir, fw_8265);
  if (failures != 0) {
    std::cerr << "iwm_selftest: " << failures << " failure(s)\n";
    return 1;
  }
  std::cout << "iwm_selftest: all checks passed\n";
  return 0;
}
