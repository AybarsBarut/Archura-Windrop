// SPDX-License-Identifier: BSD-3-Clause OR GPL-2.0-only
// Offline RTL8922AE firmware, DMA, monitor RX, and PHY table self-test.
#include "../src/rtw8922a.h"
#include "../src/rtw89_awdl_ba.h"
#include "../src/rtw89_elm.h"
#include "../src/rtw89_fw.h"
#include "../src/rtw89_loopback_frame.h"
#include "../src/rtw89_mac_phy.h"
#include "../src/rtw89_phy_stage.h"
#include "../src/rtw89_probe_frame.h"
#include "../src/rtw89_radiotap.h"
#include "../src/rtw89_rfk.h"
#include "../src/rtw89_txrx.h"
#include "rx_ba_reorder.h"

#include <algorithm>
#include <array>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <sstream>
#include <string>
#include <vector>

namespace {

int run_hardware_packing_selftest(const std::filesystem::path &directory) {
  int failures = 0;
  const auto check = [&failures](bool condition, const char *message) {
    if (!condition) {
      std::cout << "FAIL " << message << '\n';
      ++failures;
    } else {
      std::cout << "ok   " << message << '\n';
    }
  };

  check(rtw89::firmware_halt_reason(0x10002010u) == "RXI300 / HCI address hole" &&
            rtw89::firmware_halt_reason(0x10002000u) == "RXI300" &&
            rtw89::firmware_halt_reason(0x20002010u) == "WCPU CPU exception" &&
            rtw89::firmware_halt_reason(0x30002010u) == "WCPU assertion",
        "BE halt decoding separates RXI300/HCI bus faults from WCPU exceptions and assertions");
  check(rtw89_regs::R_BE_PWR_MACID_PATH_BASE == 0xe500u &&
            rtw89_regs::R_BE_PWR_MACID_LMT_BASE == 0xed00u,
        "RTL8922A MACID 0 diagnostics use the non-V1 BB wrapper addresses");

  // 1. RegProxy close-ops safety checks.
  const auto close_ops = build_close_ops();
  check(close_ops.size() == 3, "close_ops has 3 HAXI shutdown ops");
  check(close_ops[0].offset == rtw89_regs::R_BE_HAXI_INIT_CFG1 &&
            close_ops[0].kind == REGPROXY_SET_BITS &&
            close_ops[0].value == rtw89_regs::B_BE_STOP_AXI_MST,
        "close_ops[0] stops AXI master");
  check(close_ops[1].offset == rtw89_regs::R_BE_HAXI_DMA_STOP1 &&
            close_ops[1].kind == REGPROXY_SET_BITS &&
            close_ops[1].value == rtw89_regs::B_BE_TX_STOP1_MASK,
        "close_ops[1] stops all TX DMA channels");
  check(close_ops[2].offset == rtw89_regs::R_BE_HAXI_INIT_CFG1 &&
            close_ops[2].kind == REGPROXY_CLEAR_BITS &&
            close_ops[2].value == (rtw89_regs::B_BE_TXDMA_EN | rtw89_regs::B_BE_RXDMA_EN),
        "close_ops[2] disables TX/RX DMA");

  // 2. TXBD / RXBD / FwTxd packing.
  const TxBd txbd = pack_txbd(128, 0x12345678ULL);
  check(txbd.length == 128 && txbd.dma == 0x12345678u &&
            (txbd.opt & rtw89_regs::RTW89_PCI_TXBD_OPT_LS) != 0,
        "pack_txbd sets length, dma, and LS");
  std::array<uint8_t, sizeof(TxBd)> txbd_bytes{};
  std::memcpy(txbd_bytes.data(), &txbd, txbd_bytes.size());
  check(txbd_bytes == std::array<uint8_t, sizeof(TxBd)>{0x80, 0x00, 0x00, 0x40,
                                                        0x78, 0x56, 0x34, 0x12},
        "pack_txbd emits the RTL8922AE little-endian TXBD bytes");
  const RxBd rxbd = pack_rxbd(4096, 0x87654321ULL);
  check(rxbd.buf_size == 4096 && rxbd.dma == 0x87654321u, "pack_rxbd sets buf_size and dma");
  const RxBd high_rxbd = pack_rxbd(4096, 0x123456789ULL);
  check(high_rxbd.dma == 0x23456789u &&
            high_rxbd.opt == ((0x123456789ULL >> 26) & rtw89_regs::RTW89_PCI_RXBD_OPT_DMA_HI),
        "pack_rxbd preserves the BE high DMA address field");
  const FwTxd fw_txd = pack_fw_txd(320, true);
  check((fw_txd.words[0] & rtw89_regs::BE_RXD_RPKT_LEN_MASK) == 320u &&
            ((fw_txd.words[0] >> 24) & 0x3fu) == 14u,
        "pack_fw_txd sets FWDL length and type 14");

  // 3. BE TX/RX descriptors (rtw89_txrx.h).
  std::array<uint8_t, sizeof(rtw89::RxDescLongV2) + sizeof(rtw89::RxDescPhyRptV2)> rx_raw{};
  rtw89::RxDescShortV2 rx_s{};
  rx_s.dword0 = (256u) | (1u << 14) | (1u << 22) | (0u << 24) | rtw89::kBeRxdLongRxd;
  rx_s.dword2 = (3u) | (1u << 10) | (42u << 16);
  rx_s.dword3 = rtw89::kBeRxdA1Match | rtw89::kBeRxdAmpdu;
  rx_s.dword4 = (0x12u) | (2u << 12) | (0x188u << 20);
  rx_s.dword5 = 0xdeadbeefu;
  std::memcpy(rx_raw.data(), &rx_s, sizeof(rx_s));
  rtw89::RxDescPhyRptV2 rpt{};
  rpt.dword0 = 0x1a5u;
  std::memcpy(rx_raw.data() + sizeof(rtw89::RxDescLongV2), &rpt, sizeof(rpt));
  const auto rxi = rtw89::query_rxdesc_v2(rx_raw.data(), 0);
  check(rxi.pkt_size == 256 && rxi.shift == 1 && rxi.long_rxdesc &&
            rxi.rxd_len == sizeof(rtw89::RxDescLongV2) && rxi.offset == 10 &&
            rxi.rssi == 0x1a5u && rxi.seq == 42 && rxi.bw == 2 &&
            rxi.data_rate == 0x188u && rxi.addr1_match && rxi.ampdu &&
            rxi.free_run_cnt == 0xdeadbeefu,
        "query_rxdesc_v2 decodes long BE RXD + PHY rpt");

  std::array<uint8_t, sizeof(rtw89::TxWdBodyV2) + sizeof(rtw89::TxWdInfoV2)> tx_raw{};
  rtw89::TxDescInfo txi{};
  txi.pkt_size = 180;
  txi.wp_offset = 4;
  txi.ch_dma = static_cast<uint8_t>(rtw89::TxChannel::Ch8MgmtB0);
  txi.qsel = static_cast<uint8_t>(rtw89::TxQsel::B0Mgmt);
  txi.en_wd_info = true;
  txi.use_rate = true;
  txi.data_rate = 0x04;
  txi.is_bmc = true;
  txi.addr_info_nr = 1;
  rtw89::fill_txdesc_v2(txi, tx_raw.data());
  rtw89::TxWdBodyV2 body{};
  std::memcpy(&body, tx_raw.data(), sizeof(body));
  check((body.dword0 & (1u << 22)) != 0 && ((body.dword0 >> 16) & 0xfu) == 8u &&
            (body.dword2 & 0x3fffu) == 180u && (body.dword7 & (1u << 31)) != 0,
        "fill_txdesc_v2 encodes BE TXWD body and info");

  std::array<rtw89::PciTxAddrInfoV1, rtw89::kTxAddrInfoNrV1Max> addrs{};
  uint8_t addr_nr = 0;
  const uint32_t addr_bytes = rtw89::fill_txaddr_info_v1(addrs.data(), 3000, 0x20001000ULL, addr_nr);
  check(addr_nr == 2 && addr_bytes == 12 &&
            (addrs[0].length_opt & 0x07ffu) == rtw89::kPciAddrLenV1Max &&
            (addrs[0].length_opt & (1u << 15)) == 0 &&
            (addrs[1].length_opt & 0x07ffu) == (3000 - rtw89::kPciAddrLenV1Max) &&
            (addrs[1].length_opt & (1u << 15)) != 0,
        "fill_txaddr_info_v1 splits multi-segment DMA");

  // 4. Real rtw8922a_fw-4.bin dynamic header trim + BBMCU0 suit parse.
  rtw89::FirmwareImage fw4;
  std::string detail;
  const auto err4 = rtw89::load_firmware(directory / "rtw8922a_fw-4.bin", 1, fw4, &detail);
  check(err4 == rtw89::FirmwareError::None, "load rtw8922a_fw-4.bin for CV 1");
  if (err4 == rtw89::FirmwareError::None) {
    check(fw4.dynamic_header && fw4.dynamic_header_length == 80 && fw4.header_length == 192,
          "rtw8922a_fw-4.bin reports dynamic header length 80");
    std::vector<uint8_t> h2c_hdr;
    const auto h2c_err = rtw89::build_fwdl_h2c_header(fw4, 0, h2c_hdr, &detail);
    // 192 - 80 = 112, minus 1 ignored duplicate security section (16 bytes) = 96 + 8 H2C hdr = 104.
    check(h2c_err == rtw89::FirmwareError::None && h2c_hdr.size() == 104 &&
              h2c_hdr[8 + 25] == 3,
          "build_fwdl_h2c_header trims dynamic header and drops duplicate security section");
    rtw89::FirmwareImage bb0;
    const auto bb_err = rtw89::parse_bbmcu0(fw4, bb0, &detail);
    check(bb_err == rtw89::FirmwareError::None && bb0.selected_cv == 1 &&
              bb0.sections.size() == 3 && !bb0.chunks.empty(),
          "parse_bbmcu0 extracts CV1 BBMCU0 sections and chunks");

    using rtw89::ElmId;
    rtw89::ElmImage tables;
    check(rtw89::parse_elm(fw4, {1, 1, 0}, tables, &detail) == rtw89::ElmError::None,
          "fw-4 PHY ELM tables select CV 1/RFE 1");
    struct ExpectedTable {
      ElmId id;
      size_t records;
      size_t selected;
      size_t headline;
    };
    constexpr std::array expected{
      ExpectedTable{ElmId::BbReg, 880, 198, 8},
      ExpectedTable{ElmId::BbGain, 804, 804, 0},
      ExpectedTable{ElmId::RadioA, 3836, 1096, 8},
      ExpectedTable{ElmId::RadioB, 3868, 1094, 8},
      ExpectedTable{ElmId::RfNctl, 1202, 1202, 0},
    };
    for (const auto& item : expected) {
      const auto* table = tables.selected_element(item.id);
      const std::string label = "fw-4 ELM " + std::to_string(static_cast<unsigned>(item.id)) +
                                " payload size, raw/selected count and headline";
      check(table && table->metadata.payload_size == item.records * 8 &&
                table->raw_entries.size() == item.records && table->selected_entries.size() == item.selected &&
                table->metadata.headline_size == item.headline &&
                (!item.headline || table->metadata.headline_target == 0x10001u),
            label.c_str());
    }
    const auto* slot0 = tables.selected_radio(0);
    const auto* slot1 = tables.selected_radio(1);
    check(slot0 && slot1 && slot0->metadata.id == 5 && slot0->metadata.rf_path == 1 &&
              slot1->metadata.id == 4 && slot1->metadata.rf_path == 0,
          "fw-4 radio header index controls load order and ELM ID controls RF path");
    rtw89::BeBbGain gain;
    const auto* gain_table = tables.selected_element(ElmId::BbGain);
    check(gain_table && rtw89::decode_bb_gain_be(gain_table->selected_entries, gain, detail) &&
              gain.lna_gain[0][0][0][0] == -72 && gain.lna_gain[0][0][0][1] == -50 &&
              gain.lna_gain[0][0][0][2] == -23,
          "fw-4 BB_GAIN reconstructs signed 2.4 GHz path A LNA values");
    check(rtw89::parse_elm(fw4, {3, 1, 0}, tables, &detail) == rtw89::ElmError::None &&
              tables.selected_element(ElmId::BbReg) &&
              tables.selected_element(ElmId::BbReg)->metadata.headline_target == 0x30002u,
          "fw-4 BB_REG falls back to the highest CV for the matching RFE");
    check(rtw89::parse_elm(fw4, {0, 1, 0}, tables, &detail) == rtw89::ElmError::InvalidHeadline,
          "fw-4 rejects unmatched RFE because it has no wildcard headline");
    if (const auto* table = tables.selected_radio(1)) {
      const auto& radio = fw4.elements[table->metadata.element_index];
      fw4.bytes[radio.offset + 24] = 2;
      check(rtw89::parse_elm(fw4, {1, 1, 0}, tables, &detail) == rtw89::ElmError::InvalidRadioIndex,
            "ELM parser rejects an out-of-range private radio index");
    }

    // fw-4's RFK PRE_NOTIFY V2 path uses no MMIO. Capture the commands in
    // memory to check the firmware ABI and the RFK C2H response predicate.
    struct CommandShape { uint8_t cls, function; size_t length; bool response; };
    constexpr std::array expected_rfk{
        CommandShape{0xb, 8, 84, true}, CommandShape{0xa, 0xf, 36, false},
        CommandShape{0xb, 5, 3, true}, CommandShape{0xb, 6, 9, true},
    };
    size_t commands = 0;
    Rtw89Proxy unopened;
    const auto verify_rfk = [&](const rtw89::H2cCommand& cmd, std::string&) {
      if (commands >= expected_rfk.size()) return false;
      const auto shape = expected_rfk[commands++];
      if (cmd.category != 2 || cmd.cls != shape.cls || cmd.function != shape.function ||
          cmd.payload.size() != shape.length || bool(cmd.response) != shape.response ||
          cmd.receive_ack || cmd.done_ack)
        return false;
      if (shape.function == 8 && cmd.payload[48] != 1) return false;
      if (shape.function == 0xf && cmd.payload[32] != 1) return false;
      if (shape.function == 6 && (cmd.payload[0] != 9 || cmd.payload[6] != 1 || cmd.payload[8] != 0))
        return false;
      if (!shape.response) return true;
      std::array<uint8_t, 10> report{0x25, 0, 0, 0, 10, 0, 0, 0, 1, 0};
      if (cmd.response(report)) return false; // Wrong C2H category.
      report[0] = 0x26;
      if (cmd.response(report) != 0) return false;
      report[8] = 2;
      return cmd.response(report) == 2;
    };
    constexpr auto default_channel = *rtw89::make_channel(rtw89::Band::Ghz2, 1, 1, 20);
    check(rtw89::calibrate_initial(unopened, fw4, 1, default_channel, verify_rfk, detail) &&
              commands == expected_rfk.size() && !unopened.failed(),
          "fw-4 late RFK sends PRE_NOTIFY V2, MCC V0, DACK and RXDCK with state matching");
  }

  using rtw89::Band;
  const auto ch6 = rtw89::make_channel(Band::Ghz2, 6, 0, 20);
  const auto ch44 = rtw89::make_channel(Band::Ghz5, 44, 0, 80);
  const auto ch149 = rtw89::make_channel(Band::Ghz5, 149, 155, 80);
  check(ch6 && ch6->center == 6 && ch6->primary_freq_mhz == 2437 &&
            ch6->center_freq_mhz == 2437 && ch6->bw == 0 && ch6->primary_subband_index == 0,
        "channel 6/20 centers at 2437 MHz");
  check(ch44 && ch44->center == 42 && ch44->primary_freq_mhz == 5220 &&
            ch44->center_freq_mhz == 5210 && ch44->bw == 2 && ch44->primary_subband_index == 2,
        "channel 44/80 selects center 42 and BE primary subband 2");
  check(ch149 && ch149->center == 155 && ch149->primary_freq_mhz == 5745 &&
            ch149->center_freq_mhz == 5775 && ch149->bw == 2 && ch149->primary_subband_index == 0,
        "channel 149/80 selects center 155 and BE primary subband 0");
  check(!rtw89::make_channel(Band::Ghz2, 6, 0, 40) &&
            !rtw89::make_channel(Band::Ghz5, 44, 46, 80) &&
            !rtw89::make_channel(Band::Ghz5, 45, 0, 20),
        "channel validation rejects invalid band/width, center, and primary");

  if (err4 == rtw89::FirmwareError::None && ch6 && ch44 && ch149) {
    check(rtw89::tx_subband(*ch6) == 0x10000 && rtw89::tx_subband(*ch44) == 0x40012 &&
              rtw89::tx_subband(*ch149) == 0x10000 &&
              rtw89::channel_rf18(*ch6) == 6 && rtw89::channel_rf18(*ch44) == 0x1092a &&
              rtw89::channel_rf18(*ch149) == 0x1099b,
          "BE TX subband bitmap and RF18 words for the three AWDL channels");
    std::array<uint8_t, 0x240> rf_efuse{};
    rf_efuse[0x10] = 0xa1;
    rf_efuse[0x3a] = 0xb2;
    rf_efuse[0x2c] = 0xf6; // -10 and -2 on either side of center 155.
    rf_efuse[0x2d] = 0xfe;
    rf_efuse[0x56] = 12;
    rf_efuse[0x57] = 4;
    rf_efuse[0xd0] = rf_efuse[0xd1] = 0xff;
    constexpr std::array<uint8_t, 7> functions{8, 0xf, 4, 1, 0, 3, 6};
    size_t next_rfk = 0;
    Rtw89Proxy offline;
    const auto verify_channel_rfk = [&](const rtw89::H2cCommand& cmd, std::string&) {
      if (next_rfk >= functions.size() || cmd.category != 2 ||
          cmd.function != functions[next_rfk++] || cmd.receive_ack || cmd.done_ack ||
          cmd.cls != (cmd.function == 0xf ? 0xa : 0xb) ||
          bool(cmd.response) != (cmd.function != 0xf)) return false;
      const auto p = cmd.payload;
      switch (cmd.function) {
      case 8:
        return p.size() == 84 && rtw89::read_le32(p.data()) == 155 &&
            rtw89::read_le32(p.data() + 12) == 155 &&
            rtw89::read_le32(p.data() + 24) == 1 &&
            rtw89::read_le32(p.data() + 76) == 2;
      case 0xf:
        return p.size() == 36 && rtw89::read_le32(p.data() + 0) == 0x1099b &&
            rtw89::read_le32(p.data() + 4) == 0x1099b &&
            rtw89::read_le32(p.data() + 24) == 0x1099b &&
            rtw89::read_le32(p.data() + 28) == 0x1099b &&
            rtw89::read_le32(p.data() + 32) == 1;
      case 4: return std::ranges::equal(p, std::array<uint8_t, 8>{8, 2, 0, 3, 1, 2, 155, 1});
      case 1: return std::ranges::equal(p, std::array<uint8_t, 8>{8, 0, 0, 3, 1, 2, 155, 1});
      case 3: return std::ranges::equal(p, std::array<uint8_t, 8>{8, 0, 1, 3, 1, 2, 155, 0});
      case 6: return std::ranges::equal(p, std::array<uint8_t, 9>{9, 0, 0, 3, 1, 2, 155, 0, 1});
      case 0:
        return p.size() == 300 && p[0] == 44 && p[1] == 1 && p[3] == 155 && p[4] == 2 &&
            p[5] == 1 && p[6] == 1 && p[7] == 1 && p[8] == 0 && p[10] == 0xa1 &&
            p[11] == 0xb2 && p[16] == 0 && p[18] == 0xfa && p[19] == 8 &&
            p[26] == 0xfa && p[27] == 8 && p[40] == 0x38 && p[41] == 0x38 &&
            std::ranges::all_of(p.subspan(42, 256), [](uint8_t v) { return v == 0; }) &&
            p[298] == 0 && p[299] == 1;
      default: return false;
      }
    };
    check(rtw89::run_channel_rfk_commands(offline, fw4, 1, 1, 26931, rf_efuse, *ch149,
                                          verify_channel_rfk, detail) &&
              next_rfk == functions.size() && !offline.failed(),
          "channel 149 RFK offloads both TX paths with the correct TSSI eFuse groups");

    size_t failed_at = 0;
    const auto reject_txgapk = [&](const rtw89::H2cCommand& cmd, std::string& error) {
      ++failed_at;
      if (cmd.cls != 0xb || cmd.function != 4) return true;
      error = "firmware rejected calibration";
      return false;
    };
    std::string rfk_error;
    check(!rtw89::run_channel_rfk_commands(offline, fw4, 1, 1, 26931, rf_efuse, *ch149,
                                           reject_txgapk, rfk_error) &&
              failed_at == 3 && rfk_error.find("TXGAPK") != std::string::npos,
          "failed TXGAPK prevents subsequent channel calibrations");

    using rtw89::mac::RegulatoryDomain;
    using rtw89::mac::regulatory_domain_for_country;
    check(regulatory_domain_for_country("US") == RegulatoryDomain::Fcc &&
              regulatory_domain_for_country("ca") == RegulatoryDomain::Ic &&
              regulatory_domain_for_country("GB") == RegulatoryDomain::Etsi &&
              regulatory_domain_for_country("DE") == RegulatoryDomain::Etsi &&
              regulatory_domain_for_country("FR") == RegulatoryDomain::Etsi &&
              regulatory_domain_for_country("EU") == RegulatoryDomain::Etsi &&
              regulatory_domain_for_country("CN") == RegulatoryDomain::Cn &&
              regulatory_domain_for_country("JP") == RegulatoryDomain::Mkk &&
              regulatory_domain_for_country("WW") == RegulatoryDomain::Worldwide &&
              regulatory_domain_for_country("ZZ") == RegulatoryDomain::Worldwide &&
              regulatory_domain_for_country("") == RegulatoryDomain::Worldwide,
          "country mapping selects FCC, IC, ETSI, CN, MKK and WW with case-insensitive codes");
    check(rtw89::mac::valid_country_code("ca") && !rtw89::mac::valid_country_code("CAN") &&
              !rtw89::mac::valid_country_code("C1"),
          "country option rejects malformed codes");

    struct PowerSample {
      rtw89::Channel channel;
      uint32_t legacy_byrate_word;
      uint32_t ofdm_limit;
      uint32_t ru26_word;
    };
    // Firmware ELMs 9, 10/11 and 13/14, converted from RF to MAC power units.
    const std::array samples{
        PowerSample{*ch6, 0x2a2a2a2au, 29, 15u},
        PowerSample{*ch44, 0x28282828u, 25, 0x08080808u},
        PowerSample{*ch149, 0x28282828u, 14, 0x0c0c0c0cu}};
    for (const auto& sample : samples) {
      rtw89::mac::TxPowerBeConfig tx_power;
      const bool built = rtw89::mac::build_tx_power_be(fw4, 26931, 1, sample.channel, tx_power, detail);
      const auto name = "fw-4 BE worldwide TX power words match for channel " +
                        std::to_string(sample.channel.primary);
      check(built && tx_power.selected_byrate_rfe == 0 && tx_power.selected_limit_rfe == 0 &&
                tx_power.selected_ru_limit_rfe == 0 &&
                tx_power.by_rate[1] == sample.legacy_byrate_word &&
                (tx_power.limit[1] & 0xffu) == sample.ofdm_limit &&
                tx_power.ru_limit[0] == sample.ru26_word,
            name.c_str());
      if (!built) std::cout << "     " << detail << '\n';
    }

    struct RegionalPowerSample {
      const rtw89::Channel& channel;
      std::string_view country;
      uint32_t ofdm_limit;
      uint32_t ru26_word;
      bool ofdm_triangular;
    };
    const std::array regional_samples{
        RegionalPowerSample{*ch6, "CA", 42, 0x29u, true},
        RegionalPowerSample{*ch44, "CA", 31, 0x10111110u, true},
        RegionalPowerSample{*ch149, "CA", 41, 0x29292929u, true},
        RegionalPowerSample{*ch6, "US", 42, 0x29u, true},
        RegionalPowerSample{*ch44, "US", 41, 0x1b1b1b14u, true},
        RegionalPowerSample{*ch149, "US", 41, 0x29292929u, true},
        RegionalPowerSample{*ch149, "EU", 14, 0x0e0e0e0eu, false},
        RegionalPowerSample{*ch149, "CN", 34, 0x1b1b1b1bu, false},
        RegionalPowerSample{*ch149, "JP", 63, 0x3f3f3f3fu, false}};
    for (const auto& sample : regional_samples) {
      rtw89::mac::TxPowerBeConfig power;
      const auto regd = regulatory_domain_for_country(sample.country);
      const bool built = rtw89::mac::build_tx_power_be(fw4, 26931, 1, sample.channel, power, detail, regd);
      const auto name = "fw-4 BE regulatory OFDM/RU limits and shaping match for " +
                        std::string(sample.country) + " channel " + std::to_string(sample.channel.primary);
      check(built && power.active_regd == regd && (power.limit[1] & 0xffu) == sample.ofdm_limit &&
                power.ru_limit[0] == sample.ru26_word && power.ofdm_triangular == sample.ofdm_triangular,
            name.c_str());
      if (!built) std::cout << "     " << detail << '\n';
    }

    auto sparse_limits = fw4;
    bool removed_ic_ofdm = false;
    for (const auto& element : sparse_limits.elements) {
      if (element.id != 11 || sparse_limits.bytes[element.offset + 26] != 0) continue;
      constexpr std::array<uint8_t, 6> ic_ch149_ofdm{0, 0, 1, 0, 5, 38};
      const size_t size = sparse_limits.bytes[element.offset + 27];
      if (size < 7) continue;
      auto entries = std::span(sparse_limits.bytes).subspan(element.payload_offset, element.size);
      for (size_t pos = 0; pos + size <= entries.size(); pos += size) {
        if (!std::ranges::equal(entries.subspan(pos, ic_ch149_ofdm.size()), ic_ch149_ofdm)) continue;
        entries[pos + 4] = 0xff;
        removed_ic_ofdm = true;
      }
    }
    rtw89::mac::TxPowerBeConfig world, fallback;
    check(removed_ic_ofdm &&
              rtw89::mac::build_tx_power_be(fw4, 26931, 1, *ch149, world, detail) &&
              rtw89::mac::build_tx_power_be(sparse_limits, 26931, 1, *ch149, fallback, detail,
                                             RegulatoryDomain::Ic) &&
              fallback.active_regd == RegulatoryDomain::Worldwide && fallback.limit == world.limit &&
              fallback.ru_limit == world.ru_limit && fallback.ofdm_triangular == world.ofdm_triangular,
          "missing Canadian primary OFDM row falls back to the complete worldwide power page");

    auto malformed_tx_power = fw4;
    const auto by_rate = std::ranges::find(malformed_tx_power.elements, 9u, &rtw89::FirmwareElement::id);
    if (by_rate != malformed_tx_power.elements.end())
      malformed_tx_power.bytes[by_rate->offset + 27] = 0; // entry size
    rtw89::mac::TxPowerBeConfig rejected;
    check(by_rate != malformed_tx_power.elements.end() &&
              !rtw89::mac::build_tx_power_be(malformed_tx_power, 26931, 1, *ch6, rejected, detail),
          "BE TX power rejects a malformed firmware element");

    auto shaped = fw4;
    rtw89::FirmwareElement shape{};
    shape.id = 16; // RTW89_FW_ELEMENT_ID_TX_SHAPE_LMT
    shape.offset = static_cast<uint32_t>(shaped.bytes.size());
    shape.payload_offset = shape.offset + 32;
    constexpr std::array<uint8_t, 10> valid_shapes{
        0, 1, 0, 0, 0, // 2.4 GHz, OFDM, worldwide, no triangular shaping
        1, 1, 0, 2, 0, // 5 GHz, OFDM, worldwide, enable triangular shaping
    };
    shape.size = static_cast<uint32_t>(valid_shapes.size());
    shaped.bytes.resize(shape.payload_offset);
    shaped.bytes[shape.offset + 26] = 1; // RFE
    shaped.bytes[shape.offset + 27] = 5; // Entry length
    shaped.bytes[shape.offset + 28] = 2; // Entry count (LE32)
    shaped.bytes.insert(shaped.bytes.end(), valid_shapes.begin(), valid_shapes.end());
    shaped.elements.push_back(shape);
    rtw89::mac::TxPowerBeConfig power_2g, power_5g;
    check(rtw89::mac::build_tx_power_be(shaped, 26931, 1, *ch6, power_2g, detail) &&
              !power_2g.ofdm_triangular &&
              rtw89::mac::build_tx_power_be(shaped, 26931, 1, *ch149, power_5g, detail) &&
              power_5g.ofdm_triangular,
          "TX shape uses the firmware OFDM worldwide entry for the active band and RFE");
  }

  const auto standalone = rtw89::coex_grants(Band::Ghz2, 0, false);
  const auto shared = rtw89::coex_grants(Band::Ghz2, 0xc000000b, false);
  const auto shared_5g = rtw89::coex_grants(Band::Ghz5, 0x4001000b, false);
  const auto calibrating = rtw89::coex_grants(Band::Ghz2, 0xc000000b, true);
  check(standalone.gnt_sw_ctrl == 0x157ddfu && standalone.bt_plt == 0x111u &&
            shared.gnt_sw_ctrl == 0 && shared.bt_plt == 0x111u &&
            shared_5g.gnt_sw_ctrl == 0x017fffffu && shared_5g.bt_plt == 0x111u &&
            calibrating.gnt_sw_ctrl == standalone.gnt_sw_ctrl &&
            rtw89::coex_grants(Band::Ghz2, 0xffffffffu, false).gnt_sw_ctrl == shared.gnt_sw_ctrl,
        "RTL8922A v1 coexistence keeps BT granted on 5 GHz and hardware grants on shared 2.4 GHz");
  check(rtw89::coex_tx_group(1, 1, 0) == 0x5ff && rtw89::coex_tx_group(1, 1, 1) == 0x55f &&
            rtw89::coex_tx_group(2, 1, 1) == 0x5ff && rtw89::coex_tx_group(2, 0, 1) == 0x55f,
        "RFE 1 path B uses the shared BT TX LUT mask on cut B");
  rtw89::PhyCap cap{};
  cap.fill(0xff);
  check(!rtw89::pa_pad_bias(cap, 0) && !rtw89::pa_pad_bias(cap, 1),
        "unprogrammed PHYCAP leaves PA and PAD bias alone");
  cap[0] = 0;
  cap[7] = 0x12; cap[8] = 0x34;
  cap[0x34] = 0xab; cap[0x35] = 0xcd;
  check(rtw89::pa_pad_bias(cap, 0) == 0x3142u && rtw89::pa_pad_bias(cap, 1) == 0xcadbu &&
            !rtw89::pa_pad_bias(cap, 2),
        "programmed PHYCAP interleaves 2.4/5 GHz PA and PAD nibbles for RF paths A/B");

  std::array<uint8_t, 41> beacon{};
  beacon[0] = 0x80;
  beacon[10] = 2;
  beacon[16] = 2;
  beacon[37] = 3;
  beacon[38] = 'l';
  beacon[39] = 'a';
  beacon[40] = 'b';
  rtw89::RxDescInfo monitor_desc{};
  monitor_desc.pkt_size = static_cast<uint16_t>(beacon.size());
  monitor_desc.rssi = 200;
  monitor_desc.data_rate = 4;
  if (ch6) {
    const auto frame = rtw89::decode_wifi(beacon, monitor_desc, *ch6);
    check(frame && frame->type == rtw89::WifiFrameType::Management && frame->frame_control == 0x80 &&
              frame->bssid && (*frame->bssid)[0] == 2 && frame->ssid == "lab" &&
              frame->rssi_dbm == -60 && frame->channel == 6 && rtw89::format_rx_rate(frame->rate) == "6 Mb/s",
          "monitor decoder extracts beacon BSSID, SSID, RSSI and rate");
    beacon[37] = 4;
    const auto truncated_ie = rtw89::decode_wifi(beacon, monitor_desc, *ch6);
    check(truncated_ie && !truncated_ie->ssid &&
              !rtw89::decode_wifi(std::span(beacon).first(23), monitor_desc, *ch6),
          "monitor decoder bounds-checks frame headers and information elements");
  }

  // Stage B: TXWD body+info+WP+addr_info packing, RPP decoding, CAM/CMAC H2Cs, Radiotap.
  {
    constexpr rtw89::MacAddress probe_bssid{0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
    constexpr rtw89::MacAddress probe_source{0x0a, 0xbb, 0xcc, 0xdd, 0xee, 0xff};
    const auto probe_2g = rtw89::build_probe_request(
        probe_bssid, probe_source, "lab", rtw89::Band::Ghz2, 0x2abcu);
    check(probe_2g.size() == 45 && probe_2g[0] == 0x40 && probe_2g[1] == 0x00 &&
              std::ranges::equal(probe_bssid, std::span(probe_2g).subspan(4, 6)) &&
              std::ranges::equal(probe_source, std::span(probe_2g).subspan(10, 6)) &&
              std::ranges::equal(probe_bssid, std::span(probe_2g).subspan(16, 6)) &&
              probe_2g[22] == 0xc0 && probe_2g[23] == 0xab &&
              probe_2g[24] == 0 && probe_2g[25] == 3 &&
              std::ranges::equal(std::string_view("lab"),
                                 std::span(probe_2g).subspan(26, 3)) &&
              probe_2g[29] == 1 && probe_2g[30] == 8 && probe_2g[31] == 0x82 &&
              probe_2g[38] == 0x24 && probe_2g[39] == 50 && probe_2g[40] == 4 &&
              probe_2g[41] == 0x30 && probe_2g[44] == 0x6c,
          "probe builder emits directed 2.4 GHz request with SSID and extended rates");
    const auto probe_5g = rtw89::build_probe_request(
        probe_bssid, probe_source, {}, rtw89::Band::Ghz5, 0x1fffu);
    check(probe_5g.size() == 36 && probe_5g[22] == 0xf0 && probe_5g[23] == 0xff &&
              probe_5g[24] == 0 && probe_5g[25] == 0 && probe_5g[26] == 1 &&
              probe_5g[27] == 8 && probe_5g[28] == 0x0c && probe_5g[35] == 0x6c,
          "probe builder emits wildcard 5 GHz request with OFDM rates");
    check(rtw89::build_probe_request(probe_bssid, probe_source, std::string(33, 'x'),
                                     rtw89::Band::Ghz2, 0)
              .empty(),
          "probe builder rejects SSIDs longer than 32 bytes");

    const auto check_padding = [&](rtw89::Band band, std::string_view ssid,
                                   size_t target, size_t expected_ies) {
      const auto base = rtw89::build_probe_request(probe_bssid, probe_source, ssid, band, 0);
      const auto padded = rtw89::build_probe_request(probe_bssid, probe_source, ssid, band, 0, target);
      if (padded.size() != target || padded.size() < base.size() ||
          !std::ranges::equal(base, std::span(padded).first(base.size()))) return false;
      constexpr std::array<uint8_t, 3> oui{0x00, 0x17, 0xf2};
      size_t ies = 0, payload_offset = 0;
      for (size_t offset = base.size(); offset < padded.size(); ++ies) {
        if (padded.size() - offset < 5 || padded[offset] != 0xdd) return false;
        const size_t length = padded[offset + 1];
        if (length < oui.size() || length > padded.size() - offset - 2 ||
            !std::ranges::equal(oui, std::span(padded).subspan(offset + 2, oui.size()))) return false;
        const auto end = offset + 2 + length;
        for (offset += 5; offset < end; ++offset, ++payload_offset)
          if (padded[offset] != static_cast<uint8_t>(payload_offset)) return false;
      }
      return ies == expected_ies;
    };
    check(check_padding(rtw89::Band::Ghz5, {}, 302, 2) &&
              check_padding(rtw89::Band::Ghz5, "TELUS0804", 302, 1) &&
              check_padding(rtw89::Band::Ghz5, "TELUS0804", 500, 2),
          "302- and 500-byte Probe Requests preserve SSID and rates and use valid vendor IEs");
    check(check_padding(rtw89::Band::Ghz2, {}, 302, 2) &&
              check_padding(rtw89::Band::Ghz5, {}, 41, 1) &&
              check_padding(rtw89::Band::Ghz5, "TELUS0804", 1500, 6),
          "Probe Request padding handles short final remainders, minimal IE and 1500-byte limit");
    const auto pad_wildcard = [&](size_t target) {
      return rtw89::build_probe_request(probe_bssid, probe_source, {}, rtw89::Band::Ghz5, 0x1fffu, target);
    };
    check(pad_wildcard(35) == probe_5g && pad_wildcard(36) == probe_5g &&
              pad_wildcard(37).empty() && pad_wildcard(40).empty() && pad_wildcard(1501).empty(),
          "Probe Request padding preserves smaller targets and rejects impossible growth or oversize");

    constexpr rtw89::MacAddress broadcast{0xff, 0xff, 0xff, 0xff, 0xff, 0xff};
    for (const auto ssid : {std::string_view("lab"), std::string_view{}}) {
      const auto request = rtw89::build_probe_request(
          broadcast, probe_source, ssid, rtw89::Band::Ghz5, 0);
      check(request.size() == 36 + ssid.size() && request[0] == 0x40 &&
                std::ranges::equal(broadcast, std::span(request).subspan(4, 6)) &&
                std::ranges::equal(probe_source, std::span(request).subspan(10, 6)) &&
                std::ranges::equal(broadcast, std::span(request).subspan(16, 6)) &&
                request[24] == 0 && request[25] == ssid.size() &&
                std::ranges::equal(ssid, std::span(request).subspan(26, ssid.size())),
            ssid.empty() ? "broadcast Probe Request encodes a wildcard SSID"
                         : "broadcast Probe Request encodes the requested SSID");

      const auto info = rtw89::build_tx_mpdu_desc(request, rtw89::HwRateV1::Ofdm6, 0, true);
      std::array<uint8_t, 128> txwd{};
      std::array<uint8_t, 64> payload{};
      const auto bd = info ? pack_mpdu_dma(request, *info, 0, 0x1000u, 0x2000u, payload, txwd)
                           : std::nullopt;
      constexpr std::array<uint8_t, 8> wp{0, 0x80, 0, 0, 0, 0, 0, 0};
      check(bd && bd->length == 78 && info->is_bmc && info->no_ack &&
                info->ch_dma == static_cast<uint8_t>(rtw89::TxChannel::Ch8MgmtB0) &&
                rtw89::read_le32(txwd.data() + 24) == 0x1000u &&
                rtw89::read_le32(txwd.data() + 32) == 0x00410400u &&
                rtw89::read_le32(txwd.data() + 36) == 0x00040400u &&
                rtw89::read_le32(txwd.data() + 48) == 0u &&
                std::ranges::equal(wp, std::span(txwd).subspan(64, wp.size())),
            ssid.empty() ? "wildcard broadcast Probe Request uses the BE CH8 DMA format"
                         : "named broadcast Probe Request uses the BE CH8 DMA format");
    }

    const auto qos_null = rtw89::build_qos_null(probe_bssid, probe_source, 0x2abcu);
    const std::vector<uint8_t> expected_qos_null{
        0xc8, 0x01, 0, 0, 0x02, 0x11, 0x22, 0x33, 0x44, 0x55,
        0x0a, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x02, 0x11, 0x22, 0x33, 0x44, 0x55,
        0xc0, 0xab, 0, 0,
    };
    check(qos_null == expected_qos_null,
          "directed QoS Null preserves the spoofed transmitter and normal ACK policy");
    const auto qos_null_info = rtw89::build_tx_mpdu_desc(
        qos_null, rtw89::HwRateV1::Ofdm12, 0, false);
    check(qos_null_info && qos_null_info->pkt_size == 26 && qos_null_info->seq == 0xabc &&
              qos_null_info->ch_dma == static_cast<uint8_t>(rtw89::TxChannel::Ach0) &&
              qos_null_info->qsel == static_cast<uint8_t>(rtw89::TxQsel::Be0) &&
              qos_null_info->hdr_llc_len == 13 && qos_null_info->data_rate == rtw89::HwRateV1::Ofdm12 &&
              qos_null_info->data_bw == 0 && !qos_null_info->no_ack && !qos_null_info->is_bmc,
          "12 Mb/s QoS Null requests a unicast ACK through CH0 at 20 MHz");

    const auto probe_info = rtw89::build_tx_mpdu_desc(
        probe_2g, rtw89::HwRateV1::Ofdm6, 0, false);
    check(probe_info && probe_info->pkt_size == probe_2g.size() && probe_info->seq == 0xabc &&
              probe_info->ch_dma == static_cast<uint8_t>(rtw89::TxChannel::Ch8MgmtB0) &&
              probe_info->qsel == static_cast<uint8_t>(rtw89::TxQsel::B0Mgmt) &&
              probe_info->data_rate == rtw89::HwRateV1::Ofdm6 && probe_info->data_bw == 0 &&
              !probe_info->no_ack && !probe_info->is_bmc && probe_info->report &&
              probe_info->hdr_llc_len == 0 && probe_info->wp_offset == 0 &&
              probe_info->use_rate && probe_info->dis_data_fb && probe_info->sw_mld,
          "probe request maps to unicast CH8 management at legacy 6 Mbps BW20 with report");
    if (probe_info) {
      std::array<uint8_t, 64> probe_wd{};
      rtw89::fill_txdesc_v2(*probe_info, probe_wd.data());
      rtw89::TxWdBodyV2 probe_body{};
      rtw89::TxWdInfoV2 probe_info_words{};
      std::memcpy(&probe_body, probe_wd.data(), sizeof(probe_body));
      std::memcpy(&probe_info_words, probe_wd.data() + sizeof(probe_body),
                  sizeof(probe_info_words));
      check(((probe_body.dword0 >> 16) & 0xfu) == 8u &&
                ((probe_body.dword2 >> 17) & 0x3fu) == 0x12u &&
                probe_body.dword6 == 0 &&
                ((probe_body.dword7 >> 16) & 0xfffu) == rtw89::HwRateV1::Ofdm6 &&
                ((probe_body.dword7 >> 28) & 7u) == 0 && probe_info_words.dword2 == (1u << 30) &&
                (probe_info_words.dword1 & rtw89::kBeTxdInfo1NavUseHdr) == 0 &&
                probe_info_words.dword4 == 0,
            "unicast Probe Request TXWD requests ACK and report with both RTS bits clear");
    }

    if (ch6) {
      std::array<uint8_t, 45> response{};
      response[0] = 0x50;
      std::ranges::copy(probe_source, response.begin() + 4);
      std::ranges::copy(probe_bssid, response.begin() + 10);
      std::ranges::copy(probe_bssid, response.begin() + 16);
      response[37] = 3;
      std::ranges::copy(std::string_view("lab"), response.begin() + 38);
      auto response_desc = monitor_desc;
      response_desc.pkt_size = static_cast<uint16_t>(response.size());
      response_desc.addr1_match = true;
      const auto decoded = rtw89::decode_wifi(response, response_desc, *ch6, true);
      check(decoded && decoded->frame_control == 0x50 && decoded->receiver == probe_source &&
                decoded->source == probe_bssid && decoded->bssid == probe_bssid &&
                decoded->addr1_match && decoded->ssid == "lab" && decoded->rssi_dbm == -60 &&
                decoded->rate == rtw89::HwRateV1::Ofdm6,
            "monitor decoder retains directed Probe Response A1, CAM match and PHY metadata");
      response[37] = 6;
      const auto truncated_ssid = rtw89::decode_wifi(response, response_desc, *ch6, true);
      check(truncated_ssid && !truncated_ssid->ssid,
            "monitor decoder excludes appended FCS from the SSID information element");
    }

    std::array<uint8_t, 64> wd{};
    rtw89::TxDescInfo tx_info{};
    tx_info.pkt_size = 128;
    tx_info.seq = 42;
    tx_info.data_rate = rtw89::HwRateV1::Ofdm6;
    tx_info.data_retry_lowest_rate = rtw89::HwRateV1::Ofdm6;
    tx_info.ch_dma = static_cast<uint8_t>(rtw89::TxChannel::Ch8MgmtB0);
    tx_info.qsel = static_cast<uint8_t>(rtw89::TxQsel::B0Mgmt);
    tx_info.data_bw = 2;
    tx_info.wd_page = true;
    tx_info.en_wd_info = true;
    tx_info.sw_mld = true;
    tx_info.use_rate = true;
    tx_info.dis_data_fb = true;
    tx_info.is_bmc = true;
    tx_info.no_ack = true;
    tx_info.report = true;
    tx_info.addr_info_nr = 1;
    rtw89::fill_txdesc_v2(tx_info, wd.data());
    rtw89::TxWdBodyV2 wd_body{};
    rtw89::TxWdInfoV2 wd_info{};
    std::memcpy(&wd_body, wd.data(), sizeof(wd_body));
    std::memcpy(&wd_info, wd.data() + sizeof(wd_body), sizeof(wd_info));
    check(((wd_body.dword0 >> 16) & 0xfu) == 8u && ((wd_body.dword0 >> 22) & 1u) == 1u &&
              ((wd_body.dword0 >> 7) & 1u) == 1u && (wd_body.dword2 & 0x3fffu) == 128u &&
              ((wd_body.dword2 >> 17) & 0x3fu) == 0x12u && wd_body.dword3 == (42u | (1u << 13)) &&
              wd_body.dword6 == 0x1000u && ((wd_body.dword7 >> 31) & 1u) == 1u &&
              ((wd_body.dword7 >> 28) & 7u) == 2u,
          "fill_txdesc_v2 packs CH8 mgmt body fields accurately");
    check(wd_info.dword2 == (1u << 30),
          "fill_txdesc_v2 sets BE SPE_RPT_V1 at bit 30");
    check((wd_info.dword1 & rtw89::kBeTxdInfo1NavUseHdr) != 0 && wd_info.dword4 == 0,
          "broadcast no-ACK TXWD uses the input Duration/ID with both RTS bits clear");

    // Keep the descriptor ABI test independent of the C++ field layout.  The
    // first vector is an ordinary CH0 data MPDU; the second is the BMC/no-ACK
    // CH8 management case used by AWDL.  These bytes are derived from the
    // BE_TXD_* masks in third_party/rtw89-ref/txrx.h and core.c.
    const auto expected_mgmt = std::array<uint8_t, 64>{
        0x80, 0x00, 0x48, 0x00, 0x00, 0x00, 0x00, 0x04,
        0x80, 0x00, 0x24, 0x00, 0x2a, 0x20, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x04, 0xa0,
        0x00, 0x04, 0x00, 0x00, 0x00, 0x04, 0x04, 0x00,
        0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00};
    check(wd == expected_mgmt,
          "fill_txdesc_v2 emits the golden CH8 management TXWD bytes");
    auto update_header = tx_info;
    update_header.upd_wlan_hdr = true;
    rtw89::fill_txdesc_v2(update_header, wd.data());
    check(rtw89::read_le32(wd.data() + 24) == 0x3000u,
          "BE TXWD w6 encodes NO_ACK and UPD_WLAN_HDR independently");

    std::array<uint8_t, 64> data_wd{};
    auto data_info = tx_info;
    data_info.ch_dma = static_cast<uint8_t>(rtw89::TxChannel::Ach0);
    data_info.qsel = static_cast<uint8_t>(rtw89::TxQsel::Be0);
    data_info.hdr_llc_len = 12;
    data_info.sw_mld = false;
    data_info.is_bmc = false;
    data_info.no_ack = false;
    rtw89::fill_txdesc_v2(data_info, data_wd.data());
    const auto expected_data = std::array<uint8_t, 64>{
        0x80, 0x60, 0x40, 0x00, 0x00, 0x00, 0x00, 0x04,
        0x80, 0x00, 0x00, 0x00, 0x2a, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0xa0,
        0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00,
        0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00};
    check(data_wd == expected_data,
          "fill_txdesc_v2 emits the golden CH0 data TXWD bytes");
    check(rtw89::read_le32(data_wd.data() + 48) == 0,
          "unicast raw data TXWD disables both RTS bits");

    std::array<uint8_t, 24> action_mpdu{};
    action_mpdu[0] = 0xd0; // management Action frame
    action_mpdu[4] = 1;    // multicast destination forces no-ACK
    action_mpdu[22] = 0xb3; // sequence 0xb with nonzero fragment bits
    const auto action_info = rtw89::build_tx_mpdu_desc(
        action_mpdu, rtw89::HwRateV1::Ofdm6, 0, false);
    check(action_info && action_info->pkt_size == 24 && action_info->seq == 0xb &&
              action_info->hdr_llc_len == 0 && action_info->data_rate == rtw89::HwRateV1::Ofdm6 &&
              action_info->ch_dma == static_cast<uint8_t>(rtw89::TxChannel::Ch8MgmtB0) &&
              action_info->qsel == static_cast<uint8_t>(rtw89::TxQsel::B0Mgmt) &&
              action_info->sw_mld && action_info->is_bmc && action_info->no_ack &&
              action_info->report && action_info->en_wd_info,
          "build_tx_mpdu_desc maps a multicast Action frame to CH8 and extracts sequence");
    if (action_info) {
      rtw89::fill_txdesc_v2(*action_info, wd.data());
      check(rtw89::read_le32(wd.data() + 24) == 0x1000u &&
                rtw89::read_le32(wd.data() + 32) == 0x00410400u,
            "CH8 Action explicitly suppresses ACK and limits TX to one attempt");
    }

    std::array<uint8_t, 36> qos_four_addr{};
    qos_four_addr[0] = 0x88; // QoS data
    qos_four_addr[1] = 0x83; // ToDS + FromDS, Order bit carries HT control
    qos_four_addr[4] = 2;    // unicast destination
    qos_four_addr[22] = 0x71; // sequence 7 with fragment 1
    qos_four_addr[30] = 0x27; // TID 7 and explicit QoS No Ack.
    const auto qos_info = rtw89::build_tx_mpdu_desc(
        qos_four_addr, rtw89::HwRateV1::HtMcs0, 1, false, 1);
    check(qos_info && qos_info->pkt_size == qos_four_addr.size() && qos_info->seq == 7 &&
              qos_info->hdr_llc_len == 18 && qos_info->data_rate == rtw89::HwRateV1::HtMcs0 &&
              qos_info->data_bw == 1 && qos_info->gi_ltf == 1 && qos_info->tid_indicate &&
              qos_info->ch_dma == static_cast<uint8_t>(rtw89::TxChannel::Ach0) &&
              qos_info->qsel == static_cast<uint8_t>(rtw89::TxQsel::Vo0) &&
              !qos_info->sw_mld && !qos_info->is_bmc && qos_info->no_ack && qos_info->report,
          "build_tx_mpdu_desc maps QoS four-address HT-control data to ACH0");
    if (qos_info) {
      rtw89::fill_txdesc_v2(*qos_info, wd.data());
      check(rtw89::read_le32(wd.data() + 8) == 0x00860024u &&
                rtw89::read_le32(wd.data() + 24) == 0x1000u &&
                rtw89::read_le32(wd.data() + 28) == 0x91002000u &&
                rtw89::read_le32(wd.data() + 32) == 0x00410400u,
            "BE TXWD encodes voice TID, HT40, short GI and single-attempt QoS No Ack");
    }
    check(!rtw89::build_tx_mpdu_desc(qos_four_addr, rtw89::HwRateV1::HtMcs0, 2, false),
          "HT frames reject an 80 MHz TX request");

    std::array<uint8_t, 24> bad_version = action_mpdu;
    bad_version[0] = 0xd1;
    std::array<uint8_t, 24> control_mpdu = action_mpdu;
    control_mpdu[0] = 0x04;
    std::array<uint8_t, 23> truncated_mpdu{};
    std::array<uint8_t, 24> short_qos = action_mpdu;
    short_qos[0] = 0x88;
    short_qos[1] = 0x03;
    check(!rtw89::build_tx_mpdu_desc(truncated_mpdu, rtw89::HwRateV1::Ofdm6, 0, false) &&
              !rtw89::build_tx_mpdu_desc(bad_version, rtw89::HwRateV1::Ofdm6, 0, false) &&
              !rtw89::build_tx_mpdu_desc(control_mpdu, rtw89::HwRateV1::Ofdm6, 0, false) &&
              !rtw89::build_tx_mpdu_desc(short_qos, rtw89::HwRateV1::Ofdm6, 0, false),
          "build_tx_mpdu_desc rejects truncated, invalid-version/type, and short QoS headers");

    const uint32_t sample_rpp = (1u << 31) | (0x7fffu << 16) | (7u << 13) |
                                (0x1fu << 8) | 0xa5u;
    const auto rpp = rtw89::parse_rpp_v0(sample_rpp);
    check(rpp.polluted && rpp.seq == 0x7fff && rpp.tx_status == 7 && rpp.qsel == 0x1f &&
              rpp.mac_id == 0xa5,
          "parse_rpp_v0 decodes polluted flag, maximum fields, QSEL, and MACID");

    // RPQ is a PCI RXBD buffer containing a BE RX descriptor followed by one
    // or more four-byte rtw89_pci_rpp_fmt records.  Exercise the exact
    // offsets used by pci.c, including the optional descriptor prefix fields.
    check(rtw89_regs::RTW89_PCI_RXBD_FS == 0x8000u &&
              rtw89_regs::RTW89_PCI_RXBD_LS == 0x4000u &&
              rtw89_regs::RTW89_PCI_RXBD_WRITE_SIZE == 0x3fffu &&
              rtw89_regs::RTW89_PCI_RXBD_TAG == 0x1fff0000u &&
              rtw89_regs::RTW89_PCI_RPP_POLLUTED == 0x80000000u &&
              rtw89_regs::RTW89_PCI_RPP_SEQ == 0x7fff0000u &&
              rtw89_regs::RTW89_PCI_RPP_TX_STATUS == 0x0000e000u &&
              rtw89_regs::RTW89_PCI_RPP_QSEL == 0x00001f00u &&
              rtw89_regs::RTW89_PCI_RPP_MACID == 0x000000ffu,
          "RTL8922AE PCI RXBD and RPP masks match the vendored ABI");
    const auto bd_info = [](size_t bytes, uint32_t flags = rtw89_regs::RTW89_PCI_RXBD_FS |
                                                     rtw89_regs::RTW89_PCI_RXBD_LS) {
      return static_cast<uint32_t>(bytes) | flags;
    };
    const auto store_word = [](std::vector<uint8_t>& bytes, size_t offset, uint32_t value) {
      std::memcpy(bytes.data() + offset, &value, sizeof(value));
    };
    const auto load_word = [](std::span<const uint8_t> bytes, size_t offset) {
      uint32_t value = 0;
      std::memcpy(&value, bytes.data() + offset, sizeof(value));
      return value;
    };
    const std::array<uint32_t, 3> rpp_words{
        (3u << 16) | (1u << 13) | (0x12u << 8) | 0x07u,
        (4u << 16) | (2u << 13) | (0x1au << 8) | 0x08u,
        (1u << 31) | (5u << 16) | (7u << 13) | (0x1fu << 8) | 0x09u};
    std::vector<uint8_t> rpq(4 + sizeof(rtw89::RxDescShortV2) + rpp_words.size() * 4);
    rtw89::RxDescShortV2 rpq_desc{};
    rpq_desc.dword0 = 64u;
    std::memcpy(rpq.data() + sizeof(uint32_t), &rpq_desc, sizeof(rpq_desc));
    for (size_t i = 0; i < rpp_words.size(); ++i)
      store_word(rpq, 4 + sizeof(rpq_desc) + i * sizeof(uint32_t), rpp_words[i]);
    const auto reports = rtw89::rpq_report_payload(
        std::span<const uint8_t>(rpq), bd_info(rpq.size()));
    check(reports && reports->size() == rpp_words.size() * sizeof(uint32_t) &&
              std::memcmp(reports->data(), rpp_words.data(), reports->size()) == 0 &&
              rtw89::parse_rpp_v0(load_word(*reports, 0)).qsel == 0x12,
          "rpq_report_payload returns multiple aligned BE RPP records");
    check(reports && rtw89::parse_rpp_v0(load_word(*reports, 8)).polluted,
          "rpq_report_payload preserves per-record polluted flags");

    // A long descriptor with shift/driver-info/PHY/header-conversion fields
    // must advance to the same report offset as core.c's query_rxdesc_v2().
    constexpr size_t rpq_header = sizeof(uint32_t);
    constexpr size_t prefix = (3u << 1) + (2u << 3) + (1u << 3) + (1u << 4);
    constexpr size_t long_report_offset = rpq_header + prefix + sizeof(rtw89::RxDescLongV2);
    std::vector<uint8_t> offset_rpq(long_report_offset + sizeof(uint32_t));
    rtw89::RxDescLongV2 long_desc{};
    long_desc.dword0 = rtw89::kBeRxdLongRxd | (3u << 14) | (2u << 18) |
                       (1u << 22) | (1u << 20);
    std::memcpy(offset_rpq.data() + rpq_header, &long_desc, sizeof(long_desc));
    store_word(offset_rpq, long_report_offset, rpp_words[0]);
    const auto offset_reports = rtw89::rpq_report_payload(
        std::span<const uint8_t>(offset_rpq), bd_info(offset_rpq.size()));
    check(offset_reports && offset_reports->data() == offset_rpq.data() + long_report_offset &&
              offset_reports->size() == sizeof(uint32_t),
          "rpq_report_payload honors BE long-descriptor prefix offsets");

    const auto reject_rpq = [&](std::vector<uint8_t> bytes, uint32_t descriptor_info,
                                const char* message) {
      check(!rtw89::rpq_report_payload(std::span<const uint8_t>(bytes), descriptor_info), message);
    };
    reject_rpq(rpq, bd_info(rpq.size(), rtw89_regs::RTW89_PCI_RXBD_FS),
               "rpq_report_payload rejects an RPQ descriptor without LS");
    reject_rpq(rpq, bd_info(rpq.size(), rtw89_regs::RTW89_PCI_RXBD_LS),
               "rpq_report_payload rejects an RPQ descriptor without FS");
    reject_rpq(rpq, bd_info(rpq.size() + 4),
               "rpq_report_payload rejects a BD write size beyond the buffer");
    reject_rpq(rpq, bd_info(4 + sizeof(rtw89::RxDescShortV2) + 6),
               "rpq_report_payload rejects a non-four-byte-aligned report tail");
    reject_rpq(rpq, bd_info(4 + sizeof(rtw89::RxDescShortV2) - 1),
               "rpq_report_payload rejects a truncated BE RX descriptor");
    auto bad_phy = rpq;
    rtw89::RxDescShortV2 bad_phy_desc{};
    bad_phy_desc.dword0 = (3u << 22);
    std::memcpy(bad_phy.data() + 4, &bad_phy_desc, sizeof(bad_phy_desc));
    reject_rpq(bad_phy, bd_info(4 + sizeof(rtw89::RxDescShortV2)),
               "rpq_report_payload rejects a descriptor whose PHY report is truncated");

    check(rtw89::tx_release_ring(static_cast<uint8_t>(rtw89::TxQsel::Be0)) == 0 &&
              rtw89::tx_release_ring(static_cast<uint8_t>(rtw89::TxQsel::Vo0)) == 0 &&
              rtw89::tx_release_ring(static_cast<uint8_t>(rtw89::TxQsel::B0Mgmt)) == 1 &&
              rtw89::tx_release_ring(static_cast<uint8_t>(rtw89::TxQsel::B0Hi)) == 1 &&
              !rtw89::tx_release_ring(0xff),
          "tx_release_ring maps only the owned BE and B0 TX queues");

    // WDRLS and TXBD completion may arrive in either order; a slot remains
    // pinned until both events have been observed.
    rtw89::TxReleaseTracker tx_tracker;
    const auto first_slot = tx_tracker.next_slot();
    check(first_slot && *first_slot == 0 && tx_tracker.pending() == 0,
          "TxReleaseTracker starts at slot zero");
    if (first_slot) {
      tx_tracker.commit(*first_slot);
      check(tx_tracker.pending() == 1 && tx_tracker.producer() == 1 &&
                tx_tracker.next_slot() && *tx_tracker.next_slot() == 1,
            "TxReleaseTracker reserves a committed slot");
      check(!tx_tracker.consume(2) && tx_tracker.consume(1) && tx_tracker.pending() == 1 &&
                tx_tracker.release(*first_slot) && tx_tracker.pending() == 0,
            "TxReleaseTracker releases after TXBD then RPQ completion");
    }
    rtw89::TxReleaseTracker report_first;
    const auto report_slot = report_first.next_slot();
    if (report_slot) report_first.commit(*report_slot);
    check(report_slot && report_first.release(*report_slot) && report_first.pending() == 1 &&
              report_first.consume(1) && report_first.pending() == 0 &&
              !report_first.release(*report_slot),
          "TxReleaseTracker releases after RPQ then TXBD completion and rejects duplicates");

    rtw89::TxReleaseTracker full_tracker;
    for (uint16_t i = 0; i < rtw89::TxReleaseTracker::ring_size - 1; ++i) {
      const auto slot = full_tracker.next_slot();
      if (!slot) break;
      full_tracker.commit(*slot);
    }
    check(full_tracker.pending() == rtw89::TxReleaseTracker::ring_size - 1 &&
              !full_tracker.next_slot().has_value() && !full_tracker.consume(64) &&
              !full_tracker.release(64),
          "TxReleaseTracker rejects full-ring allocation and invalid cursors");
    bool skipped_pinned = full_tracker.consume(63) && full_tracker.release(1);
    const auto last_slot = full_tracker.next_slot();
    skipped_pinned = skipped_pinned && last_slot == 63;
    if (skipped_pinned) {
      full_tracker.commit(*last_slot);
      skipped_pinned = full_tracker.consume(0) && full_tracker.release(*last_slot);
    }
    const auto recycled_slot = full_tracker.next_slot();
    skipped_pinned = skipped_pinned && recycled_slot == 1;
    if (skipped_pinned) {
      full_tracker.commit(*recycled_slot); // BD 0 refers to WP slot 1.
      skipped_pinned = full_tracker.release(*recycled_slot) && full_tracker.pending() == 63 &&
                       full_tracker.consume(1) && full_tracker.pending() == 62;
    }
    check(skipped_pinned, "TxReleaseTracker skips pinned slots and matches TXBDs to WP slots");
    rtw89::TxReleaseTracker wrap_tracker;
    bool wrapped = true;
    for (uint16_t i = 0; i < rtw89::TxReleaseTracker::ring_size; ++i) {
      const auto slot = wrap_tracker.next_slot();
      const auto expected = static_cast<uint16_t>(i % rtw89::TxReleaseTracker::ring_size);
      if (!slot || *slot != expected) {
        wrapped = false;
        break;
      }
      wrap_tracker.commit(*slot);
      wrapped = wrap_tracker.consume(wrap_tracker.producer()) && wrap_tracker.release(*slot) &&
                wrap_tracker.pending() == 0;
      if (!wrapped) break;
    }
    const auto wrapped_slot = wrap_tracker.next_slot();
    check(wrapped && wrap_tracker.producer() == 0 && wrapped_slot && *wrapped_slot == 0,
          "TxReleaseTracker wraps producer and reusable slots at ring end");

    rtw89::TxReleaseTracker batch_tracker;
    const auto run_batch = [&](uint16_t count, uint16_t producer) {
      std::vector<uint16_t> slots;
      for (uint16_t n = 0; n < count; ++n) {
        const auto slot = batch_tracker.next_slot();
        if (!slot) return false;
        batch_tracker.commit(*slot);
        slots.push_back(*slot);
      }
      if (batch_tracker.unpublished() != count || batch_tracker.producer() != producer ||
          (count == rtw89::TxReleaseTracker::ring_size - 1 && batch_tracker.next_slot()))
        return false;

      batch_tracker.mark_published();
      if (batch_tracker.unpublished() != 0 || !batch_tracker.consume(producer) ||
          batch_tracker.pending() != count)
        return false;
      for (const auto slot : slots) {
        if (!batch_tracker.release(slot)) return false;
      }
      return batch_tracker.pending() == 0;
    };
    check(batch_tracker.unpublished() == 0 && run_batch(1, 1) &&
              run_batch(rtw89::TxReleaseTracker::ring_size - 1, 0) && run_batch(8, 8),
          "TxReleaseTracker publishes single and full bursts across ring wrap");

    rtw89::BulkRateControl rate;
    const auto feed_acks = [&rate](unsigned count) {
      const auto generation = rate.generation();
      for (unsigned n = 0; n < count; ++n) rate.note(generation, true);
    };
    feed_acks(15);
    check(rate.rate() == rtw89::HwRateV1::Ofdm12, "Bulk TX waits for a full clean ACK window");
    feed_acks(1);
    const auto first_24 = rate.generation();
    check(rate.rate() == rtw89::HwRateV1::Ofdm24, "Bulk TX probes the next rate after 16 ACKs");
    feed_acks(16);
    const auto at_36 = rate.generation();
    for (unsigned n = 0; n < 4; ++n) rate.note(at_36, false);
    for (unsigned n = 0; n < 4; ++n) rate.note(first_24, false);
    check(rate.rate() == rtw89::HwRateV1::Ofdm24 && rate.generation() != first_24,
          "Bulk TX drops promptly and ignores stale feedback even at the same rate");
    const auto current = rate.generation();
    for (unsigned n = 0; n < 16; ++n) rate.note(current, n % 4 != 0);
    check(rate.rate() == rtw89::HwRateV1::Ofdm12, "Bulk TX backs off on sustained intermittent loss");
    for (unsigned n = 0; n < 4; ++n) feed_acks(16);
    check(rate.rate() == rtw89::HwRateV1::Ofdm48, "Bulk TX caps the rate at 48 Mb/s");
    rate.set_peer_modes(true, 0);
    check(!rate.vht() && rate.rate() == rtw89::HwRateV1::HtMcs0 + 7,
          "Bulk TX maps its top narrow rate to the Intel HT ladder for an HT peer");
    rate.set_peer_modes(false, 1);
    for (unsigned n = 0; n < 3; ++n) feed_acks(16);
    check(rate.vht() && rate.rate() == rtw89::HwRateV1::VhtNss1Mcs0 + 7,
          "Bulk TX respects a VHT peer's one-stream limit");
    rate.set_peer_modes(false, 2);
    feed_acks(16);
    check(rate.vht() && rate.rate() == rtw89::HwRateV1::VhtNss2Mcs0 + 7,
          "Bulk TX probes two-stream VHT only for a peer with two receive streams");
    rate.set_peer_modes(false, 0);
    check(!rate.vht() && rate.rate() == rtw89::HwRateV1::Ofdm48,
          "Bulk TX returns to legacy OFDM when VHT is unavailable");
    rate.reset();
    check(rate.rate() == rtw89::HwRateV1::Ofdm12 && rate.generation() != current,
          "Bulk TX resets its rate and invalidates feedback when changing peers or channels");

    std::vector<uint8_t> peer_action(40);
    peer_action[0] = 0xd0;
    constexpr std::array<uint8_t, 5> awdl_action{0x7f, 0, 0x17, 0xf2, 8};
    std::ranges::copy(awdl_action, peer_action.begin() + 24);
    const std::array<uint8_t, 9> ht_tlv{7, 6, 0, 0, 0, 0, 0, 0xff, 0xff};
    peer_action.insert(peer_action.end(), ht_tlv.begin(), ht_tlv.end());
    const std::array<uint8_t, 17> vht_tlv{
        17, 14, 0, 191, 12, 0, 0, 0, 0, 0xfa, 0xff, 0, 0, 0xfe, 0xff, 0, 0};
    peer_action.insert(peer_action.end(), vht_tlv.begin(), vht_tlv.end());
    peer_action.push_back(0); // AWDL padding.
    const auto advertised_ht = rtw89::awdl_ht_rx_capabilities(peer_action);
    const auto advertised_vht = rtw89::awdl_vht_rx_capabilities(peer_action);
    check(advertised_ht && advertised_ht->rx_mcs == 0xff && advertised_vht &&
              advertised_vht->rx_spatial_streams == 2,
          "AWDL capability parser distinguishes VHT RX NSS from the TX MCS map");
    peer_action.resize(peer_action.size() - 2);
    check(!rtw89::awdl_vht_rx_capabilities(peer_action), "AWDL rejects a truncated VHT element");

    rtw89::RxBdCursor rx_cursor;
    const auto tagged_bd = [](uint16_t tag) {
      return static_cast<uint32_t>(tag << 16) | rtw89_regs::RTW89_PCI_RXBD_LS;
    };
    check(rx_cursor.next == 0 && rx_cursor.tag == 1 && rx_cursor.matches(tagged_bd(1)) &&
              !rx_cursor.matches(tagged_bd(2)) && !rx_cursor.matches(rtw89_regs::RTW89_PCI_RXBD_LS),
          "RxBdCursor validates the initial RPQ/RXQ tag");
    check(rx_cursor.advance(4) == 0 && rx_cursor.next == 1 && rx_cursor.tag == 2 &&
              rx_cursor.advance(4) == 1 && rx_cursor.next == 2 && rx_cursor.tag == 3,
          "RxBdCursor returns the consumed slot before advancing");
    rx_cursor.tag = 0x1fffu;
    check(rx_cursor.advance(4) == 2 && rx_cursor.next == 3 && rx_cursor.tag == 1 &&
              rx_cursor.matches(tagged_bd(1)),
          "RxBdCursor wraps the 13-bit hardware tag from 0x1fff to one");

    const auto make_rx_segment = [](uint16_t pkt_size, std::span<const uint8_t> payload,
                                    bool descriptor) {
      std::vector<uint8_t> bytes(sizeof(uint32_t) + (descriptor ? sizeof(rtw89::RxDescShortV2) : 0) +
                                 payload.size());
      if (descriptor) {
        rtw89::RxDescShortV2 desc{};
        desc.dword0 = pkt_size;
        std::memcpy(bytes.data() + sizeof(uint32_t), &desc, sizeof(desc));
        std::memcpy(bytes.data() + sizeof(uint32_t) + sizeof(desc), payload.data(), payload.size());
      } else {
        std::memcpy(bytes.data() + sizeof(uint32_t), payload.data(), payload.size());
      }
      return bytes;
    };
    const std::array<uint8_t, 4> one_segment_payload{0x11, 0x22, 0x33, 0x44};
    rtw89::RxQueueAssembler single_rx;
    auto single_buffer = make_rx_segment(static_cast<uint16_t>(one_segment_payload.size()),
                                         one_segment_payload, true);
    const auto single_result = single_rx.push(
        single_buffer, bd_info(single_buffer.size(), rtw89_regs::RTW89_PCI_RXBD_LS));
    check(single_result.status == rtw89::RxQueueAssembler::Status::Complete &&
              single_result.payload.size() == one_segment_payload.size() &&
              std::equal(single_result.payload.begin(), single_result.payload.end(),
                         one_segment_payload.begin()) && single_rx.descriptor().pkt_size == 4,
          "RxQueueAssembler accepts a no-FS single-segment RXQ packet");
    auto padded_rx = single_buffer;
    padded_rx.push_back(0x99);
    const auto padded_result = single_rx.push(
        padded_rx, bd_info(padded_rx.size(), rtw89_regs::RTW89_PCI_RXBD_LS));
    check(padded_result.status == rtw89::RxQueueAssembler::Status::Complete &&
              std::ranges::equal(padded_result.payload, one_segment_payload),
          "RXQ delivers the descriptor's MPDU length when a single DMA buffer has a tail");

    const std::array<uint8_t, 6> multi_payload{1, 2, 3, 4, 5, 6};
    rtw89::RxQueueAssembler multi_rx;
    auto first_buffer = make_rx_segment(6, std::span(multi_payload).first(3), true);
    auto second_buffer = make_rx_segment(0, std::span(multi_payload).subspan(3), false);
    const auto first_result = multi_rx.push(first_buffer, bd_info(first_buffer.size(), 0));
    const auto second_result = multi_rx.push(
        second_buffer, bd_info(second_buffer.size(), rtw89_regs::RTW89_PCI_RXBD_LS));
    check(first_result.status == rtw89::RxQueueAssembler::Status::Incomplete &&
              second_result.status == rtw89::RxQueueAssembler::Status::Complete &&
              std::equal(second_result.payload.begin(), second_result.payload.end(),
                         multi_payload.begin()),
          "RxQueueAssembler joins no-FS multi-segment RXQ payloads");
    multi_rx.push(first_buffer, bd_info(first_buffer.size(), 0));
    second_buffer.push_back(0x99);
    const auto overrun = multi_rx.push(
        second_buffer, bd_info(second_buffer.size(), rtw89_regs::RTW89_PCI_RXBD_LS));
    check(overrun.status == rtw89::RxQueueAssembler::Status::Malformed,
          "RXQ rejects a continuation that would overrun the declared MPDU length");

    rtw89::RxQueueAssembler recovery_rx;
    auto recovery_first = make_rx_segment(6, std::span(multi_payload).first(3), true);
    auto short_last = make_rx_segment(0, std::span(multi_payload).subspan(3, 2), false);
    const auto malformed_first = recovery_rx.push(recovery_first, bd_info(recovery_first.size(), 0));
    const auto malformed_last = recovery_rx.push(
        short_last, bd_info(short_last.size(), rtw89_regs::RTW89_PCI_RXBD_LS));
    auto recovery_packet = make_rx_segment(2, std::span(multi_payload).first(2), true);
    const auto recovered = recovery_rx.push(
        recovery_packet, bd_info(recovery_packet.size(), rtw89_regs::RTW89_PCI_RXBD_LS));
    check(malformed_first.status == rtw89::RxQueueAssembler::Status::Incomplete &&
              malformed_last.status == rtw89::RxQueueAssembler::Status::Malformed &&
              recovered.status == rtw89::RxQueueAssembler::Status::Complete &&
              recovered.payload.size() == 2,
          "RxQueueAssembler discards malformed continuation and recovers on the next packet");

    const auto cam = rtw89::mac::build_addr_cam_v0_h2c(
        {0x02, 0x11, 0x22, 0x33, 0x44, 0x55}, {0x00, 0x25, 0x00, 0xff, 0x94, 0x73}, 0, true);
    check(cam.size() == 60 && cam[4] == 0 && cam[6] == 0x20 && (cam[8] & 1u) == 1u &&
              cam[38] == 2 && cam[50] == 8 &&
              cam[16] == 0x02 && cam[21] == 0x55 && (cam[52] & 1u) == 1u &&
              (cam[52] >> 2) == 0x3fu && cam[53] == 0x00 && cam[54] == 0x00 &&
              cam[55] == 0x25 &&
              cam[56] == 0x00 && cam[57] == 0xff && cam[58] == 0x94 &&
              cam[59] == 0x73,
          "build_addr_cam_v0_h2c encodes valid SMA and AWDL BSSID CAM entries");
    constexpr rtw89::MacAddress assigned{0xf6, 0xc7, 0x80, 0x05, 0xd8, 0x74};
    using rtw89::mac::NetType;
    const auto updated_cam = rtw89::mac::build_addr_cam_v0_h2c(
        assigned, rtw89::kAwdlBssid, 0, true, NetType::AdHoc);
    const auto mac_hash = [](const rtw89::MacAddress& address) {
      return address[0] ^ address[1] ^ address[2] ^ address[3] ^ address[4] ^ address[5];
    };
    check(cam[8] == 1 && updated_cam[8] == 3 &&
              std::ranges::equal(assigned, std::span(updated_cam).subspan(16, 6)) &&
              updated_cam[10] == mac_hash(assigned) && updated_cam[11] == mac_hash(rtw89::kAwdlBssid) &&
              std::ranges::equal(std::span(cam).subspan(22), std::span(updated_cam).subspan(22)) &&
              std::ranges::equal(rtw89::kAwdlBssid, std::span(updated_cam).subspan(54, 6)),
          "AWDL identity installs an ad-hoc CAM with the client MAC and full BSSID match");
    constexpr rtw89::MacAddress ba_peer{0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
    const auto ba_cam = rtw89::mac::build_peer_addr_cam_v0_h2c(assigned, ba_peer, rtw89::kAwdlBssid, true);
    const auto drop_cam = rtw89::mac::build_peer_addr_cam_v0_h2c(assigned, ba_peer, rtw89::kAwdlBssid, false);
    check(ba_cam[4] == 1 && ba_cam[32] == 1 && (ba_cam[8] & 1u) &&
              std::ranges::equal(ba_peer, std::span(ba_cam).subspan(22, 6)) &&
              !(drop_cam[8] & 1u) && std::ranges::equal(std::span(ba_cam).subspan(48),
                                                       std::span(drop_cam).subspan(48)),
          "TX Block Ack peer CAM preserves the shared AWDL BSSID during teardown");
    const auto ba_role = rtw89::mac::build_role_maintain_h2c(1, false, NetType::AdHoc);
    const auto ba_join = rtw89::mac::build_join_info_v1_h2c(1, false, NetType::AdHoc);
    check(rtw89::read_le32(ba_role.data()) == 0x00008001u &&
              rtw89::read_le32(ba_join.data()) == 0x11000001u,
          "TX Block Ack peer uses the Linux ad-hoc role and network type");
    const auto ba32 = rtw89::mac::build_ampdu_cmac_tbl_g7(1, 32);
    const auto ba64 = rtw89::mac::build_ampdu_cmac_tbl_g7(1, 64);
    check(rtw89::read_le32(ba32.data()) == 0x81u &&
              rtw89::read_le32(ba32.data() + 4 * 4) == 0x3000u &&
              rtw89::read_le32(ba64.data() + 4 * 4) == 0 &&
              rtw89::read_le32(ba32.data() + 20 * 4) == 0x7000u &&
              rtw89::read_le32(ba64.data() + 20 * 4) == 0x7000u,
          "G7 TX Block Ack window command writes only the Linux W3 field and M3 mask");

    const auto rx_ba_cam = rtw89::mac::build_rx_ba_cam_v1(1, 13, 5, 0xfff, 64, true);
    const auto rx_ba_remove = rtw89::mac::build_rx_ba_cam_v1(1, 13, 5, 0, 0, false);
    const auto rx_ba_wide = rtw89::mac::build_rx_ba_cam_v1(1, 13, 5, 0xfff, 65, true);
    check(rtw89::read_le32(rx_ba_cam.data()) == 0xfff00153u &&
              rtw89::read_le32(rx_ba_cam.data() + 4) == 0x0d000100u &&
              rtw89::read_le32(rx_ba_remove.data()) == 0x00000152u &&
              rtw89::read_le32(rx_ba_remove.data() + 4) == 0x0d000100u &&
              rtw89::read_le32(rx_ba_wide.data()) == 0xfff40153u,
          "Linux RX Block Ack CAM v1 encodes the physical entry, TID, SSN and bitmap size");

    mtk::RxBaReorder rx_reorder;
    std::vector<uint16_t> received_sequences;
    const auto emit_rx = [&received_sequences](const uint8_t* frame, size_t, uint8_t, int8_t) {
      received_sequences.push_back(static_cast<uint16_t>((frame[23] << 4) | (frame[22] >> 4)));
    };
    rx_reorder.on_addba(ba_peer.data(), 5, 4095, 64, 100, emit_rx);
    std::array<uint8_t, 27> rx_qos{};
    rx_qos[0] = 0x88;
    rx_qos[24] = 5;
    std::ranges::copy(assigned, rx_qos.begin() + 4);
    std::ranges::copy(ba_peer, rx_qos.begin() + 10);
    const bool held = rx_reorder.process(rx_qos.data(), rx_qos.size(), 149, -40, 110, emit_rx) &&
                      received_sequences.empty();
    rx_qos[22] = 0xf0;
    rx_qos[23] = 0xff;
    const bool released = rx_reorder.process(rx_qos.data(), rx_qos.size(), 149, -40, 120, emit_rx);
    const bool duplicate = rx_reorder.process(rx_qos.data(), rx_qos.size(), 149, -40, 130, emit_rx);
    rx_reorder.on_delba(ba_peer.data(), 5, emit_rx);
    check(held && released && duplicate && rx_reorder.duplicates() == 1 &&
              received_sequences == std::vector<uint16_t>{4095, 0} &&
              !rx_reorder.process(rx_qos.data(), rx_qos.size(), 149, -40, 140, emit_rx),
          "RX Block Ack reorders across sequence wrap, suppresses duplicates and handles teardown");

    const auto rx_after_gap = [&](bool deliver_late, uint16_t first) {
        mtk::RxBaReorder reorder;
        reorder.set_deliver_late(deliver_late);
        received_sequences.clear();
        const auto receive = [&](unsigned ahead, uint64_t now_us) {
            const uint16_t seq = static_cast<uint16_t>((first + ahead) & 0xfff);
            rx_qos[22] = static_cast<uint8_t>(seq << 4);
            rx_qos[23] = static_cast<uint8_t>(seq >> 4);
            reorder.process(rx_qos.data(), rx_qos.size(), 149, -40, now_us, emit_rx);
        };
        reorder.on_addba(ba_peer.data(), 5, first, 64, 100, emit_rx);
        receive(0, 110);
        receive(2, 120);
        reorder.flush_expired(120 + mtk::RxBaReorder::kStallTimeoutUs, emit_rx); // gives up on 1
        receive(1, 50000);
        receive(1, 50010);
        receive(2, 50020);
        receive(3, 50030);
        return received_sequences;
    };
    check(rx_after_gap(false, 100) == std::vector<uint16_t>{100, 102, 103} &&
              rx_after_gap(true, 100) == std::vector<uint16_t>{100, 102, 101, 103} &&
              rx_after_gap(true, 4094) == std::vector<uint16_t>{4094, 0, 4095, 1} &&
              rx_after_gap(true, 4095) == std::vector<uint16_t>{4095, 1, 0, 2},
          "RX Block Ack passes a frame that missed its window on once, and only when asked to");

    rtw89::AwdlBaTx agreement(assigned, ba_peer);
    agreement.note_frame_count(1000, 0);
    agreement.note_frame_count(5000, awdl::kBaTxBulkFrames);
    std::array<uint8_t, rtw89::AwdlBaTx::kManagementFrameLength> request{}, repeat{};
    const auto first_request = agreement.build_addba_request(request, 5000);
    const auto repeated_request = agreement.build_addba_request(repeat, 5000 + awdl::kBaTxAskIntervalUS);
    check(first_request && repeated_request && request[26] == repeat[26] && request[31] == repeat[31],
          "TX Block Ack retries preserve the dialog token and first QoS sequence");
    auto answer = request;
    std::ranges::copy(assigned, answer.begin() + 4);
    std::ranges::copy(ba_peer, answer.begin() + 10);
    answer[25] = 1; // ADDBA Response, with status 0 and a 64-frame immediate agreement.
    answer[27] = answer[28] = 0;
    answer[29] = 2;
    answer[30] = 16;
    auto stale_answer = answer;
    --stale_answer[26];
    check(!agreement.on_addba_answer(stale_answer, 110000) &&
              agreement.on_addba_answer(answer, 110000) && agreement.setup_pending() && !agreement.active() &&
              agreement.negotiated_window() == awdl::kBaWindowMax && agreement.confirm_setup(111000, 850, 731),
          "TX Block Ack requires the matching peer response and successful firmware setup");
    const uint64_t stalled_frames = awdl::kBaTxNoBaFallbackFrames;
    check(!agreement.tx_stalled(850 + stalled_frames - 1, 731) &&
              !agreement.tx_stalled(1000, 810) &&
              !agreement.tx_stalled(1000 + stalled_frames - 1, 810) &&
              agreement.tx_stalled(1000 + stalled_frames, 810) &&
              !agreement.tx_stalled(1001 + stalled_frames, 811),
          "TX Block Ack detects a stalled window even after earlier acknowledgment progress");
    std::array<uint8_t, 25> plain{};
    plain[0] = 0x08;
    std::ranges::copy(ba_peer, plain.begin() + 4);
    std::ranges::copy(assigned, plain.begin() + 10);
    std::ranges::copy(rtw89::kAwdlBssid, plain.begin() + 16);
    std::vector<uint8_t> qos;
    const auto sequence = agreement.next_sequence();
    const bool prepared = agreement.prepare_qos_data(plain, qos);
    agreement.confirm_qos_submission(false, 112000);
    check(prepared && agreement.next_sequence() == sequence && agreement.prepare_qos_data(plain, qos) &&
              qos.size() == plain.size() + 2 && qos[0] == 0x88 && qos[24] == 0 &&
              agreement.confirm_qos_submission(true, 113000) && agreement.next_sequence() == sequence + 1,
          "TX Block Ack advances its QoS sequence only after radio submission");

    // TX A-MSDU becomes usable only when the peer echoes the
    // request in its ADDBA response and firmware setup has completed.
    rtw89::AwdlBaTx amsdu_agreement(assigned, ba_peer, rtw89::kAwdlBssid, true);
    amsdu_agreement.note_frame_count(200000, 0);
    amsdu_agreement.note_frame_count(204000, awdl::kBaTxBulkFrames);
    std::array<uint8_t, rtw89::AwdlBaTx::kManagementFrameLength> amsdu_request{};
    const auto amsdu_request_length = amsdu_agreement.build_addba_request(amsdu_request, 204000);
    auto amsdu_answer = amsdu_request;
    std::ranges::copy(assigned, amsdu_answer.begin() + 4);
    std::ranges::copy(ba_peer, amsdu_answer.begin() + 10);
    amsdu_answer[25] = 1;
    amsdu_answer[27] = 0;
    amsdu_answer[28] = 0;
    amsdu_answer[29] = 3;
    amsdu_answer[30] = 16;
    check(amsdu_request_length == amsdu_request.size() && (amsdu_request[27] & 1u) &&
              amsdu_agreement.on_addba_answer(amsdu_answer, 205000) &&
              amsdu_agreement.setup_pending() && !amsdu_agreement.amsdu_active() &&
              amsdu_agreement.confirm_setup(206000) && amsdu_agreement.amsdu_active(),
          "TX A-MSDU requires an explicit peer grant and completed firmware setup");

    std::vector<uint8_t> first_amsdu(24 + 16), second_amsdu(24 + 17);
    for (auto* frame : {&first_amsdu, &second_amsdu}) {
      (*frame)[0] = 0x08; // plain, no-DS data
      std::ranges::copy(ba_peer, frame->begin() + 4);
      std::ranges::copy(assigned, frame->begin() + 10);
      std::ranges::copy(rtw89::kAwdlBssid, frame->begin() + 16);
    }
    for (size_t i = 24; i < first_amsdu.size(); ++i) first_amsdu[i] = static_cast<uint8_t>(i);
    for (size_t i = 24; i < second_amsdu.size(); ++i) second_amsdu[i] = static_cast<uint8_t>(0xa0 + i - 24);
    std::vector<uint8_t> packed_amsdu;
    const auto amsdu_sequence = amsdu_agreement.next_sequence();
    const bool packed = amsdu_agreement.prepare_amsdu_data(first_amsdu, second_amsdu, packed_amsdu);
    const bool descriptor_accepts = rtw89::build_tx_mpdu_desc(
        packed_amsdu, rtw89::HwRateV1::Ofdm12, 0, false, 0, true).has_value();
    check(packed && descriptor_accepts && packed_amsdu.size() == 89 && packed_amsdu[0] == 0x88 &&
              packed_amsdu[24] == rtw89::kQosAmsduPresent && packed_amsdu[25] == 0 &&
              std::ranges::equal(std::span(packed_amsdu).subspan(26, 6),
                                 std::span(first_amsdu).subspan(4, 6)) &&
              std::ranges::equal(std::span(packed_amsdu).subspan(32, 6),
                                 std::span(first_amsdu).subspan(10, 6)) &&
              packed_amsdu[38] == 0 && packed_amsdu[39] == 16 &&
              std::ranges::equal(std::span(packed_amsdu).subspan(40, 16),
                                 std::span(first_amsdu).subspan(24)) && packed_amsdu[56] == 0 &&
              packed_amsdu[57] == 0 && std::ranges::equal(std::span(packed_amsdu).subspan(58, 6),
                                                          std::span(second_amsdu).subspan(4, 6)) &&
              packed_amsdu[70] == 0 && packed_amsdu[71] == 17 &&
              std::ranges::equal(std::span(packed_amsdu).subspan(72),
                                 std::span(second_amsdu).subspan(24)),
          "TX A-MSDU preserves DA/SA, BE lengths, LLC/SNAP payloads, and first-subframe padding");
    check(!amsdu_agreement.prepare_amsdu_data(first_amsdu, second_amsdu, packed_amsdu) &&
              amsdu_agreement.confirm_qos_submission(false, 207000) &&
              amsdu_agreement.next_sequence() == amsdu_sequence &&
              amsdu_agreement.prepare_amsdu_data(std::span(first_amsdu), std::span(second_amsdu), packed_amsdu) &&
              amsdu_agreement.confirm_qos_submission(true, 208000) &&
              amsdu_agreement.next_sequence() == amsdu_sequence + 1,
          "TX A-MSDU Busy retry keeps its sequence until submission succeeds");

    auto rejects_amsdu = [&](const std::vector<uint8_t>& first) {
      return !amsdu_agreement.prepare_amsdu_data(first, second_amsdu, packed_amsdu);
    };
    auto retry_frame = first_amsdu;
    retry_frame[1] = 0x08;
    auto protected_frame = first_amsdu;
    protected_frame[1] = 0x40;
    auto ordered_frame = first_amsdu;
    ordered_frame[1] = 0x80;
    auto more_fragment_frame = first_amsdu;
    more_fragment_frame[1] = 0x04;
    auto fragmented_frame = first_amsdu;
    fragmented_frame[22] = 1;
    auto group_frame = first_amsdu;
    group_frame[4] |= 1;
    auto from_ds_frame = first_amsdu;
    from_ds_frame[1] = 0x02;
    auto oversized_msdu = first_amsdu;
    oversized_msdu.resize(24 + 2305);
    check(rejects_amsdu(retry_frame) && rejects_amsdu(protected_frame) &&
              rejects_amsdu(ordered_frame) && rejects_amsdu(more_fragment_frame) &&
              rejects_amsdu(fragmented_frame) && rejects_amsdu(group_frame) &&
              rejects_amsdu(from_ds_frame) && rejects_amsdu(oversized_msdu),
          "TX A-MSDU rejects retry, protected, ordered, fragmented, group, DS, and oversized inputs");

    first_amsdu.resize(24 + 1460);
    second_amsdu.resize(24 + 1461);
    if (amsdu_agreement.prepare_amsdu_data(first_amsdu, second_amsdu, packed_amsdu)) {
      const auto desc = rtw89::build_tx_mpdu_desc(packed_amsdu, rtw89::HwRateV1::Ofdm12, 0, false, 0, true);
      std::array<uint8_t, DmaPool::kPageBytes> payload{};
      std::array<uint8_t, 128> txwd{};
      const auto bd = desc ? pack_mpdu_dma(packed_amsdu, *desc, 0, 0x1000, 0x2000, payload, txwd)
                           : std::nullopt;
      check(packed_amsdu.size() == 2977 && bd &&
                std::ranges::equal(packed_amsdu, std::span(payload).first(packed_amsdu.size())) &&
                !rtw89::build_tx_mpdu_desc(packed_amsdu, rtw89::HwRateV1::Ofdm12, 0, false),
            "Two full-size MSDUs fit in one TX DMA page and require the A-MSDU descriptor path");
      amsdu_agreement.confirm_qos_submission(false);
    } else {
      check(false, "Two full-size MSDUs can be packed");
    }
    first_amsdu.resize(24 + 2000);
    second_amsdu.resize(24 + 2000);
    check(rejects_amsdu(first_amsdu), "TX A-MSDU rejects a pair above the combined MPDU limit");

    auto declined = rtw89::AwdlBaTx(assigned, ba_peer, rtw89::kAwdlBssid, true);
    declined.note_frame_count(300000, 0);
    declined.note_frame_count(304000, awdl::kBaTxBulkFrames);
    const auto offer_length = declined.build_addba_request(amsdu_request, 304000);
    amsdu_answer[26] = declined.token();
    amsdu_answer[27] = 37; // Request declined.
    const bool refused = declined.on_addba_answer(amsdu_answer, 305000);
    const auto after_cooldown = declined.cooldown_until();
    declined.note_frame_count(after_cooldown, 0);
    declined.note_frame_count(after_cooldown + 4000, awdl::kBaTxBulkFrames);
    const auto retry_length = declined.build_addba_request(amsdu_request, after_cooldown + 4000);
    amsdu_answer[26] = declined.token();
    amsdu_answer[27] = 0;
    amsdu_answer[29] = 2; // Immediate Block Ack without A-MSDU.
    check(offer_length && refused && retry_length && !(amsdu_request[27] & 1u) &&
              declined.on_addba_answer(amsdu_answer, after_cooldown + 5000) &&
              declined.confirm_setup(after_cooldown + 6000) && !declined.amsdu_active(),
          "An A-MSDU request declined by the peer falls back to ordinary Block Ack");
    std::array<uint8_t, awdl::kDelbaLength> delba{};
    awdl::build_delba(delba.data(), assigned.data(), ba_peer.data(), rtw89::kAwdlBssid.data(), 0, true, 1);
    const bool other_direction = agreement.on_delba(delba.data(), delba.size(), 114000);
    awdl::build_delba(delba.data(), assigned.data(), ba_peer.data(), rtw89::kAwdlBssid.data(), 0, false, 2);
    check(!other_direction && agreement.on_delba(delba.data(), delba.size(), 115000) && !agreement.active(),
          "TX Block Ack handles DELBA only for the matching direction and peer");
    constexpr rtw89::MacAddress ap{0x54, 0xb7, 0xbd, 0xaa, 0xe7, 0x59};
    const auto probe_cam = rtw89::mac::build_addr_cam_v0_h2c(assigned, ap, 0, true);
    check(probe_cam[8] == 1 && std::ranges::equal(assigned, std::span(probe_cam).subspan(16, 6)) &&
              std::ranges::equal(ap, std::span(probe_cam).subspan(22, 6)) &&
              std::ranges::equal(ap, std::span(probe_cam).subspan(54, 6)) &&
              probe_cam[10] == mac_hash(assigned) && probe_cam[11] == mac_hash(ap),
          "directed probe CAM uses the adapter address and selected AP BSSID and hashes");
    using rtw89::mac::RxFilter;
    const auto awdl_filter = rtw89::mac::rx_filter(RxFilter::Awdl);
    const auto monitor = rtw89::mac::rx_filter(RxFilter::Monitor);
    const auto directed = rtw89::mac::rx_filter(RxFilter::Directed);
    check(awdl_filter.address == 0x11420u && awdl_filter.value == 0x0f00400fu &&
              (awdl_filter.mask & 0x003f0031u) == 0x31 && monitor.value == 0x0f00400du &&
              directed.value == 0x0f00400eu &&
              rtw89::mac::rx_filter(RxFilter::Default).value == 0x0f0040beu,
          "AWDL enables sniffer, A1 and group acceptance and clears peer-only CAM gates");
    const auto awdl_port = rtw89::mac::port0_config(NetType::AdHoc);
    const auto no_link_port = rtw89::mac::port0_config(NetType::NoLink);
    check(awdl_port.address == 0x10400 && awdl_port.mask == 0x13c1fu &&
              awdl_port.value == 0x0404 && no_link_port.value == 0x0004,
          "AWDL port 0 enables ad-hoc mode without beacon TX or TSF sync");

    // A complete IPv6 UDP/5353 datagram with two mDNS PTR questions.
    constexpr rtw89::MacAddress mdns_group{0x33, 0x33, 0, 0, 0, 0xfb};
    constexpr rtw89::MacAddress peer{0x02, 0x77, 0x66, 0x55, 0x44, 0x33};
    constexpr std::array<uint8_t, 16> llc_awdl{
        0xaa, 0xaa, 0x03, 0x00, 0x17, 0xf2, 0x08, 0x00,
        0x03, 0x04, 0x13, 0x00, 0x00, 0x00, 0x86, 0xdd,
    };
    constexpr std::array<uint8_t, 69> mdns{
        0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0,
        8, '_', 'a', 'i', 'r', 'd', 'r', 'o', 'p', 4, '_', 't', 'c', 'p',
        5, 'l', 'o', 'c', 'a', 'l', 0, 0, 12, 0, 1,
        15, '_', 'c', 'o', 'm', 'p', 'a', 'n', 'i', 'o', 'n', '-', 'l', 'i', 'n', 'k',
        4, '_', 't', 'c', 'p', 5, 'l', 'o', 'c', 'a', 'l', 0, 0, 12, 0, 1,
    };
    constexpr std::array<uint8_t, 16> source_ip{
        0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0x77, 0x66, 0xff, 0xfe, 0x55, 0x44, 0x33,
    };
    constexpr std::array<uint8_t, 16> group_ip{0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xfb};
    constexpr std::array<uint8_t, 16> unicast_ip{
        0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0xf4, 0xc7, 0x80, 0xff, 0xfe, 0x05, 0xd8, 0x74,
    };
    constexpr auto udp_len = static_cast<uint8_t>(8 + mdns.size());
    constexpr size_t ip_start = 26 + llc_awdl.size();
    std::array<uint8_t, ip_start + 40 + udp_len> datagram{};
    datagram[0] = 0x88;
    datagram[22] = 0x20;
    datagram[23] = 0x46;
    std::ranges::copy(peer, datagram.begin() + 10);
    std::ranges::copy(rtw89::kAwdlBssid, datagram.begin() + 16);
    std::ranges::copy(llc_awdl, datagram.begin() + 26);
    auto* ip = datagram.data() + ip_start;
    ip[0] = 0x60; ip[5] = udp_len; ip[6] = 17; ip[7] = 255;
    std::ranges::copy(source_ip, ip + 8);
    constexpr std::array<uint8_t, 6> udp_header{0x14, 0xe9, 0x14, 0xe9, 0, udp_len};
    std::ranges::copy(udp_header, ip + 40);
    std::ranges::copy(mdns, ip + 48);
    for (const auto& receiver : {mdns_group, assigned}) {
      std::ranges::copy(receiver, datagram.begin() + 4);
      const bool multicast = receiver == mdns_group;
      std::ranges::copy(multicast ? group_ip : unicast_ip, ip + 24);
      // UDP checksum over the IPv6 pseudo-header and mDNS payload.
      ip[46] = multicast ? 0x32 : 0x86;
      ip[47] = multicast ? 0x8b : 0x26;
      const auto addresses = rtw89::wifi_addresses(datagram);
      const auto tx_data = rtw89::build_tx_mpdu_desc(datagram, rtw89::HwRateV1::Ofdm12, 0, false);
      check(addresses && addresses->receiver == receiver && addresses->destination == receiver &&
                addresses->source == peer && addresses->bssid == rtw89::kAwdlBssid &&
                tx_data && tx_data->ch_dma == 0 && tx_data->hdr_llc_len == 13 &&
                tx_data->pkt_size == datagram.size() && tx_data->no_ack == multicast,
            "AWDL QoS IPv6 multicast and unicast keep their addresses and CH0 ACK policy");

      auto check_awdl_tx_dma = [&](std::span<const uint8_t> frame, uint32_t hdr_len) {
        // This is the SHM record payload (or the pipe message body) from Owl.
        std::vector<uint8_t> record{0, 0, 9, 0, 4, 0, 0, 0, 24};
        record.insert(record.end(), frame.begin(), frame.end());
        std::span<const uint8_t> mpdu;
        rtw89::radiotap::TxParams params{};
        if (!rtw89::radiotap::parse_tx_radiotap(record, mpdu, params) ||
            mpdu.size() != frame.size() || params.no_ack != multicast) return false;
        const auto descriptor = rtw89::build_tx_mpdu_desc(mpdu, params.hw_rate, params.bw,
                                                        params.no_ack, params.gi_ltf);
        if (!descriptor) return false;
        std::array<uint8_t, 128> txwd{};
        std::array<uint8_t, 256> dma_payload{};
        dma_payload.fill(0xcc);
        const auto bd = pack_mpdu_dma(mpdu, *descriptor, 7, 0xa12345000ULL, 0x673456780ULL,
                                      dma_payload, txwd);
        if (!bd || bd->length != 78 || bd->opt != 0x4180 || bd->dma != 0x73456780 ||
            !std::ranges::equal(frame, std::span(dma_payload).first(frame.size())) ||
            dma_payload[frame.size()] != 0xcc) return false;
        const std::array<uint32_t, 16> expected{
            0x00400080u | (hdr_len << 11), 0x04000000u, static_cast<uint32_t>(frame.size()), 0x462,
            0, 0, multicast ? 0x1000u : 0u, 0x80060000u,
            multicast ? 0x00410400u : 0x00000400u,
            multicast ? 0x00060400u : 0x00060000u, 0x40000000u, 0,
            0, 0, 0, 0,
        };
        const std::array<uint8_t, 14> wp_and_addr{
            7, 0x80, 0, 0, 0, 0, 0, 0,
            static_cast<uint8_t>(frame.size()), 0xd0, 0, 0x50, 0x34, 0x12,
        };
        return std::memcmp(txwd.data(), expected.data(), sizeof(expected)) == 0 &&
               std::ranges::equal(std::span(txwd).subspan(64, wp_and_addr.size()), wp_and_addr);
      };
      auto non_qos = std::vector<uint8_t>(datagram.begin(), datagram.end());
      non_qos[0] = 0x08; // Owl sends non-QoS data by default.
      non_qos.erase(non_qos.begin() + 24, non_qos.begin() + 26);
      check(check_awdl_tx_dma(datagram, 13) && check_awdl_tx_dma(non_qos, 12),
            multicast ? "AWDL multicast mDNS preserves the full payload, TXWD, WP, ADDR and TXBD"
                      : "AWDL unicast mDNS preserves the full payload, TXWD, WP, ADDR and TXBD");

      constexpr uint32_t fcs_bytes = 4;
      constexpr size_t rxd_prefix = 4 + sizeof(rtw89::RxDescLongV2) + 4 + 8 + 8;
      std::vector<uint8_t> rxq(rxd_prefix + datagram.size() + fcs_bytes);
      store_word(rxq, 4, static_cast<uint32_t>(datagram.size()) + fcs_bytes |
                            rtw89::kBeRxdLongRxd | (2u << 14) | (1u << 18) | (1u << 22));
      store_word(rxq, 16, multicast ? 0 : rtw89::kBeRxdA1Match);
      std::ranges::copy(datagram, rxq.begin() + rxd_prefix);
      rtw89::RxQueueAssembler assembly;
      const auto mpdu = assembly.push(rxq, bd_info(rxq.size(), rtw89_regs::RTW89_PCI_RXBD_LS));
      const auto without_fcs = rtw89::radiotap::strip_fcs(mpdu.payload, true);
      std::vector<uint8_t> wire;
      rtw89::radiotap::append_rx_wire(without_fcs, -45, 149, wire);
      constexpr size_t wire_prefix = sizeof(radio_link_header) + sizeof(rtw89::radiotap::MinimalRadiotap);
      check(mpdu.status == rtw89::RxQueueAssembler::Status::Complete &&
                assembly.descriptor().addr1_match == !multicast &&
                wire.size() == wire_prefix + datagram.size() &&
                std::ranges::equal(std::span(wire).subspan(wire_prefix), datagram),
            "shifted BE RX descriptor delivers the full AWDL IPv6 frame over RADIO_LINK_RX");
    }
    // The PCIe address entries split the MPDU at 2044, independently of
    // where the MAC header or LLC ends. WP follows whichever WD was enabled.
    auto large_mpdu = std::vector<uint8_t>(datagram.begin(), datagram.end());
    large_mpdu.resize(2045, 0x5a);
    auto large_desc = rtw89::build_tx_mpdu_desc(large_mpdu, rtw89::HwRateV1::Ofdm12, 0, false);
    if (large_desc) {
      std::array<uint8_t, 128> txwd{};
      std::array<uint8_t, 2045> payload_dma{};
      constexpr std::array<uint8_t, 12> expected_segments{
          0xfc, 0x07, 0x00, 0x50, 0x34, 0x12,  // DMA 0x12345000, 2044 bytes
          0x01, 0x80, 0xfc, 0x57, 0x34, 0x12,  // DMA 0x123457fc, 1 byte, LS
      };
      for (const bool info_enabled : {false, true}) {
        large_desc->en_wd_info = info_enabled;
        const size_t wp = info_enabled ? 64 : 32;
        const auto bd = pack_mpdu_dma(large_mpdu, *large_desc, 63, 0x12345000, 0x22345000,
                                      payload_dma, txwd);
        check(bd && bd->length == wp + 20 && (txwd[2] & 0x40u) == (info_enabled ? 0x40u : 0u) &&
                  txwd[7] == 8 && txwd[wp] == 63 && txwd[wp + 1] == 0x80 &&
                  std::ranges::equal(std::span(txwd).subspan(wp + 8, expected_segments.size()),
                                     expected_segments) &&
                  std::ranges::equal(payload_dma, large_mpdu),
              "TX DMA places WP and both contiguous segments after the selected TXWD length");
        check(!pack_mpdu_dma(large_mpdu, *large_desc, 63, 0x12345000, 0x22345000, payload_dma,
                             std::span(txwd).first(wp + 19)),
              "TX DMA rejects descriptor storage one byte too short");
      }
    } else {
      check(false, "payload-bearing 2045-byte CH0 frame has a valid TX descriptor");
    }
    datagram[1] = 2; // FromDS: A2 is BSSID, A3 is source, A1 is receiver.
    std::ranges::copy(rtw89::kAwdlBssid, datagram.begin() + 10);
    std::ranges::copy(peer, datagram.begin() + 16);
    const auto from_ds = rtw89::wifi_addresses(datagram);
    check(from_ds && from_ds->bssid == rtw89::kAwdlBssid && from_ds->source == peer &&
              from_ds->receiver == assigned,
          "RX classification uses the BSSID and physical receiver indicated by DS bits");

    const auto role_create = rtw89::mac::build_role_maintain_h2c(5, false);
    const auto role_remove = rtw89::mac::build_role_maintain_h2c(5, true);
    check(role_create[0] == 5 && role_create[1] == 0x20 && role_create[2] == 0 &&
              role_remove[0] == 5 && role_remove[1] == 0x24,
          "role_maintain encodes station create/remove mode");

    const auto dmac = rtw89::mac::build_default_dmac_tbl_v2(0);
    check(dmac.size() == 132 && dmac[84] == 0xe0 && dmac[85] == 0xff &&
              dmac[86] == 0xff && dmac[87] == 0xff && dmac[88] == 0x0f,
          "default_dmac_tbl_v2 preserves reserved W4 bits in its mask");

    const auto pause = rtw89::mac::build_macid_pause_sleep_h2c(33, true);
    check(pause.size() == 256 && pause[4] == 2 && pause[20] == 2 &&
              pause[36] == 2 && pause[52] == 2,
          "macid_pause_sleep sets pause/sleep and masks in the selected group");
    const auto resume = rtw89::mac::build_macid_pause_sleep_h2c(0, false);
    std::array<uint8_t, 256> expected_resume{};
    expected_resume[16] = expected_resume[48] = 1;
    check(resume == expected_resume, "macid_pause_sleep clears pause and sleep for MACID 0 only");

    check(rtw89::mac::kHostReleaseReports.size() == 3 &&
              rtw89::mac::kHostReleaseReports[0].address == 0x9408u &&
              rtw89::mac::kHostReleaseReports[0].mask == 0x3u &&
              rtw89::mac::kHostReleaseReports[0].value == 0u &&
              rtw89::mac::kHostReleaseReports[1].address == 0x9440u &&
              rtw89::mac::kHostReleaseReports[1].mask == 0x3fu &&
              rtw89::mac::kHostReleaseReports[1].value == 1u &&
              rtw89::mac::kHostReleaseReports[2].address == 0x9444u &&
              rtw89::mac::kHostReleaseReports[2].mask == 0x0fff00ffu &&
              rtw89::mac::kHostReleaseReports[2].value == 0x0fff001eu,
          "BE WDRLS host-release reports match the vendored register ABI");
    check(rtw89::mac::kTxSubbandCounts.address == 0x10088u &&
              rtw89::mac::kTxSubbandCounts.mask == 0xffffu &&
              rtw89::mac::kTxSubbandCounts.value == 0x1248u,
          "BE CMAC TX subband counts match mac_be.c");
    check(rtw89::mac::kProtocolResponses.size() == 6 &&
              rtw89::mac::kProtocolResponses[0].address == 0x11004u &&
              rtw89::mac::kProtocolResponses[0].mask == 0xffffu &&
              rtw89::mac::kProtocolResponses[0].value == 0x110au &&
              rtw89::mac::kProtocolResponses[1].address == 0x11200u &&
              rtw89::mac::kProtocolResponses[1].mask == (1u << 1) &&
              rtw89::mac::kProtocolResponses[1].value == 0 &&
              rtw89::mac::kProtocolResponses[2].address == 0x11204u &&
              rtw89::mac::kProtocolResponses[2].mask == (1u << 1) &&
              rtw89::mac::kProtocolResponses[2].value == 0 &&
              rtw89::mac::kProtocolResponses[3].address == 0x11208u &&
              rtw89::mac::kProtocolResponses[3].mask == (1u << 1) &&
              rtw89::mac::kProtocolResponses[3].value == 0 &&
              rtw89::mac::kProtocolResponses[4].address == 0x110b0u &&
              rtw89::mac::kProtocolResponses[4].mask == (1u << 20) &&
              rtw89::mac::kProtocolResponses[4].value == (1u << 20) &&
              rtw89::mac::kProtocolResponses[5].address == 0x11008u &&
              rtw89::mac::kProtocolResponses[5].mask == 0xe0cff000u &&
              rtw89::mac::kProtocolResponses[5].value == 0,
          "BE protocol response SIFS, FCS, and preserved-field masks match reference");
    const auto cut_a_rates = rtw89::mac::protocol_response_rates(0);
    const auto later_rates = rtw89::mac::protocol_response_rates(1);
    check(cut_a_rates.address == 0x10090u && cut_a_rates.mask == 0xffffe0f0u &&
              cut_a_rates.value == 0x40u && later_rates.address == 0x10090u &&
              later_rates.mask == 0xffffe030u && later_rates.value == 0,
          "BE protocol response rates force cut-A RSC but preserve it on later cuts");

    const auto cmac = rtw89::mac::build_default_cmac_tbl_g7(0, true);
    const auto cmac_disabled = rtw89::mac::build_default_cmac_tbl_g7(0, false);
    check(cmac[0] == 0x80 && (cmac[6] & 0x20u) != 0 && (cmac[6] & 0x10u) == 0 &&
              (cmac_disabled[6] & 0x20u) == 0,
          "build_default_cmac_tbl_g7 toggles only the fw MGQ_RPT_EN bit 21");

    const auto join = rtw89::mac::build_join_info_v1_h2c(37, true);
    const auto join_connected = rtw89::mac::build_join_info_v1_h2c(37, false);
    const auto read_word = [](const auto& bytes, size_t word) {
      uint32_t value = 0;
      std::memcpy(&value, bytes.data() + word * sizeof(value), sizeof(value));
      return value;
    };
    check(join.size() == 12 && read_word(join, 0) == (37u | (1u << 8) | (1u << 26)) &&
              read_word(join, 1) == ((37u << 4) | (1u << 12) | (4u << 16) | (5u << 19)) &&
              read_word(join, 2) == 0 &&
              read_word(join_connected, 0) == (read_word(join, 0) & ~(1u << 8)),
          "build_join_info_v1_h2c encodes BE station role and disconnect defaults");

    // TX radiotap unwrap + RX radiotap wrap round-trip
    std::array<uint8_t, 42> tx_wire{};
    tx_wire[2] = 14; tx_wire[3] = 0; // rt_len = 14
    tx_wire[4] = 0x28; // present = channel + dbm
    tx_wire[14] = 0xd0; tx_wire[18] = 0xff; // broadcast Action frame
    std::span<const uint8_t> unwrapped;
    rtw89::radiotap::TxParams txp{};
    check(rtw89::radiotap::parse_tx_radiotap(tx_wire, unwrapped, txp) &&
              unwrapped.size() == 28 && txp.hw_rate == rtw89::HwRateV1::Ofdm6 && txp.no_ack,
          "radiotap TX unwrap strips header and selects OFDM 6 Mbps for broadcast mgmt");

    // OWL sends a nine-byte radiotap header with a 12 Mb/s legacy rate.
    std::array<uint8_t, 33> owl_tx{0, 0, 9, 0, 4, 0, 0, 0, 24, 0x08};
    owl_tx[13] = 0x02;
    check(rtw89::radiotap::parse_tx_radiotap(owl_tx, unwrapped, txp) &&
              unwrapped.size() == 24 && txp.hw_rate == rtw89::HwRateV1::Ofdm12 && !txp.no_ack,
          "radiotap TX accepts the awdld 12 Mb/s header");

    std::array<uint8_t, 36> noack_tx{0, 0, 12, 0, 4, 0x80, 0, 0, 24, 0, 8, 0, 0x08};
    noack_tx[16] = 0x02; // Individual A1; TX_FLAGS is the only source of No Ack.
    const bool noack_parsed = rtw89::radiotap::parse_tx_radiotap(noack_tx, unwrapped, txp);
    const auto explicit_noack = noack_parsed ? rtw89::build_tx_mpdu_desc(
        unwrapped, txp.hw_rate, txp.bw, txp.no_ack, txp.gi_ltf) : std::nullopt;
    std::array<uint8_t, 64> unicast_wd{};
    if (explicit_noack) rtw89::fill_txdesc_v2(*explicit_noack, unicast_wd.data());
    check(explicit_noack && !explicit_noack->is_bmc &&
              rtw89::read_le32(unicast_wd.data() + 24) == 0x1000u &&
              rtw89::read_le32(unicast_wd.data() + 32) == 0x00410400u &&
              (rtw89::read_le32(unicast_wd.data() + 36) & rtw89::kBeTxdInfo1NavUseHdr) != 0 &&
              rtw89::read_le32(unicast_wd.data() + 48) == 0,
          "unicast radiotap NOACK keeps Duration/ID and selects a single attempt without RTS");

    std::array<uint8_t, 44> vht_tx{0, 0, 20, 0, 0, 0, 0x20, 0, 0x40, 0, 0, 4, 0x82};
    vht_tx[20] = 0x08;
    check(rtw89::radiotap::parse_tx_radiotap(vht_tx, unwrapped, txp) &&
              txp.bw == 2 && txp.hw_rate == rtw89::HwRateV1::VhtNss2Mcs0 + 8,
          "radiotap TX reads the VHT bandwidth-known bit and MCS/NSS");
    vht_tx[8] = 0x04; vht_tx[10] = 4;
    check(rtw89::radiotap::parse_tx_radiotap(vht_tx, unwrapped, txp) && txp.bw == 0 &&
              txp.gi_ltf == 1,
          "radiotap VHT short GI is independent of the bandwidth-known bit");
    vht_tx[8] = 0x44; vht_tx[11] = 6; // Primary 40 MHz upper segment of an 80 MHz channel.
    check(rtw89::radiotap::parse_tx_radiotap(vht_tx, unwrapped, txp) && txp.bw == 1 &&
              txp.matches_primary(2, 2) && !txp.matches_primary(2, 0),
          "VHT injection honors the requested sideband within the active primary");
    vht_tx[11] = 11;
    check(!rtw89::radiotap::parse_tx_radiotap(vht_tx, unwrapped, txp),
          "VHT injection rejects 160 MHz");
    std::array<uint8_t, 35> ht_tx{0, 0, 11, 0, 0, 0, 8, 0, 7, 5, 15, 0x08};
    check(rtw89::radiotap::parse_tx_radiotap(ht_tx, unwrapped, txp) &&
              txp.hw_rate == rtw89::HwRateV1::HtMcs0 + 15 && txp.bw == 1 && txp.gi_ltf == 1,
          "radiotap HT parses two-stream MCS 15 with HT40 and short GI");
    owl_tx[7] = 0x80;
    check(!rtw89::radiotap::parse_tx_radiotap(owl_tx, unwrapped, txp),
          "radiotap TX rejects a truncated extended present bitmap");

    std::vector<uint8_t> batch;
    const auto mpdu = rtw89::radiotap::strip_fcs(std::span(tx_wire).subspan(14), true);
    rtw89::radiotap::append_rx_wire(mpdu, -45, 149, batch);
    const std::array<uint8_t, 22> expected_headers{
        2, 0, 0, 0, 38, 0, 0, 0, // RADIO_LINK_RX and payload length
        0, 0, 14, 0, 0x28, 0, 0, 0, 0x71, 0x16, 0, 1, 0xd3, 0 // 5745 MHz, 5 GHz, -45 dBm
    };
    check(batch.size() == expected_headers.size() + 24 &&
              std::ranges::equal(expected_headers, std::span(batch).first(expected_headers.size())) &&
              std::ranges::equal(mpdu, std::span(batch).subspan(expected_headers.size())),
          "radiotap RX writes the exact RADIO_LINK_RX header and MPDU without FCS");
    const std::vector<uint8_t> too_long(rtw89::radiotap::kAwdldMaxFrame);
    rtw89::radiotap::append_rx_wire(too_long, -45, 149, batch);
    check(batch.size() == expected_headers.size() + 24,
          "radiotap RX keeps oversized frames out of the awdld shared ring");
  }

  {
    const auto frames = rtw89::build_loopback_frames();
    constexpr std::array<size_t, 5> lengths{302, 116, 450, 120, 120};
    constexpr std::array<rtw89::MacAddress, 5> receivers{{
        {0xff, 0xff, 0xff, 0xff, 0xff, 0xff}, {0x33, 0x33, 0, 0, 0, 0xfb},
        {0x33, 0x33, 0, 0, 0, 0xfb}, {0x8a, 0x69, 0xda, 0x88, 0xcf, 0xa1},
        {0x02, 0x11, 0x22, 0x33, 0x44, 0x55}}};
    constexpr rtw89::MacAddress source{0x02, 0x11, 0x22, 0x33, 0x44, 0x55};
    constexpr rtw89::MacAddress peer{0x8a, 0x69, 0xda, 0x88, 0xcf, 0xa1};
    constexpr std::array<uint8_t, 8> action{0x7f, 0x00, 0x17, 0xf2, 0x08, 0x10, 0x03, 0};
    constexpr std::array<uint8_t, 16> llc{0xaa, 0xaa, 0x03, 0x00, 0x17, 0xf2, 0x08, 0,
                                          0x03, 0x04, 0x13, 0, 0, 0, 0x86, 0xdd};
    const auto rebuilt = rtw89::build_loopback_frames();
    static_assert(frames.size() == lengths.size());
    for (size_t i = 0; i < frames.size(); ++i) {
      const bool self_addressed = i == 4;
      const auto mpdu = std::span(frames[i].mpdu);
      const auto addr = rtw89::wifi_addresses(mpdu);
      const auto header = i == 0 ? std::span<const uint8_t>(action) : std::span<const uint8_t>(llc);
      const auto tx = rtw89::build_tx_mpdu_desc(mpdu, rtw89::HwRateV1::Ofdm12, 0, true);
      check(mpdu.size() == lengths[i] && addr && addr->receiver == receivers[i] &&
                addr->source == (self_addressed ? peer : source) && addr->bssid == rtw89::kAwdlBssid &&
                frames[i].require_addr1_match == self_addressed &&
                mpdu[0] == (i == 0 ? 0xd0 : 0x08) && mpdu[1] == 0 &&
                std::ranges::equal(header, mpdu.subspan(24, header.size())) &&
                frames[i].mpdu == rebuilt[i].mpdu && tx && tx->no_ack &&
                tx->pkt_size == lengths[i] && tx->ch_dma == (i == 0 ? 8 : 0),
            self_addressed ? "fifth loopback MPDU uses the spoof MAC as A1, peer as A2, and requires hardware A1 match"
                           : "loopback MPDU has the requested AWDL header, size, TX channel and no-ACK policy");
      check(rtw89::matches_loopback_frame(mpdu.first(24)) == !self_addressed &&
                rtw89::matches_loopback_frame(mpdu.subspan(24)) &&
                !rtw89::matches_loopback_frame(std::array<uint8_t, 24>{}),
            self_addressed ? "fifth loopback sample can be identified by its payload with a peer A2"
                           : "loopback RX can match either A2 or the payload signature alone");
    }
    constexpr std::array<uint8_t, 4> expected{0x00, 0x08, 0x13, 0xff};
    constexpr std::array<uint8_t, 3> actual{0x00, 0xa1, 0x13};
    std::ostringstream exact, shortened, extended;
    check(rtw89::write_mpdu_diff(exact, expected, expected) && exact.str() == "EXACT MATCH",
          "MPDU diff reports an exact match");
    check(!rtw89::write_mpdu_diff(shortened, expected, actual) &&
              shortened.str().find("[1 expected=0x08 actual=0xa1]") != std::string::npos &&
              shortened.str().find("[3 expected=0xff actual=<missing>]") != std::string::npos &&
              !rtw89::write_mpdu_diff(extended, actual, expected) &&
              extended.str().find("[3 expected=<missing> actual=0xff]") != std::string::npos,
          "MPDU diff reports changed, missing and extra bytes with exact offsets");
    auto rewritten_duration = frames[0].mpdu;
    rewritten_duration[2] = 0x30;
    std::ostringstream duration_diff;
    check(!rtw89::write_mpdu_diff(duration_diff, frames[0].mpdu, rewritten_duration) &&
              duration_diff.str().find("[2 expected=0x00 actual=0x30]") != std::string::npos,
          "loopback diff identifies the CMAC Duration/ID rewrite at offset 2");
  }

  std::cout << (failures == 0 ? "rtw89 hardware packing selftest: PASS\n"
                              : "rtw89 hardware packing selftest: FAIL\n");
  return failures == 0 ? 0 : 1;
}

} // namespace

int main(int argc, char **argv) {
  std::filesystem::path directory = "third_party/linux-firmware-rtw8922a";
  for (int i = 1; i + 1 < argc; ++i) {
    if (std::string(argv[i]) == "--fw-dir") {
      directory = argv[i + 1];
      break;
    }
  }
  if (argc == 2 && argv[1][0] != '-') {
    directory = argv[1];
  }
  if (rtw89::run_firmware_selftest(directory) != 0) return 1;
  return run_hardware_packing_selftest(directory);
}
