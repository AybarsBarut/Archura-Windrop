// SPDX-License-Identifier: GPL-2.0-only
//! Daemon process spawning, `awdld.exe` capability probing, deterministic per-boot
//! AWDL MAC derivation, and orderly daemon shutdown.
//!
//! Ported from `app/service/Supervisor.Launch.cs` and `app/service/Radio/RadioBackends.cs`.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// The service owns the only handle. Closing it (including on a service
// crash) releases the radio and pipe without killing unrelated processes.
#[cfg(windows)]
fn daemon_job() -> io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation,
            std::ptr::addr_of!(limits).cast(), std::mem::size_of_val(&limits) as u32) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }
}

/// Timeout for probing `awdld.exe` CLI flags (`-H -M 1500 -Z` / `-a ... -Z`).
pub const AWDLD_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Default graceful `"quit"` wait for non-MTK radios (Intel/RTW89).
pub const RADIO_QUIT_TIMEOUT: Duration = Duration::from_secs(6);
/// Extended graceful `"quit"` wait for MT7921/MT7922 radios (`FinishScanBeforeStop`).
pub const MTK_RADIO_QUIT_TIMEOUT: Duration = Duration::from_secs(12);
/// Wait for radios that exit automatically once `awdld` closes the pipe.
pub const PIPE_CLOSE_STOP_TIMEOUT: Duration = Duration::from_secs(3);
/// Post-kill wait bound so a wedged child cannot stall shutdown indefinitely.
pub const FORCE_KILL_WAIT: Duration = Duration::from_secs(5);

const READER_DRAIN_WAIT: Duration = Duration::from_millis(200);
const DOTNET_UNIX_EPOCH_OFFSET_SECS: i128 = 62_135_596_800;

/// How the service stops a chip's radio so the card is safe to hand back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RadioStop {
    /// `"quit"` on stdin, wait for exit; a non-zero exit code marks the stop unclean.
    QuitCheckExit,
    /// `"quit"` on stdin, wait for exit (orderly WFDMA/firmware power-down).
    Quit,
    /// Exits by itself once `awdld` drops the pipe; wait briefly, then exit code counts.
    ExitsOnPipeClose,
    /// Terminated immediately.
    #[default]
    Kill,
}

/// Outcome of stopping a [`DaemonChild`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopOutcome {
    /// True when the daemon exited cleanly according to its [`RadioStop`] policy.
    pub clean: bool,
    /// Process exit code if it exited before a forced kill.
    pub exit_code: Option<i32>,
    /// True when the process had to be forcibly terminated.
    pub forced_kill: bool,
}

/// Options governing [`kill_daemons`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KillDaemonsOptions {
    pub radio_stop: RadioStop,
    /// When true (MT7921/MT7922), stop `radio` before `awdld` and use the 12 s quit timeout.
    pub finish_scan_before_stop: bool,
    /// Optional explicit radio shutdown timeout (mainly for deterministic tests).
    pub timeout_override: Option<Duration>,
}

/// Derives the per-boot AWDL MAC address (`02:xx:xx:xx:xx:xx`) from machine identity
/// and boot timestamp using 64-bit FNV-1a.
///
/// Matches C# `Supervisor.StableAwdlMac()` byte-for-byte:
/// concatenates `machine_guid`, `volume_serial` as 8 lowercase hex digits, and
/// `boot_seconds` as 16 lowercase hex digits, then folds each UTF-16 code unit's
/// low byte through 64-bit FNV-1a (`14695981039346656037`, prime `1099511628211`).
pub fn stable_awdl_mac_from_parts(
    machine_guid: &str,
    volume_serial: u32,
    boot_seconds: i64,
) -> String {
    let input = format!("{machine_guid}{volume_serial:08x}{boot_seconds:016x}");
    let mut hash: u64 = 14_695_981_039_346_656_037;
    for unit in input.encode_utf16() {
        hash = (hash ^ u64::from(unit as u8)).wrapping_mul(1_099_511_628_211);
    }
    format!(
        "02:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        (hash >> 32) & 0xff,
        (hash >> 24) & 0xff,
        (hash >> 16) & 0xff,
        (hash >> 8) & 0xff,
        hash & 0xff,
    )
}

