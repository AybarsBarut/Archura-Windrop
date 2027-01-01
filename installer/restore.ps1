# One-click rollback: puts the PC's Wi-Fi back the way Windows had it, whatever
# state windrop left it in (service running or crashed, card held by the
# register proxy or by the shelved kernel driver). Needs nothing from windrop
# itself, so it also works when windrop's own files are broken or deleted.
#   1. stops windrop and turns its service off (it would take the card again)
#   2. binds the card vendor's driver again (the package Windows used before)
#   3. removes windrop's driver packages from the driver store
#   4. adds back saved Wi-Fi networks Windows lost (from windrop's backup)
#   5. turns the "windrop" TAP adapter off and makes sure WLAN AutoConfig runs
# To use windrop again, reinstall its driver package, then enable and start the
# service in Windows Services. Use -Uninstall to remove it completely.
# -SelfTest checks target card resolution and vendor driver-package selection
# against made-up devices and exits 0 (all pass) or 1; it needs no
# administrator rights and no card, and changes and writes nothing.
#
# Needs administrator rights. There is no "#Requires -RunAsAdministrator": it
# is checked while the script is parsed, before param(), so -SelfTest could not
# run on a build machine without them. The same check is made below instead,
# before anything is written.
# Log: %ProgramData%\windrop\restore.log
param([switch]$Uninstall, [switch]$SelfTest)
$ErrorActionPreference = 'Continue'
# -match, -like and ToUpper() follow the current culture. In Turkish, "i" and "I"
# are not the same letter, so "pci\ven_..." would not match "PCI\VEN_...".
[Threading.Thread]::CurrentThread.CurrentCulture = [Globalization.CultureInfo]::InvariantCulture

# ------------------------------------------------ standalone vendor rollback data
# Self-contained (never reads %ProgramFiles%\windrop). Keep $SupportedIntelIds
# in step with iwxradio/src/cards.h, app/service/CardCatalog.cs,
# driver/regproxy/winawdl_regproxy.inf, driver/winusb/windrop_winusb.inf,
# installer/report.ps1 and install.ps1.
$SupportedIntelIds = @('43F0', 'A0F0', '02F0', '06F0', '34F0', '3DF0', '4DF0', '2723', '2725', '7A70', '7AF0', '51F0', '51F1', '54F0', '7F70', '7740', 'A840', '7E40', 'E440')
$KnownCatalogIds = @($SupportedIntelIds | ForEach-Object { "8086:$_" }) + @('8086:272B', '8086:A370', '8086:2526', '8086:24FD', '10EC:C852', '10EC:C821', '10EC:B852', '10EC:B85B', '10EC:8922', '10EC:892B', '14C3:7902', '14C3:7920', '14C3:7961', '14C3:0608', '14C3:7922', '0B48:7922', '14C3:0616', '14C3:7925', '14C3:0717', '14C3:7927', '14C3:6639', '14C3:0738', '17CB:1107')
# The USB adapters the radio drives over WinUSB ('vendor:device'), kept in step
# with driver/winusb/windrop_winusb.inf and the installer/report tables.
$KnownUsbCatalogIds = @('A69C:88DE', '0DB0:991D', '2357:0150', '0BDA:C820', '0BDA:B851', '0BDA:C811')
# PCI IDs whose automatic takeover and fallback restore are restricted to
# verified OEM subsystem boards (matching driver/regproxy/winawdl_regproxy.inf
# and rust/crates/windrop-service/src/card_catalog.rs). Devices already bound
# to windrop's proxy are always restored regardless of subsystem.
$VerifiedSubsysCatalogIds = @{
  '17CB:1107' = @('E0F7105B', '80001EAC', 'E0E617AA')
}
# Composite USB adapters whose Wi-Fi function is a specific interface (matching
# driver/winusb/windrop_winusb.inf). Keeps Bluetooth / composite parent nodes
# out of Wi-Fi restore and preserves the exact &MI_XX HardwareId for binding.
$KnownUsbInterfaceIds = @{
  '0BDA:C820' = '02'
  '0BDA:B851' = '02'
}

$ProxyInfNames = @('winawdl_regproxy.inf', 'windrop-wlan.inf', 'windrop_winusb.inf')
$ProxyServices = @('WUDFRd', 'windrop-wlan', 'WinUSB')
$ProxyProvider = 'winairdrop project'
$VendorProfiles = @{
  '8086' = @{ Name = 'Intel';            ProviderPatterns = @('Intel', 'Killer', 'Rivet Networks'); DownloadHint = 'intel.com or Windows Update' }
  '10EC' = @{ Name = 'Realtek';          ProviderPatterns = @('Realtek');                           DownloadHint = 'your PC maker or Windows Update' }
  '14C3' = @{ Name = 'MediaTek';         ProviderPatterns = @('MediaTek', 'AMD');                   DownloadHint = 'your PC maker or Windows Update' }
  '0B48' = @{ Name = 'MediaTek';         ProviderPatterns = @('MediaTek', 'AMD');                   DownloadHint = 'your PC maker or Windows Update' }
  '17CB' = @{ Name = 'Qualcomm';         ProviderPatterns = @('Qualcomm');                          DownloadHint = 'your PC maker or Windows Update' }
  '168C' = @{ Name = 'Qualcomm Atheros'; ProviderPatterns = @('Qualcomm', 'Atheros');               DownloadHint = 'your PC maker or Windows Update' }
  '14E4' = @{ Name = 'Broadcom';         ProviderPatterns = @('Broadcom');                          DownloadHint = 'your PC maker or Windows Update' }
  '0DB0' = @{ Name = 'MSI'; ProviderPatterns = @('Micro-Star', 'MSI', 'Realtek'); DownloadHint = 'msi.com or Windows Update' }
  '2357' = @{ Name = 'TP-Link';          ProviderPatterns = @('Realtek', 'TP-Link');                DownloadHint = 'tp-link.com or Windows Update' }
  '0BDA' = @{ Name = 'Realtek';          ProviderPatterns = @('Realtek');                           DownloadHint = 'realtek.com or Windows Update' }
  'A69C' = @{ Name = 'UGREEN';           ProviderPatterns = @('AIC', 'UGREEN');                     DownloadHint = 'UGREEN or Windows Update' }
}

function Get-PciVendorDevice([string]$InstanceId) {
  $id = "$InstanceId".Trim().ToUpper()
  if ($id -match '^PCI\\VEN_([0-9A-F]{4})&DEV_([0-9A-F]{4})(?:&|\\|$)') {
    $v = $Matches[1]; $d = $Matches[2]
    $sub = ''
    if ($id -match '&SUBSYS_([0-9A-F]{8})(?:&|\\|$)') { $sub = $Matches[1] }
    return [pscustomobject]@{
      VendorId          = $v
      DeviceId          = $d
      Subsys            = $sub
      Key               = ($v + ':' + $d)
      HardwareId        = "PCI\VEN_$v&DEV_$d"
      BindingHardwareId = $(if ($sub) { "PCI\VEN_$v&DEV_$d&SUBSYS_$sub" } else { "PCI\VEN_$v&DEV_$d" })
    }
  }
  return $null
}

function Test-RestoreBoardAllowed($PciInfo) {
  if (-not $PciInfo) { return $false }
  if ($VerifiedSubsysCatalogIds.ContainsKey($PciInfo.Key)) {
    return ([bool]$PciInfo.Subsys -and ($VerifiedSubsysCatalogIds[$PciInfo.Key] -contains $PciInfo.Subsys))
  }
  return $true
}

# The USB counterpart: the VID/PID (and optional composite MI_XX interface)
# that the WinUSB and vendor INFs match, with the same 4-hex boundary.
# Returns $null for a PCI (or any non-USB) instance path.
function Get-UsbVendorDevice([string]$InstanceId) {
  $id = "$InstanceId".Trim().ToUpper()
  if ($id -match '^USB\\VID_([0-9A-F]{4})&PID_([0-9A-F]{4})(?:(&[^\\]*)|\\|$)') {
    $v = $Matches[1]; $d = $Matches[2]; $tail = if ($Matches[3]) { $Matches[3] } else { '' }
    $mi = ''
    if ($tail -match '&MI_([0-9A-F]{2})(?:&|$)') { $mi = $Matches[1] }
    $hw = if ($mi) { "USB\VID_$v&PID_$d&MI_$mi" } else { "USB\VID_$v&PID_$d" }
    return [pscustomobject]@{
      VendorId   = $v
      DeviceId   = $d
      Interface  = $mi
      Key        = ($v + ':' + $d)
      HardwareId = $hw
    }
  }
  return $null
}

function Test-RestoreUsbInterfaceAllowed($UsbInfo) {
  if (-not $UsbInfo) { return $false }
  if ($KnownUsbInterfaceIds.ContainsKey($UsbInfo.Key)) {
    return ([bool]$UsbInfo.Interface -and ($UsbInfo.Interface -eq $KnownUsbInterfaceIds[$UsbInfo.Key]))
  }
  return $true
}

# PCI first, then USB: the bus-agnostic vendor/device record for a card.
function Get-BusVendorDevice([string]$InstanceId) {
  $d = Get-PciVendorDevice $InstanceId
  if ($d) { return $d }
  return Get-UsbVendorDevice $InstanceId
}

function Get-VendorProfile([string]$VendorId) {
  $v = "$VendorId".Trim().ToUpper()
  if ($v -and $VendorProfiles.ContainsKey($v)) {
    $p = $VendorProfiles[$v]
    return [pscustomobject]@{
      VendorId         = $v
      Name             = $p.Name
      ProviderPatterns = @($p.ProviderPatterns)
      DownloadHint     = $p.DownloadHint
      Known            = $true
    }
  }
  return [pscustomobject]@{
    VendorId         = $v
    Name             = $(if ($v) { "vendor $v" } else { 'the vendor' })
    ProviderPatterns = @()
    DownloadHint     = 'your PC maker or Windows Update'
    Known            = $false
  }
}

function Get-WindropPublishedInfs($StoreDrivers) {
  $seen = @{}
  $out = @()
  foreach ($d in @($StoreDrivers | Where-Object { $_ })) {
    $orig = [IO.Path]::GetFileName("$($d.OriginalName)".Trim())
    $pub = [IO.Path]::GetFileName("$($d.DriverName)".Trim())
    if ($orig -and $pub -and ($ProxyInfNames -contains $orig)) {
      $k = $pub.ToLower()
      if (-not $seen.ContainsKey($k)) {
        $seen[$k] = $true
        $out += $pub
      }
    }
  }
  return @($out)
}

