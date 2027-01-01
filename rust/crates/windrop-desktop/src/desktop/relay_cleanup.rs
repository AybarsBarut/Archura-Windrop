use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, GetFileInformationByHandle, SetFileInformationByHandle,
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
};

#[derive(PartialEq)]
struct Stamp {
    volume: u32,
    index: (u32, u32),
    modified: (u32, u32),
    size: (u32, u32),
}

fn stamp(file: &File) -> Option<Stamp> {
    // SAFETY: the file owns a live handle and info is a writable output buffer.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } == 0
        || info.dwFileAttributes
            & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_READONLY)
            != 0
        || info.nNumberOfLinks != 1
        || (info.nFileIndexHigh, info.nFileIndexLow) == (0, 0)
    {
        return None;
    }
    Some(Stamp {
        volume: info.dwVolumeSerialNumber,
        index: (info.nFileIndexHigh, info.nFileIndexLow),
        modified: (
            info.ftLastWriteTime.dwHighDateTime,
            info.ftLastWriteTime.dwLowDateTime,
        ),
        size: (info.nFileSizeHigh, info.nFileSizeLow),
    })
}

fn complete(state: &str, protocol: &str, msg: &Value, count: usize) -> bool {
    if state != "sent" || protocol.starts_with("plugin:") {
        return false;
    }
    match msg.get("allFilesSent") {
        Some(v) if v != true => return false,
        None if protocol == "localsend" => return false,
        _ => {}
    }
    if let Some(total) = msg.get("total") {
        let done = msg
            .get("done")
            .or_else(|| msg.get("sent"))
            .and_then(Value::as_u64);
        if done.is_none() || done != total.as_u64() {
            return false;
        }
    }
    if let Some(list) = msg.get("sentItems") {
        let Some(items) = list.as_array() else {
            return false;
        };
        let mut seen = vec![false; count];
        for item in items {
            let Some(i) = item.as_u64().filter(|&i| i < count as u64) else {
                return false;
            };
            seen[i as usize] = true;
        }
        return items.len() == count && seen.into_iter().all(|v| v);
    }
    true
}

// Keep the original handles alive so a replacement cannot reuse an old file ID.
pub(super) struct Batch {
    root: PathBuf,
    files: Vec<(PathBuf, File, Stamp)>,
}

impl Batch {
    pub(super) fn capture(root: &Path, paths: &[String]) -> Option<Self> {
        let root = root.canonicalize().ok()?;
        let mut files = Vec::new();
        for path in paths {
            let path = PathBuf::from(path);
            if !path.canonicalize().ok()?.starts_with(&root) {
                return None;
            }
            let file = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&path)
                .ok()?;
            let original = stamp(&file)?;
            files.push((path, file, original));
        }
        (!files.is_empty()).then_some(Self { root, files })
    }

    pub(super) fn finish(self, root: &Path, state: &str, protocol: &str, msg: &Value) -> bool {
        if !complete(state, protocol, msg, self.files.len())
            || root.canonicalize().ok().as_ref() != Some(&self.root)
        {
            return false;
        }
        // Validate the entire batch before marking any file for deletion. Use the
        // verified handles for deletion so a later path change cannot redirect it.
        let mut handles = Vec::new();
        for (path, _, original) in &self.files {
            let Ok(file) = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES | DELETE)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
            else {
                return false;
            };
            if stamp(&file).as_ref() != Some(original)
                || !path.canonicalize().is_ok_and(|p| p.starts_with(&self.root))
            {
                return false;
            }
            handles.push(file);
        }
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
        handles.iter().all(|file| {
            // SAFETY: file stays live and the buffer matches FileDispositionInfo.
            unsafe {
                SetFileInformationByHandle(
                    file.as_raw_handle() as _,
                    FileDispositionInfo,
                    (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                    std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
                ) != 0
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn only_complete_batches_qualify() {
        for state in ["failed", "declined", "cancelled", "partial"] {
            assert!(!complete(state, "airdrop", &json!({}), 2));
        }
        for msg in [
            json!({}),
            json!({"allFilesSent":false}),
            json!({"allFilesSent":true,"sentItems":[0,0]}),
            json!({"allFilesSent":true,"done":1,"total":2}),
        ] {
            assert!(!complete("sent", "localsend", &msg, 2));
        }
        assert!(complete(
            "sent",
            "localsend",
            &json!({"allFilesSent":true,"sentItems":[1,0]}),
            2
        ));
    }

    #[test]
    fn preserve_batch_on_change_then_clean_unchanged_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let paths = [a.display().to_string(), b.display().to_string()];
        let capture = || Batch::capture(root, &paths).unwrap();
        let batch = capture();
        fs::rename(&b, root.join("old")).unwrap();
        fs::write(&b, "b").unwrap();
        assert!(!batch.finish(root, "sent", "airdrop", &json!({})));
        assert!(a.exists() && b.exists());
        assert!(!capture().finish(root, "sent", "localsend", &json!({"allFilesSent":false})));
        assert!(a.exists() && b.exists());
        assert!(capture().finish(root, "sent", "airdrop", &json!({})));
        assert!(!a.exists() && !b.exists() && root.join("old").exists());
    }
}
