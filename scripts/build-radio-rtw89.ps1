# Builds the Realtek RTL8922AE probe, radio daemon and offline self-test
# into build\rtw89radio, then stages the firmware and its license.
# Links statically against the MSVC runtime (/MT).
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\toolchain.ps1"

$repo = Split-Path $PSScriptRoot -Parent
$tools = Initialize-Toolchain
$src = Join-Path $repo 'rtw89radio'
$fwSource = Join-Path $repo 'third_party\linux-firmware-rtw8922a'
$fwFiles = 'rtw8922a_fw.bin', 'rtw8922a_fw-1.bin', 'rtw8922a_fw-2.bin',
           'rtw8922a_fw-3.bin', 'rtw8922a_fw-4.bin', 'LICENCE.rtlwifi_firmware.txt'
foreach ($file in $fwFiles) {
  if (-not (Test-Path -LiteralPath (Join-Path $fwSource $file) -PathType Leaf)) {
    throw "$file missing in $fwSource. Stage the pinned files listed in docs\RTL8922AE.md."
  }
}
if (-not (Test-Path (Join-Path $src 'CMakeLists.txt'))) {
  throw "rtw89radio sources missing at $src."
}

$build = Join-Path $repo 'build\rtw89radio'
& $tools.CMake -S $src -B $build -G Ninja `
  "-DCMAKE_MAKE_PROGRAM=$($tools.Ninja)" `
  "-DCMAKE_CXX_COMPILER=$($tools.Cl)" `
  -DCMAKE_BUILD_TYPE=Release `
  -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded
if ($LASTEXITCODE -ne 0) { throw "cmake configure failed ($LASTEXITCODE)" }

& $tools.CMake --build $build
if ($LASTEXITCODE -ne 0) { throw "build failed ($LASTEXITCODE)" }

$selftest = Join-Path $build 'rtw89_selftest.exe'
if (-not (Test-Path $selftest)) { throw "expected self-test missing: $selftest" }
& $selftest --fw-dir $fwSource
if ($LASTEXITCODE -ne 0) { throw 'rtw89 self-test failed' }

$probe = Join-Path $build 'rtw89probe.exe'
if (-not (Test-Path $probe)) { throw "expected probe missing: $probe" }
$radio = Join-Path $build 'windrop-radio-rtw89.exe'
if (-not (Test-Path $radio)) { throw "expected daemon missing: $radio" }

$fwDest = Join-Path $build 'firmware'
New-Item -ItemType Directory -Force $fwDest | Out-Null
foreach ($file in $fwFiles) {
  Copy-Item -LiteralPath (Join-Path $fwSource $file) -Destination $fwDest -Force
}
Get-ChildItem $build -Filter *.exe | Select-Object Name, Length
