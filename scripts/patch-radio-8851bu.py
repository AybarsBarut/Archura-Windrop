#!/usr/bin/env python3
"""Integrate the RTL8851BU Wi-Fi 6 die into the Kestrel USB radio.

Run after the existing Realtek patches and after fetch-rtl8851b-fw.ps1 has
materialized the RTL8851B firmware plus Realtek's 8851B halbb/halrf IC sources.
The transport, MAC init and coefficient/AFE envelope are 8852B-compatible; the
BB/RF core, NCTL image, calibration callbacks and power tables are the real
RTL8851B vendor implementation. Idempotent; fails if a patch point moved.
"""
from __future__ import annotations
import pathlib, sys

root = pathlib.Path(sys.argv[1])
dev = root / "upstream" / "devourer"
kes = dev / "src" / "kestrel"
radio = root / "radio" / "winawdl_radio.cpp"
vbb = dev / "hal" / "halbb" / "g6"
vrf = dev / "hal" / "halrf" / "g6"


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


def append_before_final(path: pathlib.Path, marker: str, block: str) -> None:
    text = path.read_text(encoding="utf-8")
    if marker in text:
        print(f"{path.name}: {marker} already applied")
        return
    pos = text.rfind("#endif")
    if pos < 0:
        raise SystemExit(f"{path.name}: final guard missing")
    path.write_text(text[:pos] + block + "\n" + text[pos:], encoding="utf-8")
    print(f"{path.name}: {marker} applied")


# ---- device variant, firmware format and USB dispatch ---------------------
patch(kes / "ChipVariant.h", "C8851B", [(
    "enum class ChipVariant { C8852B, C8852C };",
    "enum class ChipVariant { C8852B = 0, C8852C = 1, C8851B = 2 };",
)])
patch(kes / "KestrelUsbIds.h", "windrop (RTL8851BU)", [(
    "inline constexpr KestrelUsbId kKestrelUsbIds[] = {\n",
    "inline constexpr KestrelUsbId kKestrelUsbIds[] = {\n"
    "    /* windrop (RTL8851BU): die-id 0x54, rtw89-family AX 1SS combo. */\n"
    "    {0x0bda, 0xb851, ChipVariant::C8851B},\n",
)])
patch(kes / "RtlKestrelDevice.h", "v == ChipVariant::C8851B", [(
    "    return (v == ChipVariant::C8852B && die_id == 0x51) ||\n"
    "           (v == ChipVariant::C8852C && die_id == 0x52);",
    "    return (v == ChipVariant::C8852B && die_id == 0x51) ||\n"
    "           (v == ChipVariant::C8851B && die_id == 0x54) ||\n"
    "           (v == ChipVariant::C8852C && die_id == 0x52);",
)])
patch(kes / "KestrelFw.cpp", "windrop (RTL8851BU firmware)", [
    ('#include "SignalStop.h" /* g_devourer_should_stop — set by demo signal handlers */\n',
     '#include "SignalStop.h" /* g_devourer_should_stop — set by demo signal handlers */\n'
     '#include "hal8851b_fw.c" /* windrop (RTL8851BU firmware) */\n'),
    ("      if (_variant == ChipVariant::C8852C && (mssc & 0xff) == 0xff) {\n",
     "      if (_variant == ChipVariant::C8851B) {\n"
     "        /* 8851B keeps the real 960-byte security body + cut signatures. */\n"
     "        sec_sec_len = sec_len;\n"
     "        total_mss_bytes += mssc * r::FWDL_SECURITY_SIGLEN;\n"
     "      } else if (_variant == ChipVariant::C8852C && (mssc & 0xff) == 0xff) {\n"),
    ("      body_len = 2048;\n",
     "      body_len = _variant == ChipVariant::C8851B ? sec_sec_len : 2048;\n"),
    ("#if defined(DEVOURER_HAVE_KESTREL_8852B)\n  if (_variant != ChipVariant::C8852C) {\n",
     "#if defined(DEVOURER_HAVE_KESTREL_8852B)\n"
     "  if (_variant == ChipVariant::C8851B) {\n"
     "    if (cut >= 1) { fw = array_8851b_u2_nicce; len = array_8851b_u2_nicce_len; img = \"8851b_u2_nicce\"; }\n"
     "    else { fw = array_8851b_u1_nicce; len = array_8851b_u1_nicce_len; img = \"8851b_u1_nicce\"; }\n"
     "  } else if (_variant != ChipVariant::C8852C) {\n"),
])
patch(kes / "HalKestrel.cpp", "KESTREL_CHIP_8851B", [(
    "  const kestrel_chip chip = _variant == ChipVariant::C8852C\n"
    "                                ? KESTREL_CHIP_8852C\n"
    "                                : KESTREL_CHIP_8852B;",
    "  const kestrel_chip chip = _variant == ChipVariant::C8851B\n"
    "                                ? KESTREL_CHIP_8851B\n"
    "                                : _variant == ChipVariant::C8852C\n"
    "                                      ? KESTREL_CHIP_8852C : KESTREL_CHIP_8852B;",
)])
patch(radio, "windrop (RTL8851BU USB coex guard)", [(
    "  if (radio->GetAdapterCaps().chip_id == 0x51) {\n    bluetooth.emplace(card, session.for_us);\n",
    "  /* windrop (RTL8851BU USB coex guard): BluetoothGrant needs PCIe MMIO. */\n"
    "  if (radio->GetAdapterCaps().chip_id == 0x51 && card) {\n"
    "    bluetooth.emplace(card, session.for_us);\n",
)])