/// Returns the cached per-boot locally-administered AWDL MAC for this host.
///
/// On Windows, reads `HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid`, the `C:\`
/// volume serial (`GetVolumeInformationW`), and boot time derived from `GetTickCount64`
/// (in .NET epoch seconds, matching C# `Supervisor.StableAwdlMac()`).
pub fn stable_awdl_mac() -> &'static str {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED.get_or_init(|| {
        let (guid, serial, boot_seconds) = read_host_boot_identity();
        stable_awdl_mac_from_parts(&guid, serial, boot_seconds)
    })
}

#[cfg(windows)]
fn read_host_boot_identity() -> (String, u32, i64) {
    let guid = read_machine_guid().unwrap_or_default();
    let serial = read_system_volume_serial().unwrap_or(0);
    let tick_ms = unsafe {
        windows_sys::Win32::System::SystemInformation::GetTickCount64()
    };
    let now_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i128;
    let dotnet_now_ms = DOTNET_UNIX_EPOCH_OFFSET_SECS * 1000 + now_unix_ms;
    let boot_seconds = ((dotnet_now_ms - i128::from(tick_ms)) / 1000) as i64;
    // Wall clock and tick count are sampled separately, so their quotient can
    // jitter by one second across service restarts in the same Windows boot.
    // A minute bucket is deterministic for this boot timestamp and absorbs it.
    let boot_seconds = ((boot_seconds + 30).div_euclid(60)) * 60;
    (guid, serial, boot_seconds)
}

#[cfg(not(windows))]
fn read_host_boot_identity() -> (String, u32, i64) {
    let now_unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i128;
    let boot_seconds = (((DOTNET_UNIX_EPOCH_OFFSET_SECS + now_unix_secs) as i64 + 30)
        .div_euclid(60)) * 60;
    (String::new(), 0, boot_seconds)
}

#[cfg(windows)]
fn read_machine_guid() -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
        KEY_WOW64_64KEY, REG_SZ,
    };

    let subkey: Vec<u16> = OsStr::new(r"SOFTWARE\Microsoft\Cryptography")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let value_name: Vec<u16> = OsStr::new("MachineGuid")
        .encode_wide()
        .chain(Some(0))
        .collect();

    let mut hkey: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut hkey,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }

    let mut value_type: u32 = 0;
    let mut byte_len: u32 = 0;
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null(),
            &mut value_type,
            std::ptr::null_mut(),
            &mut byte_len,
        )
    };
    let result = if rc == ERROR_SUCCESS && value_type == REG_SZ && byte_len >= 2 {
        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
        let mut actual_len = byte_len;
        let rc2 = unsafe {
            RegQueryValueExW(
                hkey,
                value_name.as_ptr(),
                std::ptr::null(),
                &mut value_type,
                buf.as_mut_ptr() as *mut u8,
                &mut actual_len,
            )
        };
        if rc2 == ERROR_SUCCESS {
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..end]))
        } else {
            None
        }
    } else {
        None
    };

    unsafe {
        RegCloseKey(hkey);
    }
    result
}

#[cfg(windows)]
fn read_system_volume_serial() -> Option<u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;

    let root: Vec<u16> = OsStr::new(r"C:\").encode_wide().chain(Some(0)).collect();
    let mut serial: u32 = 0;
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    if ok != 0 {
        Some(serial)
    } else {
        None
    }
}

/// Evaluates combined `stderr + stdout` from `awdld.exe -H -M 1500 -Z`.
pub fn parse_high_throughput_probe_output(combined: &str) -> bool {
    !combined.contains("option -- H") && !combined.contains("option -- M")
}

/// Evaluates combined `stderr + stdout` from `awdld.exe -a 02:00:00:00:00:00 -Z`.
pub fn parse_fixed_address_probe_output(combined: &str) -> bool {
    !combined.contains("option -- a")
}

fn run_awdld_probe(exe: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stderr {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut s) = stdout {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }

    let err_bytes = err_thread.join().unwrap_or_default();
    let out_bytes = out_thread.join().unwrap_or_default();
    let mut combined = String::from_utf8_lossy(&err_bytes).into_owned();
    combined.push_str(&String::from_utf8_lossy(&out_bytes));
    Some(combined)
}

/// Probes whether `exe` (`awdld.exe`) accepts `-H -M 1500` without using the cache.
pub fn probe_awdld_high_throughput_uncached(exe: &Path) -> bool {
    match run_awdld_probe(exe, &["-H", "-M", "1500", "-Z"], AWDLD_PROBE_TIMEOUT) {
        Some(said) => parse_high_throughput_probe_output(&said),
        None => true,
    }
}

