// SPDX-License-Identifier: GPL-2.0-only
//! LocalSend v2 engine and NPP-User plugin transport.
pub mod http;
pub mod tls;
pub const PEER_PREFIX: &str = "ls:";
pub const REQ_PREFIX: &str = "lsr:";
pub const PROTOCOL_NAME: &str = "localsend";
pub const DEFAULT_PORT: u16 = 53317;
pub const MULTICAST_GROUP: std::net::Ipv4Addr = std::net::Ipv4Addr::new(224, 0, 0, 167);
pub const PROTOCOL_VERSION: &str = "2.1";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Could not verify the LocalSend receiver. Discover the device again and retry.")]
    PeerCertificateMismatch,
    #[error("{0}")]
    Transport(#[from] std::io::Error),
    #[error("{0}")]
    Protocol(String),
    #[error("cancelled")]
    Cancelled,
}
pub type Result<T> = std::result::Result<T, Error>;

pub mod cli;
pub mod discovery;
mod engine;
mod send;
pub use engine::{Config, Engine};
pub mod selftest;

#[cfg(test)]
mod tests;
