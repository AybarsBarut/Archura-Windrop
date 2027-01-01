#!/usr/bin/env python3
"""Apply the RTL8851BU fixes proven on the Kestrel USB bring-up.

Runs after patch-radio-8851bu-tx-scheduler.py. Kept separate from the base
driver/PHY patch so each correction has a narrow anchor and can be replayed
on a fresh pinned winawdl/devourer checkout. Idempotent.
"""
from __future__ import annotations

import pathlib
import sys


root = pathlib.Path(sys.argv[1])
dev = root / "upstream" / "devourer"
kes = dev / "src" / "kestrel"
radio = root / "radio" / "winawdl_radio.cpp"


def patch(path: pathlib.Path, marker: str, edits: list[tuple[str, str]]) -> None:
    text = path.read_text(encoding="utf-8")
    if marker in text:
        print(f"{path.name}: {marker} already applied")
        return
    for old, new in edits:
        if text.count(old) != 1:
            raise SystemExit(
                f"{path.name}: patch point moved ({text.count(old)}): {old[:100]!r}"
            )
        text = text.replace(old, new)
    path.write_text(text, encoding="utf-8")
    print(f"{path.name}: {marker} applied")


# The 8851B has its own USB2 DLE/HFC page budgets. Inheriting the 8852B
# Turbo row starves WDE/PLE as soon as the first mDNS and TCP exchanges run.
patch(
    kes / "MacRegAx.h",
    "RTL8851BU USB2 SCC HFC",
    [
        (
            "constexpr uint16_t SCC_PLE_MAX[11] = {1040, 0, 32, 48, 43, 13, 208, 0, 62, 14, 24};\n",
            "constexpr uint16_t SCC_PLE_MAX[11] = {1040, 0, 32, 48, 43, 13, 208, 0, 62, 14, 24};\n\n"
            "/* RTL8851BU USB2 NIC-mode DLE row (dle_mem_usb2_8851b, MAC_AX_QTA_SCC). */\n"
            "constexpr uint16_t SCC_WDE_LNK_PAGE_8851B = 162;\n"
            "constexpr uint16_t SCC_WDE_UNLNK_PAGE_8851B = 94;\n"
            "constexpr uint16_t SCC_PLE_LNK_PAGE_8851B = 620;\n"
            "constexpr uint16_t SCC_WDE_QT_HIF_8851B = 152;\n"
            "constexpr uint16_t SCC_WDE_QT_WCPU_8851B = 2;\n"
            "constexpr uint16_t SCC_WDE_QT_CPU_IO_8851B = 8;\n"
            "constexpr uint16_t SCC_PLE_MIN_8851B[11] = {130, 0, 16, 48, 4, 13, 322, 0, 32, 14, 8};\n"
            "constexpr uint16_t SCC_PLE_MAX_8851B[11] = {130, 0, 32, 48, 37, 13, 355, 0, 65, 14, 24};\n",
        ),
        (
            "constexpr uint16_t HFC_NIC_WP_CH811_PREC = 24;\n",
            "constexpr uint16_t HFC_NIC_WP_CH811_PREC = 24;\n\n"
            "/* RTL8851BU USB2 SCC HFC (hfc_chcfg/pubcfg_usb_scc_8851b). */\n"
            "constexpr uint16_t HFC_NIC_CH_MIN_8851B = 18;\n"
            "constexpr uint16_t HFC_NIC_CH_MAX_8851B = 152;\n"
            "constexpr uint16_t HFC_NIC_PUB_G0_8851B = 152;\n"
            "constexpr uint16_t HFC_NIC_PUB_MAX_8851B = 152;\n",
        ),
    ],
)


