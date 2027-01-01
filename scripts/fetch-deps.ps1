# Fetches what the build needs into third_party\ (not in this repository):
#   winawdl         radio pipe, RTL8852CE radio, awdld (OWL), Wintun, AirDrop engine (MIT/GPL-2.0/GPL-3.0)
#   devourer        winawdl's Realtek RTL8852CE user-mode radio library (GPL-2.0)
#   ForbiddenItlwm  iwlwifi firmware and its licence (GPL-2.0 / Intel redistribution)
#   linux-firmware  the MediaTek MT7902/MT7920/MT7921/MT7922/MT7925/MT7927, Realtek RTL8922AE, Qualcomm WCN7850, Intel 9560 (9000-series) and Intel BE200/BE201 firmware and their licences
#   AIC8800DC       AICSemi / UGREEN AIC8800DC U02 USB ROM patch & DPD calibration firmware (from idawnlight/AIC8800DC, GPL-2.0)
#   anDrop          its Huawei Share runtime for the optional Huawei Share worker (GPL-3.0)
#   WirDrop         its Apple ID sign-in (appleid.exe, appleid-anisette.exe) for Contacts Only (MIT)
#   winlibs MinGW   GCC for awdld
#   WDK (NuGet)     UMDF headers and tools, only when no WDK is installed
# Pinned to the versions windrop is tested with; the downloads are checked by SHA-256.
param([switch]$Rtw89Only, [switch]$IwmOnly, [switch]$QcaOnly, [switch]$AicOnly, [switch]$WirDropOnly)

$ErrorActionPreference = 'Stop'
$tp = Join-Path (Split-Path $PSScriptRoot -Parent) 'third_party'
New-Item -ItemType Directory -Force $tp | Out-Null

function Get-Repo($name, $url, $commit) {
  $dir = Join-Path $tp $name
  if (-not (Test-Path "$dir\.git")) { git clone --quiet $url $dir; if ($LASTEXITCODE) { throw "clone $url failed" } }
  git -C $dir fetch --quiet origin
  git -C $dir checkout --quiet $commit
  if ($LASTEXITCODE) { throw "$name`: commit $commit not found" }
  "$name @ $($commit.Substring(0, 7))"
}

function Get-File($url, $out, $sha256) {
  if (-not (Test-Path $out)) { Invoke-WebRequest $url -OutFile $out -UseBasicParsing }
  $got = (Get-FileHash $out -Algorithm SHA256).Hash
  if ($sha256 -and $got -ne $sha256) { Remove-Item $out; throw "$out`: SHA-256 $got, expected $sha256" }
}

$lfw = 'a1ebb5ad7eae3caca60b8b3db5792cf43339ba58'
$rtw89Firmware = @(
  @('rtw89/rtw8922a_fw.bin', '84458F2FA7C9A730FAE242D858A82814141421D66A1F672A10121982513DAF6D'),
  @('rtw89/rtw8922a_fw-1.bin', '4340BC322912F30F1793BB57A1747C23B15E40DB2DF628D6687D1DDF722F2828'),
  @('rtw89/rtw8922a_fw-2.bin', '9CA08CD3098B954CC0D44EDD5C0B079877E5DD9B98D55CFEC1C302B41475D88C'),
  @('rtw89/rtw8922a_fw-3.bin', '484F496BC149706B92C7352925FEF4155FECB60BC61EC0F5C55A3B651ED915F4'),
  @('rtw89/rtw8922a_fw-4.bin', 'D11927F593C82879BD0437435475D7915A60932374747984B3DC906A23009DEA'),
  @('LICENSES/LICENCE.rtlwifi_firmware.txt', 'A61351665B4F264F6C631364F85B907D8F8F41F8B369533EF4021765F9F3B62E')
)
function Get-Rtw89Firmware {
  $rtw89Fw = Join-Path $tp 'linux-firmware-rtw8922a'
  New-Item -ItemType Directory -Force $rtw89Fw | Out-Null
  foreach ($f in $rtw89Firmware) {
    Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/$($f[0])" `
             (Join-Path $rtw89Fw (Split-Path $f[0] -Leaf)) $f[1]
  }
  "linux-firmware (Realtek RTL8922AE) @ $($lfw.Substring(0, 7))"
}

