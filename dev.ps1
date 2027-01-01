# SPDX-License-Identifier: GPL-2.0-only
[CmdletBinding()]
param(
    [Parameter(Position=0)]
    [ValidateSet('doctor','card','plan','check','sync','test','status','handoff','build','setup','new')]
    [string]$Action = 'doctor',
    [Parameter(Position=1)][string]$Value
)
$ErrorActionPreference = 'Stop'
$targets = @{ intel='build-radio.ps1'; mt='build-radio-mt.ps1'; mtk='build-radio-mtk.ps1'
              rtl='build-radio-rtl.ps1'; rtw89='build-radio-rtw89.ps1'; iwm='build-radio-iwm.ps1'; qca='build-radio-qca.ps1'; aic='build-radio-aic.ps1' }
$env:PYTHONUTF8 = '1'
$lab = Join-Path $PSScriptRoot 'scripts\card_lab.py'
function Run-Lab([string[]]$Argv) {
    & python -B $lab @Argv
    if ($LASTEXITCODE) { throw "Adapter lab failed ($LASTEXITCODE)" }
}
if ($Action -eq 'doctor') {
    foreach($name in 'python','git','cmake','ninja','rustc','cargo','dotnet','gh','iscc') {
        $app = Get-Command "$name.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($app) { "$name : $($app.Source)" } else { "$name : not on PATH" }
    }
    $vs = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $found = if(Test-Path $vs){ & $vs -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath }
    if($found) {"MSVC x64: $found"} else {'MSVC x64: not detected via vswhere'}
    $sdk = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\Include\*\um\Windows.h" -ErrorAction SilentlyContinue
    "Windows SDK headers: $($sdk.Count)"
    'Assessment: Python 3.10+ only. Radio build: MSVC, Windows SDK, CMake, Ninja, pinned sources. Rust parity: use CI. Installer tools not needed for assessment.'
    return
}
if ($Action -in 'setup','build') {
    if (!$Value -or !$targets.ContainsKey($Value)) { throw 'Select aic, intel, iwm, mt, mtk, qca, rtl or rtw89' }
    if ($Action -eq 'setup') {
        $fetch = Join-Path $PSScriptRoot 'scripts\fetch-deps.ps1'
        if ($Value -eq 'rtw89') { & $fetch -Rtw89Only } elseif ($Value -eq 'iwm') { & $fetch -IwmOnly } elseif ($Value -eq 'qca') { & $fetch -QcaOnly } elseif ($Value -eq 'aic') { & $fetch -AicOnly } else { & $fetch }
    } else {
        & (Join-Path "$PSScriptRoot\scripts" $targets[$Value])
    }
    if ($LASTEXITCODE) { throw "Backend $Action failed: $LASTEXITCODE" }
    return
}
if ($Action -eq 'card' -and !$Value) {
    $adapters = @(Get-CimInstance Win32_NetworkAdapter | Where-Object {
        $_.PNPDeviceID -match '^(PCI|USB)\\' -and ($_.PhysicalAdapter -or $_.Name -match 'Wi-Fi|Wireless|802\.11')
    })
    "Windows: $([Environment]::OSVersion.Version) | physical adapters (may include Ethernet)"
    foreach ($a in $adapters) {
        $hw = (Get-PnpDeviceProperty -InstanceId $a.PNPDeviceID -KeyName DEVPKEY_Device_HardwareIds -ErrorAction SilentlyContinue).Data | Select-Object -First 1
        if (!$hw) { continue }
        "$($a.Name) : $hw"
        try { Run-Lab @('card',$hw) } catch { Write-Warning 'Check the first complete hardware ID in Device Manager.' }
    }
    if (!$adapters.Count) { 'No physical NIC reported. Pass a full hardware ID from Device Manager.' }
    return
}
if ($Action -eq 'test') {
    Run-Lab @('check')
    & python -B (Join-Path $PSScriptRoot 'scripts\test_card_lab.py')
    if ($LASTEXITCODE) { throw 'Offline tests failed' }
    & python -B (Join-Path $PSScriptRoot 'scripts\test_guaxe54_trial.py')
    if ($LASTEXITCODE) { throw 'GUAXE54 trial tests failed' }
    return
}
if ($Action -eq 'plan') { $Action = 'card' }
if ($Value) { Run-Lab @($Action,$Value) } else { Run-Lab @($Action) }