patch(
    kes / "HalKestrel.cpp",
    "RTL8851BU USB2 NIC-mode DLE quotas",
    [
        (
            "  const bool c = (_variant == ChipVariant::C8852C);\n"
            "  /* The 8852C PCIe SCC row",
            "  /* RTL8851BU USB2 NIC-mode DLE quotas. */\n"
            "  const bool c = (_variant == ChipVariant::C8852C);\n"
            "  const bool b = (_variant == ChipVariant::C8851B);\n"
            "  /* The 8852C PCIe SCC row",
        ),
        (
            "                           : c  ? r::SCC_WDE_LNK_PAGE_8852C\n"
            "                                : r::SCC_WDE_LNK_PAGE;",
            "                           : c  ? r::SCC_WDE_LNK_PAGE_8852C\n"
            "                           : b  ? r::SCC_WDE_LNK_PAGE_8851B\n"
            "                                : r::SCC_WDE_LNK_PAGE;",
        ),
        (
            "                             : c  ? r::SCC_WDE_UNLNK_PAGE_8852C\n"
            "                                  : r::SCC_WDE_UNLNK_PAGE;",
            "                             : c  ? r::SCC_WDE_UNLNK_PAGE_8852C\n"
            "                             : b  ? r::SCC_WDE_UNLNK_PAGE_8851B\n"
            "                                  : r::SCC_WDE_UNLNK_PAGE;",
        ),
        (
            "                           : c  ? r::SCC_PLE_LNK_PAGE_8852C\n"
            "                                : r::SCC_PLE_LNK_PAGE;",
            "                           : c  ? r::SCC_PLE_LNK_PAGE_8852C\n"
            "                           : b  ? r::SCC_PLE_LNK_PAGE_8851B\n"
            "                                : r::SCC_PLE_LNK_PAGE;",
        ),
        (
            "                           : c  ? r::SCC_WDE_QT_HIF_8852C\n"
            "                                : r::SCC_WDE_QT_HIF;",
            "                           : c  ? r::SCC_WDE_QT_HIF_8852C\n"
            "                           : b  ? r::SCC_WDE_QT_HIF_8851B\n"
            "                                : r::SCC_WDE_QT_HIF;",
        ),
        (
            "                            : c  ? r::SCC_WDE_QT_WCPU_8852C\n"
            "                                 : r::SCC_WDE_QT_WCPU;",
            "                            : c  ? r::SCC_WDE_QT_WCPU_8852C\n"
            "                            : b  ? r::SCC_WDE_QT_WCPU_8851B\n"
            "                                 : r::SCC_WDE_QT_WCPU;",
        ),
        (
            "                             : c  ? r::SCC_WDE_QT_CPU_IO_8852C\n"
            "                                  : r::SCC_WDE_QT_CPU_IO;",
            "                             : c  ? r::SCC_WDE_QT_CPU_IO_8852C\n"
            "                             : b  ? r::SCC_WDE_QT_CPU_IO_8851B\n"
            "                                  : r::SCC_WDE_QT_CPU_IO;",
        ),
        (
            "  const int ple_qn = c ? 12 : 11; /* 8852C writes through Q11 (tx_rpt) */\n"
            "  if (c || pb)\n"
            "    _logger->info(\"Kestrel DLE: {} SCC quota = {} (RX-DMA Q6 max {})\",\n"
            "                  c ? \"8852C\" : \"8852B\",\n"
            "                  _pcie ? \"PCIe\" : usb2 ? \"USB2\" : \"USB3\",\n"
            "                  pb ? 229 : pc ? 1199 : usb2 ? 1646 : 178);",
            "  if (b) {\n"
            "    ple_min = r::SCC_PLE_MIN_8851B;\n"
            "    ple_max = r::SCC_PLE_MAX_8851B;\n"
            "  }\n"
            "  const int ple_qn = c ? 12 : 11; /* 8852C writes through Q11 (tx_rpt) */\n"
            "  if (c || pb || b)\n"
            "    _logger->info(\"Kestrel DLE: {} SCC quota = {} (RX-DMA Q6 max {})\",\n"
            "                  c ? \"8852C\" : b ? \"8851B\" : \"8852B\",\n"
            "                  _pcie ? \"PCIe\" : b ? \"USB2\" : usb2 ? \"USB2\" : \"USB3\",\n"
            "                  b ? 355 : pb ? 229 : pc ? 1199 : usb2 ? 1646 : 178);",
        ),
        (
            "  const bool c = (_variant == ChipVariant::C8852C);\n"
            "  const uint16_t fc_ctrl = c ? r::R_AX_HCI_FC_CTRL_V1_NIC : r::R_AX_HCI_FC_CTRL;",
            "  const bool c = (_variant == ChipVariant::C8852C);\n"
            "  const bool b = (_variant == ChipVariant::C8851B);\n"
            "  const uint16_t fc_ctrl = c ? r::R_AX_HCI_FC_CTRL_V1_NIC : r::R_AX_HCI_FC_CTRL;",
        ),
        (
            "                          : c  ? r::HFC_NIC_CH_MIN_8852C\n"
            "                               : r::HFC_NIC_CH_MIN;",
            "                          : c  ? r::HFC_NIC_CH_MIN_8852C\n"
            "                          : b  ? r::HFC_NIC_CH_MIN_8851B\n"
            "                               : r::HFC_NIC_CH_MIN;",
        ),
        (
            "                          : c  ? r::HFC_NIC_CH_MAX_8852C\n"
            "                               : r::HFC_NIC_CH_MAX;",
            "                          : c  ? r::HFC_NIC_CH_MAX_8852C\n"
            "                          : b  ? r::HFC_NIC_CH_MAX_8851B\n"
            "                               : r::HFC_NIC_CH_MAX;",
        ),
        (
            "                          : c  ? r::HFC_NIC_PUB_G0_8852C\n"
            "                               : r::HFC_NIC_PUB_G0;",
            "                          : c  ? r::HFC_NIC_PUB_G0_8852C\n"
            "                          : b  ? r::HFC_NIC_PUB_G0_8851B\n"
            "                               : r::HFC_NIC_PUB_G0;",
        ),
        (
            "                           : c  ? r::HFC_NIC_PUB_MAX_8852C\n"
            "                                : r::HFC_NIC_PUB_MAX;",
            "                           : c  ? r::HFC_NIC_PUB_MAX_8852C\n"
            "                           : b  ? r::HFC_NIC_PUB_MAX_8851B\n"
            "                                : r::HFC_NIC_PUB_MAX;",
        ),
    ],
)


