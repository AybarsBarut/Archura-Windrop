# Installs windrop from the staged folder it sits in. Changes, in order:
#   1. copies the files to %ProgramFiles%\windrop
#   2. makes a code-signing certificate on this PC, trusts it, signs the
#      register-proxy driver with it and deletes its private key (nothing else
#      can ever be signed with what this PC now trusts); adds the driver to the
#      driver store, which takes over nothing by itself
#   3. installs TAP-Windows if no tap0901 adapter exists (concurrent mode)
#   4. two inbound firewall rules, link-local addresses only
#   5. the WinDropService service, started
# The Wi-Fi card is only taken by the service, and given back on uninstall.
# -DryRun says what would happen and changes nothing.
# -SelfTest checks the card classification and the refusal message below
# against made-up devices and exits 0 (all pass) or 1; it needs no
# administrator rights and no card, and changes and writes nothing.
#
# Needs administrator rights. There is no "#Requires -RunAsAdministrator": it
# is checked while the script is parsed, before param(), so -SelfTest could not
# run on a build machine without them. The same check is made below instead,
# before anything is written.
# -Modules lists the optional parts that are on (comma separated, see
# $WindropModules below). A manual wildcard install excludes Apple ID Plus;
# name appleidplus explicitly to opt in to the machine-wide Apple Root CA.
# Setup passes 'auto': keep what the current install has on (modules.json, which
# the plugin store changes), everything for an install from before modules, and
# only AirDrop (with the radar view) for a new install. Every module's files are
# always installed; modules.json only says which are on, so the plugin store
# turns modules on and off without downloading anything.
param([switch]$DryRun, [string]$Target = "$env:ProgramFiles\Archura Windrop", [switch]$SelfTest, [string]$Modules = '*')
$ErrorActionPreference = 'Stop'
# -match, -like and ToUpper() follow the current culture. In Turkish, "i" and "I"
# are not the same letter, so "pci\ven_..." would not match "PCI\VEN_...".
[Threading.Thread]::CurrentThread.CurrentCulture = [Globalization.CultureInfo]::InvariantCulture
$explicitPlusTrust = ($Modules -split ',' | ForEach-Object { $_.Trim() }) -contains 'appleidplus'

# Started from PowerShell 7, Windows PowerShell inherits PS7's PSModulePath:
# Microsoft.PowerShell.Security then loads a second time ("AuditToString is
# already present") and the Cert: drive cannot be created, which the driver
# signing below needs. A Desktop edition gets its own module path back.
if ($PSVersionTable.PSEdition -eq 'Desktop') {
  $env:PSModulePath = @(
    (Join-Path ([Environment]::GetFolderPath('MyDocuments')) 'WindowsPowerShell\Modules'),
    (Join-Path $env:ProgramFiles 'WindowsPowerShell\Modules'),
    (Join-Path $PSHOME 'Modules')
  ) -join ';'
}

# ------------------------------------------------ Wi-Fi card classification
# Without a supported card the setup said only "no Intel Wi-Fi card windrop
# supports", so an RTL8852CE owner did not learn that winawdl runs their card,
# and nobody learned which ID to post (docs/HARDWARE.md, step 4). The setup
# runs this script from its own temporary folder, alone: the tables below match
# installer/report.ps1's, and -SelfTest fails when they drift apart (or from
# restore.ps1's supported IDs).
#
# The supported IDs are iwxradio/src/cards.h's kDeviceIds, the register
# proxy's INF, report.ps1's, restore.ps1's and install.ps1's check: keep them in step.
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
  if (-not $chip) { $chip = if ($device) { "$vendorName $device (not in windrop's table)" } else { "$vendorName (not in windrop's table)" } }
  return [pscustomobject]@{
    Bus = $bus; Vendor = $vendorName; VendorId = $vendor; DeviceId = $device
    HardwareId = $(if ($parts.Count -gt 1) { $parts[1] } else { $id })
    Chip = $chip; Family = $chip; Kind = $kind; Status = $WifiKinds[$kind][0]; Note = $WifiKinds[$kind][1]
  }
}
# A known Wi-Fi chip by its PCI ID (supported or not).
function Test-KnownWifiId([string]$InstanceId) {
  $c = Classify-WifiCard $InstanceId
  if ($c.Bus -eq 'USB') { return ($c.Kind -like 'supported*') }
  if ($c.Bus -ne 'PCI') { return $false }
  return ($c.Kind -eq 'supported' -or $WifiChips.ContainsKey($c.VendorId + ':' + $c.DeviceId))
}

# ------------------------------------------------------ the refusal message
# The supported-card check: exact Intel, Realtek, MediaTek and TP-Link USB IDs,
# with a 4-hex boundary so a 5-digit device ID (e.g. DEV_43F01, DEV_C8520 or
# PID_01500) can never match.
$SupportedCardPattern = '^(?:PCI\\(?:VEN_8086&DEV_(' + ($SupportedIntelIds -join '|') + ')|VEN_8086&DEV_272B|VEN_8086&DEV_A370|VEN_8086&DEV_2526|VEN_8086&DEV_24FD|VEN_10EC&DEV_(C852|C822|C821|B852|B85B|8922|892B)|VEN_14C3&DEV_(7902|7920|7961|0608|7922|0616|7925|0717|7927|6639|0738)|VEN_0B48&DEV_7922|VEN_17CB&DEV_1107&SUBSYS_(?:E0F7105B|80001EAC|E0E617AA))|USB\\(?:VID_0DB0&PID_991D|VID_2357&PID_0150|VID_0BDA&PID_C820|VID_0BDA&PID_C811|VID_0BDA&PID_B851|VID_A69C&PID_88DE))(?=&|\\|$)'
# 8086:7740 is the Arrow Lake CNVi slot. Which radio module sits on it (AX203
# HR, AX211 GF, BE201/BE211 Wi-Fi 7) the radio only reads at bring-up, so the
# card failed there with "unsupported card: Bz with RF type ..." (#30). Intel's
# own driver names the module, so a Wi-Fi 7 name on that ID is refused here;
# the BE201 is the one ported (FM radio, #347).
function Test-UnportedCnviRadio($dev) {
  return ("$($dev.InstanceId)" -match '^PCI\\VEN_8086&DEV_7740(?=&|\\|$)' -and
          "$($dev.FriendlyName)" -match '(?i)Wi-?Fi 7|\bBE2\d\d\b' -and
          "$($dev.FriendlyName)" -notmatch '\bBE201\b')
}
function Format-CnviWifi7Message($dev) {
  $name = (ConvertTo-AsciiText "$($dev.FriendlyName)").Trim()
  return "This PC's Intel card ($name, PCI\VEN_8086&DEV_7740) carries a Wi-Fi 7 radio. On this ID windrop runs only the AX203, AX211 and BE201 radios; windrop cannot run here."
}
function Test-NonWifiRtl8821Function([string]$InstanceId) {
  return ("$InstanceId" -match '^USB\\VID_0BDA&PID_(C820|B851)&MI_(?!02(?=&|\\|$))[0-9A-F]{2}(?=&|\\|$)')
}
function Test-SupportedWifiCard($dev) {
  return ($dev.InstanceId -match $SupportedCardPattern -and -not (Test-NonWifiRtl8821Function $dev.InstanceId) -and
          -not (Test-UnportedCnviRadio $dev) -and
          -not (Test-UnportedBe211 $dev.InstanceId $dev.FriendlyName))
}

