#!/usr/bin/env python3
"""Complete the RTL8851BU CCTL initialization before TX.

Realtek's mac_init_cctl_info_8851b writes the whole per-MACID control table.
The inherited Kestrel code performed a partial RMW copied from 8852B work,
leaving the 8851B lowest data/RTS rates, response reference rate, B/C/D path
maps, nominal packet padding and CSI defaults at zero. Run after the base
RTL8851BU patch. Idempotent.
"""
from __future__ import annotations
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
path = root / "upstream" / "devourer" / "src" / "kestrel" / "KestrelFw.cpp"
text = path.read_text(encoding="utf-8")
marker = "mac_init_cctl_info_8851b fills the whole cctl entry"
if marker in text:
    print("KestrelFw.cpp: RTL8851B full CCTL init already applied")
    sys.exit(0)

edits = [
    (
        "      r::FWCMD_H2C_CCTRL_MGQ_RPT_EN | r::FWCMD_H2C_CCTRL_ACQ_RPT_EN;\n"
        "  put_le32(c + 4, dw1);\n",
        "      r::FWCMD_H2C_CCTRL_MGQ_RPT_EN | r::FWCMD_H2C_CCTRL_ACQ_RPT_EN;\n"
        "  put_le32(c + 4, dw1);\n"
        "  if (_variant == ChipVariant::C8851B) {\n"
        "    /* mac_init_cctl_info_8851b fills the whole cctl entry (mask=all-ones),\n"
        "     * unlike the minimal 8852B RMW inherited above. In particular the lowest\n"
        "     * data/RTS rates, response reference rate, all four TX-path maps and the\n"
        "     * nominal 16-us padding were zero under the partial update. Keep those\n"
        "     * vendor defaults and layer the forced-rate/report fields on top. */\n"
        "    put_le32(c + 8, 0x04u | (0x0au << 16) | (0x04u << 28)); /* data+RTS rates */\n"
        "  }\n",
    ),
    (
        "  put_le32(c + 24, dw6);\n",
        "  put_le32(c + 24,\n"
        "           dw6 | (_variant == ChipVariant::C8851B\n"
        "                      ? 0x0bu | (1u << 22) | (2u << 24) | (3u << 26)\n"
        "                      : 0u));\n",
    ),
    (
        "  put_le32(c + 28, dw7);\n",
        "  put_le32(c + 28,\n"
        "           dw7 | (_variant == ChipVariant::C8851B\n"
        "                      ? (2u << 20) | (2u << 22) | (2u << 30)\n"
        "                      : 0u));\n"
        "  if (_variant == ChipVariant::C8851B) {\n"
        "    /* mac_init_cctl_info_8851b CSI defaults: nc=1, nr=1, cb=1,\n"
        "     * csi_para_en=1, csi_fix_rate=OFDM54. csi_txbf_en remains disabled. */\n"
        "    put_le32(c + 32, 1u | (1u << 3) | (1u << 8) | (1u << 15) | (0x0bu << 16));\n"
        "  }\n",
    ),
    (
        "  put_le32(c + 60 /* dword15 <- dword7 */,\n"
        "           sw(r::FWCMD_H2C_CCTRL_ADDR_CAM_INDEX_MSK,\n"
        "              r::FWCMD_H2C_CCTRL_ADDR_CAM_INDEX_MSK,\n"
        "              r::FWCMD_H2C_CCTRL_ADDR_CAM_INDEX_SH));\n",
        "  put_le32(c + 60 /* dword15 <- dword7 */,\n"
        "           sw(r::FWCMD_H2C_CCTRL_ADDR_CAM_INDEX_MSK,\n"
        "              r::FWCMD_H2C_CCTRL_ADDR_CAM_INDEX_MSK,\n"
        "              r::FWCMD_H2C_CCTRL_ADDR_CAM_INDEX_SH));\n"
        "  if (_variant == ChipVariant::C8851B) {\n"
        "    /* Vendor initializes the table with mask = all-ones across all 8 CCTL\n"
        "     * dwords. Full masks also clear stale fields left by an earlier role. */\n"
        "    for (uint8_t off = 36; off <= 64; off += 4)\n"
        "      put_le32(c + off, 0xffffffffu);\n"
        "  }\n",
    ),
]
for old, new in edits:
    if text.count(old) != 1:
        raise SystemExit(f"KestrelFw.cpp: patch point moved ({text.count(old)}): {old[:80]!r}")
    text = text.replace(old, new, 1)
path.write_text(text, encoding="utf-8")
print("KestrelFw.cpp: RTL8851B full CCTL init applied")

