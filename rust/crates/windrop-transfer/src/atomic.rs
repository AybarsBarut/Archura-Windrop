// SPDX-License-Identifier: GPL-2.0-only
//! A same-directory staging file. TempPath owns cleanup until publication.
use crate::{
    names::sanitize_incoming_name,
    paths::{is_inside_folder, unique_destination_path},
    store::DownloadMarker,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::TempPath;
use tokio::io::AsyncWriteExt;

struct Staging {
    path: TempPath,
    folder: PathBuf,
    limit: u64,
    len: u64,
    hash: Option<Sha256>,
}
impl Staging {
    fn check(&self, n: usize) -> io::Result<()> {
        if n as u64 > self.limit - self.len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "more data than announced",
            ));
        }
        Ok(())
    }
    fn record(&mut self, data: &[u8]) {
        self.len += data.len() as u64;
        if let Some(h) = &mut self.hash {
            h.update(data)
        }
    }
    fn digest(&self) -> Option<String> {
        self.hash.clone().map(|h| hex::encode(h.finalize()))
    }
    fn publish(mut self, name: &str) -> io::Result<PathBuf> {
        let name = sanitize_incoming_name(name);
        if !is_inside_folder(&self.path, &self.folder)
            || crate::store::is_reparse_point(&self.path.symlink_metadata()?)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        loop {
            let dest = unique_destination_path(&self.folder, &name);
            if !is_inside_folder(&dest, &self.folder) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            match self.path.persist_noclobber(&dest) {
                Ok(()) => {
                    DownloadMarker::mark_path(&dest, Some(&self.folder));
                    return Ok(dest);
                }
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => self.path = e.path,
                Err(e) => return Err(e.error),
            }
        }
    }
}

/// The file handle drops before the cleanup guard, including on error.
pub struct AtomicTempFile {
    file: File,
    stage: Staging,
}
impl AtomicTempFile {
    pub fn new(folder: &Path, limit: u64, hash: bool) -> io::Result<Self> {
        let folder = match fs::canonicalize(folder) {
            // A plugin's sandbox can refuse this for a folder it may write to.
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => std::path::absolute(folder)?,
            other => other?,
        };
        let (file, path) = tempfile::Builder::new()
            .prefix(".windrop-")
            .suffix(".part")
            .rand_bytes(16)
            .tempfile_in(&folder)?
            .into_parts();
        if !is_inside_folder(&path, &folder) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(Self {
            file,
            stage: Staging {
                path,
                folder,
                limit,
                len: 0,
                hash: hash.then(Sha256::new),
            },
        })
    }
    pub fn bytes_written(&self) -> u64 {
        self.stage.len
    }
    pub fn sha256(&self) -> Option<String> {
        self.stage.digest()
    }
    pub fn commit(mut self, name: &str) -> io::Result<PathBuf> {
        self.flush()?;
        drop(self.file);
        self.stage.publish(name)
    }
}
impl Write for AtomicTempFile {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.stage.check(b.len())?;
        let n = self.file.write(b)?;
        self.stage.record(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
pub struct AsyncAtomicTempFile {
    file: tokio::fs::File,
    stage: Staging,
}
impl AsyncAtomicTempFile {
    pub async fn new(folder: &Path, limit: u64, hash: bool) -> io::Result<Self> {
        let folder = folder.to_owned();
        let AtomicTempFile { file, stage } =
            tokio::task::spawn_blocking(move || AtomicTempFile::new(&folder, limit, hash))
                .await??;
        Ok(Self {
            file: tokio::fs::File::from_std(file),
            stage,
        })
    }
    pub async fn write_all(&mut self, b: &[u8]) -> io::Result<()> {
        self.stage.check(b.len())?;
        self.file.write_all(b).await?;
        self.stage.record(b);
        Ok(())
    }
    pub fn bytes_written(&self) -> u64 {
        self.stage.len
    }
    pub fn sha256(&self) -> Option<String> {
        self.stage.digest()
    }
    /// Flush asynchronous work before entering the session's synchronous commit section.
    pub async fn finish(mut self) -> io::Result<AtomicTempFile> {
        self.file.flush().await?;
        Ok(AtomicTempFile {
            file: self.file.into_std().await,
            stage: self.stage,
        })
    }
    pub async fn commit(self, name: &str) -> io::Result<PathBuf> {
        self.finish().await?.commit(name)
    }
}
