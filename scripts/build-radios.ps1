# Builds every card radio and the AWDL daemon, with their offline self-tests.
# build-installer.ps1 packages the results. In a release the workflow runs this
# in its own job, at the same time as the client build.
# -List only names the program files that must exist afterwards.
param([switch]$List)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$outputs = @(
  'build\iwxradio\winawdl_radio.exe'
  'build\rtlradio\winawdl_radio.exe'
  'build\rtw89radio\windrop-radio-rtw89.exe'
  'build\iwmradio\windrop-radio-iwm.exe'
  'build\qcaradio\windrop-radio-qca.exe'
  'build\aicradio\windrop-radio-aic.exe'
  'build\mtradio\windrop-radio-mt.exe'
  'build\mtkradio\windrop-radio-mtk.exe'
  'third_party\winawdl\build\awdl\awdld.exe'
)
if ($List) { return $outputs }

'radio build (Intel)'
& "$PSScriptRoot\build-radio.ps1" | Out-Null
'radio build (Realtek RTL8852BE/RTL8852CE and USB)'
& "$PSScriptRoot\build-radio-rtl.ps1"
'radio build (Realtek RTL8922AE)'
& "$PSScriptRoot\build-radio-rtw89.ps1" | Out-Null
'radio build (Intel 9560 / 9260)'
& "$PSScriptRoot\build-radio-iwm.ps1" | Out-Null
'radio build (Qualcomm WCN7850)'
& "$PSScriptRoot\build-radio-qca.ps1" | Out-Null
'radio build (AICSemi / UGREEN AIC8800DC USB)'
& "$PSScriptRoot\build-radio-aic.ps1" | Out-Null
'radio build (MediaTek MT7902)'
& "$PSScriptRoot\build-radio-mt.ps1" | Out-Null
'radio build (MediaTek MT7922/MT7921/MT7920)'
& "$PSScriptRoot\build-radio-mtk.ps1" | Out-Null
'awdl build'
& "$PSScriptRoot\build-awdl.ps1" -MinGW "$repo\third_party\winlibs\mingw64\bin" | Out-Null

foreach ($file in $outputs) {
  if (!(Test-Path -LiteralPath "$repo\$file" -PathType Leaf)) { throw "Radio build output missing: $file" }
}
