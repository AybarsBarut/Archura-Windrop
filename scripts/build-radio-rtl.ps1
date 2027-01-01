# Builds the Realtek RTL8852CE user-mode radio daemon (winawdl_radio.exe,
# backed by raph559/devourer) into build\rtlradio and runs its offline unit
# tests. Links statically against MSVC runtime (/MT) and vcpkg x64-windows-static
# so the target PC needs neither vcruntime140.dll nor libusb-1.0.dll.
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\toolchain.ps1"

$repo = Split-Path $PSScriptRoot -Parent
$tools = Initialize-Toolchain
$winawdl = Join-Path $repo 'third_party\winawdl'
$radioSrc = Join-Path $winawdl 'radio'
$devourerSrc = Join-Path $winawdl 'upstream\devourer'

if (-not (Test-Path (Join-Path $radioSrc 'CMakeLists.txt'))) {
  throw "winawdl radio sources missing at $radioSrc`: run scripts\fetch-deps.ps1 first."
}
if (-not (Test-Path (Join-Path $devourerSrc 'CMakeLists.txt'))) {
  throw "devourer sources missing at $devourerSrc`: run scripts\fetch-deps.ps1 first."
}

# windrop's change to the radio: it reports the phone's 5 GHz AWDL channel (#32).
& python -I "$PSScriptRoot\patch-radio-rtl.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL radio patch failed' }

# Kestrel USB transport (--usb vid:pid) and the TP-Link RTL8832CU id.
& python -I "$PSScriptRoot\patch-radio-usb.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL USB radio patch failed' }

# RTL8822CE (10EC:C822): the die's own bring-up on the same 88xx ring plane (#437).
# Runs after them: it edits files the two patches above also touch.
& python -I "$PSScriptRoot\patch-radio-c822.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL8822CE patch failed' }

# Windows 10 has no AllocateUserPhysicalPages2 (#497). After the patch above,
# which finds its places by line number.
& python -I "$PSScriptRoot\patch-radio-win10.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL Windows 10 patch failed' }

# RTL8821CU (0BDA:C820): Jaguar2 C8821C over USB, plus the 8821CU bring-up fixes
# this project's DropBridge work found in devourer (DLFW poll budget, power tracking).
& python -I "$PSScriptRoot\patch-radio-8821cu.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL8821CU patch failed' }

# RTL8821CE (10EC:C821): Jaguar2/8821C PCIe over the same 88xx Windows regproxy
# plane. Last, because it edits files the 8822C and 8821CU patches also touch.
& python -I "$PSScriptRoot\patch-radio-c821.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL8821CE patch failed' }

# RTL8821CU throughput: decline unsupported receive BA, limit futile DELBA
# renewals, and use 62 hardware retries for the high-throughput VHT rate.
& python -I "$PSScriptRoot\patch-radio-8821cu-throughput.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL8821CU throughput patch failed' }

# RTL8851BU (0BDA:B851): first USB bring-up. Its own cut-selected firmware is
# extracted into devourer's ignored HAL tree; MAC/PHY fallback limits are
# documented in docs/RTL8851BU.md. Keep this last: it extends the patched
# Kestrel variant and USB radio dispatch.
& "$PSScriptRoot\fetch-rtl8851b-fw.ps1"
& python -I "$PSScriptRoot\patch-radio-8851bu.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL8851BU bring-up patch failed' }

# RTL8851BU shares its single antenna between Wi-Fi and the Windows Bluetooth
# function. Restore the vendor's RTK_MODE + INNER PTA state instead of the
# inherited Wi-Fi-only antenna pin; otherwise BLE waits until AirDrop stops.
& python -I "$PSScriptRoot\patch-radio-8851bu-coex.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL8851BU coexistence patch failed' }

# RTL8851BU has its own complete CCTL table defaults (rates, path maps,
# response reference and 16-us nominal padding). The inherited partial 8852B
# update leaves those fields zero; complete them before role creation.
& python -I "$PSScriptRoot\patch-radio-8851bu-cctl.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL8851BU CCTL patch failed' }

# RTL8851BU's vendor descriptor path fills the WD checksum in dword4[15:0].
& python -I "$PSScriptRoot\patch-radio-8851bu-txdesc.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL8851BU TX descriptor patch failed' }

