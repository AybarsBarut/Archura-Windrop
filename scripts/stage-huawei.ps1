# Pinned, separate Python worker for the optional LAN Huawei Share transport.
# anDrop's Huawei runtime (https://github.com/TakeruF/androp, GPL-3.0-only)
# is staged unchanged; installer\huaweishare adds the Windows adaptation, the
# stand-ins for anDrop's macOS-only modules and the windrop bridge.
param(
  [Parameter(Mandatory)][string]$Stage,
  [Parameter(Mandatory)][string]$Downloads,
  [switch]$Offline
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$upstream = Join-Path $repo 'third_party\androp'
$pin = 'e16323d9adfc14af0683b5e8f602a14760516e45'
$commit = git -C $upstream rev-parse HEAD
if ($LASTEXITCODE -or "$commit" -ne $pin) { throw 'Run scripts\fetch-deps.ps1 to get the pinned anDrop Huawei runtime.' }
$changes = git -C $upstream status --porcelain
if ($LASTEXITCODE -or $changes) { throw 'anDrop checkout is not clean.' }
$stagePath = [IO.Path]::GetFullPath($Stage)
& "$PSScriptRoot\stage-pydeps.ps1" -Stage $stagePath -Downloads $Downloads -Offline:$Offline
$dest = Join-Path $stagePath 'huaweishare'
$sources = Join-Path $dest 'androp\Sources'
$scripts = Join-Path $dest 'androp\scripts'
New-Item -ItemType Directory -Force $dest, $sources, $scripts | Out-Null
# Only the Huawei runtime and its protocol modules; nothing of anDrop's macOS app.
foreach ($f in 'huawei_runtime.py', 'huawei_tcp.py') { Copy-Item -LiteralPath "$upstream\Sources\$f" -Destination $sources }
foreach ($n in 'transfer-probe', 'receive-probe', 'receive-channels', 'auth-probe', 'file-batch') {
  Copy-Item -LiteralPath "$upstream\scripts\huawei-$n.py" -Destination $scripts
}
# windrop's stand-ins for anDrop's engine, network_routes, received_files and motion_photos.
Copy-Item "$repo\installer\huaweishare\shims\*.py" -Destination $sources
Copy-Item -LiteralPath "$repo\installer\huaweishare\huaweishare-bridge.py", "$repo\installer\huaweishare\win_compat.py" -Destination $dest
Copy-Item -LiteralPath "$upstream\LICENSE" -Destination "$dest\LICENSE.androp.txt"
Copy-Item -LiteralPath "$upstream\NOTICE.en.md" -Destination "$dest\NOTICE.androp.md"
Set-Content -Encoding utf8 "$dest\SOURCE.txt" @"
Huawei Share worker for windrop (experimental, off by default).
Protocol code: anDrop by anDrop contributors, GPL-3.0-only
  https://github.com/TakeruF/androp/tree/$pin
  androp\Sources\huawei_runtime.py, huawei_tcp.py and androp\scripts\huawei-*.py are unmodified.
Windows adaptation, stand-in modules and bridge: windrop, GPL-3.0-only
  https://github.com/AybarsBarut/Archura-Windrop/tree/main/installer/huaweishare
This worker is a separate program that windrop starts and talks to over stdin/stdout.
"@
$py = Join-Path $stagePath 'python\python.exe'
& $py -I "$dest\huaweishare-bridge.py" --selftest
if ($LASTEXITCODE) { throw 'Huawei Share staged worker self-test failed.' }
# Sending starts a fresh interpreter. The pinned send probe imports its crypto
# dependencies before showing help, so this checks its startup without a peer.
$sendHelp = & $py -I "$sources\engine.py" --huawei-send --help
if ($LASTEXITCODE -ne 0 -or ($sendHelp -join ' ') -notmatch '--send-file') { throw 'Huawei Share send worker failed to start.' }
