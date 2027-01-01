# Packs a plugin folder (plugin.json at its root) into <id>-<version>.windropplugin.
#   powershell -File scripts\pack-plugin.ps1 docs\plugins\folder-drop [-Out build\plugins]
# The package is a zip with '/' separators; windrop checks plugin.json again
# when it installs it (docs/PLUGINS.md).
param([Parameter(Mandatory)][string]$Folder, [string]$Out = '.')
$ErrorActionPreference = 'Stop'
$Folder = (Resolve-Path $Folder).Path.TrimEnd('\')
$manifest = Get-Content (Join-Path $Folder 'plugin.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if ($manifest.id -notmatch '^[a-z0-9][a-z0-9.-]{2,63}$') { throw "plugin.json: bad id '$($manifest.id)'" }
if ($manifest.version -notmatch '^\d{1,4}(\.\d{1,4}){1,3}$') { throw "plugin.json: bad version '$($manifest.version)'" }
if ($manifest.entry.type -cne 'exe' -or $manifest.entry.program -notmatch '\.exe$') { throw 'plugin.json: a native exe entry is required' }
$entry = $manifest.entry.program
if (-not $entry -or -not (Test-Path (Join-Path $Folder $entry))) { throw "plugin.json: entry '$entry' is not in the folder" }
New-Item -ItemType Directory -Force $Out | Out-Null
$target = Join-Path (Resolve-Path $Out).Path "$($manifest.id)-$($manifest.version).windropplugin"
if (Test-Path $target) { Remove-Item $target -Force }
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::Open($target, [IO.Compression.ZipArchiveMode]::Create)
try {
  Get-ChildItem $Folder -Recurse -File | Where-Object { $_.FullName -notmatch '\\(__pycache__|\.git)\\' } | ForEach-Object {
    $rel = $_.FullName.Substring($Folder.Length + 1).Replace('\', '/')
    [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $_.FullName, $rel, [IO.Compression.CompressionLevel]::Optimal)
  }
} finally { $zip.Dispose() }
"$target  $((Get-FileHash $target -Algorithm SHA256).Hash.ToLowerInvariant())"
