# Values shared by the driver packaging, take-card and give-card scripts.
# Adapted from winawdl's scripts\driver-settings.ps1 for Intel AX201 cards.
$repoRoot = Split-Path $PSScriptRoot -Parent

$DriverSettings = @{
  InfName      = 'winawdl_regproxy.inf'
  BuildDir     = "$repoRoot\driver\regproxy\build"
  PackageDir   = "$repoRoot\driver\regproxy\build\package"
  PackageFiles = @('winawdl_regproxy.inf', 'winawdl_regproxy.dll')
  CertSubject  = 'CN=winairdrop driver signing (local test)'
  CertFile     = 'winairdrop-signing.cer'
  # The cards the Intel radios drive: Qu/QuZ CNVi, AX200,
  # AX210 family, the Bz AX203, experimental BE200/BE201, Ma AX211, and
  # experimental 8000-family AC 8265.
  DeviceIds    = @('43F0', 'A0F0', '02F0', '06F0', '34F0', '3DF0', '4DF0', '2723', '2725', '272B', '7A70', '7AF0', '51F0', '51F1', '54F0', '7F70', '7740', 'A840', '7E40', 'A370', '2526', '24FD')
  # Experimental Realtek PCIe card: RTL8821CE. The regproxy INF already binds the
  # generic PCI\VEN_10EC&DEV_C821 hardware ID, so take-card/give-card find it too.
  RtlDeviceIds = @('C821')
  TrustStores  = @('Root', 'TrustedPublisher')
}

# The WinUSB package for the USB adapters the radio drives over libusb. No
# custom DLL: the INF binds the system WinUSB, so only the INF is staged and
# only the catalog is signed. It shares the register proxy's signing cert and
# trust stores.
$WinUsbSettings = @{
  InfName      = 'windrop_winusb.inf'
  SourceDir    = "$repoRoot\driver\winusb"
  PackageDir   = "$repoRoot\driver\winusb\build\package"
  PackageFiles = @('windrop_winusb.inf')
  CertSubject  = $DriverSettings.CertSubject
  CertFile     = $DriverSettings.CertFile
  # 'vendor:device' USB IDs the radio drives (TP-Link RTL8832CU, C8852C die;
  # Realtek RTL8821CU/RTL8851BU whose Wi-Fi function is interface MI_02;
  # Realtek RTL8811CU; MSI AXE5400; UGREEN AIC8800DC).
  UsbIds       = @('2357:0150', '0DB0:991D', '0BDA:C820', '0BDA:C811', '0BDA:B851', 'A69C:88DE')
  TrustStores  = $DriverSettings.TrustStores
}

function Get-PublishedPackages {
  $store = [xml](pnputil /enum-drivers /format xml | Out-String)
  $store.PnpUtil.Driver |
    Where-Object { $_.OriginalName -eq $DriverSettings.InfName -and
                   $_.ProviderName -eq 'winairdrop project' } |
    ForEach-Object { $_.DriverName }
}

function Get-PublishedWinUsbPackages {
  $store = [xml](pnputil /enum-drivers /format xml | Out-String)
  $store.PnpUtil.Driver |
    Where-Object { $_.OriginalName -eq $WinUsbSettings.InfName -and
                   $_.ProviderName -eq 'winairdrop project' } |
    ForEach-Object { $_.DriverName }
}

function Test-IntelWifiCardId {
  param([string]$InstanceId, [string]$FriendlyName)
  if ($InstanceId -notmatch '^PCI\\VEN_8086&DEV_') { return $false }
  $matched = $DriverSettings.DeviceIds | Where-Object {
    if ($_ -eq 'A840') {
      $InstanceId -match '^PCI\\VEN_8086&DEV_A840(?=&|\\|$)' -and $FriendlyName -notmatch '\bBE211\b'
    } else {
      $InstanceId -match "^PCI\\VEN_8086&DEV_$_(?=&|\\|$)"
    }
  }
  return [bool]$matched
}

function Get-WifiCard {
  Get-PnpDevice -PresentOnly |
    Where-Object {
      $id = $_.InstanceId
      $name = $_.FriendlyName
      $intel = Test-IntelWifiCardId -InstanceId $id -FriendlyName $name
      $realtek = $id -match '^PCI\\VEN_10EC&DEV_' -and
        ($DriverSettings.RtlDeviceIds | Where-Object { $id -match "^PCI\\VEN_10EC&DEV_$_(?=&|\\|$)" })
      $intel -or $realtek
    } |
    Select-Object -First 1
}

