# SPDX-License-Identifier: GPL-2.0-only
# GitHub Actions: mocks only. Never enumerate or modify runner adapters.
$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot '..\rust\crates\windrop-service\src\adapter_properties.ps1'
$env:ND_PNP = 'PCI\VEN_8086&DEV_2725\2'
$env:ND_PROPERTIES = Join-Path $env:TEMP ("nd-" + [guid]::NewGuid() + '.json')
$env:ND_RESTORE = ''
$global:ndTestChanges = @()
function Get-NetAdapter {
    param([switch]$IncludeHidden)
    [pscustomobject]@{ Name='Wi-Fi'; PnPDeviceID='PCI\VEN_8086&DEV_2725\1'; Status='Up' }
    [pscustomobject]@{ Name='Wi-Fi 2'; PnPDeviceID='PCI\VEN_8086&DEV_2725\2'; Status='Disconnected' }
}
function Get-NetAdapterAdvancedProperty {
    param($Name,[switch]$AllProperties,[switch]$IncludeHidden)
    if ($Name -ne 'Wi-Fi 2') { throw 'selected wrong device' }
    [pscustomobject]@{ Name=$Name; DisplayName='Roaming'; RegistryKeyword='Roam'; RegistryValue=@('3') }
    [pscustomobject]@{ Name=$Name; DisplayName=''; RegistryKeyword='NetworkAddress'; RegistryValue=@('001122334455') }
}
function Set-NetAdapterAdvancedProperty {
    param($InputObject,$RegistryValue,[switch]$NoRestart)
    if (!$NoRestart -or $InputObject.Name -ne 'Wi-Fi 2') { throw 'unexpected adapter restart or target' }
    $global:ndTestChanges += "$($InputObject.RegistryKeyword)=$RegistryValue"
}
try {
    $rows = @((& $script) | ConvertFrom-Json)
    if ($rows.Count -eq 1 -and $rows[0] -is [array]) { $rows = $rows[0] }
    if ($rows.Count -ne 2) { throw 'incomplete adapter snapshot' }
    $rows[0].Value = @('5')
    $rows += [pscustomobject]@{ Key='Unsupported'; Value=@('1') }
    ConvertTo-Json -InputObject $rows -Depth 4 | Set-Content -LiteralPath $env:ND_PROPERTIES -Encoding UTF8
    $env:ND_RESTORE = '1'
    & $script
    if (($global:ndTestChanges -join ',') -ne 'Roam=5') { throw 'unexpected property writes' }
    $env:ND_PNP = 'missing'
    $rejected = $false
    try { & $script } catch { $rejected = $true }
    if (!$rejected) { throw 'missing adapter not rejected' }
    'PASS: same-model adapter isolation, property diff, missing device'
} finally {
    Remove-Item -LiteralPath $env:ND_PROPERTIES -ErrorAction SilentlyContinue
}
