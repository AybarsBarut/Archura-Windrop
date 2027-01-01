# SPDX-License-Identifier: GPL-3.0-only
"""windrop's stand-in for anDrop's engine module.

anDrop's Huawei runtime imports a few helpers from its engine and starts
`python engine.py --huawei-send ...` for each outgoing transfer. This file
provides those helpers and that entry point, nothing else of anDrop's engine.
"""
import os
import sys
from pathlib import Path


def use_chinese():
    lang = os.environ.get('WINDROP_LANG')
    if lang:
        return lang.startswith('zh')
    if sys.platform != 'win32':
        return False
    import ctypes
    return ctypes.windll.kernel32.GetUserDefaultUILanguage() & 0x3FF == 0x04


def t(english, chinese):
    return chinese if use_chinese() else english


class TransferError(Exception):
    pass


def transfer_error_detail(error, receiving=False):
    if isinstance(error, TransferError):
        return str(error)
    if isinstance(error, OSError) and getattr(error, 'errno', None) == 28:
        return t('Not enough disk space.', '磁盘空间不足。')
    return t('Huawei Share transfer failed.', '华为分享传输失败。')


if __name__ == '__main__' and len(sys.argv) > 1 and sys.argv[1] == '--huawei-send':
    here = Path(__file__).resolve().parent          # androp/Sources (with these shims)
    root = here.parents[1]                          # huaweishare: bridge and win_compat
    # This child starts with a fresh sys.path. Use the same lookup order as the bridge.
    for p in (str(root.parent / 'pydeps'), str(root), str(here)):
        if p not in sys.path:
            sys.path.insert(0, p)
    import win_compat
    win_compat.apply()
    import huawei_runtime
    win_compat.patch_runtime(huawei_runtime)
    # The probe saves its state even on failure. Read it before the parent
    # removes the per-transfer directory when this child exits.
    output = next((value for opt, value in zip(sys.argv, sys.argv[1:]) if opt == '--output'), None)
    try:
        huawei_runtime.send_worker()
    finally:
        if output:
            win_compat.log_send_result(Path(output))