function Test-WindropInfContent([string]$Content) {
  if (-not $Content) { return $false }
  return ($Content -match '(?i)winawdl_regproxy|windrop-wlan|windrop_winusb|winairdrop project')
}

function Test-DeviceBoundToWindrop($Device, [string[]]$WindropPublishedInfs) {
  if (-not $Device) { return $false }
  $svc = "$($Device.Service)".Trim()
  if ($svc -and ($ProxyServices -notcontains $svc)) { return $false }
  $inf = [IO.Path]::GetFileName("$($Device.DriverInfPath)".Trim())
  $prov = "$($Device.DriverProvider)".Trim()
  $isOurInf = $false
  if ($inf) {
    if ($ProxyInfNames -contains $inf) { $isOurInf = $true }
    elseif ($WindropPublishedInfs -and ($WindropPublishedInfs -contains $inf)) { $isOurInf = $true }
  }
  $isOurProvider = ($prov -and ($prov -eq $ProxyProvider))
  return ($isOurInf -or $isOurProvider)
}

# Picks the Wi-Fi card to restore (PCI or USB):
#   1. any present device currently bound to windrop's proxy, kernel driver or
#      WinUSB (WUDFRd / windrop-wlan / WinUSB AND our published INF or provider,
#      never unrelated UMDF/WinUSB devices such as sensors or HID);
#   2. else any of the supported Intel PCI IDs;
#   3. else any other known catalog PCI ID (such as Realtek 10EC:C852);
#   4. else a known USB adapter (TP-Link 2357:0150).
function Resolve-RestoreTargetDevice($Devices, [string[]]$WindropPublishedInfs = @()) {
  $pciDevs = @($Devices | Where-Object { $_ -and (Get-PciVendorDevice $_.InstanceId) })
  $usbDevs = @($Devices | Where-Object { $_ -and (Get-UsbVendorDevice $_.InstanceId) })
  foreach ($d in @($pciDevs + $usbDevs)) {
    if (Test-DeviceBoundToWindrop $d $WindropPublishedInfs) { return $d }
  }
  foreach ($d in $pciDevs) {
    $pci = Get-PciVendorDevice $d.InstanceId
    if ($pci.VendorId -eq '8086' -and ($SupportedIntelIds -contains $pci.DeviceId)) { return $d }
  }
  foreach ($d in $pciDevs) {
    $pci = Get-PciVendorDevice $d.InstanceId
    if (($KnownCatalogIds -contains $pci.Key) -and (Test-RestoreBoardAllowed $pci)) { return $d }
  }
  foreach ($d in $usbDevs) {
    $usb = Get-UsbVendorDevice $d.InstanceId
    if (($KnownUsbCatalogIds -contains $usb.Key) -and (Test-RestoreUsbInterfaceAllowed $usb)) { return $d }
  }
  return $null
}

# Plans how to hand a resolved device back to Windows:
#   - devices bound to windrop are always rebound (even on legacy/unverified boards);
#   - devices already healthy on a non-proxy vendor driver skip forced re-bind;
#   - board-restricted PCI adapters (e.g. WCN7850 17CB:1107) use single-instance
#     DiInstallDevice targeting the exact InstanceId so sibling adapters sharing
#     the same PCI ID are never touched and a missing target fails closed.
function Get-RestoreBindPlan($Device, [string[]]$WindropPublishedInfs = @()) {
  if (-not $Device) { return $null }
  $busInfo = Get-BusVendorDevice $Device.InstanceId
  if (-not $busInfo) { return $null }
  $boundToUs = Test-DeviceBoundToWindrop $Device $WindropPublishedInfs
  $svc = "$($Device.Service)".Trim()
  $status = "$($Device.Status)".Trim()
  $healthyVendor = (-not $boundToUs) -and [bool]$svc -and ($ProxyServices -notcontains $svc) -and
                   (-not $status -or $status -eq 'OK')
  $instanceScoped = $VerifiedSubsysCatalogIds.ContainsKey($busInfo.Key)
  return [pscustomobject]@{
    NeedsBind = (-not $healthyVendor)
    BoundToUs = $boundToUs
    Mode      = $(if ($instanceScoped) { 'instance' } else { 'hwid' })
    Target    = $(if ($instanceScoped) { "$($Device.InstanceId)".Trim() } else { $busInfo.HardwareId })
    InfMatch  = $busInfo.HardwareId
  }
}

# Evaluates the post-restore driver state. Reports success ONLY when the target
# device is still present, running a non-proxy vendor service, and Status is OK.
function Get-RestoreOutcome($Device, [string]$Service, $Profile) {
  $svc = "$Service".Trim()
  $status = if ($Device) { "$($Device.Status)".Trim() } else { '' }
  $vendorName = if ($Profile -and $Profile.Name) { $Profile.Name } else { 'the vendor' }
  $hint = if ($Profile -and $Profile.DownloadHint) { $Profile.DownloadHint } else { 'your PC maker or Windows Update' }
  if (-not $Device) {
    return [pscustomobject]@{
      Succeeded = $false
      Reason    = 'missing'
      Message   = 'The target Wi-Fi adapter is not present (unplugged or disabled), so Windows Wi-Fi driver recovery could not be confirmed.'
    }
  }
  if ($svc -and ($ProxyServices -contains $svc)) {
    $msg = if ($Profile -and $Profile.VendorId -eq '8086') {
      'The card is still not on Intel''s driver. Restart the PC; if Wi-Fi is still missing, install Intel''s Wi-Fi driver from intel.com or Windows Update.'
    } else {
      "The card is still not on $vendorName's driver. Restart the PC; if Wi-Fi is still missing, install $vendorName's Wi-Fi driver from $hint."
    }
    return [pscustomobject]@{ Succeeded = $false; Reason = 'proxy'; Message = $msg }
  }
  if (-not $svc -or ($status -ne 'OK')) {
    $svcLabel = if ($svc) { $svc } else { 'none' }
    $stLabel = if ($status) { $status } else { 'unknown' }
    return [pscustomobject]@{
      Succeeded = $false
      Reason    = 'driver-error'
      Message   = "The Windows Wi-Fi driver did not start cleanly (service: $svcLabel, status: $stLabel). Restart the PC; if Wi-Fi is still missing, install $vendorName's Wi-Fi driver from $hint."
    }
  }
  return [pscustomobject]@{
    Succeeded = $true
    Reason    = 'ok'
    Message   = 'Done: the Windows Wi-Fi driver is running again (network connectivity is checked separately). A restart is not needed, but does no harm.'
  }
}

$RestoreNativeCode = @'
using System;
using System.Runtime.InteropServices;

namespace NekoRestore {
  public static class NewDev {
    private const uint DI_ENUMSINGLEINF = 0x00010000;
    private const uint DI_QUIETINSTALL = 0x00800000;
    private const uint DI_FLAGSEX_ALLOWEXCLUDEDDRVS = 0x00000800;
    private const uint SPDIT_COMPATDRIVER = 2;
    private const uint DIIDFLAG_NOFINISHINSTALLUI = 2;

    [StructLayout(LayoutKind.Sequential)]
    public struct SP_DEVINFO_DATA {
      public uint cbSize;
      public Guid ClassGuid;
      public uint DevInst;
      public IntPtr Reserved;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct SP_DEVINSTALL_PARAMS_W {
      public uint cbSize;
      public uint Flags;
      public uint FlagsEx;
      public IntPtr hwndParent;
      public IntPtr InstallMsgHandler;
      public IntPtr InstallMsgHandlerContext;
      public IntPtr FileQueue;
      public UIntPtr ClassInstallReserved;
      public uint Reserved;
      [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)]
      public string DriverPath;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct SP_DRVINFO_DATA_V2_W {
      public uint cbSize;
      public uint DriverType;
      public UIntPtr Reserved;
      [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)]
      public string Description;
      [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)]
      public string MfgName;
      [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)]
      public string ProviderName;
      public long DriverDate;
      public ulong DriverVersion;
    }

    [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool UpdateDriverForPlugAndPlayDevicesW(IntPtr hwnd, string hardwareId, string infPath, uint flags, out bool reboot);

    [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool DiInstallDevice(IntPtr hwndParent, IntPtr deviceInfoSet, ref SP_DEVINFO_DATA deviceInfoData, ref SP_DRVINFO_DATA_V2_W driverInfoData, uint flags, out bool needReboot);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr SetupDiCreateDeviceInfoList(IntPtr classGuid, IntPtr hwndParent);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool SetupDiDestroyDeviceInfoList(IntPtr deviceInfoSet);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool SetupDiOpenDeviceInfoW(IntPtr deviceInfoSet, string deviceInstanceId, IntPtr hwndParent, uint openFlags, ref SP_DEVINFO_DATA deviceInfoData);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool SetupDiGetDeviceInstallParamsW(IntPtr deviceInfoSet, ref SP_DEVINFO_DATA deviceInfoData, ref SP_DEVINSTALL_PARAMS_W deviceInstallParams);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool SetupDiSetDeviceInstallParamsW(IntPtr deviceInfoSet, ref SP_DEVINFO_DATA deviceInfoData, ref SP_DEVINSTALL_PARAMS_W deviceInstallParams);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool SetupDiBuildDriverInfoList(IntPtr deviceInfoSet, ref SP_DEVINFO_DATA deviceInfoData, uint driverType);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool SetupDiEnumDriverInfoW(IntPtr deviceInfoSet, ref SP_DEVINFO_DATA deviceInfoData, uint driverType, uint memberIndex, ref SP_DRVINFO_DATA_V2_W driverInfoData);

    public static bool BindInstance(string instanceId, string infPath) {
      if (string.IsNullOrEmpty(instanceId) || string.IsNullOrEmpty(infPath) || infPath.Length >= 260) {
        return false;
      }
      IntPtr set = SetupDiCreateDeviceInfoList(IntPtr.Zero, IntPtr.Zero);
      if (set == IntPtr.Zero || set == new IntPtr(-1)) {
        return false;
      }
      try {
        var dev = new SP_DEVINFO_DATA();
        dev.cbSize = (uint)Marshal.SizeOf(typeof(SP_DEVINFO_DATA));
        if (!SetupDiOpenDeviceInfoW(set, instanceId, IntPtr.Zero, 0, ref dev)) {
          return false;
        }
        var p = new SP_DEVINSTALL_PARAMS_W();
        p.cbSize = (uint)Marshal.SizeOf(typeof(SP_DEVINSTALL_PARAMS_W));
        if (!SetupDiGetDeviceInstallParamsW(set, ref dev, ref p)) {
          return false;
        }
        p.DriverPath = infPath;
        p.Flags |= DI_ENUMSINGLEINF | DI_QUIETINSTALL;
        p.FlagsEx |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
        if (!SetupDiSetDeviceInstallParamsW(set, ref dev, ref p)) {
          return false;
        }
        if (!SetupDiBuildDriverInfoList(set, ref dev, SPDIT_COMPATDRIVER)) {
          return false;
        }
        var drv = new SP_DRVINFO_DATA_V2_W();
        drv.cbSize = (uint)Marshal.SizeOf(typeof(SP_DRVINFO_DATA_V2_W));
        if (!SetupDiEnumDriverInfoW(set, ref dev, SPDIT_COMPATDRIVER, 0, ref drv)) {
          return false;
        }
        bool reboot;
        return DiInstallDevice(IntPtr.Zero, set, ref dev, ref drv, DIIDFLAG_NOFINISHINSTALLUI, out reboot);
      } finally {
        SetupDiDestroyDeviceInfoList(set);
      }
    }
  }
}
'@

