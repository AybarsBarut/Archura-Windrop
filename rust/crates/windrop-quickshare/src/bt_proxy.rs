// SPDX-License-Identifier: GPL-2.0-only
//! Bluetooth goes through the desktop client (`QuickShareBluetooth.cs`), which
//! owns the WinRT RFCOMM sockets and relays them over authenticated loopback.
use crate::session::bad;
use std::{io, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

#[derive(Clone, Debug)]
pub struct Proxy {
    pub port: u16,
    pub token: String,
}

/// Upper-case `AA:BB:CC:DD:EE:FF`, or nothing for anything else.
pub fn mac(text: &str) -> Option<String> {
    let parts: Vec<_> = text.split(':').collect();
    let valid = parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
        && text != "00:00:00:00:00:00";
    valid.then(|| text.to_ascii_uppercase())
}

/// Asks the client to dial a phone.
pub async fn dial(proxy: &Proxy, mac: &str) -> io::Result<TcpStream> {
    let mut tcp = TcpStream::connect(("127.0.0.1", proxy.port)).await?;
    let request = format!("CONNECT {mac} {}\n", proxy.token);
    tcp.write_all(request.as_bytes()).await?;
    match line(&mut tcp, Duration::from_secs(15)).await?.as_str() {
        "OK" => Ok(tcp),
        other => Err(io::Error::other(format!("Bluetooth dial failed: {other}"))),
    }
}

/// Checks the line in front of a relayed connection. Returns the phone's address,
/// empty when Windows did not tell.
pub async fn accept(tcp: &mut TcpStream, token: &str) -> io::Result<String> {
    let text = line(tcp, Duration::from_secs(10)).await?;
    let header: serde_json::Value = serde_json::from_str(&text)?;
    let given = header["token"].as_str().unwrap_or_default().as_bytes();
    let differing = given
        .iter()
        .zip(token.as_bytes())
        .fold(0, |d, (a, b)| d | (a ^ b));
    if token.is_empty() || given.len() != token.len() || differing != 0 {
        return Err(bad("unauthorized Bluetooth relay"));
    }
    let from = header["bt_mac"].as_str().unwrap_or_default();
    Ok(mac(from).unwrap_or_default())
}

// Byte by byte: the first Quick Share frame may follow the newline at once.
async fn line(tcp: &mut TcpStream, limit: Duration) -> io::Result<String> {
    let read = async {
        let mut out = Vec::new();
        while out.len() < 256 {
            match tcp.read_u8().await? {
                b'\n' => {
                    return Ok(String::from_utf8_lossy(&out).trim().to_owned());
                }
                byte => out.push(byte),
            }
        }
        Err(bad("Bluetooth relay header too long"))
    };
    timeout(limit, read)
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn header(text: &'static str) -> (io::Result<String>, u8) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to = listener.local_addr().unwrap();
        let client = tokio::spawn(async move {
            let mut tcp = TcpStream::connect(to).await.unwrap();
            tcp.write_all(text.as_bytes()).await.unwrap();
            tcp.write_u8(42).await.unwrap();
            tcp
        });
        let (mut tcp, _) = listener.accept().await.unwrap();
        let result = accept(&mut tcp, "secret").await;
        let next = tcp.read_u8().await.unwrap();
        client.await.unwrap();
        (result, next)
    }

    #[tokio::test]
    async fn the_header_is_checked_and_nothing_after_it_is_consumed() {
        let good = "{\"bt_mac\":\"aa:bb:cc:dd:ee:ff\",\"token\":\"secret\"}\n";
        let (result, next) = header(good).await;
        assert_eq!((result.unwrap().as_str(), next), ("AA:BB:CC:DD:EE:FF", 42));
        assert_eq!(
            header("{\"bt_mac\":\"\",\"token\":\"secret\"}\n")
                .await
                .0
                .unwrap(),
            ""
        );
        assert!(header("{\"token\":\"secreT\"}\n").await.0.is_err());
        assert!(header("{\"token\":\"\"}\n").await.0.is_err());
        assert!(header("nonsense\n").await.0.is_err());
    }

    #[test]
    fn only_real_addresses_are_dialled() {
        assert!(mac("AA:BB:CC:DD:EE").is_none());
        assert!(mac("AA:BB:CC:DD:EE:FF\n").is_none());
        assert!(mac("00:00:00:00:00:00").is_none());
    }
}
