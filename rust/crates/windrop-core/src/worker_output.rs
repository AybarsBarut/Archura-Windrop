// SPDX-License-Identifier: GPL-2.0-only
//! Output pipes for long-running workers. The Windows parent must use
//! synchronous handles for Tokio's blocking file reads, including after
//! long periods with no output. Keep stdin and child supervision with Tokio.

use std::io;
use tokio::process::{Child, Command};

#[cfg(windows)]
pub(crate) fn spawn(mut cmd: Command) -> io::Result<(Child, tokio::fs::File, tokio::fs::File)> {
    use std::os::windows::io::OwnedHandle;

    fn reader(pipe: io::PipeReader) -> tokio::fs::File {
        tokio::fs::File::from_std(std::fs::File::from(OwnedHandle::from(pipe)))
    }

    let (stdout, out) = io::pipe()?;
    let (stderr, err) = io::pipe()?;
    let child = cmd.stdout(out).stderr(err).spawn()?;
    // Command retains the parent's copies of both writers until dropped.
    drop(cmd);
    Ok((child, reader(stdout), reader(stderr)))
}

#[cfg(not(windows))]
pub(crate) fn spawn(
    mut cmd: Command,
) -> io::Result<(Child, tokio::process::ChildStdout, tokio::process::ChildStderr)> {
    use std::process::Stdio;

    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| io::Error::other("child stdout unavailable"))?;
    let stderr = child.stderr.take().ok_or_else(|| io::Error::other("child stderr unavailable"))?;
    Ok((child, stdout, stderr))
}
