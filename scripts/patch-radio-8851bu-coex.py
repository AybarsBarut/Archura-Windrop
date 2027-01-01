#!/usr/bin/env python3
"""Enable the RTL8851BU shared-antenna Wi-Fi + Bluetooth coexistence state.

Realtek's chip_8851b BTC table selects RTK_MODE + INNER. The inherited Kestrel
init instead forced GNT_WL high / GNT_BT low, which leaves Windows Bluetooth's
advertisement publisher in Waiting while the WLAN daemon runs. This patch is
run after patch-radio-8851bu.py and is idempotent.
"""
from __future__ import annotations
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
kes = root / "upstream" / "devourer" / "src" / "kestrel"


def patch(path: pathlib.Path, marker: str, edits: list[tuple[str, str]]) -> None:
    text = path.read_text(encoding="utf-8")
    if marker in text:
        print(f"{path.name}: {marker} already applied")
        return
    for old, new in edits:
        if text.count(old) != 1:
            raise SystemExit(f"{path.name}: patch point moved ({text.count(old)}): {old[:90]!r}")
        text = text.replace(old, new)
    path.write_text(text, encoding="utf-8")
    print(f"{path.name}: {marker} applied")


patch(kes / "HalKestrel.h", "read_lte(uint32_t offset, uint32_t &val)", [(
    "  bool write_lte(uint32_t offset, uint32_t val); /* LTE-coex indirect write */\n",
    "  bool write_lte(uint32_t offset, uint32_t val); /* LTE-coex indirect write */\n"
    "  bool read_lte(uint32_t offset, uint32_t &val); /* LTE-coex indirect read */\n",
)])

patch(kes / "MacRegAx.h", "R_AX_BTC_BT_COEX_MSK_TABLE", [(
    "constexpr uint32_t B_AX_LTE_MUX_CTRL_PATH = 1u << 26; /* R_AX_LTE_CTRL+3 bit5 rdy */\n",
    "constexpr uint32_t B_AX_LTE_MUX_CTRL_PATH = 1u << 26; /* R_AX_LTE_CTRL+3 bit5 rdy */\n"
    "\n/* Vendor mac_coex_init_8851b and _8852b_init_cfg (coex_8851b.c, btc_8852b.c). */\n"
    "constexpr uint16_t R_AX_LTE_RDATA = 0xDAF8;\n"
    "constexpr uint32_t LTE_READ_CMD = 0x800F0000;\n"
    "constexpr uint16_t R_AX_BT_COEX_CFG_2 = 0xDA34;\n"
    "constexpr uint16_t R_AX_CSR_MODE = 0xDA40;\n"
    "constexpr uint8_t B_AX_STATIS_BT_EN = 1u << 2;\n"
    "constexpr uint8_t B_AX_WL_ACT_MSK = 1u << 3;\n"
    "constexpr uint16_t R_AX_TDMA_MODE = 0xDA4C;\n"
    "constexpr uint8_t B_AX_RTK_BT_ENABLE = 1u << 0;\n"
    "constexpr uint16_t R_AX_BT_COEX_CFG_5 = 0xDA6C;\n"
    "constexpr uint8_t B_AX_BT_RPT_SAMPLE_RATE_MSK = 0x3f;\n"
    "constexpr uint8_t MAC_AX_RTK_RATE_8851B = 5;\n"
    "constexpr uint16_t B_AX_BTCCA_BRK_TXOP_EN = 1u << 9;\n"
    "constexpr uint8_t B_AX_BTMODE_MSK = 0x3 << 6;\n"
    "constexpr uint8_t MAC_AX_BT_MODE_0_3_SH = 6;\n"
    "constexpr uint16_t R_AX_BTC_WL_PRI_MSK = 0xDA10;\n"
    "constexpr uint16_t R_AX_BTC_BREAK_TABLE = 0xDA2C;\n"
    "constexpr uint16_t R_AX_BTC_BT_COEX_MSK_TABLE = 0xDA30;\n"
    "constexpr uint32_t B_BTC_PRI_MASK_TX_RESP = 1u << 3;\n"
    "constexpr uint32_t B_BTC_PTA_WL_PRI_MASK_BCNQ = 1u << 8;\n"
    "constexpr uint8_t R_BTC_RF_BTG_CTRL = 0x02;\n"
    "constexpr uint8_t R_BTC_RF_LUT_EN = 0xEF;\n"
    "constexpr uint8_t R_BTC_RF_LUT_WA = 0x33;\n"
    "constexpr uint8_t R_BTC_RF_LUT_WD0 = 0x3F;\n",
)])

