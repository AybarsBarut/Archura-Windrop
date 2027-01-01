#Requires -RunAsAdministrator
# Hands the Realtek RTL8922AE Wi-Fi card back to Realtek's Windows driver:
# removes the register-proxy driver package (so Windows rebinds the vendor
# driver) and removes the local test certificate trust.
param([switch]$RemoveSigningKey)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
. "$repoRoot\scripts\driver-settings.ps1"

function Show-Rtl8922Driver {
  $card = Get-PnpDevice -PresentOnly |
    Where-Object { $_.InstanceId -like 'PCI\VEN_10EC&DEV_8922*' } |
    Select-Object -First 1
  if (-not $card) { 'No Realtek RTL8922AE found.'; return }
  $service = (Get-PnpDeviceProperty -InstanceId $card.InstanceId -KeyName DEVPKEY_Device_Service).Data
  $drivInf = (Get-PnpDeviceProperty -InstanceId $card.InstanceId -KeyName DEVPKEY_Device_DriverInfPath).Data
  "Wi-Fi card: $($card.FriendlyName)"
  "  status $($card.Status), problem code $($card.ConfigManagerErrorCode)"
  "  service $service, driver package $drivInf"
}

'Before:'
Show-Rtl8922Driver

foreach ($package in Get-PublishedPackages) {
  pnputil /delete-driver $package /uninstall /force
}
pnputil /scan-devices | Out-Null

$trusted = foreach ($store in $DriverSettings.TrustStores) {
  Get-ChildItem "Cert:\LocalMachine\$store" |
    Where-Object { $_.Subject -eq $DriverSettings.CertSubject }
}
$trusted | Remove-Item

if ($RemoveSigningKey) {
  Get-ChildItem Cert:\CurrentUser\My |
    Where-Object { $_.Subject -eq $DriverSettings.CertSubject } |
    Remove-Item -DeleteKey
}

'After:'
Show-Rtl8922Driver
