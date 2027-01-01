# Builds the Qualcomm WCN7850 (FastConnect 7800, PCI 17CB:1107) user-mode radio daemon
# and offline self-test into build\qcaradio, then stages the firmware and its notice.
# Links statically against the MSVC runtime (/MT).
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\toolchain.ps1"

$repo = Split-Path $PSScriptRoot -Parent
$tools = Initialize-Toolchain
$src = Join-Path $repo 'qcaradio'
$fwSource = Join-Path $repo 'third_party\linux-firmware-wcn7850'
$fwFiles = 'amss.bin', 'm3.bin', 'board-2.bin'
foreach ($file in $fwFiles) {
  if (-not (Test-Path -LiteralPath (Join-Path $fwSource $file) -PathType Leaf)) {
    throw "$file missing in $fwSource. Run scripts\fetch-deps.ps1 -QcaOnly first."
  }
}
if (-not (Test-Path (Join-Path $src 'CMakeLists.txt'))) {
  throw "qcaradio sources missing at $src."
}

$build = Join-Path $repo 'build\qcaradio'
& $tools.CMake -S $src -B $build -G Ninja `
  "-DCMAKE_MAKE_PROGRAM=$($tools.Ninja)" `
  "-DCMAKE_C_COMPILER=$($tools.Cl)" `
  "-DCMAKE_CXX_COMPILER=$($tools.Cl)" `
  -DCMAKE_BUILD_TYPE=Release `
  -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded
if ($LASTEXITCODE -ne 0) { throw "cmake configure failed ($LASTEXITCODE)" }

& $tools.CMake --build $build
if ($LASTEXITCODE -ne 0) { throw "build failed ($LASTEXITCODE)" }

$selftest = Join-Path $build 'qcaradio_selftest.exe'
if (-not (Test-Path $selftest)) { throw "expected self-test missing: $selftest" }
& $selftest
if ($LASTEXITCODE -ne 0) { throw 'qcaradio offline self-test (synthetic) failed' }
& $selftest --fw-dir $fwSource
if ($LASTEXITCODE -ne 0) { throw 'qcaradio self-test (--fw-dir) failed' }

$radio = Join-Path $build 'windrop-radio-qca.exe'
if (-not (Test-Path $radio)) { throw "expected daemon missing: $radio" }

$fwDest = Join-Path $build 'firmware'
New-Item -ItemType Directory -Force $fwDest | Out-Null
foreach ($file in $fwFiles) {
  Copy-Item -LiteralPath (Join-Path $fwSource $file) -Destination $fwDest -Force
}
if (Test-Path -LiteralPath (Join-Path $fwSource 'Notice.txt') -PathType Leaf) {
  Copy-Item -LiteralPath (Join-Path $fwSource 'Notice.txt') -Destination (Join-Path $fwDest 'LICENCE.qca_wcn7850.txt') -Force
}
Get-ChildItem $build -Filter *.exe | Select-Object Name, Length