function Test-TrustedInfPath([string]$CandidatePath, [string]$Windir) {
  if (-not $CandidatePath -or -not $Windir) { return $false }
  $raw = $CandidatePath.Trim()
  if ($raw -notmatch '(?i)\.inf$') { return $false }
  # Normalize slash direction and reject relative traversal outside %windir%\INF.
  $normCand = $raw -replace '/', '\'
  $normWin = ($Windir.Trim() -replace '/', '\').TrimEnd('\')
  $infRoot = ($normWin + '\INF\').ToLower()
  try {
    $full = ([IO.Path]::GetFullPath($normCand) -replace '/', '\')
  } catch { return $false }
  # On non-Windows hosts GetFullPath would prepend '/', so handle Windows drive
  # paths directly when $normCand looks like a Windows absolute path.
  if ($normCand -match '^[A-Za-z]:\\') {
    if ($normCand -match '(^|\\)\.\.(\\|$)') { return $false }
    $full = $normCand
  }
  if (-not $full.ToLower().StartsWith($infRoot)) { return $false }
  $rel = $full.Substring($infRoot.Length)
  if (-not $rel -or $rel.Contains('\')) { return $false }
  return $true
}

function Parse-DriverVersion([string]$VersionText) {
  $token = ("$VersionText".Trim() -split '\s+')[-1]
  try {
    if ($token) { return ([version]$token) }
  } catch { }
  return ([version]'0.0.0.0')
}

# One INF's [Version] fields under the names pnputil's XML uses (DriverName,
# OriginalName, ProviderName, ClassName, DriverVersion), plus its text for a
# hardware-ID match. Our own INF is named by content, since the published
# oemNN.inf does not keep the original name.
function ConvertFrom-InfText([string]$Text, [string]$PublishedName) {
  if (-not $Text -or -not $PublishedName) { return $null }
  $section = ''; $ver = @{}; $strings = @{}
  foreach ($raw in ($Text -split "`r?`n")) {
    $line = ($raw -replace ';.*$', '').Trim()
    if (-not $line) { continue }
    if ($line -match '^\[(.+)\]$') { $section = $Matches[1].Trim().ToLower(); continue }
    if ($line -notmatch '^([^=]+?)\s*=\s*(.*)$') { continue }
    $k = $Matches[1].Trim().ToLower(); $v = $Matches[2].Trim()
    if ($section -eq 'version' -and -not $ver.ContainsKey($k)) { $ver[$k] = $v }
    elseif ($section -eq 'strings' -and -not $strings.ContainsKey($k)) { $strings[$k] = $v.Trim('"') }
  }
  $resolve = { param($v) if ("$v" -match '^%(.+)%$' -and $strings.ContainsKey($Matches[1].ToLower())) { $strings[$Matches[1].ToLower()] } else { "$v".Trim('"') } }
  $orig = ''
  if (Test-WindropInfContent $Text) {
    $orig = if ($Text -match '(?i)windrop-wlan') { 'windrop-wlan.inf' }
            elseif ($Text -match '(?i)windrop_winusb') { 'windrop_winusb.inf' }
            else { 'winawdl_regproxy.inf' }
  }
  $dv = "$($ver['driverver'])" -split ','
  [pscustomobject]@{
    DriverName    = $PublishedName
    OriginalName  = $orig
    ProviderName  = (& $resolve $ver['provider'])
    ClassName     = (& $resolve $ver['class'])
    DriverVersion = $(if ($dv.Count -ge 2) { "$($dv[0].Trim()) $($dv[1].Trim())" } else { '' })
    InfText       = $Text
  }
}

# The driver store. pnputil's /format xml exists only on newer Windows 11
# (24H2 and later); on Windows 10 it fails, the store looked empty, and
# restore neither found the vendor's driver nor removed windrop's own
# packages. Then the INFs in %windir%\INF are read directly.
function Get-DriverStore([string]$Windir = $env:windir) {
  try {
    $x = [xml](pnputil /enum-drivers /format xml 2>$null | Out-String)
    if ($x -and $x.PnpUtil -and $x.PnpUtil.Driver) { return @($x.PnpUtil.Driver) }
  } catch { }
  $out = @()
  foreach ($f in @(Get-ChildItem -LiteralPath (Join-Path $Windir 'INF') -Filter 'oem*.inf' -File -ErrorAction SilentlyContinue)) {
    if ($f.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
    $d = ConvertFrom-InfText (Get-Content -LiteralPath $f.FullName -Raw -ErrorAction SilentlyContinue) $f.Name
    if ($d) { $out += $d }
  }
  return @($out)
}

# Picks the vendor INF to bind back:
#   1. recorded path (vendor-inf.txt, then service.json's VendorInf), provided
#      it is under %windir%\INF, exists, and is not windrop's own INF (#12);
#   2. else the newest Net package in the driver store matching this PCI
#      vendor's provider patterns (never windrop's own INF or provider).
function Select-VendorInfPackage(
  $RecordedInfCandidates,
  $StoreDrivers,
  [string]$VendorId,
  [string]$Windir = $env:windir,
  [scriptblock]$PathExists = $null,
  [scriptblock]$ReadInfText = $null,
  [string]$HardwareId = ''
) {
  if (-not $PathExists) {
    $PathExists = {
      param($p)
      if (-not (Test-Path -LiteralPath $p)) { return $false }
      $item = Get-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue
      if (-not $item) { return $false }
      return (-not ($item.Attributes -band [IO.FileAttributes]::ReparsePoint))
    }
  }
  if (-not $ReadInfText) {
    $ReadInfText = { param($p) Get-Content -LiteralPath $p -Raw -ErrorAction SilentlyContinue }
  }
  $windropInfs = @(Get-WindropPublishedInfs $StoreDrivers)
  $winRoot = if ($Windir) { ($Windir.Trim() -replace '/', '\').TrimEnd('\') } else { '' }
  foreach ($cand in @($RecordedInfCandidates | Where-Object { $_ })) {
    $path = "$cand".Trim()
    if (-not $path) { continue }
    # kdriver-install.ps1 records DEVPKEY_Device_DriverInfPath as a bare leaf name (e.g. oem12.inf).
    if ($winRoot -and ($path -match '^(?i)[A-Za-z0-9][A-Za-z0-9._-]*\.inf$') -and (-not $path.Contains('..'))) {
      $path = "$winRoot\INF\$path"
    }
    if (-not (Test-TrustedInfPath $path $Windir)) { continue }
    $leaf = [IO.Path]::GetFileName($path)
    if (($ProxyInfNames -contains $leaf) -or ($windropInfs -contains $leaf)) { continue }
    if (-not (& $PathExists $path)) { continue }
    $txt = & $ReadInfText $path
    if ([string]::IsNullOrWhiteSpace("$txt") -or (Test-WindropInfContent "$txt")) { continue }
    if ($HardwareId -and "$txt" -notmatch ('(?i)' + [regex]::Escape($HardwareId) + '(?![0-9a-f])')) { continue }
    return $path
  }

  $profile = Get-VendorProfile $VendorId
  if (-not $profile.ProviderPatterns.Count) { return $null }
  $pattern = ($profile.ProviderPatterns | ForEach-Object { [regex]::Escape($_) }) -join '|'
  $pkg = @($StoreDrivers | Where-Object {
    if (-not $_) { return $false }
    if ("$($_.ClassName)".Trim() -ne 'Net') { return $false }
    $orig = [IO.Path]::GetFileName("$($_.OriginalName)".Trim())
    $pub = [IO.Path]::GetFileName("$($_.DriverName)".Trim())
    $prov = "$($_.ProviderName)".Trim()
    if (($ProxyInfNames -contains $orig) -or ($windropInfs -contains $pub)) { return $false }
    if ($prov -eq $ProxyProvider) { return $false }
    if ($prov -notmatch $pattern) { return $false }
    # Verify the INF actually mentions this card's HardwareId on both Windows 10
    # (InfText already populated) and Windows 11 (pnputil /format xml omits
    # InfText, so read the installed INF file when present) so a newer vendor
    # package for another chip (e.g. Ethernet vs Wi-Fi) is never bound.
    if ($HardwareId) {
      $infText = $null
      if ($_.PSObject.Properties['InfText']) {
        $infText = "$($_.InfText)"
      } elseif ($winRoot -and $pub) {
        $infPath = "$winRoot\INF\$pub"
        if ((Test-TrustedInfPath $infPath $Windir) -and (& $PathExists $infPath)) {
          $infText = "$(& $ReadInfText $infPath)"
        }
      }
      if ([string]::IsNullOrWhiteSpace($infText) -or
          $infText -notmatch ('(?i)' + [regex]::Escape($HardwareId) + '(?![0-9a-f])')) { return $false }
    }
    return $true
  }) | Sort-Object { Parse-DriverVersion $_.DriverVersion } -Descending | Select-Object -First 1
  if ($pkg -and $pkg.DriverName -and $winRoot) {
    $pubName = [IO.Path]::GetFileName("$($pkg.DriverName)".Trim())
    if ($pubName) { return "$winRoot\INF\$pubName" }
  }
  return $null
}

# Earlier backups recorded only the WLAN GUID. Use that GUID's PnP owner when
# the vendor driver returned with a new GUID.
function Test-WlanBackupOwner($Index, [string]$InstanceId, [guid]$CurrentGuid) {
  if (-not $Index -or -not $InstanceId) { return $false }
  if ($Index.InstanceId) { return $Index.InstanceId -eq $InstanceId }
  $old = [guid]::Empty
  if (-not [guid]::TryParse([string]$Index.Interface, [ref]$old)) { return $false }
  if ($old -eq $CurrentGuid) { return $true }
  $key = "HKLM:\SYSTEM\CurrentControlSet\Control\Network\{4d36e972-e325-11ce-bfc1-08002be10318}\$($old.ToString('B'))\Connection"
  return (Get-ItemPropertyValue -LiteralPath $key -Name PnpInstanceID -ErrorAction SilentlyContinue) -eq $InstanceId
}

if ($SelfTest) {
  $fail = @()
  $wifiGuid = [guid]'11111111-1111-1111-1111-111111111111'
  if (Test-WlanBackupOwner @{ InstanceId='USB\other'; Interface=$wifiGuid } 'PCI\selected' $wifiGuid) { $fail += 'imported backup belonging to another device' }
  if (-not (Test-WlanBackupOwner @{ Interface=$wifiGuid } 'PCI\selected' $wifiGuid)) { $fail += 'rejected matching legacy backup' }
  function Dev([string]$id, [string]$svc = '', [string]$inf = '', [string]$prov = '', [string]$name = '', [string]$status = 'OK') {
    [pscustomobject]@{ InstanceId = $id; Service = $svc; DriverInfPath = $inf; DriverProvider = $prov; FriendlyName = $name; Status = $status }
  }
  function Drv([string]$pub, [string]$orig, [string]$prov, [string]$cls, [string]$ver) {
    [pscustomobject]@{ DriverName = $pub; OriginalName = $orig; ProviderName = $prov; ClassName = $cls; DriverVersion = $ver }
  }

  # 1. Supported Intel IDs and strict 4-hex boundary check.
  if ($SupportedIntelIds.Count -ne 19 -or $SupportedIntelIds -notcontains 'E440') { $fail += "expected 19 Intel IDs including E440, got $($SupportedIntelIds.Count)" }
  if ($KnownCatalogIds -notcontains '8086:A840') { $fail += '8086:A840 missing from known catalog IDs' }
  if ($KnownCatalogIds -notcontains '8086:24FD') { $fail += '8086:24FD missing from known catalog IDs' }
  # An MT7927 on its vendor driver is still found when the proxy binding is gone.
  $mt7927Id = 'PCI\VEN_14C3&DEV_7927&SUBSYS_E0FE105B&REV_00\6&1'
  $picked = Resolve-RestoreTargetDevice @((Dev $mt7927Id 'mtkwecx' 'oem58.inf' 'MediaTek, Inc.')) @()
  if (-not $picked -or $picked.InstanceId -ne $mt7927Id) { $fail += '14C3:7927 not selected for restore' }
  $wcn7850Id = 'PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\6&1'
  $pickedQca = Resolve-RestoreTargetDevice @((Dev $wcn7850Id 'qcwlan' 'oem28.inf' 'Qualcomm Technologies, Inc.')) @()
  if (-not $pickedQca -or $pickedQca.InstanceId -ne $wcn7850Id) { $fail += '17CB:1107 not selected for restore' }
  $wcn1EacId = 'PCI\VEN_17CB&DEV_1107&SUBSYS_80001EAC&REV_01\6&1'
  $picked1Eac = Resolve-RestoreTargetDevice @((Dev $wcn1EacId 'qcwlan' 'oem28.inf' 'Qualcomm Technologies, Inc.')) @()
  if (-not $picked1Eac -or $picked1Eac.InstanceId -ne $wcn1EacId) { $fail += '17CB:1107 board 80001EAC not selected for restore' }
  $wcn1EacSibling = 'PCI\VEN_17CB&DEV_1107&SUBSYS_80011EAC&REV_01\6&1'
  if ($null -ne (Resolve-RestoreTargetDevice @((Dev $wcn1EacSibling 'qcwlan' 'oem28.inf' 'Qualcomm Technologies, Inc.')) @())) {
    $fail += 'unlisted 17CB:1107 board 80011EAC was selected for restore'
  }
  $wcn17AaId = 'PCI\VEN_17CB&DEV_1107&SUBSYS_E0E617AA&REV_01\6&1'
  $picked17Aa = Resolve-RestoreTargetDevice @((Dev $wcn17AaId 'qcwlan' 'oem95.inf' 'Qualcomm Communications Inc.')) @()
  if (-not $picked17Aa -or $picked17Aa.InstanceId -ne $wcn17AaId) { $fail += '17CB:1107 board E0E617AA not selected for restore' }
  $wcn17AaSibling = 'PCI\VEN_17CB&DEV_1107&SUBSYS_E0E717AA&REV_01\6&1'
  if ($null -ne (Resolve-RestoreTargetDevice @((Dev $wcn17AaSibling 'qcwlan' 'oem95.inf' 'Qualcomm Communications Inc.')) @())) {
    $fail += 'unlisted 17CB:1107 board E0E717AA was selected for restore'
  }
  $iwm8265Id = 'PCI\VEN_8086&DEV_24FD&SUBSYS_10108086&REV_78\4&1'
  $picked8265 = Resolve-RestoreTargetDevice @((Dev $iwm8265Id 'Netwtw10' 'oem10.inf' 'Intel')) @()
  if (-not $picked8265 -or $picked8265.InstanceId -ne $iwm8265Id) { $fail += '8086:24FD not selected for restore' }
  foreach ($d in $SupportedIntelIds) {
    $id = "PCI\VEN_8086&DEV_$d&SUBSYS_00748086&REV_00\3&11583659&0&A3"
    $pci = Get-PciVendorDevice $id
    if (-not $pci -or $pci.Key -ne "8086:$d" -or $pci.HardwareId -ne "PCI\VEN_8086&DEV_$d") { $fail += "8086:$d did not parse" }
    $picked = Resolve-RestoreTargetDevice @((Dev $id 'Netwtw10' 'oem10.inf' 'Intel')) @()
    if (-not $picked -or $picked.InstanceId -ne $id) { $fail += "8086:$d not selected for restore" }
  }
  if ($null -ne (Get-PciVendorDevice 'PCI\VEN_8086&DEV_43F01&SUBSYS_00748086')) { $fail += '5-digit device ID DEV_43F01 parsed' }
  if ($null -ne (Get-PciVendorDevice 'PCI\VEN_8086&DEV_A8401&SUBSYS_00E48086')) { $fail += '5-digit device ID DEV_A8401 parsed' }
  if ($null -ne (Get-PciVendorDevice 'USB\VID_0BDA&PID_8812\1')) { $fail += 'USB ID parsed as PCI' }

  # Shared mock driver store.
  $store = @(
    (Drv 'oem10.inf' 'netwtw10.inf'        'Intel'                       'Net'          '01/10/2024 22.190.0.4'),
    (Drv 'oem11.inf' 'netwtw14.inf'        'Intel Corporation'           'Net'          '08/15/2024 23.80.0.7'),
    (Drv 'oem12.inf' 'netwtw12.inf'        'Killer'                      'Net'          '05/01/2024 23.50.0.6'),
    (Drv 'oem20.inf' 'rtwlane601.inf'      'Realtek Semiconductor Corp.' 'Net'          '04/01/2024 6001.16.126.300'),
    (Drv 'oem21.inf' 'rtwlane602.inf'      'Realtek Semiconductor Corp.' 'Net'          '09/01/2024 6001.16.150.100'),
    (Drv 'oem30.inf' 'mtkwl6ex.inf'        'MediaTek, Inc.'              'Net'          '06/01/2024 3.3.0.900'),
    (Drv 'oem31.inf' 'qcwlan64.inf'        'Qualcomm Technologies, Inc.' 'Net'          '06/01/2024 2.0.0.1000'),
    (Drv 'oem32.inf' 'bcmwl63a.inf'        'Broadcom'                    'Net'          '06/01/2024 7.77.119.0'),
    (Drv 'oem40.inf' 'ibtusb.inf'          'Intel Corporation'           'Bluetooth'    '09/01/2025 99.0.0.1'),
    (Drv 'oem42.inf' 'winawdl_regproxy.inf' 'winairdrop project'         'WinAwdlRadio' '03/01/2026 0.1.0.1'),
    (Drv 'oem43.inf' 'windrop-wlan.inf'   'winairdrop project'          'Net'          '03/01/2026 99.9.9.9'),
    (Drv 'oem5.inf'  'sensors.inf'         'Microsoft'                   'Sensor'       '01/01/2024 10.0.19041.1')
  )
  $pubProxy = @(Get-WindropPublishedInfs $store)
  if ($pubProxy.Count -ne 2 -or $pubProxy -notcontains 'oem42.inf' -or $pubProxy -notcontains 'oem43.inf') {
    $fail += "windrop published INFs wrong: $($pubProxy -join ', ')"
  }

  # 2. Intel driver-store selection (newest version, Killer supported, Bluetooth and windrop ignored).
  $intelPkg = Select-VendorInfPackage @() $store '8086' 'C:\Windows' { param($p) $false } { param($p) '' }
  if ($intelPkg -ne 'C:\Windows\INF\oem11.inf') { $fail += "Intel store fallback picked '$intelPkg', want oem11.inf" }
  $killerOnly = @(
    (Drv 'oem12.inf' 'netwtw12.inf' 'Killer' 'Net' '05/01/2024 23.50.0.6'),
    (Drv 'oem21.inf' 'rtwlane602.inf' 'Realtek Semiconductor Corp.' 'Net' '09/01/2024 6001.16.150.100')
  )
  $killerPkg = Select-VendorInfPackage @() $killerOnly '8086' 'C:\Windows' { param($p) $false } { param($p) '' }
  if ($killerPkg -ne 'C:\Windows\INF\oem12.inf') { $fail += "Killer OEM Intel fallback picked '$killerPkg', want oem12.inf" }
  $rivetOnly = @((Drv 'oem13.inf' 'netwtw10.inf' 'Rivet Networks' 'Net' '05/01/2024 22.90.0.1'))
  $rivetPkg = Select-VendorInfPackage @() $rivetOnly '8086' 'C:\Windows' { param($p) $false } { param($p) '' }
  if ($rivetPkg -ne 'C:\Windows\INF\oem13.inf') { $fail += "Rivet Networks Intel fallback picked '$rivetPkg', want oem13.inf" }

  # 3. Realtek 10EC:C852 and 10EC:8922 selection and driver-store fallback (never picks Intel's package).
  $rtlDevs = @(
    (Dev 'PCI\VEN_10EC&DEV_8168&SUBSYS_86771043\4&1' 'rt640x64' 'oem9.inf' 'Realtek'),
    (Dev 'PCI\VEN_10EC&DEV_C852&SUBSYS_C85210EC\4&2' 'rtwlane602' 'oem21.inf' 'Realtek Semiconductor Corp.')
  )
  $pickedRtl = Resolve-RestoreTargetDevice $rtlDevs $pubProxy
  if (-not $pickedRtl -or $pickedRtl.InstanceId -notmatch 'DEV_C852') { $fail += 'Realtek 10EC:C852 not selected' }
  $rtw89Devs = @(
    (Dev 'PCI\VEN_10EC&DEV_8168&SUBSYS_86771043\4&1' 'rt640x64' 'oem9.inf' 'Realtek'),
    (Dev 'PCI\VEN_10EC&DEV_8922&SUBSYS_892210EC\4&2' 'rtwlane711' 'oem18.inf' 'Realtek Semiconductor Corp.')
  )
  $pickedRtw89 = Resolve-RestoreTargetDevice $rtw89Devs $pubProxy
  if (-not $pickedRtw89 -or $pickedRtw89.InstanceId -notmatch 'DEV_8922') { $fail += 'Realtek 10EC:8922 not selected' }
  $rtlPkg = Select-VendorInfPackage @() $store '10EC' 'C:\Windows' { param($p) $false } { param($p) '' }
  if ($rtlPkg -ne 'C:\Windows\INF\oem21.inf') { $fail += "Realtek store fallback picked '$rtlPkg', want oem21.inf" }
  $intelOnlyStore = @((Drv 'oem11.inf' 'netwtw14.inf' 'Intel Corporation' 'Net' '08/15/2024 23.80.0.7'))
  if ($null -ne (Select-VendorInfPackage @() $intelOnlyStore '10EC' 'C:\Windows' { param($p) $false } { param($p) '' })) {
    $fail += 'Realtek fallback selected an Intel driver package'
  }

  # 4. Other known vendor profiles (MediaTek, Qualcomm, Broadcom) and unknown vendor -> $null.
  if ((Select-VendorInfPackage @() $store '14C3' 'C:\Windows' { param($p) $false } { param($p) '' }) -ne 'C:\Windows\INF\oem30.inf') { $fail += 'MediaTek fallback failed' }
  if ((Select-VendorInfPackage @() $store '17CB' 'C:\Windows' { param($p) $false } { param($p) '' }) -ne 'C:\Windows\INF\oem31.inf') { $fail += 'Qualcomm fallback failed' }
  if ((Select-VendorInfPackage @() $store '14E4' 'C:\Windows' { param($p) $false } { param($p) '' }) -ne 'C:\Windows\INF\oem32.inf') { $fail += 'Broadcom fallback failed' }
  if ($null -ne (Select-VendorInfPackage @() $store '1AE0' 'C:\Windows' { param($p) $false } { param($p) '' })) { $fail += 'unknown vendor selected a driver package' }

  # 5. Unknown PCI device bound to WUDFRd + windrop's INF IS selected, while
  # unrelated WUDFRd PCI device (sensors.inf) is strictly ignored.
  $mixedDevs = @(
    (Dev 'PCI\VEN_8086&DEV_9D3A&SUBSYS_00008086\3&1' 'WUDFRd' 'oem5.inf' 'Microsoft' 'PCI Sensor'),
    (Dev 'PCI\VEN_14C3&DEV_7922&SUBSYS_7922103C\4&1' 'WUDFRd' 'oem42.inf' 'winairdrop project' 'WinAwdl Radio')
  )
  $pickedBound = Resolve-RestoreTargetDevice $mixedDevs $pubProxy
  if (-not $pickedBound -or $pickedBound.InstanceId -notmatch 'DEV_7922') { $fail += 'device bound to windrop proxy was not selected' }
  $sensorOnly = @((Dev 'PCI\VEN_8086&DEV_9D3A&SUBSYS_00008086\3&1' 'WUDFRd' 'oem5.inf' 'Microsoft' 'PCI Sensor'))
  if ($null -ne (Resolve-RestoreTargetDevice $sensorOnly $pubProxy)) { $fail += 'unrelated WUDFRd sensor device was wrongly selected' }
  $kdrvOnly = @((Dev 'PCI\VEN_1234&DEV_5678&SUBSYS_00001234\4&1' 'windrop-wlan' 'oem43.inf' 'winairdrop project' 'windrop WLAN'))
  if ($null -eq (Resolve-RestoreTargetDevice $kdrvOnly $pubProxy)) { $fail += 'device bound to windrop-wlan was not selected' }
  $provOnly = @((Dev 'PCI\VEN_1234&DEV_5679&SUBSYS_00001234\4&1' 'WUDFRd' 'oem99.inf' 'winairdrop project' 'WinAwdl Radio'))
  if ($null -eq (Resolve-RestoreTargetDevice $provOnly @())) { $fail += 'device with winairdrop project provider was not selected' }
  $failedBind = @((Dev 'PCI\VEN_1234&DEV_567A&SUBSYS_00001234\4&1' '' 'oem42.inf' 'winairdrop project' 'WinAwdl Radio'))
  if ($null -eq (Resolve-RestoreTargetDevice $failedBind $pubProxy)) { $fail += 'device with failed proxy bind (empty service, our INF/provider) was not selected' }
  $vendorBound = @((Dev 'PCI\VEN_1234&DEV_567B&SUBSYS_00001234\4&1' 'VendorWlan' 'oem42.inf' 'winairdrop project' 'Vendor WLAN'))
  if ($null -ne (Resolve-RestoreTargetDevice $vendorBound $pubProxy)) { $fail += 'device running an unrelated vendor service was wrongly selected' }

  # 6. Precedence: vendor-inf.txt > service.json > driver store, plus poisoned
  # VendorInf (#12) and untrusted path rejection.
  $mockFiles = @{
    'C:\Windows\INF\oem77.inf' = '[Version] Provider = %INTEL%'
    'C:\Windows\INF\oem78.inf' = '[Version] Provider = %INTEL%'
    'C:\Windows\INF\oem79.inf' = '[Version] Provider = "winairdrop project" ; winawdl_regproxy'
    'C:\Windows\INF\oem80.inf' = '[Strings] ServiceDesc = "windrop-wlan driver"'
    'C:\Windows\INF\oem42.inf' = '[Version] Provider = %BENIGN%'
    'C:\Temp\evil.inf'         = '[Version] Provider = %INTEL%'
  }
  $existsFn = { param($p) $mockFiles.ContainsKey($p) }
  $readFn   = { param($p) if ($mockFiles.ContainsKey($p)) { $mockFiles[$p] } else { '' } }
  $p1 = Select-VendorInfPackage @('C:\Windows\INF\oem77.inf', 'C:\Windows\INF\oem78.inf') $store '8086' 'C:\Windows' $existsFn $readFn
  if ($p1 -ne 'C:\Windows\INF\oem77.inf') { $fail += "vendor-inf.txt did not win over service.json: got '$p1'" }
  $p2 = Select-VendorInfPackage @('C:\Windows\INF\oem79.inf', 'C:\Windows\INF\oem78.inf') $store '8086' 'C:\Windows' $existsFn $readFn
  if ($p2 -ne 'C:\Windows\INF\oem78.inf') { $fail += "poisoned winawdl_regproxy INF was not rejected: got '$p2'" }
  $p3 = Select-VendorInfPackage @('C:\Windows\INF\oem79.inf', 'C:\Windows\INF\oem80.inf') $store '8086' 'C:\Windows' $existsFn $readFn
  if ($p3 -ne 'C:\Windows\INF\oem11.inf') { $fail += "all-poisoned recorded INFs did not fall back to store: got '$p3'" }
  $p4 = Select-VendorInfPackage @('C:\Windows\INF\oem42.inf') $store '8086' 'C:\Windows' $existsFn $readFn
  if ($p4 -ne 'C:\Windows\INF\oem11.inf') { $fail += "published proxy oem42.inf was not rejected: got '$p4'" }
  $p5 = Select-VendorInfPackage @('C:\Temp\evil.inf', 'C:\Windows\INF\..\Temp\evil.inf') $store '8086' 'C:\Windows' $existsFn $readFn
  if ($p5 -ne 'C:\Windows\INF\oem11.inf') { $fail += "untrusted VendorInf path outside %windir%\INF was not rejected: got '$p5'" }
  $p6 = Select-VendorInfPackage @('oem77.inf') $store '8086' 'C:\Windows' $existsFn $readFn
  if ($p6 -ne 'C:\Windows\INF\oem77.inf') { $fail += "bare leaf vendor-inf.txt entry did not resolve: got '$p6'" }
  $p7 = Select-VendorInfPackage @('oem42.inf', 'oem79.inf') $store '8086' 'C:\Windows' $existsFn $readFn
  if ($p7 -ne 'C:\Windows\INF\oem11.inf') { $fail += "bare leaf poisoned proxy INF was not rejected: got '$p7'" }

  # 7. Windows 10: the store read from INF files (no pnputil /format xml).
  $mtk = ConvertFrom-InfText ("[Version]`r`nSignature=`"`$Windows NT`$`"`r`nClass=Net ; network`r`nProvider=%MTK%`r`nDriverVer=07/12/2024,5.4.0.3049`r`n[MTK.NTamd64]`r`n%Desc%=Install,PCI\VEN_14C3&DEV_7922&SUBSYS_59111A3B`r`n[Strings]`r`nMTK=`"MediaTek, Inc.`"") 'oem12.inf'
  if (-not $mtk -or $mtk.ProviderName -ne 'MediaTek, Inc.' -or $mtk.ClassName -ne 'Net' -or $mtk.OriginalName -ne '' -or
      (Parse-DriverVersion $mtk.DriverVersion) -ne [version]'5.4.0.3049') { $fail += "MediaTek INF fields: $($mtk | Out-String)" }
  $mt02 = ConvertFrom-InfText "[Version]`nClass=Net`nProvider=`"MediaTek, Inc.`"`nDriverVer=01/01/2026,9.0.0.0`n[M]`n%D%=I,PCI\VEN_14C3&DEV_7902" 'oem13.inf'
  $ours = ConvertFrom-InfText "[Version]`nClass=WinAwdlRadio`nProvider=%Provider%`n[Strings]`nProvider=`"winairdrop project`"`n; winawdl_regproxy" 'oem88.inf'
  if ($ours.OriginalName -ne 'winawdl_regproxy.inf' -or $ours.ProviderName -ne 'winairdrop project') { $fail += 'our proxy INF not recognized from its text' }
  $infStore = @($mtk, $mt02, $ours)
  if (@(Get-WindropPublishedInfs $infStore) -join ',' -ne 'oem88.inf') { $fail += 'our published proxy INF not found in an INF-file store' }
  $pick = Select-VendorInfPackage @() $infStore '14C3' 'C:\Windows' { param($p) $false } { param($p) '' } -HardwareId 'PCI\VEN_14C3&DEV_7922'
  if ($pick -ne 'C:\Windows\INF\oem12.inf') { $fail += "MT7922 package from INF files not picked (a newer MT7902 one must not win): got '$pick'" }
  if ($null -ne (Select-VendorInfPackage @() @($mt02, $ours) '14C3' 'C:\Windows' { param($p) $false } { param($p) '' } -HardwareId 'PCI\VEN_14C3&DEV_7922')) { $fail += 'a package for another chip was picked' }

  # 8. USB adapters (TP-Link RTL8832CU, 2357:0150): parsing, WinUSB binding and
  #    vendor hand-back, with the same 4-hex boundary.
  $usbId = 'USB\VID_2357&PID_0150\00E04C000001'
  $usb = Get-UsbVendorDevice $usbId
  if (-not $usb -or $usb.Key -ne '2357:0150' -or $usb.HardwareId -ne 'USB\VID_2357&PID_0150') { $fail += '2357:0150 did not parse as USB' }
  if ($null -ne (Get-UsbVendorDevice 'USB\VID_2357&PID_01500\1')) { $fail += '5-digit PID_01500 parsed as USB' }
  if ($null -ne (Get-UsbVendorDevice 'PCI\VEN_10EC&DEV_C852\1')) { $fail += 'PCI ID parsed as USB' }
  if ((Get-BusVendorDevice $usbId).Key -ne '2357:0150') { $fail += 'bus-agnostic parse missed the USB adapter' }
  if ((Get-BusVendorDevice 'PCI\VEN_10EC&DEV_C852\1').Key -ne '10EC:C852') { $fail += 'bus-agnostic parse missed the PCI card' }
  # Bound to WinUSB with our package -> selected; on the vendor driver -> found
  # by its known ID; an unrelated WinUSB gadget -> ignored.
  $usbStore = @((Drv 'oem44.inf' 'windrop_winusb.inf' 'winairdrop project' 'USBDevice' '03/01/2026 0.1.0.1'))
  $usbPub = @(Get-WindropPublishedInfs $usbStore)
  if ($usbPub -join ',' -ne 'oem44.inf') { $fail += 'WinUSB published INF not found' }
  $usbBound = Dev $usbId 'WinUSB' 'oem44.inf' 'winairdrop project' 'TP-Link RTL8832CU (WinUSB)'
  $pickedUsb = Resolve-RestoreTargetDevice @($usbBound) $usbPub
  if (-not $pickedUsb -or $pickedUsb.InstanceId -ne $usbId) { $fail += 'USB adapter bound to WinUSB was not selected' }
  $usbVendor = Dev $usbId 'rtwlanu' 'oem43.inf' 'TP-Link' 'TP-Link RTL8832CU'
  $pickedUsbVendor = Resolve-RestoreTargetDevice @($usbVendor) @()
  if (-not $pickedUsbVendor -or $pickedUsbVendor.InstanceId -ne $usbId) { $fail += 'USB adapter on its vendor driver was not selected by ID' }
  $usbGadget = Dev 'USB\VID_1234&PID_5678\1' 'WinUSB' 'oem60.inf' 'Microsoft' 'Some WinUSB gadget'
  if ($null -ne (Resolve-RestoreTargetDevice @($usbGadget) @())) { $fail += 'an unrelated WinUSB gadget was wrongly selected' }
  # Vendor hand-back: the TP-Link (or Realtek) Net package, never our WinUSB one.
  $usbVendorStore = @(
    (Drv 'oem43.inf' 'netrtwlanu.inf' 'TP-Link' 'Net' '06/01/2024 10.0.0.1'),
    (Drv 'oem44.inf' 'windrop_winusb.inf' 'winairdrop project' 'USBDevice' '03/01/2026 0.1.0.1')
  )
  $usbPkg = Select-VendorInfPackage @() $usbVendorStore '2357' 'C:\Windows' { param($p) $p -like '*oem43.inf' } { param($p) '%Dev%=Install,USB\VID_2357&PID_0150' } -HardwareId 'USB\VID_2357&PID_0150'
  if ($usbPkg -ne 'C:\Windows\INF\oem43.inf') { $fail += "TP-Link USB vendor fallback picked '$usbPkg', want oem43.inf" }
  # Match MSI's OEM provider even when Windows has several Realtek USB packages.
  $msiId = 'USB\VID_0DB0&PID_991D'
  $msiStore = $usbVendorStore + @((Drv 'oem82.inf' 'netrtwlanu.inf' "Micro-Star INT'L CO., LTD" 'Net' '12/17/2024 5001.19.113.3'))
  $msiPkg = Select-VendorInfPackage @() $msiStore '0DB0' 'C:\Windows' { param($p) $p -like '*oem82.inf' } { param($p) "%MSI_991D.DeviceDesc%=RTL8852cu.ndi,$msiId" } -HardwareId $msiId
  if ($msiPkg -ne 'C:\Windows\INF\oem82.inf') { $fail += "MSI vendor fallback picked '$msiPkg'" }
  $msiDev = Dev "$msiId\1" 'rtwlanu6' 'oem82.inf' 'Micro-Star' 'MSI AXE5400'
  if (-not (Resolve-RestoreTargetDevice @($msiDev) @())) { $fail += 'MSI vendor adapter not found' }
  $usbRealtekStore = @((Drv 'oem45.inf' 'netrtwlanu.inf' 'Realtek Semiconductor Corp.' 'Net' '06/01/2024 10.0.0.2'))
  $usbRtlPkg = Select-VendorInfPackage @() $usbRealtekStore '2357' 'C:\Windows' { param($p) $false } { param($p) '' }
  if ($usbRtlPkg -ne 'C:\Windows\INF\oem45.inf') { $fail += "Realtek USB vendor fallback picked '$usbRtlPkg', want oem45.inf" }
  $winusbInf = ConvertFrom-InfText "[Version]`nClass=USBDevice`nProvider=%Provider%`nCatalogFile=windrop_winusb.cat`n[Strings]`nProvider=`"winairdrop project`"`n; windrop_winusb" 'oem44.inf'
  if ($winusbInf.OriginalName -ne 'windrop_winusb.inf' -or $winusbInf.ProviderName -ne 'winairdrop project') { $fail += 'our WinUSB INF not recognized from its text' }
  # The Realtek RTL8821CU USB adapter (0BDA:C820, composite: MI_00=BT, MI_02=WLAN).
  $usb8821ParentId = 'USB\VID_0BDA&PID_C820\00E04C000001'
  $usb8821BtId     = 'USB\VID_0BDA&PID_C820&MI_00\7&1D92DF5B&0&0000'
  $usb8821Id       = 'USB\VID_0BDA&PID_C820&MI_02\7&1D92DF5B&0&0002'
  $usb8821 = Get-UsbVendorDevice $usb8821Id
  if (-not $usb8821 -or $usb8821.Key -ne '0BDA:C820' -or $usb8821.Interface -ne '02' -or $usb8821.HardwareId -ne 'USB\VID_0BDA&PID_C820&MI_02') { $fail += '0BDA:C820 MI_02 did not preserve interface in HardwareId' }
  if ($KnownUsbCatalogIds -notcontains '0BDA:C820') { $fail += '0BDA:C820 missing from the known USB catalog' }
  if (-not $VendorProfiles.ContainsKey('0BDA')) { $fail += '0BDA USB vendor profile missing' }
  $usb8821Parent = Dev $usb8821ParentId 'usbccgp' 'usb.inf' 'Microsoft' 'USB Composite Device'
  $usb8821Bt     = Dev $usb8821BtId 'BTHUSB' 'bth.inf' 'Realtek' 'Realtek Bluetooth Adapter'
  $usb8821Wifi   = Dev $usb8821Id 'rtwlanu' 'oem50.inf' 'Realtek Semiconductor Corp.' 'Realtek 8821CU Wireless LAN'
  $picked8821 = Resolve-RestoreTargetDevice @($usb8821Parent, $usb8821Bt, $usb8821Wifi) @()
  if (-not $picked8821 -or $picked8821.InstanceId -ne $usb8821Id) { $fail += '0BDA:C820 selected composite parent or Bluetooth instead of MI_02 Wi-Fi' }
  if ($null -ne (Resolve-RestoreTargetDevice @($usb8821Parent, $usb8821Bt) @())) { $fail += '0BDA:C820 non-Wi-Fi interfaces were wrongly selected' }
  $plan8821 = Get-RestoreBindPlan (Dev $usb8821Id 'WinUSB' 'oem44.inf' 'winairdrop project' 'RTL8821CU WinUSB') $usbPub
  if (-not $plan8821 -or $plan8821.Target -ne 'USB\VID_0BDA&PID_C820&MI_02' -or $plan8821.InfMatch -ne 'USB\VID_0BDA&PID_C820&MI_02') { $fail += "0BDA:C820 bind plan dropped MI_02: $($plan8821 | Out-String)" }
  # Windows 11 XML store (no InfText property): verify INF file HardwareId match
  # prevents a newer Realtek 2.5GbE Ethernet driver from being bound to Wi-Fi.
  $win11Store = @(
    (Drv 'oem60.inf' 'rt25cx21x64.inf' 'Realtek' 'Net' '05/01/2025 1125.20.0.1'),
    (Drv 'oem61.inf' 'netrtwlanu.inf'  'Realtek' 'Net' '05/01/2024 1030.44.0.1')
  )
  $win11Files = @{
    'C:\Windows\INF\oem60.inf' = '[Realtek.NTamd64] %Desc%=Install,PCI\VEN_10EC&DEV_8125'
    'C:\Windows\INF\oem61.inf' = '[Realtek.NTamd64] %Desc%=Install,USB\VID_0BDA&PID_C820&MI_02'
  }
  $missingPick = Select-VendorInfPackage @() $win11Store '0BDA' 'C:\Windows' { param($p) $false } { param($p) '' } -HardwareId 'USB\VID_0BDA&PID_C820&MI_02'
  if ($missingPick) { $fail += 'unreadable Win11 INF selected without hardware ID evidence' }
  $win11Pick = Select-VendorInfPackage @() $win11Store '0BDA' 'C:\Windows' { param($p) $win11Files.ContainsKey($p) } { param($p) $win11Files[$p] } -HardwareId 'USB\VID_0BDA&PID_C820&MI_02'
  if ($win11Pick -ne 'C:\Windows\INF\oem61.inf') { $fail += "Windows 11 XML store picked wrong INF (Ethernet over Wi-Fi): got '$win11Pick'" }

  # 9. Board-restricted WCN7850 (17CB:1107): unverified board isolation,
  #    legacy proxy recovery, dual identical adapters, and missing-target fail-closed.
  $qcaUnverId = 'PCI\VEN_17CB&DEV_1107&SUBSYS_12341028&REV_01\4&9999&0&00E9'
  $qcaAId     = 'PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&1111&0&00E0'
  $qcaBId     = 'PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&2222&0&00E1'
  # 9a. Unverified 17CB:1107 running native qcwlan alone must not be selected.
  $qcaUnverNative = Dev $qcaUnverId 'qcwlan' 'oem28.inf' 'Qualcomm Technologies, Inc.' 'Qualcomm FastConnect 7800' 'OK'
  if ($null -ne (Resolve-RestoreTargetDevice @($qcaUnverNative) $pubProxy)) {
    $fail += 'unverified 17CB:1107 running native qcwlan was wrongly selected for restore'
  }
  # 9b. Legacy/unverified 17CB:1107 already bound to our proxy MUST still have a
  #     single-instance restore path (never generic PCI\VEN_17CB&DEV_1107).
  $qcaUnverProxy = Dev $qcaUnverId 'WUDFRd' 'oem42.inf' 'winairdrop project' 'Qualcomm WCN7850 proxy' 'OK'
  $pickedUnverProxy = Resolve-RestoreTargetDevice @($qcaUnverProxy) $pubProxy
  if (-not $pickedUnverProxy -or $pickedUnverProxy.InstanceId -ne $qcaUnverId) {
    $fail += 'unverified 17CB:1107 bound to our proxy was not selected for recovery'
  } else {
    $plan = Get-RestoreBindPlan $pickedUnverProxy $pubProxy
    if (-not $plan -or -not $plan.NeedsBind -or $plan.Mode -ne 'instance' -or $plan.Target -ne $qcaUnverId) {
      $fail += "unverified proxy bind plan wrong: $($plan | Out-String)"
    }
  }
  # 9c. Healthy native verified WCN7850 skips forced re-bind (while still allowing WLAN backup restore).
  $qcaANative = Dev $qcaAId 'qcwlan' 'oem28.inf' 'Qualcomm Technologies, Inc.' 'Qualcomm FastConnect 7800' 'OK'
  $planNative = Get-RestoreBindPlan $qcaANative $pubProxy
  if (-not $planNative -or $planNative.NeedsBind -or $planNative.Mode -ne 'instance' -or $planNative.Target -ne $qcaAId) {
    $fail += "healthy native WCN7850 should skip forced re-bind: $($planNative | Out-String)"
  }
  # 9d. Errored native verified WCN7850 (e.g. Code 10) still re-binds that single instance.
  $qcaAErr = Dev $qcaAId 'qcwlan' 'oem28.inf' 'Qualcomm Technologies, Inc.' 'Qualcomm FastConnect 7800' 'Error'
  $planErr = Get-RestoreBindPlan $qcaAErr $pubProxy
  if (-not $planErr -or -not $planErr.NeedsBind -or $planErr.Mode -ne 'instance' -or $planErr.Target -ne $qcaAId) {
    $fail += "errored WCN7850 should request single-instance bind: $($planErr | Out-String)"
  }
  # 9e. Dual identical verified WCN7850 cards: only the proxy-bound instance is targeted,
  #     regardless of enumeration order, using exact InstanceId rather than generic VID:DID.
  $qcaBProxy = Dev $qcaBId 'WUDFRd' 'oem42.inf' 'winairdrop project' 'Qualcomm WCN7850 proxy' 'OK'
  foreach ($pair in @(@($qcaANative, $qcaBProxy), @($qcaBProxy, $qcaANative))) {
    $pickedDual = Resolve-RestoreTargetDevice $pair $pubProxy
    if (-not $pickedDual -or $pickedDual.InstanceId -ne $qcaBId) {
      $fail += 'dual identical WCN7850 did not select only the proxy-bound instance'
    } else {
      $dualPlan = Get-RestoreBindPlan $pickedDual $pubProxy
      if (-not $dualPlan -or -not $dualPlan.NeedsBind -or $dualPlan.Mode -ne 'instance' -or $dualPlan.Target -ne $qcaBId) {
        $fail += "dual WCN7850 bind plan degraded from exact instance: $($dualPlan | Out-String)"
      }
    }
  }
  # 9f. Missing/unplugged target: when proxy-bound inst_b is absent and only healthy
  #     sibling inst_a remains, forced driver re-bind is skipped; native SetupAPI helper
  #     also fails closed on a missing instance ID without touching any present adapter.
  $pickedAfterUnplug = Resolve-RestoreTargetDevice @($qcaANative) $pubProxy
  if ($pickedAfterUnplug) {
    $unplugPlan = Get-RestoreBindPlan $pickedAfterUnplug $pubProxy
    if ($unplugPlan.NeedsBind) { $fail += 'sibling WCN7850 on healthy qcwlan must not be force-rebound when target is unplugged' }
  }
  if ($PSVersionTable.PSVersion.Major -le 5 -or $IsWindows) {
    if (-not ([System.Management.Automation.PSTypeName]'NekoRestore.NewDev').Type) {
      Add-Type -TypeDefinition $RestoreNativeCode -ErrorAction Stop
    }
    if ([NekoRestore.NewDev]::BindInstance('PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\NONEXISTENT_SELFTEST_0', 'C:\Windows\INF\nonexistent.inf')) {
      $fail += 'BindInstance must fail closed for a missing device instance'
    }
  }
  # 9g. Post-restore outcome verification: never claim success on Error, empty service,
  #     proxy service, or unplugged/missing target.
  $qcaProfile = Get-VendorProfile '17CB'
  $outOk = Get-RestoreOutcome $qcaANative 'qcwlan' $qcaProfile
  if (-not $outOk.Succeeded -or $outOk.Reason -ne 'ok') { $fail += "healthy qcwlan OK should succeed: $($outOk | Out-String)" }
  $outErr = Get-RestoreOutcome $qcaAErr 'qcwlan' $qcaProfile
  if ($outErr.Succeeded -or $outErr.Reason -ne 'driver-error') { $fail += "qcwlan with Status=Error must not report success: $($outErr | Out-String)" }
  $outNoSvc = Get-RestoreOutcome (Dev $qcaAId '' 'oem28.inf' 'Qualcomm Technologies, Inc.' 'Qualcomm FastConnect 7800' 'OK') '' $qcaProfile
  if ($outNoSvc.Succeeded -or $outNoSvc.Reason -ne 'driver-error') { $fail += "empty service must not report success: $($outNoSvc | Out-String)" }
  $outProxy = Get-RestoreOutcome $qcaBProxy 'WUDFRd' $qcaProfile
  if ($outProxy.Succeeded -or $outProxy.Reason -ne 'proxy') { $fail += "proxy service WUDFRd must not report success: $($outProxy | Out-String)" }
  $outMissing = Get-RestoreOutcome $null '' $qcaProfile
  if ($outMissing.Succeeded -or $outMissing.Reason -ne 'missing') { $fail += "missing/unplugged target must report failure: $($outMissing | Out-String)" }

  if ($fail) { $fail | ForEach-Object { Write-Host "FAIL $_" }; exit 1 }
  Write-Host 'restore.ps1 self-test: target resolution, multi-vendor driver selection and poisoned-INF guards passed'
  exit 0
}

# --------------------------------------------------------------- elevation
# What "#Requires -RunAsAdministrator" did, before anything is written.
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
  [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
  Write-Host 'restore.ps1 needs administrator rights: run it from an administrator PowerShell, or double-click restore.cmd.'
  exit 1
}

$state = Join-Path $env:ProgramData 'windrop'
New-Item -ItemType Directory -Force $state | Out-Null
if ((Get-Item -LiteralPath $state -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
  throw "Refusing reparse point: $state"
}
$restoreLog = Join-Path $state 'restore.log'
if ((Test-Path -LiteralPath $restoreLog) -and ((Get-Item -LiteralPath $restoreLog -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
  throw "Refusing reparse point: $restoreLog"
}
Start-Transcript $restoreLog -Force | Out-Null

'1. Stopping windrop'
$svc = Get-Service WinDropService -ErrorAction SilentlyContinue
if ($svc) {
  Stop-Service WinDropService -Force -ErrorAction SilentlyContinue
  Set-Service WinDropService -StartupType Disabled
  '   service stopped and disabled'
}
Get-Process windrop-radio, windrop-radio-iwm, windrop-radio-aic, windrop-radio-rtl, windrop-radio-rtw89, windrop-radio-qca, windrop-radio-mt, windrop-radio-mtk, awdld -ErrorAction SilentlyContinue | Stop-Process -Force
Get-CimInstance Win32_Process -Filter "Name='python.exe'" |
  Where-Object { $_.CommandLine -like '*airdrop*engine.py*' } |
  ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }

'2. Giving the Wi-Fi card back to its vendor driver'
$storeDrivers = @(Get-DriverStore)
$windropInfs = @(Get-WindropPublishedInfs $storeDrivers)

$presentCards = @(Get-PnpDevice -PresentOnly | Where-Object { $_ -and (Get-BusVendorDevice $_.InstanceId) })
$cardCandidates = foreach ($p in $presentCards) {
  $busInfo = Get-BusVendorDevice $p.InstanceId
  $svcName = "$($p.Service)".Trim()
  $needProps = ($ProxyServices -contains $svcName) -or ($KnownCatalogIds -contains $busInfo.Key) -or
               ($KnownUsbCatalogIds -contains $busInfo.Key) -or
               ("$($p.Class)" -in 'WinAwdlRadio', 'USBDevice', 'Net', 'Unknown', '')
  if (-not $needProps) { continue }
  $propSvc = (Get-PnpDeviceProperty -InstanceId $p.InstanceId -KeyName DEVPKEY_Device_Service -ErrorAction SilentlyContinue).Data
  $propInf = (Get-PnpDeviceProperty -InstanceId $p.InstanceId -KeyName DEVPKEY_Device_DriverInfPath -ErrorAction SilentlyContinue).Data
  $propProv = (Get-PnpDeviceProperty -InstanceId $p.InstanceId -KeyName DEVPKEY_Device_DriverProvider -ErrorAction SilentlyContinue).Data
  [pscustomobject]@{
    InstanceId     = $p.InstanceId
    FriendlyName   = $p.FriendlyName
    Status         = $p.Status
    Service        = $(if ($propSvc) { "$propSvc" } else { $svcName })
    DriverInfPath  = $(if ($propInf) { "$propInf" } else { '' })
    DriverProvider = $(if ($propProv) { "$propProv" } else { '' })
  }
}
# Step 3 runs with or without a card: a card already back on its vendor driver
# (or taken out) still left windrop's packages in the driver store (#72).
$removePackages = {
  '3. Removing windrop''s driver packages'
  try {
    @(Get-DriverStore) |
      Where-Object { [IO.Path]::GetFileName("$($_.OriginalName)".Trim()) -in $ProxyInfNames } |
      ForEach-Object { pnputil /delete-driver $_.DriverName /uninstall /force | Out-Null; "   removed $($_.OriginalName) ($($_.DriverName))" }
  } catch { }
}
$dev = Resolve-RestoreTargetDevice $cardCandidates $windropInfs
$bindPlan = $null
if (-not $dev) {
  '   no Wi-Fi card windrop knows or holds is present; nothing to give back'
  & $removePackages
} else {
  $busInfo = Get-BusVendorDevice $dev.InstanceId
  $profile = Get-VendorProfile $busInfo.VendorId
  $bindPlan = Get-RestoreBindPlan $dev $windropInfs
  "   card: $($dev.InstanceId), now $($dev.FriendlyName) ($($dev.Status))"
  $bound = $false
  if ($bindPlan -and (-not $bindPlan.NeedsBind)) {
    "   already running native driver ($($dev.Service), $($dev.Status)); skipping forced driver re-bind"
    $bound = $true
  } else {
    # Vendor package: the one windrop recorded before taking the card (validated
    # so a poisoned proxy INF is never reused), else the newest matching Net
    # package in the driver store for this card's vendor.
    $recorded = @()
    foreach ($f in (Join-Path $state 'vendor-inf.txt'), (Join-Path $state 'service.json')) {
      if (-not (Test-Path -LiteralPath $f)) { continue }
      $text = Get-Content -LiteralPath $f -Raw -ErrorAction SilentlyContinue
      if ($f -like '*.json') { try { $text = ($text | ConvertFrom-Json).VendorInf } catch { $text = $null } }
      if ($text) { $recorded += $text.Trim() }
    }
    $vendor = Select-VendorInfPackage $recorded $storeDrivers $busInfo.VendorId $env:windir -HardwareId $bindPlan.InfMatch
    if ($vendor) {
      "   binding $vendor ($($bindPlan.Mode): $($bindPlan.Target))"
      $job = Start-Job -ScriptBlock {
        param($mode, $target, $v, $code)
        Add-Type -TypeDefinition $code
        if ($mode -eq 'instance') {
          [NekoRestore.NewDev]::BindInstance($target, $v)
        } else {
          $r = $false
          # INSTALLFLAG_FORCE: the vendor's INF ranks higher anyway, but the proxy is bound now.
          [NekoRestore.NewDev]::UpdateDriverForPlugAndPlayDevicesW([IntPtr]::Zero, $target, $v, 1, [ref]$r)
        }
      } -ArgumentList $bindPlan.Mode, $bindPlan.Target, $vendor, $RestoreNativeCode
      # The call has been seen to block for minutes: wait at most 90 s, then check.
      if (Wait-Job $job -Timeout 90) { $bound = [bool](Receive-Job $job | Select-Object -Last 1) }
      Remove-Job $job -Force -ErrorAction SilentlyContinue
    } else {
      "   $($profile.Name)'s driver package was not found in the driver store"
    }
  }

  & $removePackages

  # If the bind did not take, or the vendor driver landed in Error (e.g. Code 10
  # after a crash or sleep), restart first and then re-detect the card: with
  # windrop's packages gone, the vendor's is the best match left. Skip if the
  # target instance is no longer present (unplugged) or was already healthy native.
  $now = Get-PnpDevice -PresentOnly -InstanceId $dev.InstanceId -ErrorAction SilentlyContinue
  $service = if ($now) { (Get-PnpDeviceProperty -InstanceId $dev.InstanceId -KeyName DEVPKEY_Device_Service -ErrorAction SilentlyContinue).Data } else { $null }
  if ($now -and $bindPlan.NeedsBind -and $service -and ($service -notin $ProxyServices) -and ("$($now.Status)".Trim() -ne 'OK')) {
    "   restarting the card (status: $($now.Status))"
    pnputil /restart-device $dev.InstanceId | Out-Null
    Start-Sleep 3
    $now = Get-PnpDevice -PresentOnly -InstanceId $dev.InstanceId -ErrorAction SilentlyContinue
    $service = if ($now) { (Get-PnpDeviceProperty -InstanceId $dev.InstanceId -KeyName DEVPKEY_Device_Service -ErrorAction SilentlyContinue).Data } else { $null }
  }
  $stillErrored = $now -and ($bindPlan.NeedsBind) -and ("$($now.Status)".Trim() -ne 'OK')
  if ($now -and ($bindPlan.NeedsBind -or ($service -in $ProxyServices)) -and (-not $bound -or $service -in $ProxyServices -or $stillErrored)) {
    '   re-detecting the card'
    pnputil /remove-device $dev.InstanceId | Out-Null
    pnputil /scan-devices | Out-Null
    Start-Sleep 5
  }
}

'4. Saved Wi-Fi networks'
# The service backs up Windows' saved networks before taking the card; add
# back any the Wi-Fi interface lacks now (it can come back under a new GUID).
$backupRoot = Join-Path $state 'wlan-backup'
$backup = $null
if ($dev -and (Test-Path -LiteralPath $backupRoot)) {
  Start-Service WlanSvc -ErrorAction SilentlyContinue
  for ($i = 0; $i -lt 30; $i++) {
    $adapters = @(Get-NetAdapter -Physical -ErrorAction SilentlyContinue | Where-Object { $_.PnPDeviceID -eq $dev.InstanceId -and $_.Status -ne 'Not Present' })
    if ($adapters.Count -eq 1) { break }
    Start-Sleep 1
  }
  if ($adapters.Count -eq 1) {
    $wifi = $adapters[0]
    # The primary backup remains flat. A second owner's snapshot is stored in a subdirectory.
    $folders = @(Get-Item -LiteralPath $backupRoot) + @(Get-ChildItem -LiteralPath $backupRoot -Directory | Where-Object { $_.Name -match '^[A-Fa-f0-9]{64}$' })
    foreach ($folder in $folders) {
      if ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
      try { $index = Get-Content -LiteralPath (Join-Path $folder.FullName 'index.json') -Raw -Encoding UTF8 -ErrorAction Stop | ConvertFrom-Json -ErrorAction Stop } catch { continue }
      if (Test-WlanBackupOwner $index $dev.InstanceId $wifi.InterfaceGuid) { $backup = $folder.FullName; break }
    }
  }
}
if ($backup) {
  # The interface's own profiles, read back through netsh (its text output is localized).
  $tmp = Join-Path $state 'wlan-current'
  Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
  New-Item -ItemType Directory -Force $tmp | Out-Null
  netsh wlan export profile interface="$($wifi.Name)" folder="$tmp" | Out-Null
  $have = @(Get-ChildItem $tmp -Filter *.xml | ForEach-Object { try { ([xml](Get-Content $_.FullName -Raw)).WLANProfile.name } catch { } })
  Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
  $added = 0
  foreach ($f in Get-ChildItem $backup -Filter *.xml) {
    try { $name = ([xml](Get-Content $f.FullName -Raw)).WLANProfile.name } catch { continue }
    if ($have -contains $name) { continue }
    netsh wlan add profile filename="$($f.FullName)" interface="$($wifi.Name)" user=all | Out-Null
    if ($LASTEXITCODE -eq 0) { $added++ }
  }
  "   restored $added saved network(s)"
} else {
  '   no matching backup or Windows WLAN interface for this card'
}

'5. Network'
Get-NetAdapter -Name windrop -ErrorAction SilentlyContinue | Disable-NetAdapter -Confirm:$false -ErrorAction SilentlyContinue
Set-Service WlanSvc -StartupType Automatic -ErrorAction SilentlyContinue
Start-Service WlanSvc -ErrorAction SilentlyContinue

''
$after = if ($dev) {
  Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -eq $dev.InstanceId } | Select-Object -First 1
}
if (-not $after -and $dev -and (-not $bindPlan -or $bindPlan.Mode -ne 'instance')) {
  $after = Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object {
    if (-not $busInfo) { return $false }
    $candBus = Get-BusVendorDevice $_.InstanceId
    if (-not $candBus -or $candBus.Key -ne $busInfo.Key) { return $false }
    if ($busInfo.HardwareId -and $candBus.HardwareId -ne $busInfo.HardwareId) { return $false }
    if ($_.InstanceId -like 'USB\*' -and -not (Test-RestoreUsbInterfaceAllowed $candBus)) { return $false }
    return $true
  } | Select-Object -First 1
}
$exitCode = 0
if ($dev) {
  $afterProfile = if ($after) {
    $afterBus = Get-BusVendorDevice $after.InstanceId
    Get-VendorProfile $(if ($afterBus) { $afterBus.VendorId } else { '' })
  } else {
    $profile
  }
  $service = if ($after) { (Get-PnpDeviceProperty -InstanceId $after.InstanceId -KeyName DEVPKEY_Device_Service -ErrorAction SilentlyContinue).Data } else { '' }
  if ($after) {
    "Wi-Fi card: $($after.FriendlyName), driver service $service, status $($after.Status)"
  }
  $outcome = Get-RestoreOutcome $after "$service" $afterProfile
  $outcome.Message
  if (-not $outcome.Succeeded) { $exitCode = 1 }
}
if ($Uninstall) {
  $un = Join-Path $env:ProgramFiles 'windrop\uninstall.ps1'
  if (Test-Path $un) { 'Uninstalling windrop'; & $un }
}
Stop-Transcript | Out-Null
if ($exitCode -ne 0) { exit $exitCode }
