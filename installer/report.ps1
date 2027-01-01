# windrop diagnostic report: everything a bug report needs, in one file.
# Start menu -> "windrop - diagnostic report", the tray menu, or run this.
# Needs administrator rights (the service's logs and the driver state are
# readable by administrators only); it asks for them itself.
#
# Writes two files to the Desktop:
#   windrop-report-<time>.md   summary, bring-up checklist, system, card,
#                               network, key log lines (paste into an issue)
#   windrop-logs-<time>.txt    the full logs (attach to the issue)
# SSIDs, MAC addresses, private IP addresses, the user name and the computer
# name are replaced by placeholders. Nothing is sent anywhere.
#
# -SelfTest checks the card classification and report summaries with fixtures.
# It exits 0 (all pass) or 1 and needs no administrator rights or hardware.
param(
  [string]$OutDir = '',
  [string]$UserData = '',
  [string]$UserName = '',
  [switch]$NoOpen,
  [switch]$SelfTest
)
$ErrorActionPreference = 'Continue'
Set-StrictMode -Off
# Run-Netsh decodes with the user's OEM code page: read it before the change below.
$OemCodePage = [Globalization.CultureInfo]::CurrentCulture.TextInfo.OEMCodePage
# -match, -like and ToUpper() follow the current culture. In Turkish, "i" and "I"
# are not the same letter, so "pci\ven_..." would not match "PCI\VEN_...".
[Threading.Thread]::CurrentThread.CurrentCulture = [Globalization.CultureInfo]::InvariantCulture

# ------------------------------------------------ Wi-Fi card classification
# What a wireless card is and why windrop does or does not run on it, from its
# PCI (or USB) ID and, for shared IDs, its name. Without this a report from a PC with a Realtek,
# MediaTek or newer Intel card said only "no supported Intel card found", which
# did not tell an unlisted device ID from a broken driver (#16). Pure data, so
# -SelfTest can check it without hardware.
#
# The supported IDs are iwxradio/src/cards.h's kDeviceIds, the register
# proxy's INF and install.ps1's check: keep them in step.
$SupportedIntelIds = @('43F0', 'A0F0', '02F0', '06F0', '34F0', '3DF0', '4DF0', '2723', '2725', '7A70', '7AF0', '51F0', '51F1', '54F0', '7F70', '7740', 'A840', '7E40', 'E440')
# Known Wi-Fi chips, 'vendor:device' -> kind, name. Used to name the chip and to
# find a card that has no driver (it is then no network adapter). Never used to
# call a device wireless by its vendor alone: Intel and Realtek make Ethernet
# chips too (10EC:8168, 8086:15xx), which must not show up here.
$WifiChips = @{
  # Intel AC 3165 cannot run AWDL; LAN protocols can use Windows' native Wi-Fi driver.
  '8086:3165' = @('lan-share-only', 'Intel Dual Band Wireless-AC 3165')
  # Intel cards cards.h knows but cannot run: no firmware upstream.
  '8086:2720' = @('intel-fw', 'Intel QnJ')
  '8086:2726' = @('intel-fw', 'Intel SnJ')
  '8086:2729' = @('intel-fw', 'Intel Ma (Meteor Lake CNVi)')
  # Intel cards before the AX200 generation (Linux iwlwifi's 7000/8000/9000 device
  # IDs): upstream has firmware, but loading it and the queues work differently.
  '8086:08B1' = @('intel-old', 'Intel Wireless-AC 7260')
  '8086:08B2' = @('intel-old', 'Intel Wireless-AC 7260')
  '8086:08B3' = @('intel-old', 'Intel Wireless-AC 3160')
  '8086:08B4' = @('intel-old', 'Intel Wireless-AC 3160')
  '8086:095A' = @('intel-old', 'Intel Wireless-AC 7265')
  '8086:095B' = @('intel-old', 'Intel Wireless-AC 7265')
  '8086:3166' = @('intel-old', 'Intel Wireless-AC 3165')
  '8086:24FB' = @('intel-old', 'Intel Wireless-AC 3168')
  '8086:24F3' = @('intel-old', 'Intel Wireless-AC 8260')
  '8086:24F4' = @('intel-old', 'Intel Wireless-AC 8260')
  '8086:24FD' = @('supported-iwm', 'Intel Wireless-AC 8265 (8000, experimental)')
  '8086:2526' = @('supported-iwm', 'Intel Wireless-AC 9260 (9000, experimental)')
  '8086:9DF0' = @('intel-old', 'Intel Wireless-AC 9560 (8th/9th gen Core)')
  '8086:A370' = @('supported-iwm', 'Intel Wireless-AC 9560 (9000, experimental)')
  # Intel Wi-Fi 7 (Linux iwlwifi's Bz/Gl/Sc device IDs): BE200 and the
  # BE201-class FM radio are experimental (Concurrent and on-demand).
  '8086:272B' = @('intel-be-exp', 'Intel BE200 (Wi-Fi 7)')
  '8086:A840' = @('intel-be-exp', 'Intel BE201 (Wi-Fi 7, CNVi)')
  '8086:E440' = @('intel-be-exp', 'Intel BE211 (Panther Lake, Wi-Fi 7)') # 0094 is an AX211, below
  '8086:E340' = @('intel-be', 'Intel Wi-Fi 7 (CNVi)')
  '8086:D340' = @('intel-be', 'Intel Wi-Fi 7 (CNVi)')
  # Realtek (Linux rtw88/rtw89 device IDs). RTL8852BE/RTL8852CE are natively
  # supported via windrop's built-in devourer backend (on-demand AirDrop).
  '10EC:C852' = @('supported-rtl', 'Realtek RTL8852CE')
  # MediaTek MT7902: built-in mt76 port (windrop-radio-mt.exe, 5 GHz Wi-Fi beside AirDrop or on-demand).
  '14C3:7902' = @('supported-mtk', 'MediaTek MT7902')
  '10EC:8852' = @('rtl', 'Realtek RTL8852AE')
  '10EC:A85A' = @('rtl', 'Realtek RTL8852AE')
  '10EC:B852' = @('supported-rtl', 'Realtek RTL8852BE')
  '10EC:B85B' = @('supported-rtl', 'Realtek RTL8852BE')
  '10EC:B851' = @('rtl', 'Realtek RTL8851BE')
  '10EC:8922' = @('supported-rtw89', 'Realtek RTL8922AE')
  '10EC:892B' = @('supported-rtw89', 'Realtek RTL8922AE-VS')
  '10EC:C822' = @('supported-rtl', 'Realtek RTL8822CE (experimental)')
  '10EC:B822' = @('rtl', 'Realtek RTL8822BE')
  '10EC:C821' = @('supported-rtl', 'Realtek RTL8821CE (experimental)')
  '10EC:D723' = @('rtl', 'Realtek RTL8723DE')
  '10EC:B723' = @('rtl', 'Realtek RTL8723BE')
  # MediaTek, also sold as AMD RZ6xx/RZ7xx (Linux mt76).
  '14C3:7920' = @('supported-mtk', 'MediaTek MT7920')
  '14C3:7961' = @('supported-mtk', 'MediaTek MT7921')
  '14C3:0608' = @('supported-mtk', 'MediaTek MT7921 (AMD RZ608)')
  '14C3:7922' = @('supported-mtk', 'MediaTek MT7922')
  '0B48:7922' = @('supported-mtk', 'MediaTek MT7922')
  '14C3:0616' = @('supported-mtk', 'MediaTek MT7922 (AMD RZ616)')
  '14C3:7925' = @('supported-mt7925', 'MediaTek MT7925')
  '14C3:0717' = @('supported-mt7925', 'MediaTek MT7925 (AMD RZ717)')
  '14C3:7927' = @('supported-mt7927', 'MediaTek MT7927 (Wi-Fi 7)')
  '14C3:6639' = @('supported-mt7927', 'MediaTek MT7927 (Wi-Fi 7)')
  '14C3:0738' = @('supported-mt7927', 'MediaTek MT7927 (AMD RZ738)')
  '14C3:7663' = @('mtk', 'MediaTek MT7663')
  '14C3:7615' = @('mtk', 'MediaTek MT7615')
  # Qualcomm (Linux ath11k/ath12k) and Qualcomm Atheros (ath10k/ath9k).
  '17CB:1101' = @('qcom', 'Qualcomm QCA6390')
  '17CB:1103' = @('qcom', 'Qualcomm WCN6855 (FastConnect 6800/6900)')
  '17CB:1107' = @('qcom-unverified', 'Qualcomm WCN7850 (FastConnect 7800)')
  '168C:003E' = @('qcom', 'Qualcomm Atheros QCA6174')
  '168C:0042' = @('qcom', 'Qualcomm Atheros QCA9377')
  '168C:0036' = @('qcom', 'Qualcomm Atheros QCA9565')
  '168C:0034' = @('qcom', 'Qualcomm Atheros AR9462')
  '168C:0032' = @('qcom', 'Qualcomm Atheros AR9485')
  # Broadcom (Linux brcmfmac/b43/wl).
  '14E4:43A0' = @('bcm', 'Broadcom BCM4360')
  '14E4:43B1' = @('bcm', 'Broadcom BCM4352')
  '14E4:43A3' = @('bcm', 'Broadcom BCM4350')
  '14E4:43BA' = @('bcm', 'Broadcom BCM43602')
  '14E4:4464' = @('bcm', 'Broadcom BCM4364')
  '14E4:4331' = @('bcm', 'Broadcom BCM4331')
  '14E4:4353' = @('bcm', 'Broadcom BCM43224')
  '14E4:4357' = @('bcm', 'Broadcom BCM43225')
  # MSI AXE5400 (USB 0DB0:991D, single-function C8852C die), driven over libusb/WinUSB.
  '0DB0:991D' = @('supported-rtl-usb', 'MSI AXE5400 (RTL8852CU, experimental)')
  # TP-Link USB adapters (Realtek silicon under TP-Link's own USB VID), driven
  # over libusb/WinUSB. The RTL8832CU is the C8852C die the RTL backend runs.
  '2357:0150' = @('supported-rtl-usb', 'TP-Link RTL8832CU (USB)')
  # Realtek RTL8821CU (USB 0BDA:C820, MI_02 WLAN function, Jaguar2 C8821C).
  '0BDA:C820' = @('supported-rtl-usb', 'Realtek RTL8821CU (USB, experimental)')
  # Realtek RTL8811CU (USB 0BDA:C811, single Wi-Fi interface, the same Jaguar2 C8821C).
  '0BDA:C811' = @('supported-rtl-usb', 'Realtek RTL8811CU (USB, experimental)')
  # Realtek RTL8851BU (USB 0BDA:B851, MI_02 WLAN, native AX 1SS Kestrel path).
  '0BDA:B851' = @('supported-rtl-usb', 'Realtek RTL8851BU (USB, experimental)')
  # UGREEN AIC8800DC (USB A69C:88DE, 2.4 GHz ch 6 WinUSB backend).
  'A69C:88DE' = @('supported-aic-usb', 'UGREEN AIC8800DC (USB, experimental)')
}
# kind -> what the report says, and a hint for the reader (may be empty).
$WifiKinds = @{
  'supported'     = @('supported by windrop', '')
  'supported-iwm' = @('supported by windrop (experimental, on-demand AirDrop; built-in Intel 8000/9000-series iwm backend)', 'Windows keeps Wi-Fi normally; windrop takes the card only during AirDrop transfers. The AC 9560 can also join Wi-Fi beside AirDrop when the router is on channel 44, 149 or 6. The AC 8265 path is not yet verified on hardware; please post a diagnostic report in an issue whether it works or not.')
  'lan-share-only' = @('not supported for AirDrop; LAN-share-only mode is available', 'Keep the Windows Wi-Fi driver. Xiaomi HyperOS Share uses the normal LAN; windrop must not take over this card.')
  'supported-mtk' = @('supported by windrop (5 GHz Wi-Fi beside AirDrop, or on-demand; built-in MediaTek backend)', 'Joins 5 GHz Wi-Fi beside AirDrop, or runs on demand while Windows keeps Wi-Fi.')
  'supported-mt7925' = @('supported by windrop (5 GHz Wi-Fi beside AirDrop, or on-demand; built-in MediaTek MT7925 backend)', 'Joins 5 GHz Wi-Fi beside AirDrop, or runs on demand while Windows keeps Wi-Fi.')
  'supported-mt7927' = @('supported by windrop (experimental, on-demand AirDrop; built-in MediaTek MT7927 backend)', 'Windows keeps Wi-Fi normally; windrop takes the card only during AirDrop transfers. Please post a diagnostic report in an issue whether it works or not.')
  'supported-rtl' = @('supported by windrop (on-demand AirDrop, built-in Realtek devourer backend: RTL8821CE/RTL8822CE/RTL8852BE/RTL8852CE)', 'Windows keeps Wi-Fi normally; windrop takes the card only during AirDrop transfers.')
  'supported-rtw89' = @('supported by windrop (on-demand AirDrop, built-in RTL8922AE backend)', 'Windows keeps Wi-Fi normally; windrop takes the card only during AirDrop transfers.')
  'supported-qca' = @('supported by windrop (on-demand AirDrop, plus opt-in experimental Concurrent Wi-Fi on E0E617AA; built-in Qualcomm WCN7850 backend; boards E0F7105B, 80001EAC and E0E617AA)', 'Runs on demand on E0F7105B and 80001EAC while Windows keeps Wi-Fi, and supports opt-in experimental Concurrent Wi-Fi (2.4 GHz DBS or 5 GHz) beside AirDrop on E0E617AA. Uses the exact BDF of the board (subsystem 105b:e0f7, 1eac:8000 or 17aa:e0e6, experimental; qmi-chip-id=2,qmi-board-id=255), never a generic one.')
  'qcom-unverified' = @('not supported: unverified Qualcomm WCN7850 OEM board (keeping qcwlan)', 'Automatic takeover is currently restricted to subsystems E0F7105B, 80001EAC and E0E617AA. Keep Qualcomm qcwlan in place on other OEM boards until an exact BDF and hand-back are verified.')
  'supported-rtl-usb' = @('supported by windrop (on-demand AirDrop, USB WinUSB backend)', 'Windows keeps Wi-Fi normally; windrop takes the adapter only during AirDrop transfers.')
  'supported-aic-usb' = @('supported by windrop (experimental, on-demand AirDrop, 2.4 GHz channel 6; USB WinUSB backend)', 'Windows keeps Wi-Fi normally; windrop takes the adapter only during AirDrop transfers.')
  'intel-fw'      = @('not supported: its firmware is not shipped upstream', 'windrop runs the Intel cards whose firmware ForbiddenItlwm ships (API 68); this one has none there.')
  'intel-old'     = @('not supported: an older Intel generation that needs a separate radio driver', 'Adding its ID is not enough, so windrop has no plan for it. An Intel AX200 or AX210 works if the laptop accepts another card.')
  'intel-be-exp'  = @('supported by windrop (experimental, Concurrent Wi-Fi beside AirDrop or on-demand)', 'Joins Wi-Fi beside AirDrop or runs on demand while Windows keeps Wi-Fi. Please post a diagnostic report in an issue whether it works or not.')
  'intel-be211'   = @('not supported: Intel BE211 uses an unported WH radio', 'The BE211 needs different firmware from the BE201 despite sharing PCI ID 8086:A840.')
  'intel-be'      = @('not supported: this Intel Wi-Fi 7 card is not ported yet', 'Among Intel Wi-Fi 7 cards windrop runs only the BE200, the BE201 and the Panther Lake BE211, all experimental; others need a port (docs/BE200.md).')
  'intel-other'   = @('not supported: an Intel device ID windrop does not know', 'Please post this report in an issue: if upstream ships firmware for this card, its ID can be added.')
  'rtl'           = @('not supported: Realtek', 'Among Realtek chips, windrop currently has built-in support for RTL8852BE (10EC:B852/B85B), RTL8852CE (10EC:C852), and RTL8922AE (10EC:8922) only.')
  'mtk'           = @('not supported: MediaTek', 'Among MediaTek chips, windrop currently has built-in support for MT7902, MT7920, MT7921 (RZ608), MT7922 (RZ616), MT7925 (14C3:7925 / RZ717 14C3:0717), and MT7927 (14C3:7927 / 6639 / RZ738 14C3:0738, experimental) only.')
  'qcom'          = @('not supported: Qualcomm', 'Among Qualcomm chips, windrop currently has built-in support for WCN7850 (17CB:1107) only.')
  'bcm'           = @('not supported: Broadcom', 'There is no open Windows driver path for Broadcom Wi-Fi.')
  'usb'           = @('not supported: USB adapter', 'windrop drives PCIe cards only.')
  'other'         = @('not supported: unrecognized wireless adapter', '')
}
$WifiVendors = @{ '8086' = 'Intel'; '10EC' = 'Realtek'; '14C3' = 'MediaTek'; '17CB' = 'Qualcomm'; '168C' = 'Qualcomm Atheros'; '14E4' = 'Broadcom'
                  '0BDA' = 'Realtek'; '0E8D' = 'MediaTek'; '148F' = 'MediaTek (Ralink)'; '0CF3' = 'Qualcomm Atheros'; '8087' = 'Intel'; '2357' = 'TP-Link'; '0DB0' = 'MSI'; 'A69C' = 'AICSemi / UGREEN' }

