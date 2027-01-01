// SPDX-License-Identifier: GPL-2.0-only
//! On-demand Wi-Fi firmware catalog and SHA-256-verified fetcher keyed by
//! PCI/USB device ID (`VID:PID` or full Windows PnP InstanceId).
//!
//! Keeps the installer slim by downloading only the firmware blobs needed for
//! the target PC's detected Wi-Fi adapter(s) instead of bundling ~50 MB of
//! firmware for every Intel, Realtek, and MediaTek generation.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Pinned `linux-firmware` commit matching `scripts/fetch-deps.ps1`.
pub const LINUX_FIRMWARE_COMMIT: &str = "a1ebb5ad7eae3caca60b8b3db5792cf43339ba58";
/// Pinned `ForbiddenItlwm` commit matching `scripts/fetch-deps.ps1`.
pub const FORBIDDEN_ITLWM_COMMIT: &str = "96ff71e0211789239f6fbf6b64ac8e7fd22b41aa";
/// Pinned `idawnlight/AIC8800DC` commit matching `scripts/fetch-deps.ps1`.
pub const AIC8800DC_COMMIT: &str = "76f12f44ab397609aaad7be60d6022f9ae4a7779";

// An independent, versioned branch: the main source mirror can be refreshed separately.
const GITEE_FIRMWARE: &str = "https://gitee.com/nanonoan/windrop/raw/firmware-v1/firmware";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirmwareOrigin {
    /// Path relative to `linux-firmware` repository root (e.g. `intel/iwlwifi/...`).
    LinuxFirmware(&'static str),
    /// File under `ForbiddenItlwm`'s `itlwm/firmware/` directory.
    ForbiddenItlwm,
    /// Path relative to `idawnlight/AIC8800DC` repository root (e.g. `fw/aic8800DC/...`).
    Aic8800Dc(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareBlob {
    pub name: &'static str,
    pub sha256: &'static str,
    pub origin: FirmwareOrigin,
}

impl FirmwareBlob {
    /// Ordered candidate download URLs for this blob (custom mirror first if set).
    pub fn urls(&self, mirror_base: Option<&str>) -> Vec<String> {
        let mut out = Vec::with_capacity(4);
        if let Some(base) = mirror_base
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let trimmed = base.trim_end_matches('/');
            out.push(format!("{trimmed}/{}", self.name));
        }
        match self.origin {
            FirmwareOrigin::LinuxFirmware(rel) => {
                out.push(format!(
                    "https://gitlab.com/kernel-firmware/linux-firmware/-/raw/{LINUX_FIRMWARE_COMMIT}/{rel}"
                ));
                out.push(format!(
                    "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/{rel}?id={LINUX_FIRMWARE_COMMIT}"
                ));
            }
            FirmwareOrigin::ForbiddenItlwm => {
                out.push(format!(
                    "https://raw.githubusercontent.com/retropineaple/ForbiddenItlwm/{FORBIDDEN_ITLWM_COMMIT}/itlwm/firmware/{}",
                    self.name
                ));
                out.push(format!(
                    "https://cdn.jsdelivr.net/gh/retropineaple/ForbiddenItlwm@{FORBIDDEN_ITLWM_COMMIT}/itlwm/firmware/{}",
                    self.name
                ));
            }
            FirmwareOrigin::Aic8800Dc(rel) => {
                out.push(format!(
                    "https://raw.githubusercontent.com/idawnlight/AIC8800DC/{AIC8800DC_COMMIT}/{rel}"
                ));
                out.push(format!(
                    "https://cdn.jsdelivr.net/gh/idawnlight/AIC8800DC@{AIC8800DC_COMMIT}/{rel}"
                ));
            }
        }
        // Custom mirror (if any), original source, Gitee, then the existing backup.
        // All downloads still have to match the same compiled-in digest.
        let gitee = format!("{GITEE_FIRMWARE}/{}", self.name);
        if !out.contains(&gitee) {
            out.insert(out.len() - 1, gitee);
        }
        out
    }
}

// ---- Intel ForbiddenItlwm API-68 firmware blobs ----
const IWL_QU_B0_HR: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-Qu-b0-hr-b0-68.ucode",
    sha256: "09CD336771BAD4FC41184131C805ABC3E136061F9E3FB5F92BCAC687A3F3976D",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_QU_B0_JF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-Qu-b0-jf-b0-68.ucode",
    sha256: "15167F513E2596E82B34A99AA73783E5DFE5A713C289BAF3ADBE9809C90131F5",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_QU_C0_HR: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-Qu-c0-hr-b0-68.ucode",
    sha256: "80A25E1C86872F811A52FB6022F3F1182E2B4EC641954183AA20F492AB4055FB",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_QU_C0_JF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-Qu-c0-jf-b0-68.ucode",
    sha256: "08ECD3782784DEB0C2D397D169B444ADC93257F984B4C0133A9058CDA53570BD",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_QUZ_A0_HR: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-QuZ-a0-hr-b0-68.ucode",
    sha256: "B2ECFFD017E337712A37D7B54AB73C1296DD9752DF58ED3258AA9B4ED79CEC31",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_QUZ_A0_JF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-QuZ-a0-jf-b0-68.ucode",
    sha256: "76BCB0A3D5E744B75833C3B1D5512231C37F52F56AEE5D3F0830C554BFB3825B",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_CC_A0: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-cc-a0-68.ucode",
    sha256: "4847C55420863D20D111B6A72F1FE2CF9ECD143081C57353020099BE6E2AF40C",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_SO_GF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-so-a0-gf-a0-68.ucode",
    sha256: "08F78A57BD7052E07C2F597A0F22F5CD214EAF9F215912A467CDC2C1A1AE127D",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_SO_GF_PNVM: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-so-a0-gf-a0.pnvm",
    sha256: "AEDADB2C9E6EF9019902837D52C5CEB191603DB8EA0A34D522C164250D1E02E9",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_SO_GF4: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-so-a0-gf4-a0-68.ucode",
    sha256: "665483F7F4D79235DC0C7CB281A32E49C7A7B8154B30E7891F45965698BA875C",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_SO_GF4_PNVM: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-so-a0-gf4-a0.pnvm",
    sha256: "97C141B1201B538A30BB5E038FBD9AF6141118B3148D78DD6FEDF27287B0FD4E",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_SO_HR: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-so-a0-hr-b0-68.ucode",
    sha256: "1550C08C54AE779AE3D3A6D5E99A4239AF2EF99C8404463A0869CD242A806BA0",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_SO_JF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-so-a0-jf-b0-68.ucode",
    sha256: "D152DDB16A12582216EFA70375764EABC506146422C27E08BF082F66A3E8CAB0",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_TY_GF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-ty-a0-gf-a0-68.ucode",
    sha256: "6CBC5C1D375E901C7CF57B2151CDB661B39157112884BB7D12DED69C210375EB",
    origin: FirmwareOrigin::ForbiddenItlwm,
};
const IWL_TY_GF_PNVM: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-ty-a0-gf-a0.pnvm",
    sha256: "D3CB727B4A912007E5E6D3E77827A029EF21BF3CB5010D2AAEF1220BFF4EF772",
    origin: FirmwareOrigin::ForbiddenItlwm,
};

