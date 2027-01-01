#!/usr/bin/env python3
"""Populate the RTL8851BU WD checksum field on USB transmit descriptors.

Vendor mac_wd_checksum_8851b XORs all 16-bit words of the 48-byte
WD body + WD info and stores the result in dword4[15:0]. The inherited
Kestrel descriptor builders leave dword4 zero. Run after the CCTL patch.
Idempotent.
"""
from __future__ import annotations
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
path = root / "upstream" / "devourer" / "src" / "kestrel" / "RtlKestrelDevice.cpp"
text = path.read_text(encoding="utf-8")
marker = "mac_wd_checksum_8851b: XOR every little-endian 16-bit word"
if marker in text:
    print("RtlKestrelDevice.cpp: RTL8851BU WD checksum already applied")
    sys.exit(0)
old = ("  if (use_data_q)\n    ep = _tx_data_q;\n")
new = old + """  if (_variant == kestrel::ChipVariant::C8851B && buf.size() >= 48) {
    /* mac_wd_checksum_8851b: XOR every little-endian 16-bit word of the
     * 48-byte WD body + info, then place the result in dword4[15:0]. dword4
     * is zero in both builders, so it contributes nothing before the result
     * is written. The vendor calls this when wd_checksum_en is set. */
    uint16_t wd_sum = 0;
    for (size_t i = 0; i < 48; i += 2)
      wd_sum ^= static_cast<uint16_t>(buf[i] | (buf[i + 1] << 8));
    buf[16] = static_cast<uint8_t>(wd_sum);
    buf[17] = static_cast<uint8_t>(wd_sum >> 8);
  }
"""
if text.count(old) != 1:
    raise SystemExit(f"RtlKestrelDevice.cpp: descriptor send point moved ({text.count(old)})")
path.write_text(text.replace(old, new, 1), encoding="utf-8")
print("RtlKestrelDevice.cpp: RTL8851BU WD checksum applied")