branch = r'''
void HalKestrel::coex_mac_init() {
  if (_variant == ChipVariant::C8851B) {
    /* Realtek chip_8851b BTC table: RTK_MODE + INNER, RFE 4 shared path A. */
    uint8_t mux = _device.rtw_read8(r::R_AX_GPIO_MUXCFG);
    _device.rtw_write8(r::R_AX_GPIO_MUXCFG,
                       static_cast<uint8_t>(mux | r::B_AX_ENBT));
    uint8_t inner = _device.rtw_read8(r::R_AX_GPIO_MUXCFG + 1);
    _device.rtw_write8(r::R_AX_GPIO_MUXCFG + 1,
                       static_cast<uint8_t>((inner & ~(1u << 2)) | (1u << 1)));
    _device.rtw_write8(r::R_AX_BT_COEX_CFG_2 + 1,
                       static_cast<uint8_t>(_device.rtw_read8(r::R_AX_BT_COEX_CFG_2 + 1) | 1u));
    _device.rtw_write8(r::R_AX_CSR_MODE,
                       static_cast<uint8_t>(_device.rtw_read8(r::R_AX_CSR_MODE) |
                                            r::B_AX_STATIS_BT_EN | r::B_AX_WL_ACT_MSK));
    _device.rtw_write8(r::R_AX_CSR_MODE + 2,
                       static_cast<uint8_t>(_device.rtw_read8(r::R_AX_CSR_MODE + 2) | 1u));
    uint16_t cca = _device.rtw_read16(r::R_AX_CCA_CFG_0);
    cca = static_cast<uint16_t>((cca | r::B_AX_BTCCA_EN) & ~r::B_AX_BTCCA_BRK_TXOP_EN);
    _device.rtw_write16(r::R_AX_CCA_CFG_0, cca);
    uint32_t lte = 0;
    if (!read_lte(r::R_AX_LTE_SW_CFG_2, lte)) {
      _logger->error("Kestrel coex 8851B: cannot read LTE SW config");
      return;
    }
    if (!write_lte(r::R_AX_LTE_SW_CFG_2, lte & r::B_AX_WL_RX_CTRL))
      return;
    mux = _device.rtw_read8(r::R_AX_GPIO_MUXCFG);
    mux = static_cast<uint8_t>(mux & ~r::B_AX_BTMODE_MSK); /* BT mode 0..3 */
    _device.rtw_write8(r::R_AX_GPIO_MUXCFG, mux);
    _device.rtw_write8(r::R_AX_TDMA_MODE,
                       static_cast<uint8_t>(_device.rtw_read8(r::R_AX_TDMA_MODE) |
                                            r::B_AX_RTK_BT_ENABLE));
    uint8_t rate = _device.rtw_read8(r::R_AX_BT_COEX_CFG_5);
    rate = static_cast<uint8_t>((rate & ~r::B_AX_BT_RPT_SAMPLE_RATE_MSK) |
                                (r::MAC_AX_RTK_RATE_8851B & r::B_AX_BT_RPT_SAMPLE_RATE_MSK));
    _device.rtw_write8(r::R_AX_BT_COEX_CFG_5, rate);
    _device.rtw_write32(r::R_AX_BTC_BT_COEX_MSK_TABLE,
                        _device.rtw_read32(r::R_AX_BTC_BT_COEX_MSK_TABLE) |
                            r::B_BTC_PRI_MASK_TX_RESP);
    _device.rtw_write32(r::R_AX_BTC_WL_PRI_MSK,
                        _device.rtw_read32(r::R_AX_BTC_WL_PRI_MSK) |
                            r::B_BTC_PTA_WL_PRI_MASK_BCNQ);
    rf_write_dav(0, r::R_BTC_RF_BTG_CTRL, 0);
    rf_write_dav(0, r::R_BTC_RF_LUT_EN, 1u << 17);
    const auto wl_trx_mask = [this](uint8_t group, uint16_t value) {
      if (group > 0) --group;
      group += 3; /* RFE 4: one shared antenna, BTG and WLAN both on path A. */
      rf_write_dav(0, r::R_BTC_RF_LUT_WA, group);
      rf_write_dav(0, r::R_BTC_RF_LUT_WD0, value);
    };
    wl_trx_mask(0, 0x5ff);
    /* No TDMA service yet: the vendor's WL-TX masks here stop WP releases and
     * wedge USB TX. Keep both RF paths open; the PTA still schedules at MAC. */
    wl_trx_mask(3, 0x5ff);
    wl_trx_mask(2, 0x5ff);
    rf_write_dav(0, r::R_BTC_RF_LUT_EN, 0);
    _device.rtw_write32(r::R_AX_BTC_BREAK_TABLE, 0xf0ffffffu);
    _device.rtw_write32(r::R_AX_CSR_MODE,
                        _device.rtw_read32(r::R_AX_CSR_MODE) | 0x10004u);
    _logger->info("Kestrel coex 8851B: RTK_MODE + INNER, shared-antenna RF LUT ready for Bluetooth PTA");
    return;
  }
'''