# A840 covers both the ported FM radio and a BE211 whose WH radio needs Bz
# firmware that is not ported. The Panther Lake BE211 (E440) is.
function Test-UnportedBe211([string]$InstanceId, [string]$FriendlyName) {
  return ($FriendlyName -match '\bBE211\b' -and $InstanceId -match '^PCI\\VEN_8086&DEV_A840(?=&|\\|$)')
}

function Classify-WifiCard([string]$InstanceId, [string]$FriendlyName = '') {
  $id = "$InstanceId".ToUpper()
  $parts = $id -split '\\'
  $bus = $parts[0]
  $vendor = ''; $device = ''
  if ($id -match '^PCI\\VEN_([0-9A-F]{4})&DEV_([0-9A-F]{4})(?:&|\\|$)') { $vendor = $Matches[1]; $device = $Matches[2] }
  elseif ($id -match '^USB\\VID_([0-9A-F]{4})&PID_([0-9A-F]{4})(?:&|\\|$)') { $vendor = $Matches[1]; $device = $Matches[2] }
  $kind = 'other'; $chip = ''
  if ($bus -eq 'USB') {
    # A USB adapter windrop drives (its ID is in the table with a supported
    # kind); every other USB adapter stays unsupported.
    $key = $vendor + ':' + $device
    # 0BDA:C820 is composite: MI_02 is the WLAN function; MI_00 is Bluetooth
    # and any other interface must not be classified as the Wi-Fi card.
    $usbFunction = ''
    if ($id -match '&MI_([0-9A-F]{2})(?=&|\\|$)') { $usbFunction = $Matches[1] }
    $wifiFunction = -not ($key -in '0BDA:C820','0BDA:B851' -and $usbFunction -and $usbFunction -ne '02')
    if ($vendor -and $WifiChips.ContainsKey($key) -and $WifiChips[$key][0] -like 'supported*' -and $wifiFunction) {
      $kind = $WifiChips[$key][0]; $chip = $WifiChips[$key][1]
    } else { $kind = 'usb' }
  }
  elseif ($bus -eq 'PCI' -and $vendor) {
    $key = $vendor + ':' + $device
    # 8086:7740 carries AX203, AX211 or a Wi-Fi 7 module; Intel's driver names it (#30).
    # On an FM radio it is the BE201 (#347): experimental, like the A840 BE201.
    # Once the register proxy has taken the card its friendly name is the proxy's,
    # so the Intel INF's BE201 subsystems (00E0/00E4/00E8/00EC) are recognised too.
    if ($vendor -eq '8086' -and $device -eq '7740' -and
        ($InstanceId -match '^PCI\\VEN_8086&DEV_7740&SUBSYS_00E[048C]8086(?=&|\\|$)' -or $FriendlyName -match '\bBE201\b')) {
      $kind = 'intel-be-exp'; $chip = 'Intel BE201 (Wi-Fi 7, CNVi)' }
    elseif ($vendor -eq '8086' -and $device -eq '7740' -and $FriendlyName -match '(?i)Wi-?Fi 7|\bBE2\d\d\b') { $kind = 'intel-be'; $chip = 'Intel Wi-Fi 7 (CNVi, 8086:7740)' }
    # A840 on these subsystems is an AX211 (GF radio), not a BE201 (#383).
    elseif ($id -match '^PCI\\VEN_8086&DEV_A840&SUBSYS_009[048C]8086(?=&|\\|$)') { $kind = 'supported'; $chip = 'Intel AX211 (Wi-Fi 6E, CNVi)' }
    elseif ($id -match '^PCI\\VEN_8086&DEV_E440&SUBSYS_00948086(?=&|\\|$)') { $kind = 'supported'; $chip = 'Intel AX211 (Panther Lake GF)' }
    elseif ($vendor -eq '17CB' -and $device -eq '1107') {
      if ($id -match '^PCI\\VEN_17CB&DEV_1107&SUBSYS_E0F7105B(?=&|\\|$)') { $kind = 'supported-qca'; $chip = 'Qualcomm WCN7850 (FastConnect 7800, E0F7105B)' }
      elseif ($id -match '^PCI\\VEN_17CB&DEV_1107&SUBSYS_80001EAC(?=&|\\|$)') { $kind = 'supported-qca'; $chip = 'Qualcomm WCN7850 (FastConnect 7800, 80001EAC, experimental)' }
      elseif ($id -match '^PCI\\VEN_17CB&DEV_1107&SUBSYS_E0E617AA(?=&|\\|$)') { $kind = 'supported-qca'; $chip = 'Qualcomm WCN7850 (FastConnect 7800, E0E617AA, experimental)' }
      else { $kind = 'qcom-unverified'; $chip = 'Qualcomm WCN7850 (unverified OEM board)' }
    }
    elseif (Test-UnportedBe211 $id $FriendlyName) { $kind = 'intel-be211'; $chip = 'Intel BE211 (Wi-Fi 7, CNVi)' }
    elseif ($WifiChips.ContainsKey($key)) { $kind = $WifiChips[$key][0]; $chip = $WifiChips[$key][1] }
    elseif ($vendor -eq '8086' -and $SupportedIntelIds -contains $device) { $kind = 'supported'; $chip = 'Intel Wi-Fi 6/6E' }
    else {
      # Only reached for a device already known to be wireless (by its medium
      # or name), so the vendor is enough to say which family it is.
      $byVendor = @{ '8086' = 'intel-other'; '10EC' = 'rtl'; '14C3' = 'mtk'; '17CB' = 'qcom'; '168C' = 'qcom'; '14E4' = 'bcm' }
      if ($byVendor.ContainsKey($vendor)) { $kind = $byVendor[$vendor] }
    }
  }
  $vendorName = if ($WifiVendors.ContainsKey($vendor)) { $WifiVendors[$vendor] } elseif ($vendor) { "vendor $vendor" } else { 'unknown vendor' }
  if (-not $chip) { $chip = "$vendorName $device (not in windrop's table)" }
  return [pscustomobject]@{
    Bus = $bus; Vendor = $vendorName; VendorId = $vendor; DeviceId = $device
    HardwareId = $(if ($parts.Count -gt 1) { $parts[1] } else { $id })
    Chip = $chip; Family = $chip; Kind = $kind; Status = $WifiKinds[$kind][0]; Note = $WifiKinds[$kind][1]
  }
}
# A known Wi-Fi chip by its PCI ID (supported or not).
# A vendor package in the driver store that names this card: "oemNN.inf (version x)",
# or $null for windrop's own INF, another chip's, or a non-network INF.
function Format-VendorInf([string]$Text, [string]$Name, [string]$HardwareId) {
  if (-not $Text -or -not $HardwareId -or $Text -notmatch ('(?i)' + [regex]::Escape($HardwareId) + '(?![0-9a-f])')) { return $null }
  if ($Text -match '(?i)winawdl_regproxy|windrop-wlan|windrop_winusb|winairdrop project') { return $null }
  if ($Text -notmatch '(?im)^\s*Class\s*=\s*"?Net"?\s*(;.*)?$') { return $null }
  $ver = if ($Text -match '(?im)^\s*DriverVer\s*=\s*[^,\r\n]*,\s*([0-9.]+)') { $Matches[1] } else { '?' }
  return "$Name (version $ver)"
}
# Read from the published INFs, not pnputil: its XML output is missing on Windows 10.
function Get-VendorInfsForCard([string]$HardwareId) {
  foreach ($f in @(Get-ChildItem -LiteralPath (Join-Path $env:windir 'INF') -Filter 'oem*.inf' -File -ErrorAction SilentlyContinue)) {
    $d = Format-VendorInf (Get-Content -LiteralPath $f.FullName -Raw -ErrorAction SilentlyContinue) $f.Name $HardwareId
    if ($d) { $d }
  }
}

function Test-KnownWifiId([string]$InstanceId) {
  $c = Classify-WifiCard $InstanceId
  if ($c.Bus -eq 'USB') { return ($c.Kind -like 'supported*') }
  if ($c.Bus -ne 'PCI') { return $false }
  return ($c.Kind -eq 'supported' -or $WifiChips.ContainsKey($c.VendorId + ':' + $c.DeviceId))
}

function Select-SupportedWifiCard($Devices) {
  $fallback = $null
  foreach ($dev in $Devices) {
    if ($dev.InstanceId -notlike 'PCI\*' -and $dev.InstanceId -notlike 'USB\*') { continue }
    $kind = (Classify-WifiCard $dev.InstanceId $dev.FriendlyName).Kind
    if ($kind -like 'supported*' -or $kind -eq 'intel-be-exp') {
      # RTL8821CU: prefer the WLAN function MI_02 over the composite parent.
      if ("$($dev.InstanceId)" -match '^USB\\VID_0BDA&PID_(C820|B851)&MI_02(?=&|\\|$)') { return $dev }
      if (-not $fallback) { $fallback = $dev }
    }
  }
  return $fallback
}

# ------------------------------------------------------- discovery timing
# How long the last radio start took for each step of discovery (#4: ~99 s
# before the PC saw the iPhone; #11: ch149 passive ~60 s with every AWDL frame
# held, the iPhone listed after ~2 min, the PC never listed on the iPhone).
# Until now that meant reading the whole log by hand. Pure text in, table rows
# out, so -SelfTest checks it without logs or a card.
#   $attemptLines: service.log from the last radio start ('yyyy-MM-dd HH:mm:ss ...')
#   $engineLines:  engine.log ('HH:mm:ss.fff ...'; Python logging lines also carry the date)
function Get-LogTime([string]$line) {
  if ($line -match '^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)') {
    return [datetime]::ParseExact($Matches[1], 'yyyy-MM-dd HH:mm:ss', [Globalization.CultureInfo]::InvariantCulture)
  }
  return $null
}
# The unified binary also runs the service and unrelated transports. Check
# only argv[1], never include the command line (device name, paths) in output.
function Get-AirDropWorkerStatus($workers) {
  $unknown = $false
  foreach ($worker in $workers) {
    if ($worker.Name -eq 'windrop-airdrop.exe') { return 'running (standalone)' }
    if ($worker.Name -ne 'windrop-engine.exe') { continue }
    $cmd = [string]$worker.CommandLine
    if ($cmd -notmatch '^\s*(?:"[^"]+"|\S+)\s+("[^"]*"|\S+)(?:\s|$)') { $unknown = $true; continue }
    if ($Matches[1].Trim('"') -eq 'airdrop') { return 'running (unified)' }
  }
  if ($unknown) { return 'unknown (command line unavailable)' }
  return 'not running'
}
function Test-OldEngineLog($attemptLines, $lastWrite) {
  if (-not $attemptLines -or -not $lastWrite) { return $false }
  $started = Get-LogTime (@($attemptLines)[0])
  return ($null -ne $started -and $lastWrite -lt $started)
}
function Get-DiscoverySummary($attemptLines, $engineLines, [bool]$noClientLog = $false) {
  $lines = @($attemptLines | Where-Object { $_ })
  if (-not $lines.Count) { return @() }
  $t0 = Get-LogTime $lines[0]
  if (-not $t0) { return @() }
  $rows = @()
  # One row: when (seconds after the start) and the line that says so.
  $row = {
    param([string]$name, $line, [string]$detail = '')
    if (-not $line) { return "| $name | - | $(if ($detail) { $detail } else { 'not in the log' }) |" }
    $t = Get-LogTime $line
    $after = if ($t) { '+{0} s' -f [int][Math]::Round(($t - $t0).TotalSeconds) } else { '?' }
    $text = if ($detail) { $detail } else { '`' + ((($line -replace '^\S+ \S+ ', '') -replace '^radio: \S+ radio: ', '') -replace '\|', '/') + '`' }
    return "| $name | $after | $text |"
  }
  $first = { param([string]$re) $lines | Where-Object { $_ -match $re } | Select-Object -First 1 }
  $rows += & $row 'Radio ready' (& $first 'radio: ready on channel')
  $startCh = & $first 'event: channel \d+ (active|passive)'
  $rows += & $row 'AWDL channel at start' $startCh
  $fast = & $first 'experimental fast passive-channel unlock: on'
  $rows += "| Fast passive-channel unlock (experimental) | - | $(if ($fast) { 'on' } else { 'off' }) |"
  # 0.1.25+ logs each first once; older radios only have the 5 s rx counters.
  $awdl = & $first 'discovery: first AWDL action frame'
  if (-not $awdl) { $awdl = $lines | Where-Object { $_ -match 'rx: \d+ frames, [1-9]\d* (?:AWDL action frames|awdl\b)' } | Select-Object -First 1 }
  $rows += & $row 'First AWDL frame heard' $awdl
  $mif = & $first 'discovery: first AWDL MIF'
  if (-not $mif) { $mif = $lines | Where-Object { $_ -match 'PSF, [1-9]\d* MIF' } | Select-Object -First 1 }
  $rows += & $row 'First MIF (awdld takes the peer as valid)' $mif
  $scans = @($lines | Where-Object { $_ -match 'is passive: (scanning once|fast discovery scan)' })
  $rows += & $row "Discovery scans on the passive channel ($($scans.Count))" ($scans | Select-Object -First 1)
  $rows += & $row 'Transmitting allowed (beacon or AWDL peer)' (& $first 'transmitting allowed here')
  $notice = & $first 'regulatory: firmware notice'
  $rows += & $row 'Firmware country notice' $notice
  $active = & $first 'event: channel \d+ active'
  $rows += & $row 'Channel active (firmware country)' $active
  $held = $lines | Where-Object { $_ -match '(\d+) held \(passive channel\)' } | ForEach-Object { [int]$Matches[1] } | Measure-Object -Maximum
  $rows += "| Frames held on the passive channel | - | $(if ($held.Count) { "up to $($held.Maximum)" } else { 'none' }) |"
  $toUs = & $first 'discovery: first frame addressed to us'
  if (-not $toUs) { $toUs = $lines | Where-Object { $_ -match '[1-9]\d* addressed to us' } | Select-Object -First 1 }
  $rows += & $row 'First frame addressed to us' $toUs
  # The engine's own log: times of day only, the date from its logging lines.
  if ($noClientLog) {
    $rows += '| AirDrop engine: first device listed | - | no current client log; discovery unknown |'
    return $rows
  }
  $day = $t0.Date
  $noAnswer = 0
  $peerAt = $null
  foreach ($e in @($engineLines)) {
    if ($e -match '^\d\d:\d\d:\d\d\.\d+ (\d{4}-\d\d-\d\d) ') { $day = [datetime]::ParseExact($Matches[1], 'yyyy-MM-dd', [Globalization.CultureInfo]::InvariantCulture) }
    if (-not ($e -match '^(\d\d):(\d\d):(\d\d)')) { continue }
    $t = $day.AddHours([int]$Matches[1]).AddMinutes([int]$Matches[2]).AddSeconds([int]$Matches[3])
    if ($t -lt $t0) { continue }
    if ($e -match 'does not answer yet') { $noAnswer++ }
    if ($e -match '"event":"peer"') { $peerAt = $t; break }
  }
  $engineRow = if ($peerAt) { "| AirDrop engine: first device listed | +$([int][Math]::Round(($peerAt - $t0).TotalSeconds)) s | after $noAnswer ""does not answer yet"" timeouts |" }
               else { "| AirDrop engine: first device listed | - | none since this start; $noAnswer ""does not answer yet"" timeouts |" }
  $rows += $engineRow
  return $rows
}

