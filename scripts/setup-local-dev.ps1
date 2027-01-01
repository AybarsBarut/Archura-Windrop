# Sets up the Archura Windrop development environment on a Windows PC, builds
# the installer locally and (optionally) uploads it to the GitHub release.
# No GitHub Actions needed.
#
#   irm https://raw.githubusercontent.com/AybarsBarut/Archura-Windrop/main/scripts/setup-local-dev.ps1 | iex
#   # or, inside the repo:
#   powershell -ExecutionPolicy Bypass -File scripts\setup-local-dev.ps1 -Build -Publish
param(
  [string]$Root = (Join-Path ([Environment]::GetFolderPath('MyDocuments')) 'Archura-Windrop'),
  [switch]$SkipPrereqs,
  [switch]$Build,
  [switch]$Publish,
  [string]$Tag = 'v2.1.0',
  [string]$Repo = 'AybarsBarut/Archura-Windrop'
)
$ErrorActionPreference = 'Stop'

function Refresh-Path {
  $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
              [Environment]::GetEnvironmentVariable('Path', 'User') + ";$env:USERPROFILE\.cargo\bin"
}

if (-not $SkipPrereqs) {
  Write-Host '== Gerekli araçlar (winget) ==' -ForegroundColor Cyan
  $pkgs = @('Git.Git', 'GitHub.cli', 'Rustlang.Rustup', 'OpenJS.NodeJS.LTS',
            'Python.Python.3.12', 'JRSoftware.InnoSetup', 'Kitware.CMake', 'Ninja-build.Ninja', 'LLVM.LLVM')
  foreach ($p in $pkgs) {
    winget install --id $p -e --silent --accept-package-agreements --accept-source-agreements | Out-Host
  }
  # MSVC + Windows SDK (C++ build tools)
  winget install --id Microsoft.VisualStudio.2022.BuildTools -e --silent --accept-package-agreements `
    --override '--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --add Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.Windows11SDK.22621 --add Microsoft.VisualStudio.Component.VC.Llvm.Clang --includeRecommended' | Out-Host
  Refresh-Path
  rustup toolchain install stable --profile minimal
  rustup target add x86_64-pc-windows-msvc
}
Refresh-Path

Write-Host "== Kaynak kod: $Root ==" -ForegroundColor Cyan
if (-not (Test-Path "$Root\.git")) {
  git clone "https://github.com/$Repo.git" $Root
} else {
  git -C $Root pull --ff-only
}
Set-Location $Root

if ($Build -or $Publish) {
  Write-Host '== Bağımlılıklar ==' -ForegroundColor Cyan
  & "$Root\scripts\fetch-deps.ps1"
  Push-Location "$Root\ui"; npm ci; npm run build; Pop-Location
  Write-Host '== Installer derleniyor ==' -ForegroundColor Cyan
  & "$Root\scripts\build-installer.ps1"
}

if ($Publish) {
  $ver = $Tag.TrimStart('v')
  $exe = Get-ChildItem $Root -Recurse -Filter "Archura-Windrop-Setup-v$ver-win-x64.exe" |
         Sort-Object LastWriteTime | Select-Object -Last 1
  if (-not $exe) { throw "Archura-Windrop-Setup-v$ver-win-x64.exe bulunamadı" }
  $sha = (Get-FileHash $exe.FullName -Algorithm SHA256).Hash
  $sums = Join-Path $exe.DirectoryName 'SHA256SUMS.txt'
  "$sha  $($exe.Name)" | Set-Content -Encoding ascii $sums

  # WinGet manifestindeki SHA yerel derlemeye göre güncellenir.
  $wg = "$Root\packaging\winget\$ver\Archura.Windrop.installer.yaml"
  if (Test-Path $wg) {
    (Get-Content $wg) -replace 'InstallerSha256: .*', "InstallerSha256: $sha" | Set-Content -Encoding utf8 $wg
    git add $wg; git commit -m "winget: SHA-256 for locally built $Tag" 2>$null; git push
  }

  gh auth status 2>$null; if ($LASTEXITCODE) { gh auth login -h github.com -w }
  gh release upload $Tag $exe.FullName $sums -R $Repo --clobber
  gh release edit $Tag --draft=false --latest -R $Repo
  Write-Host "Yayınlandı: https://github.com/$Repo/releases/tag/$Tag  (SHA-256 $sha)" -ForegroundColor Green
}

Write-Host "Hazır. Geliştirme: cd '$Root'; .\dev.ps1" -ForegroundColor Green
