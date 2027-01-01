#!/usr/bin/env python3
"""Use the firmware-ready RTL8851B TX scheduler update.

Vendor set_hw_sch_tx_en sends FW_OFLD/SCH_TX_EN_PKT after firmware download.
The inherited Kestrel path only touched CTN_TXEN directly (the pre-firmware
branch). Without the firmware pause-bitmap update, TX loads MACID 0 but never
egresses and the PLE pages stop around 480 submissions. Run after the other
RTL8851BU patches. Idempotent.
"""
from __future__ import annotations
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
kes = root / "upstream" / "devourer" / "src" / "kestrel"
mac = kes / "MacRegAx.h"


def patch(path: pathlib.Path, marker: str, edits: list[tuple[str, str]]) -> None:
    text = path.read_text(encoding="utf-8")
    if marker in text:
        print(f"{path.name}: {marker} already applied")
        return
    for old, new in edits:
        if text.count(old) != 1:
            raise SystemExit(f"{path.name}: patch point moved ({text.count(old)}): {old[:90]!r}")
        text = text.replace(old, new, 1)
    path.write_text(text, encoding="utf-8")
    print(f"{path.name}: patch applied")


patch(mac, "FWCMD_H2C_FUNC_SCH_TX_EN_PKT", [(
    "constexpr uint8_t FWCMD_H2C_FUNC_FWROLE_MAINTAIN = 0x4;\n",
    "constexpr uint8_t FWCMD_H2C_FUNC_FWROLE_MAINTAIN = 0x4;\n"
    "/* cmac_tx.c hw_sch_tx_en_h2c_pkt: cat=MAC, class=FW_OFLD, func 0x27.\n"
    " * dword0=queue bitmap, dword1=mask bitmap | band<<16. */\n"
    "constexpr uint8_t FWCMD_H2C_FUNC_SCH_TX_EN_PKT = 0x27;\n",
)])

patch(kes / "KestrelFw.h", "fw_sch_tx_en_pkt", [(
    "  bool enable_fw_log_c2h();\n",
    "  bool enable_fw_log_c2h();\n\n"
    "  /* Firmware-ready scheduler pause-state update (cmac_tx.c). */\n"
    "  bool fw_sch_tx_en_pkt(uint16_t tx_en, uint16_t mask, uint8_t band = 0);\n",
)])

method = r'''bool KestrelFw::fw_sch_tx_en_pkt(uint16_t tx_en, uint16_t mask, uint8_t band) {
  /* hw_sch_tx_en_h2c_pkt: dword0=TX_EN[15:0], dword1=MASK[15:0]|BAND[16]. */
  uint8_t content[8] = {0};
  put_le32(content + 0, tx_en);
  put_le32(content + 4, static_cast<uint32_t>(mask) |
                              ((static_cast<uint32_t>(band) & 1u) << 16));
  const bool ok = send_h2c_cmd(r::FWCMD_H2C_CAT_MAC, r::FWCMD_H2C_CL_FW_OFLD,
                               r::FWCMD_H2C_FUNC_SCH_TX_EN_PKT,
                               content, sizeof(content));
  _logger->info("Kestrel: SCH_TX_EN_PKT (en=0x{:04x} mask=0x{:04x} band={}) -> {}",
                tx_en, mask, band, ok ? "sent" : "FAILED");
  return ok;
}

bool KestrelFw::enable_usr_tx_rpt(uint8_t mode, uint8_t macid, uint8_t port,
'''
patch(kes / "KestrelFw.cpp", "fw_sch_tx_en_pkt", [(
    "bool KestrelFw::enable_usr_tx_rpt(uint8_t mode, uint8_t macid, uint8_t port,\n",
    method,
), (
    "  put_le32(hdr + 4, data_len << r::H2C_HDR_TOTAL_LEN_SH);\n",
    "  /* Stateful vendor H2Cs request completion acknowledgement. Bit15 makes\n"
    "   * command parsing observable through a DONE ACK C2H. 8851B only. */\n"
    "  const bool done_ack = _variant == ChipVariant::C8851B;\n"
    "  put_le32(hdr + 4, (data_len << r::H2C_HDR_TOTAL_LEN_SH) |\n"
    "                         (done_ack ? (1u << 15) : 0u));\n",
)])

patch(kes / "HalKestrel.h", "fw_sch_tx_en_8851b", [(
    "  bool enable_tx_report(uint8_t mode, uint8_t macid = 0, uint8_t port = 0,\n"
    "                        uint32_t period_us = 100000) {\n"
    "    return _fw.enable_usr_tx_rpt(mode, macid, port, period_us);\n"
    "  }\n",
    "  bool enable_tx_report(uint8_t mode, uint8_t macid = 0, uint8_t port = 0,\n"
    "                        uint32_t period_us = 100000) {\n"
    "    return _fw.enable_usr_tx_rpt(mode, macid, port, period_us);\n"
    "  }\n\n"
    "  bool fw_sch_tx_en_8851b(uint16_t tx_en, uint16_t mask, uint8_t band = 0) {\n"
    "    return _fw.fw_sch_tx_en_pkt(tx_en, mask, band);\n"
    "  }\n",
)])

call = ("""  if (_variant == kestrel::ChipVariant::C8851B)
    _hal.coex_mac_init();
""",
        """  if (_variant == kestrel::ChipVariant::C8851B)
    _hal.coex_mac_init();
  if (_variant == kestrel::ChipVariant::C8851B) {
    /* Vendor set_hw_sch_tx_en: once fwdl is ready, the 8851B scheduler's
     * pause bitmap must be updated through hw_sch_tx_en_h2c_pkt. Direct MMIO
     * CTN_TXEN is the pre-firmware branch only. */
    constexpr uint16_t queues = 0x0d0fu; /* BE/BK/VI/VO + MGQ + CPUMGQ + HGQ */
    _hal.fw_sch_tx_en_8851b(queues, queues, 0);
  }
""")
patch(kes / "RtlKestrelDevice.cpp", "fw_sch_tx_en_8851b", [call])

print("RTL8851BU firmware TX scheduler patch complete")