# ---- build the copied vendor IC implementations --------------------------
patch(dev / "CMakeLists.txt", "vendor/halbb_8851b/*.c", [
    ("    endif()\n    if(DEVOURER_KESTREL_8852C)\n",
     "    endif()\n"
     "    # windrop (RTL8851BU experimental): vendor halbb_8851b/*.c and halrf_8851b/*.c.\n"
     "    file(GLOB _halbb_8851b \"${CMAKE_CURRENT_SOURCE_DIR}/hal/halbb/g6/vendor/halbb_8851b/*.c\")\n"
     "    file(GLOB _halrf_8851b \"${CMAKE_CURRENT_SOURCE_DIR}/hal/halrf/g6/vendor/halrf_8851b/*.c\")\n"
     "    list(APPEND KESTREL_HALBB_C ${_halbb_8851b})\n"
     "    list(APPEND KESTREL_HALRF_C ${_halrf_8851b})\n"
     "    list(APPEND _kestrel_halbb_defs CONFIG_RTL8851B=1 BB_8851B_SUPPORT=1)\n"
     "    list(APPEND _kestrel_halrf_defs CONFIG_RTL8851B=1 RF_8851B_SUPPORT=1)\n\n"
     "    if(DEVOURER_KESTREL_8852C)\n"),
    ("        hal/halbb/g6/vendor/halbb_8852b hal/halbb/g6/vendor/halbb_8852c)\n    # HALBB_DBCC_SUPPORT",
     "        hal/halbb/g6/vendor/halbb_8852b hal/halbb/g6/vendor/halbb_8852c hal/halbb/g6/vendor/halbb_8851b)\n    # HALBB_DBCC_SUPPORT"),
    ("        hal/halrf/g6/vendor/halrf_8852b hal/halrf/g6/vendor/halrf_8852c\n",
     "        hal/halrf/g6/vendor/halrf_8852b hal/halrf/g6/vendor/halrf_8852c hal/halrf/g6/vendor/halrf_8851b\n"),
    ("        hal/halbb/g6/vendor/halbb_8852b hal/halbb/g6/vendor/halbb_8852c)\n    target_compile_definitions(kestrel_halrf",
     "        hal/halbb/g6/vendor/halbb_8852b hal/halbb/g6/vendor/halbb_8852c hal/halbb/g6/vendor/halbb_8851b)\n"
     "    target_compile_definitions(kestrel_halrf"),
])

patch(vbb / "vendor" / "halbb_api.c", "older 8851B API has no ext-LNA", [
    ("\t\thalbb_set_gain_error_8851b(bb, central_ch, band);\n",
     "\t\thalbb_set_gain_error_8851b(bb, central_ch); /* older 8851B API has no ext-LNA band arg */\n"),
    ("\t\thalbb_set_igi_8851b(bb, lna_idx, tia_idx, rxbb_idx);\n",
     "\t\thalbb_set_igi_8851b(bb, lna_idx, tia_idx, rxbb_idx, path);\n"),
])

