// SPDX-License-Identifier: GPL-2.0-only
//! MTA v2: WinRT GATT discovery and negotiation, HTTPS ZIP payloads and WSS control.
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
#[cfg(windows)]
mod bluetooth;
mod lan;
mod protocol;
pub mod selftest;

#[derive(Default)]
struct Job {
    id: String,
    stop: AtomicBool,
    answer: Mutex<Option<bool>>,
    sockets: Mutex<Vec<TcpStream>>,
    quiet: bool,
    rx_stage: Mutex<&'static str>,
}
impl Job {
    fn event(&self, mut v: Value) {
        if !self.quiet {
            v["id"] = json!(self.id);
            println!("{v}")
        }
    }
    fn receiving(&self, stage: &'static str) {
        *self.rx_stage.lock().unwrap() = stage;
    }
    fn check(&self) -> Result<()> {
        if self.stop.load(Ordering::Acquire) {
            Err("cancelled".into())
        } else {
            Ok(())
        }
    }
    fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
        for socket in self.sockets.lock().unwrap().iter() {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
    }
    fn socket(&self, s: TcpStream) -> Result<TcpStream> {
        s.set_read_timeout(Some(Duration::from_secs(65)))?;
        s.set_write_timeout(Some(Duration::from_secs(30)))?;
        s.set_nodelay(true)?;
        self.sockets.lock().unwrap().push(s.try_clone()?);
        self.check()?;
        Ok(s)
    }
}
pub fn run() -> Result<()> {
    run_with_args(&std::env::args().skip(1).collect::<Vec<_>>())
}

pub fn run_with_args(args: &[String]) -> Result<()> {
    #[cfg(windows)]
    {
        bluetooth::run_with_args(args)
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        Err("MTA needs WinRT".into())
    }
}

pub fn run_from_args(args: Vec<String>) -> std::process::ExitCode {
    if args.iter().any(|s| s == "--selftest") {
        return match selftest::run() {
            Ok(()) => {
                println!(r#"{{"mta_selftest":"passed"}}"#);
                std::process::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    match run_with_args(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
