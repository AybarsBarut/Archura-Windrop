# SPDX-License-Identifier: GPL-3.0-only
"""windrop's stand-in for anDrop's received_files (Windows Mark-of-the-Web)."""
import os


def mark_download(path):
    """Writes Zone.Identifier (ZoneId=3) on NTFS so Windows SmartScreen/Protected View apply."""
    if not path or os.name != 'nt':
        return None
    try:
        if os.path.isfile(path) and not os.path.islink(path):
            with open(f'{path}:Zone.Identifier', 'w', encoding='ascii', newline='') as f:
                f.write('[ZoneTransfer]\r\nZoneId=3\r\n')
    except OSError:
        pass
    return None
