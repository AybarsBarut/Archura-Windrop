# Uninstall and restore Windows Wi-Fi

[简体中文](Uninstall-and-Restore-Wi-Fi) · English

There are three levels of giving the card back to Windows, from lightest to heaviest:

| What you want | How | Is windrop still there? |
|---|---|---|
| Use Windows' Wi-Fi for a while | Tray or Settings → **Networking mode** → **AirDrop off** (or **AirDrop only when sharing**) | Yes; switch back any time |
| Something's wrong; force the card back to Windows | Start menu → **windrop - restore Windows Wi-Fi** | Yes, but its service is turned off |
| Remove windrop completely | Windows Settings → Apps → windrop → Uninstall | No |

## AirDrop off (lightest)

Tray or Settings → **Networking mode** → **AirDrop off**. The card goes back to the vendor driver (an MT7925 already online through windrop keeps its Wi-Fi connection), Windows reconnects to Wi-Fi itself, and devices nearby can't see you. Switch back whenever you want AirDrop again.

## One-click restore: windrop - restore Windows Wi-Fi

Use it when: you've lost internet, the Wi-Fi icon won't come back, windrop is stuck or crashed, the radio won't start, or you simply want to return to "as if windrop weren't installed" right now.

**How to run it**: Start menu → **windrop - restore Windows Wi-Fi** (asks for administrator rights). Or double-click `restore.cmd` in `C:\Program Files\windrop`.

**What it does** (whatever state windrop left the card in):

1. Stops windrop and disables automatic startup of its service (so it won't immediately retake the card);
2. Rebinds the adapter to its original vendor driver (Intel / MediaTek / Realtek PCIe / CNVi cards, as well as WinUSB-driven Realtek USB dongles);
3. Removes windrop's proxy driver packages from the driver store;
4. Restores any saved Wi-Fi profiles Windows lost from windrop's backup;
5. Turns off the windrop virtual adapter and ensures Windows' WLAN service is running.

**Good to know**:

- It's a standalone script: **it works even if windrop's install folder is broken**, and works in Windows Safe Mode ([#72](https://github.com/AybarsBarut/Archura-Windrop/issues/72)).
- Starting with `v3.3+`, `WinDropService` binds radio child processes to a Windows Job object — even if the service crashes unexpectedly, Windows terminates the radio cleanly so the card isn't left wedged ([#526](https://github.com/AybarsBarut/Archura-Windrop/pull/526)).
- It **doesn't uninstall windrop**. To use windrop again, rerun the installer (or set **WinDropService / windrop AirDrop** back to **Automatic** and start it in Windows Services).
- Log: `C:\ProgramData\windrop\restore.log`.

**Still no Wi-Fi after restoring?** Restart the PC first. If it's still missing, the vendor's original driver package may no longer be on the PC; reinstall the Wi-Fi driver from your PC maker's website or Windows Update (for Intel cards, intel.com too). Then open an issue with `restore.log` and a [diagnostic report](Diagnostics-and-Feedback-en).

## Uninstalling

Use **Windows Settings → Apps → windrop → Uninstall**, or run `uninstall.ps1` in the install folder.

Uninstalling **first hands the card back to the vendor driver**, then removes the background service, driver package, local certificate trust, firewall rules, windrop virtual adapter, settings, and program files.

- **Files you received are not deleted**; they stay where they were saved (`Downloads\windrop` by default).
- A failing step doesn't stop the others; failures are logged to `%ProgramData%\windrop-uninstall.log`.
- After uninstalling, Windows' own Wi-Fi works normally.

## Common questions

**Do I have to retype my Wi-Fi password after restoring or uninstalling?** Usually not. Earlier issues where Windows rejected restored passwords are fixed ([#157](https://github.com/AybarsBarut/Archura-Windrop/issues/157)), and enterprise / campus (802.1X) credentials are preserved too ([#334](https://github.com/AybarsBarut/Archura-Windrop/issues/334)).

**Can restoring damage the card?** No. windrop only changes which driver the card uses; restoring switches it back.

**Do I need to uninstall `v3.2.x` before upgrading to `v3.3+`?** No. Run the new installer directly to keep your settings, accounts, history, and plugins — setup cleans up leftover WPF files automatically.
