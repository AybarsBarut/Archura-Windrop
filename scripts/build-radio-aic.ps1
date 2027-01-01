# Builds the AICSemi / UGREEN AIC8800DC (USB A69C:88DE) probe, radio daemon
# and offline self-test into build\aicradio, then stages the pinned U02 firmware.
# Links statically against the MSVC runtime (/MT).
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\toolchain.ps1"

$repo = Split-Path $PSScriptRoot -Parent
$tools = Initialize-Toolchain
$src = Join-Path $repo 'aicradio'
$fwSource = Join-Path $repo 'third_party\aic8800dc-firmware'
$fwFiles = 'fmacfw_patch_8800dc_u02.bin', 'fmacfw_patch_tbl_8800dc_u02.bin', 'fmacfw_calib_8800dc_u02.bin'
foreach ($file in $fwFiles) {
  if (-not (Test-Path -LiteralPath (Join-Path $fwSource $file) -PathType Leaf)) {
    throw "$file missing in $fwSource. Run scripts\fetch-deps.ps1 -AicOnly first."
  }
}
if (-not (Test-Path (Join-Path $src 'CMakeLists.txt'))) {
  throw "aicradio sources missing at $src."
}

$build = Join-Path $repo 'build\aicradio'
& $tools.CMake -S $src -B $build -G Ninja `
  "-DCMAKE_MAKE_PROGRAM=$($tools.Ninja)" `
  "-DCMAKE_CXX_COMPILER=$($tools.Cl)" `
  -DCMAKE_BUILD_TYPE=Release `
  -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded
if ($LASTEXITCODE -ne 0) { throw "cmake configure failed ($LASTEXITCODE)" }

& $tools.CMake --build $build --target windrop-radio-aic aic8800dc_probe aic8800dc_selftest
if ($LASTEXITCODE -ne 0) { throw "build failed ($LASTEXITCODE)" }

$selftest = Join-Path $build 'aic8800dc_selftest.exe'
if (-not (Test-Path $selftest)) { throw "expected self-test missing: $selftest" }
& $selftest --fw-dir $fwSource
if ($LASTEXITCODE -ne 0) { throw 'aic8800dc self-test failed' }

$radio = Join-Path $build 'windrop-radio-aic.exe'
if (-not (Test-Path $radio)) { throw "expected daemon missing: $radio" }
& $radio --self-test
if ($LASTEXITCODE -ne 0) { throw 'windrop-radio-aic --self-test failed' }

$probe = Join-Path $build 'aic8800dc_probe.exe'
if (-not (Test-Path $probe)) { throw "expected probe missing: $probe" }

$fwDest = Join-Path $build 'firmware'
New-Item -ItemType Directory -Force $fwDest | Out-Null
foreach ($file in $fwFiles) {
  Copy-Item -LiteralPath (Join-Path $fwSource $file) -Destination $fwDest -Force
}
Get-ChildItem $build -Filter *.exe | Select-Object Name, Length
