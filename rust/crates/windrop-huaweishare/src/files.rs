// SPDX-License-Identifier: GPL-3.0-only
//! Files on this PC: what may be sent, and received files until all are there.
use crate::{
    dfile::{MAX_FILE, MAX_FILES},
    wire::bad,
};
use std::{
    collections::HashSet,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::{Builder, NamedTempFile, TempPath};

#[derive(Clone, Debug)]
pub struct Outgoing {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

/// Two files of one name get numbers: a batch may not repeat a name.
pub fn outgoing(paths: &[PathBuf]) -> io::Result<Vec<Outgoing>> {
    if paths.is_empty() || paths.len() > MAX_FILES {
        return Err(bad("unsupported number of files"));
    }
    let mut used = HashSet::new();
    let mut files = Vec::new();
    for path in paths {
        let info = path.metadata()?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if !info.is_file() || info.len() > MAX_FILE {
            return Err(bad("only files within the DFile size limit can be sent"));
        }
        let name = (0..)
            .map(|n| numbered(&name, n, 255))
            .find(|n| used.insert(n.to_lowercase()));
        files.push(Outgoing {
            path: path.clone(),
            name: name.unwrap_or_default(),
            size: info.len(),
        });
    }
    Ok(files)
}

/// `name (2).ext`, with the stem cut so that the whole fits `limit` bytes.
fn numbered(name: &str, n: usize, limit: usize) -> String {
    let dot = name.rfind('.').filter(|i| *i > 0 && name.len() - i <= 50);
    let (mut stem, ext) = name.split_at(dot.unwrap_or(name.len()));
    let mark = if n == 0 {
        String::new()
    } else {
        format!(" ({n})")
    };
    while stem.len() + mark.len() + ext.len() > limit {
        let last = stem.char_indices().next_back();
        stem = &stem[..last.map_or(0, |(i, _)| i)];
    }
    format!("{stem}{mark}{ext}")
}

/// A name Windows accepts, without folders.
fn safe_name(raw: &str) -> String {
    let leaf = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    // Direction overrides can make an .exe look like a picture.
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    };
    let name: String = leaf
        .chars()
        .filter(|c| !hidden(*c))
        .map(|c| if "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    let name = name.trim_start().trim_end_matches(['.', ' ']);
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let port = |p: &str| {
        let digit = stem.strip_prefix(p).filter(|d| d.chars().count() == 1);
        digit.is_some_and(|d| "0123456789¹²³".contains(d))
    };
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    );
    match name {
        "" => "file".into(),
        _ if device || port("COM") || port("LPT") => numbered(&format!("_{name}"), 0, 240),
        _ => numbered(name, 0, 240),
    }
}

/// A received file under a temporary name, deleted unless published.
pub struct Staged {
    raw: String,
    folder: PathBuf,
    open: Option<NamedTempFile>,
    closed: Option<TempPath>,
}

impl Staged {
    pub fn new(name: &str, folder: &Path) -> Self {
        Self {
            raw: name.into(),
            folder: folder.into(),
            open: None,
            closed: None,
        }
    }
    pub fn is_named(&self, name: &str) -> bool {
        self.raw == name
    }

    /// The file exists only from its first byte on, and its handle closes with
    /// the last: a batch can have thousands.
    pub fn write(&mut self, data: &[u8], last: bool) -> io::Result<()> {
        if self.open.is_none() {
            let mut file = Builder::new();
            file.prefix(".windrop-").suffix(".part");
            self.open = Some(file.tempfile_in(&self.folder)?);
        }
        if let Some(file) = &mut self.open {
            file.write_all(data)?;
        }
        if last {
            self.closed = self.open.take().map(NamedTempFile::into_temp_path);
        }
        Ok(())
    }

    /// Gives all files their names, or removes them again.
    pub fn publish(files: Vec<Self>, folder: &Path) -> io::Result<Vec<PathBuf>> {
        let mut stored: Vec<PathBuf> = Vec::new();
        for mut file in files {
            match file.place(folder) {
                Ok(path) => stored.push(path),
                Err(e) => {
                    for path in stored {
                        let _ = std::fs::remove_file(path);
                    }
                    return Err(e);
                }
            }
        }
        Ok(stored)
    }

    fn place(&mut self, folder: &Path) -> io::Result<PathBuf> {
        if self.closed.is_none() {
            self.write(&[], true)?;
        }
        let mut path = self
            .closed
            .take()
            .ok_or_else(|| bad("the file is not complete"))?;
        // Mark of the Web: SmartScreen and Protected View apply.
        let mut zone = path.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        let _ = std::fs::write(zone, "[ZoneTransfer]\r\nZoneId=3\r\n");
        let name = safe_name(&self.raw);
        for n in 0..10_000 {
            let target = folder.join(numbered(&name, n, 250));
            match path.persist_noclobber(&target) {
                Ok(()) => return Ok(target),
                Err(e) if target.exists() => path = e.path,
                Err(e) => return Err(e.error),
            }
        }
        Err(bad("too many files of this name"))
    }
}

pub fn free_space(folder: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    let none = std::ptr::null_mut();
    // SAFETY: a terminated path and a valid output pointer.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, none, none) };
    (ok != 0).then_some(free)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_a_phone_stay_in_the_folder() {
        for (raw, safe) in [
            ("../../a.txt", "a.txt"),
            ("C:\\x\\照片:1?.jpg", "照片_1_.jpg"),
            ("con.txt", "_con.txt"),
            ("COM1", "_COM1"),
            ("a\u{202e}gpj.exe. .", "agpj.exe"),
            ("..", "file"),
        ] {
            assert_eq!(safe_name(raw), safe);
        }
        assert!(safe_name(&"中".repeat(200)).len() <= 240);
    }

    #[test]
    fn a_batch_is_published_whole_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "old").unwrap();
        let mut one = Staged::new("a.txt", dir.path());
        one.write(b"n", false).unwrap();
        one.write(b"ew", true).unwrap();
        let empty = Staged::new("b", dir.path());
        let paths = Staged::publish(vec![one, empty], dir.path()).unwrap();
        assert_eq!(paths, [dir.path().join("a (1).txt"), dir.path().join("b")]);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"new");
        let mut dropped = Staged::new("c", dir.path());
        dropped.write(b"x", false).unwrap();
        drop(dropped);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn repeated_names_are_numbered_for_the_phone() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("x");
        std::fs::create_dir(&other).unwrap();
        let paths = [dir.path().join("A.txt"), other.join("a.TXT")];
        paths.iter().for_each(|p| std::fs::write(p, "1").unwrap());
        let names: Vec<_> = outgoing(&paths)
            .unwrap()
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(names, ["A.txt", "a (1).TXT"]);
        assert!(outgoing(&[other]).is_err(), "folders");
    }
}