append_before_final(vbb / "vendor" / "halbb_8851b" / "halbb_8851b_api.c",
    "Kestrel compatibility: optional 8851B hooks", r"""

/* Kestrel compatibility: optional 8851B hooks absent from the standalone drop. */
bool halbb_lps_cmn_info_8851b(struct bb_info *bb) { (void)bb; return false; }
void halbb_agc_fix_gain_8851b(struct bb_info *bb, bool enable) { (void)bb; (void)enable; }
void halbb_agc_tia_shrink_8851b(struct bb_info *bb, bool shrink_en, bool shrink_init) { (void)bb; (void)shrink_en; (void)shrink_init; }
void halbb_agc_step_en_8851b(struct bb_info *bb, bool a, bool b, bool c, bool d) { (void)bb; (void)a; (void)b; (void)c; (void)d; }
void halbb_onepath_bcn_only_8851b(struct bb_info *bb) { (void)bb; }
void halbb_nvar_src_sel_8851b(struct bb_info *bb, bool is_bf) { (void)bb; (void)is_bf; }
""")

# The copied 8851B code predates the unified G6 structs by a few fields.
patch(vbb / "vendor" / "halbb_8851b" / "halbb_8851b_api.c", "bb_cmn_hooker->bb_cfo_trk_cr_i", [
    ("bb->bb_cfo_trk_i.bb_cfo_trk_cr_i", "bb->bb_cmn_hooker->bb_cfo_trk_cr_i"),
    ("bb->bb_ant_div_i.bb_antdiv_cr_i", "bb->bb_cmn_hooker->bb_antdiv_cr_i"),
    ("bb->bb_edcca_i.bb_edcca_cr_i", "bb->bb_cmn_hooker->bb_edcca_cr_i"),
])

patch(vrf / "vendor" / "halrf.c", "halrf_rck_8851b(rf, RF_PATH_A)", [(
    "#ifdef RF_8730A_SUPPORT\n\tcase RF_RTL8730A:\n\t\thalrf_rck_8730a(rf);\n\t\tbreak;\n#endif\n\n\tdefault:",
    "#ifdef RF_8730A_SUPPORT\n\tcase RF_RTL8730A:\n\t\thalrf_rck_8730a(rf);\n\t\tbreak;\n#endif\n"
    "#ifdef RF_8851B_SUPPORT\n\tcase RF_RTL8851B:\n\t\thalrf_rck_8851b(rf, RF_PATH_A);\n\t\tbreak;\n#endif\n\n\tdefault:",
)])

patch(vrf / "vendor" / "halrf_8851b" / "halrf_ops_rtl8851b.c", ".ops_rx_dck = halrf_rx_dck_8851b", [
    (".halrf_ops_rx_dck = halrf_rx_dck_8851b", ".ops_rx_dck = halrf_rx_dck_8851b"),
    (".halrf_ops_do_txgapk = halrf_do_txgapk_8851b", ".ops_do_txgapk = halrf_do_txgapk_8851b"),
    (".halrf_ops_tssi_disable = halrf_tssi_disable_8851b", ".ops_tssi_disable = halrf_tssi_disable_8851b"),
    (".halrf_ops_do_tssi = halrf_do_tssi_8851b", ".ops_do_tssi = halrf_do_tssi_8851b"),
    (".halrf_ops_dpk = halrf_dpk_8851b", ".ops_dpk = halrf_dpk_8851b"),
    (".halrf_ops_dack = halrf_dac_cal_8851b", ".ops_dack = halrf_dac_cal_8851b"),
    (".halrf_ops_lck = halrf_lck_8851b", ".ops_lck = halrf_lck_8851b"),
    (".halrf_ops_lck_tracking = halrf_lck_tracking_8851b", ".ops_lck_tracking = halrf_lck_tracking_8851b"),
    (".halrf_ops_lo_test = halrf_lo_test_8851b", ".ops_lo_test = halrf_lo_test_8851b"),
    (".halrf_config_radio_to_fw = halrf_config_8851b_radio_to_fw", ".ops_config_radio_to_fw = halrf_config_8851b_radio_to_fw"),
    (".halrf_ops_txgapk_w_table_default = halrf_txgapk_write_table_default_8851b", ".ops_txgapk_w_table_default = halrf_txgapk_write_table_default_8851b"),
    (".halrf_ops_txgapk_enable = halrf_txgapk_enable_8851b", ".ops_txgapk_enable = halrf_txgapk_enable_8851b"),
    (".halrf_ops_txgapk_init = halrf_txgapk_init_8851b", ".ops_txgapk_init = halrf_txgapk_init_8851b"),
])
# The marker is the renamed field itself; the helper above only skips after all replacements.
# Ensure a partially renamed tree converges by handling remaining legacy names.
ops_path = vrf / "vendor" / "halrf_8851b" / "halrf_ops_rtl8851b.c"
ops_text = ops_path.read_text(encoding="utf-8")
for suffix, new in [
    ("rx_dck", "ops_rx_dck"), ("do_txgapk", "ops_do_txgapk"),
    ("tssi_disable", "ops_tssi_disable"), ("do_tssi", "ops_do_tssi"),
    ("dpk", "ops_dpk"), ("dack", "ops_dack"), ("lck", "ops_lck"),
    ("lck_tracking", "ops_lck_tracking"), ("lo_test", "ops_lo_test"),
    ("txgapk_w_table_default", "ops_txgapk_w_table_default"),
    ("txgapk_enable", "ops_txgapk_enable"), ("txgapk_init", "ops_txgapk_init"),
]:
    ops_text = ops_text.replace(f".halrf_ops_{suffix} =", f".{new} =")