// ---- Intel linux-firmware blobs (Bz / Ma / Sc / Gl) ----
const IWL_GL_FM: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-gl-c0-fm-c0-100.ucode",
    sha256: "F8CC54927AE551025A7550CF2117BDDA30DC1F392EE925E5C60D80A9CDB0179B",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-gl-c0-fm-c0-100.ucode"),
};
const IWL_BZ_FM: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-bz-b0-fm-c0-c107.ucode",
    sha256: "75117E1BC7139E1AAE3AFF8AF24A1118AD3F286E9473B547BEDFDE29868044D1",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-bz-b0-fm-c0-c107.ucode"),
};
const IWL_BZ_HR: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-bz-b0-hr-b0-100.ucode",
    sha256: "589ACC51DD2753BE24C0355AF8074A72A43DBABCBF2A34D709F7D8AAE4FFC2ED",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-bz-b0-hr-b0-100.ucode"),
};
const IWL_BZ_HR_PNVM: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-bz-b0-hr-b0.pnvm",
    sha256: "9C6BFCD07D6E15711EB8E5E7ABA83018999C2D65079FE38997641001C0A46EEB",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-bz-b0-hr-b0.pnvm"),
};
const IWL_BZ_GF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-bz-b0-gf-a0-100.ucode",
    sha256: "FAC2D6609A1983CBDE715BF030F13116AC7D50252C22EDC62FFD260BC655CA3E",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-bz-b0-gf-a0-100.ucode"),
};
const IWL_BZ_GF_PNVM: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-bz-b0-gf-a0.pnvm",
    sha256: "F9D1DB89359AF5426D4B912EDDBCCC29260C98991EA2B5BE07154519198F3572",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-bz-b0-gf-a0.pnvm"),
};
const IWL_MA_GF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-ma-b0-gf-a0-89.ucode",
    sha256: "FD745741F4B9D722CFDC313747F04B4375C1E30370B97DE59E2E9712E151822E",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-ma-b0-gf-a0-89.ucode"),
};
const IWL_MA_GF_PNVM: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-ma-b0-gf-a0.pnvm",
    sha256: "9D540DDE17B8FCE6BC08D39AC7745BAFA724B6D49825C745AEB5650223424D98",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-ma-b0-gf-a0.pnvm"),
};
const IWL_MA_HR: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-ma-b0-hr-b0-89.ucode",
    sha256: "50E64CC84D5E993745E12014B8842AED2D7DD22F5B01631E3672169FC81A1090",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-ma-b0-hr-b0-89.ucode"),
};
const IWL_SC_GF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-sc-a0-gf-a0-100.ucode",
    sha256: "9E660E664024CA4A32D4E3D17C11B764C976C4C722B0F49D2DF2833985830D77",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-sc-a0-gf-a0-100.ucode"),
};
const IWL_SC_WH: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-sc-a0-wh-b0-c102.ucode",
    sha256: "B39CD6EB37CD299AD4122ADB534717E8FD16EB32195BACBD4143EB1FFD0A0C20",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-sc-a0-wh-b0-c102.ucode"),
};
// ---- Intel 9000-series (Wireless-AC 9560, 8086:A370) linux-firmware blob ----
const IWL_9000_JF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-9000-pu-b0-jf-b0-46.ucode",
    sha256: "9A0C5D938646942F9798E6212579C25771E4BB44301CD409B82ABE361CA2C3E0",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-9000-pu-b0-jf-b0-46.ucode"),
};

const IWL_9260_JF: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-9260-th-b0-jf-b0-46.ucode",
    sha256: "05F4C12514FDDFD56FEA660B3D2EB6B6E6F4A87A324D5D40464050312DDCA911",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-9260-th-b0-jf-b0-46.ucode"),
};

