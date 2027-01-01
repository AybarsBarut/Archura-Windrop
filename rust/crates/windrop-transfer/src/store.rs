// SPDX-License-Identifier: GPL-2.0-only
//! Creating received files without clobbering anything, and marking them as
//! coming from the Internet zone.
use super::names::{casefold, numbered, shortcut_name, split_ext, MAX_NAME_ATTEMPTS};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

#[cfg(windows)]
use std::path::PathBuf;
/// Create dest/name atomically, numbering it past any file that exists.
pub fn open_new(dest: &Path, name: &str) -> io::Result<(String, File)> {
    open_new_from(dest, name, 0).map(|(name, file, _)| (name, file))
}

/// A per-archive cursor avoids retrying every collision for every file.
/// The cursor never replaces the atomic create_new check.
pub fn open_new_from(dest: &Path, name: &str, start: u32) -> io::Result<(String, File, u32)> {
    for i in start..MAX_NAME_ATTEMPTS {
        let cand = numbered(name, i);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest.join(&cand))
        {
            Ok(f) => return Ok((cand, f, i + 1)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        name.to_string(),
    ))
}

/// The first number under which no file in dest has this stem, whatever its
/// extension; 0 stands for the bare stem.
pub fn free_number(dest: &Path, stem: &str) -> io::Result<u32> {
    let taken = occupied_stems(dest)?;
    first_free(&taken, stem)
}

pub fn occupied_stems(dest: &Path) -> io::Result<std::collections::HashSet<String>> {
    Ok(std::fs::read_dir(dest)?
        .filter_map(|e| e.ok())
        .map(|e| casefold(split_ext(&e.file_name().to_string_lossy()).0))
        .collect())
}

pub fn first_free(taken: &std::collections::HashSet<String>, stem: &str) -> io::Result<u32> {
    // The caller already removed the extension. Splitting again would check
    // trip-1.01 while numbered("trip.01.MOV", 1) writes trip.01-1.MOV.
    let key = casefold(stem);
    if !taken.contains(&key) {
        return Ok(0);
    }
    (1..MAX_NAME_ATTEMPTS)
        .find(|n| !taken.contains(&format!("{key}-{n}")))
        .ok_or_else(|| io::Error::new(io::ErrorKind::AlreadyExists, stem.to_string()))
}

/// Tag a stored file as untrusted. Only NTFS has the stream this lives in.
pub fn mark_as_downloaded(path: &Path) {
    DownloadMarker::mark_path(path, None);
}

/// A character that would break a stored shortcut into more keys.
pub fn link_breaking(url: &str) -> bool {
    url.chars()
        .any(|c| (c as u32) <= 0x20 || (0x7f..=0x9f).contains(&(c as u32)))
}

/// Write a received URL as an inert .url shortcut; returns the stored name.
pub fn store_link(url: &str, dest: &Path) -> io::Result<String> {
    let rest = url.split_once("://").map(|x| x.1).unwrap_or(url);
    let (netloc, path) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let stem: Vec<&str> = [netloc, last]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect();
    let wanted = shortcut_name(&stem.join("-"));
    let (name, mut f) = open_new(dest, &wanted)?;
    f.write_all(format!("[InternetShortcut]\r\nURL={url}\r\n").as_bytes())?;
    drop(f);
    mark_as_downloaded(&dest.join(&name));
    Ok(name)
}
pub fn is_reparse_point(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

// ---------------------------------------------------------------------------
// DownloadMarker (DownloadMarker.cs)
// ---------------------------------------------------------------------------

/// Windows Mark-of-the-Web (`Zone.Identifier` NTFS alternate data stream, `ZoneId=3`).
///
/// Mirrors `app/Windrop.Core/Transfers/DownloadMarker.cs`.
pub struct DownloadMarker;

impl DownloadMarker {
    pub const ZONE_CONTENT: &'static str = "[ZoneTransfer]\r\nZoneId=3\r\n";

    /// Best-effort Mark-of-the-Web tagger for a received file or directory tree.
    ///
    /// - When `root_folder` is provided, refuses to mark anything outside it.
    /// - Never traverses or marks reparse points (symlinks/junctions).
    /// - Silently ignored on filesystems without NTFS ADS (e.g. FAT32/exFAT) or
    ///   inaccessible paths.
    pub fn mark_path(path: impl AsRef<Path>, root_folder: Option<&Path>) {
        let path = path.as_ref();
        if path.as_os_str().is_empty() {
            return;
        }
        if let Some(root) = root_folder {
            if !crate::paths::is_inside_folder(path, root) {
                return;
            }
        }
        let Ok(meta) = fs::symlink_metadata(path) else {
            return;
        };
        if is_reparse_point(&meta) {
            return;
        }
        if meta.is_dir() {
            Self::mark_directory(path, root_folder);
        } else {
            Self::mark_file(path);
        }
    }

    fn mark_directory(dir: &Path, root_folder: Option<&Path>) {
        let mut stack = vec![dir.to_path_buf()];
        while let Some(current) = stack.pop() {
            let Ok(entries) = fs::read_dir(&current) else {
                continue;
            };
            for entry in entries.flatten() {
                let entry_path = entry.path();
                if let Some(root) = root_folder {
                    if !crate::paths::is_inside_folder(&entry_path, root) {
                        continue;
                    }
                }
                let Ok(meta) = fs::symlink_metadata(&entry_path) else {
                    continue;
                };
                if is_reparse_point(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    stack.push(entry_path);
                } else {
                    Self::mark_file(&entry_path);
                }
            }
        }
    }

    fn mark_file(file_path: &Path) {
        #[cfg(windows)]
        {
            let mut ads = file_path.as_os_str().to_os_string();
            ads.push(":Zone.Identifier");
            let _ = fs::write(PathBuf::from(ads), Self::ZONE_CONTENT.as_bytes());
        }
        #[cfg(not(windows))]
        {
            let _ = file_path;
        }
    }

    /// Reads the `Zone.Identifier` ADS of a file on Windows (primarily for verification/tests).
    #[cfg(windows)]
    pub fn read_zone_identifier(file_path: impl AsRef<Path>) -> io::Result<String> {
        let mut ads = file_path.as_ref().as_os_str().to_os_string();
        ads.push(":Zone.Identifier");
        fs::read_to_string(PathBuf::from(ads))
    }
}