# The USB adapter the radio drives over WinUSB, by its generic VID/PID with a
# 4-hex boundary (a 5-digit PID can never match).
function Get-WinUsbCard {
  # A composite adapter (RTL8821CU 0BDA:C820) exposes its Wi-Fi function as MI_02;
  # bind that interface, never the USB composite parent or its Bluetooth sibling.
  $pattern = '^USB\\(?:' + (($WinUsbSettings.UsbIds | ForEach-Object {
                $v, $d = $_ -split ':'
                if ($v -eq '0BDA' -and $d -in 'C820','B851') { "VID_$v&PID_$d&MI_02" } else { "VID_$v&PID_$d" }
              }) -join '|') + ')(?=&|\\|$)'
  Get-PnpDevice -PresentOnly |
    Where-Object { $_.InstanceId -match $pattern } |
    Select-Object -First 1
}

function Get-WifiCardHardwareId {
  $card = Get-WifiCard
  if (-not $card) { return $null }
  # The generic ID the INF matches, e.g. PCI\VEN_8086&DEV_43F0.
  ($card.InstanceId -split '&SUBSYS')[0]
}

function Get-WinUsbCardHardwareId {
  $card = Get-WinUsbCard
  if (-not $card) { return $null }
  # The hardware ID the INF matches: the interface ID for a composite adapter
  # (USB\VID_0BDA&PID_C820&MI_02) and the generic ID for a single-function one.
  if ("$($card.InstanceId)" -match '^(USB\\VID_[0-9A-Fa-f]{4}&PID_[0-9A-Fa-f]{4}(?:&MI_[0-9A-Fa-f]{2})?)(?:&|\\|$)') {
    return $Matches[1].ToUpper()
  }
  return $null
}

# Realtek USB Wi-Fi adapters power on in "driver CD" mode (USB\VID_0BDA&PID_1A2B)
# and must be switched to the Wi-Fi function before any driver binds them. The
# vendor driver does this when it loads; while the card is taken by WinUSB there
# is no vendor driver to do it, so a power cycle leaves only the virtual CD.
# Ejecting the CD is the mode switch (usb_modeswitch's StandardEject for
# 0bda:1a2b): lock the volume, dismount it, then IOCTL_STORAGE_EJECT_MEDIA. A bare
# eject without dismount stalls. Returns $true once the Wi-Fi function appears.
function Switch-RealtekCdMode {
  $cd = Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue |
        Where-Object { $_.InstanceId -match '^USB\\VID_0BDA&PID_1A2B(?=&|\\|$)' }
  if (-not $cd) { return $false }
  $drive = (Get-CimInstance Win32_CDROMDrive -ErrorAction SilentlyContinue |
            Where-Object { $_.PNPDeviceID -like 'USBSTOR\CDROM&VEN_RTK&PROD_DRIVER_STORAGE*' } |
            Select-Object -First 1).Drive
  if (-not $drive) {
    Write-Warning 'Realtek driver CD is present but has no drive letter; cannot switch it to Wi-Fi mode.'
    return $false
  }
  if (-not ('Windrop.UsbCdMode' -as [type])) {
    Add-Type -Namespace Windrop -Name UsbCdMode -MemberDefinition '
[DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
public static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr sa, uint disp, uint flags, IntPtr tmpl);
[DllImport("kernel32.dll", SetLastError = true)]
public static extern bool DeviceIoControl(IntPtr h, uint code, IntPtr inb, uint insz, IntPtr outb, uint outsz, out uint ret, IntPtr ov);
[DllImport("kernel32.dll", SetLastError = true)]
public static extern bool CloseHandle(IntPtr h);
'
  }
  $h = [Windrop.UsbCdMode]::CreateFileW("\\.\$drive", 3221225472, 3, [IntPtr]::Zero, 3, 0, [IntPtr]::Zero)
  if ($h -eq [IntPtr]::Zero -or $h -eq [IntPtr](-1)) {
    Write-Warning "Cannot open the Realtek driver CD ($drive) to switch it to Wi-Fi mode."
    return $false
  }
  $ret = 0
  [Windrop.UsbCdMode]::DeviceIoControl($h, 0x90018, [IntPtr]::Zero, 0, [IntPtr]::Zero, 0, [ref]$ret, [IntPtr]::Zero) | Out-Null
  [Windrop.UsbCdMode]::DeviceIoControl($h, 0x90020, [IntPtr]::Zero, 0, [IntPtr]::Zero, 0, [ref]$ret, [IntPtr]::Zero) | Out-Null
  [Windrop.UsbCdMode]::DeviceIoControl($h, 0x2D4808, [IntPtr]::Zero, 0, [IntPtr]::Zero, 0, [ref]$ret, [IntPtr]::Zero) | Out-Null
  [Windrop.UsbCdMode]::CloseHandle($h) | Out-Null
  $deadline = (Get-Date).AddSeconds(10)
  while ((Get-Date) -lt $deadline) {
    if (Get-WinUsbCard) { return $true }
    Start-Sleep -Milliseconds 500
  }
  return [bool](Get-WinUsbCard)
}