// ---- Intel 8000-series (Wireless-AC 8265, 8086:24FD) linux-firmware blob ----
const IWL_8265: FirmwareBlob = FirmwareBlob {
    name: "iwlwifi-8265-36.ucode",
    sha256: "1336AFCD028ED094D1FE33893C84C273BB5711BE52970040344A75A12F276D56",
    origin: FirmwareOrigin::LinuxFirmware("intel/iwlwifi/iwlwifi-8265-36.ucode"),
};

// ---- Realtek RTL8922AE blobs ----
const RTW8922A_0: FirmwareBlob = FirmwareBlob {
    name: "rtw8922a_fw.bin",
    sha256: "84458F2FA7C9A730FAE242D858A82814141421D66A1F672A10121982513DAF6D",
    origin: FirmwareOrigin::LinuxFirmware("rtw89/rtw8922a_fw.bin"),
};
const RTW8922A_1: FirmwareBlob = FirmwareBlob {
    name: "rtw8922a_fw-1.bin",
    sha256: "4340BC322912F30F1793BB57A1747C23B15E40DB2DF628D6687D1DDF722F2828",
    origin: FirmwareOrigin::LinuxFirmware("rtw89/rtw8922a_fw-1.bin"),
};
const RTW8922A_2: FirmwareBlob = FirmwareBlob {
    name: "rtw8922a_fw-2.bin",
    sha256: "9CA08CD3098B954CC0D44EDD5C0B079877E5DD9B98D55CFEC1C302B41475D88C",
    origin: FirmwareOrigin::LinuxFirmware("rtw89/rtw8922a_fw-2.bin"),
};
const RTW8922A_3: FirmwareBlob = FirmwareBlob {
    name: "rtw8922a_fw-3.bin",
    sha256: "484F496BC149706B92C7352925FEF4155FECB60BC61EC0F5C55A3B651ED915F4",
    origin: FirmwareOrigin::LinuxFirmware("rtw89/rtw8922a_fw-3.bin"),
};
const RTW8922A_4: FirmwareBlob = FirmwareBlob {
    name: "rtw8922a_fw-4.bin",
    sha256: "D11927F593C82879BD0437435475D7915A60932374747984B3DC906A23009DEA",
    origin: FirmwareOrigin::LinuxFirmware("rtw89/rtw8922a_fw-4.bin"),
};

// ---- MediaTek MT7902 / MT7920 / MT7921 / MT7922 / MT7925 / MT7927 blobs ----
const MT7902_RAM: FirmwareBlob = FirmwareBlob {
    name: "WIFI_RAM_CODE_MT7902_1.bin",
    sha256: "B5958AC72C71FB8405E080F52D378D02B484812B9F1010C8843727056BBFC998",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/WIFI_RAM_CODE_MT7902_1.bin"),
};
const MT7902_PATCH: FirmwareBlob = FirmwareBlob {
    name: "WIFI_MT7902_patch_mcu_1_1_hdr.bin",
    sha256: "D73BA9E982F781221A2B9F10C42031F20A9DCE046929FC0D55C791A417EFE30A",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/WIFI_MT7902_patch_mcu_1_1_hdr.bin"),
};
const MT7922_PATCH: FirmwareBlob = FirmwareBlob {
    name: "WIFI_MT7922_patch_mcu_1_1_hdr.bin",
    sha256: "5356256C3A361CE6A06165F67CB01B55AECAAC0E2F8D2D9CBDE6312C4CF1A91C",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/WIFI_MT7922_patch_mcu_1_1_hdr.bin"),
};
const MT7922_RAM: FirmwareBlob = FirmwareBlob {
    name: "WIFI_RAM_CODE_MT7922_1.bin",
    sha256: "AE4DAB06CC1849682E254FE97183ED093C51382BACA9B3F8A00FD6809AB71884",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/WIFI_RAM_CODE_MT7922_1.bin"),
};
const MT7961_PATCH_1A: FirmwareBlob = FirmwareBlob {
    name: "WIFI_MT7961_patch_mcu_1a_2_hdr.bin",
    sha256: "A766C4E39815E554C80CE5B1596095FF283A60DB93356679FECD6494F71CEE23",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/WIFI_MT7961_patch_mcu_1a_2_hdr.bin"),
};
const MT7961_RAM_1A: FirmwareBlob = FirmwareBlob {
    name: "WIFI_RAM_CODE_MT7961_1a.bin",
    sha256: "3EDEC74FFE341B917E7FA4DDB2B68851411F2416555F10619A5900FA4B141E6C",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/WIFI_RAM_CODE_MT7961_1a.bin"),
};
const MT7961_PATCH_1: FirmwareBlob = FirmwareBlob {
    name: "WIFI_MT7961_patch_mcu_1_2_hdr.bin",
    sha256: "A276C06C2B772ADB50B86639D33C82824FF4C21D617FEB78CAEA74C040B873F6",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/WIFI_MT7961_patch_mcu_1_2_hdr.bin"),
};
const MT7961_RAM_1: FirmwareBlob = FirmwareBlob {
    name: "WIFI_RAM_CODE_MT7961_1.bin",
    sha256: "B94217A951518A9C14095765F367BC5DD7698F2DC033941D6F18FC2EBD6A2AB9",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/WIFI_RAM_CODE_MT7961_1.bin"),
};
const MT7925_RAM: FirmwareBlob = FirmwareBlob {
    name: "WIFI_RAM_CODE_MT7925_1_1.bin",
    sha256: "329C0E27F780550789E4EBA47452731B1723F69F9E67F525D0E50BF3CD2978AC",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/mt7925/WIFI_RAM_CODE_MT7925_1_1.bin"),
};
const MT7925_PATCH: FirmwareBlob = FirmwareBlob {
    name: "WIFI_MT7925_PATCH_MCU_1_1_hdr.bin",
    sha256: "67FF85F1A39D1A100A51ABD8E2A26EDD2F198D7052514B6B8981948B231E5016",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/mt7925/WIFI_MT7925_PATCH_MCU_1_1_hdr.bin"),
};
const MT6639_RAM: FirmwareBlob = FirmwareBlob {
    name: "WIFI_RAM_CODE_MT6639_2_1.bin",
    sha256: "E841F5ED4FE547FF2F15275A2F330BB19A253DB92E3E59CBDFD8581D72B2582D",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/mt7927/WIFI_RAM_CODE_MT6639_2_1.bin"),
};
const MT6639_PATCH: FirmwareBlob = FirmwareBlob {
    name: "WIFI_MT6639_PATCH_MCU_2_1_hdr.bin",
    sha256: "7A5AACF68ED8526C1D94BA962F84046496B3909562DECF8BB690CFBD8DE5B65E",
    origin: FirmwareOrigin::LinuxFirmware("mediatek/mt7927/WIFI_MT6639_PATCH_MCU_2_1_hdr.bin"),
};