/// Probes whether `exe` (`awdld.exe`) accepts `-H -M 1500` (cached per executable path).
pub fn probe_awdld_high_throughput(exe: &Path) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(&known) = guard.get(exe) {
            return known;
        }
    }
    let takes = probe_awdld_high_throughput_uncached(exe);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(exe.to_path_buf(), takes);
    }
    takes
}

/// An older or independently built awdld may not support the rotation opt-out.
pub fn probe_awdld_no_rotation(exe: &Path) -> bool {
    run_awdld_probe(exe, &["-R", "-Z"], AWDLD_PROBE_TIMEOUT)
        .is_some_and(|usage| usage.contains("[-R]") && !usage.contains("option -- R"))
}

/// An older or independently built awdld may not know how to leave LDPC out.
pub fn probe_awdld_no_ldpc(exe: &Path) -> bool {
    run_awdld_probe(exe, &["-L", "-Z"], AWDLD_PROBE_TIMEOUT)
        .is_some_and(|usage| usage.contains("[-L]") && !usage.contains("option -- L"))
}

/// Probes whether `exe` (`awdld.exe`) accepts `-a <mac>` without using the cache.
pub fn probe_awdld_fixed_address_uncached(exe: &Path) -> bool {
    match run_awdld_probe(exe, &["-a", "02:00:00:00:00:00", "-Z"], AWDLD_PROBE_TIMEOUT) {
        Some(said) => parse_fixed_address_probe_output(&said),
        None => true,
    }
}

/// Probes whether `exe` (`awdld.exe`) accepts `-a <mac>` (cached per executable path).
pub fn probe_awdld_fixed_address(exe: &Path) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(&known) = guard.get(exe) {
            return known;
        }
    }
    let takes = probe_awdld_fixed_address_uncached(exe);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(exe.to_path_buf(), takes);
    }
    takes
}

/// Async child process wrapper for radio daemons and `awdld.exe`.
///
/// Spawns with `CREATE_NO_WINDOW` on Windows, piped `stdin`/`stdout`/`stderr`,
/// background line-reader tasks feeding a caller callback, and orderly shutdown.
pub struct DaemonChild {
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
    pid: Option<u32>,
    child: AsyncMutex<Child>,
    stdin: AsyncMutex<Option<ChildStdin>>,
    readers: AsyncMutex<Vec<JoinHandle<()>>>,
}

impl DaemonChild {
    /// Spawns `exe` with `args`, forwarding every line from `stdout` and `stderr` to `on_line`.
    pub fn spawn<I, S, F>(exe: &Path, args: I, on_line: F) -> io::Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
        F: Fn(String) + Send + Sync + 'static,
    {
        let mut cmd = Command::new(exe);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(dir) = exe.parent() {
            if !dir.as_os_str().is_empty() && dir.exists() {
                cmd.current_dir(dir);
            }
        }

        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        #[cfg(windows)]
        let job = daemon_job()?;
        let mut child = cmd.spawn()?;
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
            if let Some(handle) = child.raw_handle() {
                if unsafe { AssignProcessToJobObject(job.as_raw_handle(), handle) } == 0 {
                    let error = io::Error::last_os_error();
                    if child.try_wait()?.is_none() {
                        let _ = child.start_kill();
                        return Err(io::Error::new(error.kind(), format!("daemon job: {error}")));
                    }
                }
            }
        }
        let pid = child.id();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let callback = Arc::new(on_line);
        let mut readers = Vec::with_capacity(2);

