# Runs the checks of .github/workflows/build.yml (the "installer" job) on this
# Windows machine instead of GitHub, plus the native AirDrop engine's own
# end-to-end test. Nothing is signed, uploaded or installed.
#
#   pwsh scripts\ci-local.ps1               everything
#   pwsh scripts\ci-local.ps1 -SkipFetch    reuse third_party\ and build\downloads
#   pwsh scripts\ci-local.ps1 -Quick        Rust tests + AirDrop loopback only (no installer)
#   pwsh scripts\ci-local.ps1 -Radios       also the pull-request jobs (RTL8922AE, RTL8832CU radios)
#
# Needs what CI installs: .NET 8 SDK, Rust stable (x86_64 and i686 msvc targets),
# Inno Setup 6 (or the installer comes out as a zip), Python 3, Visual Studio
# Build Tools with the WDK. The plugin firewall test needs an elevated prompt;
# without one it is skipped and says so.
param([switch]$SkipFetch, [switch]$Quick, [switch]$Radios)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
Set-Location $repo
$results = [System.Collections.Generic.List[object]]::new()

function Step([string]$name, [scriptblock]$body) {
  Write-Host "`n=== $name" -ForegroundColor Cyan
  $watch = [Diagnostics.Stopwatch]::StartNew()
  try {
    $global:LASTEXITCODE = 0
    & $body
    if ($LASTEXITCODE) { throw "exit code $LASTEXITCODE" }
    $results.Add([pscustomobject]@{ Step = $name; Result = 'ok'; Seconds = [int]$watch.Elapsed.TotalSeconds })
  } catch {
    $results.Add([pscustomobject]@{ Step = $name; Result = "FAILED: $($_.Exception.Message)"; Seconds = [int]$watch.Elapsed.TotalSeconds })
    $results | Format-Table -AutoSize | Out-String | Write-Host
    throw
  }
}

Step 'toolchain' {
  cargo --version
  rustup target add x86_64-pc-windows-msvc i686-pc-windows-msvc | Out-Null
  dotnet --version
  python --version
}

Step 'Rust workspace tests (cargo test --locked --workspace)' {
  cargo test --manifest-path rust\Cargo.toml --locked --workspace
}

Step 'AirDrop engine self-test and loopback transfer' {
  cargo build --manifest-path rust\Cargo.toml --release --locked -p windrop-airdrop
  if ($LASTEXITCODE) { throw 'build failed' }
  & rust\target\release\windrop-airdrop.exe --selftest
  if ($LASTEXITCODE) { throw 'self-test failed' }
  python -I scripts\test-airdrop-loopback.py rust\target\release\windrop-airdrop.exe
}