# RTL8851B owns its scheduler pause bitmap in firmware once FWDL is ready;
# use the vendor hw_sch_tx_en_h2c_pkt update so queued frames egress.
& python -I "$PSScriptRoot\patch-radio-8851bu-tx-scheduler.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL8851BU TX scheduler patch failed' }

# RTL8851BU runtime fixes proven on hardware: its own USB2 DLE/HFC page
# quotas, BTCCA gate release, USR_TX_RPT done_ack semantics, 1SS 6M/QoS
# unicast, and a bounded USB TX backlog wait.
& python -I "$PSScriptRoot\patch-radio-8851bu-runtime.py" $winawdl
if ($LASTEXITCODE -ne 0) { throw 'RTL8851BU runtime patch failed' }

$vcpkgCandidates = New-Object System.Collections.Generic.List[string]
foreach ($c in $env:VCPKG_ROOT, $env:VCPKG_INSTALLATION_ROOT, 'C:\vcpkg') {
  if ($c) { $vcpkgCandidates.Add($c) }
}
if ($tools.VsRoot) {
  $vcpkgCandidates.Add((Join-Path $tools.VsRoot 'VC\vcpkg'))
}
foreach ($pf in $env:ProgramFiles, ${env:ProgramFiles(x86)}) {
  if (-not $pf) { continue }
  foreach ($edition in 'Enterprise', 'Professional', 'Community', 'BuildTools') {
    $vcpkgCandidates.Add((Join-Path $pf "Microsoft Visual Studio\2022\$edition\VC\vcpkg"))
  }
}

$vcpkgRoot = $null
foreach ($c in $vcpkgCandidates) {
  if ((Test-Path (Join-Path $c 'vcpkg.exe')) -and (Test-Path (Join-Path $c 'scripts\buildsystems\vcpkg.cmake'))) {
    $vcpkgRoot = $c
    break
  }
}
if (-not $vcpkgRoot) {
  throw "vcpkg not found (need vcpkg.exe and scripts\buildsystems\vcpkg.cmake). Checked: $($vcpkgCandidates -join ', ')"
}
$env:VCPKG_ROOT = $vcpkgRoot

# A stale VCPKG_DEFAULT_BINARY_CACHE (pointing at a directory that no longer
# exists) fails vcpkg install outright. Fall back to a build-local cache.
if ($env:VCPKG_DEFAULT_BINARY_CACHE -and
    -not (Test-Path $env:VCPKG_DEFAULT_BINARY_CACHE)) {
  Write-Warning "VCPKG_DEFAULT_BINARY_CACHE '$env:VCPKG_DEFAULT_BINARY_CACHE' does not exist; using a build-local cache."
  $env:VCPKG_DEFAULT_BINARY_CACHE = Join-Path $repo 'build\vcpkg-archives'
  New-Item -ItemType Directory -Force $env:VCPKG_DEFAULT_BINARY_CACHE | Out-Null
}

$build = Join-Path $repo 'build\rtlradio'
& $tools.CMake -S $radioSrc -B $build -G Ninja `
  "-DCMAKE_MAKE_PROGRAM=$($tools.Ninja)" `
  "-DCMAKE_C_COMPILER=$($tools.Cl)" `
  "-DCMAKE_CXX_COMPILER=$($tools.Cl)" `
  -DCMAKE_BUILD_TYPE=Release `
  "-DCMAKE_TOOLCHAIN_FILE=$vcpkgRoot\scripts\buildsystems\vcpkg.cmake" `
  "-DVCPKG_MANIFEST_DIR=$winawdl\deps" `
  -DVCPKG_TARGET_TRIPLET=x64-windows-static `
  -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded
if ($LASTEXITCODE -ne 0) { throw "cmake configure failed ($LASTEXITCODE)" }

& $tools.CMake --build $build --target winawdl_radio block_ack_test reorder_buffer_test outgoing_session_test dma_address_test
if ($LASTEXITCODE -ne 0) { throw "build failed ($LASTEXITCODE)" }

foreach ($test in 'block_ack_test.exe', 'reorder_buffer_test.exe', 'outgoing_session_test.exe', 'dma_address_test.exe') {
  & (Join-Path $build $test)
  if ($LASTEXITCODE -ne 0) { throw "$test failed ($LASTEXITCODE)" }
}

$exe = Join-Path $build 'winawdl_radio.exe'
if (-not (Test-Path $exe)) { throw "expected binary missing: $exe" }
Get-ChildItem $build -Filter *.exe | Select-Object Name, Length