        if let Some(out) = stdout {
            let cb = callback.clone();
            readers.push(tokio::spawn(async move {
                let mut lines = BufReader::new(out).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    cb(line);
                }
            }));
        }
        if let Some(err) = stderr {
            let cb = callback;
            readers.push(tokio::spawn(async move {
                let mut lines = BufReader::new(err).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    cb(line);
                }
            }));
        }

        Ok(Self {
            #[cfg(windows)]
            _job: job,
            pid,
            child: AsyncMutex::new(child),
            stdin: AsyncMutex::new(stdin),
            readers: AsyncMutex::new(readers),
        })
    }

    /// OS process ID assigned at spawn time, if still known.
    pub fn id(&self) -> Option<u32> {
        self.pid
    }

    /// Writes `line` followed by `\n` to the child's `stdin` and flushes immediately.
    pub async fn send_stdin_line(&self, line: &str) -> io::Result<()> {
        let mut guard = self.stdin.lock().await;
        let stdin = guard
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "daemon stdin already closed"))?;
        stdin.write_all(line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await
    }

    /// Closes the child's `stdin` handle so the child observes EOF.
    pub async fn close_stdin(&self) {
        let mut guard = self.stdin.lock().await;
        let _ = guard.take();
    }

    /// Non-blocking poll for process exit.
    pub async fn try_exit_status(&self) -> io::Result<Option<ExitStatus>> {
        let mut child = self.child.lock().await;
        child.try_wait()
    }

    /// Awaits process exit.
    pub async fn wait(&self) -> io::Result<ExitStatus> {
        let mut child = self.child.lock().await;
        child.wait().await
    }

    async fn drain_readers(&self) {
        let handles = {
            let mut guard = self.readers.lock().await;
            std::mem::take(&mut *guard)
        };
        for handle in handles {
            let _ = tokio::time::timeout(READER_DRAIN_WAIT, handle).await;
        }
    }

    /// Requests DMA-only suspend with a bounded wait and no forced termination.
    pub async fn suspend(&self, timeout: Duration) -> bool {
        let clean = tokio::time::timeout(timeout, async {
            let mut child = self.child.lock().await;
            let status = match child.try_wait() {
                Ok(Some(status)) => status,
                Ok(None) => {
                    let _ = self.send_stdin_line("suspend").await;
                    match child.wait().await {
                        Ok(status) => status,
                        Err(_) => return false,
                    }
                }
                Err(_) => return false,
            };
            drop(child);
            // A failed exit can carry the last off-bus/cleanup fault lines too.
            self.close_stdin().await;
            self.drain_readers().await;
            status.success()
        }).await.unwrap_or(false);
        // A timeout retains the process and its DMA allocation. Never force-kill
        // a radio during the bounded Windows suspend notification.
        clean
    }

    /// Stops the child according to `stop_mode` with a graceful `timeout` before falling back to kill.
    pub async fn stop_gracefully(&self, stop_mode: RadioStop, timeout: Duration) -> StopOutcome {
        let mut child = self.child.lock().await;

        // If the daemon already exited before stop reached it, only exit code 0 is clean.
        match child.try_wait() {
            Ok(Some(status)) => {
                drop(child);
                self.close_stdin().await;
                self.drain_readers().await;
                return StopOutcome {
                    clean: status.success(),
                    exit_code: status.code(),
                    forced_kill: false,
                };
            }
            Ok(None) => {}
            Err(_) => {
                drop(child);
                self.close_stdin().await;
                self.drain_readers().await;
                return StopOutcome {
                    clean: false,
                    exit_code: None,
                    forced_kill: false,
                };
            }
        }

        match stop_mode {
            RadioStop::Quit | RadioStop::QuitCheckExit => {
                let _ = self.send_stdin_line("quit").await;
                self.close_stdin().await;
                if let Ok(Ok(status)) = tokio::time::timeout(timeout, child.wait()).await {
                    drop(child);
                    self.drain_readers().await;
                    let clean = match stop_mode {
                        RadioStop::Quit => true,
                        RadioStop::QuitCheckExit => status.success(),
                        _ => unreachable!(),
                    };
                    return StopOutcome {
                        clean,
                        exit_code: status.code(),
                        forced_kill: false,
                    };
                }
            }
            RadioStop::ExitsOnPipeClose => {
                self.close_stdin().await;
                if let Ok(Ok(status)) = tokio::time::timeout(timeout, child.wait()).await {
                    drop(child);
                    self.drain_readers().await;
                    return StopOutcome {
                        clean: status.success(),
                        exit_code: status.code(),
                        forced_kill: false,
                    };
                }
            }
            RadioStop::Kill => {
                self.close_stdin().await;
            }
        }

        // Forced termination fallback.
        let _ = child.start_kill();
        let _ = tokio::time::timeout(FORCE_KILL_WAIT, child.wait()).await;
        drop(child);
        self.drain_readers().await;
        StopOutcome {
            clean: false,
            exit_code: None,
            forced_kill: true,
        }
    }
}

