# The native binary set and release profile must match local packaging.
param([switch]$Wpf)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$cargo = (Get-Command cargo -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source)
if (-not $cargo -and (Test-Path "$env:USERPROFILE\.cargo\bin\cargo.exe")) { $cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe" }
if (-not $cargo) { throw 'cargo not found: Rust toolchain is required to build the Rust backend workspace' }
Push-Location "$repo\rust"
try {
  $buildArgs = @('build','--release','--locked','--workspace')
  if ($wpf) { $buildArgs += @('--exclude','windrop-desktop','--exclude','windrop-plugin-host') }
  else {
    $buildArgs = @('build','--release','--locked','-p','windrop-gpui','-p','windrop-mcp','-p','windrop-engine',
                   '-p','windrop-plugin-host','-p','windrop-huaweishare','-p','windrop-flclash-shim')
  }
  & $cargo @buildArgs
  if ($LASTEXITCODE -ne 0) { throw 'Rust backend workspace build failed' }
} finally { Pop-Location }
