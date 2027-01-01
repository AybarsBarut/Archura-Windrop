#Requires -RunAsAdministrator
# Temporarily binds Qualcomm WCN7850 (PCI\VEN_17CB&DEV_1107) to the staged UMDF
# winawdl_regproxy driver for Stage 3 bring-up.
# Secure Boot stays ON and testsigning stays OFF (UMDF 2 user-mode driver).
# WINDOWS LOSES WI-FI while bound: keep Ethernet up first. Use give-wcn7850.ps1 to restore.
param(
  [string]$PackageDir = '',
  [switch]$Force
)
$ErrorActionPreference = 'Stop'

$qcaRoot = Split-Path $PSScriptRoot -Parent
$repoRoot = Split-Path $qcaRoot -Parent
. "$repoRoot\scripts\toolchain.ps1"
. "$repoRoot\scripts\driver-settings.ps1"

if (-not $PackageDir) { $PackageDir = $DriverSettings.PackageDir }
$inf = Join-Path $PackageDir $DriverSettings.InfName
$certFile = Join-Path $PackageDir $DriverSettings.CertFile
if (-not (Test-Path -LiteralPath $inf) -or -not (Test-Path -LiteralPath $certFile)) {
  throw "Run scripts\package-driver.ps1 first ($PackageDir)."
}

$card = Get-PnpDevice -PresentOnly |
  Where-Object { $_.InstanceId -like 'PCI\VEN_17CB&DEV_1107*' } |
  Select-Object -First 1
if (-not $card) { throw 'No Qualcomm WCN7850 (PCI\VEN_17CB&DEV_1107) found.' }
$hardwareId = ($card.InstanceId -split '&SUBSYS')[0]

$others = Get-NetAdapter -Physical -ErrorAction SilentlyContinue |
  Where-Object { $_.Status -eq 'Up' -and $_.PnPDeviceID -ne $card.InstanceId }
if (-not $others -and -not $Force) {
  throw 'No other physical network connection is up. Plug in Ethernet first or pass -Force.'
}

function Show-Wcn7850Driver($dev) {
  $cur = Get-PnpDevice -InstanceId $dev.InstanceId
  $service = (Get-PnpDeviceProperty -InstanceId $cur.InstanceId -KeyName DEVPKEY_Device_Service).Data
  $drivInf = (Get-PnpDeviceProperty -InstanceId $cur.InstanceId -KeyName DEVPKEY_Device_DriverInfPath).Data
  "Wi-Fi card: $($cur.FriendlyName)"
  "  status $($cur.Status), problem code $($cur.ConfigManagerErrorCode)"
  "  service $service, driver package $drivInf"
}

'Before:'
Show-Wcn7850Driver $card

foreach ($store in $DriverSettings.TrustStores) {
  Import-Certificate -FilePath $certFile -CertStoreLocation "Cert:\LocalMachine\$store" | Out-Null
}
pnputil /add-driver $inf
if ($LASTEXITCODE -ne 0) { throw "pnputil could not add the package ($LASTEXITCODE)" }

$tools = Initialize-Toolchain -UmdfVersion '2.31'
if (-not $tools.DevCon -or -not (Test-Path -LiteralPath $tools.DevCon)) {
  throw "devcon.exe not found in WDK toolchain: $($tools.DevCon)"
}
& $tools.DevCon update $inf $hardwareId
$devconExit = $LASTEXITCODE

'After:'
Show-Wcn7850Driver $card
if ($devconExit -eq 1) { 'devcon reports that a reboot is needed.' }
if ($devconExit -gt 1) { throw "devcon could not bind the driver ($devconExit)" }
