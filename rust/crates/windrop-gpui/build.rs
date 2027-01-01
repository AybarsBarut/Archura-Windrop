// Modified by Archura (2027) for Archura Windrop v2.0.0.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        const ICON: &str = "../../../app/assets/windrop.ico";
        const INSTALLER: &str = "../../../installer/windrop.iss";
        println!("cargo:rerun-if-changed={ICON}");
        println!("cargo:rerun-if-changed={INSTALLER}");
        let script = std::fs::read_to_string(INSTALLER).expect("installer version");
        let version = script.lines()
            .find_map(|line| line.strip_prefix("#define AppVersion \""))
            .and_then(|v| v.strip_suffix('"')).expect("AppVersion");
        let mut parts = version.split('-').next().unwrap().split('.');
        let numeric = (0..4).fold(0u64, |n, _| {
            (n << 16) | u64::from(parts.next().unwrap_or("0").parse::<u16>().expect("version component"))
        });
        use tauri_winres::{VersionInfo, WindowsResource};
        WindowsResource::new()
            .set_icon(ICON)
            .set("ProductName", "Archura Windrop")
            .set("FileDescription", "Archura Windrop")
            .set("CompanyName", "Archura")
            .set("OriginalFilename", "windrop.exe")
            .set("FileVersion", version)
            .set("ProductVersion", version)
            .set_version_info(VersionInfo::FILEVERSION, numeric)
            .set_version_info(VersionInfo::PRODUCTVERSION, numeric)
            .compile().expect("embed Archura Windrop icon and version");
        // gpui_platform selects gpui/windows-manifest on Windows. It embeds
        // common controls v6, Win10 compatibility and PerMonitorV2 under ID 1.
        // Linking another manifest under the same ID breaks CVTRES.
    }
}