// ---- Qualcomm WCN7850 (FastConnect 7800 / NCM865) blobs ----
const WCN7850_AMSS: FirmwareBlob = FirmwareBlob {
    name: "amss.bin",
    sha256: "FFBCCCBDFB19402B734132544D30C4C6DD940E71FE6C530AC11E9C6F494B3477",
    origin: FirmwareOrigin::LinuxFirmware("ath12k/WCN7850/hw2.0/ncm865/amss.bin"),
};
const WCN7850_M3: FirmwareBlob = FirmwareBlob {
    name: "m3.bin",
    sha256: "0E72F44DF7DEFC269FE92DCEA25D4D409046C04B77D41C510C52879B3DFC1055",
    origin: FirmwareOrigin::LinuxFirmware("ath12k/WCN7850/hw2.0/ncm865/m3.bin"),
};
const WCN7850_BOARD2: FirmwareBlob = FirmwareBlob {
    name: "board-2.bin",
    sha256: "6A98237C743D864773A547E81E23F0C6DC721DCD7331926BEE7381E2152E00FD",
    origin: FirmwareOrigin::LinuxFirmware("ath12k/WCN7850/hw2.0/board-2.bin"),
};

// ---- AICSemi / UGREEN AIC8800DC U02 USB blobs ----
const AIC8800DC_PATCH: FirmwareBlob = FirmwareBlob {
    name: "fmacfw_patch_8800dc_u02.bin",
    sha256: "69D3AC2038DA3B8E652ED1EC5079598CEB6DF51DB7B87B1D33F6D3C820C86A6F",
    origin: FirmwareOrigin::Aic8800Dc("fw/aic8800DC/fmacfw_patch_8800dc_u02.bin"),
};
const AIC8800DC_PATCH_TBL: FirmwareBlob = FirmwareBlob {
    name: "fmacfw_patch_tbl_8800dc_u02.bin",
    sha256: "62D53A223EDA1EA064BA82A6FE67829D0720E9F4E87D26763FD13316CCD2A90B",
    origin: FirmwareOrigin::Aic8800Dc("fw/aic8800DC/fmacfw_patch_tbl_8800dc_u02.bin"),
};
const AIC8800DC_CALIB: FirmwareBlob = FirmwareBlob {
    name: "fmacfw_calib_8800dc_u02.bin",
    sha256: "DB3C90BA2336F71B87F2E2B92E71B6B395422E146E64E6863013D553BAA90B48",
    origin: FirmwareOrigin::Aic8800Dc("fw/aic8800DC/fmacfw_calib_8800dc_u02.bin"),
};

