# Enables the Realtek RTL8821CU (0BDA:C820) and RTL8811CU (0BDA:C811), Jaguar2 C8821C, in the RTL
# radio daemon. Runs AFTER patch-radio-rtl.py / patch-radio-usb.py /
# patch-radio-c822.py / patch-radio-win10.py in build-radio-rtl.ps1.
#
# - radio/CMakeLists.txt: DEVOURER_JAGUAR2_8821C is forced OFF for every chip
#   the PCIe-only daemon does not build. devourer's WiFiDriver::CreateRadio
#   already dispatches chip-id 0x09 (read from SYS_CFG2) to RtlJaguar2Device
#   with ChipVariant::C8821C; enabling the chip is what compiles that path in.
# - devourer fixes carried over from DropBridge's RTL8821CU bring-up
#   (https://github.com/ndpyzwy-0w0/DropBridge; its devourer patch is GPL-2.0;
#   see docs/CREDITS.md) (scripts/patches/devourer-8821cu.patch): DLFW
#   firmware-boot poll budget
#   250 ms -> 1 s (the 8821CU MCU occasionally reports later and a timeout
#   costs a full re-download), power-tracking channel/band selector update on
#   retune, and an optional firmware FastRetune completion check
#   (DeviceConfig.tuning.fastretune_wait_ms; 0 keeps the upstream path).
#
# Idempotent; exits with an error when the anchors moved.
import pathlib
import subprocess
import sys

NL = chr(10)
root = pathlib.Path(sys.argv[1])
repo = pathlib.Path(__file__).resolve().parent
cmake = root / 'radio' / 'CMakeLists.txt'
text = cmake.read_text(encoding='utf-8')
ANCHOR = 'set(DEVOURER_KESTREL_8852C ON CACHE BOOL "" FORCE)'
LINE = 'set(DEVOURER_JAGUAR2_8821C ON CACHE BOOL "" FORCE)'
if LINE in text:
    print('radio/CMakeLists.txt: DEVOURER_JAGUAR2_8821C already enabled')
else:
    if text.count(ANCHOR) != 1:
        sys.exit('radio/CMakeLists.txt: KESTREL options moved; update patch-radio-8821cu.py')
    text = text.replace(ANCHOR, ANCHOR + NL + LINE, 1)
    cmake.write_text(text, encoding='utf-8')
    print('radio/CMakeLists.txt: enabled DEVOURER_JAGUAR2_8821C for RTL8821CU')

devourer = root / 'upstream' / 'devourer'
marker = devourer / 'src' / 'ChannelSwitchCompletion.h'
if marker.exists():
    print('devourer: RTL8821CU bring-up fixes already applied')
else:
    patch = repo / 'patches' / 'devourer-8821cu.patch'
    if not patch.exists():
        sys.exit('devourer patch missing: ' + str(patch))
    env = dict(__import__('os').environ)
    env['GIT_CEILING_DIRECTORIES'] = str(devourer.parent.resolve())
    check = subprocess.run(['git', '-C', str(devourer), 'apply', '--check', str(patch)],
                           capture_output=True, text=True, env=env)
    if check.returncode != 0:
        sys.exit('devourer patch does not apply: ' + (check.stderr or check.stdout))
    done = subprocess.run(['git', '-C', str(devourer), 'apply', str(patch)],
                          capture_output=True, text=True, env=env)
    if done.returncode != 0:
        sys.exit('devourer patch failed: ' + (done.stderr or done.stdout))
    print('devourer: applied RTL8821CU bring-up fixes (DLFW poll budget, power tracking, FastRetune completion)')
# winawdl_radio.cpp: the --usb gate added by patch-radio-usb.py accepts only the
# Kestrel PID table. RTL8821CU / RTL8811CU (0bda:c820 / 0bda:c811, Jaguar2 C8821C) are dispatched by
# devourer's WiFiDriver::CreateRadio from the SYS_CFG2 chip-id, so let those two
# ids through as well (other USB ids still get the clear refusal).
radio = root / 'radio' / 'winawdl_radio.cpp'
rtext = radio.read_text(encoding='utf-8')
GATE_OLD = (
    '    if (std::sscanf(options->usb_id.c_str(), "%hx:%hx", &vid, &pid) != 2 ||' + NL +
    '        !kestrel::variant_for_usb_id(vid, pid)) {' + NL +
    '      logger->error("radio: --usb {} is not a Kestrel USB vid:pid",' + NL +
    '                    options->usb_id);' + NL +
    '      return 2;' + NL +
    '    }' + NL
)
GATE_NEW = (
    '    if (std::sscanf(options->usb_id.c_str(), "%hx:%hx", &vid, &pid) != 2) {' + NL +
    '      logger->error("radio: --usb {} is not a vid:pid", options->usb_id);' + NL +
    '      return 2;' + NL +
    '    }' + NL +
    '    /* windrop (RTL8821CU/RTL8811CU): Kestrel ids keep their PID-first gate; the 8821C' + NL +
    '     * ids (0bda:c820 RTL8821CU, 0bda:c811 RTL8811CU; Jaguar2 C8821C) are dispatched' + NL +
    '     * by WiFiDriver::CreateRadio from the SYS_CFG2 chip-id, like the 88xx PCIe chips. */' + NL +
    '    if (!kestrel::variant_for_usb_id(vid, pid) && !(vid == 0x0bda && (pid == 0xc820 || pid == 0xc811))) {' + NL +
    '      logger->error("radio: --usb {} is not a supported USB vid:pid (Kestrel, or RTL8821CU/RTL8811CU 0bda:c820/c811)",' + NL +
    '                    options->usb_id);' + NL +
    '      return 2;' + NL +
    '    }' + NL
)
if 'pid == 0xc811' in rtext:
    print('winawdl_radio.cpp: RTL8821CU/RTL8811CU USB gate already open')
elif 'not a supported USB vid:pid' in rtext:
    # Already patched by the earlier c820-only version of this script: widen the gate.
    old_gate = '!(vid == 0x0bda && pid == 0xc820)'
    if rtext.count(old_gate) != 1:
        sys.exit('winawdl_radio.cpp: c820-only USB gate moved; update patch-radio-8821cu.py')
    rtext = rtext.replace(old_gate, '!(vid == 0x0bda && (pid == 0xc820 || pid == 0xc811))')
    rtext = rtext.replace('(Kestrel, or RTL8821CU 0bda:c820)', '(Kestrel, or RTL8821CU/RTL8811CU 0bda:c820/c811)')
    radio.write_text(rtext, encoding='utf-8')
    print('winawdl_radio.cpp: --usb gate widened to the RTL8811CU (0bda:c811)')
else:
    if rtext.count(GATE_OLD) != 1:
        sys.exit('winawdl_radio.cpp: --usb gate moved; update patch-radio-8821cu.py')
    rtext = rtext.replace(GATE_OLD, GATE_NEW, 1)
    rtext = rtext.replace('--usb vid:pid drives a Kestrel USB adapter through', '--usb vid:pid drives a USB adapter (Kestrel or RTL8821CU) through', 1)
    radio.write_text(rtext, encoding='utf-8')
    print('winawdl_radio.cpp: --usb accepts RTL8821CU (0bda:c820)')
