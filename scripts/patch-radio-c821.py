# Applies windrop's RTL8821CE (10EC:C821) PCIe support to the pinned devourer
# sources before they are built (upstream/devourer, the commit fetch-deps.ps1
# pins). Usage: python patch-radio-c821.py <winawdl folder>
#
# RTL8821CE is Jaguar2 (rtl8821c, chip-id 0x09, 1T1R, Wi-Fi 5/ac) on the 88xx
# buffer-descriptor DMA plane. devourer already has its HAL/PHY/RF and the
# chip-id dispatch (WiFiDriver -> RtlJaguar2Device C8821C), and windrop already
# enables DEVOURER_JAGUAR2_8821C for the USB sibling and ports the 88xx plane to
# Windows for RTL8822CE. The one thing missing is letting that plane be selected
# on Windows for 8821C as well:
#
# - the Windows DEVOURER_PCIE gate accepts a Jaguar2/8821C build;
# - PcieDma88xx is compiled for Windows+8821C (not only non-Windows);
# - PcieTransport exposes the 88xx plane for Windows+8821C.
#
# select_dma_plane() then takes its existing default branch for 10EC:C821 and
# the device's own chip-id from config space; no new PCI-ID constant is needed.
# The 8852, 8822C and USB 8821C paths are untouched.
#
# Idempotent. Run after patch-radio-c822.py, patch-radio-win10.py and
# patch-radio-8821cu.py, which edit the same files. Exits non-zero when the
# source no longer matches, so a dependency bump cannot silently lose the port.

import pathlib
import sys

if len(sys.argv) != 2:
    print('Usage: python patch-radio-c821.py <winawdl folder>', file=sys.stderr)
    sys.exit(2)

root = pathlib.Path(sys.argv[1])
dev = root / 'upstream' / 'devourer'

CMAKE = dev / 'CMakeLists.txt'
TRANSPORT = dev / 'src' / 'PcieTransport.cpp'


def read(path):
    with open(path, encoding='utf-8', newline='') as f:
        text = f.read()
    eol = '\r\n' if '\r\n' in text else '\n'
    return text.replace('\r\n', '\n'), eol


def write(path, text, eol):
    with open(path, 'w', encoding='utf-8', newline='') as f:
        f.write(eol.join(text.split('\n')))


def apply(path, old, new, label):
    """Return True if changed, False if already applied, exit on mismatch."""
    text, eol = read(path)
    if new in text:
        print(f'{path.name}: {label} already applied')
        return False
    if text.count(old) != 1:
        sys.exit(f'{path.name}: {label} anchor not found exactly once; '
                 f'update patch-radio-c821.py')
    write(path, text.replace(old, new, 1), eol)
    print(f'{path.name}: {label} applied')
    return True


changed = False

changed |= apply(
    CMAKE,
    '''        if(NOT DEVOURER_KESTREL AND NOT DEVOURER_JAGUAR3_8822C)
            message(FATAL_ERROR
                "DEVOURER_PCIE=ON on Windows requires DEVOURER_KESTREL=ON "
                "(the AX plane) or DEVOURER_JAGUAR3_8822C=ON (the 88xx plane).")
        endif()''',
    '''        if(NOT DEVOURER_KESTREL AND NOT DEVOURER_JAGUAR3_8822C
           AND NOT DEVOURER_JAGUAR2_8821C)
            message(FATAL_ERROR
                "DEVOURER_PCIE=ON on Windows requires DEVOURER_KESTREL=ON "
                "(the AX plane) or a Jaguar2/3 88xx chip "
                "(DEVOURER_JAGUAR2_8821C / DEVOURER_JAGUAR3_8822C).")
        endif()''',
    'Windows PCIe gate accepts Jaguar2 8821C')

changed |= apply(
    CMAKE,
    '''    if((DEVOURER_JAGUAR2_8821C AND NOT WIN32) OR DEVOURER_JAGUAR3_8822C)
        target_sources(devourer PRIVATE src/PcieDma88xx.cpp src/PcieDma88xx.h)
    endif()''',
    '''    if(DEVOURER_JAGUAR2_8821C OR DEVOURER_JAGUAR3_8822C)
        target_sources(devourer PRIVATE src/PcieDma88xx.cpp src/PcieDma88xx.h)
    endif()''',
    'PcieDma88xx compiled for Windows+8821C')

changed |= apply(
    TRANSPORT,
    '''#if (defined(DEVOURER_HAVE_JAGUAR2_8821C) && !defined(_WIN32)) || \\
    defined(DEVOURER_HAVE_JAGUAR3_8822C)
#include "PcieDma88xx.h"
#define DEVOURER_PCIE_HAVE_88XX 1
#endif''',
    '''#if defined(DEVOURER_HAVE_JAGUAR2_8821C) || defined(DEVOURER_HAVE_JAGUAR3_8822C)
#include "PcieDma88xx.h"
#define DEVOURER_PCIE_HAVE_88XX 1
#endif''',
    '88xx plane exposed on Windows+8821C')

print('devourer: RTL8821CE (10EC:C821) Windows PCIe port applied'
      if changed else 'devourer: RTL8821CE Windows PCIe port already present')
