// SPDX-License-Identifier: GPL-2.0-only
//! Native HyperConnect transport. Protocol definitions derived from HyperClix (MIT).
use super::*;
use base64::{
    engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as URL64},
    Engine,
};
use prost::Message;
use sha2::{Digest, Sha256};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{mpsc, watch},
    time::{sleep, timeout},
};

#[allow(dead_code)]
mod proto {
    include!(concat!(env!("OUT_DIR"), "/hyperclix.proto.lyra.rs"));
    include!(concat!(env!("OUT_DIR"), "/hyperclix.proto.auth.rs"));
    include!(concat!(env!("OUT_DIR"), "/hyperclix.proto.features.rs"));
}
use proto::*;
// All scalar and submessage fields in Xiaomi's three schemas are proto2 optional.
// Preserve explicit zero values on the wire.
macro_rules! msg{($ty:ident,$($field:ident:$val:expr),* $(,)?)=>{ $ty{$($field:Some($val),)*..Default::default()} };}
fn ensure(cond: bool, reason: &'static str) -> Result<()> {
    if cond {
        Ok(())
    } else {
        Err(reason.into())
    }
}
fn random_id() -> u32 {
    (rand::random::<u32>() & 0x7fff_ffff).max(1)
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn sha(s: impl AsRef<[u8]>) -> String {
    hex::encode_upper(Sha256::digest(s))
}
fn emit(v: Value) {
    println!("{v}")
}
mod auth;
mod link;
use auth::{open, seal, Account};
use link::Link;

mod express;
mod public;
mod session;

mod transfer;

mod runner;
pub use runner::run;
