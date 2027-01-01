# Local builds run both phases. CI restores Cargo dependencies between them.
param([ValidateSet('All','Prepare','Compile')][string]$Phase = 'All',
      [Parameter(Mandatory)][string]$Stage)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$wd = "$repo\third_party\WirDrop"
$plus = "$repo\build\appleid-plus"

if ($Phase -ne 'Compile') {
  & python -I "$PSScriptRoot\patch-appleid.py" $wd
  if ($LASTEXITCODE -ne 0) { throw 'appleid patch failed' }
  # Optional Apple ID Plus helper: same pinned WirDrop source, WebView2 FIDO,
  # standard SMS/device-code fallback and the Windows iCloud 15 client profile;
  # installed but off by default.
  if (Test-Path -LiteralPath $plus) {
    $item = Get-Item -LiteralPath $plus -Force
    if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $item.FullName -ne [IO.Path]::GetFullPath($plus)) { throw "Unsafe helper directory: $plus" }
    Remove-Item -LiteralPath $item.FullName -Recurse -Force
  }
  & python -I "$PSScriptRoot\prepare-appleid-plus.py" $wd $plus
  if ($LASTEXITCODE -ne 0) { throw 'appleid plus prepare failed' }
}
if ($Phase -eq 'Prepare') { return }

Push-Location $wd
try {
  cargo test --release --locked -q -p wirdrop-appleid aidc::tests::classifies_certificate_connection_failure
  if ($LASTEXITCODE -ne 0) { throw 'appleid certificate transport test failed' }
  cargo test --release --locked -q -p wirdrop-appleid contacts::tests::names_the_mainland_partition
  if ($LASTEXITCODE -ne 0) { throw 'appleid mainland contacts test failed' }
  cargo build --release --locked -q -p wirdrop-appleid
  if ($LASTEXITCODE -ne 0) { throw 'appleid build failed' }
  cargo build --release --locked -q -p wirdrop-appleid-anisette --target i686-pc-windows-msvc
  if ($LASTEXITCODE -ne 0) { throw 'appleid-anisette build failed' }
} finally { Pop-Location }
New-Item -ItemType Directory -Force "$stage\appleid" | Out-Null
Copy-Item "$wd\target\release\appleid.exe", "$wd\target\i686-pc-windows-msvc\release\appleid-anisette.exe", "$wd\LICENSE" "$stage\appleid\"
Push-Location $plus
try {
  cargo test --release --ignore-rust-version -q --manifest-path "$plus\crates\appleid\Cargo.toml"
  if ($LASTEXITCODE -ne 0) { throw 'appleid plus tests failed' }
  cargo build --release --ignore-rust-version -q --manifest-path "$plus\crates\appleid\Cargo.toml"
  if ($LASTEXITCODE -ne 0) { throw 'appleid plus build failed' }
  cargo build --release --ignore-rust-version -q --manifest-path "$plus\crates\appleid-anisette\Cargo.toml" --target i686-pc-windows-msvc
  if ($LASTEXITCODE -ne 0) { throw 'appleid plus anisette build failed' }
} finally { Pop-Location }
$appleRoot = "$wd\vendor\owly-airdrop\src\proto\apple_root_ca.der"
if ((Get-FileHash -LiteralPath $appleRoot -Algorithm SHA256).Hash -ne 'B0B1730ECBC7FF4505142C49F1295E6EDA6BCAED7E2C68C5BE91B5A11001F024') {
  throw 'Unexpected Apple Root CA in pinned WirDrop source'
}
New-Item -ItemType Directory -Force "$stage\appleid-plus" | Out-Null
Copy-Item -LiteralPath $appleRoot -Destination "$stage\appleid-plus\apple_root_ca.der"
Copy-Item "$plus\crates\appleid\target\release\appleid-plus.exe", "$plus\crates\appleid-anisette\target\i686-pc-windows-msvc\release\appleid-anisette.exe", "$wd\LICENSE" "$stage\appleid-plus\"