# Windows on ARM64 runs x64 programs under emulation (the client and engine
# start), but the AirDrop radio cannot run there: its register proxy is a UMDF
# driver, and a driver must be native (the package carries only the x64 binary
# and an NTamd64 INF; the ARM64 code integrity policy also refuses the locally
# signed catalog). Such a PC gets the LAN-share-only install a PC with no
# supported card already gets: Windows keeps the Wi-Fi card and the sharing
# protocols that use the normal network stay available.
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
function Test-Arm64Host {
  # An x64-emulated process on ARM64 is told PROCESSOR_ARCHITECTURE=AMD64 (and
  # has no PROCESSOR_ARCHITEW6432); an x86 one reports ARM64 there. The
  # machine's own value under Session Manager is right in every process; if
  # that lookup fails, warn and fall back to Win32_Processor.Architecture.
  $machine = $null
  $procArch = @()
  try {
    $machine = (Get-ItemProperty -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment' -Name PROCESSOR_ARCHITECTURE -ErrorAction Stop).PROCESSOR_ARCHITECTURE
  } catch {
    Write-Warning "Could not read machine PROCESSOR_ARCHITECTURE from registry: $($_.Exception.Message); falling back to Win32_Processor"
  }
  if (-not "$machine".Trim()) {
    try {
      $procArch = @(Get-CimInstance Win32_Processor -ErrorAction Stop |
                    Where-Object { $null -ne $_.Architecture } |
                    ForEach-Object { [int]$_.Architecture })
    } catch {
      Write-Warning "Could not query Win32_Processor.Architecture: $($_.Exception.Message)"
    }
  }
  return (Test-Arm64Arch @($env:PROCESSOR_ARCHITECTURE, $env:PROCESSOR_ARCHITEW6432, $machine) $procArch)
}

# Decide from the complete PnP snapshot. Unknown hardware is never handed
# to an AWDL backend, even if its friendly name matches a supported card.
function Get-RadioPlan($Devices) {
  $cards = @($Devices | Where-Object { $null -ne $_ -and (Test-SupportedWifiCard $_) })
  return [pscustomobject]@{ Cards = $cards; LanOnly = ($cards.Count -eq 0) }
}
$Be211UnsupportedMessage = 'This PC has an Intel BE211 (PCI\VEN_8086&DEV_A840). It uses a WH radio and different firmware from the BE201; windrop does not support it.'
$NoSupportedCard = 'This PC has no Wi-Fi card windrop supports (Intel AX201, AX200, AX203, AX210, AX211, AX411, 9560 on Qu, BE200/BE201 (experimental), Realtek RTL8821CE/RTL8852BE/RTL8852CE/RTL8922AE, MediaTek MT7902/MT7920/MT7921/MT7922/MT7925/MT7927 (experimental), or Qualcomm WCN7850); windrop cannot run here.'
$ReportUrl = 'https://github.com/AybarsBarut/Archura-Windrop/blob/main/installer/report.ps1'
$IssuesUrl = 'https://github.com/AybarsBarut/Archura-Windrop/issues'
# Adapter names that say wireless. As report.ps1: not bare "Killer" (its
# Ethernet chips E2600/E3100 use it too). The CJK words are \u escapes so this
# file stays ASCII: Windows PowerShell 5.1 reads a file without a BOM in the
# ANSI code page.
$WifiNamePattern = 'Wi-?Fi|Wireless|802\.11|WLAN|RZ[67]\d\d|FastConnect|Killer.*(?:AX|BE|1[4567]\d\d)|\u65E0\u7EBF|\u7121\u7DDA'

# The wireless cards present, up to 5, PCIe first: report.ps1's three sources
# (adapters whose medium is native 802.11, known Wi-Fi chip IDs, adapter
# names), physical devices only. Takes the device and adapter lists instead of
# reading them, so -SelfTest can feed made-up ones.
function Select-WirelessDevices($Pnp, $Adapters) {
  $candidates = @()
  $skip = @{}
  foreach ($a in @($Adapters | Where-Object { $_ })) {
    if (-not $a.PnPDeviceID) { continue }
    if ($a.NdisPhysicalMedium -eq 8 -or "$($a.PhysicalMediaType)" -match 'Wireless\s*WAN') {
      # A cellular modem may also have "Wireless" in its friendly name.
      $skip[$a.PnPDeviceID] = $true
    } elseif ($a.NdisPhysicalMedium -in 1, 9 -or "$($a.PhysicalMediaType)" -match '802\.11|Wireless\s*LAN') {
      $candidates += @($Pnp | Where-Object { $_.InstanceId -eq $a.PnPDeviceID })
    }
  }
  $candidates += @($Pnp | Where-Object { $_ -and (Test-KnownWifiId $_.InstanceId) })
  $candidates += @($Pnp | Where-Object { $_ -and $_.Class -eq 'Net' -and "$($_.FriendlyName)" -match $WifiNamePattern })
  $found = foreach ($d in $candidates) {
    if (-not $d -or "$($d.InstanceId)" -notmatch '^(PCI|USB)\\') { continue }
    $k = "$($d.InstanceId)".ToUpper()
    if ($skip.ContainsKey($k)) { continue }
    $skip[$k] = $true
    $d
  }
  return @($found | Where-Object { $_ } | Sort-Object { if ($_.InstanceId -match '^PCI\\') { 0 } else { 1 } } | Select-Object -First 5)
}

# Text as is if it is printable ASCII, else ''. The setup reads
# install-error.txt as an ANSI string: a device name in Chinese or with a
# trademark sign would come out garbled, so such a name is left out (the chip
# name from the table says what the card is anyway).
function ConvertTo-AsciiText([string]$Text) {
  if ("$Text" -cmatch '^[\x20-\x7E]*$') { return "$Text" }
  return ''
}

# The refusal: which wireless cards are there, their IDs without the instance
# part (a USB adapter's serial is often its MAC address), why windrop does not
# run on them, winawdl for an RTL8852CE, and how to get a card supported.
function Format-UnsupportedCardMessage($Devices) {
  $lines = @($NoSupportedCard)
  $devs = @($Devices | Where-Object { $_ })
  if ($devs.Count) {
    $lines += 'Wireless card(s) found on this PC:'
    foreach ($d in $devs) {
      $c = Classify-WifiCard $d.InstanceId $d.FriendlyName
      $id = if (-not $c.VendorId) { $c.Bus }
            elseif ($c.Bus -eq 'USB') { "USB\VID_$($c.VendorId)&PID_$($c.DeviceId)" }
            else { "$($c.VendorId):$($c.DeviceId), PCI\VEN_$($c.VendorId)&DEV_$($c.DeviceId)" }
      $id = ConvertTo-AsciiText $id
      $name = (ConvertTo-AsciiText $d.FriendlyName).Trim()
      if (-not $name) { $name = (ConvertTo-AsciiText $d.Name).Trim() }
      $label = if ($name) { "$name ($id)" } else { $id }
      $lines += "- $($label): $($c.Chip), $($c.Status)."
      if ($c.Note) {
        $lines += "  $($c.Note)"
      }
    }
  } else {
    $lines += 'No wireless card was found on this PC (a card turned off in the BIOS or by a hardware switch does not show up).'
  }
  $lines += 'To get a card supported, run the diagnostic report (it needs no windrop install):'
  $lines += '  download:'
  $lines += "  $ReportUrl"
  $lines += '  run: powershell -ExecutionPolicy Bypass -File report.ps1'
  $lines += '  post the report it puts on the Desktop at:'
  $lines += "  $IssuesUrl"
  # Every line is ASCII by construction; this only guards against a future edit.
  return ($lines | ForEach-Object { ConvertTo-AsciiText $_ }) -join "`r`n"
}

# Match Windows Firewall application-filter paths that point at windrop's own
# executables (e.g. a user clicking Cancel on a Windows Firewall prompt creates
# an explicit Inbound Block rule for python\python.exe, which overrides every
# port-based Allow rule and silently drops IPv6 multicast loopback, #277).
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

# NetSecurity reports a missing group as a query miss on a clean install.
# Other lookup errors must not be mistaken for an empty set of rules.
function Get-WindropFirewallGroup([string]$group, [scriptblock]$query = {
  param($name)
  Get-NetFirewallRule -Group $name -ErrorAction Stop
}) {
  try {
    & $query $group
  } catch {
    if ($_.CategoryInfo.Category -ne 'ObjectNotFound' -or
        $_.FullyQualifiedErrorId -notlike 'CmdletizationQuery_NotFound*') { throw }
  }
}

# A group query can return a rule that disappeared before removal (#923).
# Only tolerate that exact provider error, and verify the postcondition.
function Clear-WindropFirewallGroup([string]$group, $rules, [scriptblock]$remove, [scriptblock]$readBack) {
  $verify = $false
  foreach ($rule in $rules) {
    if ($rule.Group -ne $group) { continue }
    try {
      & $remove $rule
    } catch {
      if ($_.FullyQualifiedErrorId -ne 'Windows System Error 2,Remove-NetFirewallRule' -or
          $_.CategoryInfo.Category -ne 'ObjectNotFound') { throw }
      $verify = $true
    }
  }
  if ($verify) {
    $left = @(& $readBack | Where-Object { $_.Group -eq $group })
    if ($left.Count) { throw "Firewall cleanup incomplete: $($left.Count) rule(s) remain in $group" }
  }
}

function Select-BlockingWindropFirewallRules($rules, [string]$installDir) {
  $hit = @()
  foreach ($r in @($rules)) {
    if (-not $r) { continue }
    if ("$($r.Action)" -ne 'Block') { continue }
    if (Test-WindropFirewallProgram "$($r.Program)" $installDir) { $hit += $r }
  }
  return $hit
}

# Optional modules, in modules.json order. Every module's files are installed;
# modules.json only says which are on. The client's --plugin-selftest checks that
# this list matches Modules.All and app/client/modules/*/plugin.json.
$WindropModules = @('quickshare', 'huaweishare', 'xiaomi', 'localsend', 'mta', 'mtav1', 'relay', 'clash',
                 'themes', 'dragfloat', 'finder', 'radar', 'list', 'grid', 'appleidplus')

# Setup's -Modules auto: what an update keeps on. Nobody loses a part they had:
# an install from before modules (no modules.json) keeps everything; one with
# modules.json keeps exactly what it lists; only a new install starts with AirDrop.
function Get-AutoModules([string]$Dir) {
  # Apple ID Plus is new and opt-in: old installs keep everything they had,
  # but do not gain it automatically.
  $legacy = @($WindropModules | Where-Object { $_ -notin @('appleidplus', 'mtav1') }) -join ','
  $current = Join-Path $Dir 'modules.json'
  if (Test-Path -LiteralPath $current) {
    try {
      $list = @((Get-Content -LiteralPath $current -Raw | ConvertFrom-Json).modules | Where-Object { $_ })
      return [pscustomobject]@{ Spec = ($list -join ','); Why = 'kept from the current install' }
    } catch { return [pscustomobject]@{ Spec = $legacy; Why = 'modules.json unreadable, existing parts kept on' } }
  }
  if (Test-Path -LiteralPath (Join-Path $Dir 'windrop.exe')) {
    return [pscustomobject]@{ Spec = $legacy; Why = 'earlier install from before modules, existing parts kept on' }
  }
  return [pscustomobject]@{ Spec = ''; Why = 'new install, AirDrop only (more in the plugin store)' }
}

function Resolve-WindropModules([string]$Spec) {
  $all = @($WindropModules)
  if ("$Spec".Trim() -eq '*') { $chosen = $all }
  else {
    $chosen = @("$Spec" -split '[,; ]+' | ForEach-Object { $_.Trim().ToLowerInvariant() } |
                Where-Object { $_ -and $_ -in $WindropModules } | Select-Object -Unique)
  }
  if (-not ($chosen | Where-Object { $_ -in 'radar', 'list', 'grid' })) { $chosen = @($chosen) + 'radar' }
  # Keep the order of $WindropModules so modules.json is stable.
  return [pscustomobject]@{ Chosen = @($all | Where-Object { $_ -in $chosen }) }
}

# Walk the installation, not any junction or symbolic link inside it.
# Install the sharing transports on fresh LAN-only systems. Their network
# listeners still require consent in Settings. Preserve upgrades and manual
# module selections, including deliberate removals.
function Get-LanShareModules([string]$Spec, [bool]$Fresh) {
  if ($Fresh) { $Spec = 'localsend,quickshare,huaweishare,xiaomi,mta,mtav1,radar' }
  return (Resolve-WindropModules $Spec).Chosen
}

# True on a brand-new LAN-only install, or on ARM64 when recovering from an
# earlier pre-fix install that aborted at the x64 driver step before creating
# either the service or lan-share-only and left a default view-only modules.json
# behind (e.g. ["radar"]). Upgrades of existing installs keep their choices.
function Test-FreshLanModules([string]$Dir, [bool]$LanOnly, [bool]$HasService, [bool]$Arm64 = $false) {
  if (-not $LanOnly) { return $false }
  $modFile = Join-Path $Dir 'modules.json'
  $exeFile = Join-Path $Dir 'windrop.exe'
  if (!(Test-Path -LiteralPath $modFile) -and !(Test-Path -LiteralPath $exeFile)) { return $true }
  if (-not $Arm64 -or $HasService -or (Test-Path -LiteralPath (Join-Path $Dir 'lan-share-only'))) { return $false }
  if (!(Test-Path -LiteralPath $modFile)) { return $false }
  try {
    $list = @((Get-Content -LiteralPath $modFile -Raw | ConvertFrom-Json).modules | Where-Object { $_ })
    $transports = @($list | Where-Object { $_ -in 'quickshare', 'huaweishare', 'xiaomi', 'localsend', 'mta', 'mtav1' })
    return ($transports.Count -eq 0)
  } catch { return $false }
}

function Get-NekoPayloadFiles([string]$Root) {
  $pending = New-Object 'System.Collections.Generic.Stack[string]'
  $pending.Push([IO.Path]::GetFullPath($Root))
  while ($pending.Count) {
    $next = $pending.Pop()
    foreach ($entry in (Get-ChildItem -LiteralPath $next -Force -ErrorAction SilentlyContinue)) {
      if (($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { continue }
      if ($entry.PSIsContainer) { $pending.Push($entry.FullName) }
      else { $entry }
    }
  }
}

# Fixed list from the old self-contained Windows x64 client/service publish.
# Do not trust paths in the installed deps.json, and never touch shared .NET.
function Clear-NekoManagedDesktop([IO.DirectoryInfo]$Base, [string]$Stage) {
  if (-not $Stage -or -not (Test-Path -LiteralPath (Join-Path $Stage 'windrop-engine.exe') -PathType Leaf) -or
      (Test-Path -LiteralPath (Join-Path $Stage 'windrop.dll'))) { return }
  $markers = 'windrop.deps.json','windrop.runtimeconfig.json'
  foreach ($name in $markers) {
    if (-not (Test-Path -LiteralPath (Join-Path $Base.FullName $name) -PathType Leaf)) { return }
  }
  $managed = @'
Accessibility.dll clretwrc.dll clrgc.dll clrjit.dll Common.Logging.Core.dll Common.Logging.dll coreclr.dll
CoreJ2K.dll CoreJ2K.Windows.dll D3DCompiler_47_cor3.dll DirectWriteForwarder.dll Google.Protobuf.dll hostfxr.dll
hostpolicy.dll KcpSharp.dll Makaretu.Dns.dll Makaretu.Dns.Multicast.dll Microsoft.CSharp.dll
Microsoft.DiaSymReader.Native.amd64.dll Microsoft.Extensions.Configuration.Abstractions.dll
Microsoft.Extensions.Configuration.Binder.dll Microsoft.Extensions.Configuration.CommandLine.dll
Microsoft.Extensions.Configuration.dll Microsoft.Extensions.Configuration.EnvironmentVariables.dll
Microsoft.Extensions.Configuration.FileExtensions.dll Microsoft.Extensions.Configuration.Json.dll
Microsoft.Extensions.Configuration.UserSecrets.dll Microsoft.Extensions.DependencyInjection.Abstractions.dll
Microsoft.Extensions.DependencyInjection.dll Microsoft.Extensions.Diagnostics.Abstractions.dll
Microsoft.Extensions.Diagnostics.dll Microsoft.Extensions.FileProviders.Abstractions.dll
Microsoft.Extensions.FileProviders.Physical.dll Microsoft.Extensions.FileSystemGlobbing.dll
Microsoft.Extensions.Hosting.Abstractions.dll Microsoft.Extensions.Hosting.dll
Microsoft.Extensions.Hosting.WindowsServices.dll Microsoft.Extensions.Logging.Abstractions.dll
Microsoft.Extensions.Logging.Configuration.dll Microsoft.Extensions.Logging.Console.dll
Microsoft.Extensions.Logging.Debug.dll Microsoft.Extensions.Logging.dll Microsoft.Extensions.Logging.EventLog.dll
Microsoft.Extensions.Logging.EventSource.dll Microsoft.Extensions.Options.ConfigurationExtensions.dll
Microsoft.Extensions.Options.dll Microsoft.Extensions.Primitives.dll Microsoft.VisualBasic.Core.dll
Microsoft.VisualBasic.dll Microsoft.VisualBasic.Forms.dll Microsoft.Win32.Primitives.dll
Microsoft.Win32.Registry.AccessControl.dll Microsoft.Win32.Registry.dll Microsoft.Win32.SystemEvents.dll
Microsoft.Windows.SDK.NET.dll mscordaccore.dll mscordbi.dll mscorlib.dll mscorrc.dll msquic.dll
windrop-flclash-link.dll Windrop.Contracts.dll Windrop.Core.dll windrop.dll netstandard.dll PenImc_cor3.dll
PresentationCore.dll PresentationFramework-SystemCore.dll PresentationFramework-SystemData.dll
PresentationFramework-SystemDrawing.dll PresentationFramework-SystemXml.dll
PresentationFramework-SystemXmlLinq.dll PresentationFramework.Aero.dll PresentationFramework.Aero2.dll
PresentationFramework.AeroLite.dll PresentationFramework.Classic.dll PresentationFramework.dll
PresentationFramework.Luna.dll PresentationFramework.Royale.dll PresentationNative_cor3.dll PresentationUI.dll
QRCoder.dll ReachFramework.dll SimpleBase.dll System.AppContext.dll System.Buffers.dll System.CodeDom.dll
System.Collections.Concurrent.dll System.Collections.dll System.Collections.Immutable.dll
System.Collections.NonGeneric.dll System.Collections.Specialized.dll System.ComponentModel.Annotations.dll
System.ComponentModel.DataAnnotations.dll System.ComponentModel.dll System.ComponentModel.EventBasedAsync.dll
System.ComponentModel.Primitives.dll System.ComponentModel.TypeConverter.dll
System.Configuration.ConfigurationManager.dll System.Configuration.dll System.Console.dll System.Core.dll
System.Data.Common.dll System.Data.DataSetExtensions.dll System.Data.dll System.Design.dll
System.Diagnostics.Contracts.dll System.Diagnostics.Debug.dll System.Diagnostics.DiagnosticSource.dll
System.Diagnostics.EventLog.dll System.Diagnostics.EventLog.Messages.dll System.Diagnostics.FileVersionInfo.dll
System.Diagnostics.PerformanceCounter.dll System.Diagnostics.Process.dll System.Diagnostics.StackTrace.dll
System.Diagnostics.TextWriterTraceListener.dll System.Diagnostics.Tools.dll System.Diagnostics.TraceSource.dll
System.Diagnostics.Tracing.dll System.DirectoryServices.dll System.dll System.Drawing.Common.dll
System.Drawing.Design.dll System.Drawing.dll System.Drawing.Primitives.dll System.Dynamic.Runtime.dll
System.Formats.Asn1.dll System.Formats.Tar.dll System.Globalization.Calendars.dll System.Globalization.dll
System.Globalization.Extensions.dll System.IO.Compression.Brotli.dll System.IO.Compression.dll
System.IO.Compression.FileSystem.dll System.IO.Compression.Native.dll System.IO.Compression.ZipFile.dll
System.IO.dll System.IO.FileSystem.AccessControl.dll System.IO.FileSystem.dll System.IO.FileSystem.DriveInfo.dll
System.IO.FileSystem.Primitives.dll System.IO.FileSystem.Watcher.dll System.IO.IsolatedStorage.dll
System.IO.MemoryMappedFiles.dll System.IO.Packaging.dll System.IO.Pipes.AccessControl.dll System.IO.Pipes.dll
System.IO.UnmanagedMemoryStream.dll System.Linq.dll System.Linq.Expressions.dll System.Linq.Parallel.dll
System.Linq.Queryable.dll System.Management.dll System.Memory.dll System.Net.dll System.Net.Http.dll
System.Net.Http.Json.dll System.Net.HttpListener.dll System.Net.IPNetwork.dll System.Net.Mail.dll
System.Net.NameResolution.dll System.Net.NetworkInformation.dll System.Net.Ping.dll System.Net.Primitives.dll
System.Net.Quic.dll System.Net.Requests.dll System.Net.Security.dll System.Net.ServicePoint.dll
System.Net.Sockets.dll System.Net.WebClient.dll System.Net.WebHeaderCollection.dll System.Net.WebProxy.dll
System.Net.WebSockets.Client.dll System.Net.WebSockets.dll System.Numerics.dll System.Numerics.Vectors.dll
System.ObjectModel.dll System.Printing.dll System.Private.CoreLib.dll
System.Private.DataContractSerialization.dll System.Private.Uri.dll System.Private.Windows.Core.dll
System.Private.Windows.GdiPlus.dll System.Private.Xml.dll System.Private.Xml.Linq.dll
System.Reflection.DispatchProxy.dll System.Reflection.dll System.Reflection.Emit.dll
System.Reflection.Emit.ILGeneration.dll System.Reflection.Emit.Lightweight.dll System.Reflection.Extensions.dll
System.Reflection.Metadata.dll System.Reflection.Primitives.dll System.Reflection.TypeExtensions.dll
System.Resources.Extensions.dll System.Resources.Reader.dll System.Resources.ResourceManager.dll
System.Resources.Writer.dll System.Runtime.CompilerServices.Unsafe.dll
System.Runtime.CompilerServices.VisualC.dll System.Runtime.dll System.Runtime.Extensions.dll
System.Runtime.Handles.dll System.Runtime.InteropServices.dll System.Runtime.InteropServices.JavaScript.dll
System.Runtime.InteropServices.RuntimeInformation.dll System.Runtime.Intrinsics.dll System.Runtime.Loader.dll
System.Runtime.Numerics.dll System.Runtime.Serialization.dll System.Runtime.Serialization.Formatters.dll
System.Runtime.Serialization.Json.dll System.Runtime.Serialization.Primitives.dll
System.Runtime.Serialization.Xml.dll System.Security.AccessControl.dll System.Security.Claims.dll
System.Security.Cryptography.Algorithms.dll System.Security.Cryptography.Cng.dll
System.Security.Cryptography.Csp.dll System.Security.Cryptography.dll System.Security.Cryptography.Encoding.dll
System.Security.Cryptography.OpenSsl.dll System.Security.Cryptography.Pkcs.dll
System.Security.Cryptography.Primitives.dll System.Security.Cryptography.ProtectedData.dll
System.Security.Cryptography.X509Certificates.dll System.Security.Cryptography.Xml.dll System.Security.dll
System.Security.Permissions.dll System.Security.Principal.dll System.Security.Principal.Windows.dll
System.Security.SecureString.dll System.ServiceModel.Web.dll System.ServiceProcess.dll
System.ServiceProcess.ServiceController.dll System.Text.Encoding.CodePages.dll System.Text.Encoding.dll
System.Text.Encoding.Extensions.dll System.Text.Encodings.Web.dll System.Text.Json.dll
System.Text.RegularExpressions.dll System.Threading.AccessControl.dll System.Threading.Channels.dll
System.Threading.dll System.Threading.Overlapped.dll System.Threading.Tasks.Dataflow.dll
System.Threading.Tasks.dll System.Threading.Tasks.Extensions.dll System.Threading.Tasks.Parallel.dll
System.Threading.Thread.dll System.Threading.ThreadPool.dll System.Threading.Timer.dll System.Transactions.dll
System.Transactions.Local.dll System.ValueTuple.dll System.Web.dll System.Web.HttpUtility.dll
System.Windows.Controls.Ribbon.dll System.Windows.dll System.Windows.Extensions.dll
System.Windows.Forms.Design.dll System.Windows.Forms.Design.Editors.dll System.Windows.Forms.dll
System.Windows.Forms.Primitives.dll System.Windows.Input.Manipulations.dll System.Windows.Presentation.dll
System.Xaml.dll System.Xml.dll System.Xml.Linq.dll System.Xml.ReaderWriter.dll System.Xml.Serialization.dll
System.Xml.XDocument.dll System.Xml.XmlDocument.dll System.Xml.XmlSerializer.dll System.Xml.XPath.dll
System.Xml.XPath.XDocument.dll UIAutomationClient.dll UIAutomationClientSideProviders.dll
UIAutomationProvider.dll UIAutomationTypes.dll vcruntime140_cor3.dll WindowsBase.dll WindowsFormsIntegration.dll
WinRT.Runtime.dll wpfgfx_cor3.dll YamlDotNet.dll
createdump.exe windrop-flclash-link.deps.json windrop-flclash-link.runtimeconfig.json
'@ -split '\s+'
  $resources = @'
Microsoft.VisualBasic.Forms.resources.dll PresentationCore.resources.dll PresentationFramework.resources.dll
PresentationUI.resources.dll ReachFramework.resources.dll System.Windows.Controls.Ribbon.resources.dll
System.Windows.Forms.Design.resources.dll System.Windows.Forms.Primitives.resources.dll
System.Windows.Forms.resources.dll System.Windows.Input.Manipulations.resources.dll System.Xaml.resources.dll
UIAutomationClient.resources.dll UIAutomationClientSideProviders.resources.dll UIAutomationProvider.resources.dll
UIAutomationTypes.resources.dll WindowsBase.resources.dll WindowsFormsIntegration.resources.dll
'@ -split '\s+'
  $files = @(Get-ChildItem -LiteralPath $Base.FullName -File -Force | Where-Object {
    $_.Name -in $managed -or $_.Name -match '^mscordaccore_amd64_amd64_\d+\.\d+\.\d+\.\d+\.dll$'
  })
  $dirs = @(Get-ChildItem -LiteralPath $Base.FullName -Directory -Force | Where-Object {
    $_.Name -in @('cs','de','es','fr','it','ja','ko','pl','pt-BR','ru','tr','zh-Hans','zh-Hant') -and
    -not ($_.Attributes -band [IO.FileAttributes]::ReparsePoint)
  })
  foreach ($dir in $dirs) {
    $files += @(Get-ChildItem -LiteralPath $dir.FullName -File -Force | Where-Object { $_.Name -in $resources })
  }
  $failed = $false
  foreach ($item in $files) {
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { continue }
    $relative = $item.FullName.Substring($Base.FullName.Length + 1)
    if (Test-Path -LiteralPath (Join-Path $Stage $relative)) { continue }
    try { Remove-Item -LiteralPath $item.FullName -Force -ErrorAction Stop }
    catch {
      $failed = $true
      Write-Warning "Old managed file in use; retry on next upgrade: $relative"
    }
  }
  foreach ($dir in $dirs) {
    # Non-recursive: never remove other files in a locale folder.
    try { [IO.Directory]::Delete($dir.FullName, $false) } catch {}
  }
  if (-not $failed) {
    foreach ($name in $markers) {
      $item = Get-Item -LiteralPath (Join-Path $Base.FullName $name) -Force -ErrorAction SilentlyContinue
      if ($item -and -not ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        Remove-Item -LiteralPath $item.FullName -Force -ErrorAction SilentlyContinue
      }
    }
  }
}

# Only remove legacy payload directories identified by their original markers.
# Do not follow directory junctions or delete unrelated plugin/identity folders.
function Clear-WindropLegacyPayload([string]$Root, [string]$Stage = '') {
  $base = (Get-Item -LiteralPath $Root -Force -ErrorAction Stop)
  if (($base.Attributes -band [IO.FileAttributes]::ReparsePoint) -or -not $base.Parent) { throw "Unsafe install directory" }
  Clear-NekoManagedDesktop $base $Stage
  $markers = @{ python="python.exe"; quickshare="quickshare-bridge.py"; huaweishare="huaweishare-bridge.py"; pydeps="cryptography" }
  foreach ($name in $markers.Keys) {
    $dir = Get-Item -LiteralPath (Join-Path $base.FullName $name) -Force -ErrorAction SilentlyContinue
    if (-not $dir -or -not $dir.PSIsContainer) { continue }
    if ($dir.Parent.FullName -ine $base.FullName -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Unsafe legacy directory: $name" }
    if (-not (Test-Path -LiteralPath (Join-Path $dir.FullName $markers[$name]))) { continue }
    $pending = New-Object "System.Collections.Generic.Stack[string]"
    $pending.Push($dir.FullName)
    while ($pending.Count) {
      foreach ($child in (Get-ChildItem -LiteralPath $pending.Pop() -Force -ErrorAction Stop)) {
        if ($child.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Link found under $name" }
        if ($child.PSIsContainer) { $pending.Push($child.FullName) }
      }
    }
    Remove-Item -LiteralPath $dir.FullName -Force -Recurse -ErrorAction Stop
  }
  foreach ($file in "WinDropService.exe","WinDropService.dll","WinDropService.deps.json","WinDropService.runtimeconfig.json") {
    $path = Join-Path $base.FullName $file
    if (Test-Path -LiteralPath $path -PathType Leaf) { Remove-Item -LiteralPath $path -Force -ErrorAction Stop }
  }
  # Upgrades from multi-exe Rust builds to unified windrop-engine.exe: reclaim ~25 MB.
  if (Test-Path -LiteralPath (Join-Path $base.FullName 'windrop-engine.exe') -PathType Leaf) {
    foreach ($file in 'windrop-airdrop.exe', 'windrop-localsend.exe', 'windrop-mta.exe',
                      'windrop-quickshare.exe', 'windrop-xiaomi.exe',
                      'windrop-service-rs.exe', 'windrop-cli.exe',
                      'windrop-plugin-host.dll',
                      'windrop-plugin-host.deps.json', 'windrop-plugin-host.runtimeconfig.json') {
      $path = Join-Path $base.FullName $file
      if (Test-Path -LiteralPath $path -PathType Leaf) { Remove-Item -LiteralPath $path -Force -ErrorAction Stop }
    }
  }
}

function Clear-NekoImageBackups([string]$Root) {
  Get-NekoPayloadFiles $Root | Where-Object {
    $_.Name -match '^(?:.+\.exe|windrop-shell\.dll)\.\d{14}(?:-[a-f0-9]{32})?\.old$'
  } | ForEach-Object {
    Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue
  }
}

function Move-NekoImageIfLocked([string]$Image) {
  try {
    $probe = [IO.File]::Open($Image, 'Open', 'ReadWrite', 'None')
    $probe.Dispose()
    return
  } catch {
    if (-not (Test-Path -LiteralPath $Image -PathType Leaf)) { return }
  }
  # Windows lets a loaded image be renamed. Keep it alongside the new copy
  # until the owner exits; setup cleans up the old copies without a compiler.
  $aside = "$Image.$((Get-Date).ToString('yyyyMMddHHmmss'))-$([Guid]::NewGuid().ToString('N')).old"
  try {
    Move-Item -LiteralPath $Image -Destination $aside -ErrorAction Stop
    $aside
  } catch {
    Write-Warning ("Could not move {0} aside: {1}" -f [IO.Path]::GetFileName($Image), $_.Exception.Message)
  }
}

# Some Windows PowerShell 5.1 providers reject the CodeSigningCert template
# (#666). Keep the same store, non-exportable key and SHA-256 signing policy.
function New-WindropDriverCertificate {
  $options = @{
    Subject = $CertSubject
    CertStoreLocation = 'Cert:\CurrentUser\My'
    KeyExportPolicy = 'NonExportable'
    HashAlgorithm = 'SHA256'
    NotAfter = (Get-Date).AddYears(10)
    ErrorAction = 'Stop'
  }
  try {
    New-SelfSignedCertificate @options -Type CodeSigningCert
  } catch {
    $first = $_.Exception.Message
    Write-Warning "New-SelfSignedCertificate (CodeSigningCert): $first; trying explicit code-signing EKU"
    try {
      New-SelfSignedCertificate @options -Type Custom -KeyAlgorithm RSA -KeyLength 2048 `
        -Provider 'Microsoft Enhanced RSA and AES Cryptographic Provider' -KeySpec Signature `
        -KeyUsage DigitalSignature -TextExtension '2.5.29.37={text}1.3.6.1.5.5.7.3.3'
    } catch {
      throw "New-SelfSignedCertificate failed (CodeSigningCert: $first; Custom: $($_.Exception.Message)). Previous driver trust unchanged."
    }
  }
}

# Trusts the new driver certificate on this PC. Security software can refuse the
# write even to an administrator (#787): wait, try again, then try certutil.
function Add-NekoTrustedCertificate([string]$File, [string]$Store) {
  $first = ''
  foreach ($attempt in 1..3) {
    try {
      Import-Certificate -FilePath $File -CertStoreLocation "Cert:\LocalMachine\$Store" -ErrorAction Stop | Out-Null
      return
    } catch {
      if (-not $first) { $first = $_.Exception.Message }
      Write-Warning "Import-Certificate ($Store), attempt ${attempt}: $($_.Exception.Message)"
      if ($attempt -lt 3) { Start-Sleep -Seconds 2 }
    }
  }
  $tool = Start-Process -FilePath "$env:SystemRoot\System32\certutil.exe" -ArgumentList "-f -addstore $Store `"$File`"" -WindowStyle Hidden -Wait -PassThru
  if ($tool.ExitCode -ne 0) {
    throw "Windows refused to trust the driver certificate ($Store): $first Security software may be protecting the certificate store. Pause it, then run the setup again. The previously installed driver is unchanged."
  }
}

function Invoke-WindropDriverSigning([scriptblock]$Sign) {
  $cert = New-WindropDriverCertificate
  if (-not $cert.Thumbprint) { throw 'New-SelfSignedCertificate returned no driver certificate' }
  try {
    try {
      $public = Join-Path $driver 'windrop-signing.cer'
      Export-Certificate -Cert $cert -FilePath $public | Out-Null
      foreach ($store in $TrustStores) {
        Add-NekoTrustedCertificate $public $store
      }
      & $Sign $cert
    } finally {
      Remove-Item -LiteralPath "Cert:\CurrentUser\My\$($cert.Thumbprint)" -DeleteKey
    }
  } catch {
    # A partial import or signing failure must not revoke the installed driver.
    foreach ($store in $TrustStores) {
      $path = "Cert:\LocalMachine\$store\$($cert.Thumbprint)"
      if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -ErrorAction Continue }
    }
    throw
  }
  # Retire the old public certificates only after signing and key deletion.
  foreach ($store in $TrustStores) {
    Get-ChildItem "Cert:\LocalMachine\$store" | Where-Object {
      $_.Subject -eq $CertSubject -and $_.Thumbprint -ne $cert.Thumbprint
    } | ForEach-Object { Remove-Item -LiteralPath $_.PSPath }
  }
}

function Set-WindropServiceImage([string]$Exe, [string]$ServiceArgs) {
  # A single Windows command line preserves the quotes around paths with
  # spaces through Start-Process on Windows PowerShell 5.1.
  $arguments = 'config {0} binPath= "\"{1}\"{2}"' -f $Service, $Exe, $ServiceArgs
  $config = Start-Process -FilePath "$env:SystemRoot\System32\sc.exe" -ArgumentList $arguments -WindowStyle Hidden -Wait -PassThru
  if ($config.ExitCode -ne 0) { throw "sc.exe config $Service binPath exited $($config.ExitCode)" }
}

function Get-WindropPnpUtilPath {
  if (-not [Environment]::Is64BitProcess -and (Test-Path "$env:WINDIR\sysnative\pnputil.exe")) {
    return "$env:WINDIR\sysnative\pnputil.exe"
  }
  if (Test-Path "$env:WINDIR\System32\pnputil.exe") {
    return "$env:WINDIR\System32\pnputil.exe"
  }
  return 'pnputil.exe'
}

function Invoke-WindropPnpUtil([string]$PnpUtil, [string[]]$Arguments) {
  $keep = $ErrorActionPreference
  $ErrorActionPreference = 'Continue'
  try {
    $output = @(& $PnpUtil @Arguments 2>&1 | ForEach-Object { "$_" })
    [pscustomobject]@{ Exit = $LASTEXITCODE; Output = ($output -join "`n").Trim() }
  } catch {
    [pscustomobject]@{ Exit = -1; Output = $_.Exception.Message }
  } finally {
    $ErrorActionPreference = $keep
  }
}

# Enumerate windrop's own driver packages in DriverStore. Confirmed is $true
# only when the store could be inspected completely; callers skip certificate
# cleanup whenever Confirmed is $false.
function Get-WindropDriverStoreInfs([string]$PnpUtil, [string]$InfDir = (Join-Path $env:windir 'INF')) {
  $knownInfs = @('winawdl_regproxy.inf', 'windrop_winusb.inf')
  $enum = Invoke-WindropPnpUtil $PnpUtil @('/enum-drivers', '/format', 'xml')
  if ($enum.Exit -eq 0 -and $enum.Output) {
    $store = $null
    try { $store = [xml]$enum.Output } catch { $store = $null }
    if ($store -and $null -ne $store.DocumentElement -and $store.DocumentElement.LocalName -eq 'PnpUtil') {
      $infs = @($store.SelectNodes('/PnpUtil/Driver') |
        Where-Object {
          $orig = ("$($_.OriginalName)".Trim() -split '[\\/]')[-1]
          ($orig -in $knownInfs) -and ("$($_.ProviderName)".Trim() -ieq 'winairdrop project') -and "$($_.DriverName)".Trim()
        } |
        ForEach-Object { "$($_.DriverName)".Trim() } |
        Sort-Object -Unique)
      return [pscustomobject]@{ Confirmed = $true; Infs = $infs }
    }
  }
  # Fallback for older Windows 10 builds where pnputil lacks /format xml.
  if (-not $InfDir -or -not (Test-Path -LiteralPath $InfDir -PathType Container)) {
    return [pscustomobject]@{ Confirmed = $false; Infs = @() }
  }
  try {
    $files = @(Get-ChildItem -LiteralPath $InfDir -Filter 'oem*.inf' -File -ErrorAction Stop)
  } catch {
    return [pscustomobject]@{ Confirmed = $false; Infs = @() }
  }
  $infs = @()
  $allRead = $true
  foreach ($f in $files) {
    if ($f.Attributes -band [IO.FileAttributes]::ReparsePoint) { $allRead = $false; continue }
    try {
      $t = Get-Content -LiteralPath $f.FullName -Raw -ErrorAction Stop
      if ($t -match '(?i)(?:winawdl_regproxy|windrop_winusb)' -and $t -match '(?i)winairdrop project') {
        $infs += $f.Name
      }
    } catch {
      $allRead = $false
    }
  }
  if (-not $allRead) {
    return [pscustomobject]@{ Confirmed = $false; Infs = @() }
  }
  return [pscustomobject]@{ Confirmed = $true; Infs = @($infs | Sort-Object -Unique) }
}

function Get-NekoSigningCertInfo([string]$TargetDir, [string]$Subject) {
  if (-not $TargetDir -or -not $Subject) {
    return [pscustomobject]@{ Exists = $false; Valid = $false; Thumbprint = $null; Path = $null }
  }
  $cerPath = Join-Path $TargetDir 'driver\windrop-signing.cer'
  if (-not (Test-Path -LiteralPath $cerPath -PathType Leaf)) {
    return [pscustomobject]@{ Exists = $false; Valid = $false; Thumbprint = $null; Path = $cerPath }
  }
  try {
    $item = Get-Item -LiteralPath $cerPath -Force -ErrorAction Stop
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
      Write-Warning "Refusing reparse point signing certificate: $cerPath"
      return [pscustomobject]@{ Exists = $true; Valid = $false; Thumbprint = $null; Path = $cerPath }
    }
    $x509 = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($cerPath)
    try {
      if ($x509.Subject -eq $Subject -and $x509.Thumbprint) {
        return [pscustomobject]@{ Exists = $true; Valid = $true; Thumbprint = $x509.Thumbprint; Path = $cerPath }
      }
    } finally {
      $x509.Reset()
    }
  } catch {
    Write-Warning "Could not read leftover signing certificate ${cerPath}: $($_.Exception.Message)"
  }
  return [pscustomobject]@{ Exists = $true; Valid = $false; Thumbprint = $null; Path = $cerPath }
}

function Get-NekoMachineCertificates([string]$StoreName) {
  return @(Get-ChildItem "Cert:\LocalMachine\$StoreName" -ErrorAction Stop)
}

function Remove-NekoMachineCertificate([string]$CertPath) {
  Remove-Item -LiteralPath $CertPath -ErrorAction Stop
}

function Invoke-NekoTapUninstall([string]$SourceDir) {
  & (Join-Path $SourceDir 'setup-tap.ps1') -Uninstall | Out-Host
}

# Only ARM64 hosts can confirm that x64 AirDrop driver/certificate artifacts are
# leftovers from a pre-fix install attempt. On x64 hosts that enter LAN-only
# mode because a supported Wi-Fi card is temporarily absent, skip cleanup so
# active drivers, certificates and TAP state stay intact.
# Never pass /uninstall or /force to pnputil: if any driver package cannot be
# deleted cleanly, or the driver store cannot be confirmed, keep the signing
# certificate.
function Clear-NekoArm64LeftoverDriver(
  [bool]$Arm64,
  [string]$TargetDir,
  [string]$Subject = 'CN=windrop driver (signed on this PC)',
  [string[]]$Stores = @('Root', 'TrustedPublisher')
) {
  $messages = @()
  $removedInfs = @()
  $failedInfs = @()
  $removedCerts = @()
  if (-not $Arm64) {
    return [pscustomobject]@{
      Skipped = $true; Reason = 'not-arm64'
      RemovedInfs = @(); FailedInfs = @()
      RemovedCerts = @(); CertsSkipped = $true; Messages = @()
    }
  }
  $pnputil = Get-WindropPnpUtilPath
  $enum = Get-WindropDriverStoreInfs $pnputil
  if (-not $enum -or -not $enum.Confirmed) {
    Write-Warning 'Could not confirm DriverStore state; skipping leftover AirDrop driver and certificate cleanup.'
    return [pscustomobject]@{
      Skipped = $true; Reason = 'driver-store-unconfirmed'
      RemovedInfs = @(); FailedInfs = @()
      RemovedCerts = @(); CertsSkipped = $true; Messages = @()
    }
  }
  foreach ($oldInf in @($enum.Infs)) {
    # Omit /uninstall and /force to match the upgrade path and never forcibly
    # detach a driver that is still bound to a device.
    $del = Invoke-WindropPnpUtil $pnputil @('/delete-driver', $oldInf)
    if ($del.Exit -eq 0) {
      $removedInfs += $oldInf
      $messages += "    removed leftover AirDrop driver package $oldInf"
    } else {
      $failedInfs += $oldInf
      Write-Warning "pnputil /delete-driver $oldInf exited $($del.Exit); keeping driver signing certificate"
    }
  }
  if ($failedInfs.Count -gt 0) {
    return [pscustomobject]@{
      Skipped = $false; Reason = 'driver-remove-failed'
      RemovedInfs = $removedInfs; FailedInfs = $failedInfs
      RemovedCerts = @(); CertsSkipped = $true; Messages = $messages
    }
  }
  $cerInfo = Get-NekoSigningCertInfo $TargetDir $Subject
  if ($cerInfo.Exists -and -not $cerInfo.Valid) {
    Write-Warning 'Could not verify leftover signing certificate thumbprint; keeping driver signing certificate.'
    return [pscustomobject]@{
      Skipped = $false; Reason = 'cert-unconfirmed'
      RemovedInfs = $removedInfs; FailedInfs = @()
      RemovedCerts = @(); CertsSkipped = $true; Messages = $messages
    }
  }
  $cerThumbprint = if ($cerInfo.Valid) { $cerInfo.Thumbprint } else { $null }
  if (-not $cerThumbprint) {
    # Removing a driver package does not tell which certificate signed it, and
    # the subject is the same on every install: without a thumbprint keep them all.
    $removedAny = $removedInfs.Count -gt 0
    return [pscustomobject]@{
      Skipped = -not $removedAny
      Reason = if ($removedAny) { 'cert-unknown' } else { 'no-confirmed-leftover' }
      RemovedInfs = $removedInfs; FailedInfs = @()
      RemovedCerts = @(); CertsSkipped = $true; Messages = $messages
    }
  }
  $certErrors = $false
  foreach ($storeName in $Stores) {
    try {
      $certs = @(Get-NekoMachineCertificates $storeName | Where-Object {
        $_.Subject -eq $Subject -and $_.Thumbprint -eq $cerThumbprint
      })
      foreach ($c in $certs) {
        Remove-NekoMachineCertificate $c.PSPath
        $removedCerts += "$storeName\$($c.Thumbprint)"
        $messages += "    removed leftover driver certificate from LocalMachine\$storeName ($($c.Thumbprint))"
      }
    } catch {
      $certErrors = $true
      Write-Warning "Could not clean up leftover driver certificate in LocalMachine\${storeName}: $($_.Exception.Message)"
    }
  }
  if (-not $certErrors -and $cerInfo.Valid -and $cerInfo.Path) {
    Remove-Item -LiteralPath $cerInfo.Path -Force -ErrorAction SilentlyContinue
  }
  return [pscustomobject]@{
    Skipped = $false; Reason = if ($certErrors) { 'cert-remove-failed' } else { 'cleaned' }
    RemovedInfs = $removedInfs; FailedInfs = @()
    RemovedCerts = $removedCerts; CertsSkipped = $false; Messages = $messages
  }
}

function Clear-NekoArm64LeftoverTap([bool]$Arm64, [string]$SourceDir, [string]$TapMarkerPath) {
  if (-not $Arm64) {
    return [pscustomobject]@{ Skipped = $true; Removed = $false; Reason = 'not-arm64'; Messages = @() }
  }
  if (-not $TapMarkerPath -or -not (Test-Path -LiteralPath $TapMarkerPath -PathType Leaf)) {
    return [pscustomobject]@{ Skipped = $true; Removed = $false; Reason = 'no-marker'; Messages = @() }
  }
  try {
    $item = Get-Item -LiteralPath $TapMarkerPath -Force -ErrorAction Stop
    if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
      Write-Warning "Refusing reparse point TAP marker: $TapMarkerPath"
      return [pscustomobject]@{ Skipped = $true; Removed = $false; Reason = 'reparse-marker'; Messages = @() }
    }
    $raw = ([string](Get-Content -LiteralPath $TapMarkerPath -Raw -ErrorAction Stop)).Trim()
    $parsed = [guid]::Empty
    if (-not [guid]::TryParse($raw, [ref]$parsed)) {
      Write-Warning 'TAP marker does not contain a valid adapter GUID; skipping TAP removal.'
      return [pscustomobject]@{ Skipped = $true; Removed = $false; Reason = 'invalid-marker'; Messages = @() }
    }
  } catch {
    Write-Warning "Could not read TAP marker ${TapMarkerPath}: $($_.Exception.Message)"
    return [pscustomobject]@{ Skipped = $true; Removed = $false; Reason = 'unreadable-marker'; Messages = @() }
  }
  try {
    Invoke-NekoTapUninstall $SourceDir
    Remove-Item -LiteralPath $TapMarkerPath -Force -ErrorAction SilentlyContinue
    return [pscustomobject]@{ Skipped = $false; Removed = $true; Reason = 'cleaned'; Messages = @() }
  } catch {
    Write-Warning "Could not remove previously created windrop TAP adapter: $($_.Exception.Message)"
    return [pscustomobject]@{ Skipped = $false; Removed = $false; Reason = 'uninstall-failed'; Messages = @() }
  }
}

# The elevated installer may inherit a PATH without System32 (#935).
function Invoke-NekoIcacls {
  $tool = Join-Path ([Environment]::SystemDirectory) 'icacls.exe'
  & $tool @args | Out-Null
  if ($LASTEXITCODE -ne 0) { throw "icacls.exe failed (exit $LASTEXITCODE)" }
}

if ($SelfTest) {
  $fail = @()
  # Read this file's ACL without changing any permissions.
  $savedPath = $env:PATH
  try {
    $env:PATH = ''
    Invoke-NekoIcacls $PSCommandPath
  } finally {
    $env:PATH = $savedPath
  }
  # Shadow PKI and store operations only in this scope. No real keys or trust.
  & {
    $Service = 'WinDropService'
    function Start-Sleep { }
    function Start-Process($ArgumentList) {
      if ($ArgumentList -clike '-f -addstore TrustedPublisher "*windrop-signing.cer"') {
        $ops.Add('certutil')
        return [pscustomobject]@{ ExitCode = [int]($scenario -ne 'certutil') }
      }
      if ($ArgumentList -cne 'config WinDropService binPath= "\"C:\Program Files\windrop\windrop-engine.exe\" service"') {
        throw "Incorrect service command: $ArgumentList"
      }
      [pscustomobject]@{ ExitCode = 0 }
    }
    Set-WindropServiceImage 'C:\Program Files\windrop\windrop-engine.exe' ' service'
    $CertSubject = 'CN=fixture'
    $TrustStores = 'Root', 'TrustedPublisher'
    $driver = $PSScriptRoot
    $ops = New-Object 'System.Collections.Generic.List[string]'
    function New-SelfSignedCertificate($Type, $HashAlgorithm, $KeyExportPolicy, $TextExtension, $CertStoreLocation) {
      $ops.Add($Type)
      if ($Type -eq 'CodeSigningCert') { throw 'template rejected' }
      if ($scenario -eq 'create') { throw 'provider rejected' }
      if ($Type -ne 'Custom' -or $HashAlgorithm -ne 'SHA256' -or $KeyExportPolicy -ne 'NonExportable' -or
          $CertStoreLocation -ne 'Cert:\CurrentUser\My' -or $TextExtension -ne '2.5.29.37={text}1.3.6.1.5.5.7.3.3') {
        throw 'wrong fallback certificate options'
      }
      [pscustomobject]@{ Thumbprint = 'new' }
    }
    function Export-Certificate { }
    function Import-Certificate($CertStoreLocation) {
      if ($CertStoreLocation -notlike '*TrustedPublisher') { return }
      if ($scenario -in 'import','certutil') { throw 'import rejected' }
      if ($scenario -eq 'retry' -and -not $ops.Contains('retry')) { $ops.Add('retry'); throw 'import rejected' }
    }
    function Get-ChildItem($store) {
      foreach ($id in 'old','new') {
        [pscustomobject]@{ Subject = $CertSubject; Thumbprint = $id; PSPath = "$store\$id" }
      }
    }
    function Test-Path($LiteralPath) { $scenario -ne 'import' -or $LiteralPath -notlike '*TrustedPublisher*' }
    function Remove-Item($LiteralPath, [switch]$DeleteKey) {
      if ($DeleteKey) { $ops.Add('key') } else { $ops.Add($LiteralPath.Split('\')[-1]) }
    }
    foreach ($scenario in 'create','import','sign','success','retry','certutil') {
      $ops.Clear()
      $failure = ''
      try {
        Invoke-WindropDriverSigning {
          $ops.Add('sign')
          if ($scenario -eq 'sign') { throw 'signing rejected' }
        }
      } catch { $failure = $_.Exception.Message }
      $want = @{
        create = 'CodeSigningCert,Custom'
        import = 'CodeSigningCert,Custom,certutil,key,new'
        retry = 'CodeSigningCert,Custom,retry,sign,key,old,old'
        certutil = 'CodeSigningCert,Custom,certutil,sign,key,old,old'
        sign = 'CodeSigningCert,Custom,sign,key,new,new'
        success = 'CodeSigningCert,Custom,sign,key,old,old'
      }
      if (($ops -join ',') -ne $want[$scenario] -or ($scenario -in 'success','retry','certutil') -ne ($failure -eq '')) {
        throw "Driver signing fixture $scenario failed: $ops / $failure"
      }
    }
  }
  function Dev([string]$id, [string]$name = '', [string]$class = 'Net') {
    [pscustomobject]@{ InstanceId = $id; FriendlyName = $name; Name = $name; Class = $class }
  }
  function Nic([string]$pnpId, $medium, [string]$mediaType = '') {
    [pscustomobject]@{ PnPDeviceID = $pnpId; NdisPhysicalMedium = $medium; PhysicalMediaType = $mediaType }
  }
  function Ascii([string]$s) { return ("$s" -cmatch '^[\x09\x0A\x0D\x20-\x7E]*$') }

  # Exact supported IDs with a 4-hex boundary.
  if ($SupportedCardPattern -ne '^(?:PCI\\(?:VEN_8086&DEV_(43F0|A0F0|02F0|06F0|34F0|3DF0|4DF0|2723|2725|7A70|7AF0|51F0|51F1|54F0|7F70|7740|A840|7E40|E440)|VEN_8086&DEV_272B|VEN_8086&DEV_A370|VEN_8086&DEV_2526|VEN_8086&DEV_24FD|VEN_10EC&DEV_(C852|C822|C821|B852|B85B|8922|892B)|VEN_14C3&DEV_(7902|7920|7961|0608|7922|0616|7925|0717|7927|6639|0738)|VEN_0B48&DEV_7922|VEN_17CB&DEV_1107&SUBSYS_(?:E0F7105B|80001EAC|E0E617AA))|USB\\(?:VID_0DB0&PID_991D|VID_2357&PID_0150|VID_0BDA&PID_C820|VID_0BDA&PID_C811|VID_0BDA&PID_B851|VID_A69C&PID_88DE))(?=&|\\|$)') {
    $fail += "supported-card pattern changed: $SupportedCardPattern"
  }
  foreach ($mtkDev in '7902', '7920', '7961', '0608', '7922', '0616') {
    if ("PCI\VEN_14C3&DEV_$mtkDev&SUBSYS_60401A3B&REV_00\4&1" -notmatch $SupportedCardPattern) { $fail += "14C3:$mtkDev not accepted" }
    if ("PCI\VEN_14C3&DEV_$($mtkDev)1&SUBSYS_60401A3B" -match $SupportedCardPattern) { $fail += "5-digit DEV_$($mtkDev)1 matched as MediaTek" }
    if ((Classify-WifiCard "PCI\VEN_14C3&DEV_$mtkDev&SUBSYS_60401A3B").Kind -ne 'supported-mtk') { $fail += "14C3:$mtkDev not classified as supported-mtk" }
  }
  if ('PCI\VEN_14C3&DEV_7925&SUBSYS_60001A3B&REV_00\4&1' -notmatch $SupportedCardPattern) { $fail += '14C3:7925 not accepted as supported' }
  if ('PCI\VEN_14C3&DEV_79251&SUBSYS_60001A3B' -match $SupportedCardPattern) { $fail += '5-digit DEV_79251 matched as MediaTek' }
  if ((Classify-WifiCard 'PCI\VEN_14C3&DEV_7925&SUBSYS_60001A3B').Kind -ne 'supported-mt7925') { $fail += '14C3:7925 not classified as supported-mt7925' }
  # AMD RZ717 is the MT7925 under AMD's ID (#195).
  if ('PCI\VEN_14C3&DEV_0717&SUBSYS_071714C3&REV_00\4&1' -notmatch $SupportedCardPattern) { $fail += '14C3:0717 (RZ717) not accepted as supported' }
  if ((Classify-WifiCard 'PCI\VEN_14C3&DEV_0717&SUBSYS_071714C3').Kind -ne 'supported-mt7925') { $fail += '14C3:0717 not classified as supported-mt7925' }
  # MT7927 (experimental, on demand) under its three IDs.
  foreach ($mt7927Dev in '7927', '6639', '0738') {
    if ("PCI\VEN_14C3&DEV_$mt7927Dev&SUBSYS_E0FE105B&REV_00\6&1" -notmatch $SupportedCardPattern) { $fail += "14C3:$mt7927Dev not accepted" }
    if ("PCI\VEN_14C3&DEV_$($mt7927Dev)1&SUBSYS_E0FE105B" -match $SupportedCardPattern) { $fail += "5-digit DEV_$($mt7927Dev)1 matched as MediaTek" }
    if ((Classify-WifiCard "PCI\VEN_14C3&DEV_$mt7927Dev&SUBSYS_E0FE105B").Kind -ne 'supported-mt7927') { $fail += "14C3:$mt7927Dev not classified as supported-mt7927" }
  }
  foreach ($d in $SupportedIntelIds) {
    if ("PCI\VEN_8086&DEV_$d&SUBSYS_00748086&REV_00\3&11583659&0&A3" -notmatch $SupportedCardPattern) { $fail += "8086:$d not accepted" }
    if ("PCI\VEN_8086&DEV_$d" -notmatch $SupportedCardPattern) { $fail += "8086:$d bare ID not accepted" }
    if ("PCI\VEN_8086&DEV_$d\3&1" -notmatch $SupportedCardPattern) { $fail += "8086:$d backslash ID not accepted" }
    if ("pci\ven_8086&dev_$($d.ToLower())&subsys_00748086" -notmatch $SupportedCardPattern) { $fail += "8086:$d not accepted in lower case" }
    $kind = if ($d -eq 'A840') { 'intel-be-exp' } else { 'supported' }
    $sub = if ($d -eq 'E440') { '00948086' } else { '00748086' }
    if ((Classify-WifiCard "PCI\VEN_8086&DEV_$d&SUBSYS_$sub").Kind -ne $kind) { $fail += "8086:$d not classified as $kind" }
  }
  # Built-in Realtek RTL8852CE (10EC:C852), RTL8852BE (10EC:B852/B85B), and RTL8922AE (10EC:8922): accepted in all forms.
  foreach ($okRtl in 'PCI\VEN_10EC&DEV_C852&SUBSYS_C85210EC&REV_00\4&1&0&00E8', 'PCI\VEN_10EC&DEV_C852', 'PCI\VEN_10EC&DEV_C852\4&1', 'pci\ven_10ec&dev_c852&subsys_c85210ec') {
    if ($okRtl -notmatch $SupportedCardPattern) { $fail += "$okRtl not accepted" }
    $rc = Classify-WifiCard $okRtl
    if ($rc.Kind -ne 'supported-rtl' -or $rc.Chip -ne 'Realtek RTL8852CE') { $fail += "$okRtl classified as $($rc.Kind) / $($rc.Chip)" }
  }
  foreach ($okRtlBe in 'PCI\VEN_10EC&DEV_B852&SUBSYS_54711A3B&REV_00\4&1', 'PCI\VEN_10EC&DEV_B852', 'pci\ven_10ec&dev_b85b&subsys_88e3103c\4&1') {
    if ($okRtlBe -notmatch $SupportedCardPattern) { $fail += "$okRtlBe not accepted" }
    $rc = Classify-WifiCard $okRtlBe
    if ($rc.Kind -ne 'supported-rtl' -or $rc.Chip -ne 'Realtek RTL8852BE') { $fail += "$okRtlBe classified as $($rc.Kind) / $($rc.Chip)" }
  }
  # RTL8822CE (10EC:C822, #437): with and without SUBSYS, in either case.
  foreach ($okRtl8822 in 'PCI\VEN_10EC&DEV_C822&SUBSYS_37501A3B&REV_00\6&4FEFEC1&0&0030020B', 'PCI\VEN_10EC&DEV_C822', 'pci\ven_10ec&dev_c822&subsys_37501a3b') {
    if ($okRtl8822 -notmatch $SupportedCardPattern) { $fail += "$okRtl8822 not accepted" }
    $rc = Classify-WifiCard $okRtl8822
    if ($rc.Kind -ne 'supported-rtl' -or $rc.Chip -ne 'Realtek RTL8822CE (experimental)') { $fail += "$okRtl8822 classified as $($rc.Kind) / $($rc.Chip)" }
  }
  # RTL8821CE (10EC:C821): Jaguar2/8821C on the same 88xx Windows plane. With
  # and without SUBSYS, in either case, and a 5-digit ID must not match.
  foreach ($okRtl8821 in 'PCI\VEN_10EC&DEV_C821&SUBSYS_C02417AA&REV_00\00E04CFFFEC8210100', 'PCI\VEN_10EC&DEV_C821', 'pci\ven_10ec&dev_c821&subsys_c02417aa') {
    if ($okRtl8821 -notmatch $SupportedCardPattern) { $fail += "$okRtl8821 not accepted" }
    $rc = Classify-WifiCard $okRtl8821
    if ($rc.Kind -ne 'supported-rtl' -or $rc.Chip -ne 'Realtek RTL8821CE (experimental)') { $fail += "$okRtl8821 classified as $($rc.Kind) / $($rc.Chip)" }
  }
  if ('PCI\VEN_10EC&DEV_C8210&SUBSYS_C02417AA' -match $SupportedCardPattern) { $fail += '5-digit DEV_C8210 matched as RTL8821CE' }
  foreach ($okRtw89 in 'PCI\VEN_10EC&DEV_8922&SUBSYS_892210EC&REV_01\4&1', 'PCI\VEN_10EC&DEV_8922', 'PCI\VEN_10EC&DEV_8922\4&1', 'pci\ven_10ec&dev_8922&subsys_892210ec') {
    if ($okRtw89 -notmatch $SupportedCardPattern) { $fail += "$okRtw89 not accepted" }
    $rc = Classify-WifiCard $okRtw89
    if ($rc.Kind -ne 'supported-rtw89' -or $rc.Chip -ne 'Realtek RTL8922AE') { $fail += "$okRtw89 classified as $($rc.Kind) / $($rc.Chip)" }
  }
  foreach ($id in 'USB\VID_0DB0&PID_991D&REV_0000', 'usb\vid_0db0&pid_991d\1') {
    if (-not (Test-SupportedWifiCard (Dev $id 'MSI AXE5400')) -or
        (Classify-WifiCard $id).Kind -ne 'supported-rtl-usb') { $fail += "MSI AXE5400 missing: $id" }
  }
  foreach ($id in 'USB\VID_0DB0&PID_991D0', 'USB\VID_0DB0&PID_991E', 'PCI\VEN_0DB0&DEV_991D') {
    if (Test-SupportedWifiCard (Dev $id 'MSI AXE5400')) { $fail += "MSI near miss selected: $id" }
  }
  # The TP-Link RTL8832CU USB adapter (2357:0150): accepted in all forms, with a
  # 4-hex boundary; every other USB adapter stays unsupported.
  foreach ($okUsb in 'USB\VID_2357&PID_0150\00E04C000001', 'USB\VID_2357&PID_0150', 'USB\VID_2357&PID_0150\4&1', 'usb\vid_2357&pid_0150&rev_0100') {
    if ($okUsb -notmatch $SupportedCardPattern) { $fail += "$okUsb not accepted" }
    $uc = Classify-WifiCard $okUsb
    if ($uc.Kind -ne 'supported-rtl-usb' -or $uc.Chip -ne 'TP-Link RTL8832CU (USB)') { $fail += "$okUsb classified as $($uc.Kind) / $($uc.Chip)" }
  }
  foreach ($noUsb in 'USB\VID_2357&PID_01500\1', 'USB\VID_2357&PID_0151\1', 'USB\VID_0BDA&PID_8812\1') {
    if ($noUsb -match $SupportedCardPattern) { $fail += "$noUsb accepted as supported" }
  }
  if ((Classify-WifiCard 'USB\VID_2357&PID_01500\1').Kind -eq 'supported-rtl-usb') { $fail += '5-digit PID_01500 matched as RTL8832CU' }
  if ((Classify-WifiCard 'USB\VID_0BDA&PID_8812\1').Kind -ne 'usb') { $fail += 'an unsupported USB adapter is not classified usb' }
  if (-not (Test-KnownWifiId 'USB\VID_2357&PID_0150')) { $fail += '2357:0150 not found as Wi-Fi by its ID' }
  if (Test-KnownWifiId 'USB\VID_0BDA&PID_8812') { $fail += 'an unsupported USB adapter listed as known Wi-Fi' }
  $usbDev = Dev 'USB\VID_2357&PID_0150\00E04C000001' 'TP-Link RTL8832CU Wireless LAN 802.11ac USB NIC'
  if (-not (Test-SupportedWifiCard $usbDev)) { $fail += '2357:0150 USB not accepted as a supported card' }
  # The Realtek RTL8821CU USB adapter (0BDA:C820, MI_02 WLAN function): accepted in
  # all forms, with a 4-hex boundary.
  foreach ($ok8821 in 'USB\VID_0BDA&PID_C820&MI_02\7&1D92DF5B&0&0002', 'USB\VID_0BDA&PID_C820\123456', 'USB\VID_0BDA&PID_C820', 'usb\vid_0bda&pid_c820&mi_02') {
    if ($ok8821 -notmatch $SupportedCardPattern) { $fail += "$ok8821 not accepted" }
    $rc8821 = Classify-WifiCard $ok8821
    if ($rc8821.Kind -ne 'supported-rtl-usb' -or $rc8821.Chip -ne 'Realtek RTL8821CU (USB, experimental)') { $fail += "$ok8821 classified as $($rc8821.Kind) / $($rc8821.Chip)" }
  }
  if ((Classify-WifiCard 'USB\VID_0BDA&PID_C8200\1').Kind -eq 'supported-rtl-usb') { $fail += '5-digit PID C8200 matched as RTL8821CU' }
  if ((Classify-WifiCard 'USB\VID_0BDA&PID_C821\1').Kind -eq 'supported-rtl-usb') { $fail += 'PID C821 matched as RTL8821CU' }
  if (-not (Test-KnownWifiId 'USB\VID_0BDA&PID_C820&MI_02')) { $fail += '0BDA:C820 not found as Wi-Fi by its ID' }
  $usb8821Dev = Dev 'USB\VID_0BDA&PID_C820&MI_02\7&1D92DF5B&0&0002' 'Realtek RTL8821CU Wireless LAN 802.11ac USB NIC'
  if (-not (Test-SupportedWifiCard $usb8821Dev)) { $fail += '0BDA:C820 USB not accepted as a supported card' }
  # MI_00 is the RTL8821CU Bluetooth function, not its WLAN function.
  $usb8821Bt = Dev 'USB\VID_0BDA&PID_C820&MI_00\7&1D92DF5B&0&0000' 'Realtek Bluetooth Adapter' 'Bluetooth'
  if ((Classify-WifiCard $usb8821Bt.InstanceId $usb8821Bt.FriendlyName).Kind -like 'supported*') { $fail += '0BDA:C820 Bluetooth MI_00 classified as Wi-Fi' }
  if (Test-SupportedWifiCard $usb8821Bt) { $fail += '0BDA:C820 Bluetooth MI_00 accepted as a Wi-Fi card' }
  # The Realtek RTL8811CU (0BDA:C811): same 8821C radio, a single-function USB device.
  foreach ($ok8811 in 'USB\VID_0BDA&PID_C811\123456', 'USB\VID_0BDA&PID_C811', 'usb\vid_0bda&pid_c811&rev_0200') {
    if ($ok8811 -notmatch $SupportedCardPattern) { $fail += "$ok8811 not accepted" }
    $rc8811 = Classify-WifiCard $ok8811
    if ($rc8811.Kind -ne 'supported-rtl-usb' -or $rc8811.Chip -ne 'Realtek RTL8811CU (USB, experimental)') { $fail += "$ok8811 classified as $($rc8811.Kind) / $($rc8811.Chip)" }
  }
  if ((Classify-WifiCard 'USB\VID_0BDA&PID_C8110\1').Kind -eq 'supported-rtl-usb') { $fail += '5-digit PID C8110 matched as RTL8811CU' }
  if (-not (Test-KnownWifiId 'USB\VID_0BDA&PID_C811')) { $fail += '0BDA:C811 not found as Wi-Fi by its ID' }
  # UGREEN AIC8800DC (A69C:88DE): strictly matched; other A69C IDs and 5-digit PIDs stay unsupported.
  foreach ($okAic in 'USB\VID_A69C&PID_88DE\00000001', 'USB\VID_A69C&PID_88DE', 'usb\vid_a69c&pid_88de&rev_0100') {
    if ($okAic -notmatch $SupportedCardPattern) { $fail += "$okAic not accepted" }
    $ac = Classify-WifiCard $okAic
    if ($ac.Kind -ne 'supported-aic-usb' -or $ac.Chip -ne 'UGREEN AIC8800DC (USB, experimental)') { $fail += "$okAic classified as $($ac.Kind) / $($ac.Chip)" }
  }
  foreach ($noAic in 'USB\VID_A69C&PID_88DE0\1', 'USB\VID_A69C&PID_8D81&MI_02\1') {
    if ($noAic -match $SupportedCardPattern) { $fail += "$noAic accepted as supported" }
    if ((Classify-WifiCard $noAic).Kind -eq 'supported-aic-usb') { $fail += "$noAic classified as AIC8800DC" }
  }
  if (-not (Test-KnownWifiId 'USB\VID_A69C&PID_88DE')) { $fail += 'A69C:88DE not found as Wi-Fi by its ID' }
  foreach ($no in 'PCI\VEN_8086&DEV_43F01&SUBSYS_00748086', 'PCI\VEN_8086&DEV_272B1&SUBSYS_00F48086', 'PCI\VEN_10EC&DEV_C8520&SUBSYS_C85210EC', 'PCI\VEN_10EC&DEV_B8520&SUBSYS_B85217AA', 'PCI\VEN_10EC&DEV_89220&SUBSYS_892210EC', 'PCI\VEN_10EC&DEV_8852&SUBSYS_885217AA', 'PCI\VEN_10EC&DEV_8168&SUBSYS_86771043', 'PCI\VEN_8086&DEV_15F3&SUBSYS_00008086') {
    if ($no -match $SupportedCardPattern) { $fail += "$no accepted as supported" }
  }
  if ((Classify-WifiCard 'PCI\VEN_8086&DEV_43F01&SUBSYS_00748086').Kind -eq 'supported' -or (Test-KnownWifiId 'PCI\VEN_8086&DEV_43F01&SUBSYS_00748086')) {
    $fail += '5-digit device ID DEV_43F01 matched as known/supported'
  }
  if ((Classify-WifiCard 'PCI\VEN_10EC&DEV_C8520&SUBSYS_C85210EC').Kind -eq 'supported-rtl' -or (Test-KnownWifiId 'PCI\VEN_10EC&DEV_C8520&SUBSYS_C85210EC')) {
    $fail += '5-digit device ID DEV_C8520 matched as RTL8852CE'
  }
  if ((Classify-WifiCard 'PCI\VEN_10EC&DEV_89220&SUBSYS_892210EC').Kind -eq 'supported-rtw89' -or (Test-KnownWifiId 'PCI\VEN_10EC&DEV_89220&SUBSYS_892210EC')) {
    $fail += '5-digit device ID DEV_89220 matched as RTL8922AE'
  }
  foreach ($okIwm in 'PCI\VEN_8086&DEV_A370&SUBSYS_00348086&REV_10\3&11583659&0&A3', 'pci\ven_8086&dev_a370', 'PCI\VEN_8086&DEV_A370') {
    if ($okIwm -notmatch $SupportedCardPattern) { $fail += "$okIwm not accepted" }
    $ic = Classify-WifiCard $okIwm
    if ($ic.Kind -ne 'supported-iwm' -or $ic.Chip -ne 'Intel Wireless-AC 9560 (9000, experimental)') { $fail += "$okIwm classified as $($ic.Kind) / $($ic.Chip)" }
  }
  $ic = Classify-WifiCard 'PCI\VEN_8086&DEV_2526&SUBSYS_40108086&REV_29\4&1'
  if ('PCI\VEN_8086&DEV_2526&SUBSYS_40108086' -notmatch $SupportedCardPattern -or $ic.Kind -ne 'supported-iwm') { $fail += "8086:2526 classified as $($ic.Kind) / $($ic.Chip)" }
  $ic = Classify-WifiCard 'PCI\VEN_8086&DEV_24FD&SUBSYS_10108086&REV_78\4&1'
  if ('PCI\VEN_8086&DEV_24FD&SUBSYS_10108086' -notmatch $SupportedCardPattern -or
      $ic.Kind -ne 'supported-iwm' -or $ic.Chip -ne 'Intel Wireless-AC 8265 (8000, experimental)') {
    $fail += "8086:24FD classified as $($ic.Kind) / $($ic.Chip)"
  }
  if ('PCI\VEN_8086&DEV_A3700&SUBSYS_00348086' -match $SupportedCardPattern -or (Classify-WifiCard 'PCI\VEN_8086&DEV_A3700&SUBSYS_00348086').Kind -eq 'supported-iwm') {
    $fail += '5-digit device ID DEV_A3700 matched as Intel 9560 (iwm)'
  }

  # A laptop with an unsupported Realtek RTL8852AE that has no driver yet (so no
  # adapter and no class), its Realtek Ethernet chip, a Wi-Fi Direct virtual adapter and TAP.
  $rtlPnp = @(
    (Dev 'PCI\VEN_10EC&DEV_8852&SUBSYS_885217AA&REV_00\4&1&0&00E8' '' ''),
    (Dev 'PCI\VEN_10EC&DEV_8168&SUBSYS_86771043&REV_15\4&2&0&00E5' 'Realtek PCIe GbE Family Controller'),
    (Dev 'SWD\MSRRAS\MS_NDISWANIP' 'WAN Miniport (IP)'),
    (Dev 'ROOT\NET\0000' 'Microsoft Wi-Fi Direct Virtual Adapter'),
    (Dev 'ROOT\NET\0001' 'TAP-Windows Adapter V9')
  )
  $rtlNics = @((Nic 'PCI\VEN_10EC&DEV_8168&SUBSYS_86771043&REV_15\4&2&0&00E5' 14 '802.3'), (Nic 'ROOT\NET\0000' 9 'Native 802.11'))
  $sel = @(Select-WirelessDevices $rtlPnp $rtlNics)
  if ($sel.Count -ne 1 -or $sel[0].InstanceId -notmatch 'DEV_8852') { $fail += "RTL8852AE laptop: selected $(@($sel | ForEach-Object { $_.InstanceId }) -join ', ')" }
  $msg = Format-UnsupportedCardMessage $sel
  foreach ($want in $NoSupportedCard, '10EC:8852', 'PCI\VEN_10EC&DEV_8852', 'Realtek RTL8852AE', 'not supported: Realtek', 'RTL8852CE (10EC:C852)', 'report.ps1', $IssuesUrl) {
    if (-not $msg.Contains($want)) { $fail += "RTL8852AE message lacks '$want'" }
  }
  if ($msg.Contains('8168') -or $msg.Contains('SUBSYS') -or $msg.Contains('4&1&0')) { $fail += 'RTL8852AE message shows the Ethernet chip or the instance path' }

  # The MT7927 from #180 has PCI ID 6639, even when the vendor driver is absent.
  $mt7927 = Dev 'PCI\VEN_14C3&DEV_6639&SUBSYS_59201A3B&REV_00\4&1' '' ''
  if (-not (Test-KnownWifiId $mt7927.InstanceId) -or -not (Test-SupportedWifiCard $mt7927)) { $fail += '14C3:6639 should be recognized as a supported Wi-Fi card' }
  # The second network adapter in #195 is a cellular modem. Its medium
  # identifies it even if a vendor adds "Wireless" to the adapter name.
  $wwan = Dev 'PCI\VEN_14C3&DEV_4D75&SUBSYS_35001CF8&REV_01\4&1'
  $legacyWlan = Dev 'PCI\VEN_1234&DEV_1234\4&2' 'Network controller'
  $cellNics = @((Nic $wwan.InstanceId 8 'Wireless WAN'), (Nic $legacyWlan.InstanceId 1))
  foreach ($name in 'Intel(R) 5G Solution 5000', 'Wireless broadband modem') {
    $wwan.FriendlyName = $name
    $sel = @(Select-WirelessDevices @($wwan, $legacyWlan) $cellNics)
    if ($sel.Count -ne 1 -or $sel[0] -ne $legacyWlan) { $fail += "expected the wireless LAN adapter only, excluding $name" }
  }

  # MediaTek MT7663 found by its medium, a USB stick (serial = MAC address) found
  # by name, Intel Meteor Lake and BE200, an Intel ID nobody knows, Qualcomm,
  # Broadcom and an unknown vendor's wireless adapter: PCIe first, at most 5.
  $manyPnp = @(
    (Dev 'USB\VID_0BDA&PID_8812\00E04C000001' 'Realtek 8812AU Wireless LAN 802.11ac USB NIC'),
    (Dev 'PCI\VEN_14C3&DEV_7663&SUBSYS_E0CD1A3B&REV_00\4&1' 'MediaTek Wi-Fi MT7663 PCIe Adapter'),
    (Dev 'PCI\VEN_8086&DEV_2729&SUBSYS_00908086&REV_20\3&1' 'Intel(R) Wi-Fi 6E AX211 160MHz'),
    (Dev 'PCI\VEN_8086&DEV_272B&SUBSYS_00F48086&REV_1A\4&1' 'Intel(R) Wi-Fi 7 BE200 320MHz'),
    (Dev 'PCI\VEN_8086&DEV_1234&SUBSYS_00008086\4&1' 'Intel(R) Wireless Something'),
    (Dev 'PCI\VEN_17CB&DEV_1103&SUBSYS_010817CB\4&1' 'Qualcomm FastConnect 6900 Wi-Fi 6E Dual Band Simultaneous (DBS) WiFi Network Adapter'),
    (Dev 'PCI\VEN_14E4&DEV_43A0&SUBSYS_0000106B\4&1' 'Broadcom 802.11ac Network Adapter')
  )
  $manyNics = @((Nic 'PCI\VEN_14C3&DEV_7663&SUBSYS_E0CD1A3B&REV_00\4&1' 9))
  $sel = @(Select-WirelessDevices $manyPnp $manyNics)
  if ($sel.Count -ne 5) { $fail += "expected 5 wireless devices, got $($sel.Count)" }
  if (@($sel | Where-Object { $_.InstanceId -match '^USB\\' }).Count) { $fail += 'a USB adapter came before 5 PCIe cards' }
  $all = @(Select-WirelessDevices ($manyPnp | Select-Object -First 3) @())
  if ($all.Count -ne 3 -or $all[-1].InstanceId -notmatch '^USB\\') { $fail += 'the USB adapter is not listed after the PCIe cards' }
  $msg = Format-UnsupportedCardMessage $all
  foreach ($want in 'USB\VID_0BDA&PID_8812', 'not supported: USB adapter', 'MediaTek MT7663', 'not supported: MediaTek', 'Intel Ma (Meteor Lake CNVi)', 'firmware is not shipped upstream') {
    if (-not $msg.Contains($want)) { $fail += "message lacks '$want'" }
  }
  if ($msg.Contains('00E04C000001')) { $fail += 'message shows the USB serial number' }
  if ($msg.Contains('winawdl')) { $fail += 'winawdl offered for a card it does not drive' }
  $msg = Format-UnsupportedCardMessage ($manyPnp | Select-Object -Skip 3)
  foreach ($want in 'Intel BE200 (Wi-Fi 7)', 'supported by windrop (experimental, Concurrent Wi-Fi beside AirDrop or on-demand', 'an Intel device ID windrop does not know', 'Qualcomm WCN6855', 'Broadcom BCM4360') {
    if (-not $msg.Contains($want)) { $fail += "message lacks '$want'" }
  }
  if ('PCI\VEN_8086&DEV_24FD0&SUBSYS_10108086' -match $SupportedCardPattern) {
    $fail += '5-digit device ID DEV_24FD0 matched as Intel 8265'
  }
  if ((Classify-WifiCard 'PCI\VEN_8086&DEV_272B&SUBSYS_00F48086').Kind -ne 'intel-be-exp') {
    $fail += '8086:272B not classified as intel-be-exp'
  }
  # BE200 is taken like the other cards (experimental), with the 4-hex boundary.
  if ('PCI\VEN_8086&DEV_272B&SUBSYS_00F48086&REV_1A\4&1' -notmatch $SupportedCardPattern) { $fail += '8086:272B not accepted' }
  # A840 is experimental unless Intel's driver identifies it as BE211.
  $a840Id = 'PCI\VEN_8086&DEV_A840&SUBSYS_00E48086&REV_10\3&1'
  foreach ($model in 'BE201', 'BE200', 'BE202', 'BE401') {
    $dev = Dev $a840Id "Intel(R) Wi-Fi 7 $model 320MHz"
    if (-not (Test-SupportedWifiCard $dev) -or (Classify-WifiCard $dev.InstanceId $dev.FriendlyName).Kind -ne 'intel-be-exp') {
      $fail += "A840 $model not accepted as experimental"
    }
  }
  $ax211 = Dev 'PCI\VEN_8086&DEV_A840&SUBSYS_00948086&REV_10\3&1' 'Intel(R) Wi-Fi 6E AX211 160MHz'
  if (-not (Test-SupportedWifiCard $ax211) -or (Classify-WifiCard $ax211.InstanceId $ax211.FriendlyName).Kind -ne 'supported') { $fail += 'A840 AX211 not accepted' }
  $be211 = Dev $a840Id 'Intel(R) Wi-Fi 7 BE211 320MHz'
  if ((Test-SupportedWifiCard $be211) -or (Classify-WifiCard $be211.InstanceId $be211.FriendlyName).Kind -ne 'intel-be211') { $fail += 'A840 BE211 not refused' }
  if ($Be211UnsupportedMessage -notmatch 'BE211.*DEV_A840.*WH radio.*different firmware') { $fail += 'A840 BE211 refusal message incomplete' }
  $e440Gf = Dev 'PCI\VEN_8086&DEV_E440&SUBSYS_00948086&REV_01\3&1' 'Intel(R) Wi-Fi 6E AX211'
  $e440Wh = Dev 'PCI\VEN_8086&DEV_E440&SUBSYS_01148086&REV_01\3&1' 'Intel(R) Wi-Fi 7 BE211'
  if (-not (Test-SupportedWifiCard $e440Gf) -or (Classify-WifiCard $e440Gf.InstanceId $e440Gf.FriendlyName).Kind -ne 'supported') { $fail += 'E440 AX211 not accepted' }
  if (-not (Test-SupportedWifiCard $e440Wh) -or (Classify-WifiCard $e440Wh.InstanceId $e440Wh.FriendlyName).Kind -ne 'intel-be-exp') { $fail += 'E440 BE211 not accepted as experimental' }
  $badA840 = Dev 'PCI\VEN_8086&DEV_A8401&SUBSYS_00E48086' 'Intel(R) Wi-Fi 7 BE211 320MHz'
  if ((Test-SupportedWifiCard $badA840) -or (Test-UnportedBe211 $badA840.InstanceId $badA840.FriendlyName) -or (Test-KnownWifiId $badA840.InstanceId)) { $fail += '5-digit DEV_A8401 matched as A840' }
  # The Arrow Lake CNVi slot by the radio Intel's driver names (#30).
  # BE201 on 7740 is the FM radio, ported like the A840 BE201 (#347).
  $wifi7On7740 = Dev 'PCI\VEN_8086&DEV_7740&SUBSYS_00E48086&REV_00\3&1' 'Intel(R) Wi-Fi 7 BE201 320MHz'
  if ((Classify-WifiCard $wifi7On7740.InstanceId $wifi7On7740.FriendlyName).Kind -ne 'intel-be-exp' -or
      (Classify-WifiCard $wifi7On7740.InstanceId $wifi7On7740.FriendlyName).Chip -ne 'Intel BE201 (Wi-Fi 7, CNVi)') { $fail += '7740 BE201 not accepted as experimental' }
  # After the register proxy takes the card, the friendly name is the proxy's:
  # the BE201 subsystems 00E0-00EC still classify as BE201.
  $proxy7740 = Dev 'PCI\VEN_8086&DEV_7740&SUBSYS_00E48086&REV_00\3&1' 'Intel Wi-Fi user-space register proxy (windrop)'
  if ((Classify-WifiCard $proxy7740.InstanceId $proxy7740.FriendlyName).Kind -ne 'intel-be-exp' -or
      (Classify-WifiCard $proxy7740.InstanceId $proxy7740.FriendlyName).Chip -ne 'Intel BE201 (Wi-Fi 7, CNVi)' -or
      -not (Test-SupportedWifiCard $proxy7740) -or (Test-UnportedCnviRadio $proxy7740)) { $fail += '7740 BE201 with the proxy name not accepted as experimental' }
  # BE211 and any other Wi-Fi 7 name on 7740 (WH radio) stay refused.
  $wifi7Refused = Dev 'PCI\VEN_8086&DEV_7740&SUBSYS_01108086&REV_00\3&1' 'Intel(R) Wi-Fi 7 BE211 320MHz'
  if (-not (Test-UnportedCnviRadio $wifi7Refused) -or (Test-SupportedWifiCard $wifi7Refused) -or
      (Classify-WifiCard $wifi7Refused.InstanceId $wifi7Refused.FriendlyName).Kind -ne 'intel-be') { $fail += '7740 BE211 not refused' }
  $genericWifi7 = Dev 'PCI\VEN_8086&DEV_7740&SUBSYS_01108086&REV_00\3&1' 'Intel(R) Wi-Fi 7 (CNVi)'
  if (-not (Test-UnportedCnviRadio $genericWifi7) -or (Test-SupportedWifiCard $genericWifi7)) { $fail += '7740 generic Wi-Fi 7 not refused' }
  foreach ($okName in 'Intel(R) Wi-Fi 6 AX203', 'Intel(R) Wi-Fi 6E AX211 160MHz', 'winawdl register proxy') {
    if (Test-UnportedCnviRadio (Dev 'PCI\VEN_8086&DEV_7740&SUBSYS_00948086&REV_00\3&1' $okName)) { $fail += "7740 $okName refused" }
  }
  if (Test-UnportedCnviRadio (Dev 'PCI\VEN_8086&DEV_272B&SUBSYS_00F48086\4&1' 'Intel(R) Wi-Fi 7 BE200 320MHz')) { $fail += 'BE200 refused as a CNVi Wi-Fi 7 radio' }
  if (-not (Format-CnviWifi7Message $wifi7Refused).Contains('BE211')) { $fail += 'CNVi Wi-Fi 7 message lacks the card name' }
  if ((Format-CnviWifi7Message $wifi7Refused) -notmatch 'AX203, AX211 and BE201') { $fail += 'CNVi Wi-Fi 7 message does not list the ported radios' }
  $odd = @(Select-WirelessDevices @((Dev 'PCI\VEN_1AE0&DEV_1234&SUBSYS_00001AE0\4&1' 'Contoso Wireless-AC 9000')) @())
  if ($odd.Count -ne 1 -or -not (Format-UnsupportedCardMessage $odd).Contains('unrecognized wireless adapter')) { $fail += 'unknown vendor wireless adapter not reported' }

  # Ethernet only (Intel and Realtek chips, Killer E3100): no wireless card.
  $ethPnp = @((Dev 'PCI\VEN_8086&DEV_15F3&SUBSYS_00008086\3&1' 'Intel(R) Ethernet Controller I225-V'),
              (Dev 'PCI\VEN_10EC&DEV_8125&SUBSYS_00001043\4&1' 'Killer E3100 2.5 Gigabit Ethernet Controller'),
              (Dev 'PCI\VEN_10EC&DEV_8168&SUBSYS_00001043\4&2' 'Realtek PCIe GbE Family Controller'))
  $ethNics = @((Nic 'PCI\VEN_8086&DEV_15F3&SUBSYS_00008086\3&1' 14 '802.3'))
  if (@(Select-WirelessDevices $ethPnp $ethNics).Count) { $fail += 'an Ethernet chip was taken for Wi-Fi' }
  $msg = Format-UnsupportedCardMessage @()
  if (-not $msg.StartsWith($NoSupportedCard) -or -not $msg.Contains('No wireless card was found') -or -not $msg.Contains($IssuesUrl)) { $fail += 'no-card message incomplete' }
  if (-not (Format-UnsupportedCardMessage $null).Contains('No wireless card was found')) { $fail += 'null device list not handled' }

  # A localized name (Chinese) and a trademark sign: left out, chip still named,
  # and the whole message stays ASCII for the setup's ANSI error box.
  $cjk = Dev 'PCI\VEN_14C3&DEV_7922&SUBSYS_7922103C\4&1' ('MediaTek ' + [char]0x65E0 + [char]0x7EBF + ' Wi-Fi')
  $tm = Dev 'PCI\VEN_10EC&DEV_8852&SUBSYS_1\4&1' ('Realtek' + [char]0x00AE + ' 8852AE WiFi 6 PCI-E NIC')
  if (@(Select-WirelessDevices @((Dev 'PCI\VEN_1AE0&DEV_0001\4&1' ('Contoso ' + [char]0x65E0 + [char]0x7EBF))) @()).Count -ne 1) { $fail += 'a Chinese wireless adapter name was not recognized' }
  $msg = Format-UnsupportedCardMessage @($cjk, $tm)
  if (-not $msg.Contains('MediaTek MT7922') -or -not $msg.Contains('Realtek RTL8852AE') -or -not $msg.Contains('PCI\VEN_10EC&DEV_8852')) { $fail += 'a card with a non-ASCII name lost its chip or ID' }
  foreach ($m in $msg, (Format-UnsupportedCardMessage $manyPnp), (Format-UnsupportedCardMessage $rtlPnp)) {
    if (-not (Ascii $m)) { $fail += 'message is not plain ASCII' }
    foreach ($ln in ($m -split "`r?`n")) {
      if ($ln -match 'https?://' -and $ln.Length -gt 79) { $fail += "URL line exceeds 79 chars: $ln" }
    }
  }
  foreach ($k in $WifiKinds.Keys) {
    if (-not (Ascii ($WifiKinds[$k] -join ' '))) { $fail += "kind $k text is not ASCII" }
  }

  # Offline only: exercise a disappearing rule without calling NetSecurity.
  foreach ($queryId in 'CmdletizationQuery_NotFound_Group,Get-NetFirewallRule', 'CmdletizationQuery_NotFound_Group') {
    $noRules = @(Get-WindropFirewallGroup 'test' {
      throw [System.Management.Automation.ErrorRecord]::new(
        [InvalidOperationException]::new(), $queryId,
        [System.Management.Automation.ErrorCategory]::ObjectNotFound, 'test')
    })
    if ($noRules.Count) { $fail += "unexpected firewall results for missing group: $queryId" }
  }
  $lookupFailed = $false
  try { Get-WindropFirewallGroup 'test' { throw 'provider unavailable' } } catch { $lookupFailed = $true }
  if (-not $lookupFailed) { $fail += 'firewall lookup failure hidden' }
  $fwSamples = @(
    [pscustomobject]@{Group='test'; Name='gone'},
    [pscustomobject]@{Group='other'; Name='unrelated'},
    [pscustomobject]@{Group='test'; Name='next'}
  )
  $removed = [Collections.Generic.List[string]]::new()
  $mockRemove = {
    param($rule)
    $removed.Add($rule.Name)
    if ($rule.Name -eq 'gone') {
      throw [System.Management.Automation.ErrorRecord]::new(
        [IO.FileNotFoundException]::new(), 'Windows System Error 2,Remove-NetFirewallRule',
        [System.Management.Automation.ErrorCategory]::ObjectNotFound, $rule)
    }
  }
  Clear-WindropFirewallGroup 'test' $fwSamples $mockRemove { $fwSamples[1] }
  if (($removed -join ',') -ne 'gone,next') { $fail += 'stale rule prevented scoped cleanup' }
  foreach ($case in 'denied','remaining','read failure') {
    $rejected = $false
    try {
      if ($case -eq 'denied') { Clear-WindropFirewallGroup 'test' $fwSamples { throw 'denied' } { } }
      if ($case -eq 'remaining') { Clear-WindropFirewallGroup 'test' $fwSamples $mockRemove { $fwSamples[0] } }
      if ($case -eq 'read failure') { Clear-WindropFirewallGroup 'test' $fwSamples $mockRemove { throw 'read failure' } }
    } catch { $rejected = $true }
    if (-not $rejected) { $fail += "firewall cleanup ignored $case" }
  }

  # Stale Windows Firewall Block rules targeting windrop executables (#277).
  $fwTarget = 'C:\Program Files\windrop'
  if (-not (Test-WindropFirewallProgram 'C:\Program Files\windrop\python\python.exe' $fwTarget)) { $fail += 'exact python.exe path not matched' }
  if (-not (Test-WindropFirewallProgram '%ProgramFiles%\windrop\python\python.exe' ($env:ProgramFiles + '\windrop'))) { $fail += 'expanded ProgramFiles path not matched' }
  if (-not (Test-WindropFirewallProgram 'C:\Program Files\windrop\windrop-airdrop.exe' $fwTarget)) { $fail += 'AirDrop engine path not matched' }
  if (-not (Test-WindropFirewallProgram 'C:\Program Files\windrop\windrop-engine.exe' $fwTarget)) { $fail += 'unified engine path not matched' }
  if (Test-WindropFirewallProgram 'C:\Python312\python.exe' $fwTarget) { $fail += 'unrelated python.exe matched' }
  if (Test-WindropFirewallProgram 'Any' $fwTarget) { $fail += 'Any program filter matched' }
  $fwSample = @(
    [pscustomobject]@{ DisplayName = 'Python'; Action = 'Block'; Program = 'C:\Program Files\windrop\python\python.exe' },
    [pscustomobject]@{ DisplayName = 'Python Allow'; Action = 'Allow'; Program = 'C:\Program Files\windrop\python\python.exe' },
    [pscustomobject]@{ DisplayName = 'Other Python'; Action = 'Block'; Program = 'C:\Python312\python.exe' }
  )
  $fwHits = @(Select-BlockingWindropFirewallRules $fwSample $fwTarget)
  if ($fwHits.Count -ne 1 -or $fwHits[0].DisplayName -ne 'Python') { $fail += "blocking firewall rule selection: got $($fwHits.Count)" }

  # The tables and functions are a copy of report.ps1's, and the supported IDs
  # are restore.ps1's too: compare them when those files sit beside this one
  # (the build's stage folder and the repository's installer folder).
  function Get-ScriptAst([string]$path) {
    [System.Management.Automation.Language.Token[]]$tokens = $null
    [System.Management.Automation.Language.ParseError[]]$errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($path, [ref]$tokens, [ref]$errors)
    if ($errors -and $errors.Count) { return $null }
    return $ast
  }
  # A top-level variable's value, only if it is pure literals (strings, arrays,
  # hashtables): evaluating it then runs no command.
  function Get-LiteralValue($ast, [string]$name) {
    $a = $ast.Find({ param($n) $n -is [System.Management.Automation.Language.AssignmentStatementAst] -and $n.Left.Extent.Text -eq "`$$name" }, $false)
    if (-not $a) { return $null }
    $code = $a.Right.Find({ param($n) $n -is [System.Management.Automation.Language.CommandAst] -or
                                      $n -is [System.Management.Automation.Language.VariableExpressionAst] -or
                                      $n -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -or
                                      $n -is [System.Management.Automation.Language.ExpandableStringExpressionAst] }, $true)
    if ($code) { return $null }
    return (& ([scriptblock]::Create($a.Right.Extent.Text)))
  }
  function ConvertTo-Comparable($v) {
    if ($v -is [hashtable]) { return (($v.Keys | Sort-Object | ForEach-Object { "$_=" + (@($v[$_]) -join '|') }) -join "`n") }
    return (@($v) -join '|')
  }
  $self = Get-ScriptAst $PSCommandPath
  if (-not $self) { $fail += 'install.ps1 does not parse' }
  $report = Join-Path $PSScriptRoot 'report.ps1'
  if ($self -and (Test-Path -LiteralPath $report)) {
    $other = Get-ScriptAst $report
    if (-not $other) { $fail += 'report.ps1 does not parse' }
    else {
      foreach ($v in 'SupportedIntelIds', 'WifiChips', 'WifiKinds', 'WifiVendors') {
        $mine = Get-LiteralValue $self $v; $theirs = Get-LiteralValue $other $v
        if ($null -eq $theirs -or (ConvertTo-Comparable $mine) -ne (ConvertTo-Comparable $theirs)) { $fail += "`$$v differs from report.ps1's" }
      }
    }
  } else { Write-Host 'install.ps1 self-test: report.ps1 not beside it, table comparison skipped' }
  $restore = Join-Path $PSScriptRoot 'restore.ps1'
  if ($self -and (Test-Path -LiteralPath $restore)) {
    $other = Get-ScriptAst $restore
    $theirs = if ($other) { Get-LiteralValue $other 'SupportedIntelIds' } else { $null }
    if ($null -eq $theirs -or (ConvertTo-Comparable $SupportedIntelIds) -ne (ConvertTo-Comparable $theirs)) { $fail += "restore.ps1's `$SupportedIntelIds differ" }
  } else { Write-Host 'install.ps1 self-test: restore.ps1 not beside it, ID comparison skipped' }

  $mods = Resolve-WindropModules '*'
  if ($mods.Chosen.Count -ne $WindropModules.Count) { $fail += 'modules *: not everything chosen' }
  $mods = Resolve-WindropModules ''
  if (($mods.Chosen -join ',') -ne 'radar') { $fail += "modules empty: $($mods.Chosen -join ',')" }
  $mods = Resolve-WindropModules 'grid, HuaweiShare,bogus'
  if (($mods.Chosen -join ',') -ne 'huaweishare,grid') { $fail += "modules mixed: $($mods.Chosen -join ',')" }
  $ac3165 = Dev 'PCI\VEN_8086&DEV_3165&SUBSYS_44108086&REV_79' 'Intel(R) Dual Band Wireless-AC 3165'
  $unknown = Dev 'PCI\VEN_1234&DEV_0000' 'Unknown wireless adapter'
  $ax = Dev 'PCI\VEN_8086&DEV_2723&SUBSYS_00848086' 'Intel Wi-Fi 6 AX200'
  foreach ($candidate in $ac3165, $unknown, (Dev 'USB\VID_A69C&PID_8D81'), (Dev 'PCI\VEN_8086&DEV_27230'), (Dev 'PCI\VEN_8086&DEV_A840' 'Intel Wi-Fi 7 BE211')) {
    if (-not (Get-RadioPlan @($candidate)).LanOnly) { $fail += "unsafe radio match: $($candidate.InstanceId)" }
  }
  if (-not (Get-RadioPlan @()).LanOnly) { $fail += 'no wireless device: expected LAN mode' }
  # An ARM64 PC is LAN-share-only whatever card it has; x64 hosts keep AirDrop.
  # PROCESSOR_ARCHITECTURE reads AMD64 in an x64-emulated process on ARM64 and
  # PROCESSOR_ARCHITEW6432 is empty there, so machine arch and CIM fallback 12
  # must be recognised; 32-bit ARM (5 / 'ARM') does not claim ARM64.
  if (-not (Test-Arm64Arch @('ARM64')) -or -not (Test-Arm64Arch @('x86', 'ARM64')) -or
      -not (Test-Arm64Arch @('AMD64', '') @(12)) -or
      (Test-Arm64Arch @('ARM') @(5)) -or (Test-Arm64Arch @('AMD64') @(9)) -or
      (Test-Arm64Arch @('AMD64', 'x86')) -or (Test-Arm64Arch @())) {
    $fail += 'ARM64 host detection'
  }
  $lanTmp = Join-Path $env:TEMP ('windrop-lan-selftest-' + [guid]::NewGuid().ToString('N'))
  try {
    New-Item -ItemType Directory -Path $lanTmp -Force | Out-Null
    if (-not (Test-FreshLanModules $lanTmp $true $false)) { $fail += 'fresh LAN dir not detected' }
    if (Test-FreshLanModules $lanTmp $false $false) { $fail += 'non-LAN dir treated as fresh LAN' }
    [IO.File]::WriteAllText((Join-Path $lanTmp 'windrop.exe'), '', (New-Object Text.UTF8Encoding $false))
    [IO.File]::WriteAllText((Join-Path $lanTmp 'modules.json'), '{"modules":["radar"]}', (New-Object Text.UTF8Encoding $false))
    if (Test-FreshLanModules $lanTmp $true $false $false) { $fail += 'x64 install without marker overwrote modules' }
    if (-not (Test-FreshLanModules $lanTmp $true $false $true)) { $fail += 'ARM64 incomplete first install did not get LAN transports' }
    if (Test-FreshLanModules $lanTmp $true $true $true) { $fail += 'install with existing service overwrote modules' }
    [IO.File]::WriteAllText((Join-Path $lanTmp 'lan-share-only'), 'ok', (New-Object Text.UTF8Encoding $false))
    if (Test-FreshLanModules $lanTmp $true $false $true) { $fail += 'existing LAN-only install overwrote deliberate removals' }
    Remove-Item -LiteralPath (Join-Path $lanTmp 'lan-share-only') -Force
    [IO.File]::WriteAllText((Join-Path $lanTmp 'modules.json'), '{"modules":["localsend","radar"]}', (New-Object Text.UTF8Encoding $false))
    if (Test-FreshLanModules $lanTmp $true $false $true) { $fail += 'install with existing transport overwrote modules' }
  } finally {
    Remove-Item -LiteralPath $lanTmp -Recurse -Force -ErrorAction SilentlyContinue
  }
  # Offline tests for LAN-only leftover cleanup:
  # 1) x64 host with no detected supported adapter must never clean driver/cert/TAP.
  # 2) ARM64 cleanup must omit /uninstall and /force and keep certificates if driver deletion fails.
  # 3) Unconfirmed DriverStore or missing/corrupt leftover markers must skip certificate removal.
  $cleanupTmp = Join-Path $env:TEMP ('windrop-cleanup-selftest-' + [guid]::NewGuid().ToString('N'))
  try {
    $drvDir = Join-Path $cleanupTmp 'driver'
    New-Item -ItemType Directory -Path $drvDir -Force | Out-Null
    $cerFile = Join-Path $drvDir 'windrop-signing.cer'
    [IO.File]::WriteAllText($cerFile, 'not-a-real-cert', (New-Object Text.UTF8Encoding $false))
    $tapMarkerFile = Join-Path $cleanupTmp 'installer-created-tap.guid'
    $tapGuid = '11111111-2222-3333-4444-555555555555'
    [IO.File]::WriteAllText($tapMarkerFile, $tapGuid, (New-Object Text.UTF8Encoding $false))
    $corruptCer = Get-NekoSigningCertInfo $cleanupTmp 'CN=fixture'
    if (-not $corruptCer.Exists -or $corruptCer.Valid) {
      $fail += 'corrupt signing cert file should be marked exists but invalid'
    }
    & {
      $fixtureSubject = 'CN=fixture'
      $fixtureStores = @('Root', 'TrustedPublisher')
      $state = @{
        Xml = ''
        EnumExit = 0
        FailInfs = @()
        Certs = @(
          [pscustomobject]@{ Subject = $fixtureSubject; Thumbprint = 'AAA111'; PSPath = 'Root\AAA111' },
          [pscustomobject]@{ Subject = $fixtureSubject; Thumbprint = 'BBB222'; PSPath = 'Root\BBB222' }
        )
        CerInfo = [pscustomobject]@{ Exists = $true; Valid = $true; Thumbprint = 'AAA111'; Path = $cerFile }
        PnpCalls = (New-Object 'System.Collections.Generic.List[string]')
        CertReads = 0
        RemovedCerts = (New-Object 'System.Collections.Generic.List[string]')
        TapCalls = 0
        TapThrows = $false
      }
      function Get-WindropPnpUtilPath { 'pnputil-fixture' }
      function Invoke-WindropPnpUtil([string]$PnpUtil, [string[]]$Arguments) {
        $state.PnpCalls.Add(($Arguments -join ' '))
        if ($Arguments.Count -ge 1 -and $Arguments[0] -eq '/enum-drivers') {
          return [pscustomobject]@{ Exit = $state.EnumExit; Output = $state.Xml }
        }
        if ($Arguments -contains '/uninstall' -or $Arguments -contains '/force') {
          throw "Forbidden pnputil arguments: $($Arguments -join ' ')"
        }
        if ($Arguments.Count -eq 2 -and $Arguments[0] -eq '/delete-driver') {
          $code = if ($state.FailInfs -contains $Arguments[1]) { 259 } else { 0 }
          return [pscustomobject]@{ Exit = $code; Output = '' }
        }
        throw "Unexpected pnputil call: $($Arguments -join ' ')"
      }
      function Get-NekoSigningCertInfo([string]$TargetDir, [string]$Subject) { return $state.CerInfo }
      function Get-NekoMachineCertificates([string]$StoreName) {
        $state.CertReads++
        return @($state.Certs | ForEach-Object {
          [pscustomobject]@{ Subject = $_.Subject; Thumbprint = $_.Thumbprint; PSPath = "$StoreName\$($_.Thumbprint)" }
        })
      }
      function Remove-NekoMachineCertificate([string]$CertPath) { $state.RemovedCerts.Add($CertPath) }
      function Invoke-NekoTapUninstall([string]$SourceDir) {
        $state.TapCalls++
        if ($state.TapThrows) { throw 'tap uninstall failed' }
      }

      $sampleXml = '<PnpUtil><Driver><DriverName>oem12.inf</DriverName><OriginalName>winawdl_regproxy.inf</OriginalName><ProviderName>winairdrop project</ProviderName></Driver><Driver><DriverName>oem13.inf</DriverName><OriginalName>windrop_winusb.inf</OriginalName><ProviderName>winairdrop project</ProviderName></Driver><Driver><DriverName>oem99.inf</DriverName><OriginalName>other.inf</OriginalName><ProviderName>other vendor</ProviderName></Driver></PnpUtil>'

      # Case 1: x64 host with no detected supported adapter (LanOnly=$true, Arm64=$false).
      $x64NoCardPlan = Get-RadioPlan @()
      $x64Arm64 = Test-Arm64Arch @('AMD64') @(9)
      if (-not $x64NoCardPlan.LanOnly -or $x64Arm64) { throw 'x64 no-card fixture precondition failed' }
      $state.Xml = $sampleXml
      $rX64 = Clear-NekoArm64LeftoverDriver -Arm64 $x64Arm64 -TargetDir $cleanupTmp -Subject $fixtureSubject -Stores $fixtureStores
      $tX64 = Clear-NekoArm64LeftoverTap -Arm64 $x64Arm64 -SourceDir $cleanupTmp -TapMarkerPath $tapMarkerFile
      if (-not $rX64.Skipped -or $rX64.Reason -ne 'not-arm64' -or -not $rX64.CertsSkipped -or
          $state.PnpCalls.Count -ne 0 -or $state.CertReads -ne 0 -or $state.RemovedCerts.Count -ne 0 -or
          -not (Test-Path -LiteralPath $cerFile -PathType Leaf)) {
        throw 'x64 host without detected adapter must skip driver and certificate cleanup'
      }
      if (-not $tX64.Skipped -or $tX64.Reason -ne 'not-arm64' -or $state.TapCalls -ne 0 -or
          -not (Test-Path -LiteralPath $tapMarkerFile -PathType Leaf)) {
        throw 'x64 host without detected adapter must skip TAP cleanup'
      }

      # Case 2: ARM64 driver removal fails -> no /uninstall /force and keep certificate.
      $state.PnpCalls.Clear(); $state.RemovedCerts.Clear(); $state.CertReads = 0
      $state.Xml = $sampleXml; $state.EnumExit = 0; $state.FailInfs = @('oem13.inf')
      $rFail = Clear-NekoArm64LeftoverDriver -Arm64 $true -TargetDir $cleanupTmp -Subject $fixtureSubject -Stores $fixtureStores
      if ($rFail.Reason -ne 'driver-remove-failed' -or -not $rFail.CertsSkipped -or
          ($rFail.RemovedInfs -join ',') -ne 'oem12.inf' -or ($rFail.FailedInfs -join ',') -ne 'oem13.inf' -or
          $state.CertReads -ne 0 -or $state.RemovedCerts.Count -ne 0 -or
          -not (Test-Path -LiteralPath $cerFile -PathType Leaf)) {
        throw 'driver deletion failure must keep driver signing certificates and cer marker'
      }
      if (($state.PnpCalls -join ';') -ne '/enum-drivers /format xml;/delete-driver oem12.inf;/delete-driver oem13.inf') {
        throw "unexpected pnputil calls on failure case: $($state.PnpCalls -join ';')"
      }

      # Case 3: DriverStore enumeration fallback and unconfirmed store skip cleanup.
      $state.PnpCalls.Clear(); $state.RemovedCerts.Clear(); $state.CertReads = 0
      $state.Xml = ''; $state.EnumExit = 1; $state.FailInfs = @()
      $fakeInfDir = Join-Path $cleanupTmp 'inf-fallback'
      New-Item -ItemType Directory -Path $fakeInfDir -Force | Out-Null
      [IO.File]::WriteAllText((Join-Path $fakeInfDir 'oem10.inf'), "CatalogFile = winawdl_regproxy.cat`nProvider = `"winairdrop project`"", (New-Object Text.UTF8Encoding $false))
      [IO.File]::WriteAllText((Join-Path $fakeInfDir 'oem11.inf'), "CatalogFile = other.cat`nProvider = `"Other Vendor`"", (New-Object Text.UTF8Encoding $false))
      $fallback = Get-WindropDriverStoreInfs 'pnputil-fixture' $fakeInfDir
      if (-not $fallback.Confirmed -or ($fallback.Infs -join ',') -ne 'oem10.inf') {
        throw "INF fallback enumeration mismatch: $($fallback.Confirmed) / $($fallback.Infs -join ',')"
      }
      $missingInfDir = Join-Path $cleanupTmp 'no-such-inf-dir'
      $unconfirmed = Get-WindropDriverStoreInfs 'pnputil-fixture' $missingInfDir
      if ($unconfirmed.Confirmed) { throw 'missing INF dir should not be confirmed' }
      & {
        function Get-WindropDriverStoreInfs([string]$PnpUtil) { [pscustomobject]@{ Confirmed = $false; Infs = @() } }
        $rUnconf = Clear-NekoArm64LeftoverDriver -Arm64 $true -TargetDir $cleanupTmp -Subject $fixtureSubject -Stores $fixtureStores
        if (-not $rUnconf.Skipped -or $rUnconf.Reason -ne 'driver-store-unconfirmed' -or
            -not $rUnconf.CertsSkipped -or $state.RemovedCerts.Count -ne 0) {
          throw 'unconfirmed DriverStore must skip driver and certificate cleanup'
        }
      }

      # Case 4: Empty DriverStore XML (<PnpUtil/>) confirmed, no cer marker -> cannot confirm leftover, skip cert sweep.
      $state.PnpCalls.Clear(); $state.RemovedCerts.Clear(); $state.CertReads = 0
      $state.Xml = '<PnpUtil/>'; $state.EnumExit = 0
      $state.CerInfo = [pscustomobject]@{ Exists = $false; Valid = $false; Thumbprint = $null; Path = $cerFile }
      $rNone = Clear-NekoArm64LeftoverDriver -Arm64 $true -TargetDir $cleanupTmp -Subject $fixtureSubject -Stores $fixtureStores
      if (-not $rNone.Skipped -or $rNone.Reason -ne 'no-confirmed-leftover' -or
          $state.CertReads -ne 0 -or $state.RemovedCerts.Count -ne 0) {
        throw 'ARM64 with no confirmed driver or cer marker must skip certificate sweep'
      }

      # Case 5: Corrupt cer marker -> skip cert sweep.
      $state.PnpCalls.Clear(); $state.RemovedCerts.Clear(); $state.CertReads = 0
      $state.CerInfo = [pscustomobject]@{ Exists = $true; Valid = $false; Thumbprint = $null; Path = $cerFile }
      $rCorrupt = Clear-NekoArm64LeftoverDriver -Arm64 $true -TargetDir $cleanupTmp -Subject $fixtureSubject -Stores $fixtureStores
      if ($rCorrupt.Reason -ne 'cert-unconfirmed' -or -not $rCorrupt.CertsSkipped -or $state.RemovedCerts.Count -ne 0) {
        throw 'corrupt signing cer marker must keep certificates'
      }

      # Case 6: ARM64 confirmed leftover -> safe delete succeeds, only matching thumbprint removed, unrelated BBB222 kept.
      $state.PnpCalls.Clear(); $state.RemovedCerts.Clear(); $state.CertReads = 0
      $state.Xml = $sampleXml; $state.EnumExit = 0; $state.FailInfs = @()
      $state.CerInfo = [pscustomobject]@{ Exists = $true; Valid = $true; Thumbprint = 'AAA111'; Path = $cerFile }
      $rOk = Clear-NekoArm64LeftoverDriver -Arm64 $true -TargetDir $cleanupTmp -Subject $fixtureSubject -Stores $fixtureStores
      if ($rOk.Reason -ne 'cleaned' -or $rOk.CertsSkipped -or
          ($rOk.RemovedInfs -join ',') -ne 'oem12.inf,oem13.inf' -or
          ($state.RemovedCerts -join ',') -ne 'Root\AAA111,TrustedPublisher\AAA111' -or
          (Test-Path -LiteralPath $cerFile)) {
        throw "ARM64 confirmed cleanup mismatch: $($rOk.Reason) / $($state.RemovedCerts -join ',')"
      }

      # Case 6b: the driver packages go, but no .cer says which certificate signed
      # them -> both certificates with our subject stay.
      $state.PnpCalls.Clear(); $state.RemovedCerts.Clear(); $state.CertReads = 0
      $state.CerInfo = [pscustomobject]@{ Exists = $false; Valid = $false; Thumbprint = $null; Path = $cerFile }
      $rNoCer = Clear-NekoArm64LeftoverDriver -Arm64 $true -TargetDir $cleanupTmp -Subject $fixtureSubject -Stores $fixtureStores
      if ($rNoCer.Reason -ne 'cert-unknown' -or $rNoCer.Skipped -or -not $rNoCer.CertsSkipped -or
          ($rNoCer.RemovedInfs -join ',') -ne 'oem12.inf,oem13.inf' -or $state.RemovedCerts.Count -ne 0) {
        throw 'without a signing thumbprint every certificate must stay'
      }

      # Case 7: ARM64 TAP marker validation, failure retention and success cleanup.
      $badTapMarker = Join-Path $cleanupTmp 'bad-tap.guid'
      [IO.File]::WriteAllText($badTapMarker, 'not-a-guid', (New-Object Text.UTF8Encoding $false))
      $tBad = Clear-NekoArm64LeftoverTap -Arm64 $true -SourceDir $cleanupTmp -TapMarkerPath $badTapMarker
      if (-not $tBad.Skipped -or $tBad.Reason -ne 'invalid-marker' -or $state.TapCalls -ne 0 -or
          -not (Test-Path -LiteralPath $badTapMarker -PathType Leaf)) {
        throw 'invalid TAP marker should skip TAP removal'
      }
      $state.TapThrows = $true
      $tFail = Clear-NekoArm64LeftoverTap -Arm64 $true -SourceDir $cleanupTmp -TapMarkerPath $tapMarkerFile
      if ($tFail.Removed -or $tFail.Reason -ne 'uninstall-failed' -or $state.TapCalls -ne 1 -or
          -not (Test-Path -LiteralPath $tapMarkerFile -PathType Leaf)) {
        throw 'failed TAP removal must keep TAP marker for retry'
      }
      $state.TapThrows = $false
      $tOk = Clear-NekoArm64LeftoverTap -Arm64 $true -SourceDir $cleanupTmp -TapMarkerPath $tapMarkerFile
      if (-not $tOk.Removed -or $tOk.Reason -ne 'cleaned' -or $state.TapCalls -ne 2 -or
          (Test-Path -LiteralPath $tapMarkerFile)) {
        throw 'successful ARM64 TAP removal should clear marker'
      }
    }
  } finally {
    Remove-Item -LiteralPath $cleanupTmp -Recurse -Force -ErrorAction SilentlyContinue
  }
  $mixed = Get-RadioPlan @($unknown, $ax, $ac3165)
  if ($mixed.LanOnly -or $mixed.Cards.Count -ne 1 -or $mixed.Cards[0].InstanceId -ne $ax.InstanceId) { $fail += 'mixed adapter selection' }
  $wcn7850 = Dev 'PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01' 'Qualcomm FastConnect 7800 Wi-Fi 7 High Band Simultaneous (HBS) Network Adapter'
  $qcaPlan = Get-RadioPlan @($wcn7850)
  if ($qcaPlan.LanOnly -or $qcaPlan.Cards.Count -ne 1 -or
      (Classify-WifiCard $wcn7850.InstanceId $wcn7850.FriendlyName).Kind -ne 'supported-qca') {
    $fail += 'Qualcomm WCN7850 E0F7105B must be AirDrop-supported (supported-qca)'
  }
  $qca1Eac = Dev 'PCI\VEN_17CB&DEV_1107&SUBSYS_80001EAC&REV_01' 'Qualcomm FastConnect 7800'
  $qca1EacPlan = Get-RadioPlan @($qca1Eac)
  if ($qca1EacPlan.LanOnly -or $qca1EacPlan.Cards.Count -ne 1 -or
      (Classify-WifiCard $qca1Eac.InstanceId $qca1Eac.FriendlyName).Kind -ne 'supported-qca') {
    $fail += 'Qualcomm WCN7850 80001EAC must be AirDrop-supported (supported-qca)'
  }
  $qca17Aa = Dev 'PCI\VEN_17CB&DEV_1107&SUBSYS_E0E617AA&REV_01' 'Qualcomm FastConnect 7800'
  $qca17AaPlan = Get-RadioPlan @($qca17Aa)
  if ($qca17AaPlan.LanOnly -or $qca17AaPlan.Cards.Count -ne 1 -or
      (Classify-WifiCard $qca17Aa.InstanceId $qca17Aa.FriendlyName).Kind -ne 'supported-qca') {
    $fail += 'Qualcomm WCN7850 E0E617AA must be AirDrop-supported (supported-qca)'
  }
  foreach ($qcaUnknown in (Dev 'PCI\VEN_17CB&DEV_1107&SUBSYS_12341028&REV_01' 'Qualcomm FastConnect 7800'),
                          (Dev 'PCI\VEN_17CB&DEV_1107&SUBSYS_80011EAC&REV_01' 'Qualcomm FastConnect 7800'),
                          (Dev 'PCI\VEN_17CB&DEV_1107&SUBSYS_E0E717AA&REV_01' 'Qualcomm FastConnect 7800'),
                          (Dev 'PCI\VEN_17CB&DEV_1107' 'Qualcomm FastConnect 7800')) {
    if (-not (Get-RadioPlan @($qcaUnknown)).LanOnly -or
        (Classify-WifiCard $qcaUnknown.InstanceId $qcaUnknown.FriendlyName).Kind -ne 'qcom-unverified') {
      $fail += "unverified WCN7850 board must stay on qcwlan: $($qcaUnknown.InstanceId)"
    }
  }
  if ('PCI\VEN_17CB&DEV_11070&SUBSYS_E0F7105B' -match $SupportedCardPattern) { $fail += '5-digit DEV_11070 matched as WCN7850' }
  if (((Get-LanShareModules '' $true) -join ',') -ne 'quickshare,huaweishare,xiaomi,localsend,mta,mtav1,radar') { $fail += 'LAN-only defaults' }
  if (((Get-LanShareModules 'quickshare,grid' $false) -join ',') -ne 'quickshare,grid') { $fail += 'LAN-only upgrade changed selections' }
  # -Modules auto: an update never takes away what an install had.
  $autoDir = Join-Path ([IO.Path]::GetTempPath()) "windrop-auto-selftest-$PID"
  New-Item -ItemType Directory -Force $autoDir | Out-Null
  try {
    if (((Resolve-WindropModules (Get-AutoModules $autoDir).Spec).Chosen -join ',') -ne 'radar') { $fail += 'auto: new install is not AirDrop only' }
    $legacy = @($WindropModules | Where-Object { $_ -notin @('appleidplus', 'mtav1') }) -join ','
    Set-Content -LiteralPath (Join-Path $autoDir 'windrop.exe') 'x'
    $mods = Resolve-WindropModules (Get-AutoModules $autoDir).Spec
    if (($mods.Chosen -join ',') -ne $legacy) { $fail += 'auto: an install from before modules lost parts' }
    [IO.File]::WriteAllText((Join-Path $autoDir 'modules.json'), '{"modules":["quickshare","clash","list"]}')
    if (((Resolve-WindropModules (Get-AutoModules $autoDir).Spec).Chosen -join ',') -ne 'quickshare,clash,list') { $fail += 'auto: modules.json not kept' }
    [IO.File]::WriteAllText((Join-Path $autoDir 'modules.json'), '{not json')
    if (((Resolve-WindropModules (Get-AutoModules $autoDir).Spec).Chosen -join ',') -ne $legacy) { $fail += 'auto: unreadable modules.json lost parts' }
  } finally { Remove-Item -LiteralPath $autoDir -Recurse -Force -ErrorAction SilentlyContinue }
  $imageDir = Join-Path ([IO.Path]::GetTempPath()) ("windrop-image-test-" + [Guid]::NewGuid().ToString('N'))
  $lock = $null
  try {
    $radio = Join-Path $imageDir 'radio'
    New-Item -ItemType Directory -Path $radio -Force | Out-Null
    # Upgrade cleanup removes only app payload; settings and user data survive.
    $old = @("python\python.exe","quickshare\quickshare-bridge.py","huaweishare\huaweishare-bridge.py","pydeps\cryptography","WinDropService.exe","windrop-airdrop.exe","windrop-service-rs.exe","windrop-cli.exe")
    $keep = @("windrop-engine.exe","windrop-plugin-host.exe","windrop-huaweishare.exe","windrop-flclash-link.exe","modules.json","user-notes.txt")
    $old += @('windrop.deps.json','windrop.runtimeconfig.json','windrop.dll','Windrop.Core.dll',
              'coreclr.dll','System.Private.CoreLib.dll','PresentationCore.dll','zh-Hans\PresentationCore.resources.dll',
              'fr\WindowsBase.resources.dll','mscordaccore_amd64_amd64_8.0.3426.52217.dll')
    $keep += @('windrop.exe','windrop-shell.dll','plugins\sample\coreclr.dll','themes\custom.windroptheme',
               'System.UserFile.dll','zh-Hans\user.txt','arbitrary.dll','System.Drawing.dll','settings.json')
    $stageDir = Join-Path $imageDir 'stage'
    [void][IO.Directory]::CreateDirectory($stageDir)
    [IO.File]::WriteAllText((Join-Path $stageDir 'System.Drawing.dll'),'new payload')
    foreach ($name in $old + $keep) {
      $sample = Join-Path $imageDir $name
      [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($sample))
      [IO.File]::WriteAllText($sample,"test")
    }
    Clear-WindropLegacyPayload $imageDir $stageDir
    if (-not (Test-Path -LiteralPath (Join-Path $imageDir 'coreclr.dll'))) { $fail += 'WPF rollback lost runtime' }
    [IO.File]::WriteAllText((Join-Path $stageDir 'windrop-engine.exe'),'GPUI')
    Clear-WindropLegacyPayload $imageDir $stageDir
    Clear-WindropLegacyPayload $imageDir $stageDir
    foreach ($name in $old) {
      if (Test-Path -LiteralPath (Join-Path $imageDir $name)) { $fail += "legacy file left: $name" }
    }
    foreach ($name in $keep) {
      if (-not (Test-Path -LiteralPath (Join-Path $imageDir $name))) { $fail += "upgrade lost: $name" }
    }
    $image = Join-Path $radio 'windrop-radio-rtl.exe'
    [IO.File]::WriteAllText($image, 'previous radio')
    if (Move-NekoImageIfLocked $image) { $fail += 'an unlocked executable was renamed' }
    [IO.File]::WriteAllText((Join-Path $imageDir 'windrop-shell.dll.20261211192000.old'), 'old shell')
    $unrelated = Join-Path $imageDir 'notes.dll.20261211192000.old'
    [IO.File]::WriteAllText($unrelated, 'not an installer backup')
    # Read access with delete sharing models the old image: cannot overwrite,
    # but can rename it and write the new radio at the original path.
    $lock = [IO.File]::Open($image, 'Open', 'Read', 'Delete')
    $retired = Move-NekoImageIfLocked $image
    if (-not $retired -or -not (Test-Path -LiteralPath $retired) -or (Test-Path -LiteralPath $image)) {
      $fail += 'a locked executable was not moved aside'
    } else {
      [IO.File]::WriteAllText($image, 'replacement radio')
      $lock.Dispose()
      $lock = $null
      Clear-NekoImageBackups $imageDir
      if ((Test-Path -LiteralPath $retired) -or
          (Test-Path -LiteralPath (Join-Path $imageDir 'windrop-shell.dll.20261211192000.old')) -or
          -not (Test-Path -LiteralPath $unrelated) -or [IO.File]::ReadAllText($image) -ne 'replacement radio') {
        $fail += 'installer backup cleanup affected the wrong files'
      }
    }
  } finally {
    if ($lock) { $lock.Dispose() }
    foreach ($part in 'stage','plugins\sample','plugins','themes','zh-Hans','fr') {
      $fixture = Join-Path $imageDir $part
      Get-ChildItem -LiteralPath $fixture -File -ErrorAction SilentlyContinue |
        ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }
      if (Test-Path -LiteralPath $fixture) { [IO.Directory]::Delete($fixture, $false) }
    }
    Get-ChildItem -LiteralPath (Join-Path $imageDir 'radio') -File -ErrorAction SilentlyContinue |
      ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath (Join-Path $imageDir 'radio') -Force -ErrorAction SilentlyContinue
    Get-ChildItem -LiteralPath $imageDir -File -ErrorAction SilentlyContinue |
      ForEach-Object { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath $imageDir -Force -ErrorAction SilentlyContinue
  }
  if ($fail) { $fail | ForEach-Object { Write-Host "FAIL $_" }; exit 1 }
  Write-Host 'install.ps1 self-test: card checks, wireless selection, legacy payload cleanup and locked-image upgrade passed'
  exit 0
}

# --------------------------------------------------------------- elevation
# What "#Requires -RunAsAdministrator" did, before anything is written (the
# log folder below is for administrators only).
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
  [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
  Write-Host 'install.ps1 needs administrator rights: run the windrop setup, or this script from an administrator PowerShell.'
  exit 1
}

$Source = $PSScriptRoot
$hasUnified = Test-Path -LiteralPath "$Source\windrop-engine.exe" -PathType Leaf
# Reject incomplete packages before touching the running installation.
if (-not $DryRun) {
  if (Test-Path -LiteralPath "$Source\windrop.dll" -PathType Leaf) {
    foreach ($file in 'PresentationFramework.dll','coreclr.dll','windrop-plugin-host.dll') {
      if (!(Test-Path -LiteralPath "$Source\$file" -PathType Leaf)) { throw "Incomplete rollback package: $file" }
    }
  }
  if (-not (Test-Path -LiteralPath "$Source\windrop.exe" -PathType Leaf)) { throw 'Missing client executable' }
  $components = if ($hasUnified) { 'engine','plugin-host','flclash-link','huaweishare' }
                else { 'plugin-host','service-rs','cli','airdrop','localsend','quickshare','huaweishare','mta','xiaomi' }
  foreach ($name in $components) {
    $required = Join-Path $Source "windrop-$name.exe"
    if (-not (Test-Path -LiteralPath $required -PathType Leaf)) { throw "Missing native component: $required" }
  }
}
function Test-TrustedAdminOwner([string]$Path) {
  try {
    $sid = (Get-Acl -LiteralPath $Path).GetOwner([System.Security.Principal.SecurityIdentifier]).Value
    return $sid -in @('S-1-5-18', 'S-1-5-32-544')
  } catch {
    return $false
  }
}

function Protect-UntrustedRadioPlugins([string]$Dir, [bool]$DirWasUntrusted) {
  $radiosPath = Join-Path $Dir 'radios'
  if (Test-Path -LiteralPath $radiosPath) {
    $isReparse = [bool]((Get-Item -LiteralPath $radiosPath -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)
    if ($DirWasUntrusted -or $isReparse -or (-not (Test-TrustedAdminOwner $radiosPath))) {
      $quarantine = "$radiosPath.untrusted-$([DateTime]::UtcNow.ToString('yyyyMMddHHmmss'))"
      Move-Item -LiteralPath $radiosPath -Destination $quarantine -Force
    }
  }
  $serviceJson = Join-Path $Dir 'service.json'
  if (Test-Path -LiteralPath $serviceJson) {
    $isReparse = [bool]((Get-Item -LiteralPath $serviceJson -Force).Attributes -band [IO.FileAttributes]::ReparsePoint)
    if ($DirWasUntrusted -or $isReparse -or (-not (Test-TrustedAdminOwner $serviceJson))) {
      $quarantine = "$serviceJson.untrusted-$([DateTime]::UtcNow.ToString('yyyyMMddHHmmss'))"
      Move-Item -LiteralPath $serviceJson -Destination $quarantine -Force
    }
  }
}

# The setup runs this hidden: keep a log, and say what failed through the exit
# code and install-error.txt, which the setup shows.
$LogDir = Join-Path $env:ProgramData 'windrop'
$script:ProgramDataWasUntrusted = (Test-Path -LiteralPath $LogDir) -and (-not (Test-TrustedAdminOwner $LogDir))
New-Item -ItemType Directory -Force $LogDir | Out-Null
if ((Get-Item -LiteralPath $LogDir -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
  throw "Refusing reparse point: $LogDir"
}
# Do not write an error file into a directory we could not secure.
try {
  Invoke-NekoIcacls $LogDir /setowner "*S-1-5-32-544"
  Invoke-NekoIcacls $LogDir /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F"
} catch {
  Write-Host ($_ | Out-String)
  exit 935
}
Remove-Item (Join-Path $LogDir 'install-error.txt') -ErrorAction SilentlyContinue
if (-not $DryRun) { Start-Transcript (Join-Path $LogDir 'install.log') -Force | Out-Null }
$script:ServiceWasRunning = $false
trap {
  if ($SelfTest) { Write-Host ($_ | Out-String); exit 1 }
  $_ | Out-String | Set-Content (Join-Path $LogDir 'install-error.txt') -Encoding utf8
  # If an upgrade stopped an already-running service and then failed later
  # (e.g. driver signing), restart the service so a working install isn't left dead (#73).
  if (-not $DryRun -and $script:ServiceWasRunning -and -not (Test-Path -LiteralPath (Join-Path $Target 'lan-share-only'))) {
    try {
      $svc = Get-Service $Service -ErrorAction SilentlyContinue
      if ($svc -and $svc.Status -ne 'Running') {
        Start-Service $Service -ErrorAction SilentlyContinue
      }
    } catch { }
  }
  if (-not $DryRun) { Stop-Transcript | Out-Null }
  exit 1
}
$CertSubject = 'CN=windrop driver (signed on this PC)'
$TrustStores = 'Root', 'TrustedPublisher'
$FirewallGroup = 'Archura Windrop'
$Service = 'WinDropService'
if (-not $DryRun) {
  Protect-UntrustedRadioPlugins $LogDir $script:ProgramDataWasUntrusted
}

function Step($what, [scriptblock]$do) {
  "  $what"
  if (-not $DryRun) { & $do }
}

$pnpAll = @(Get-PnpDevice -PresentOnly -ErrorAction Stop)
$plan = Get-RadioPlan $pnpAll
$supportedCards = $plan.Cards
$arm64 = Test-Arm64Host
$lanShareOnly = $plan.LanOnly -or $arm64
if ($lanShareOnly) {
  if ($arm64) {
    'Windows on ARM64: the AirDrop radio is x64-only and cannot run here. Keeping Windows networking; LAN sharing protocols remain available.'
  } else {
    'No supported AirDrop adapter. Keeping Windows networking; other sharing protocols remain available.'
  }
}

# Verify in staging before stopping the installed service or replacing any binary.
if ($hasUnified -and -not $lanShareOnly) {
Step 'fetch Wi-Fi firmware matching this PC (SHA-256 verified)' {
  $fwDest = Join-Path $Source 'radio\firmware'
  $fwCache = Join-Path $Target 'radio\firmware'
  $deviceArgs = @()
  foreach ($card in $supportedCards) {
    $c = Classify-WifiCard $card.InstanceId $card.FriendlyName
    if ($c.VendorId -and $c.DeviceId) {
      $deviceArgs += '--device'
      $deviceArgs += "$($c.VendorId):$($c.DeviceId)"
    }
  }
  if ($deviceArgs.Count) {
    $engine = Join-Path $Source 'windrop-engine.exe'
    $fwArgs = @('fetch-firmware', '--dest', $fwDest) + $deviceArgs
    if (Test-Path -LiteralPath $fwCache -PathType Container) {
      $fwArgs += @('--cache', $fwCache)
    }
    # Windows PowerShell turns native stderr into errors, and the transcript would
    # miss which address failed and why (#762).
    $keep = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $said = @(& $engine cli @fwArgs 2>&1 | ForEach-Object { "$_" }) }
    finally { $ErrorActionPreference = $keep }
    $said | Out-Host
    if ($LASTEXITCODE -ne 0) {
      throw "failed to download Wi-Fi firmware for this PC (exit $LASTEXITCODE). Check your internet connection or proxy and run the installer again. $($said -join ' ')"
    }
  }
}
}

'Files'
# Every process running from the install folder, not only ours by name: the
# AirDrop engine is the bundled python.exe started by windrop.exe, and killing
# windrop.exe leaves it running with python\libcrypto-3.dll open, so the copy
# below failed with an IOException on that file and left a half-copied folder (#22).
function Stop-FromTarget {
  $root = [IO.Path]::GetFullPath($Target).TrimEnd('\') + '\'
  # Never by path under a drive root or a folder that is not windrop's.
  $byPath = $root.Length -gt 4 -and ((Test-Path (Join-Path $root 'windrop-engine.exe')) -or (Test-Path (Join-Path $root 'windrop-service-rs.exe')) -or (Test-Path (Join-Path $root 'WinDropService.exe')) -or (Test-Path (Join-Path $root 'python\python.exe')))
  $ours = @(Get-Process windrop, windrop-engine, windrop-airdrop, windrop-radio, windrop-radio-iwm, windrop-radio-aic, windrop-radio-rtl, windrop-radio-rtw89, windrop-radio-qca, windrop-radio-mt, windrop-radio-mtk, awdld, windrop-service-rs, WinDropService -ErrorAction SilentlyContinue) +
          @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
              try { $byPath -and $_.Path -and $_.Path.StartsWith($root, [StringComparison]::OrdinalIgnoreCase) } catch { $false } })
  # Processes started from elsewhere that name the folder on their command
  # line: airdrop-beacon.ps1's powershell.exe held airdrop\ open (#22).
  $ours += @(Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object {
      $byPath -and $_.ProcessId -ne $PID -and $_.CommandLine -and
      $_.CommandLine.IndexOf($root.TrimEnd(''), [StringComparison]::OrdinalIgnoreCase) -ge 0 } |
    ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue })
  $ours = @($ours | Sort-Object Id -Unique)
  $ours | Stop-Process -Force -ErrorAction SilentlyContinue
  $ours | ForEach-Object { try { $_.WaitForExit(10000) | Out-Null } catch { } }
  $ours
}
Step 'stop an earlier service' {
  $existingSvc = Get-Service $Service -ErrorAction SilentlyContinue
  if ($existingSvc) {
    if ($existingSvc.Status -eq 'Running') { $script:ServiceWasRunning = $true }
    Stop-Service $Service -Force -ErrorAction SilentlyContinue
    # Stop-Service returns before the process is gone; wait for it.
    $deadline = (Get-Date).AddSeconds(20)
    while ((Get-Service $Service).Status -ne 'Stopped' -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 300 }
  }
  Stop-FromTarget | Out-Null
}
$freshLan = $false
if ("$Modules".Trim() -eq 'auto') {
  $hasExistingSvc = [bool](Get-Service $Service -ErrorAction SilentlyContinue)
  $freshLan = Test-FreshLanModules $Target $lanShareOnly $hasExistingSvc $arm64
  $auto = Get-AutoModules $Target
  $Modules = $auto.Spec
  if ($freshLan) { '  modules: new Windows networking install' } else { "  modules: $($auto.Why)" }
}
if ($Modules -eq '*') { $Modules = ($WindropModules | Where-Object { $_ -ne 'appleidplus' }) -join ',' }
if ($lanShareOnly) { $Modules = (Get-LanShareModules $Modules $freshLan) -join ',' }
$moduleSet = Resolve-WindropModules $Modules
"  modules: $(if ($moduleSet.Chosen) { $moduleSet.Chosen -join ', ' } else { '(none)' })"
Step "copy to $Target" {
  New-Item -ItemType Directory -Force $Target | Out-Null
  if ((Get-Item -LiteralPath $Target -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) {
    throw "Refusing reparse point: $Target"
  }
  # Match Program Files permissions even for custom install paths (e.g. C:\windrop)
  # so non-admin users cannot replace binaries executed by WinDropService (SYSTEM),
  # while keeping Users and AppContainer/Explorer read+execute access intact.
  Invoke-NekoIcacls $Target /setowner "*S-1-5-32-544"
  Invoke-NekoIcacls $Target /inheritance:r /grant:r "*S-1-5-18:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-32-545:(OI)(CI)RX" "*S-1-15-2-1:(OI)(CI)RX" "*S-1-15-2-2:(OI)(CI)RX"
  # Explorer and a radio with outstanding I/O can still hold the old image.
  # Rename it before copying; clean up the retired image when it is no longer held.
  Clear-NekoImageBackups $Target
  $shellDll = Join-Path $Target 'windrop-shell.dll'
  Get-NekoPayloadFiles $Target | Where-Object { $_.Extension -ieq '.exe' -or $_.FullName -ieq $shellDll } |
    ForEach-Object {
      if (Move-NekoImageIfLocked $_.FullName) { "    $($_.Name) was in use; moved the old file aside" }
    }
  # An upgrade can also remove the optional MCP bridge.
  $bridge = Join-Path $Target 'windrop-mcp.exe'
  if ($hasUnified -and !(Test-Path -LiteralPath (Join-Path $Source 'windrop-mcp.exe')) -and (Test-Path -LiteralPath $bridge -PathType Leaf)) {
    Remove-Item -LiteralPath $bridge -Force
  }
  # A file can stay locked a moment after its process exits (or a process may
  # have been started again meanwhile): retry, and say who holds it.
  for ($try = 1; ; $try++) {
    try {
      Copy-Item "$Source\*" $Target -Recurse -Force -Exclude @('install.ps1', 'tap-windows.exe', 'shell')
      break
    } catch {
      $held = Stop-FromTarget
      if ($try -ge 5) {
        $who = ($held | ForEach-Object { "$($_.ProcessName) ($($_.Id))" }) -join ', '
        throw "could not copy to $Target after $try tries: $($_.Exception.Message)" +
              $(if ($who) { " Still running from there: $who." } else { '' }) +
              ' Close windrop (tray icon -> Quit) and run the setup again.'
      }
      Start-Sleep -Seconds 2
    }
  }
  # Record module selection only after the explicitly selected Plus dependency is ready.
  $trust = Join-Path $Target 'appleid-plus-trust.ps1'
  $ownedRoot = Join-Path $Target 'appleid-plus-owned-root.txt'
  $hadOwnedRoot = Test-Path -LiteralPath $ownedRoot -PathType Leaf
  $installPlusTrust = $moduleSet.Chosen -contains 'appleidplus' -and ($explicitPlusTrust -or $hadOwnedRoot)
  if ($installPlusTrust) { & $trust -Action Install }
  try {
    $modulesJson = [ordered]@{ modules = @($moduleSet.Chosen) } | ConvertTo-Json -Compress
    [IO.File]::WriteAllText((Join-Path $Target 'modules.json'), $modulesJson, (New-Object Text.UTF8Encoding $false))
  } catch {
    if ($installPlusTrust -and !$hadOwnedRoot) { & $trust -Action Remove }
    throw
  }
  if ($moduleSet.Chosen -notcontains 'appleidplus' -and $hadOwnedRoot) { & $trust -Action Remove }
  if ($lanShareOnly) {
    [IO.File]::WriteAllText((Join-Path $Target 'lan-share-only'), 'Windows networking; AirDrop radio disabled.' + [Environment]::NewLine, (New-Object Text.UTF8Encoding $false))
  } else {
    $marker = Join-Path $Target 'lan-share-only'
    if (Test-Path -LiteralPath $marker -PathType Leaf) { Remove-Item -LiteralPath $marker -Force -ErrorAction Stop }
  }
  # shell\ in the stage holds signtool.exe and its side-by-side SDK DLLs (~5.6 MB)
  # used only while installing below; the client only needs windrop-shell.msix.
  $srcMsix = Join-Path $Source 'shell\windrop-shell.msix'
  $dstShell = Join-Path $Target 'shell'
  $sameRoot = [IO.Path]::GetFullPath($Source).TrimEnd('\') -ieq [IO.Path]::GetFullPath($Target).TrimEnd('\')
  if (Test-Path -LiteralPath $srcMsix) {
    New-Item -ItemType Directory -Force $dstShell | Out-Null
    if (-not $sameRoot) { Copy-Item -LiteralPath $srcMsix -Destination $dstShell -Force }
  }
  if (-not $sameRoot -and (Test-Path -LiteralPath $dstShell)) {
    # Upgrades from earlier versions: remove signtool.exe and its SDK DLLs left in $Target\shell\.
    Get-ChildItem -LiteralPath $dstShell -Force -ErrorAction SilentlyContinue |
      Where-Object { $_.Name -ine 'windrop-shell.msix' } |
      Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
  }
  # Upgrades from earlier versions: the kernel-driver route is gone and the package
  # no longer ships kdriver\; drop the copy an older install left behind.
  if (-not $sameRoot) {
    $kd = Join-Path $Target 'kdriver'
    if (Test-Path -LiteralPath $kd) {
      Remove-Item -LiteralPath $kd -Recurse -Force -ErrorAction SilentlyContinue
    }
  }
  if (-not $sameRoot) { Clear-WindropLegacyPayload $Target $Source }
  # Upgrades from the Python AirDrop engine (before windrop-airdrop.exe): its
  # scripts and the Bluetooth beacon script it started are left over.
  if (((Test-Path -LiteralPath (Join-Path $Source 'windrop-engine.exe')) -or
       (Test-Path -LiteralPath (Join-Path $Source 'windrop-airdrop.exe'))) -and
      -not (Test-Path -LiteralPath (Join-Path $Source 'airdrop'))) {
    $oldEngine = Join-Path $Target 'airdrop'
    if (Test-Path -LiteralPath $oldEngine) { Remove-Item -LiteralPath $oldEngine -Recurse -Force -ErrorAction SilentlyContinue }
    $oldScripts = Join-Path $Target 'scripts'
    Remove-Item -LiteralPath (Join-Path $oldScripts 'airdrop-beacon.ps1') -Force -ErrorAction SilentlyContinue
    if ((Test-Path -LiteralPath $oldScripts) -and -not (Get-ChildItem -LiteralPath $oldScripts -Force -ErrorAction SilentlyContinue)) {
      Remove-Item -LiteralPath $oldScripts -Force -ErrorAction SilentlyContinue
    }
  }
  # Upgrades from single-file builds: remove stale .NET self-extract caches left by earlier versions.
  foreach ($cache in 'C:\Windows\System32\config\systemprofile\AppData\Local\Temp\.net\WinDropService',
                     'C:\Windows\Temp\.net\WinDropService',
                     (Join-Path $env:TEMP '.net\windrop')) {
    if (Test-Path -LiteralPath $cache) {
      Remove-Item -LiteralPath $cache -Recurse -Force -ErrorAction SilentlyContinue
    }
  }
}

if ($lanShareOnly) {
  'Driver'
  '  skipped: Windows retains the adapter. No AirDrop driver or driver certificate is installed.'
  if ($arm64) {
    Step 'clean up confirmed leftover AirDrop driver package and signing certificate' {
      $cleanup = Clear-NekoArm64LeftoverDriver -Arm64 $arm64 -TargetDir $Target -Subject $CertSubject -Stores $TrustStores
      $cleanup.Messages
    }
  }
} else {
'Driver'
# Upgrades just removed the legacy executable. Point an existing service at
# the copied payload before signing can fail, so the recovery trap can start
# it (#666). Do not create, enable or start a service in this step.
$serviceExe = if ($hasUnified) { Join-Path $Target 'windrop-engine.exe' } else { Join-Path $Target 'windrop-service-rs.exe' }
$serviceArgs = if ($hasUnified) { ' service' } else { '' }
Step 'refresh the existing service image path' {
  if (-not (Test-Path -LiteralPath $serviceExe -PathType Leaf)) { throw "Rust service missing: $serviceExe" }
  if (Get-Service $Service -ErrorAction SilentlyContinue) {
    Set-WindropServiceImage $serviceExe $serviceArgs
  }
}
$driver = Join-Path $Target 'driver'
# The WinUSB package for the USB adapters. Optional in the stage: a PCI-only
# installer carries just the register proxy.
$winusbInfObj = Get-ChildItem -LiteralPath $driver -Filter '*_winusb.inf' -ErrorAction SilentlyContinue | Select-Object -First 1
$winusbInf = if ($winusbInfObj) { $winusbInfObj.FullName } else { Join-Path $driver 'windrop_winusb.inf' }
$hasWinusb = Test-Path -LiteralPath $winusbInf
# A PC whose only supported card is the USB adapter cannot run without it.
if (-not $hasWinusb) {
  $usbPresent = [bool]@($pnpAll | Where-Object { "$($_.InstanceId)" -match '^USB\\VID_(?:0DB0&PID_991D|2357&PID_0150|0BDA&PID_C820|0BDA&PID_C811|0BDA&PID_B851|A69C&PID_88DE)(?=&|\\|$)' }).Count
  $pciPresent = [bool]@($pnpAll | Where-Object { (Test-SupportedWifiCard $_) -and "$($_.InstanceId)" -match '^PCI\\' }).Count
  if ($usbPresent -and -not $pciPresent) {
    throw 'The selected USB Wi-Fi adapter needs the WinUSB driver package (driver\*_winusb.inf), which this installer does not carry. Rebuild the installer with scripts\build-installer.ps1.'
  }
}
# signtool.exe with its output captured. Under $ErrorActionPreference = 'Stop',
# Windows PowerShell 5.1 turns a native program's stderr line into a terminating
# error when it is redirected (2>&1), so a verify that merely fails would abort
# the install (#73); here a failure is an exit code to look at.
function Invoke-SignTool([string]$Tool, [string[]]$Arguments) {
  $ErrorActionPreference = 'Continue'
  $output = @(& $Tool @Arguments 2>&1 | ForEach-Object { "$_" })
  [pscustomobject]@{ Exit = $LASTEXITCODE; Output = ($output -join ' ').Trim() }
}
Step 'sign the driver packages (register proxy, WinUSB) with a certificate made and trusted on this PC' {
  Invoke-WindropDriverSigning {
    param($cert)
    # Run signtool from the stage folder so its SDK DLLs do not stay in $Target.
    $signtool = Join-Path $Source 'shell\signtool.exe'
    $driverFiles = @('winawdl_regproxy.cat', 'winawdl_regproxy.dll')
    # WinUSB ships no custom DLL, so only its catalog is signed.
    $winusbCatName = if ($hasWinusb) { [IO.Path]::ChangeExtension([IO.Path]::GetFileName($winusbInf), '.cat') } else { 'windrop_winusb.cat' }
    if ($hasWinusb) { $driverFiles += $winusbCatName }
    foreach ($file in $driverFiles) {
      $full = Join-Path $driver $file
      # Windows 11 25H2 (build 26200.9974+) makes Set-AuthenticodeSignature fail in
      # two ways although signtool.exe signs the same files cleanly (#73): it returns
      # UnknownError 0xC0000225 for the .cat, and for the .dll it throws ("hash
      # algorithm not supported") instead of returning. Both go to signtool.
      $primary = $null
      try {
        $r = Set-AuthenticodeSignature -FilePath $full -Certificate $cert -HashAlgorithm SHA256 -ErrorAction Stop
        if ($r.Status -ne 'Valid' -or $r.SignerCertificate.Thumbprint -ne $cert.Thumbprint) {
          $primary = "$($r.Status): $($r.StatusMessage)"
        }
      } catch {
        $primary = $_.Exception.Message
      }
      if ($null -eq $primary) { continue }
      if (-not (Test-Path -LiteralPath $signtool)) { throw "$file could not be signed: $primary" }
      "    Set-AuthenticodeSignature failed on $file ($primary); retrying with signtool.exe"
      # The failed cmdlet may have left the file half-written: sign the shipped copy.
      $original = Join-Path $Source "driver\$file"
      if ((Test-Path -LiteralPath $original) -and (Resolve-Path -LiteralPath $original).Path -ne (Resolve-Path -LiteralPath $full).Path) {
        Copy-Item -LiteralPath $original -Destination $full -Force
      }
      $st = Invoke-SignTool $signtool @('sign', '/fd', 'SHA256', '/s', 'My', '/sha1', $cert.Thumbprint, $full)
      $stExit = $st.Exit
      $v = Get-AuthenticodeSignature -FilePath $full
      $stVerified = $false
      if ($stExit -eq 0 -and $v.SignerCertificate.Thumbprint -eq $cert.Thumbprint) {
        if ($v.Status -eq 'Valid') {
          $stVerified = $true
        } else {
          if ((Invoke-SignTool $signtool @('verify', '/pa', '/q', $full)).Exit -eq 0) { $stVerified = $true }
        }
      }
      if ($stVerified) { "    $file signed with signtool.exe and verified"; continue }
      throw "$file could not be signed: Set-AuthenticodeSignature=$primary; signtool (exit $stExit, verify=$($v.Status)): $($st.Output)"
    }
    # For the log: the DLL and INF match the signed catalog (pnputil checks it too).
    if (Test-Path -LiteralPath $signtool) {
      $cat = Join-Path $driver 'winawdl_regproxy.cat'
      foreach ($file in 'winawdl_regproxy.dll', 'winawdl_regproxy.inf') {
        $check = Invoke-SignTool $signtool @('verify', '/pa', '/q', '/c', $cat, (Join-Path $driver $file))
        if ($check.Exit -ne 0) { "    note: signtool could not match $file to the catalog (exit $($check.Exit))" }
      }
      if ($hasWinusb) {
        $wcat = Join-Path $driver $winusbCatName
        $check = Invoke-SignTool $signtool @('verify', '/pa', '/q', '/c', $wcat, $winusbInf)
        if ($check.Exit -ne 0) { "    note: signtool could not match $([IO.Path]::GetFileName($winusbInf)) to the catalog (exit $($check.Exit))" }
      }
    }
    # The Explorer menu's sparse package (Windows 11 first level), same certificate.
    # Not fatal: the classic menu under "Show more options" works without it.
    $msix = Join-Path $Target 'shell\windrop-shell.msix'
    # An earlier registration was signed by the certificate just replaced: drop it,
    # each user's client registers the new one at its next start.
    Get-AppxPackage -AllUsers -Name windrop.shell -ErrorAction SilentlyContinue | Remove-AppxPackage -AllUsers -ErrorAction SilentlyContinue
    if ((Test-Path $msix) -and (Test-Path $signtool)) {
      & $signtool sign /q /fd SHA256 /s My /sha1 $cert.Thumbprint $msix
      if ($LASTEXITCODE -ne 0) { "    the Explorer menu package could not be signed ($LASTEXITCODE)" }
    }
  }
}
Step 'add the driver packages to the store (binds nothing)' {
  $pnputil = Get-WindropPnpUtilPath
  # Remove stale winawdl_regproxy packages from earlier installs so repeated upgrades
  # do not accumulate dozens of oemNN.inf copies in DriverStore (#598). Omit /force
  # and /uninstall so any package still bound to an active device is left untouched.
  $staleProxyInfs = @()
  $storeXml = $null
  try { $storeXml = [xml](& $pnputil /enum-drivers /format xml 2>$null | Out-String) } catch { }
  if ($storeXml -and $storeXml.PnpUtil -and $storeXml.PnpUtil.Driver) {
    $staleProxyInfs = @($storeXml.PnpUtil.Driver |
      Where-Object { $_.OriginalName -eq 'winawdl_regproxy.inf' -and $_.ProviderName -eq 'winairdrop project' } |
      ForEach-Object { $_.DriverName })
  } else {
    $staleProxyInfs = @(Get-ChildItem -LiteralPath (Join-Path $env:windir 'INF') -Filter 'oem*.inf' -File -ErrorAction SilentlyContinue |
      Where-Object { -not ($_.Attributes -band [IO.FileAttributes]::ReparsePoint) } |
      Where-Object { $t = Get-Content -LiteralPath $_.FullName -Raw -ErrorAction SilentlyContinue
                     $t -match '(?i)winawdl_regproxy' -and $t -match '(?i)winairdrop project' } |
      ForEach-Object { $_.Name })
  }
  $removedProxyCount = 0
  foreach ($oldInf in $staleProxyInfs) {
    $del = Invoke-SignTool $pnputil @('/delete-driver', $oldInf)
    if ($del.Exit -eq 0) { $removedProxyCount++ }
  }
  if ($removedProxyCount -gt 0) {
    "    removed $removedProxyCount previous winawdl_regproxy package(s) from the driver store"
  }
  & $pnputil /add-driver (Join-Path $driver 'winawdl_regproxy.inf') | Out-Null
  if ($LASTEXITCODE -ne 0) { throw "pnputil could not add the driver ($LASTEXITCODE)" }
  # WinUSB only when the USB adapter is actually present: a PCI-only PC must not
  # carry our USB driver in its store. The service installs it on demand when the
  # USB card is taken (Card.Bind forces the signed INF), so skipping it here loses
  # nothing.
  if ($hasWinusb) {
    $usbPresent = [bool]@($pnpAll | Where-Object { "$($_.InstanceId)" -match '^USB\\VID_(?:0DB0&PID_991D|2357&PID_0150|0BDA&PID_C820|0BDA&PID_C811|0BDA&PID_B851|A69C&PID_88DE)(?=&|\\|$)' }).Count
    if ($usbPresent) {
      & $pnputil /add-driver $winusbInf | Out-Null
      if ($LASTEXITCODE -ne 0) { throw "pnputil could not add the WinUSB driver ($LASTEXITCODE)" }
    }
  }
}

}
'Network'
if ($lanShareOnly) {
  '  TAP adapter skipped: LAN share protocols use the existing Windows network interface.'
  if ($arm64) {
    $tapMarker = Join-Path $env:ProgramData 'windrop\installer-created-tap.guid'
    if (Test-Path -LiteralPath $tapMarker -PathType Leaf) {
      Step 'remove previously created windrop TAP adapter' {
        $tapCleanup = Clear-NekoArm64LeftoverTap -Arm64 $arm64 -SourceDir $Source -TapMarkerPath $tapMarker
        $tapCleanup.Messages
      }
    }
  }
} else {
  Step "windrop's own TAP adapter (DHCP) for Wi-Fi beside AirDrop" {
    try { & "$Source\setup-tap.ps1" -TapSetup "$Source\tap-windows.exe" | Out-Host }
    catch { "    TAP adapter not ready ($($_.Exception.Message)); concurrent mode will fall back to on-demand" }
  }
}
Step 'firewall: AirDrop (link-local), OPPO Share, LocalSend, Quick Share, Huawei and Xiaomi Share (local subnet)' {
  $previousRules = @(Get-WindropFirewallGroup $FirewallGroup)
  Clear-WindropFirewallGroup $FirewallGroup $previousRules {
    param($rule)
    $rule | Remove-NetFirewallRule -ErrorAction Stop
  } {
    Get-WindropFirewallGroup $FirewallGroup
  }
  # Remove explicit Block rules for windrop's executables (commonly left behind
  # when a user clicks Cancel on a Windows Firewall prompt for python.exe; Block
  # always overrides Allow and breaks IPv6 mDNS loopback discovery, #277).
  try {
    $blocked = @(Get-NetFirewallApplicationFilter -ErrorAction SilentlyContinue |
      Where-Object { Test-WindropFirewallProgram $_.Program $Target } |
      ForEach-Object { $_ | Get-NetFirewallRule -ErrorAction SilentlyContinue } |
      Where-Object { "$($_.Action)" -eq 'Block' })
    if ($blocked.Count) {
      $blocked | Remove-NetFirewallRule -ErrorAction SilentlyContinue
      "    removed $($blocked.Count) conflicting Windows Firewall block rule(s) for windrop"
    }
  } catch { }
  if (-not $lanShareOnly) {
    $common = @{ Group = $FirewallGroup; Direction = 'Inbound'; Action = 'Allow'; Profile = 'Any'; RemoteAddress = 'fe80::/64' }
    # Three separated ranges so a 100-port Hyper-V/WinNAT excluded block (#30) cannot cover all of them.
    New-NetFirewallRule @common -DisplayName 'windrop AirDrop receiver' -Protocol TCP -LocalPort '8771-8779', '18771-18779', '28771-28779' | Out-Null
    New-NetFirewallRule @common -DisplayName 'windrop AirDrop discovery' -Protocol UDP -LocalPort 5353 | Out-Null
    foreach ($engineExe in (Join-Path $Target 'windrop-engine.exe'), (Join-Path $Target 'windrop-airdrop.exe')) {
      if (Test-Path -LiteralPath $engineExe) {
        New-NetFirewallRule -Group $FirewallGroup -DisplayName 'windrop AirDrop engine' -Direction Inbound -Action Allow -Profile Any -Program $engineExe -RemoteAddress 'fe80::/64', 'LocalSubnet' | Out-Null
      }
    }
  }
  $lan = @{ Group = $FirewallGroup; Direction = 'Inbound'; Action = 'Allow'; Profile = 'Any'; RemoteAddress = 'LocalSubnet' }
  New-NetFirewallRule @lan -DisplayName 'windrop Android Share' -Protocol TCP -LocalPort '38771-38779' | Out-Null
  New-NetFirewallRule @lan -DisplayName 'windrop Android Share probe' -Protocol UDP -LocalPort '38772-38780' | Out-Null
  # LocalSend (protocol v2): HTTPS server and multicast discovery on 53317.
  New-NetFirewallRule @lan -DisplayName 'windrop LocalSend' -Protocol TCP -LocalPort 53317 | Out-Null
  New-NetFirewallRule @lan -DisplayName 'windrop LocalSend discovery' -Protocol UDP -LocalPort 53317 | Out-Null
  # Quick Share stays opt-in in the UI; the worker binds only a local IPv4 interface.
  New-NetFirewallRule @lan -DisplayName 'windrop Quick Share' -Protocol TCP -LocalPort 53318 | Out-Null
  New-NetFirewallRule @lan -DisplayName 'windrop Quick Share discovery' -Protocol UDP -LocalPort 5353 | Out-Null
  # Huawei Share (experimental, opt-in): CoAP discovery and the worker's receive ports.
  New-NetFirewallRule @lan -DisplayName 'windrop Huawei Share' -Protocol TCP -LocalPort '38790-38819' | Out-Null
  New-NetFirewallRule @lan -DisplayName 'windrop Huawei Share discovery' -Protocol UDP -LocalPort 5684 | Out-Null
  # Xiaomi Share / ShareMe (experimental, opt-in): QR-paired TCP control and file host.
  New-NetFirewallRule @lan -DisplayName 'windrop Xiaomi Share' -Protocol TCP -LocalPort '38181-38200' | Out-Null
  New-NetFirewallRule @lan -DisplayName 'windrop Xiaomi Share discovery' -Protocol UDP -LocalPort 5353 | Out-Null
  # HyperOS phones connect back to a UDP and a TCP port that the worker picks for each transfer (#487).
  foreach ($xiaomiExe in (Join-Path $Target 'windrop-engine.exe'), (Join-Path $Target 'windrop-xiaomi.exe')) {
    if (Test-Path -LiteralPath $xiaomiExe) {
      New-NetFirewallRule @lan -DisplayName 'windrop Xiaomi HyperOS receiver' -Program $xiaomiExe | Out-Null
    }
  }
}


# Never write service.json. Preserve disabled or manual startup choices.
$restoreAuto = Join-Path $LogDir 'lan-share-restore-auto'
if ($lanShareOnly) {
  Step 'leave AirDrop stopped for LAN sharing' {
    $old = Get-Service -Name $Service -ErrorAction SilentlyContinue
    if ($old -and $old.StartType -eq 'Automatic') {
      New-Item -ItemType File -Path $restoreAuto -Force | Out-Null
      Set-Service -Name $Service -StartupType Manual -ErrorAction Stop
    }
  }
} else {
'Service'
Step 'install WinDropService (LocalSystem) and start it if enabled' {
  $binPathValue = "`"$serviceExe`"$serviceArgs"
  if (-not (Get-Service $Service -ErrorAction SilentlyContinue)) {
    New-Service -Name $Service -BinaryPathName $binPathValue -DisplayName 'windrop AirDrop' `
      -Description 'AirDrop on the built-in Wi-Fi card: owns the card while AirDrop is on.' -StartupType Automatic | Out-Null
    sc.exe failure $Service reset= 86400 actions= restart/5000/restart/30000/""/0 | Out-Null
  }
  if (Test-Path -LiteralPath $restoreAuto) {
    if ((Get-Service -Name $Service).StartType -eq 'Manual') {
      Set-Service -Name $Service -StartupType Automatic -ErrorAction Stop
    }
    Remove-Item -LiteralPath $restoreAuto -Force
  }
  # The Wi-Fi recovery script disables this service to keep Windows in control.
  $serviceDisabled = (Get-Service -Name $Service -ErrorAction Stop).StartType -eq 'Disabled'
  if (-not $serviceDisabled) {
    try { Start-Service $Service -ErrorAction Stop }
    catch {
      # It may have been disabled after Get-Service. Suppress only ERROR_SERVICE_DISABLED.
      $cause = $_.Exception
      while ($cause -and $cause -isnot [System.ComponentModel.Win32Exception]) {
        $cause = $cause.InnerException
      }
      if (-not $cause -or $cause.NativeErrorCode -ne 1058) { throw }
      $serviceDisabled = $true
    }
  }
  if ($serviceDisabled) {
    Write-Warning 'WinDropService is disabled. To use AirDrop again, set windrop AirDrop to Automatic and start it in Windows Services.'
  }
}
}
# A manual service may never get a chance to return a proxy after a power loss.
# Run the installed engine once, never the installer or an executable in staging.
Step 'configure one-shot Wi-Fi recovery after an interrupted handoff' {
  $taskName = 'WinDrop-WiFi-Recovery'
  if ($lanShareOnly) {
    if (Get-ScheduledTask -TaskName $taskName -TaskPath '\' -ErrorAction SilentlyContinue) {
      Unregister-ScheduledTask -TaskName $taskName -TaskPath '\' -Confirm:$false -ErrorAction Stop
    }
  } else {
    $arguments = ($serviceArgs.Trim() + ' --recover-orphan').Trim()
    $action = New-ScheduledTaskAction -Execute $serviceExe -Argument $arguments
    $trigger = New-ScheduledTaskTrigger -AtStartup
    $trigger.Delay = 'PT30S'
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 5) -MultipleInstances IgnoreNew
    Register-ScheduledTask -TaskName $taskName -TaskPath '\' -Action $action -Trigger $trigger -Settings $settings -User 'SYSTEM' -RunLevel Highest -Force -ErrorAction Stop | Out-Null
  }
}
if ($DryRun) { 'Dry run: nothing was changed.' } else { 'windrop is installed.'; Stop-Transcript | Out-Null }
exit 0
