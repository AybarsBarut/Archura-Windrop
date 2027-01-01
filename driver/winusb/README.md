# WinUSB binding for the USB Wi-Fi adapters

`windrop_winusb.inf` binds the system WinUSB function driver (`winusb.sys`)
to the USB adapters the radio daemon drives over libusb. It matches the
generic USB ID only:

| Adapter | USB ID | Hardware ID |
|---|---|---|
| TP-Link RTL8832CU (C8852C die) | `2357:0150` | `USB\VID_2357&PID_0150` |
| Realtek RTL8821CU (Jaguar2 C8821C, composite device) | `0BDA:C820` | `USB\VID_0BDA&PID_C820&MI_02` |
| Realtek RTL8851BU (experimental AX combo) | `0BDA:B851` | `USB\VID_0BDA&PID_B851&MI_02` |
| UGREEN AIC8800DC (experimental 2.4 GHz) | `A69C:88DE` | `USB\VID_A69C&PID_88DE` |

The package ships no binary of its own. The INF pulls the function driver,
its service and its copy files from the inbox `winusb.inf` through
`Include`/`Needs` (`winusb.NT`, `winusb.NT.HW`, `winusb.NT.Services`), so the
only files are the INF and the catalog `Inf2Cat` generates from it.

`[WinUSB_Install.NT.HW]` registers a fixed `DeviceInterfaceGUIDs`
(`{F1524FB8-F010-49B1-908D-EAAEF1A5261C}`, `REG_MULTI_SZ`). That is the device
interface libusb's WinUSB backend enumerates and opens; the daemon reaches the
adapter with `libusb_open_device_with_vid_pid`. Keep the GUID stable across
releases so an existing binding keeps its interface.

The generic ID ranks below the vendor's own driver, so adding the package to
the driver store takes over nothing. `WinDropService` (or
`scripts\take-card.ps1`) binds it explicitly with
`UpdateDriverForPlugAndPlayDevicesW` / `devcon update`; `scripts\give-card.ps1`
and `installer\restore.ps1` hand the adapter back by removing the package.

## Build and sign

`scripts\package-driver.ps1` stages and self-signs this package alongside the
register proxy, using the same local test certificate:

```powershell
pwsh -File scripts\package-driver.ps1
```

The WinUSB half copies the INF to `driver\winusb\build\package`, stamps it,
runs `Inf2Cat`, signs the `.cat` with `SignTool` and exports the certificate.
There is no DLL to compile or sign. On a target PC `installer\install.ps1`
re-signs the catalog with the certificate it creates and trusts there, then
adds the INF to the driver store.

The INF targets Windows 10 2004+ (`NTamd64.10.0...19041`), the same floor as
the register proxy. `PnpLockdown=1` keeps the package's files from being
modified by a non-administrator after install.
