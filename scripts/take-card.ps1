#Requires -RunAsAdministrator
# Gives the Wi-Fi card to windrop's driver so the radio daemon can drive it:
# the Intel PCIe card or the experimental Realtek RTL8821CE to the register proxy,
# the USB adapter to WinUSB.
# WINDOWS LOSES WI-FI while the card is taken: have a cable or USB tethering
# up first. give-card.ps1 hands the card back to the vendor's driver.
# From winawdl's install-driver.ps1.
param([switch]$Force)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\toolchain.ps1"
. "$PSScriptRoot\driver-settings.ps1"

# Each supported card that is present, with the package that binds it.
$takes = @()
$intelHw = Get-WifiCardHardwareId
if ($intelHw) { $takes += @{ Settings = $DriverSettings; HardwareId = $intelHw; Show = 'Show-WifiCardDriver' } }
$usbHw = Get-WinUsbCardHardwareId
# A power cycle while the card is taken leaves the adapter in Realtek driver-CD
# mode (no vendor driver to switch it); eject the CD back to the Wi-Fi function.
if (-not $usbHw -and (Switch-RealtekCdMode)) { $usbHw = Get-WinUsbCardHardwareId }
if ($usbHw) { $takes += @{ Settings = $WinUsbSettings; HardwareId = $usbHw; Show = 'Show-WinUsbCardDriver' } }
if (-not $takes.Count) { throw 'No supported Wi-Fi card found (Intel PCIe, Realtek RTL8821CE PCIe, or a supported Realtek USB adapter: TP-Link RTL8832CU, Realtek RTL8821CU).' }
if (-not (Test-OtherNetwork) -and -not $Force) {
  throw ('No other network connection is up. Taking the card turns Wi-Fi off; ' +
         'plug in a cable or USB tethering first, or pass -Force.')
}

$tools = Initialize-Toolchain
foreach ($take in $takes) {
  $settings = $take.Settings
  $package = $settings.PackageDir
  $inf = Join-Path $package $settings.InfName
  $certFile = Join-Path $package $settings.CertFile
  if (-not (Test-Path $certFile)) { throw 'Run scripts\package-driver.ps1 first.' }

  'Before:'
  & $take.Show

  foreach ($store in $settings.TrustStores) {
    Import-Certificate -FilePath $certFile -CertStoreLocation "Cert:\LocalMachine\$store" | Out-Null
  }
  pnputil /add-driver $inf
  if ($LASTEXITCODE -ne 0) { throw "pnputil could not add the package ($LASTEXITCODE)" }

  # The vendor's driver ranks higher, so the switch has to be forced.
  & $tools.DevCon update $inf $take.HardwareId
  $devconExit = $LASTEXITCODE

  'After:'
  & $take.Show
  if ($devconExit -eq 1) { 'devcon reports that a reboot is needed.' }
  if ($devconExit -gt 1) { throw "devcon could not bind the driver ($devconExit)" }
}
