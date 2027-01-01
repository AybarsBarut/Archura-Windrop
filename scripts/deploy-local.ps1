#Requires -RunAsAdministrator
# Development: puts a freshly built radio and service from build\stage into an
# installed windrop and restarts the service. Logs to build\deploy.log.
param([string]$Target = "$env:ProgramFiles\windrop")
$repo = Split-Path $PSScriptRoot -Parent
Start-Transcript "$repo\build\deploy.log" -Force | Out-Null
try {
  Stop-Service WinDropService -Force -ErrorAction SilentlyContinue
  Get-Process windrop-service-rs, WinDropService, windrop-radio, awdld -ErrorAction SilentlyContinue | Stop-Process -Force
  Start-Sleep 2
  Copy-Item "$repo\build\stage\radio\windrop-radio.exe" "$Target\radio\" -Force
  Copy-Item "$repo\build\stage\windrop-service-rs.exe" "$Target\" -Force
  if (Test-Path "$repo\build\stage\WinDropService.exe") { Copy-Item "$repo\build\stage\WinDropService.exe" "$Target\" -Force }
  # The client and the AirDrop engine too; the user's client is started again afterwards.
  Get-Process windrop -ErrorAction SilentlyContinue | Stop-Process -Force
  Get-CimInstance Win32_Process -Filter "Name='windrop-airdrop.exe'" | Where-Object { $_.ExecutablePath -like "$Target*" } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  Start-Sleep 1
  Copy-Item "$repo\build\stage\windrop.exe" "$Target\" -Force
  Copy-Item "$repo\build\stage\windrop-airdrop.exe" "$Target\" -Force
  # The receiver's spare ports (8772-8779) beside 8771.
  Get-NetFirewallRule -DisplayName 'windrop AirDrop receiver' -ErrorAction SilentlyContinue |
    Set-NetFirewallRule -LocalPort 8771-8779
  Set-Service WinDropService -StartupType Automatic
  Start-Service WinDropService
  Get-Item "$Target\radio\windrop-radio.exe", "$Target\windrop-service-rs.exe" | Select-Object Name, LastWriteTime
  'deployed'
} catch { $_ | Out-String }
Stop-Transcript | Out-Null