# Vendor h2c_usr_tx_rpt leaves DONE_ACK clear. With bit15 set the 8851B
# firmware rejects the command, so the transmit report/credit loop never starts.
patch(
    kes / "KestrelFw.cpp",
    "h2c_usr_tx_rpt leaves done_ack clear",
    [
        (
            "  /* Stateful vendor H2Cs request completion acknowledgement. Bit15 makes\n"
            "   * command parsing observable through a DONE ACK C2H. 8851B only. */\n"
            "  const bool done_ack = _variant == ChipVariant::C8851B;\n",
            "  /* Vendor h2c_usr_tx_rpt leaves done_ack clear; the 8851B parser\n"
            "   * rejects this command with return=4 when DONE_ACK is set. */\n"
            "  const bool done_ack = _variant == ChipVariant::C8851B &&\n"
            "                        !(h2c_class == r::FWCMD_H2C_CL_FW_OFLD &&\n"
            "                          func == r::FWCMD_H2C_FUNC_USR_TX_RPT);\n",
        ),
    ],
)


patch(
    kes / "RtlKestrelDevice.cpp",
    "BTCCA blocked-WLAN gate cleared",
    [
        (
            "  if (_variant == kestrel::ChipVariant::C8851B)\n"
            "    _hal.coex_mac_init();\n"
            "  if (_variant == kestrel::ChipVariant::C8851B) {",
            "  if (_variant == kestrel::ChipVariant::C8851B)\n"
            "    _hal.coex_mac_init();\n"
            "  if (_variant == kestrel::ChipVariant::C8851B) {\n"
            "    /* The Windows Bluetooth controller keeps BTCCA asserted. With no\n"
            "     * periodic BTC TDMA service yet, that holds every WDE queue while\n"
            "     * WDE/PLE error counters stay zero. BLE yield windows in the AirDrop\n"
            "     * engine give Bluetooth its service time; WLAN must be able to\n"
            "     * contend in the remaining windows. */\n"
            "    uint32_t cca = _device.rtw_read32(0xc340);\n"
            "    cca &= ~static_cast<uint32_t>(kestrel::reg::B_AX_BTCCA_EN);\n"
            "    _device.rtw_write32(0xc340, cca);\n"
            "    _logger->info(\"Kestrel coex 8851B: BTCCA blocked-WLAN gate cleared \"\n"
            "                  \"(CCA_CFG_0=0x{:08x})\", cca);\n"
            "  }\n"
            "  if (_variant == kestrel::ChipVariant::C8851B) {",
        ),
        (
            "  return devourer::tx_caps_for_chains(\n"
            "      2, /*ldpc=*/true, /*sgi=*/true,",
            "  return devourer::tx_caps_for_chains(\n"
            "      _variant == kestrel::ChipVariant::C8851B ? 1 : 2,\n"
            "      /*ldpc=*/true, /*sgi=*/true,",
        ),
        (
            "  c.tx_chains = 2; /* 8852B/8852C are 2T2R */\n"
            "  c.rx_chains = 2;",
            "  c.tx_chains = _variant == kestrel::ChipVariant::C8851B ? 1 : 2;\n"
            "  c.rx_chains = _variant == kestrel::ChipVariant::C8851B ? 1 : 2;",
        ),
        (
            "  if (_variant == kestrel::ChipVariant::C8852C) {\n"
            "    c.chip_name = \"RTL8852C\";",
            "  if (_variant == kestrel::ChipVariant::C8851B) {\n"
            "    c.chip_name = \"RTL8851B\";\n"
            "    c.marketing_names = \"RTL8851BU/RTL8831BU\";\n"
            "    c.chip_id = 0x54; /* R_AX_SYS_CHIPINFO die-id */\n"
            "    c.variant = \"C8851B\";\n"
            "  } else if (_variant == kestrel::ChipVariant::C8852C) {\n"
            "    c.chip_name = \"RTL8852C\";",
        ),
    ],
)


