#Requires -RunAsAdministrator
# Hands Qualcomm WCN7850 (PCI\VEN_17CB&DEV_1107) back to Qualcomm's qcwlan driver:
# removes the winawdl_regproxy driver package and cleans up the local trust entry.
# Note: if Stage 3 firmware left the chip wedged, fully shut down and cut PSU power
# for 30-60 s so the card re-enters a clean cold state before booting back.
param([switch]$RemoveSigningKey)
$ErrorActionPreference = 'Stop'

$qcaRoot = Split-Path $PSScriptRoot -Parent
$repoRoot = Split-Path $qcaRoot -Parent
. "$repoRoot\scripts\driver-settings.ps1"

function Show-Wcn7850Driver {
  $card = Get-PnpDevice -PresentOnly |
    Where-Object { $_.InstanceId -like 'PCI\VEN_17CB&DEV_1107*' } |
    Select-Object -First 1
  if (-not $card) { 'No Qualcomm WCN7850 found.'; return }
  $service = (Get-PnpDeviceProperty -InstanceId $card.InstanceId -KeyName DEVPKEY_Device_Service).Data
  $drivInf = (Get-PnpDeviceProperty -InstanceId $card.InstanceId -KeyName DEVPKEY_Device_DriverInfPath).Data
  "Wi-Fi card: $($card.FriendlyName)"
  "  status $($card.Status), problem code $($card.ConfigManagerErrorCode)"
  "  service $service, driver package $drivInf"
}

'Before:'
Show-Wcn7850Driver

foreach ($package in Get-PublishedPackages) {
  pnputil /delete-driver $package /uninstall /force
}
pnputil /scan-devices | Out-Null

$cardAfter = Get-PnpDevice -PresentOnly |
  Where-Object { $_.InstanceId -like 'PCI\VEN_17CB&DEV_1107*' } |
  Select-Object -First 1
if ($cardAfter -and $cardAfter.ConfigManagerErrorCode -ne 0) {
  Write-Host "WCN7850 reported problem code $($cardAfter.ConfigManagerErrorCode); restarting device once..."
  pnputil /restart-device $cardAfter.InstanceId
  Start-Sleep -Seconds 2
}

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
Show-Wcn7850Driver
