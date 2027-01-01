@echo off
rem windrop one-click rollback: gives the Wi-Fi card back to Intel's driver.
rem Double-click it; it asks for administrator rights. Log: %ProgramData%\windrop\restore.log
rem fltmc needs administrator rights and, unlike "net session", works in Safe
rem Mode, where the Server service does not run (#72).
fltmc >nul 2>&1
if %errorlevel% neq 0 (
  rem An empty -ArgumentList is an error in Windows PowerShell 5.1 (#72).
  if "%~1"=="" (
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
  ) else (
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -ArgumentList '%*' -Verb RunAs"
  )
  exit /b
)
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0restore.ps1" %*
echo.
pause