hal = kes / "HalKestrel.cpp"
text = hal.read_text(encoding="utf-8")
if "Kestrel coex 8851B: RTK_MODE" not in text:
    needle = "void HalKestrel::coex_mac_init() {\n"
    if text.count(needle) != 1:
        raise SystemExit("HalKestrel.cpp: coex_mac_init moved")
    text = text.replace(needle, branch, 1)
    old = ("  _device.rtw_write32(r::R_AX_LTE_WDATA, val);\n"
           "  _device.rtw_write32(r::R_AX_LTE_CTRL, r::LTE_WRITE_CMD | offset);\n"
           "  return true;\n}\n\nvoid HalKestrel::set_host_rpr() {")
    new = ("  _device.rtw_write32(r::R_AX_LTE_WDATA, val);\n"
           "  _device.rtw_write32(r::R_AX_LTE_CTRL, r::LTE_WRITE_CMD | offset);\n"
           "  return true;\n}\n\n"
           "bool HalKestrel::read_lte(uint32_t offset, uint32_t &val) {\n"
           "  for (uint32_t cnt = 1000; cnt != 0; --cnt) {\n"
           "    if (_device.rtw_read8(r::R_AX_LTE_CTRL + 3) & (1u << 5)) break;\n"
           "    delay_us(50);\n"
           "    if (cnt == 1) return false;\n"
           "  }\n"
           "  _device.rtw_write32(r::R_AX_LTE_CTRL, r::LTE_READ_CMD | offset);\n"
           "  val = _device.rtw_read32(r::R_AX_LTE_RDATA);\n"
           "  return true;\n}\n\nvoid HalKestrel::set_host_rpr() {")
    if text.count(old) != 1:
        raise SystemExit("HalKestrel.cpp: write_lte tail moved")
    text = text.replace(old, new, 1)
    hal.write_text(text, encoding="utf-8")
    print("HalKestrel.cpp: RTL8851B shared-antenna PTA init added")

wrapper = root / "radio" / "winawdl_radio.cpp"
wtext = wrapper.read_text(encoding="utf-8")
if 'options->usb_id != "0bda:b851"' not in wtext:
    old = "  config.debug.kestrel_cca_on = true;\n"
    new = ("  config.debug.kestrel_cca_on = options->usb_id != \"0bda:b851\";\n"
           "  /* RTL8851BU: its single-path CCA/EDCCA has not been shown to clear after\n"
           "     calibration. With the gates on, TX loads macid 0 but never egresses. */\n")
    if wtext.count(old) != 1:
        raise SystemExit("winawdl_radio.cpp: CCA policy patch point moved")
    wrapper.write_text(wtext.replace(old, new, 1), encoding="utf-8")
    print("winawdl_radio.cpp: RTL8851BU carrier-sense TX disabled")

patch(kes / "RtlKestrelDevice.cpp",
      "mac_coex_init_8851b is part of the vendor's BTC notification", [(
    "  if (_cfg.tuning.disable_cca)\n    SetCcaMode(true);\n",
    "  if (_cfg.tuning.disable_cca)\n    SetCcaMode(true);\n"
    "  /* mac_coex_init_8851b is part of the vendor's BTC notification after MAC,\n"
    "   * BB and RF are ready. Scheduler setup above clears CCA_CFG_0 (including\n"
    "   * BTCCA), so restore the shared-antenna PTA state after that write. */\n"
    "  if (_variant == kestrel::ChipVariant::C8851B)\n    _hal.coex_mac_init();\n",
)])

print("RTL8851BU Bluetooth coexistence patch complete")

