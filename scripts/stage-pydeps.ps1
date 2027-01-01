# Shared Python wheels (cryptography/cffi/pycparser) used by both Quick Share and Huawei Share workers.
param(
  [Parameter(Mandatory)][string]$Stage,
  [Parameter(Mandatory)][string]$Downloads,
  [switch]$Offline
)
$ErrorActionPreference = 'Stop'
$stagePath = [IO.Path]::GetFullPath($Stage)
$dest = Join-Path $stagePath 'pydeps'
if (Test-Path (Join-Path $dest 'cryptography')) { return }
$wheels = Join-Path ([IO.Path]::GetFullPath($Downloads)) 'shared-crypto-wheels'
$lock = Join-Path $PSScriptRoot 'shared-crypto-wheels.txt'
New-Item -ItemType Directory -Force $dest, $wheels | Out-Null
$target = @('--platform','win_amd64','--implementation','cp','--python-version','3.12',
            '--only-binary=:all:','--require-hashes','--no-deps','-r',$lock)
if (-not $Offline) {
  python -m pip download --disable-pip-version-check --dest $wheels @target
  if ($LASTEXITCODE) { throw 'Shared Python crypto wheel download failed.' }
}
python -m pip install --disable-pip-version-check --no-user --no-compile --no-index --find-links $wheels --target $dest @target
if ($LASTEXITCODE) { throw 'Shared Python crypto dependency staging failed.' }