ops_text = ops_text.replace(".halrf_config_radio_to_fw =", ".ops_config_radio_to_fw =")
ops_path.write_text(ops_text, encoding="utf-8")

patch(vrf / "vendor" / "halrf_8851b" / "halrf_psd_8851b.c", "rf->psd_progress = 1", [
    ("psd_info->psd_progress = 1", "rf->psd_progress = 1"),
    ("psd_info->psd_progress = 0", "rf->psd_progress = 0"),
])
_agp = vrf / "vendor" / "halrf_8851b" / "halrf_set_pwr_table_8851b.c"
_agtext = _agp.read_text(encoding="utf-8")
_agmarker = "ant_gain_2g_oft[halrf_get_regulation_info(rf, BAND_ON_24G)][0]"
if _agmarker in _agtext:
    print(f"{_agp.name}: ant_gain 2D-array indexing already applied")
else:
    for _old, _new in [
        ("pwr->ant_gain_2g_oft[halrf_get_regulation_info(rf, BAND_ON_24G)] *", "pwr->ant_gain_2g_oft[halrf_get_regulation_info(rf, BAND_ON_24G)][0] *"),
        ("pwr->ant_gain_5g_oft[halrf_get_regulation_info(rf, BAND_ON_5G)] *", "pwr->ant_gain_5g_oft[halrf_get_regulation_info(rf, BAND_ON_5G)][0][0] *"),
        ("pwr->ant_gain_6g_oft[halrf_get_regulation_info(rf, BAND_ON_6G)] *", "pwr->ant_gain_6g_oft[halrf_get_regulation_info(rf, BAND_ON_6G)][0][0] *"),
    ]:
        if _agtext.count(_old) != 2:
            raise SystemExit(f"{_agp.name}: ant_gain patch point moved ({_agtext.count(_old)}): {_old[:90]!r}")
        _agtext = _agtext.replace(_old, _new)
    _agp.write_text(_agtext, encoding="utf-8")
    print(f"{_agp.name}: ant_gain 2D-array indexing applied")