patch(
    dev / "src" / "WiFiDriver.cpp",
    "variant_name",
    [
        (
            "    _logger->info(\"Creating RtlKestrelDevice {} ({:04x}:{:04x})\",\n"
            "                  is_8852b ? \"C8852B\" : \"C8852C\", vid, pid);",
            "    const char *variant_name = *kvariant == kestrel::ChipVariant::C8851B\n"
            "                                   ? \"C8851B\"\n"
            "                                   : is_8852b ? \"C8852B\" : \"C8852C\";\n"
            "    _logger->info(\"Creating RtlKestrelDevice {} ({:04x}:{:04x})\",\n"
            "                  variant_name, vid, pid);",
        ),
    ],
)


# AWDL unicast must be QoS Data even before a block-ack agreement opens.
# 8851BU 1SS: 6M is the safe default for widths <80; at 80 MHz VHT1SS MCS4
# measured 39.2 Mbps on iPhone (MCS0 5.95, 36M 9.1, MCS6/MCS9/HE11/54M/48M fail).
patch(
    radio,
    "chains == 1",
    [
        (
            "  std::vector<DataRate> data_rates;\n",
            "  std::vector<DataRate> data_rates;\n"
            "  /* Unicast goes as QoS Data even with no session open (RTL8851BU). */\n"
            "  bool qos_unicast = false;\n",
        ),
        (
            "    std::vector<uint8_t> numbered;\n"
            "    if (rate.aggregates && outgoing.open_with(station))\n"
            "      numbered = as_qos_data(plain, OutgoingSession::kTid, 0);\n"
            "    if (numbered.empty()) {\n"
            "      rated.insert(rated.end(), plain.begin(), plain.end());\n"
            "      return rated;\n"
            "    }\n"
            "    const uint16_t sequence = *outgoing.number(station);\n"
            "    _next.sequence = sequence;\n"
            "    numbered[kSequenceOffset] = static_cast<uint8_t>(sequence << 4);\n"
            "    numbered[kSequenceOffset + 1] = static_cast<uint8_t>(sequence >> 4);",
            "    /* Every other card keeps plain data frames until a session is open. */\n"
            "    const bool in_session = rate.aggregates && outgoing.open_with(station);\n"
            "    std::vector<uint8_t> numbered;\n"
            "    if (in_session || _session.qos_unicast)\n"
            "      numbered = as_qos_data(plain, OutgoingSession::kTid, 0);\n"
            "    if (numbered.empty()) {\n"
            "      rated.insert(rated.end(), plain.begin(), plain.end());\n"
            "      return rated;\n"
            "    }\n"
            "    if (in_session) {\n"
            "      const uint16_t sequence = *outgoing.number(station);\n"
            "      _next.sequence = sequence;\n"
            "      numbered[kSequenceOffset] = static_cast<uint8_t>(sequence << 4);\n"
            "      numbered[kSequenceOffset + 1] = static_cast<uint8_t>(sequence >> 4);\n"
            "    }",
        ),
        (
            "std::optional<std::vector<DataRate>> data_rates(const std::string &spec,\n"
            "                                                uint8_t width_mhz,\n"
            "                                                bool usb = false) {",
            "std::optional<std::vector<DataRate>> data_rates(const std::string &spec,\n"
            "                                                uint8_t width_mhz,\n"
            "                                                bool usb = false,\n"
            "                                                unsigned chains = 2) {",
        ),
        (
            "  if (usb) {\n"
            "    const char *top = width_mhz == 80 ? \"VHT2SS_MCS7/80/SGI\" : \"MCS7\";",
            "  if (usb) {\n"
            "    const char *top = chains == 1\n"
            "                          ? (width_mhz == 80 ? \"VHT1SS_MCS4/80/SGI\" : \"6M\")\n"
            "                          : (width_mhz == 80 ? \"VHT2SS_MCS7/80/SGI\" : \"MCS7\");",
        ),
        (
            "  session.data_rates =\n"
            "      *data_rates(options->data_rate, options->width_mhz,\n"
            "                  !options->usb_id.empty());",
            "  session.data_rates =\n"
            "      *data_rates(options->data_rate, options->width_mhz,\n"
            "                  !options->usb_id.empty(), options->usb_id == \"0bda:b851\" ? 1u : 2u);\n"
            "  session.qos_unicast = options->usb_id == \"0bda:b851\";",
        ),
    ],
)