# The System log distinguishes time spent asleep from time spent merely idle.
# Use only the Kernel-Power event IDs and local timestamps, not the event
# messages, machine name or XML payload. An empty log is not proof of no sleep.
function Get-PowerTransitionRows($events) {
  $states = @{
    42 = 'Entering sleep'
    107 = 'Resumed from sleep'
    506 = 'Entering Modern Standby'
    507 = 'Exited Modern Standby'
  }
  foreach ($e in @($events | Where-Object {
    $_.ProviderName -eq 'Microsoft-Windows-Kernel-Power' -and
      $_.TimeCreated -is [datetime] -and $_.Id -is [int] -and $states.ContainsKey($_.Id)
  } | Sort-Object TimeCreated -Descending | Select-Object -First 20)) {
    $local = $e.TimeCreated.ToLocalTime().ToString('yyyy-MM-dd HH:mm:ss zzz', [Globalization.CultureInfo]::InvariantCulture)
    "| $local | $($e.Id) | $($states[$e.Id]) |"
  }
}

function Get-PowerTransitionSummary {
  try {
    $events = @(Get-WinEvent -FilterHashtable @{
      LogName = 'System'
      ProviderName = 'Microsoft-Windows-Kernel-Power'
      Id = 42, 107, 506, 507
      StartTime = (Get-Date).AddDays(-3)
    } -MaxEvents 20 -ErrorAction Stop)
    $rows = @(Get-PowerTransitionRows $events)
  } catch {
    if ($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound,*') {
      return 'Windows System event log unavailable.'
    }
    $rows = @()
  }
  if (!$rows.Count) { return 'No matching sleep or wake events recorded in the past 3 days.' }
  '| Local time | Kernel-Power event | Transition |'
  '|---|---|---|'
  $rows
}

# One SSID out of a line. A name is replaced only where it stands on its own,
# not inside a longer word or number: a network called "202" had turned every
# date into "<SSID-81>6-11-29" (#30). A name of digits and punctuation only is
# replaced where a name stands: in quotes, or after a colon at the end of a line (netsh).
function Hide-Ssid([string]$s, [string]$name, [string]$tag) {
  if (-not $s -or -not $name) { return $s }
  $e = [regex]::Escape($name)
  $re = if ($name -match '^[\d\s.:/_-]+$') { '(?<=")' + $e + '(?=")|(?<=:\s*)' + $e + '(?=\s*$)' }
        else { '(?<![0-9A-Za-z])' + $e + '(?![0-9A-Za-z])' }
  return [regex]::Replace($s, $re, $tag.Replace('$', '$$'))
}

# The user's folder under C:\Users, in plain paths and in the JSON-escaped ones
# of engine events ("C:\\Users\\First Last\\Desktop"), up to the next separator
# so a name with a space goes whole (#205: "<user> Huang" was left), and the
# account and profile names wherever else they appear.
function Hide-UserPaths([string]$s, [string[]]$names) {
  if (-not $s) { return $s }
  $s = [regex]::Replace($s, '(?i)([A-Z]:(?:\\\\|\\)Users(?:\\\\|\\))[^\\"\r\n]+', '$1<user>')
  foreach ($name in @($names | Where-Object { $_ -and $_.Length -ge 2 } | Sort-Object Length -Descending)) {
    $s = $s.Replace($name, '<user>')
  }
  return $s
}

# Nearby devices are named after their owners ("First's iPhone"): the engine's
# peer and ask events and its "ask from" line carry the name (#205).
function Hide-DeviceNames([string]$s) {
  if (-not $s) { return $s }
  $s = [regex]::Replace($s, '("event":"peer"[^\r\n]*?"name":")(?:[^"\\]|\\.)*"', '$1<device>"')
  $s = [regex]::Replace($s, '("sender":")(?:[^"\\]|\\.)*"', '$1<device>"')
  return [regex]::Replace($s, '(\bask from ).+?( \([^()\r\n]*\):)', '$1<device>$2')
}

# Strip Apple ID session tokens and auth headers (matching AppleId.cs export redaction).
function Hide-SecretHeaders([string]$s) {
  if (-not $s) { return $s }
  return [regex]::Replace($s, '(?i)((?:X-Apple-GS-Token|X-Apple-I-MD(?:-M|-RINFO)?|X-Apple-Identity-Token|Authorization|Cookie|Set-Cookie|security-code|password)\s*[:=]\s*)(?:(?:Bearer|Basic)\s+)?\S+', '$1<redacted>')
}

# The receiver tries these IPv6 TCP ports in order (scripts/patch-engine.py).
function Get-AirDropPortWarning([string[]]$ranges) {
  $ports = 8771..8779 + 18771..18779 + 28771..28779
  $listed = @{}
  foreach ($line in $ranges) {
    if ($line -notmatch '^\s*([0-9]{1,5})\s+([0-9]{1,5})\s*\*?\s*$') { continue }
    $first = [int]$Matches[1]; $last = [int]$Matches[2]
    foreach ($port in $ports) {
      if ($port -ge $first -and $port -le $last) { $listed[$port] = $true }
    }
  }
  if (-not $listed.Count) { return }
  $firstListed = ($listed.Keys | Measure-Object -Minimum).Minimum
  $coverage = "Windows IPv6 TCP exclusions cover $($listed.Count) of $($ports.Count) AirDrop receiver ports, including $firstListed."
  if ($listed.Count -eq $ports.Count) { return "$coverage If receiving fails, check engine.log for a bind error (WinError 10013)." }
  return "$coverage The engine tries other ports if binding fails."
}

# The bring-up table's "Transmitting" row. Intel and the kernel driver log
# "radio: tx: N submitted, N done"; the MediaTek user-mode radio (mtkradio)
# prints its counters as "tx: N acked, M failed" at the end of its statistic
# line instead, so its row used to say "no tx statistics yet" (#292).
function Get-TransmitRow([string[]]$lines) {
  $txLast = $lines | Where-Object { $_ -match 'radio: tx: \d+ submitted, \d+ done|; tx: \d+ sent, \d+ acked|mtkradio: .*; tx: \d+ acked, \d+ failed' } | Select-Object -Last 1
  $txUnlock = $lines | Where-Object { $_ -match 'transmitting allowed here' } | Select-Object -Last 1
  $txRow = if (-not $txLast) { '?' }
    elseif ($txLast -match 'tx: \d+ submitted, 0 done' -and $txLast -match 'held \(passive channel\)' -and -not $txUnlock) { 'FAIL' }
    else { 'ok' }
  $txWhy = if ($txRow -eq 'FAIL') { 'nothing sent: the channel is passive (the firmware did not take the country) and no beacon or AWDL peer was heard on it' }
    elseif ($txUnlock) { '`' + ($txUnlock -replace '^\S+ \S+ ', '') + '`' }
    elseif ($txLast -match 'mtkradio:' -and $txLast -match 'mtkradio:.*?tx: (\d+) acked, (\d+) failed') { '`mtkradio: tx: ' + $Matches[1] + ' acked, ' + $Matches[2] + ' failed`' }
    elseif ($txLast) { '`' + (($txLast -replace '^\S+ \S+ ', '') -replace '; unicast.*', '') + '`' }
    else { 'no tx statistics yet' }
  "| Transmitting | $txRow | $txWhy |"
}

