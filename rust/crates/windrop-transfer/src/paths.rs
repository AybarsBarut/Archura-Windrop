// SPDX-License-Identifier: GPL-2.0-only
//! Folder boundaries and collision naming.
use std::{
    fs,
    path::{Component, Path, PathBuf},
};
/// Returns a free path in `folder` for `file_name`, adding ` (1)`, ` (2)`, ...
/// before the extension when the name is already taken.
pub fn unique_destination_path(folder: &Path, file_name: &str) -> PathBuf {
    let candidate = folder.join(file_name);
    if candidate.symlink_metadata().is_err() {
        return candidate;
    }

    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(file_name);
    let extension = path.extension().and_then(|extension| extension.to_str());

    let mut index = 1_u64;
    loop {
        let numbered = match extension {
            Some(extension) => format!("{stem} ({index}).{extension}"),
            None => format!("{stem} ({index})"),
        };
        let candidate = folder.join(numbered);
        if candidate.symlink_metadata().is_err() {
            return candidate;
        }
        index += 1;
    }
}

/// True when `file` resolves to a location strictly inside `folder`.
///
/// Both sides are canonicalized (with a lexical fallback for paths that do not
/// exist yet), so `..` components and symlinks cannot escape the boundary.
pub fn is_inside_folder(file: &Path, folder: &Path) -> bool {
    let (Some(file), Some(folder)) = (resolve(file), resolve(folder)) else {
        return false;
    };
    #[cfg(windows)]
    let (file, folder) = (
        PathBuf::from(file.to_string_lossy().to_lowercase()),
        PathBuf::from(folder.to_string_lossy().to_lowercase()),
    );
    file != folder && file.starts_with(folder)
}

// Resolve each existing component, even after a missing component followed by "..".
// Fail closed for dangling symlinks, inaccessible paths and loops.
fn resolve(path: &Path) -> Option<PathBuf> {
    let absolute = strip_verbatim(&std::env::current_dir().ok()?.join(path));
    if !absolute.components().any(|c| c == Component::ParentDir) {
        return resolve_deepest(&absolute);
    }
    let mut out = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            Component::Normal(p) => {
                out.push(p);
                match out.symlink_metadata() {
                    Ok(_) => out = strip_verbatim(&fs::canonicalize(&out).ok()?),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return None,
                }
            }
            _ => out.push(part.as_os_str()),
        }
    }
    Some(out)
}
// Where `path` really is. A sandbox may refuse to name the drive letter, so there
// the volume's device name stands in: good for comparing, not for opening.
fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    match fs::canonicalize(path) {
        #[cfg(windows)]
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => device_path(path),
        other => other,
    }
}
#[cfg(windows)]
pub(crate) fn device_path(path: &Path) -> std::io::Result<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFinalPathNameByHandleW, FILE_FLAG_BACKUP_SEMANTICS, FILE_NAME_OPENED, VOLUME_NAME_NT,
    };
    // No access is asked for, as in canonicalize. Opening follows every link.
    let file = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut name = vec![0u16; 32768];
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            name.as_mut_ptr(),
            name.len() as u32,
            VOLUME_NAME_NT | FILE_NAME_OPENED,
        )
    } as usize;
    if len == 0 || len >= name.len() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(std::ffi::OsString::from_wide(&name[..len]).into())
}

// Without "..", resolving the deepest component that exists resolves them all. A
// plugin's sandbox may open its own folder but not look at the ones above it.
fn resolve_deepest(absolute: &Path) -> Option<PathBuf> {
    for existing in absolute.ancestors() {
        match real_path(existing) {
            Ok(real) => {
                let rest = absolute.strip_prefix(existing).ok()?;
                let real = strip_verbatim(&real);
                return Some(match rest.as_os_str().is_empty() {
                    true => real,
                    false => real.join(rest),
                });
            }
            // Missing, unless it is a link that leads nowhere.
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && existing
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {}
            Err(_) => return None,
        }
    }
    None
}
fn strip_verbatim(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{}", rest));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}
