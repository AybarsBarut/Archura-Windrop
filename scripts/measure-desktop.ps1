# Offline lifecycle probe. Never connects to the live service or primary instance.
param([string]$Exe = "$PSScriptRoot\..\rust\target\release\windrop.exe")
$ErrorActionPreference = 'Stop'
$exePath = (Resolve-Path -LiteralPath $Exe).Path
$dir = New-Item -ItemType Directory -Force "$PSScriptRoot\..\build\desktop-measure"
$log = Join-Path $dir 'panels.json'
$stderr = Join-Path $dir 'diagnostics.log'
$proc = Start-Process -FilePath $exePath -ArgumentList '--measure-desktop' -WindowStyle Hidden -PassThru -RedirectStandardOutput $log -RedirectStandardError $stderr
function Sample($phase) {
  $proc.Refresh()
  if ($proc.HasExited) { throw "early exit $($proc.ExitCode): $(Get-Content -LiteralPath $stderr -Raw)" }
  $children = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$($proc.Id) AND Name='msedgewebview2.exe'")
  [pscustomobject]@{
    Phase=$phase; WebViewRoots=$children.Count; WorkingSetBytes=$proc.WorkingSet64
    PrivateBytes=$proc.PrivateMemorySize64; ProcessId=$proc.Id
  }
}
Start-Sleep -Seconds 8
$before = Sample 'hidden'
Start-Sleep -Seconds 45
$after = Sample 'cooled'
if (-not $proc.WaitForExit(25000)) { throw 'desktop lifecycle did not finish' }
$proc.WaitForExit()
$result = Get-Content -LiteralPath $log -Raw | ConvertFrom-Json
@($before,$after,$result) | ConvertTo-Json -Depth 8
if ($before.WebViewRoots -lt 1 -or $after.WebViewRoots -ne 0 -or !$result.hidden -or $result.windowsAfterCooldown -ne 0) {
  throw 'unexpected WebView lifetime'
}
if ($after.WorkingSetBytes -gt 25MB) { throw 'idle working set above 25 MiB' }
if ($proc.ExitCode -ne 0 -or @($result.panelsMicrosecondsAndFocus.Ok).Count -ne 4) {
  throw 'native popup timing/focus failure'
}