# Detect Windows Firewall Block rules targeting windrop's executables (#277).
# Clicking Cancel on a Windows Firewall prompt for python.exe leaves an explicit
# Inbound Block rule that overrides port-based Allow rules and breaks IPv6 mDNS
# multicast loopback.
function Test-WindropFirewallProgram([string]$program, [string]$installDir) {
  if ([string]::IsNullOrWhiteSpace($program) -or [string]::IsNullOrWhiteSpace($installDir)) { return $false }
  $expanded = [Environment]::ExpandEnvironmentVariables($program.Trim().Trim('"')).Replace('/', '\')
  $root = [Environment]::ExpandEnvironmentVariables($installDir.Trim().Trim('"')).Replace('/', '\').TrimEnd('\')
  if ($root.Length -le 3) { return $false }
  foreach ($rel in 'windrop-engine.exe', 'windrop-airdrop.exe', 'python\python.exe', 'Windrop.exe', 'awdld.exe', 'windrop-service-rs.exe', 'WinDropService.exe') {
    if ($expanded.Equals("$root\$rel", [StringComparison]::OrdinalIgnoreCase)) { return $true }
  }
  return $false
}

function Get-FirewallBlockWarning($rules, [string]$installDir) {
  $hits = @()
  foreach ($r in @($rules)) {
    if (-not $r) { continue }
    if ("$($r.Action)" -ne 'Block') { continue }
    if ($null -ne $r.Enabled -and "$($r.Enabled)" -notin @('True', '1')) { continue }
    if (-not (Test-WindropFirewallProgram "$($r.Program)" $installDir)) { continue }
    $leaf = Split-Path ([Environment]::ExpandEnvironmentVariables("$($r.Program)").Replace('/', '\')) -Leaf
    $hits += "``$($r.DisplayName)`` ($($r.Direction), $($r.Profile), $leaf)"
  }
  if (-not $hits.Count) { return $null }
  return "WARNING: Windows Firewall has $($hits.Count) enabled Block rule(s) for windrop: $($hits -join '; '). Explicit Block rules override windrop's Allow rules and can prevent Apple devices from discovering this PC (#277). Reinstall windrop or remove these Block rules."
}

# The x64 client and engine run under emulation on ARM64, the AirDrop radio
# cannot (its register proxy is a UMDF driver): such a PC is LAN-share-only.
function Test-Arm64Arch([string[]]$Architectures, [int[]]$ProcessorArchitectures = @()) {
  foreach ($a in $Architectures) {
    if ("$a" -match '^ARM64$') { return $true }
  }
  foreach ($code in $ProcessorArchitectures) {
    # Win32_Processor.Architecture: 12 = ARM64 (9 = x64, 5 = 32-bit ARM).
    if ($code -eq 12) { return $true }
  }
  return $false
}

function Format-Arm64Note([string[]]$Architectures, [int[]]$ProcessorArchitectures = @()) {
  if (Test-Arm64Arch $Architectures $ProcessorArchitectures) {
    return '- Architecture: Windows on ARM64; the AirDrop radio is x64-only, so this PC can only use LAN sharing.'
  }
  return $null
}

if ($SelfTest) {
  $fail = @()
  if (-not (Test-Arm64Arch @('ARM64')) -or -not (Test-Arm64Arch @('x86', 'ARM64')) -or
      -not (Test-Arm64Arch @('AMD64', '') @(12)) -or
      (Test-Arm64Arch @('ARM') @(5)) -or (Test-Arm64Arch @('AMD64') @(9)) -or
      (Test-Arm64Arch @())) {
    $fail += 'ARM64 detection'
  }
  if ((Format-Arm64Note @('ARM64')) -notlike '*Windows on ARM64*') { $fail += 'ARM64 note missing' }
  if ($null -ne (Format-Arm64Note @('AMD64') @(9))) { $fail += 'ARM64 note emitted on x64' }
  if ($null -ne (Format-Arm64Note @('ARM') @(5))) { $fail += 'ARM64 note emitted on 32-bit ARM' }
  $unified = 'windrop-engine.exe'
  $svcOnly = [pscustomobject]@{Name=$unified;CommandLine='"C:\Program Files\windrop\windrop-engine.exe" service --name airdrop'}
  $air = [pscustomobject]@{Name=$unified;CommandLine='"C:\Program Files\windrop\windrop-engine.exe" "airdrop" --name private'}
  $legacy = [pscustomobject]@{Name='windrop-airdrop.exe'}
  $other = [pscustomobject]@{Name=$unified;CommandLine='windrop-engine.exe mta --name airdrop'}
  $hidden = [pscustomobject]@{Name=$unified;CommandLine=$null}
  if ((Get-AirDropWorkerStatus @($svcOnly,$other)) -ne 'not running') { $fail += 'service or mta counted as AirDrop' }
  if ((Get-AirDropWorkerStatus @($svcOnly,$air)) -ne 'running (unified)') { $fail += 'unified AirDrop missing' }
  if ((Get-AirDropWorkerStatus @($legacy)) -ne 'running (standalone)') { $fail += 'legacy AirDrop missing' }
  if ((Get-AirDropWorkerStatus @($hidden)) -notlike 'unknown*') { $fail += 'inaccessible process reported stopped' }
  $testStart = @('2026-12-17 12:44:30 radio: card 0x00008086')
  if (-not (Test-OldEngineLog $testStart ([datetime]'2026-12-17T10:07:33')) -or
      (Test-OldEngineLog $testStart ([datetime]'2026-12-17T12:44:31'))) { $fail += 'engine log freshness' }
  if ((Get-DiscoverySummary $testStart @() $true) -join ' ' -notmatch 'discovery unknown') { $fail += 'stale timeline' }
  if (Get-AirDropPortWarning @('Start Port   End Port', '8770 8770')) { $fail += 'port 8770 is not a receiver port' }
  if ((Get-AirDropPortWarning @(' 18771   18771 *', '18771 18772')) -notlike '*2 of 27*18771*tries other ports*') {
    $fail += 'overlapping exclusions in a spare range should still leave fallback ports'
  }
  if ((Get-AirDropPortWarning @('8700 8800', '18771 18779 *', '28771 28779')) -notlike '*27 of 27*engine.log*') {
    $fail += 'all receiver port ranges are listed'
  }
  # SSID redaction (#30).
  foreach ($t in @(
      @('2026-11-29 18:43:38 joining "202"', '202', '2026-11-29 18:43:38 joining "<SSID-1>"'),
      @('    SSID                   : 202', '202', '    SSID                   : <SSID-1>'),
      @('rx: 202 frames at 2026-02-02', '202', 'rx: 202 frames at 2026-02-02'),
      @('connecting to "Home-5G" (Home-5G, ch 36)', 'Home-5G', 'connecting to "<SSID-1>" (<SSID-1>, ch 36)'),
      @('Home-5Gx is another network', 'Home-5G', 'Home-5Gx is another network'),
      @('Wi-Fi: "CMCC" up', 'CMCC', 'Wi-Fi: "<SSID-1>" up'))) {
    $got = Hide-Ssid $t[0] $t[1] '<SSID-1>'
    if ($got -ne $t[2]) { $fail += "Hide-Ssid '$($t[0])' / '$($t[1])': got '$got'" }
  }
  if ((Classify-WifiCard 'PCI\VEN_8086&DEV_7740&SUBSYS_00E48086' 'Intel(R) Wi-Fi 7 BE201 320MHz').Kind -ne 'intel-be-exp') { $fail += '7740 BE201 not classified intel-be-exp' }
  # Once the register proxy has taken the card, its friendly name is the proxy's.
  $proxy7740 = Classify-WifiCard 'PCI\VEN_8086&DEV_7740&SUBSYS_00E48086' 'Intel Wi-Fi user-space register proxy (windrop)'
  if ($proxy7740.Kind -ne 'intel-be-exp' -or $proxy7740.Chip -ne 'Intel BE201 (Wi-Fi 7, CNVi)') { $fail += '7740 BE201 with the proxy name not classified intel-be-exp' }
  if ((Classify-WifiCard 'PCI\VEN_8086&DEV_7740&SUBSYS_01108086' 'Intel(R) Wi-Fi 7 BE211 320MHz').Kind -ne 'intel-be') { $fail += '7740 with a non-BE201 Wi-Fi 7 module not classified intel-be' }
  if ((Classify-WifiCard 'PCI\VEN_8086&DEV_7740&SUBSYS_00948086' 'Intel(R) Wi-Fi 6E AX211 160MHz').Kind -ne 'supported') { $fail += '7740 AX211 not classified supported' }
  $cases = @(
    @('PCI\VEN_8086&DEV_43F0&SUBSYS_00748086&REV_00\3&11583659&0&A3', 'supported', 'Intel Wi-Fi 6/6E'),
    @('PCI\VEN_8086&DEV_2725&SUBSYS_00248086&REV_1A\4&2A1B3C4D&0&00E0', 'supported', 'Intel Wi-Fi 6/6E'),
    @('PCI\VEN_8086&DEV_7E40&SUBSYS_00908086&REV_20\3&11583659&0&A3', 'supported', 'Intel Wi-Fi 6/6E'),
    @('PCI\VEN_8086&DEV_3165&SUBSYS_44108086&REV_79\4&1', 'lan-share-only', 'Intel Dual Band Wireless-AC 3165'),
    @('PCI\VEN_8086&DEV_2726&SUBSYS_00248086', 'intel-fw', 'Intel SnJ'),
    @('PCI\VEN_8086&DEV_272B&SUBSYS_00F48086&REV_1A\4&1', 'intel-be-exp', 'Intel BE200 (Wi-Fi 7)'),
    @('PCI\VEN_8086&DEV_A840&SUBSYS_00E48086&REV_10\3&1', 'intel-be-exp', 'Intel BE201 (Wi-Fi 7, CNVi)', 'Intel(R) Wi-Fi 7 BE201 320MHz'),
    @('PCI\VEN_8086&DEV_A840&SUBSYS_00948086&REV_10\3&1', 'supported', 'Intel AX211 (Wi-Fi 6E, CNVi)', 'Intel(R) Wi-Fi 6E AX211 160MHz'),
    @('PCI\VEN_8086&DEV_A840&SUBSYS_00E48086&REV_10\3&1', 'intel-be211', 'Intel BE211 (Wi-Fi 7, CNVi)', 'Intel(R) Wi-Fi 7 BE211 320MHz'),
    @('PCI\VEN_8086&DEV_7740&SUBSYS_00E48086&REV_00\3&1', 'intel-be-exp', 'Intel BE201 (Wi-Fi 7, CNVi)', 'Intel(R) Wi-Fi 7 BE201 320MHz'),
    @('PCI\VEN_8086&DEV_7740&SUBSYS_00E48086&REV_00\3&1', 'intel-be-exp', 'Intel BE201 (Wi-Fi 7, CNVi)', 'Intel Wi-Fi user-space register proxy (windrop)'),
    @('PCI\VEN_8086&DEV_7740&SUBSYS_01108086&REV_00\3&1', 'intel-be', 'Intel Wi-Fi 7 (CNVi, 8086:7740)', 'Intel(R) Wi-Fi 7 BE211 320MHz'),
    @('PCI\VEN_8086&DEV_24FD&SUBSYS_10108086&REV_78\4&1', 'supported-iwm', 'Intel Wireless-AC 8265 (8000, experimental)'),
    @('PCI\VEN_8086&DEV_A370&SUBSYS_00348086&REV_10\3&11583659&0&A3', 'supported-iwm', 'Intel Wireless-AC 9560 (9000, experimental)'),
    @('PCI\VEN_8086&DEV_2526&SUBSYS_40108086&REV_29\4&1', 'supported-iwm', 'Intel Wireless-AC 9260 (9000, experimental)'),
    @('pci\ven_8086&dev_a370&subsys_00348086', 'supported-iwm', 'Intel Wireless-AC 9560 (9000, experimental)'),
    @('PCI\VEN_8086&DEV_1234&SUBSYS_00008086\4&1', 'intel-other', 'Intel 1234 (not in windrop''s table)'),
    @('PCI\VEN_10EC&DEV_C852&SUBSYS_C85210EC&REV_00\4&1&0&00E8', 'supported-rtl', 'Realtek RTL8852CE'),
    @('pci\ven_10ec&dev_c852&subsys_c85210ec', 'supported-rtl', 'Realtek RTL8852CE'),
    @('PCI\VEN_10EC&DEV_8922&SUBSYS_892210EC&REV_01\4&1', 'supported-rtw89', 'Realtek RTL8922AE'),
    @('pci\ven_10ec&dev_8922&subsys_892210ec', 'supported-rtw89', 'Realtek RTL8922AE'),
    @('PCI\VEN_10EC&DEV_C821&SUBSYS_C02417AA&REV_00\00E04CFFFEC8210100', 'supported-rtl', 'Realtek RTL8821CE (experimental)'),
    @('pci\ven_10ec&dev_c821&subsys_c02417aa', 'supported-rtl', 'Realtek RTL8821CE (experimental)'),
    @('PCI\VEN_10EC&DEV_B852&SUBSYS_B85217AA\4&1', 'supported-rtl', 'Realtek RTL8852BE'),
    @('PCI\VEN_10EC&DEV_B85B&SUBSYS_B85B17AA\4&1', 'supported-rtl', 'Realtek RTL8852BE'),
    @('PCI\VEN_10EC&DEV_8852&SUBSYS_885210EC\4&1', 'rtl', 'Realtek RTL8852AE'),
    @('PCI\VEN_10EC&DEV_ABCD&SUBSYS_000010EC', 'rtl', 'Realtek ABCD (not in windrop''s table)'),
    @('PCI\VEN_14C3&DEV_7922&SUBSYS_7922103C\4&1', 'supported-mtk', 'MediaTek MT7922'),
    @('PCI\VEN_14C3&DEV_0616&SUBSYS_E0CD1A3B\4&1', 'supported-mtk', 'MediaTek MT7922 (AMD RZ616)'),
    @('PCI\VEN_14C3&DEV_7920&SUBSYS_64721A3B&REV_00\4&1', 'supported-mtk', 'MediaTek MT7920'),
    @('PCI\VEN_14C3&DEV_7961&SUBSYS_796114C3\4&1', 'supported-mtk', 'MediaTek MT7921'),
    @('PCI\VEN_14C3&DEV_0608&SUBSYS_060814C3\4&1', 'supported-mtk', 'MediaTek MT7921 (AMD RZ608)'),
    @('PCI\VEN_14C3&DEV_7925&SUBSYS_792514C3\4&1', 'supported-mt7925', 'MediaTek MT7925'),
    @('PCI\VEN_14C3&DEV_0717&SUBSYS_071714C3\4&1', 'supported-mt7925', 'MediaTek MT7925 (AMD RZ717)'),
    @('PCI\VEN_14C3&DEV_7927&SUBSYS_792714C3\4&1', 'supported-mt7927', 'MediaTek MT7927 (Wi-Fi 7)'),
    @('PCI\VEN_14C3&DEV_6639&SUBSYS_59201A3B&REV_00\4&1', 'supported-mt7927', 'MediaTek MT7927 (Wi-Fi 7)'),
    @('PCI\VEN_14C3&DEV_0738&SUBSYS_073814C3\4&1', 'supported-mt7927', 'MediaTek MT7927 (AMD RZ738)'),
    @('PCI\VEN_14C3&DEV_7663&SUBSYS_766314C3\4&1', 'mtk', 'MediaTek MT7663'),
    @('PCI\VEN_14C3&DEV_7902&SUBSYS_790214C3\4&1', 'supported-mtk', 'MediaTek MT7902'),
    @('PCI\VEN_17CB&DEV_1103&SUBSYS_010817CB\4&1', 'qcom', 'Qualcomm WCN6855 (FastConnect 6800/6900)'),
    @('PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&1', 'supported-qca', 'Qualcomm WCN7850 (FastConnect 7800, E0F7105B)'),
    @('PCI\VEN_17CB&DEV_1107&SUBSYS_80001EAC&REV_01\4&1', 'supported-qca', 'Qualcomm WCN7850 (FastConnect 7800, 80001EAC, experimental)'),
    @('PCI\VEN_17CB&DEV_1107&SUBSYS_80011EAC&REV_01\4&1', 'qcom-unverified', 'Qualcomm WCN7850 (unverified OEM board)'),
    @('PCI\VEN_17CB&DEV_1107&SUBSYS_E0E617AA&REV_01\4&1', 'supported-qca', 'Qualcomm WCN7850 (FastConnect 7800, E0E617AA, experimental)'),
    @('PCI\VEN_17CB&DEV_1107&SUBSYS_E0E717AA&REV_01\4&1', 'qcom-unverified', 'Qualcomm WCN7850 (unverified OEM board)'),
    @('PCI\VEN_17CB&DEV_1107&SUBSYS_12341028&REV_01\4&1', 'qcom-unverified', 'Qualcomm WCN7850 (unverified OEM board)'),
    @('PCI\VEN_168C&DEV_003E&SUBSYS_3212144F\4&1', 'qcom', 'Qualcomm Atheros QCA6174'),
    @('PCI\VEN_14E4&DEV_43A0&SUBSYS_0000106B\4&1', 'bcm', 'Broadcom BCM4360'),
    @('USB\VID_0DB0&PID_991D&REV_0000', 'supported-rtl-usb', 'MSI AXE5400 (RTL8852CU, experimental)'),
    @('USB\VID_2357&PID_0150\00E04C000001', 'supported-rtl-usb', 'TP-Link RTL8832CU (USB)'),
    @('usb\vid_2357&pid_0150&rev_0100', 'supported-rtl-usb', 'TP-Link RTL8832CU (USB)'),
    @('USB\VID_0BDA&PID_C820&MI_02\7&1D92DF5B&0&0002', 'supported-rtl-usb', 'Realtek RTL8821CU (USB, experimental)'),
    @('usb\vid_0bda&pid_c820&rev_0200', 'supported-rtl-usb', 'Realtek RTL8821CU (USB, experimental)'),
    @('USB\VID_0BDA&PID_8812\00E04C000001', 'usb', 'Realtek 8812 (not in windrop''s table)'),
    @('PCI\VEN_1AE0&DEV_1234&SUBSYS_00001AE0\4&1', 'other', 'vendor 1AE0 1234 (not in windrop''s table)')
  )
  foreach ($c in $cases) {
    $r = Classify-WifiCard $c[0] $c[3]
    if ($r.Kind -ne $c[1] -or $r.Chip -ne $c[2] -or -not $r.Status) { $fail += "$($c[0]): got $($r.Kind) / $($r.Chip), want $($c[1]) / $($c[2])" }
  }
  # The supported USB adapter is selected; unsupported USB and 5-digit PIDs are not.
  $usbOk = [pscustomobject]@{ InstanceId = 'USB\VID_2357&PID_0150\00E04C000001'; FriendlyName = 'TP-Link RTL8832CU Wireless LAN 802.11ac USB NIC' }
  $usbNo = [pscustomobject]@{ InstanceId = 'USB\VID_0BDA&PID_8812\1'; FriendlyName = 'Realtek 8812AU' }
  $usbBad = [pscustomobject]@{ InstanceId = 'USB\VID_2357&PID_01500\1'; FriendlyName = 'TP-Link RTL8832CU' }
  if ((Select-SupportedWifiCard @($usbNo, $usbBad, $usbOk)) -ne $usbOk) { $fail += 'expected only the RTL8832CU as the supported USB adapter' }
  if (Test-KnownWifiId 'USB\VID_2357&PID_01500\1') { $fail += '5-digit PID_01500 matched as a known Wi-Fi ID' }
  if (-not (Test-KnownWifiId 'USB\VID_2357&PID_0150')) { $fail += '2357:0150 not found as Wi-Fi by its ID' }
  $usbCard = Classify-WifiCard 'USB\VID_2357&PID_0150\00E04C000001'
  if ($usbCard.Status -notmatch 'on-demand' -or $usbCard.Status -notmatch 'WinUSB') { $fail += "2357:0150 status missing on-demand/WinUSB: $($usbCard.Status)" }
  $usb8821Card = Classify-WifiCard 'USB\VID_0BDA&PID_C820&MI_02\7&1D92DF5B&0&0002'
  if ($usb8821Card.Status -notmatch 'on-demand' -or $usb8821Card.Status -notmatch 'WinUSB') { $fail += "0BDA:C820 status missing on-demand/WinUSB: $($usb8821Card.Status)" }
  if (Test-KnownWifiId 'USB\VID_0BDA&PID_C8200\1') { $fail += '5-digit PID C8200 matched as a known Wi-Fi ID' }
  $usb8821Ok = [pscustomobject]@{ InstanceId = 'USB\VID_0BDA&PID_C820&MI_02\7&1D92DF5B&0&0002'; FriendlyName = 'Realtek RTL8821CU Wireless LAN 802.11ac USB NIC' }
  if ((Select-SupportedWifiCard @($usbNo, $usbBad, $usb8821Ok)) -ne $usb8821Ok) { $fail += 'expected the RTL8821CU as a supported USB adapter' }
  $usb8821Bt = [pscustomobject]@{ InstanceId = 'USB\VID_0BDA&PID_C820&MI_00\7&1D92DF5B&0&0000'; FriendlyName = 'Realtek Bluetooth Adapter' }
  if ((Classify-WifiCard $usb8821Bt.InstanceId $usb8821Bt.FriendlyName).Kind -like 'supported*') { $fail += '0BDA:C820 Bluetooth MI_00 classified as Wi-Fi' }
  $usb8821Parent = [pscustomobject]@{ InstanceId = 'USB\VID_0BDA&PID_C820\7&1D92DF5B&0&0000'; FriendlyName = 'USB Composite Device' }
  if ((Select-SupportedWifiCard @($usb8821Bt, $usb8821Parent, $usb8821Ok)) -ne $usb8821Ok) { $fail += 'expected RTL8821CU WLAN MI_02 to win over MI_00/composite parent' }
  $a840Id = 'PCI\VEN_8086&DEV_A840&SUBSYS_00E48086&REV_10\3&1'
  $be201 = [pscustomobject]@{ InstanceId = $a840Id; FriendlyName = 'Intel(R) Wi-Fi 7 BE201 320MHz' }
  $be211 = [pscustomobject]@{ InstanceId = $a840Id; FriendlyName = 'Intel(R) Wi-Fi 7 BE211 320MHz' }
  $badA840 = [pscustomobject]@{ InstanceId = 'PCI\VEN_8086&DEV_A8401&SUBSYS_00E48086'; FriendlyName = $be201.FriendlyName }
  if ((Select-SupportedWifiCard @($be211, $badA840, $be201)) -ne $be201) { $fail += 'expected only BE201 as the supported A840 card' }
  $be200 = [pscustomobject]@{ InstanceId = 'PCI\VEN_8086&DEV_272B&SUBSYS_00F48086'; FriendlyName = 'Intel(R) Wi-Fi 7 BE200' }
  $beOn7740 = [pscustomobject]@{ InstanceId = 'PCI\VEN_8086&DEV_7740&SUBSYS_00E48086'; FriendlyName = $be201.FriendlyName }
  $axOn7740 = [pscustomobject]@{ InstanceId = 'PCI\VEN_8086&DEV_7740&SUBSYS_00948086'; FriendlyName = 'Intel(R) Wi-Fi 6E AX211' }
  $be211On7740 = [pscustomobject]@{ InstanceId = 'PCI\VEN_8086&DEV_7740&SUBSYS_01108086'; FriendlyName = $be211.FriendlyName }
  $generic7740 = [pscustomobject]@{ InstanceId = 'PCI\VEN_8086&DEV_7740&SUBSYS_01108086'; FriendlyName = 'Intel(R) Wi-Fi 7 (CNVi)' }
  if ((Select-SupportedWifiCard @($be200)) -ne $be200) { $fail += 'BE200 missing from supported card summary' }
  if ((Select-SupportedWifiCard @($beOn7740)) -ne $beOn7740) { $fail += 'BE201 on 7740 missing from supported card summary' }
  if ((Select-SupportedWifiCard @($be211On7740, $generic7740, $axOn7740)) -ne $axOn7740) { $fail += 'expected only the AX211 as a supported 7740 card besides the BE201' }
  if (Test-KnownWifiId $badA840.InstanceId) { $fail += '5-digit DEV_A8401 matched as a known Wi-Fi ID' }
  if ((Classify-WifiCard $be211.InstanceId $be211.FriendlyName).Status -notmatch '^not supported: .*WH radio') { $fail += 'A840 BE211 status missing the reason for refusal' }
  if ((Classify-WifiCard 'PCI\VEN_10EC&DEV_C852&SUBSYS_1\4&1' 'Realtek 8852CE').HardwareId -ne 'VEN_10EC&DEV_C852&SUBSYS_1') { $fail += 'hardware ID not split from the instance path' }
  if ((Classify-WifiCard 'PCI\VEN_10EC&DEV_C852').Family -ne 'Realtek RTL8852CE') { $fail += 'Family alias mismatch' }
  $rtlCard = Classify-WifiCard 'PCI\VEN_10EC&DEV_C852&SUBSYS_C85210EC&REV_00\4&1&0&00E8'
  if ($rtlCard.Status -notmatch 'on-demand' -or $rtlCard.Status -notmatch 'RTL8852CE') { $fail += "10EC:C852 status missing on-demand/RTL8852CE: $($rtlCard.Status)" }
  $rtl8821Card = Classify-WifiCard 'PCI\VEN_10EC&DEV_C821&SUBSYS_C02417AA&REV_00\00E04CFFFEC8210100'
  if ($rtl8821Card.Status -notmatch 'on-demand' -or $rtl8821Card.Status -notmatch 'RTL8821CE') { $fail += "10EC:C821 status missing on-demand/RTL8821CE: $($rtl8821Card.Status)" }
  if (Test-KnownWifiId 'PCI\VEN_10EC&DEV_C8210&SUBSYS_C02417AA') { $fail += '5-digit DEV_C8210 matched as a known Wi-Fi ID' }
  $rtw89Card = Classify-WifiCard 'PCI\VEN_10EC&DEV_8922&SUBSYS_892210EC&REV_01\4&1'
  if ($rtw89Card.Status -notmatch 'on-demand' -or $rtw89Card.Status -notmatch 'RTL8922AE') { $fail += "10EC:8922 status missing on-demand/RTL8922AE: $($rtw89Card.Status)" }
  $iwmCard = Classify-WifiCard 'PCI\VEN_8086&DEV_A370&SUBSYS_00348086&REV_10\3&1'
  if ($iwmCard.Status -notmatch 'on-demand' -or $iwmCard.Status -notmatch 'experimental') { $fail += "8086:A370 status missing on-demand/experimental: $($iwmCard.Status)" }
  $iwm8265Card = Classify-WifiCard 'PCI\VEN_8086&DEV_24FD&SUBSYS_10108086&REV_78\4&1'
  if ($iwm8265Card.Status -notmatch 'on-demand' -or $iwm8265Card.Status -notmatch 'experimental' -or
      $iwm8265Card.Chip -notmatch '8265') { $fail += "8086:24FD status missing on-demand/experimental: $($iwm8265Card.Status)" }
  $qcaCard = Classify-WifiCard 'PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&1'
  if ($qcaCard.Status -notmatch 'on-demand' -or $qcaCard.Status -notmatch 'WCN7850') { $fail += "17CB:1107 status missing on-demand/WCN7850: $($qcaCard.Status)" }
  $qcaVerified = [pscustomobject]@{ InstanceId = 'PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&1'; FriendlyName = 'Qualcomm FastConnect 7800' }
  $qcaUnverified = [pscustomobject]@{ InstanceId = 'PCI\VEN_17CB&DEV_1107&SUBSYS_12341028&REV_01\4&2'; FriendlyName = 'Qualcomm FastConnect 7800' }
  if ($null -ne (Select-SupportedWifiCard @($qcaUnverified))) { $fail += 'unverified 17CB:1107 OEM board was selected as supported' }
  if ((Select-SupportedWifiCard @($qcaUnverified, $qcaVerified)) -ne $qcaVerified) { $fail += 'expected verified E0F7105B board to be selected over unverified 17CB:1107' }
  foreach ($d in $SupportedIntelIds) {
    $kind = if ($d -eq 'A840') { 'intel-be-exp' } else { 'supported' }
    $id = if ($d -eq 'E440') { 'PCI\VEN_8086&DEV_E440&SUBSYS_00948086' } else { "PCI\VEN_8086&DEV_$d" }
    if ((Classify-WifiCard $id).Kind -ne $kind) { $fail += "8086:$d not classified as $kind" }
  }
  if ((Classify-WifiCard 'PCI\VEN_8086&DEV_E440&SUBSYS_01148086').Kind -ne 'intel-be-exp') { $fail += 'E440 BE211 must report as experimental' }
  # Ethernet chips must never be taken for Wi-Fi by their ID.
  foreach ($eth in 'PCI\VEN_10EC&DEV_8168', 'PCI\VEN_10EC&DEV_8125', 'PCI\VEN_8086&DEV_15F3', 'PCI\VEN_8086&DEV_15BC', 'PCI\VEN_14E4&DEV_16B1') {
    if (Test-KnownWifiId $eth) { $fail += "$eth is Ethernet but listed as Wi-Fi" }
  }
  foreach ($w in 'PCI\VEN_10EC&DEV_C852', 'PCI\VEN_10EC&DEV_8922', 'PCI\VEN_14C3&DEV_0616', 'PCI\VEN_8086&DEV_7E40', 'PCI\VEN_8086&DEV_43F0') {
    if (-not (Test-KnownWifiId $w)) { $fail += "$w not found as Wi-Fi by its ID" }
  }
  foreach ($k in $WifiChips.Keys) {
    if (-not $WifiKinds.ContainsKey($WifiChips[$k][0])) { $fail += "$k has unknown kind $($WifiChips[$k][0])" }
  }
  # Discovery timing: a #11-like start (passive 149, fast unlock on, held
  # frames, a peer unlocking it, the firmware's notice) and an older radio's
  # log with only the 5 s counters.
  $svc11 = @(
    '2026-11-21 10:00:00 starting: woken',
    '2026-11-21 10:00:05 radio: 10:00:05.050 radio: event: channel 149 passive',
    '2026-11-21 10:00:05 radio: 10:00:05.060 radio: experimental fast passive-channel unlock: on (discovery scans at 1.5, 12 and 30 s while the channel is passive)',
    '2026-11-21 10:00:05 radio: 10:00:05.100 radio: ready on channel 149, waiting for a client',
    '2026-11-21 10:00:07 radio: 10:00:07.000 radio: channel 149 is passive: fast discovery scan 1 of 3 so the firmware can learn the country',
    '2026-11-21 10:00:10 radio: 10:00:10.000 radio: tx: 0 submitted, 0 done, 0 failed; unicast: 0 resent, 0 given up, 0 waiting, 0 dropped; rate step 0 (0 up, 0 down); BA answers 0; 22 held (passive channel)',
    '2026-11-21 10:00:12 radio: 10:00:12.000 radio: discovery: first AWDL action frame after 7.0 s (channel 149, -60 dBm)',
    '2026-11-21 10:00:12 radio: 10:00:12.000 radio: AWDL peer heard on channel 149: transmitting allowed here',
    '2026-11-21 10:00:20 radio: 10:00:20.000 radio: regulatory: firmware notice TW (source 5)',
    '2026-11-21 10:00:20 radio: 10:00:20.000 radio: event: channel 149 active',
    '2026-11-21 10:00:25 radio: 10:00:25.000 radio: discovery: first AWDL MIF after 20.0 s',
    '2026-11-21 10:00:30 radio: 10:00:30.000 radio: discovery: first frame addressed to us after 25.0 s'
  )
  $eng11 = @(
    '09:59:00.000 2026-11-21 09:59:00,000 INFO engine started',
    '09:59:30.000 {"event":"peer","id":"stale","name":"before this start"}',
    '10:00:40.000 2026-11-21 10:00:40,000 WARNING a receiver at fe80::1 does not answer yet: timed out',
    '10:00:50.000 2026-11-21 10:00:50,000 WARNING a receiver at fe80::1 does not answer yet: timed out',
    '10:01:00.000 {"event":"peer","id":"x","name":"iPhone","model":null}'
  )
  $d11 = (Get-DiscoverySummary $svc11 $eng11) -join "`n"
  foreach ($want in '| Radio ready | +5 s |', '| AWDL channel at start | +5 s | `event: channel 149 passive` |',
                    '| Fast passive-channel unlock (experimental) | - | on |', '| First AWDL frame heard | +12 s |',
                    '| First MIF (awdld takes the peer as valid) | +25 s |', '| Discovery scans on the passive channel (1) | +7 s |',
                    '| Transmitting allowed (beacon or AWDL peer) | +12 s |', '| Firmware country notice | +20 s |',
                    '| Channel active (firmware country) | +20 s |', '| Frames held on the passive channel | - | up to 22 |',
                    '| First frame addressed to us | +30 s |', '| AirDrop engine: first device listed | +60 s | after 2 "does not answer yet" timeouts |') {
    if (-not $d11.Contains($want)) { $fail += "discovery timing (#11 log): missing $want" }
  }
  # MediaTek reports compact counters, not Intel's PSF/MIF breakdown (#576).
  $mtk = @(
    '2026-12-18 16:30:03 radio: 16:30:03.383 mtkradio: regproxy opened',
    '2026-12-18 16:30:10 radio: 16:30:10.283 mtkradio: ready on channel 149, waiting for a client',
    '2026-12-18 16:30:11 radio: 16:30:11.000 mtkradio: rx: 42 frames, 0 awdl, 0 addressed to us',
    '2026-12-18 16:30:15 radio: 16:30:15.000 mtkradio: rx: 812 frames, 306 awdl, 0 addressed to us'
  )
  $mtkTimeline = (Get-DiscoverySummary $mtk @() $true) -join [Environment]::NewLine
  if (-not $mtkTimeline.Contains('| First AWDL frame heard | +12 s |') -or
      -not $mtkTimeline.Contains('| First MIF (awdld takes the peer as valid) | - | not in the log |')) {
    $fail += 'MediaTek discovery timeline (#576)'
  }
  $svcOld = @(
    '2026-11-21 11:00:00 starting: boot (concurrent mode)',
    '2026-11-21 11:00:06 radio: 11:00:06.000 radio: ready on channel 44, waiting for a client',
    '2026-11-21 11:00:15 radio: 11:00:15.000 radio: rx: 100 frames, 3 AWDL action frames (3 PSF, 0 MIF; last -70 dBm), 0 addressed to us',
    '2026-11-21 11:00:20 radio: 11:00:20.000 radio: rx: 200 frames, 9 AWDL action frames (7 PSF, 2 MIF; last -70 dBm), 4 addressed to us'
  )
  $dOld = (Get-DiscoverySummary $svcOld @()) -join "`n"
  foreach ($want in '| First AWDL frame heard | +15 s |', '| First MIF (awdld takes the peer as valid) | +20 s |',
                    '| First frame addressed to us | +20 s |', '| Fast passive-channel unlock (experimental) | - | off |',
                    '| Transmitting allowed (beacon or AWDL peer) | - | not in the log |',
                    '| AirDrop engine: first device listed | - | none since this start; 0 "does not answer yet" timeouts |') {
    if (-not $dOld.Contains($want)) { $fail += "discovery timing (older log): missing $want" }
  }
  if (@(Get-DiscoverySummary @() @()).Count) { $fail += 'discovery timing: rows without a radio start' }
  # The MediaTek radio prints "tx: N acked, M failed" instead of the Intel
  # wording, so its Transmitting row used to be empty (#292).
  $mtkTx = @(
    '2026-12-04 19:13:09 radio: 19:13:09.775 mtkradio: rx: 7979 frames, 97 awdl, 17 addressed to us, 0 our own echoes; tx: 612 acked, 0 failed',
    '2026-12-04 19:13:49 radio: 19:13:49.776 mtkradio: rx: 24199 frames, 403 awdl, 5544 addressed to us, 0 our own echoes; tx: 4140 acked, 396 failed'
  )
  $row = Get-TransmitRow $mtkTx
  if ($row -ne '| Transmitting | ok | `mtkradio: tx: 4140 acked, 396 failed` |') { $fail += "MediaTek transmit row: $row" }
  if ((Get-TransmitRow @('2026-11-21 10:00:20 radio: 10:00:20.000 radio: tx: 120 submitted, 118 done, 2 failed; unicast: 0 resent, 0 given up, 0 waiting, 0 dropped')) -notmatch '^\| Transmitting \| ok \|') { $fail += 'Intel transmit row must stay ok' }
  if ((Get-TransmitRow @('2026-11-21 10:00:10 radio: 10:00:10.000 radio: tx: 0 submitted, 0 done, 0 failed; unicast: 0 resent, 0 given up, 0 waiting, 0 dropped; rate step 0 (0 up, 0 down); BA answers 0; 22 held (passive channel)')) -notmatch '^\| Transmitting \| FAIL \|') { $fail += 'passive-channel transmit row must stay FAIL' }
  if ((Get-TransmitRow @('2026-12-04 19:00:00 radio: ready on channel 149')) -ne '| Transmitting | ? | no tx statistics yet |') { $fail += 'transmit row without counters must stay ?' }
  # Firewall Block rules targeting windrop executables (#277).
  $fwDir = 'C:\Program Files\windrop'
  $fwRules = @(
    [pscustomobject]@{ DisplayName = 'Python'; Action = 'Block'; Enabled = 'True'; Direction = 'Inbound'; Profile = 'Public'; Program = 'C:\Program Files\windrop\python\python.exe' },
    [pscustomobject]@{ DisplayName = 'Python Disabled'; Action = 'Block'; Enabled = 'False'; Direction = 'Inbound'; Profile = 'Public'; Program = 'C:\Program Files\windrop\python\python.exe' },
    [pscustomobject]@{ DisplayName = 'windrop AirDrop engine'; Action = 'Allow'; Enabled = 'True'; Direction = 'Inbound'; Profile = 'Any'; Program = 'C:\Program Files\windrop\python\python.exe' },
    [pscustomobject]@{ DisplayName = 'Other Python'; Action = 'Block'; Enabled = 'True'; Direction = 'Inbound'; Profile = 'Public'; Program = 'C:\Python312\python.exe' }
  )
  $fwWarn = Get-FirewallBlockWarning $fwRules $fwDir
  if (-not $fwWarn -or $fwWarn -notlike '*1 enabled Block rule*' -or $fwWarn -notlike '*Python*' -or $fwWarn -notlike '*python.exe*') {
    $fail += "firewall block warning mismatch: $fwWarn"
  }
  if (Get-FirewallBlockWarning @($fwRules[1..3]) $fwDir) { $fail += 'disabled/allow/unrelated firewall rules must not trigger warning' }
  $provider = 'Microsoft-Windows-Kernel-Power'
  $baseTime = [datetime]::new(2026, 11, 21, 10, 0, 0, [DateTimeKind]::Local)
  $power = @(
    [pscustomobject]@{ ProviderName = $provider; Id = 42; TimeCreated = $baseTime; Message = 'PRIVATE-POWER-PAYLOAD' }
    [pscustomobject]@{ ProviderName = $provider; Id = 107; TimeCreated = $baseTime.AddMinutes(10) }
    [pscustomobject]@{ ProviderName = $provider; Id = 506; TimeCreated = $baseTime.AddMinutes(30) }
    [pscustomobject]@{ ProviderName = $provider; Id = 507; TimeCreated = $baseTime.AddHours(1) }
    [pscustomobject]@{ ProviderName = $provider; Id = 999; TimeCreated = $baseTime.AddHours(2) }
    [pscustomobject]@{ ProviderName = 'SomeOtherProvider'; Id = 42; TimeCreated = $baseTime }
    [pscustomobject]@{ ProviderName = $provider; Id = 107; TimeCreated = $null }
  )
  $powerRows = @(Get-PowerTransitionRows $power)
  $powerText = $powerRows -join "`n"
  $tail = @('| 507 | Exited Modern Standby |', '| 506 | Entering Modern Standby |',
            '| 107 | Resumed from sleep |', '| 42 | Entering sleep |')
  if ($powerRows.Count -ne $tail.Count) { $fail += 'power timeline: wrong number of rows' }
  else {
    for ($i = 0; $i -lt $tail.Count; $i++) {
      if (-not $powerRows[$i].EndsWith($tail[$i])) { $fail += "power timeline: row $i is malformed or unsorted" }
    }
  }
  if ($powerText.Contains('PRIVATE-POWER-PAYLOAD')) { $fail += 'power timeline: event payload leaked' }
  if ($powerText -notmatch '\| 2026-11-21 11:00:00 [+-]\d\d:\d\d \| 507') { $fail += 'power timeline: missing local timestamp or offset' }
  if (@(Get-PowerTransitionRows @()).Count) { $fail += 'power timeline: rows without events' }
  $many = @(1..25 | ForEach-Object { [pscustomobject]@{ ProviderName = $provider; Id = 42; TimeCreated = $baseTime.AddSeconds($_) } })
  if (@(Get-PowerTransitionRows $many).Count -ne 20) { $fail += 'power timeline: more than 20 rows' }
  # Vendor packages for the card, read from INF text.
  $mtkInf = "[Version]`r`nClass=Net`r`nProvider=%MTK%`r`nDriverVer=07/12/2024,5.4.0.3049`r`n[M]`r`n%D%=I,PCI\VEN_14C3&DEV_7922&SUBSYS_59111A3B`r`n"
  if ((Format-VendorInf $mtkInf 'oem12.inf' 'PCI\VEN_14C3&DEV_7922') -ne 'oem12.inf (version 5.4.0.3049)') { $fail += 'vendor INF for the card not listed' }
  if (Format-VendorInf $mtkInf 'oem12.inf' 'PCI\VEN_14C3&DEV_7902') { $fail += "another chip's vendor INF listed" }
  if (Format-VendorInf ($mtkInf -replace 'DEV_7922', 'DEV_79221') 'oem12.inf' 'PCI\VEN_14C3&DEV_7922') { $fail += '5-digit device ID listed as the card' }
  if (Format-VendorInf ($mtkInf + '; winawdl_regproxy') 'oem88.inf' 'PCI\VEN_14C3&DEV_7922') { $fail += "windrop's own INF listed as the vendor's" }
  if (Format-VendorInf ($mtkInf -replace 'Class=Net', 'Class=Bluetooth') 'oem15.inf' 'PCI\VEN_14C3&DEV_7922') { $fail += 'a Bluetooth INF listed as the Wi-Fi driver' }
  # #205: a profile folder with a space, JSON-escaped paths, an 8.3 short name and device names.
  $names = @('first', 'Ann Lee')
  $userCases = @(
    @('INFO receiving as <pc> on port 8771 into C:\Users\Ann Lee\Desktop\AirDrop', 'INFO receiving as <pc> on port 8771 into C:\Users\<user>\Desktop\AirDrop'),
    @('{"event":"ready","folder":"C:\\Users\\Ann Lee\\Desktop\\AirDrop","ask":true}', '{"event":"ready","folder":"C:\\Users\\<user>\\Desktop\\AirDrop","ask":true}'),
    @('"icon":"C:\\Users\\ANNLEE~1\\AppData\\Local\\Temp\\x.jp2"', '"icon":"C:\\Users\\<user>\\AppData\\Local\\Temp\\x.jp2"'),
    @('profile Ann Lee, account first', 'profile <user>, account <user>')
  )
  foreach ($c in $userCases) {
    $got = Hide-UserPaths $c[0] $names
    if ($got -ne $c[1]) { $fail += "user path: '$($c[0])' -> '$got'" }
  }
  $deviceCases = @(
    @('{"event":"peer","id":"<IPv6>","name":"Ann''s iPad Pro","model":null}', '{"event":"peer","id":"<IPv6>","name":"<device>","model":null}'),
    @('{"event":"asked","id":"r1","sender":"Ann 18Pro","model":"iPhone","files":[{"name":"A001.MOV"}]}', '{"event":"asked","id":"r1","sender":"<device>","model":"iPhone","files":[{"name":"A001.MOV"}]}'),
    @('INFO ask from Ann 18Pro (iPhone): type files, 1 item(s)', 'INFO ask from <device> (iPhone): type files, 1 item(s)')
  )
  foreach ($c in $deviceCases) {
    $got = Hide-DeviceNames $c[0]
    if ($got -ne $c[1]) { $fail += "device name: '$($c[0])' -> '$got'" }
  }
  $secretCases = @(
    @('X-Apple-GS-Token: abc123secret', 'X-Apple-GS-Token: <redacted>'),
    @('X-Apple-I-MD-M: mtoken== X-Apple-I-MD: dtoken==', 'X-Apple-I-MD-M: <redacted> X-Apple-I-MD: <redacted>'),
    @('Authorization: Bearer eyJsecret.jwt.token', 'Authorization: <redacted>'),
    @('password=mysecretpass', 'password=<redacted>')
  )
  foreach ($c in $secretCases) {
    $got = Hide-SecretHeaders $c[0]
    if ($got -ne $c[1]) { $fail += "secret header: '$($c[0])' -> '$got'" }
  }
  if ($fail) { $fail | ForEach-Object { Write-Host "FAIL $_" }; exit 1 }
  Write-Host "report.ps1 self-test: $($cases.Count) cases, ID tables, discovery timing and power transitions passed"
  exit 0
}

# --------------------------------------------------------------- elevation
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
  [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
  # The signed-in user's Desktop and engine log, before an elevation that may
  # run as another account.
  $desk = [Environment]::GetFolderPath('Desktop')
  $argLine = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -OutDir `"$desk`" " +
             "-UserData `"$env:LOCALAPPDATA`" -UserName `"$env:USERNAME`""
  if ($NoOpen) { $argLine += ' -NoOpen' }
  try { Start-Process powershell.exe -ArgumentList $argLine -Verb RunAs | Out-Null }
  catch { Write-Host 'windrop: the diagnostic report needs administrator rights.' }
  exit
}
if (-not $OutDir) { $OutDir = [Environment]::GetFolderPath('Desktop') }
if (-not $UserData) { $UserData = $env:LOCALAPPDATA }
if (-not $UserName) { $UserName = $env:USERNAME }
# The profile folder's name can differ from the account name ("First Last" for
# an account called "first"): C:\Users\<profile>\AppData\Local is $UserData.
$profileName = ''
try { $profileName = Split-Path (Split-Path (Split-Path $UserData -Parent) -Parent) -Leaf } catch { }
New-Item -ItemType Directory -Force $OutDir | Out-Null

$state = Join-Path $env:ProgramData 'windrop'
$app = $PSScriptRoot
# Downloaded on its own (for an older windrop): the installed copy's folder.
if (-not ((Test-Path (Join-Path $app 'windrop-engine.exe')) -or (Test-Path (Join-Path $app 'windrop-service-rs.exe')) -or (Test-Path (Join-Path $app 'WinDropService.exe')))) { $app = Join-Path $env:ProgramFiles 'windrop' }
$stamp = Get-Date -Format 'yyyyMMdd-HHmm'
$reportPath = Join-Path $OutDir "windrop-report-$stamp.md"
$logsPath = Join-Path $OutDir "windrop-logs-$stamp.txt"
Write-Host 'windrop: collecting the diagnostic report...'

# ---------------------------------------------------------------- helpers
function Read-Tail([string]$path, [int]$n) {
  if (-not (Test-Path $path)) { return @() }
  try { return @(Get-Content -LiteralPath $path -Tail $n -Encoding UTF8 -ErrorAction Stop) } catch { return @() }
}
function Read-All([string]$path) {
  if (-not (Test-Path $path)) { return @() }
  try { return @(Get-Content -LiteralPath $path -Encoding UTF8 -ErrorAction Stop) } catch { return @() }
}
function Try-Get([scriptblock]$block) { try { & $block } catch { $null } }
# netsh's output: UTF-8 on some systems, the OEM code page on others (it came
# out garbled on a Traditional Chinese Windows 11, issue #11). Strict UTF-8
# first, then the OEM code page.
function Run-Netsh([string[]]$netshArgs) {
  $tmp = [IO.Path]::GetTempFileName()
  try {
    $p = Start-Process netsh.exe -ArgumentList $netshArgs -NoNewWindow -Wait -PassThru -RedirectStandardOutput $tmp
    $bytes = [IO.File]::ReadAllBytes($tmp)
    try { $text = (New-Object System.Text.UTF8Encoding($false, $true)).GetString($bytes) }
    catch { $text = [Text.Encoding]::GetEncoding($OemCodePage).GetString($bytes) }
    return @($text -split "`r?`n")
  } catch { return @() } finally { Remove-Item $tmp -ErrorAction SilentlyContinue }
}

# Service log, the rotated copy first (oldest lines first).
$serviceLog = @(Read-All (Join-Path $state 'service.log.1')) + @(Read-All (Join-Path $state 'service.log'))
$engineDir = Join-Path $UserData 'windrop'
$engineLog = @(Read-All (Join-Path $engineDir 'engine.log.old')) + @(Read-All (Join-Path $engineDir 'engine.log'))
$appleIdLog = Read-All (Join-Path $engineDir 'appleid\appleid.log')
$installLog = Read-All (Join-Path $state 'install.log')
$restoreLog = Read-All (Join-Path $state 'restore.log')

# --------------------------------------------------------------- redaction
# SSIDs: Windows' saved profiles, the current connection and the names the
# service logged; longest first so a name inside another goes second.
$ssids = New-Object System.Collections.Generic.List[string]
foreach ($line in (Run-Netsh @('wlan', 'show', 'profiles'))) {
  if ($line -match '^\s{4}.+?\s:\s(.+)$') { $ssids.Add($Matches[1].Trim()) }
}
$wlanInterfaces = Run-Netsh @('wlan', 'show', 'interfaces')
foreach ($line in $wlanInterfaces) {
  if ($line -match '^\s*SSID\s*:\s(.+)$') { $ssids.Add($Matches[1].Trim()) }
}
foreach ($line in $serviceLog) {
  foreach ($m in [regex]::Matches($line, '(?:joining|connecting to|chosen in windrop|Forget|forget|the last used|reconnect to|reconnect Windows to|connected to)\s+"([^"]+)"')) { $ssids.Add($m.Groups[1].Value) }
  foreach ($m in [regex]::Matches($line, '^\S+ \S+ Wi-Fi: "([^"]+)"')) { $ssids.Add($m.Groups[1].Value) }
}
$ssidList = @($ssids | Where-Object { $_ -and $_.Length -ge 3 } | Sort-Object -Unique | Sort-Object Length -Descending)
$macMap = @{}
$ipMap = @{}
function Redact([string]$s) {
  if (-not $s) { return $s }
  $i = 0
  foreach ($name in $ssidList) { $i++; $s = Hide-Ssid $s $name "<SSID-$i>" }
  # "event: bss <bssid> <channel> <dBm> <security> <ssid hex>": the name in hex.
  $s = [regex]::Replace($s, '(event: bss \S+ \S+ \S+ \S+ )[0-9A-Fa-f]+', '$1<ssid-hex>')
  $s = [regex]::Replace($s, '\b[0-9A-Fa-f]{2}([:-])[0-9A-Fa-f]{2}(\1[0-9A-Fa-f]{2}){4}\b', {
    param($m) $k = $m.Value.ToLower().Replace('-', ':')
    if (-not $macMap.ContainsKey($k)) { $macMap[$k] = "<MAC-$($macMap.Count + 1)>" }
    $macMap[$k] })
  # Private, link-local and CGNAT IPv4 (version numbers such as 23.150.0.4 stay).
  $s = [regex]::Replace($s, '\b(?:10\.\d{1,3}|192\.168|172\.(?:1[6-9]|2\d|3[01])|169\.254|100\.(?:6[4-9]|[7-9]\d|1[01]\d|12[0-7]))\.\d{1,3}\.\d{1,3}\b', {
    param($m) if (-not $ipMap.ContainsKey($m.Value)) { $ipMap[$m.Value] = "<IP-$($ipMap.Count + 1)>" }
    $ipMap[$m.Value] })
  $s = [regex]::Replace($s, '(?i)\b(?:fe80|f[cd][0-9a-f]{2}|2[0-9a-f]{3}):[0-9a-f:%]{2,}[0-9a-f]', '<IPv6>')
  $s = [regex]::Replace($s, '\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b', '<email>')
  $s = Hide-UserPaths $s @($UserName, $profileName)
  $s = Hide-DeviceNames $s
  $s = Hide-SecretHeaders $s
  if ($env:COMPUTERNAME) { $s = $s.Replace($env:COMPUTERNAME, '<pc>') }
  return $s
}

# ------------------------------------------------------------- collection
$os = Try-Get { Get-CimInstance Win32_OperatingSystem }
$cv = Try-Get { Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' }
$cs = Try-Get { Get-CimInstance Win32_ComputerSystem }
$proc = Try-Get { Get-CimInstance Win32_Processor | Select-Object -First 1 }
$cpu = if ($proc -and $proc.Name) { "$($proc.Name)".Trim() }
$cpuArch = if ($proc -and $null -ne $proc.Architecture) { @([int]$proc.Architecture) } else { @() }
$dg = Try-Get { Get-CimInstance -Namespace root\Microsoft\Windows\DeviceGuard -ClassName Win32_DeviceGuard }
$svc = Get-Service WinDropService -ErrorAction SilentlyContinue
$svcStart = Try-Get { (Get-CimInstance Win32_Service -Filter "Name='WinDropService'").StartMode }
$exe = @((Join-Path $app 'windrop-engine.exe'), (Join-Path $app 'windrop-service-rs.exe'), (Join-Path $app 'WinDropService.exe')) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $exe) { $exe = Join-Path $app 'windrop-engine.exe' }
$version = Try-Get { (Get-Item (Join-Path $app 'windrop.exe')).VersionInfo.ProductVersion }
if (-not $version) { $version = Try-Get { (Get-Item $exe).VersionInfo.ProductVersion } }
$config = Try-Get { Get-Content (Join-Path $state 'service.json') -Raw | ConvertFrom-Json }
# Every present device once: the supported card and the other wireless cards
# below both come from it.
$pnpAll = @(Try-Get { Get-PnpDevice -PresentOnly } | Where-Object { $_ })
$card = Select-SupportedWifiCard $pnpAll
# A device property as text ('' when missing); any device, not only $card, so
# the report can show an unsupported card's driver too.
function Dev-Prop([string]$instanceId, [string]$key) {
  if (-not $instanceId) { return '' }
  $v = Try-Get { (Get-PnpDeviceProperty -InstanceId $instanceId -KeyName $key -ErrorAction Stop).Data }
  if ($null -eq $v) { return '' } else { return "$v" }
}
function Card-Prop([string]$key) {
  if (-not $card) { return '' }
  return (Dev-Prop $card.InstanceId $key)
}
# The other wireless cards (not $card), up to 5, PCIe first. Three sources, as
# each misses some: (1) the adapter's medium, WLAN (1) or native 802.11 (9);
# (2) a known Wi-Fi chip ID, which also finds a disabled card or a card with
# no driver or network class; (3) the adapter's name. Only
# physical devices (PCI\, USB\): Wi-Fi Direct and TAP adapters are virtual.
function Find-OtherWireless($pnp, [string]$exclude) {
  $candidates = @()
  $skip = @{}
  foreach ($a in @(Try-Get { Get-NetAdapter -IncludeHidden -ErrorAction Stop } | Where-Object { $_ })) {
    if (-not $a.PnPDeviceID) { continue }
    if ($a.NdisPhysicalMedium -eq 8 -or "$($a.PhysicalMediaType)" -match 'Wireless\s*WAN') {
      # A cellular modem may also have "Wireless" in its friendly name.
      $skip[$a.PnPDeviceID] = $true
    } elseif ($a.NdisPhysicalMedium -in 1, 9 -or "$($a.PhysicalMediaType)" -match '802\.11|Wireless\s*LAN') {
      $candidates += @($pnp | Where-Object { $_.InstanceId -eq $a.PnPDeviceID })
    }
  }
  # Match exact known Wi-Fi VEN:DEV pairs across all PnP classes, so a card
  # with no driver (Class = Unknown) or bound to WinAwdlRadio is still found.
  $candidates += @($pnp | Where-Object { Test-KnownWifiId $_.InstanceId })
  # Do not match bare "Killer" (Ethernet chips E2600/E3100 use it too); match
  # Killer wireless models only.
  $candidates += @($pnp | Where-Object { $_.Class -eq 'Net' -and "$($_.FriendlyName)" -match 'Wi-?Fi|Wireless|802\.11|WLAN|RZ[67]\d\d|FastConnect|Killer.*(?:AX|BE|1[4567]\d\d)|无线|無線' })
  $found = foreach ($d in $candidates) {
    if (-not $d -or "$($d.InstanceId)" -notmatch '^(PCI|USB)\\') { continue }
    if ($exclude -and $d.InstanceId -eq $exclude) { continue }
    $k = "$($d.InstanceId)".ToUpper()
    if ($skip.ContainsKey($k)) { continue }
    $skip[$k] = $true
    $d
  }
  return @($found | Where-Object { $_ } | Sort-Object { if ($_.InstanceId -match '^PCI\\') { 0 } else { 1 } } | Select-Object -First 5)
}
$otherWireless = @(Find-OtherWireless $pnpAll $(if ($card) { $card.InstanceId } else { '' }))
# A card without a driver may have no friendly name yet.
function Dev-Name($dev) {
  if ($dev.FriendlyName) { return (Redact $dev.FriendlyName) }
  if ($dev.Name) { return (Redact $dev.Name) }
  return 'unnamed device'
}
# One line per device: name, ID without the instance part (a USB adapter's
# serial, often its MAC address), and what windrop makes of it.
function Wireless-Summary($dev) {
  $c = Classify-WifiCard $dev.InstanceId $dev.FriendlyName
  $hw = if ($c.Bus -and $c.HardwareId -and $c.HardwareId -ne $c.Bus) { "$($c.Bus)\$($c.HardwareId)" } else { $c.HardwareId }
  return "$(Dev-Name $dev) (``$(Redact $hw)``): $($c.Chip), $($c.Status)"
}
$procs = @('windrop-radio', 'windrop-radio-iwm', 'windrop-radio-aic', 'windrop-radio-rtl', 'windrop-radio-rtw89', 'windrop-radio-qca', 'windrop-radio-mt', 'windrop-radio-mtk', 'awdld', 'windrop', 'windrop-service-rs', 'WinDropService') | ForEach-Object {
  $p = Get-Process $_ -ErrorAction SilentlyContinue
  if ($p) { "$_ (running)" } else { "$_ (not running)" }
}
$engineStatus = try {
  $workers = @(Get-CimInstance Win32_Process -Filter "Name='windrop-airdrop.exe' OR Name='windrop-engine.exe'" -Property Name,CommandLine -ErrorAction Stop)
  Get-AirDropWorkerStatus $workers
} catch { 'unknown (process query failed)' }

# Bring-up of the last radio start, from the service log.
# It begins at the last "radio: card" line, or at the "taking the card" line
# just before it (or after it, when the last attempt failed at the bind).
$attempt = @()
$lastRadio = -1; $lastTake = -1
for ($i = 0; $i -lt $serviceLog.Count; $i++) {
  if ($serviceLog[$i] -match 'radio: card 0x|radio: checkpoint 1 \(bus\):|mtkradio: regproxy opened:|mt79\d\d: register proxy open on') { $lastRadio = $i }
  elseif ($serviceLog[$i] -match 'taking the card from') { $lastTake = $i }
}
$start = $lastRadio
if ($lastTake -gt $lastRadio) { $start = $lastTake }
elseif ($lastTake -ge 0 -and $lastRadio -ge 0) {
  $between = $serviceLog[$lastTake..$lastRadio] | Where-Object { $_ -match 'radio: card 0x|mtkradio: regproxy opened:|mt79\d\d: register proxy open on' }
  if (@($between).Count -eq 1) { $start = $lastTake }
}
if ($start -ge 0) { $attempt = $serviceLog[$start..($serviceLog.Count - 1)] }
function Stage([string]$name, [string]$ok, [string]$bad, [string]$skipIf = '') {
  $okLine = $attempt | Where-Object { $_ -match $ok } | Select-Object -Last 1
  $badLine = if ($bad) { $attempt | Where-Object { $_ -match $bad } | Select-Object -Last 1 } else { $null }
  if ($skipIf -and -not ($attempt | Where-Object { $_ -match $skipIf })) { return "| $name | - | not applicable |" }
  if ($badLine) { return "| $name | FAIL | ``$(Redact (($badLine -replace '^\S+ \S+ ', '') -replace '\|', '/'))`` |" }
  if ($okLine) { return "| $name | ok | ``$(Redact (($okLine -replace '^\S+ \S+ ', '') -replace '\|', '/'))`` |" }
  return "| $name | ? | not reached |"
}

# --------------------------------------------------------------- the report
$sb = New-Object System.Text.StringBuilder
function W([string]$s = '') { [void]$sb.AppendLine($s) }

W '# windrop diagnostic report'
W ''
W "Generated $(Get-Date -Format 'yyyy-MM-dd HH:mm'). SSIDs, MAC and IP addresses, the user and computer names are replaced by placeholders; please look it over before posting."
W ''
W '## Summary'
W ''
W "- windrop: $(if ($version) { $version } else { 'not found at ' + (Redact $app) })"
W "- Windows: $(if ($os) { $os.Caption }) $(if ($cv) { $cv.DisplayVersion }) (build $(if ($cv) { "$($cv.CurrentBuild).$($cv.UBR)" }))"
W "- Service: $(if ($svc) { "$($svc.Status), start $svcStart" } else { 'not installed' }); mode $(if ($config) { $config.Mode } else { '?' })"
# Without a supported card, say which card is there and why it is not (#16).
$cardSummary = if ($card) { "$($card.FriendlyName) ($($card.InstanceId -replace '\\[^\\]+$', ''))" }
  elseif ($otherWireless.Count) { "no supported Wi-Fi card found; detected $(Wireless-Summary $otherWireless[0])$(if ($otherWireless.Count -gt 1) { " (+$($otherWireless.Count - 1) more below)" })" }
  else { 'no supported Wi-Fi card found' }
W "- Card: $cardSummary"
$lastErr = $serviceLog | Where-Object { $_ -match 'start failed|bring-up failed|keeps failing|taking the card failed|LMAC error|UMAC error|firmware error|refusing|cannot give' } | Select-Object -Last 1
$lastWrite = (Get-Item -LiteralPath (Join-Path $engineDir 'engine.log') -ErrorAction SilentlyContinue).LastWriteTime
$noClientLog = (-not $lastWrite -or -not $engineLog.Count -or (Test-OldEngineLog $attempt $lastWrite))
# The AirDrop engine's failures too (#4: "none in the log" beside send failures).
$lastEngineErr = $engineLog | Where-Object { $_ -match '"state":"failed"|Traceback|\bERROR\b|send failed|WinError' -and $_ -notmatch 'mdns: (send|query) failed' } | Select-Object -Last 1
W "- Last error: $(if ($lastErr) { '`' + (Redact $lastErr) + '`' } else { 'none in the service log' })"
W "- Last sharing engine error: $(if ($noClientLog) { 'no current engine.log; status unknown' } elseif ($lastEngineErr) { '`' + (Redact ($lastEngineErr -replace '`', "'")) + '`' } else { 'none' })"
W ''
W '## Bring-up (last radio start)'
W ''
if ($start -lt 0) {
  W 'No radio start in the service log.'
} else {
  W "From ``$(Redact ($attempt[0] -replace '\|', '/'))``"
  W ''
  W '| Step | Result | Line |'
  W '|---|---|---|'
  W (Stage 'Take the card (driver bind)' 'radio: card 0x|mtkradio: regproxy opened:|mt79\d\d: register proxy open on' 'taking the card failed|binding .* failed|register proxy did not start|register proxy not openable')
  W (Stage 'Identify the card' 'radio: .*\([^)]*family|mtkradio: MTK chip_id=|mt79\d\d: ASIC 79\d\d revision' 'unsupported card|not an Intel device|card does not answer')
  W (Stage 'DMA memory' 'DMA: \d+ pages in use|mtkradio: 32-bit DMA pool locked|mt79\d\d: \d+ DMA pages below 4 GiB' 'out of DMA memory for (the rings|receive|the transmit|command|the firmware|the peripheral)|could not lock|DMA: .*fail|DMA memory below 4 GiB: only|SeLockMemoryPrivilege')
  W (Stage 'Load the firmware' 'radio: firmware \S+: \d+ LMAC|mtkradio: loading RAM firmware|mt79\d\d: WM firmware \S+' 'firmware has more sections|no image loader|cannot read|firmware file')
  W (Stage 'Firmware alive' 'radio: firmware alive|mtkradio: MT792\d firmware booted and ready|mt79\d\d: firmware ready bit set' 'did not come alive|failed ALIVE|no ALIVE notification|card not ready|APM init failed|hardware start failed')
  W (Stage 'PNVM (AX210 family)' 'PNVM: \d+ bytes for this SKU' 'PNVM: none|PNVM: no buffer|PNVM: out of DMA|no PNVM_INIT_COMPLETE|did not take its platform NVM' 'AX210 family')
  W (Stage 'Firmware init (INIT_COMPLETE)' 'radio: NVM: tx antennas|mtkradio: WFDMA rings allocated|mt79\d\d: DMA round-trip verified|mt79\d\d: WFDMA on' 'no INIT_COMPLETE|INIT_EXTENDED_CFG failed|NVM_ACCESS_COMPLETE failed|reading the NVM failed')
  W (Stage 'Firmware setup commands' 'mt79\d\d: .* mode on channel|radio: ready on channel|mtkradio: tuned to ch' 'firmware init commands failed|PHY context add failed|MAC context|binding failed')
  W (Stage 'Radio ready' 'radio: ready on channel|mtkradio: listening on ' 'radio exited during bring-up|never became ready')
  $awdl = $attempt | Where-Object { $_ -match 'rx: \d+ frames, (\d+) (?:AWDL action frames|awdl\b)' } | ForEach-Object { [int]$Matches[1] } | Measure-Object -Maximum
  # MIF counts (0.1.9+): awdld takes a peer as valid only after one (#16).
  $mif = $attempt | Where-Object { $_ -match 'AWDL action frames \((\d+) PSF, (\d+) MIF' } | ForEach-Object { [int]$Matches[2] } | Measure-Object -Maximum
  $peers = @($attempt | Where-Object { $_ -match 'event: peer-channel|event: peer-country' }).Count
  W "| AWDL frames heard | $(if ($awdl.Maximum -gt 0) { 'ok' } else { '?' }) | $(if ($awdl.Count) { "up to $($awdl.Maximum) AWDL action frames$(if ($mif.Count) { " ($($mif.Maximum) MIF)" }); $peers peer channel/country events" } else { 'no rx statistics yet' }) |"
  # Transmitting: on a passive 5 GHz channel the radio sends nothing until a
  # beacon (or, 0.1.10+, an AWDL peer) is heard there (#11).
  W (Get-TransmitRow $attempt)
  # Experimental A-MPDU sending (0.1.15+): prefer the last active (asking/agreed)
  # snapshot over a trailing idle line so completed/fallback sends are not hidden (#4).
  $aggActive = $attempt | Where-Object { $_ -match 'radio: aggregate: (asking|agreed)|A-MPDU to \S+ agreed:' } | Select-Object -Last 1
  $aggLast = if ($aggActive) { $aggActive } else { $attempt | Where-Object { $_ -match 'radio: aggregate: (idle|asking|agreed)|A-MPDU to \S+ agreed:' } | Select-Object -Last 1 }
  if ($aggLast) {
    $aggRow = if ($aggLast -match 'aggregate: agreed|A-MPDU to \S+ agreed:') { 'ok' } elseif ($aggLast -match 'aggregate: asking') { 'asking' } else { '-' }
    W "| A-MPDU sending | $aggRow | ``$(Redact ((($aggLast -replace '^\S+ \S+ (?:radio: )*', '') -replace '\|', '/')))`` |"
  }
  # The latest station event decides: "authenticating" is a step of every join,
  # not a failure (#4, #14, #16 all showed FAIL while connected).
  $wifiLast = $attempt | Where-Object { $_ -match 'event: wifi \S|not supported beside AirDrop|not joining a saved network' } | Select-Object -Last 1
  $wifiRow = if (-not $wifiLast) { 'not applicable' }
    elseif ($wifiLast -match 'event: wifi connected') { 'ok' }
    elseif ($wifiLast -match 'event: wifi (failed|deauth)|not supported beside AirDrop') { 'FAIL' }
    elseif ($wifiLast -match 'not joining a saved network') { 'not applicable' }
    else { 'joining' }
  W "| Wi-Fi station | $(if ($wifiRow -eq 'not applicable') { '-' } else { $wifiRow }) | $(if ($wifiLast) { '`' + (Redact (($wifiLast -replace '^\S+ \S+ ', '') -replace '\|', '/')) + '`' } else { 'no station in this start' }) |"
  W ''
  $fw = $attempt | Where-Object { $_ -match 'LMAC error|UMAC error|SecBoot|UMAC PC' } | Select-Object -Last 4
  if ($fw) {
    W 'Firmware error tables:'
    W ''
    W '```'
    $fw | ForEach-Object { W (Redact $_) }
    W '```'
    W ''
  }
}

W '## System'
W ''
W "- Computer: $(if ($cs) { "$($cs.Manufacturer) $($cs.Model)" })"
W "- CPU: $cpu"
W "- Edition: $(if ($cv) { $cv.EditionID }), $(if ($os) { $os.OSArchitecture })"
# An x64-emulated process on ARM64 reads AMD64 in PROCESSOR_ARCHITECTURE, so
# also check the machine value under Session Manager and Win32_Processor.
$machineArch = Try-Get { (Get-ItemProperty -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment' -Name PROCESSOR_ARCHITECTURE -ErrorAction Stop).PROCESSOR_ARCHITECTURE }
$arm64Note = Format-Arm64Note @($env:PROCESSOR_ARCHITECTURE, $env:PROCESSOR_ARCHITEW6432, $machineArch) $cpuArch
if ($arm64Note) { W $arm64Note }
W "- VBS: $(if ($dg) { @('off', 'configured', 'running')[[int]$dg.VirtualizationBasedSecurityStatus] } else { '?' }); services running: $(if ($dg) { ($dg.SecurityServicesRunning -join ',') } else { '?' }) (2 = HVCI / Memory Integrity)"
W "- Processes: $($procs -join ', '); AirDrop engine: $engineStatus"
W ''

W '## Wi-Fi card'
W ''
if ($card) {
  W "- Device: $($card.FriendlyName), status $($card.Status), class $($card.Class)"
  W "- Hardware ID: ``$(($card.InstanceId -split '\\')[1])``"
  $c = Classify-WifiCard $card.InstanceId $card.FriendlyName
  if ($card.InstanceId -match '^PCI\\VEN_8086&DEV_(A840|7740)(?=&|\\|$)' -or $card.InstanceId -match '^USB\\VID_(?:0DB0&PID_991D|2357&PID_0150|0BDA&PID_C820|0BDA&PID_B851|A69C&PID_88DE)(?=&|\\|$)') {
    W "- Chip: $($c.Chip); $($c.Status)"
  }
  W "- Driver: service $(Card-Prop 'DEVPKEY_Device_Service'), INF $(Card-Prop 'DEVPKEY_Device_DriverInfPath'), version $(Card-Prop 'DEVPKEY_Device_DriverVersion'), provider $(Card-Prop 'DEVPKEY_Device_DriverProvider')"
  $problem = Card-Prop 'DEVPKEY_Device_ProblemCode'
  W "- Device Manager problem code: $(if ($problem) { $problem } else { '0' }) (0 = none; 10 = cannot start; 28 = no driver; 31/37/39 = driver did not load; 52 = signature)"
  # The NTSTATUS behind a problem code (#18: code 31 with 0xC0000494 on Windows 10).
  $problemStatus = Card-Prop 'DEVPKEY_Device_ProblemStatus'
  if ($problemStatus) { W ("- Problem status: 0x{0:X8}" -f ([int64]$problemStatus -band 0xFFFFFFFF)) }
  W "- Vendor driver to give it back to: $(if ($config -and $config.VendorInf) { Split-Path $config.VendorInf -Leaf } else { 'not recorded' })"
  # None here means Windows has no driver to take the card back when windrop lets go of it.
  $hwBus = ($card.InstanceId -split '\\')[0]
  $hwBase = ($card.InstanceId -split '\\')[1] -replace '&SUBSYS.*$', ''
  $vendorPkgs = @(Try-Get { Get-VendorInfsForCard ($hwBus + '\' + $hwBase) } | Where-Object { $_ })
  W "- Vendor driver packages for this card in the driver store: $(if ($vendorPkgs.Count) { $vendorPkgs -join '; ' } else { 'none (Windows has no Wi-Fi driver for this card: install it from the PC maker or Windows Update)' })"
  # Windows' own record of the card's driver installs and start failures.
  $devId = ($card.InstanceId -split '\\')[1] -replace '&SUBSYS.*$', ''
  $pnp = @(Try-Get { Get-WinEvent -LogName 'Microsoft-Windows-Kernel-PnP/Configuration' -MaxEvents 400 -ErrorAction Stop |
           Where-Object { $_.Message -like "*$devId*" } | Select-Object -First 8 } | Where-Object { $_ })
  if ($pnp.Count) {
    W '- Recent driver events (Kernel-PnP):'
    W ''
    W '```'
    $pnp | ForEach-Object { W (Redact ("$($_.TimeCreated.ToString('yyyy-MM-dd HH:mm:ss')) [$($_.Id)] " + (($_.Message -split "`r?`n" | Where-Object { $_.Trim() }) -join ' | '))) }
    W '```'
    W ''
  }
  $umdf = @(Try-Get { Get-WinEvent -FilterHashtable @{ LogName = 'System'; ProviderName = 'Microsoft-Windows-DriverFrameworks-UserMode' } -MaxEvents 6 -ErrorAction Stop } | Where-Object { $_ })
  if ($umdf.Count) {
    W '- Recent user-mode driver (UMDF) events:'
    W ''
    W '```'
    $umdf | ForEach-Object { W (Redact ("$($_.TimeCreated.ToString('yyyy-MM-dd HH:mm:ss')) [$($_.Id)] " + (($_.Message -split "`r?`n" | Where-Object { $_.Trim() }) -join ' | '))) }
    W '```'
    W ''
  }
  # Windows' device-install log for the register proxy's last install: why a
  # driver bound but did not start shows up here (#18, Windows 10).
  $setupLog = Join-Path $env:windir 'INF\setupapi.dev.log'
  $setupLines = @(Try-Get { Get-Content $setupLog -Tail 6000 -ErrorAction Stop })
  if ($setupLines.Count) {
    # Section starts; the last one that installed the register proxy is the
    # one that explains a failed bind (giving the card back installs Intel's
    # driver afterwards, in its own section).
    $all = @(for ($i = 0; $i -lt $setupLines.Count; $i++) { if ($setupLines[$i] -match '^>>>  \[') { $i } })
    $starts = @(for ($k = 0; $k -lt $all.Count; $k++) {
      $last = if ($k + 1 -lt $all.Count) { $all[$k + 1] - 1 } else { $setupLines.Count - 1 }
      if (($setupLines[$all[$k]..$last] -join ' ') -match 'winawdl_regproxy|RegProxy|WUDFRd') { $all[$k] }
    })
    if ($starts.Count) {
      $from = $starts[-1]
      $section = @($setupLines[$from..($setupLines.Count - 1)])
      $end = [Array]::FindIndex([string[]]$section, [Predicate[string]] { param($l) $l -match '^<<<  \[Exit status' })
      if ($end -ge 0) { $section = $section[0..$end] }
      $keep = @($section | Where-Object { $_ -match '^(>>>|<<<)|!!!|^\s+!|Exit status|[Ss]ervice|WUDF|Install|Driver Node|Selected|Status|error|failed' } | Select-Object -First 45)
      if ($keep.Count) {
        W '- Last device install (setupapi.dev.log):'
        W ''
        W '```'
        $keep | ForEach-Object { W (Redact $_.TrimEnd()) }
        W '```'
        W ''
      }
    }
  }
  $radioCard = $serviceLog | Where-Object { $_ -match 'radio: card 0x|\((AX210|22000) family' } | Select-Object -Last 2
  $radioCard | ForEach-Object { W "- Radio: ``$(Redact ($_ -replace '^\S+ \S+ radio: \S+ radio: ', ''))``" }
  # A second wireless card (a desktop with a USB stick, a laptop with an added
  # card) can confuse which one Windows uses for its own Wi-Fi.
  $otherWireless | ForEach-Object { W "- Additional wireless device: $(Wireless-Summary $_)" }
} else {
  W 'No Wi-Fi card windrop supports is present.'
  # Each wireless card that is there, with what it is and its driver, so a
  # report tells an unlisted ID from a card windrop cannot drive (#16).
  foreach ($o in $otherWireless) {
    $c = Classify-WifiCard $o.InstanceId $o.FriendlyName
    W ''
    W "- Other wireless device: $(Dev-Name $o), bus $(if ($c.Bus) { $c.Bus } else { '?' }), status $($o.Status), class $(if ($o.Class) { $o.Class } else { 'none (no driver)' })"
    W "  - Hardware ID: ``$(Redact $c.HardwareId)``"
    W "  - Chip: $($c.Chip); $($c.Status)"
    if ($c.Note) { W "  - $($c.Note)" }
    $svcName = Dev-Prop $o.InstanceId 'DEVPKEY_Device_Service'
    $inf = Dev-Prop $o.InstanceId 'DEVPKEY_Device_DriverInfPath'
    $drvVer = Dev-Prop $o.InstanceId 'DEVPKEY_Device_DriverVersion'
    $drvProv = Dev-Prop $o.InstanceId 'DEVPKEY_Device_DriverProvider'
    W "  - Driver: service $(if ($svcName) { Redact $svcName } else { 'none' }), INF $(if ($inf) { Redact $inf } else { 'none' }), version $(if ($drvVer) { Redact $drvVer } else { '?' }), provider $(if ($drvProv) { Redact $drvProv } else { '?' })"
    $oProblem = Dev-Prop $o.InstanceId 'DEVPKEY_Device_ProblemCode'
    W "  - Device Manager problem code: $(if ($oProblem) { $oProblem } else { '0' })"
  }
  if ($otherWireless.Count) {
    W ''
    W 'Which cards windrop can support, and why: https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/HARDWARE.md'
  }
}
if ($config) {
  W "- Settings: mode $($config.Mode), country '$($config.Country)', start channel $($config.StartChannel), peer channel $($config.PeerChannel), on-demand idle $($config.IdleSeconds) s"
  # The experimental switches change how the radio sends and scans: say which are on.
  # A-MPDU has no switch since 0.1.35 (an old config's "Aggregate" field is stale, so ignore it).
  W "- Faster sending: always on (0.1.25+). A-MPDU sending: always on (0.1.35+). Balanced Bluetooth coexistence: always on, Intel (0.1.37+). Experimental: fast passive-channel unlock $(if ($config.FastUnlock) { 'on' } else { 'off' })"
}
W ''

W '## Network'
W ''
W '| Adapter | Description | Status | Speed | Metric (IPv4) |'
W '|---|---|---|---|---|'
$ifs = Try-Get { Get-NetIPInterface -AddressFamily IPv4 -ErrorAction Stop }
$presentAdapters = @(Try-Get { Get-NetAdapter -IncludeHidden -ErrorAction Stop | Where-Object { $_.Status -ne 'Not Present' } })
foreach ($a in $presentAdapters) {
  $metric = ($ifs | Where-Object { $_.InterfaceIndex -eq $a.ifIndex } | Select-Object -First 1).InterfaceMetric
  W "| $(Redact $a.Name) | $(Redact $a.InterfaceDescription) | $($a.Status) | $($a.LinkSpeed) | $metric |"
}
W ''
if (-not ($presentAdapters | Where-Object { $_.Name -eq 'windrop' })) {
  $hiddenTap = @(Try-Get { Get-NetAdapter -Name 'windrop' -IncludeHidden -ErrorAction Stop })
  if ($hiddenTap.Count) {
    W "windrop TAP adapter: $($hiddenTap[0].Status) ($($hiddenTap[0].InterfaceDescription))"
  } else {
    W 'windrop TAP adapter: missing'
  }
  W ''
}
$routes = @(Try-Get { Get-NetRoute -DestinationPrefix '0.0.0.0/0' -ErrorAction Stop })
W "Default routes: $($routes.Count)"
foreach ($r in $routes) { W "- $(Redact $r.InterfaceAlias): route metric $($r.RouteMetric), interface metric $(($ifs | Where-Object { $_.InterfaceIndex -eq $r.ifIndex } | Select-Object -First 1).InterfaceMetric)" }
W ''
W 'Windows Wi-Fi (netsh wlan show interfaces; names and addresses removed):'
W ''
W '```'
foreach ($line in $wlanInterfaces) {
  if ($line -match '^\s*$' -or $line -match '(?i)SSID|Physical|物理|Profile|配置文件|Hosted|承载') { continue }
  W (Redact $line.TrimEnd())
}
W '```'
W ''
$excludedPorts = @(Run-Netsh @('interface', 'ipv6', 'show', 'excludedportrange', 'protocol=tcp') | Where-Object { $_ -match '^\s*\d+\s+\d+' })
if ($excludedPorts.Count) {
  W 'TCP IPv6 excluded port ranges:'
  W ''
  W '```'
  $excludedPorts | Select-Object -First 30 | ForEach-Object { W $_.Trim() }
  W '```'
  W ''
  $portWarning = Get-AirDropPortWarning $excludedPorts
  if ($portWarning) {
    W $portWarning
    W ''
  }
}
$fwEntries = @(Try-Get {
  Get-NetFirewallApplicationFilter -ErrorAction Stop |
    Where-Object { Test-WindropFirewallProgram $_.Program $app } |
    ForEach-Object {
      $prog = $_.Program
      $_ | Get-NetFirewallRule -ErrorAction SilentlyContinue | ForEach-Object {
        [pscustomobject]@{ DisplayName = $_.DisplayName; Action = $_.Action; Enabled = $_.Enabled; Direction = $_.Direction; Profile = $_.Profile; Program = $prog }
      }
    }
} | Where-Object { $_ })
$fwWarning = Get-FirewallBlockWarning $fwEntries $app
if ($fwWarning) {
  W (Redact $fwWarning)
  W ''
} else {
  W 'Windows Firewall block rules for windrop executables: none detected.'
  W ''
}
$netProfiles = @(Try-Get { Get-NetConnectionProfile -ErrorAction Stop | Where-Object { $_.InterfaceAlias -match '^(awdl0|windrop)$' } } | Where-Object { $_ })
if ($netProfiles.Count) {
  $profSummary = ($netProfiles | ForEach-Object { "$($_.InterfaceAlias): $($_.NetworkCategory)" }) -join '; '
  W "Adapter firewall profiles: $profSummary"
  W ''
}

# AirDrop runs over IPv6 on awdl0 alone (#504).
$v6Off = [uint32](Try-Get { (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\Tcpip6\Parameters' -Name DisabledComponents -ErrorAction Stop).DisabledComponents -band 0xffffffffL })
W ('IPv6 in Windows: {0} (DisabledComponents 0x{1:x})' -f $(if ($v6Off -band 0x10) { 'TURNED OFF, AirDrop cannot work' } else { 'on' }), $v6Off)
$v6Bind = @(Try-Get { Get-NetAdapterBinding -Name awdl0 -ComponentID ms_tcpip6 -ErrorAction Stop } | Where-Object { $_ })
if ($v6Bind.Count) { W "IPv6 on awdl0: $(if ($v6Bind[0].Enabled) { 'on' } else { 'TURNED OFF, AirDrop cannot work' })" }
W ''

W '## Sleep / wake'
W ''
W 'Recent Windows power transitions (up to 20 in 3 days). Compare with the time Wi-Fi or file transfers slowed down. Missing events do not rule out sleep.'
W ''
Get-PowerTransitionSummary | ForEach-Object { W $_ }
W ''

W '## Bluetooth'
W ''
$bt = @(Try-Get { Get-PnpDevice -PresentOnly -Class Bluetooth -ErrorAction Stop | Where-Object { $_.FriendlyName -notmatch 'Enumerator|RFCOMM|LE Generic|Avrcp|Hands-?free|Audio' } | Select-Object -First 6 } | Where-Object { $_ })
if ($bt.Count) { $bt | ForEach-Object { W "- $(Redact $_.FriendlyName): $($_.Status)" } } else { W 'No Bluetooth adapter found.' }
W ''

W '## Discovery timeline'
W ''
if ($start -ge 0) {
  W "Discovery timing (last radio start, seconds after ``$(Redact (($attempt[0] -replace '^\S+ \S+ ', '') -replace '\|', '/'))``):"
  W ''
  W '| Step | After | Line |'
  W '|---|---|---|'
  Get-DiscoverySummary $attempt $engineLog $noClientLog | ForEach-Object { W (Redact $_) }
  W ''
}
W 'Service (radio ready, AWDL channel and peers, Wi-Fi):'
W ''
W '```'
$lastAwdl = -1
$timeline = foreach ($line in ($serviceLog | Select-Object -Last 4000)) {
  # Also what unlocks a passive channel and the first steps of discovery (#11).
  if ($line -match 'ready on channel|event: peer-channel|event: peer-country|event: channel|moving there|stayed passive|starting:|stopping:|Wi-Fi: joining|event: wifi |gateway|transmitting allowed here|regulatory: firmware notice|is passive: |fast discovery scan done|discovery: first |experimental fast passive-channel unlock') { $line }
  elseif ($line -match 'rx: \d+ frames, (\d+) (?:AWDL action frames|awdl\b)') {
    $n = [int]$Matches[1]
    if (($lastAwdl -le 0 -and $n -gt 0) -or ($n -lt $lastAwdl)) { $line }
    $lastAwdl = $n
  }
}
$timeline | Select-Object -Last 40 | ForEach-Object { W (Redact $_) }
W '```'
W ''
if ($noClientLog) { W 'Client: no current engine.log. Any entries below are historical, not evidence for this radio session.' }
else { W 'Client (looking for devices, Bluetooth beacon, peers, transfers):' }
W ''
W '```'
# Huawei Share's own reasons (#146): a refused record's fields and a failed
# connection's kind of address; neither line has an error word in it.
# The runtime's own "rejected" line comes every 2 s and would push the reasons
# out of the last 40: it is counted instead.
$rejected = @($engineLog | Where-Object { $_ -match 'detail=huawei_discovery_rejected' }).Count
$engineLog | Where-Object { $_ -notmatch 'detail=huawei_discovery_rejected' -and
                            $_ -match '"event":"(looking|peer|lost|ask|progress|done|error|engine)"|beacon|Traceback|ERROR|WARNING|huawei: (discovery record refused|connect failed|discovery (on|off))' } |
  Select-Object -Last 40 | ForEach-Object { W (Redact $_) }
if ($rejected) { W "(Huawei Share refused $rejected discovery records in this log; the reasons are the \"discovery record refused\" lines)" }
W '```'
W ''

W '## Key log lines'
W ''
W '```'
$serviceLog | Where-Object { $_ -match '(?i)error|fail|refus|cannot|could not|timed out|not supported|exited|restart|giving the card|taking the card|ready on|PNVM|INIT_COMPLETE|NVM:|alive|unsupported' } |
  Select-Object -Last 120 | ForEach-Object { W (Redact $_) }
W '```'
W ''

function Details([string]$title, $lines) {
  W '<details>'
  W "<summary>$title</summary>"
  W ''
  W '```'
  $lines | ForEach-Object { W (Redact $_) }
  W '```'
  W ''
  W '</details>'
  W ''
}
Details 'service.log (last 250 lines)' ($serviceLog | Select-Object -Last 250)
Details 'engine.log (last 150 lines)' ($engineLog | Select-Object -Last 150)
if ($appleIdLog.Count) { Details 'appleid.log (last 80 lines)' ($appleIdLog | Select-Object -Last 80) }
Details 'install.log (last 80 lines)' ($installLog | Select-Object -Last 80)

$report = $sb.ToString()
# GitHub takes at most 65536 characters in an issue body.
if ($report.Length -gt 60000) {
  $report = $report.Substring(0, 60000) + "`n`n(cut at 60000 characters; the full logs are in the .txt file)`n"
}
[IO.File]::WriteAllText($reportPath, $report, (New-Object System.Text.UTF8Encoding($false)))

# ---------------------------------------------------------- full logs file
$full = New-Object System.Text.StringBuilder
foreach ($part in @(
    @('service.log (+ service.log.1)', $serviceLog),
    @('engine.log (+ engine.log.old)', $engineLog),
    @('appleid.log', $appleIdLog),
    @('install.log', $installLog),
    @('restore.log', $restoreLog))) {
  [void]$full.AppendLine("===== $($part[0]) =====")
  foreach ($l in $part[1]) { [void]$full.AppendLine((Redact $l)) }
  [void]$full.AppendLine()
}
[IO.File]::WriteAllText($logsPath, $full.ToString(), (New-Object System.Text.UTF8Encoding($false)))

Write-Host "windrop: report written to $reportPath"
Write-Host "windrop: full logs written to $logsPath"
if (-not $NoOpen) {
  try { Set-Clipboard -Value $report } catch { }
  Start-Process notepad.exe -ArgumentList "`"$reportPath`""
  Start-Process explorer.exe -ArgumentList "/select,`"$reportPath`""
  Write-Host 'The report is also on the clipboard. Paste it into a GitHub issue and attach the .txt file.'
  Start-Sleep -Seconds 3
}