/// Stops the radio and `awdld` daemons in chip-safe order and reports whether the radio shut down cleanly.
///
/// Matches `Supervisor.KillDaemons()`:
/// - When `finish_scan_before_stop` is true (MT7921/MT7922), stops `radio` first (with a 12 s
///   `"quit"` timeout) so `awdld` stays connected while the radio finishes its MCU reset, then kills `awdld`.
/// - Otherwise stops `awdld` first, then stops `radio` (6 s for `Quit`/`QuitCheckExit`, 3 s for
///   `ExitsOnPipeClose`, or immediate kill).
/// - Returns `true` when `radio` stopped cleanly (or was `None`); killing `awdld` never marks
///   the shutdown unclean.
pub async fn kill_daemons(
    radio: Option<&DaemonChild>,
    awdld: Option<&DaemonChild>,
    opts: KillDaemonsOptions,
) -> bool {
    let radio_timeout = opts.timeout_override.unwrap_or(match opts.radio_stop {
        RadioStop::Quit | RadioStop::QuitCheckExit => {
            if opts.finish_scan_before_stop {
                MTK_RADIO_QUIT_TIMEOUT
            } else {
                RADIO_QUIT_TIMEOUT
            }
        }
        RadioStop::ExitsOnPipeClose => PIPE_CLOSE_STOP_TIMEOUT,
        RadioStop::Kill => Duration::ZERO,
    });

    if opts.finish_scan_before_stop {
        let clean = match radio {
            Some(r) => r.stop_gracefully(opts.radio_stop, radio_timeout).await.clean,
            None => true,
        };
        if let Some(a) = awdld {
            let _ = a.stop_gracefully(RadioStop::Kill, Duration::ZERO).await;
        }
        clean
    } else {
        if let Some(a) = awdld {
            let _ = a.stop_gracefully(RadioStop::Kill, Duration::ZERO).await;
        }
        match radio {
            Some(r) => r.stop_gracefully(opts.radio_stop, radio_timeout).await.clean,
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    #[test]
    fn stable_awdl_mac_matches_csharp_fnv1a_byte_for_byte() {
        // Golden vectors verified directly against C# Supervisor.StableAwdlMac():
        // MachineGuid = "12345678-90ab-cdef-1234-567890abcdef"
        // serial      = 0x1a2b3c4d
        // bootSeconds = 63900000000 (0x0000000ee0bc9f00)
        let guid = "12345678-90ab-cdef-1234-567890abcdef";
        let serial: u32 = 0x1a2b_3c4d;
        let boot_seconds: i64 = 63_900_000_000;

        let actual = stable_awdl_mac_from_parts(guid, serial, boot_seconds);
        assert_eq!(actual, "02:87:e1:32:77:17");
        assert!(actual.starts_with("02:"));
        assert_eq!(actual.len(), 17);

        // Changing boot_seconds rotates the address (per-boot rotation).
        assert_ne!(
            stable_awdl_mac_from_parts(guid, serial, boot_seconds + 1),
            actual
        );
        // Empty inputs match C# golden vector and still yield a locally-administered unicast MAC.
        let empty = stable_awdl_mac_from_parts("", 0, 0);
        assert_eq!(empty, "02:5b:52:0d:ea:85");
    }

    #[test]
    fn stable_awdl_mac_host_is_cached_and_valid() {
        let first = stable_awdl_mac();
        let second = stable_awdl_mac();
        assert_eq!(first, second);
        assert!(first.starts_with("02:"));
        assert_eq!(first.len(), 17);
    }

    #[test]
    fn awdld_probe_output_parsing() {
        // Released awdld accepts -H/-M/-a and stops at unknown -Z.
        assert!(parse_high_throughput_probe_output("awdld: unknown option -- Z\n"));
        assert!(parse_fixed_address_probe_output("awdld: unknown option -- Z\n"));

        // Source-built winawdl rejects -H, -M, or -a before reaching -Z.
        assert!(!parse_high_throughput_probe_output("awdld: unknown option -- H\n"));
        assert!(!parse_high_throughput_probe_output("awdld: unknown option -- M\n"));
        assert!(!parse_fixed_address_probe_output("awdld: unknown option -- a\n"));

        // Unrecognized or empty output defaults to keeping flags.
        assert!(parse_high_throughput_probe_output(""));
        assert!(parse_fixed_address_probe_output("usage: awdld [-c ch]\n"));
    }

    #[test]
    fn awdld_probe_missing_executable_defaults_to_true() {
        let missing = Path::new(r"Z:\nonexistent\windrop\awdld_does_not_exist.exe");
        assert!(probe_awdld_high_throughput_uncached(missing));
        assert!(probe_awdld_fixed_address_uncached(missing));
    }

    #[cfg(windows)]
    fn test_tempdir(prefix: &str) -> tempfile::TempDir {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp");
        let _ = std::fs::create_dir_all(&base);
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(base)
            .unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn awdld_probe_executes_real_script_and_parses_flags() {
        let dir = test_tempdir("awdld-probe-");
        let supports_bat = dir.path().join("awdld_ok.cmd");
        std::fs::write(&supports_bat, "@echo awdld: unknown option -- Z 1>&2\r\n@exit /b 1\r\n")
            .unwrap();
        assert!(probe_awdld_high_throughput(&supports_bat));
        assert!(probe_awdld_fixed_address(&supports_bat));

        let lacks_bat = dir.path().join("awdld_old.cmd");
        std::fs::write(
            &lacks_bat,
            "@echo awdld: unknown option -- H 1>&2\r\n@echo awdld: unknown option -- a 1>&2\r\n@exit /b 1\r\n",
        )
        .unwrap();
        assert!(!probe_awdld_high_throughput(&lacks_bat));
        assert!(!probe_awdld_fixed_address(&lacks_bat));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn losing_job_handle_terminates_daemon_with_stdin_still_open() {
        let daemon = DaemonChild::spawn(Path::new(r"C:\Windows\System32\cmd.exe"),
            ["/d", "/c", "set /p line= & exit /b 42"], |_| {}).unwrap();
        let mut child = daemon.child.lock().await;
        assert!(tokio::time::timeout(Duration::from_millis(150), child.wait()).await.is_err());
        drop(daemon._job);
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait()).await.unwrap().unwrap();
        // A job close can report exit code 0. Normal script exit is 42.
        assert_ne!(status.code(), Some(42));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn daemon_child_stdin_quit_stdout_capture_and_kill_daemons() {
        let dir = test_tempdir("daemon-quit-");
        let script = dir.path().join("fake_radio_ok.cmd");
        std::fs::write(
            &script,
            "@echo off\r\necho ready\r\nset /p line=\r\necho got:%line%\r\nif \"%line%\"==\"quit\" exit /b 0\r\nexit /b 2\r\n",
        )
        .unwrap();

        let lines = Arc::new(StdMutex::new(Vec::<String>::new()));
        let lines_cb = lines.clone();

        let cmd = Path::new(r"C:\Windows\System32\cmd.exe");
        let child = DaemonChild::spawn(
            cmd,
            ["/d", "/c", script.to_str().unwrap()],
            move |line| {
                lines_cb.lock().unwrap_or_else(|e| e.into_inner()).push(line);
            },
        )
        .expect("spawn cmd");

        assert!(child.id().is_some());

        // Wait briefly for "ready" line to arrive.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if lines.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|l| l == "ready") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(lines.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|l| l == "ready"));

        let outcome = child
            .stop_gracefully(RadioStop::QuitCheckExit, Duration::from_secs(5))
            .await;
        assert!(outcome.clean);
        assert_eq!(outcome.exit_code, Some(0));
        assert!(!outcome.forced_kill);
        assert!(lines.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|l| l == "got:quit"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn daemon_child_quit_check_exit_reports_nonzero_as_unclean() {
        let dir = test_tempdir("daemon-exit7-");
        let script = dir.path().join("fake_radio_err.cmd");
        std::fs::write(&script, "@echo off\r\nset /p line=\r\nexit /b 7\r\n").unwrap();

        let cmd = Path::new(r"C:\Windows\System32\cmd.exe");
        let child = DaemonChild::spawn(cmd, ["/d", "/c", script.to_str().unwrap()], |_| {})
            .expect("spawn cmd");

        let outcome = child
            .stop_gracefully(RadioStop::QuitCheckExit, Duration::from_secs(5))
            .await;
        assert!(!outcome.clean);
        assert_eq!(outcome.exit_code, Some(7));
        assert!(!outcome.forced_kill);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn suspend_uses_its_own_command_and_retains_a_timed_out_process() {
        let dir = test_tempdir("daemon-suspend-");
        let script = dir.path().join("suspend.cmd");
        std::fs::write(&script, "@echo off\r\nset /p line=\r\nif \"%line%\"==\"suspend\" exit /b 0\r\nexit /b 2\r\n").unwrap();
        let cmd = Path::new(r"C:\Windows\System32\cmd.exe");
        let child = DaemonChild::spawn(cmd, ["/d", "/c", script.to_str().unwrap()], |_| {}).unwrap();
        assert!(child.suspend(Duration::from_secs(5)).await);
        let ping = Path::new(r"C:\Windows\System32\PING.EXE");
        let stuck = DaemonChild::spawn(ping, ["-n", "30", "127.0.0.1"], |_| {}).unwrap();
        assert!(!stuck.suspend(Duration::from_millis(100)).await);
        assert!(stuck.try_exit_status().await.unwrap().is_none());
        let _ = stuck.stop_gracefully(RadioStop::Kill, Duration::ZERO).await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn suspend_budget_includes_child_and_stdin_lock_contention() {
        let ping = Path::new(r"C:\Windows\System32\PING.EXE");
        let child = DaemonChild::spawn(ping, ["-n", "30", "127.0.0.1"], |_| {}).unwrap();
        let child_lock = child.child.lock().await;
        assert!(!tokio::time::timeout(Duration::from_secs(2), child.suspend(Duration::from_millis(100)))
            .await.expect("child lock exceeded suspend budget"));
        drop(child_lock);
        let stdin_lock = child.stdin.lock().await;
        assert!(!tokio::time::timeout(Duration::from_secs(2), child.suspend(Duration::from_millis(100)))
            .await.expect("stdin lock exceeded suspend budget"));
        drop(stdin_lock);
        assert!(child.try_exit_status().await.unwrap().is_none());
        let _ = child.stop_gracefully(RadioStop::Kill, Duration::ZERO).await;
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn suspend_drains_late_fault_output_after_a_failed_exit() {
        let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let captured = lines.clone();
        let (arrived, waiting) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel();
        let held = std::sync::Mutex::new(held);
        let cmd = Path::new(r"C:\Windows\System32\cmd.exe");
        let child = DaemonChild::spawn(cmd,
            ["/d", "/c", "echo shutdown: DMA stop could not be verified 1>&2 & exit /b 7"],
            move |line| {
                if line.contains("DMA stop could not be verified") {
                    let _ = arrived.send(());
                    let _ = held.lock().unwrap().recv();
                }
                captured.lock().unwrap().push(line);
            }).unwrap();
        tokio::task::spawn_blocking(move || waiting.recv_timeout(Duration::from_secs(5)).unwrap())
            .await.unwrap();
        assert!(!child.wait().await.unwrap().success());
        let unblock = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let _ = release.send(());
        });
        let clean = child.suspend(Duration::from_secs(2)).await;
        let drained = lines.lock().unwrap().iter().any(|line| line.contains("DMA stop could not be verified"));
        unblock.join().unwrap();
        assert!(!clean);
        assert!(drained, "nonzero exit lost the departing radio's final fault");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn daemon_child_timeout_falls_back_to_forced_kill_and_kill_daemons_ignores_awdld_kill() {
        let dir = test_tempdir("daemon-kill-");
        let clean_script = dir.path().join("clean_radio.cmd");
        std::fs::write(&clean_script, "@echo off\r\nset /p line=\r\nexit /b 0\r\n").unwrap();

        let cmd = Path::new(r"C:\Windows\System32\cmd.exe");
        let ping = Path::new(r"C:\Windows\System32\PING.EXE");

        // Sleeper that ignores stdin -> forces kill on short timeout.
        let stuck_radio = DaemonChild::spawn(ping, ["-n", "30", "127.0.0.1"], |_| {})
            .expect("spawn stuck radio");

        let outcome = stuck_radio
            .stop_gracefully(RadioStop::Quit, Duration::from_millis(150))
            .await;
        assert!(!outcome.clean);
        assert!(outcome.forced_kill);

        // Clean radio + long-running awdld -> kill_daemons must still report clean == true.
        let clean_radio =
            DaemonChild::spawn(cmd, ["/d", "/c", clean_script.to_str().unwrap()], |_| {})
                .expect("spawn clean radio");
        let fake_awdld = DaemonChild::spawn(ping, ["-n", "30", "127.0.0.1"], |_| {})
            .expect("spawn fake awdld");

        let clean = kill_daemons(
            Some(&clean_radio),
            Some(&fake_awdld),
            KillDaemonsOptions {
                radio_stop: RadioStop::QuitCheckExit,
                finish_scan_before_stop: true,
                timeout_override: Some(Duration::from_secs(5)),
            },
        )
        .await;
        assert!(clean);
    }
}
