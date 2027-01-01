// SPDX-License-Identifier: GPL-2.0-only
//! Single-request HTTP/1.1 connections. Bound headers and JSON independently
//! of the file body, which is always consumed incrementally.
use crate::{tls::Identity, Error, Result};
use serde_json::Value;
use std::{collections::HashMap, io, net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};

pub const API: &str = "/api/localsend/v2/";
pub fn get_receiver_base_url(addr: SocketAddr, https: bool) -> String {
    format!("{}://{addr}", if https { "https" } else { "http" })
}
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub addr: SocketAddr,
    pub https: bool,
    pub fingerprint: String,
}
pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}
pub(crate) type Wire = BufReader<Box<dyn Stream>>;
pub(crate) type Query = HashMap<String, String>;
pub(crate) fn escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char)
        } else {
            out.push_str(&format!("%{b:02X}"))
        }
    }
    out
}
fn decode(s: &str) -> io::Result<String> {
    let mut out = Vec::new();
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let mut digit = || {
                    bytes
                        .next()
                        .and_then(|b| (b as char).to_digit(16))
                        .ok_or(io::ErrorKind::InvalidData)
                };
                (digit()? * 16 + digit()?) as u8
            }
            _ => b,
        })
    }
    String::from_utf8(out).map_err(|_| io::ErrorKind::InvalidData.into())
}
pub(crate) fn target(s: &str) -> io::Result<(&str, Query)> {
    let (path, q) = s.split_once('?').unwrap_or((s, ""));
    let mut query = Query::new();
    for pair in q.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        query.insert(decode(k)?, decode(v)?);
    }
    Ok((
        path.strip_prefix(API)
            .or_else(|| path.strip_prefix("/api/localsend/v1/"))
            .unwrap_or(""),
        query,
    ))
}
async fn line(w: &mut Wire) -> io::Result<String> {
    let mut s = String::new();
    let n = w.take(65536).read_line(&mut s).await?;
    if n == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if !s.ends_with("\r\n") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    s.truncate(n - 2);
    Ok(s)
}
pub(crate) struct Body {
    left: u64,
    chunked: bool,
}
impl Body {
    pub async fn head(w: &mut Wire) -> io::Result<(String, Self)> {
        let first = line(w).await?;
        let mut length = None;
        let mut chunked = false;
        let mut size = first.len();
        for _ in 0..101 {
            let s = line(w).await?;
            size += s.len();
            if size > 65536 {
                break;
            }
            if s.is_empty() {
                return Ok((
                    first,
                    Body {
                        left: length.unwrap_or(0),
                        chunked,
                    },
                ));
            }
            let (k, v) = s.split_once(':').ok_or(io::ErrorKind::InvalidData)?;
            if k.eq_ignore_ascii_case("content-length") {
                if length.is_some() || chunked {
                    break;
                }
                length = Some(v.trim().parse().map_err(|_| io::ErrorKind::InvalidData)?);
            } else if k.eq_ignore_ascii_case("transfer-encoding") {
                if chunked || length.is_some() || !v.trim().eq_ignore_ascii_case("chunked") {
                    break;
                }
                chunked = true;
            }
        }
        Err(io::ErrorKind::InvalidData.into())
    }
    pub async fn read(&mut self, w: &mut Wire, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 && self.chunked {
            let header = line(w).await?;
            self.left = u64::from_str_radix(header.split(';').next().unwrap().trim(), 16)
                .map_err(|_| io::ErrorKind::InvalidData)?;
            if self.left == 0 {
                self.chunked = false;
                for _ in 0..101 {
                    if line(w).await?.is_empty() {
                        return Ok(0);
                    }
                }
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        if self.left == 0 {
            return Ok(0);
        }
        let limit = self.left.min(buf.len() as u64) as usize;
        let n = w.read(&mut buf[..limit]).await?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.left -= n as u64;
        if self.left == 0 && self.chunked && !line(w).await?.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(n)
    }
    pub async fn collect(&mut self, w: &mut Wire, limit: usize) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut buf = vec![0; 16384];
        loop {
            let n = self.read(w, &mut buf).await?;
            if n == 0 {
                return Ok(bytes);
            }
            if bytes.len() + n > limit {
                return Err(io::ErrorKind::InvalidData.into());
            }
            bytes.extend_from_slice(&buf[..n]);
        }
    }
}

pub(crate) async fn reply(w: &mut Wire, status: u16, data: Value) -> io::Result<()> {
    let bytes = if data.is_null() {
        vec![]
    } else {
        serde_json::to_vec(&data)?
    };
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        _ => "Internal Server Error",
    };
    w.write_all(format!("HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",bytes.len()).as_bytes()).await?;
    w.write_all(&bytes).await?;
    w.shutdown().await
}
impl Endpoint {
    pub(crate) async fn open(
        &self,
        id: &Identity,
        path: &str,
        size: u64,
        mime: &str,
    ) -> Result<Wire> {
        let mut stream: Box<dyn Stream> = timeout(Duration::from_secs(4), async {
            let tcp = TcpStream::connect(self.addr).await?;
            tcp.set_nodelay(true)?;
            let w: Box<dyn Stream> = if self.https {
                Box::new(id.connect(tcp, &self.fingerprint).await?)
            } else {
                Box::new(tcp)
            };
            Ok::<_, Error>(w)
        })
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        stream.write_all(format!("POST {API}{path} HTTP/1.1\r\nHost: {}\r\nContent-Type: {mime}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n",self.addr).as_bytes()).await?;
        Ok(BufReader::new(stream))
    }
    pub(crate) async fn post(
        &self,
        id: &Identity,
        path: &str,
        data: &[u8],
    ) -> Result<(u16, Value)> {
        let mut w = self
            .open(id, path, data.len() as u64, "application/json")
            .await?;
        w.write_all(data).await?;
        response(&mut w).await
    }
}
pub(crate) async fn response(w: &mut Wire) -> Result<(u16, Value)> {
    w.flush().await?;
    let (first, mut body) = Body::head(w).await.map_err(|e| {
        if e.kind() == io::ErrorKind::InvalidData {
            Error::Protocol("invalid HTTP headers".into())
        } else {
            e.into()
        }
    })?;
    let code = first
        .split_ascii_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Error::Protocol("invalid HTTP response".into()))?;
    if code != 200 {
        return Ok((code, Value::Null));
    }
    let bytes = body
        .collect(w, 4 << 20)
        .await
        .map_err(|e| Error::Protocol(e.to_string()))?;
    Ok((code, serde_json::from_slice(&bytes).unwrap_or_default()))
}