if (-not $Quick) {
  if (-not $SkipFetch) { Step 'fetch dependencies' { .\scripts\fetch-deps.ps1 } }
  Step 'build the installer (scripts\build-installer.ps1)' { .\scripts\build-installer.ps1 -Offline:$SkipFetch }
  Step 'WinUSB driver package' { .\scripts\package-driver.ps1 }

  Step 'staged AirDrop engine' {
    if (-not (Test-Path build\stage\windrop-airdrop.exe)) { throw 'windrop-airdrop.exe is not staged' }
    if (Test-Path build\stage\airdrop) { throw 'the Python AirDrop engine is still staged' }
    & build\stage\windrop-airdrop.exe --selftest
    if ($LASTEXITCODE) { throw 'staged self-test failed' }
    python -I scripts\test-airdrop-loopback.py build\stage\windrop-airdrop.exe
  }

  Step 'native sample module' {
    cargo build --locked --manifest-path rust/Cargo.toml -p windrop-transfer --example folder-drop
    if ($LASTEXITCODE) { throw "folder-drop failed to build" }
    Copy-Item rust/target/debug/examples/folder-drop.exe docs/plugins/folder-drop/ -Force
  }

  Step 'client self-tests (windrop.exe --list-selftests)' {
    $exe = 'build\stage\windrop.exe'
    $tests = @(& $exe --list-selftests | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    if ($tests.Count -lt 10) { throw "only $($tests.Count) self-tests listed" }
    foreach ($t in $tests) {
      $p = Start-Process $exe -ArgumentList $t -PassThru -NoNewWindow
      if (-not $p.WaitForExit(180000)) { $p.Kill(); throw "$t hung" }
      "$t -> $($p.ExitCode)"
      if ($p.ExitCode -ne 0) { throw "$t failed: $($p.ExitCode)" }
    }
  }

  $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
  if ($admin) {
    Step 'install, update and remove a third-party module' {
      $exe = (Resolve-Path 'build\stage\windrop.exe').Path
      $id = 'org.windrop.sample.folder-drop'
      $root = Join-Path (Split-Path $exe) 'plugins'
      $work = New-Item -ItemType Directory (Join-Path $env:TEMP ('windrop-module-op-' + [Guid]::NewGuid().ToString('N')))
      function Pack($version) {
        $src = Join-Path $work "src-$version"
        Copy-Item docs\plugins\folder-drop $src -Recurse
        $m = Get-Content "$src\plugin.json" -Raw | ConvertFrom-Json
        $m.version = $version
        $m.permissions += 'lan'
        $m.firewall = @('tcp:49160')
        $m | ConvertTo-Json -Depth 20 | Set-Content "$src\plugin.json" -Encoding utf8NoBOM
        Compress-Archive "$src\*" "$work\$version.zip"
        "$work\$version.zip"
      }
      function Op([string[]]$a, $want = 0) {
        $p = Start-Process $exe -ArgumentList (@('--plugin-op') + $a + @('--result', "$work\result.txt")) -Wait -PassThru
        "$($a[0]) -> $($p.ExitCode): $(Get-Content "$work\result.txt" -Raw)"
        if ($p.ExitCode -ne $want) { throw "$($a[0]): exit $($p.ExitCode), expected $want" }
      }
      function Rules { @(Get-NetFirewallRule -DisplayName "windrop plugin $id *" -ErrorAction SilentlyContinue).Count }
      function Version { (Get-Content "$root\$id\plugin.json" -Raw | ConvertFrom-Json).version }
      function Sha($f) { (Get-FileHash $f -Algorithm SHA256).Hash }
      $one = Pack '1.0.0'; $two = Pack '1.1.0'
      Op @('install', $one, (Sha $one))
      if ((Version) -ne '1.0.0' -or (Rules) -ne 2) { throw "installed: $(Version), $(Rules) rules" }
      Op @('update', $two, (Sha $two), 'example/repo', 'unreviewed', $one, ('0' * 64), 'example/repo', 'unreviewed') 2
      if ((Version) -ne '1.1.0' -or (Rules) -ne 2) { throw "updated: $(Version), $(Rules) rules" }
      Op @('remove', $id)
      if ((Rules) -ne 0) { throw 'firewall rules left' }
      if (@(Get-ChildItem $root -Force).Count) { throw "left behind in $root" }
      Remove-Item $root
      Remove-Item $work -Recurse -Force
    }
  } else {
    $results.Add([pscustomobject]@{ Step = 'third-party module test'; Result = 'skipped (needs an elevated prompt)'; Seconds = 0 })
  }

  Step 'SHA-256' {
    Get-ChildItem build\windrop-*-setup.exe, build\windrop-*.zip -ErrorAction SilentlyContinue |
      Get-FileHash -Algorithm SHA256 | Format-List | Out-String | Write-Host
  }
}

if ($Radios) {
  Step 'RTL8922AE radio and self-test' { .\scripts\fetch-deps.ps1 -Rtw89Only; .\scripts\build-radio-rtw89.ps1 }
  Step 'RTL8832CU USB radio and offline self-tests' { .\scripts\build-radio-rtl.ps1 }
}

Write-Host "`n=== summary" -ForegroundColor Green
$results | Format-Table -AutoSize