function Show-WifiCardDriver {
  $card = Get-WifiCard
  if (-not $card) { 'No supported Intel or Realtek Wi-Fi card found.'; return }
  $service = (Get-PnpDeviceProperty -InstanceId $card.InstanceId `
                -KeyName DEVPKEY_Device_Service).Data
  $inf = (Get-PnpDeviceProperty -InstanceId $card.InstanceId `
            -KeyName DEVPKEY_Device_DriverInfPath).Data
  "Wi-Fi card: $($card.FriendlyName)"
  "  status $($card.Status), problem code $($card.ConfigManagerErrorCode)"
  "  service $service, driver package $inf"
}

function Show-WinUsbCardDriver {
  $card = Get-WinUsbCard
  if (-not $card) { 'No supported USB Wi-Fi adapter found.'; return }
  $service = (Get-PnpDeviceProperty -InstanceId $card.InstanceId `
                -KeyName DEVPKEY_Device_Service).Data
  $inf = (Get-PnpDeviceProperty -InstanceId $card.InstanceId `
            -KeyName DEVPKEY_Device_DriverInfPath).Data
  "USB Wi-Fi adapter: $($card.FriendlyName)"
  "  status $($card.Status), problem code $($card.ConfigManagerErrorCode)"
  "  service $service, driver package $inf"
}

# True when some network other than the Wi-Fi card is up, so taking the card
# does not cut this PC off.
function Test-OtherNetwork {
  $cardIds = @(@(Get-WifiCard) + @(Get-WinUsbCard) | Where-Object { $_ } |
               ForEach-Object { $_.InstanceId })
  $others = Get-NetAdapter -Physical -ErrorAction SilentlyContinue |
    Where-Object { $_.Status -eq 'Up' -and $_.PnPDeviceID -notin $cardIds }
  [bool]$others
}

if ($MyInvocation.InvocationName -ne '.' -and ($args -contains '-SelfTest')) {
  $fail = @()
  $intel8265 = 'PCI\VEN_8086&DEV_24FD&SUBSYS_10108086&REV_78'
  if (-not (Test-IntelWifiCardId -InstanceId $intel8265 -FriendlyName 'Intel(R) Dual Band Wireless-AC 8265')) { $fail += '24FD not matched' }
  $badIntel8265 = 'PCI\VEN_8086&DEV_24FD0&SUBSYS_10108086&REV_78'
  if (Test-IntelWifiCardId -InstanceId $badIntel8265 -FriendlyName 'Intel(R) Dual Band Wireless-AC 8265') { $fail += '24FD0 matched (5-digit device ID)' }
  $ok = 'PCI\VEN_10EC&DEV_C821&SUBSYS_C02417AA&REV_00'
  if (-not ($DriverSettings.RtlDeviceIds | Where-Object { $ok -match "^PCI\\VEN_10EC&DEV_$_(?=&|\\|$)" })) { $fail += 'C821 not matched' }
  $bad = 'PCI\VEN_10EC&DEV_C8210&SUBSYS_C02417AA&REV_00'
  if ($DriverSettings.RtlDeviceIds | Where-Object { $bad -match "^PCI\\VEN_10EC&DEV_$_(?=&|\\|$)" }) { $fail += 'C8210 matched (5-digit PID)' }
  if ($fail.Count) { $fail | ForEach-Object { Write-Error $_ }; exit 1 }
  'driver-settings selftest: ok'
  exit 0
}