$iwmFirmware = @(
  @('intel/iwlwifi/iwlwifi-9000-pu-b0-jf-b0-46.ucode', '9A0C5D938646942F9798E6212579C25771E4BB44301CD409B82ABE361CA2C3E0'),
  @('intel/iwlwifi/iwlwifi-9260-th-b0-jf-b0-46.ucode', '05F4C12514FDDFD56FEA660B3D2EB6B6E6F4A87A324D5D40464050312DDCA911'),
  @('LICENSES/LICENCE.iwlwifi_firmware', '16D5040C7CF851FC693B7542E20870935B99802533EA1BFD231C377A2305E5C5')
)
function Get-IwmFirmware {
  $iwmFw = Join-Path $tp 'linux-firmware-iwm9000'
  New-Item -ItemType Directory -Force $iwmFw | Out-Null
  foreach ($f in $iwmFirmware) {
    Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/$($f[0])" `
             (Join-Path $iwmFw (Split-Path $f[0] -Leaf)) $f[1]
  }
  "linux-firmware (Intel 9560 and 9260 / 9000-series) @ $($lfw.Substring(0, 7))"

  $iwm8000Fw = Join-Path $tp 'linux-firmware-iwm8000'
  New-Item -ItemType Directory -Force $iwm8000Fw | Out-Null
  Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/intel/iwlwifi/iwlwifi-8265-36.ucode" `
           (Join-Path $iwm8000Fw 'iwlwifi-8265-36.ucode') `
           '1336AFCD028ED094D1FE33893C84C273BB5711BE52970040344A75A12F276D56'
  Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/LICENSES/LICENCE.iwlwifi_firmware" `
           (Join-Path $iwm8000Fw 'LICENCE.iwlwifi_firmware') `
           '16D5040C7CF851FC693B7542E20870935B99802533EA1BFD231C377A2305E5C5'
  "linux-firmware (Intel 8265 / 8000-series API 36) @ $($lfw.Substring(0, 7))"
}

$qcaFirmware = @(
  @('ath12k/WCN7850/hw2.0/ncm865/amss.bin',   'amss.bin',    'FFBCCCBDFB19402B734132544D30C4C6DD940E71FE6C530AC11E9C6F494B3477'),
  @('ath12k/WCN7850/hw2.0/ncm865/m3.bin',     'm3.bin',      '0E72F44DF7DEFC269FE92DCEA25D4D409046C04B77D41C510C52879B3DFC1055'),
  @('ath12k/WCN7850/hw2.0/board-2.bin',       'board-2.bin', '6A98237C743D864773A547E81E23F0C6DC721DCD7331926BEE7381E2152E00FD'),
  @('ath12k/WCN7850/hw2.0/ncm865/Notice.txt', 'Notice.txt',  '515BF4C9D620A87458E4447FE01A0E9BC384D1C3E0037CC4C3D2037B1FF25525')
)
function Get-QcaFirmware {
  $qcaFw = Join-Path $tp 'linux-firmware-wcn7850'
  New-Item -ItemType Directory -Force $qcaFw | Out-Null
  foreach ($f in $qcaFirmware) {
    Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/$($f[0])" `
             (Join-Path $qcaFw $f[1]) $f[2]
  }
  "linux-firmware (Qualcomm WCN7850) @ $($lfw.Substring(0, 7))"
}