# Keep USB submissions bounded. A stuck hardware/coex path must fail a frame
# (TCP can retransmit) instead of parking the radio TX thread forever.
patch(
    dev / "src" / "UsbTransport.cpp",
    "cap_deadline",
    [
        (
            "    constexpr int kMaxInflight = 256;\n"
            "    while (_tx_inflight.load(std::memory_order_relaxed) >= kMaxInflight) {\n"
            "      struct timeval tv {0, 2000};",
            "    constexpr int kMaxInflight = 256;\n"
            "    const bool rtl8851bu = _info.vid == 0x0bda && _info.pid == 0xb851;\n"
            "    const auto cap_deadline = std::chrono::steady_clock::now() +\n"
            "                              std::chrono::seconds(1);\n"
            "    while (_tx_inflight.load(std::memory_order_relaxed) >= kMaxInflight) {\n"
            "      if (rtl8851bu && std::chrono::steady_clock::now() >= cap_deadline) {\n"
            "        _logger->warn(\"USB TX backlog full ({} in flight); dropping caller \"\n"
            "                      \"frame instead of wedging the pipe\", kMaxInflight);\n"
            "        return false;\n"
            "      }\n"
            "      struct timeval tv {0, 2000};",
        ),
    ],
)


print("RTL8851BU runtime fixes complete")