const INTEL_QU_SET: &[FirmwareBlob] = &[
    IWL_QU_B0_HR,
    IWL_QU_B0_JF,
    IWL_QU_C0_HR,
    IWL_QU_C0_JF,
    IWL_QUZ_A0_HR,
    IWL_QUZ_A0_JF,
];
const INTEL_AX200_SET: &[FirmwareBlob] = &[IWL_CC_A0];
const INTEL_AX210_SET: &[FirmwareBlob] = &[IWL_TY_GF, IWL_TY_GF_PNVM, IWL_SO_GF, IWL_SO_GF_PNVM];
const INTEL_SO_SET: &[FirmwareBlob] = &[
    IWL_SO_GF,
    IWL_SO_GF_PNVM,
    IWL_SO_GF4,
    IWL_SO_GF4_PNVM,
    IWL_SO_HR,
    IWL_SO_JF,
];
const INTEL_BE200_SET: &[FirmwareBlob] = &[IWL_GL_FM];
/// Arrow Lake CNVi: 7740 carries AX203 (HR), AX211 (GF) or BE201 (FM, #347).
const INTEL_BZ_7740_SET: &[FirmwareBlob] = &[
    IWL_BZ_HR,
    IWL_BZ_HR_PNVM,
    IWL_BZ_GF,
    IWL_BZ_GF_PNVM,
    IWL_BZ_FM,
];
const INTEL_BZ_A840_SET: &[FirmwareBlob] = &[IWL_BZ_FM, IWL_BZ_GF, IWL_BZ_GF_PNVM];
const INTEL_MA_7E40_SET: &[FirmwareBlob] = &[IWL_MA_GF, IWL_MA_GF_PNVM, IWL_MA_HR];
const INTEL_SC_E440_SET: &[FirmwareBlob] = &[IWL_SC_GF, IWL_SC_WH];
const INTEL_9000_SET: &[FirmwareBlob] = &[IWL_9000_JF];
const INTEL_9260_SET: &[FirmwareBlob] = &[IWL_9260_JF];
const INTEL_8265_SET: &[FirmwareBlob] = &[IWL_8265];
const RTW8922A_SET: &[FirmwareBlob] = &[RTW8922A_0, RTW8922A_1, RTW8922A_2, RTW8922A_3, RTW8922A_4];
const MT7902_SET: &[FirmwareBlob] = &[MT7902_RAM, MT7902_PATCH];
const MT7921_SET: &[FirmwareBlob] = &[MT7961_PATCH_1A, MT7961_RAM_1A, MT7961_PATCH_1, MT7961_RAM_1];
const MT7922_SET: &[FirmwareBlob] = &[MT7922_PATCH, MT7922_RAM];
const MT7925_SET: &[FirmwareBlob] = &[MT7925_RAM, MT7925_PATCH];
const MT7927_SET: &[FirmwareBlob] = &[MT6639_RAM, MT6639_PATCH];
const WCN7850_SET: &[FirmwareBlob] = &[WCN7850_AMSS, WCN7850_M3, WCN7850_BOARD2];
const AIC8800DC_SET: &[FirmwareBlob] = &[AIC8800DC_PATCH, AIC8800DC_PATCH_TBL, AIC8800DC_CALIB];
const EMBEDDED_SET: &[FirmwareBlob] = &[];

/// Parses either `"VID:PID"` or a Windows PnP instance/hardware ID
/// (`PCI\VEN_XXXX&DEV_YYYY...` or `USB\VID_XXXX&PID_YYYY...`) into uppercase `(VID, PID)`.
pub fn parse_device_id(raw: &str) -> Option<(String, String)> {
    let s = raw.trim().to_ascii_uppercase();
    if let Some((v, d)) = s.split_once(':') {
        if is_hex4(v) && is_hex4(d) {
            return Some((v.to_string(), d.to_string()));
        }
    }
    for (vp, dp) in [("PCI\\VEN_", "&DEV_"), ("USB\\VID_", "&PID_")] {
        if let Some(rest) = s.strip_prefix(vp) {
            if rest.len() >= 4 + dp.len() + 4 {
                let v = &rest[..4];
                let after_v = &rest[4..];
                if let Some(after_dp) = after_v.strip_prefix(dp) {
                    let d = &after_dp[..4];
                    let boundary_ok = after_dp
                        .as_bytes()
                        .get(4)
                        .is_none_or(|&b| b == b'&' || b == b'\\');
                    if boundary_ok && is_hex4(v) && is_hex4(d) {
                        return Some((v.to_string(), d.to_string()));
                    }
                }
            }
        }
    }
    None
}

fn is_hex4(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns the firmware blobs required for a supported `(VID, PID)` pair,
/// or `None` if the hardware ID is unknown to windrop.
///
/// An empty slice (`Some(&[])`) means the card is supported and its firmware is
/// embedded inside its radio daemon (e.g. RTL8852BE/CE, RTL8822CE, RTL8832CU).
pub fn blobs_for_vid_pid(vid: &str, pid: &str) -> Option<&'static [FirmwareBlob]> {
    let vid = vid.trim().to_ascii_uppercase();
    let pid = pid.trim().to_ascii_uppercase();
    match (vid.as_str(), pid.as_str()) {
        // Intel Qu / QuZ
        ("8086", "02F0" | "06F0" | "34F0" | "3DF0" | "4DF0" | "43F0" | "A0F0") => {
            Some(INTEL_QU_SET)
        }
        // Intel AX200 discrete
        ("8086", "2723") => Some(INTEL_AX200_SET),
        // Intel AX210 discrete (Ty or So)
        ("8086", "2725") => Some(INTEL_AX210_SET),
        // Intel So / SoF
        ("8086", "7A70" | "7AF0" | "51F0" | "51F1" | "54F0" | "7F70") => Some(INTEL_SO_SET),
        // Intel BE200 discrete (Gl/FM)
        ("8086", "272B") => Some(INTEL_BE200_SET),
        // Intel Arrow Lake CNVi (Bz HR AX203 / GF AX211 / FM BE201)
        ("8086", "7740") => Some(INTEL_BZ_7740_SET),
        // Intel Lunar Lake CNVi (Bz FM BE201 / GF AX211)
        ("8086", "A840") => Some(INTEL_BZ_A840_SET),
        // Intel Meteor Lake CNVi (Ma GF / HR)
        ("8086", "7E40") => Some(INTEL_MA_7E40_SET),
        // Intel Panther Lake CNVi (Sc GF AX211 / WH BE211)
        ("8086", "E440") => Some(INTEL_SC_E440_SET),
        // Intel 9000-series CNVi (Wireless-AC 9560, Jefferson Peak B0)
        ("8086", "A370") => Some(INTEL_9000_SET),
        // Intel 9000-series PCIe card (Wireless-AC 9260, Thunder Peak B0)
        ("8086", "2526") => Some(INTEL_9260_SET),
        // Intel 8000-series PCIe card (Wireless-AC 8265, API 36)
        ("8086", "24FD") => Some(INTEL_8265_SET),
        // Realtek RTL8922AE / RTL8922AE-VS
        ("10EC", "8922" | "892B") => Some(RTW8922A_SET),
        // Realtek devourer-based PCIe & USB adapters (embedded firmware)
        ("10EC", "B852" | "B85B" | "C852" | "C821" | "C822") | ("0DB0", "991D") | ("2357", "0150") | ("0BDA", "C820" | "C811" | "B851") => {
            Some(EMBEDDED_SET)
        }
        // MediaTek MT7902
        ("14C3", "7902") => Some(MT7902_SET),
        // MediaTek MT7920 / MT7921 / AMD RZ608
        ("14C3", "7920" | "7961" | "0608") => Some(MT7921_SET),
        // MediaTek MT7922 / AMD RZ616
        ("14C3", "7922" | "0616") | ("0B48", "7922") => Some(MT7922_SET),
        // MediaTek MT7925 / AMD RZ717
        ("14C3", "7925" | "0717") => Some(MT7925_SET),
        // MediaTek MT7927 / AMD RZ738 (MT6639 firmware)
        ("14C3", "7927" | "6639" | "0738") => Some(MT7927_SET),
        // Qualcomm WCN7850 (FastConnect 7800)
        ("17CB", "1107") => Some(WCN7850_SET),
        // AICSemi / UGREEN AIC8800DC (USB)
        ("A69C", "88DE") => Some(AIC8800DC_SET),
        _ => None,
    }
}