append_before_final(vrf / "vendor" / "halrf_8851b" / "halrf_8851b_api.c",
    "Kestrel compatibility callbacks for 8851B power tables", r"""

/* Kestrel compatibility callbacks for 8851B power tables. Devourer programs
 * fixed BB power itself; return a conservative worldwide 14 dBm by-rate target. */
u8 halrf_get_regulation_info(struct rf_info *rf, u8 band) { (void)rf; (void)band; return 0; }
s8 halrf_get_power_by_rate(struct rf_info *rf, enum phl_phy_idx phy, u8 p, u16 r, u8 d, u8 o)
{ (void)rf; (void)phy; (void)p; (void)r; (void)d; (void)o; return 28; }
s8 halrf_get_power_limit_ru(struct rf_info *rf, enum phl_phy_idx phy, u8 p, u16 r, u8 b, u8 t, u8 c)
{ (void)rf; (void)phy; (void)p; (void)r; (void)b; (void)t; (void)c; return 28; }
const char *halrf_get_pw_lmt_regu_type_str_extra(struct rf_info *rf, u8 band) { (void)rf; (void)band; return "WW"; }
void halrf_modify_pwr_table_bitmask(struct rf_info *rf, enum phl_phy_idx p, enum phl_pwr_table t) { (void)rf; (void)p; (void)t; }
bool halrf_pwr_is_minus(struct rf_info *rf, u32 v) { (void)rf; (void)v; return false; }
s32 halrf_show_pwr_table(struct rf_info *rf, u32 v) { (void)rf; return (s32)v; }
void rtw_hal_mac_write_pwr_by_rate_reg(void *h, u8 b) { (void)h; (void)b; }
void rtw_hal_mac_write_pwr_ofst_mode(void *h, enum phl_phy_idx p) { (void)h; (void)p; }
void rtw_hal_mac_write_pwr_limit_reg(void *h, u8 b) { (void)h; (void)b; }
void rtw_hal_mac_write_pwr_limit_rua_reg(void *h, u8 b) { (void)h; (void)b; }
void rtw_hal_bb_set_pow_patten_sharp(void *h, u8 c, bool k, u8 s, enum phl_phy_idx p) { (void)h; (void)c; (void)k; (void)s; (void)p; }
void rtw_hal_bb_set_tx_pow_ref(void *h, enum phl_phy_idx p) { (void)h; (void)p; }
""")

# ---- bridge/chip dispatch ------------------------------------------------
patch(vbb / "shim" / "halbb_bridge.h", "KESTREL_CHIP_8851B = 2", [(
    "  KESTREL_CHIP_8852C = 1,\n};",
    "  KESTREL_CHIP_8852C = 1,\n  KESTREL_CHIP_8851B = 2,\n};",
)])
patch(vbb / "kestrel_halbb_glue.c", "AX 1SS die", [(
    "  if (chip == KESTREL_CHIP_8852B) {\n",
    "  if (chip == KESTREL_CHIP_8851B) {\n"
    "    c->bb.ic_type = BB_RTL8851B;\n"
    "    c->bb.ic_sub_type = 0; /* AX 1SS die has no sub-variant */\n"
    "    c->hal.chip_id = CHIP_WIFI6_8851B;\n"
    "    c->bb.cr_type = BB_CLIENT;\n"
    "    c->bb.rx_path = RF_PATH_A;\n"
    "    c->bb.num_rf_path = 1; c->bb.num_tx_path = 1; c->bb.num_ss = 1;\n"
    "    c->bb.bb0_cr_offset = 0; c->bb.bb_cmn_info_init_ready = true;\n"
    "    br->bb_info = &c->bb; return c;\n"
    "  } else if (chip == KESTREL_CHIP_8852B) {\n",
)])

