// SPDX-License-Identifier: GPL-2.0-only
//! Fixed-size, non-sparse samples. The benchmark clock excludes both hashing passes.
use rand::{RngCore, rngs::OsRng};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::Builder;
pub const BYTES: u64 = 1_000_000_000;
const BLOCK: usize = 1_000_000;
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "竞速文件不完整或已更改，请重新生成",
    )
}
pub fn create(
    dir: &Path,
    mut progress: impl FnMut(u64) -> io::Result<()>,
) -> io::Result<(PathBuf, String)> {
    if !dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "请选择存在的文件夹",
        ));
    }
    let mut part = Builder::new()
        .prefix(".nekorace-")
        .suffix(".part")
        .tempfile_in(dir)?;
    let mut buf = vec![0u8; BLOCK];
    let mut rng = OsRng;
    let mut sha = Sha256::new();
    for i in 1..=BYTES / BLOCK as u64 {
        rng.try_fill_bytes(&mut buf).map_err(io::Error::other)?;
        part.write_all(&buf)?;
        sha.update(&buf);
        if i % 50 == 0 && i < 1000 {
            progress(i / 10)?;
        }
    }
    part.as_file().sync_all()?;
    let digest = hex::encode(sha.finalize());
    let dest = dir.join(format!("nekorace-{}.bin", &digest[..24]));
    part.persist_noclobber(&dest).map_err(|e| e.error)?;
    Ok((dest, digest))
}
pub fn verify(path: &Path, digest: &str) -> io::Result<()> {
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() != BYTES {
        return Err(invalid());
    }
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; BLOCK];
    for _ in 0..BYTES / BLOCK as u64 {
        file.read_exact(&mut buf)?;
        sha.update(&buf)
    }
    if file.read(&mut buf[..1])? != 0 || hex::encode(sha.finalize()) != digest {
        return Err(invalid());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interruption_leaves_folder_untouched() {
        let dir = tempfile::tempdir_in(".").unwrap();
        let keep = dir.path().join("nekorace.bin");
        std::fs::write(&keep, b"keep").unwrap();
        assert!(create(dir.path(), |_| Err(io::Error::other("cancel"))).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(std::fs::read(&keep).unwrap(), b"keep");
        assert!(verify(&keep, "").is_err());
    }
    #[test]
    #[ignore = "writes a real 1 GB sample"]
    fn full_size() {
        let dir = tempfile::tempdir_in(".").unwrap();
        let mut ticks = vec![];
        let (path, hash) = create(dir.path(), |n| {
            ticks.push(n);
            Ok(())
        })
        .unwrap();
        assert_eq!(ticks, (5..100).step_by(5).collect::<Vec<_>>());
        assert_eq!(path.metadata().unwrap().len(), BYTES);
        verify(&path, &hash).unwrap();
        println!(
            "PASS directory={:?} bytes={} sha256={hash}",
            dir.path(),
            BYTES
        );
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .write_all(&[0; 4096])
            .unwrap();
        assert!(verify(&path, &hash).is_err());
        dir.close().unwrap();
    }
}
