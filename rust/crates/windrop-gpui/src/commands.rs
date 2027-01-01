// SPDX-License-Identifier: GPL-2.0-only
use windrop_core::l10n::L;
#[cfg(debug_assertions)]
use windrop_core::runtime::CoreRuntime;
use windrop_win_shell::clipboard;
use serde_json::{Value, json};
use std::time::Duration;
type Reply = Result<Value, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
#[rustfmt::skip]
#[path="../../windrop-desktop/src/desktop/selftests.rs"]
mod selftests;
pub(crate) mod theme {
    use super::Value;
    use std::sync::OnceLock;
    include!("../../windrop-desktop/src/desktop/theme_shared.rs");
}
pub(crate) mod packs {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::{
        collections::{HashMap, HashSet},
        fs,
        io::{Cursor, Read},
        path::Path,
    };
    include!("../../windrop-desktop/src/desktop/packs_shared.rs");
    /// A theme for the native client, which reads its files when it is used.
    pub(crate) fn load(path: &Path) -> Reply {
        let mut t = validate(path)?;
        t["_source"] = json!(path.to_string_lossy());
        Ok(t)
    }
    /// Reads a manifest that is not in a file yet.
    pub(crate) fn check(bytes: &[u8]) -> Reply {
        let mut t: Value = serde_json::from_slice(bytes).map_err(err)?;
        if t.is_object() && t["schemaVersion"].is_null() {
            t["schemaVersion"] = json!(3);
        }
        parse(&serde_json::to_vec(&t).map_err(err)?)
    }
    /// The files of a pack that `parse` has already accepted, by name.
    pub(crate) fn resources(path: &Path) -> HashMap<String, Vec<u8>> {
        let mut out = HashMap::new();
        let bytes = fs::File::open(path)
            .map_err(err)
            .and_then(|f| read_limit(f, PACK))
            .unwrap_or_default();
        if !bytes.starts_with(b"PK") {
            out.insert("theme.json".into(), bytes);
            return out;
        }
        let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(bytes)) else { return out };
        let mut total = 0;
        for i in 0..zip.len().min(64) {
            let Ok(mut file) = zip.by_index(i) else { continue };
            let Ok(name) = file.name().map(|n| n.into_owned()) else { continue };
            let font = name.starts_with("fonts/");
            if file.is_dir()
                || !(font || name.starts_with("assets/") || matches!(name.as_str(), "theme.json" | "styles.css"))
            {
                continue;
            }
            let Ok(data) = read_limit(&mut file, if font { FONT } else { ASSET }) else { continue };
            total += data.len();
            if total > 2 * PACK {
                break;
            }
            out.insert(name, data);
        }
        out
    }
    pub(crate) fn allowed(id: &str) -> bool {
        safe_id(id)
    }
    pub(crate) fn read_pack(path: &Path) -> Result<(Vec<u8>, Value), String> {
        let bytes = read_limit(fs::File::open(path).map_err(err)?, PACK)?;
        let t = parse(&bytes)?;
        Ok((bytes, t))
    }
}
pub fn handle(args: &mut Vec<String>) -> Result<bool, Box<dyn std::error::Error>> {
    if selftests::run(args)? {
        return Ok(true);
    }
    match args.first().map(String::as_str) {
        Some("--plugin-op") => std::process::exit(super::live::plugin_cli(args)?),
        Some("--validate-theme") => {
            let p = packs::validate(std::path::Path::new(args.get(1).ok_or("missing path")?))?;
            println!("{} v{}", p["id"], p["schemaVersion"]);
            for note in p["_warnings"].as_array().into_iter().flatten() {
                println!("  {}", note.as_str().unwrap_or_default());
            }
            return Ok(true);
        }
        #[cfg(debug_assertions)]
        Some("--rust-desktop-smoke") => {
            tokio::runtime::Runtime::new()?
                .block_on(selftests::desktop_smoke(args.get(1).ok_or("mode")?))?;
            return Ok(true);
        }
        _ => {}
    }
    if let Some(i) = args
        .iter()
        .position(|a| a == "--after")
        .filter(|i| i + 1 < args.len())
    {
        if let Ok(pid) = args[i + 1].parse::<u32>() {
            use windows_sys::Win32::{
                Foundation::CloseHandle,
                System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
            };
            unsafe {
                let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
                if !handle.is_null() {
                    WaitForSingleObject(handle, 20_000);
                    CloseHandle(handle);
                }
            }
        }
        args.drain(i..i + 2);
    }

    Ok(false)
}