patch(vrf / "kestrel_halrf_glue.c", "chip == KESTREL_CHIP_8851B ? CHIP_WIFI6_8851B", [(
    "  c->hal.chip_id =\n      chip == KESTREL_CHIP_8852B ? CHIP_WIFI6_8852B : CHIP_WIFI6_8852C;",
    "  c->hal.chip_id = chip == KESTREL_CHIP_8851B ? CHIP_WIFI6_8851B\n"
    "                   : chip == KESTREL_CHIP_8852B ? CHIP_WIFI6_8852B : CHIP_WIFI6_8852C;",
), (
    "  c->rf.ic_type = chip == KESTREL_CHIP_8852B ? RF_RTL8852B : RF_RTL8852C;",
    "  c->rf.ic_type = chip == KESTREL_CHIP_8851B ? RF_RTL8851B\n"
    "                  : chip == KESTREL_CHIP_8852B ? RF_RTL8852B : RF_RTL8852C;",
), (
    "  if (rf->ic_type == RF_RTL8852B) {\n#ifdef RF_8852B_SUPPORT\n    halrf_tssi_get_efuse_8852b(rf, HW_PHY_0);",
    "  if (rf->ic_type == RF_RTL8851B) {\n#ifdef RF_8851B_SUPPORT\n    halrf_tssi_get_efuse_8851b(rf, HW_PHY_0);\n#endif\n"
    "  } else if (rf->ic_type == RF_RTL8852B) {\n#ifdef RF_8852B_SUPPORT\n    halrf_tssi_get_efuse_8852b(rf, HW_PHY_0);",
), (
    "  if (ctx->rf.ic_type == RF_RTL8852B) {\n#ifdef RF_8852B_SUPPORT\n    halrf_dac_cal_8852b",
    "  if (ctx->rf.ic_type == RF_RTL8851B) {\n#ifdef RF_8851B_SUPPORT\n    halrf_dac_cal_8851b(&ctx->rf, force ? true : false);\n#endif\n"
    "  } else if (ctx->rf.ic_type == RF_RTL8852B) {\n#ifdef RF_8852B_SUPPORT\n    halrf_dac_cal_8852b",
), (
    "  if (ctx->rf.ic_type == RF_RTL8852B) {\n#ifdef RF_8852B_SUPPORT\n    halrf_rx_dck_8852b",
    "  if (ctx->rf.ic_type == RF_RTL8851B) {\n#ifdef RF_8851B_SUPPORT\n    halrf_rx_dck_8851b(&ctx->rf, HW_PHY_0, false);\n#endif\n"
    "  } else if (ctx->rf.ic_type == RF_RTL8852B) {\n#ifdef RF_8852B_SUPPORT\n    halrf_rx_dck_8852b",
), (
    "  if (ctx->rf.ic_type == RF_RTL8852B) {\n    /* The core generics",
    "  if (ctx->rf.ic_type == RF_RTL8852B || ctx->rf.ic_type == RF_RTL8851B) {\n    /* The core generics",
), (
    "#ifdef RF_8852C_SUPPORT\n  if (ctx && ctx->rf.ic_type == RF_RTL8852C)\n    halrf_lck_8852c(&ctx->rf);\n#else\n  (void)ctx;\n#endif",
    "#ifdef RF_8852C_SUPPORT\n  if (ctx && ctx->rf.ic_type == RF_RTL8852C)\n    halrf_lck_8852c(&ctx->rf);\n#else\n  (void)ctx;\n#endif\n"
    "#ifdef RF_8851B_SUPPORT\n  if (ctx && ctx->rf.ic_type == RF_RTL8851B)\n    halrf_lck_trigger(&ctx->rf);\n#endif",
), (
    "  if (ctx->rf.ic_type == RF_RTL8852B) {\n#ifdef RF_8852B_SUPPORT\n    ok = halrf_get_efuse_info_8852b",
    "  if (ctx->rf.ic_type == RF_RTL8851B) {\n#ifdef RF_8851B_SUPPORT\n    ok = halrf_get_efuse_info_8851b(&ctx->rf, efuse_map, (enum rtw_efuse_info)id, value, size, autoload);\n#endif\n"
    "  } else if (ctx->rf.ic_type == RF_RTL8852B) {\n#ifdef RF_8852B_SUPPORT\n    ok = halrf_get_efuse_info_8852b",
)])

shim = dev / "hal" / "halbb" / "hal_headers_le.h"
shim_text = shim.read_text(encoding="utf-8")
if "s8 ext_pwr_lmt_2_4g[8]" not in shim_text:
    old = "struct rtw_phl_ext_pwr_lmt_info { u32 _stub[16]; };"
    new = """struct rtw_phl_ext_pwr_lmt_info {
  s8 ext_pwr_lmt_2_4g[8]; s8 ext_pwr_lmt_5g_band1[8]; s8 ext_pwr_lmt_5g_band2[8];
  s8 ext_pwr_lmt_5g_band3[8]; s8 ext_pwr_lmt_5g_band4[8];
  s8 ext_pwr_lmt_ant_2_4g[8]; s8 ext_pwr_lmt_ant_5g_band1[8];
  s8 ext_pwr_lmt_ant_5g_band2[8]; s8 ext_pwr_lmt_ant_5g_band3[8];
  s8 ext_pwr_lmt_ant_5g_band4[8];
};"""
    if shim_text.count(old) != 1:
        raise SystemExit("hal_headers_le.h: ext_pwr_lmt_info moved")
    shim.write_text(shim_text.replace(old, new), encoding="utf-8")
    print("hal_headers_le.h: 8851B power-limit fields added")

print("RTL8851BU native BB/RF + USB patch complete")