$aicCommit = '76f12f44ab397609aaad7be60d6022f9ae4a7779'
$aicFirmware = @(
  @('fw/aic8800DC/fmacfw_patch_8800dc_u02.bin',     'fmacfw_patch_8800dc_u02.bin',     '69D3AC2038DA3B8E652ED1EC5079598CEB6DF51DB7B87B1D33F6D3C820C86A6F'),
  @('fw/aic8800DC/fmacfw_patch_tbl_8800dc_u02.bin', 'fmacfw_patch_tbl_8800dc_u02.bin', '62D53A223EDA1EA064BA82A6FE67829D0720E9F4E87D26763FD13316CCD2A90B'),
  @('fw/aic8800DC/fmacfw_calib_8800dc_u02.bin',     'fmacfw_calib_8800dc_u02.bin',     'DB3C90BA2336F71B87F2E2B92E71B6B395422E146E64E6863013D553BAA90B48')
)
function Get-AicFirmware {
  $aicFw = Join-Path $tp 'aic8800dc-firmware'
  New-Item -ItemType Directory -Force $aicFw | Out-Null
  foreach ($f in $aicFirmware) {
    Get-File "https://raw.githubusercontent.com/idawnlight/AIC8800DC/$aicCommit/$($f[0])" `
             (Join-Path $aicFw $f[1]) $f[2]
  }
  "AIC8800DC firmware (idawnlight/AIC8800DC) @ $($aicCommit.Substring(0, 7))"
}

if ($Rtw89Only) {
  Get-Rtw89Firmware
  return
}
if ($IwmOnly) {
  Get-IwmFirmware
  return
}
if ($QcaOnly) {
  Get-QcaFirmware
  return
}
if ($AicOnly) {
  Get-AicFirmware
  return
}

Get-Repo WirDrop https://github.com/JungyoKim/WirDrop.git 7c5308ca7fb9ee3d375e4c4ca93f7f9d6a7542a6
if ($WirDropOnly) { return }

Get-Repo winawdl https://github.com/raph559/winawdl.git 0db7031589dc2bca03c0893db341176376962047
Get-Repo 'winawdl\upstream\devourer' https://github.com/xiaoyueRX/devourer.git 5392cec53545c352c12bdf42880c4941c844d592
Get-Repo ForbiddenItlwm https://github.com/retropineaple/ForbiddenItlwm.git 96ff71e0211789239f6fbf6b64ac8e7fd22b41aa
Get-Repo quickshare-cli https://github.com/adityatelange/quickshare-cli-py.git 891c73b88720587470cec602bfe5a9cc321ef25a
Get-Repo androp https://github.com/TakeruF/androp.git e16323d9adfc14af0683b5e8f602a14760516e45

# Bz-hr firmware for the AX203 on Arrow Lake (8086:7740), which ForbiddenItlwm
# does not carry: iwlwifi-bz-b0-hr-b0-100 (core 97, the newest for this RF; the
# file's "100" is the packaging version) from linux-firmware (Intel licence).
$fwDir = Join-Path $tp 'firmware'
New-Item -ItemType Directory -Force $fwDir | Out-Null
Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/intel/iwlwifi/iwlwifi-bz-b0-hr-b0-100.ucode" `
         "$fwDir\iwlwifi-bz-b0-hr-b0-100.ucode" '589ACC51DD2753BE24C0355AF8074A72A43DBABCBF2A34D709F7D8AAE4FFC2ED'
Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/intel/iwlwifi/iwlwifi-bz-b0-hr-b0.pnvm" `
         "$fwDir\iwlwifi-bz-b0-hr-b0.pnvm" '9C6BFCD07D6E15711EB8E5E7ABA83018999C2D65079FE38997641001C0A46EEB'
'iwlwifi-bz-b0-hr-b0-100.ucode + pnvm (Bz-hr, AX203)'
# Bz-gf: the AX211 on Arrow Lake (8086:7740 with the GF radio, #30), same core 97.
Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/intel/iwlwifi/iwlwifi-bz-b0-gf-a0-100.ucode" `
         "$fwDir\iwlwifi-bz-b0-gf-a0-100.ucode" 'FAC2D6609A1983CBDE715BF030F13116AC7D50252C22EDC62FFD260BC655CA3E'
Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/intel/iwlwifi/iwlwifi-bz-b0-gf-a0.pnvm" `
         "$fwDir\iwlwifi-bz-b0-gf-a0.pnvm" 'F9D1DB89359AF5426D4B912EDDBCCC29260C98991EA2B5BE07154519198F3572'
'iwlwifi-bz-b0-gf-a0-100.ucode + pnvm (Bz-gf, AX211 on Arrow Lake)'
# Ma-gf: the AX211 on Meteor Lake (8086:7E40), API 89 with the MLD command set.
Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/intel/iwlwifi/iwlwifi-ma-b0-gf-a0-89.ucode" `
         "$fwDir\iwlwifi-ma-b0-gf-a0-89.ucode" 'FD745741F4B9D722CFDC313747F04B4375C1E30370B97DE59E2E9712E151822E'
Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/intel/iwlwifi/iwlwifi-ma-b0-gf-a0.pnvm" `
         "$fwDir\iwlwifi-ma-b0-gf-a0.pnvm" '9D540DDE17B8FCE6BC08D39AC7745BAFA724B6D49825C745AEB5650223424D98'
'iwlwifi-ma-b0-gf-a0-89.ucode + pnvm (Ma-gf, AX211 on Meteor Lake)'
# Ma-hr: the AX201 on Meteor Lake (8086:7E40, HR2 radio 0x10a, #331), API 89 MLD (no external PNVM).
Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/intel/iwlwifi/iwlwifi-ma-b0-hr-b0-89.ucode" `
         "$fwDir\iwlwifi-ma-b0-hr-b0-89.ucode" '50E64CC84D5E993745E12014B8842AED2D7DD22F5B01631E3672169FC81A1090'
'iwlwifi-ma-b0-hr-b0-89.ucode (Ma-hr, AX201 on Meteor Lake)'
# Sc-gf: the AX211 on Panther Lake (8086:E440, GF radio 0x10d). Core 100
# (iwlmvm) -- the firmware that reaches ALIVE on this hardware. Verified both ways
# on an ASUS Zenbook 14 UX3480AA.
Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/intel/iwlwifi/iwlwifi-sc-a0-gf-a0-100.ucode" `
         "$fwDir\iwlwifi-sc-a0-gf-a0-100.ucode" '9E660E664024CA4A32D4E3D17C11B764C976C4C722B0F49D2DF2833985830D77'
'iwlwifi-sc-a0-gf-a0-100.ucode (Sc-gf, AX211 on Panther Lake)'
# Sc-wh: the BE211 on Panther Lake (8086:E440, WH radio 0x113). Core 102, the
# image the port was measured with (#477); it embeds its PNVM.
Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/intel/iwlwifi/iwlwifi-sc-a0-wh-b0-c102.ucode" `
         "$fwDir\iwlwifi-sc-a0-wh-b0-c102.ucode" 'B39CD6EB37CD299AD4122ADB534717E8FD16EB32195BACBD4143EB1FFD0A0C20'
'iwlwifi-sc-a0-wh-b0-c102.ucode (Sc-wh, BE211 on Panther Lake)'

# MT7902 firmware: three files, not a clone of all of linux-firmware. From its
# GitLab copy: git.kernel.org answers scripts with a bot check page.
$mtFw = Join-Path $tp 'linux-firmware-mt7902'
New-Item -ItemType Directory -Force $mtFw | Out-Null
foreach ($f in @(@('mediatek/WIFI_RAM_CODE_MT7902_1.bin', 'B5958AC72C71FB8405E080F52D378D02B484812B9F1010C8843727056BBFC998'),
                 @('mediatek/WIFI_MT7902_patch_mcu_1_1_hdr.bin', 'D73BA9E982F781221A2B9F10C42031F20A9DCE046929FC0D55C791A417EFE30A'),
                 @('LICENSES/LICENCE.mediatek', 'A90D3F66704D85889945FEC5525EA77622549DA83ACED1AAC99828383F8F1805'))) {
  Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/$($f[0])" `
           (Join-Path $mtFw (Split-Path $f[0] -Leaf)) $f[1]
}
"linux-firmware (MT7902) @ $($lfw.Substring(0, 7))"

# MT7922/MT7921/MT7920 firmware from the same pinned linux-firmware commit.
$mtkFw = Join-Path $tp 'linux-firmware-mt7922'
New-Item -ItemType Directory -Force $mtkFw | Out-Null
foreach ($f in @(@('mediatek/WIFI_MT7922_patch_mcu_1_1_hdr.bin', '5356256C3A361CE6A06165F67CB01B55AECAAC0E2F8D2D9CBDE6312C4CF1A91C'),
                 @('mediatek/WIFI_RAM_CODE_MT7922_1.bin', 'AE4DAB06CC1849682E254FE97183ED093C51382BACA9B3F8A00FD6809AB71884'),
                 @('mediatek/WIFI_MT7961_patch_mcu_1a_2_hdr.bin', 'A766C4E39815E554C80CE5B1596095FF283A60DB93356679FECD6494F71CEE23'),
                 @('mediatek/WIFI_RAM_CODE_MT7961_1a.bin', '3EDEC74FFE341B917E7FA4DDB2B68851411F2416555F10619A5900FA4B141E6C'),
                 @('mediatek/WIFI_MT7961_patch_mcu_1_2_hdr.bin', 'A276C06C2B772ADB50B86639D33C82824FF4C21D617FEB78CAEA74C040B873F6'),
                 @('mediatek/WIFI_RAM_CODE_MT7961_1.bin', 'B94217A951518A9C14095765F367BC5DD7698F2DC033941D6F18FC2EBD6A2AB9'),
                 @('LICENSES/LICENCE.mediatek', 'A90D3F66704D85889945FEC5525EA77622549DA83ACED1AAC99828383F8F1805'))) {
  Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/$($f[0])" `
           (Join-Path $mtkFw (Split-Path $f[0] -Leaf)) $f[1]
}
"linux-firmware (MT7922/MT7921/MT7920) @ $($lfw.Substring(0, 7))"

$mt7925Fw = Join-Path $tp 'linux-firmware-mt7925'
New-Item -ItemType Directory -Force $mt7925Fw | Out-Null
foreach ($f in @(@('WIFI_RAM_CODE_MT7925_1_1.bin', '329C0E27F780550789E4EBA47452731B1723F69F9E67F525D0E50BF3CD2978AC'),
                 @('WIFI_MT7925_PATCH_MCU_1_1_hdr.bin', '67FF85F1A39D1A100A51ABD8E2A26EDD2F198D7052514B6B8981948B231E5016'))) {
  Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/mediatek/mt7925/$($f[0])" `
           (Join-Path $mt7925Fw $f[0]) $f[1]
}
"linux-firmware (MT7925) @ $($lfw.Substring(0, 7))"

# MT7927 (MT6639 firmware, mediatek/mt7927/), driven by mtradio --mt7927.
$mt7927Fw = Join-Path $tp 'linux-firmware-mt7927'
New-Item -ItemType Directory -Force $mt7927Fw | Out-Null
foreach ($f in @(@('WIFI_RAM_CODE_MT6639_2_1.bin', 'E841F5ED4FE547FF2F15275A2F330BB19A253DB92E3E59CBDFD8581D72B2582D'),
                 @('WIFI_MT6639_PATCH_MCU_2_1_hdr.bin', '7A5AACF68ED8526C1D94BA962F84046496B3909562DECF8BB690CFBD8DE5B65E'))) {
  Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/mediatek/mt7927/$($f[0])" `
           (Join-Path $mt7927Fw $f[0]) $f[1]
}
"linux-firmware (MT7927) @ $($lfw.Substring(0, 7))"

# Realtek RTL8922AE firmware and licence from the same pinned linux-firmware commit.
Get-Rtw89Firmware

# Intel Wireless-AC 9560 (9000-series, 8086:A370) API 46 firmware and licence.
Get-IwmFirmware

# Qualcomm WCN7850 (FastConnect 7800 / NCM865) firmware and notice from the same pinned linux-firmware commit.
Get-QcaFirmware

# AICSemi / UGREEN AIC8800DC U02 USB firmware from pinned idawnlight/AIC8800DC commit.
Get-AicFirmware

# Intel BE200 (GL/FM) API 100 and BE201 (Bz/FM) API 107 firmware (embeds PNVM in TLV 74).
$be200Fw = Join-Path $tp 'linux-firmware-iwlwifi-be200'
New-Item -ItemType Directory -Force $be200Fw | Out-Null
foreach ($f in @(@('intel/iwlwifi/iwlwifi-gl-c0-fm-c0-100.ucode', 'F8CC54927AE551025A7550CF2117BDDA30DC1F392EE925E5C60D80A9CDB0179B'),
                 @('intel/iwlwifi/iwlwifi-bz-b0-fm-c0-c107.ucode', '75117E1BC7139E1AAE3AFF8AF24A1118AD3F286E9473B547BEDFDE29868044D1'),
                 @('LICENSES/LICENCE.iwlwifi_firmware', '16D5040C7CF851FC693B7542E20870935B99802533EA1BFD231C377A2305E5C5'))) {
  Get-File "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/$lfw/$($f[0])" `
           (Join-Path $be200Fw (Split-Path $f[0] -Leaf)) $f[1]
}
"linux-firmware (Intel BE200/BE201) @ $($lfw.Substring(0, 7))"

# Wintun for awdld: winawdl's script checks its SHA-256 and WireGuard's signature.
if (-not (Test-Path "$tp\winawdl\deps\wintun\wintun.dll")) {
  & "$tp\winawdl\scripts\fetch-wintun.ps1"
}

$mingw = Join-Path $tp 'winlibs'
if (-not (Test-Path "$mingw\mingw64\bin\gcc.exe")) {
  New-Item -ItemType Directory -Force $mingw | Out-Null
  Get-File 'https://github.com/brechtsanders/winlibs_mingw/releases/download/16.2.0posix-23.1.3-14.0.0-ucrt-r3/winlibs-x86_64-posix-seh-gcc-16.2.0-mingw-w64ucrt-14.0.0-r3.zip' `
           "$mingw\mingw.zip" '3C69305081E4A647144339A936244FCF7D3D9E558319E1AD7BE2CD2886D4B6A1'
  Expand-Archive "$mingw\mingw.zip" $mingw -Force
}
'winlibs MinGW (GCC 16.2.0)'

$kitCandidates = @(
  (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' -ErrorAction SilentlyContinue).KitsRoot10,
  (Get-ItemProperty 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows Kits\Installed Roots' -ErrorAction SilentlyContinue).KitsRoot10,
  "${env:ProgramFiles(x86)}\Windows Kits\10"
) | Where-Object { $_ } | ForEach-Object { $_.TrimEnd('\') } | Select-Object -Unique
$kit = $kitCandidates | Where-Object { Test-Path "$_\Include\wdf\umdf" } | Select-Object -First 1
if (-not $kit) {
  $wdk = Join-Path $tp 'wdk-nuget'
  if (-not (Test-Path "$wdk\wdk\c")) {
    New-Item -ItemType Directory -Force $wdk | Out-Null
    Get-File 'https://www.nuget.org/api/v2/package/Microsoft.Windows.WDK.x64/10.0.26100.6584' "$wdk\wdk.nupkg" $null
    Copy-Item "$wdk\wdk.nupkg" "$wdk\wdk.zip"
    Expand-Archive "$wdk\wdk.zip" "$wdk\wdk" -Force
    Remove-Item "$wdk\wdk.zip"
  }
  'WDK 10.0.26100.6584 (NuGet)'
} else { 'WDK: installed' }