/// Resolves a manual Intel family override (`qu`, `ax200`, `ax210`, `so`, `be200`)
/// to its required firmware blobs.
pub fn blobs_for_family(family: &str) -> Option<&'static [FirmwareBlob]> {
    match family.trim().to_ascii_lowercase().as_str() {
        "qu" => Some(INTEL_QU_SET),
        "ax200" => Some(INTEL_AX200_SET),
        "ax210" => Some(INTEL_AX210_SET),
        "so" => Some(INTEL_SO_SET),
        "be200" => Some(INTEL_BE200_SET),
        _ => None,
    }
}

/// Deduplicated firmware plan for one or more device IDs (or manual family names).
pub fn plan_for_devices(specs: &[String]) -> Result<Vec<FirmwareBlob>, String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for raw in specs {
        let blobs = if let Some((vid, pid)) = parse_device_id(raw) {
            blobs_for_vid_pid(&vid, &pid)
                .ok_or_else(|| format!("unsupported Wi-Fi device ID: {vid}:{pid}"))?
        } else if let Some(fam) = blobs_for_family(raw) {
            fam
        } else {
            return Err(format!("unrecognized device ID or family: {raw}"));
        };
        for blob in blobs {
            if seen.insert(blob.name) {
                out.push(*blob);
            }
        }
    }
    Ok(out)
}

/// Computes uppercase hex SHA-256 of a file.
pub fn file_sha256_upper(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode_upper(hasher.finalize()))
}

pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> bool {
    file_sha256_upper(path)
        .map(|got| got.eq_ignore_ascii_case(expected_hex))
        .unwrap_or(false)
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FetchEntry {
    pub name: String,
    pub sha256: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchReport {
    pub dest: String,
    pub entries: Vec<FetchEntry>,
}

/// Options for [`ensure_firmware`].
#[derive(Debug, Clone, Default)]
pub struct FetchOptions {
    pub cache_dir: Option<PathBuf>,
    pub mirror_base: Option<String>,
    pub dry_run: bool,
}

/// Ensures every firmware blob needed for `devices` exists in `dest` with a
/// verified SHA-256 hash.
///
/// Resolution order per blob:
/// 1. Already in `dest` with matching SHA-256 -> skipped (`present`).
/// 2. In `options.cache_dir` with matching SHA-256 -> copied atomically (`cached`).
/// 3. Downloaded via system `curl.exe` from mirror/upstream URLs, verified by
///    SHA-256, then renamed into place (`downloaded`).
pub fn ensure_firmware(
    devices: &[String],
    dest: &Path,
    options: &FetchOptions,
) -> Result<FetchReport, String> {
    let plan = plan_for_devices(devices)?;
    if !options.dry_run {
        fs::create_dir_all(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    }
    let env_mirror = std::env::var("WINDROP_FIRMWARE_MIRROR").ok();
    let mirror = options
        .mirror_base
        .as_deref()
        .or(env_mirror.as_deref());

    let mut entries = Vec::with_capacity(plan.len());
    for blob in plan {
        let target = dest.join(blob.name);
        if target.is_file() && verify_file_sha256(&target, blob.sha256) {
            entries.push(FetchEntry {
                name: blob.name.into(),
                sha256: blob.sha256.into(),
                status: "present".into(),
                source: None,
            });
            continue;
        }
        if let Some(cache) = &options.cache_dir {
            let cached = cache.join(blob.name);
            if cached.is_file() && verify_file_sha256(&cached, blob.sha256) {
                if !options.dry_run {
                    atomic_copy(&cached, &target, blob.sha256)?;
                }
                entries.push(FetchEntry {
                    name: blob.name.into(),
                    sha256: blob.sha256.into(),
                    status: "cached".into(),
                    source: Some(cached.display().to_string()),
                });
                continue;
            }
        }
        if options.dry_run {
            let urls = blob.urls(mirror);
            entries.push(FetchEntry {
                name: blob.name.into(),
                sha256: blob.sha256.into(),
                status: "would-download".into(),
                source: urls.into_iter().next(),
            });
            continue;
        }
        let downloaded_from = download_verified(&blob, &target, mirror)?;
        entries.push(FetchEntry {
            name: blob.name.into(),
            sha256: blob.sha256.into(),
            status: "downloaded".into(),
            source: Some(downloaded_from),
        });
    }

    Ok(FetchReport {
        dest: dest.display().to_string(),
        entries,
    })
}

fn atomic_copy(src: &Path, dst: &Path, expected_sha256: &str) -> Result<(), String> {
    let tmp = temp_sibling(dst);
    fs::copy(src, &tmp).map_err(|e| format!("copy {} -> {}: {e}", src.display(), tmp.display()))?;
    if !verify_file_sha256(&tmp, expected_sha256) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("cached {} failed SHA-256 verification", src.display()));
    }
    replace_file(&tmp, dst)
}

fn download_verified(
    blob: &FirmwareBlob,
    dst: &Path,
    mirror: Option<&str>,
) -> Result<String, String> {
    let urls = blob.urls(mirror);
    let mut errors = Vec::new();
    for (index, url) in urls.iter().enumerate() {
        let tmp = temp_sibling(dst);
        let _ = fs::remove_file(&tmp);
        match curl_download(url, &tmp, index + 1 == urls.len()) {
            Ok(()) => {
                match file_sha256_upper(&tmp) {
                    Ok(got) if got.eq_ignore_ascii_case(blob.sha256) => {
                        replace_file(&tmp, dst)?;
                        return Ok(url.clone());
                    }
                    Ok(got) => {
                        let _ = fs::remove_file(&tmp);
                        errors.push(format!(
                            "{url}: SHA-256 mismatch (got {got}, expected {})",
                            blob.sha256
                        ));
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&tmp);
                        errors.push(format!("{url}: hash failed: {e}"));
                    }
                }
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                errors.push(format!("{url}: {e}"));
            }
        }
    }
    Err(format!(
        "failed to download firmware {}: {}",
        blob.name,
        errors.join("; ")
    ))
}

fn curl_program() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let sys_curl = PathBuf::from(root).join("System32").join("curl.exe");
            if sys_curl.is_file() {
                return sys_curl;
            }
        }
        PathBuf::from("curl.exe")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("curl")
    }
}

fn curl_download(url: &str, dest: &Path, last: bool) -> Result<(), String> {
    let mut cmd = Command::new(curl_program());
    cmd.args([
        "-fsSL",
        "--retry",
        if last { "2" } else { "0" },
        "--retry-delay",
        "1",
        "--connect-timeout",
        if last { "15" } else { "6" },
        "--max-time",
        "120",
        "--speed-limit",
        "1",
        "--speed-time",
        "12",
        "--output",
    ])
    .arg(dest)
    .arg(url);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("launch curl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("curl exited with {}", out.status)
        } else {
            stderr
        })
    }
}

fn temp_sibling(dst: &Path) -> PathBuf {
    let file_name = dst
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("firmware");
    dst.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()))
}

fn replace_file(tmp: &Path, dst: &Path) -> Result<(), String> {
    if dst.exists() {
        let _ = fs::remove_file(dst);
    }
    fs::rename(tmp, dst).map_err(|e| {
        let _ = fs::remove_file(tmp);
        format!("install {}: {e}", dst.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vid_pid_and_pnp_instance_ids() {
        assert_eq!(
            parse_device_id("8086:2725"),
            Some(("8086".into(), "2725".into()))
        );
        assert_eq!(
            parse_device_id("pci\\ven_8086&dev_e440&subsys_00948086\\3&1"),
            Some(("8086".into(), "E440".into()))
        );
        assert_eq!(
            parse_device_id("USB\\VID_2357&PID_0150\\00E04C000001"),
            Some(("2357".into(), "0150".into()))
        );
        // Reject 5-digit boundaries.
        assert_eq!(parse_device_id("PCI\\VEN_8086&DEV_43F01&SUBSYS_00748086"), None);
        assert_eq!(parse_device_id("USB\\VID_2357&PID_01500\\1"), None);
    }

    #[test]
    fn plans_exact_minimal_blobs_per_card() {
        let ax200 = plan_for_devices(&["8086:2723".into()]).unwrap();
        assert_eq!(ax200.len(), 1);
        assert_eq!(ax200[0].name, "iwlwifi-cc-a0-68.ucode");

        let rtw89 = plan_for_devices(&["PCI\\VEN_10EC&DEV_8922&SUBSYS_892210EC".into()]).unwrap();
        assert_eq!(rtw89.len(), 5);
        assert_eq!(rtw89[0].name, "rtw8922a_fw.bin");

        let rtl_embedded =
            plan_for_devices(&["10EC:C821".into(), "10EC:C852".into(), "2357:0150".into(), "0BDA:C820".into(), "0BDA:B851".into()]).unwrap();
        assert!(rtl_embedded.is_empty());

        let mtk = plan_for_devices(&["14C3:7925".into(), "14C3:0717".into()]).unwrap();
        assert_eq!(mtk.len(), 2);
        assert_eq!(mtk[0].name, "WIFI_RAM_CODE_MT7925_1_1.bin");

        let qca = plan_for_devices(&["PCI\\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01".into()]).unwrap();
        assert_eq!(qca.len(), 3);
        assert_eq!(qca[0].name, "amss.bin");
        assert_eq!(qca[1].name, "m3.bin");
        assert_eq!(qca[2].name, "board-2.bin");

        let aic = plan_for_devices(&["USB\\VID_A69C&PID_88DE&REV_0100".into()]).unwrap();
        assert_eq!(aic.len(), 3);
        assert_eq!(aic[0].name, "fmacfw_patch_8800dc_u02.bin");
        assert_eq!(aic[1].name, "fmacfw_patch_tbl_8800dc_u02.bin");
        assert_eq!(aic[2].name, "fmacfw_calib_8800dc_u02.bin");

        // 8086:7740 covers AX203, AX211 and (on the FM radio) the BE201 (#347).
        let bz7740 = plan_for_devices(&["8086:7740".into()]).unwrap();
        assert_eq!(bz7740.len(), 5);
        assert!(bz7740.iter().any(|b| b.name == "iwlwifi-bz-b0-fm-c0-c107.ucode"));
        assert!(bz7740.iter().any(|b| b.name == "iwlwifi-bz-b0-hr-b0-100.ucode"));

        // Intel 9560 (9000-series, 8086:A370) fetches official linux-firmware API 46 ucode.
        let iwm9560 = plan_for_devices(&["PCI\\VEN_8086&DEV_A370&SUBSYS_00348086&REV_10\\3&1".into()]).unwrap();
        assert_eq!(iwm9560.len(), 1);
        assert_eq!(iwm9560[0].name, "iwlwifi-9000-pu-b0-jf-b0-46.ucode");
        let iwm9260 = plan_for_devices(&["PCI\\VEN_8086&DEV_2526&SUBSYS_40108086&REV_29\\3&1".into()]).unwrap();
        assert_eq!(iwm9260.len(), 1);
        assert_eq!(iwm9260[0].name, "iwlwifi-9260-th-b0-jf-b0-46.ucode");
        let iwm8265 = plan_for_devices(&["PCI\\VEN_8086&DEV_24FD&SUBSYS_10108086&REV_78\\4&1".into()]).unwrap();
        assert_eq!(iwm8265.len(), 1);
        assert_eq!(iwm8265[0].name, "iwlwifi-8265-36.ucode");
    }

    #[test]
    fn all_known_hashes_are_64_hex_chars() {
        let all_ids = [
            "8086:02F0", "8086:06F0", "8086:34F0", "8086:3DF0", "8086:4DF0", "8086:43F0",
            "8086:A0F0", "8086:2723", "8086:2725", "8086:7A70", "8086:7AF0", "8086:51F0",
            "8086:51F1", "8086:54F0", "8086:7F70", "8086:272B", "8086:7740", "8086:A840",
            "8086:7E40", "8086:E440", "8086:A370", "8086:2526", "8086:24FD", "10EC:8922", "10EC:892B", "10EC:B852", "10EC:B85B", "10EC:C852",
            "10EC:C821", "10EC:C822", "0DB0:991D", "2357:0150", "0BDA:C820", "0BDA:B851", "14C3:7902", "14C3:7920", "14C3:7961", "14C3:0608",
            "14C3:7922", "0B48:7922", "14C3:0616", "14C3:7925", "14C3:0717", "14C3:7927", "14C3:6639",
            "14C3:0738", "17CB:1107", "A69C:88DE",
        ];
        let plan = plan_for_devices(&all_ids.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            .expect("every supported card must map");
        assert_eq!(plan.len(), 52);
        for b in &plan {
            assert_eq!(b.sha256.len(), 64, "bad sha256 len for {}", b.name);
            assert!(
                b.sha256.bytes().all(|c| c.is_ascii_hexdigit()),
                "non-hex sha256 for {}",
                b.name
            );
            let urls = b.urls(None);
            assert_eq!(urls.len(), 3);
            assert_eq!(urls[1], format!("{GITEE_FIRMWARE}/{}", b.name));
            assert!(urls[0].starts_with(match b.origin {
                FirmwareOrigin::ForbiddenItlwm | FirmwareOrigin::Aic8800Dc(_) => {
                    "https://raw.githubusercontent.com/"
                }
                FirmwareOrigin::LinuxFirmware(_) => "https://gitlab.com/",
            }));
            assert_eq!(&b.urls(Some("https://example.org/fw"))[1..], urls.as_slice());
            assert_eq!(b.urls(Some(GITEE_FIRMWARE)).len(), 3);
        }
    }

    #[test]
    fn ensure_firmware_dry_run_and_cache_verification() {
        let dir = tempfile::tempdir().unwrap();
        let report = ensure_firmware(
            &["8086:2723".into()],
            dir.path(),
            &FetchOptions {
                cache_dir: None,
                mirror_base: Some("https://mirror.example.com/fw".into()),
                dry_run: true,
            },
        )
        .unwrap();
        assert_eq!(report.entries.len(), 1);
        assert_eq!(report.entries[0].status, "would-download");
        assert_eq!(
            report.entries[0].source.as_deref(),
            Some("https://mirror.example.com/fw/iwlwifi-cc-a0-68.ucode")
        );
    }

    #[test]
    fn atomic_copy_rejects_corrupt_cache() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("bad.bin");
        let dst = dir.path().join("out.bin");
        fs::write(&src, b"tampered").unwrap();
        let err = atomic_copy(&src, &dst, IWL_CC_A0.sha256).unwrap_err();
        assert!(err.contains("SHA-256"));
        assert!(!dst.exists());
    }
}
