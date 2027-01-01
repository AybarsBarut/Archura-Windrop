// SPDX-License-Identifier: GPL-2.0-only
//! The small part of HTTP/1.1 AirDrop uses, over any async stream, with an
//! explicit buffer so that body framing, timeouts and pipelining are under
//! our control (an iPhone ends some bodies without their closing chunk).
use std::io;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const MAX_HEAD_BYTES: usize = 64 * 1024;
pub const MAX_CHUNK_LINE_BYTES: usize = 128;
pub const MAX_TRAILER_BYTES: usize = 8 * 1024;


#[derive(Debug, Clone)]
pub struct Head {
    /// Request: method; response: "HTTP/1.1".
    pub first: String,
    /// Request: path; response: status code text.
    pub second: String,
    pub headers: Vec<(String, String)>,
}

impl Head {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    pub fn status(&self) -> u16 {
        self.second.parse().unwrap_or(0)
    }
}

/// How a body is framed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Framing {
    Chunked,
    Length(u64),
}

#[derive(Debug)]
pub struct BodyError {
    pub status: u16,
    pub message: String,
}

impl BodyError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        BodyError { status, message: message.into() }
    }
}

/// Validate framing before any body is read or 100 Continue is sent.
pub fn framing(head: &Head, limit: u64) -> Result<Framing, BodyError> {
    if let Some(te) = head.header("Transfer-Encoding").filter(|v| !v.is_empty()) {
        let parts: Vec<String> = te.split(',').map(|p| p.trim().to_ascii_lowercase()).collect();
        if parts != ["chunked"] {
            return Err(BodyError::new(400, format!("unsupported Transfer-Encoding: {te:?}")));
        }
        return Ok(Framing::Chunked);
    }
    let Some(v) = head.header("Content-Length") else {
        return Err(BodyError::new(400, "request body needs Content-Length or chunked encoding"));
    };
    let n: u64 = v.trim().parse().map_err(|_| BodyError::new(400, format!("invalid Content-Length: {v:?}")))?;
    if n > limit {
        return Err(BodyError::new(413, format!("request body exceeds {limit}-byte limit")));
    }
    Ok(Framing::Length(n))
}

pub struct Conn<S> {
    read_chunk: usize,
    pub io: S,
    buf: Vec<u8>,
    pos: usize,
    end: usize,
    pub eof: bool,
}

impl<S: AsyncRead + Unpin> Conn<S> {
    pub fn new(io: S) -> Self {
        let read_chunk=windrop_transfer::tuning::size("airdrop","httpRead");
        Conn { io, read_chunk, buf: Vec::with_capacity(read_chunk), pos: 0, end: 0, eof: false }
    }

    pub fn buffered(&self) -> &[u8] {
        &self.buf[self.pos..self.end]
    }

    pub fn consume(&mut self, n: usize) {
        self.pos += n;
        if self.pos == self.end {
            self.pos = 0;
            self.end = 0;
            if self.buf.capacity() > self.read_chunk * 2 {
                self.buf.clear();
                self.buf.shrink_to(self.read_chunk);
            }
        }
    }

    /// Read more into the buffer. Cancel-safe. Ok(0) at end of stream.
    pub async fn fill(&mut self) -> io::Result<usize> {
        // Reuse initialized storage across short TLS reads. Only [pos, end)
        // is live: cancellation, EOF and errors never publish stale bytes.
        if self.pos > 0 {
            self.buf.copy_within(self.pos..self.end, 0);
            self.end -= self.pos;
            self.pos = 0;
        }
        if self.end == self.buf.len() {
            self.buf.resize(self.end + self.read_chunk, 0);
        }
        let n = self.io.read(&mut self.buf[self.end..]).await?;
        self.end += n;
        if n == 0 {
            self.eof = true;
        }
        Ok(n)
    }

    pub async fn fill_timeout(&mut self, t: Duration) -> io::Result<usize> {
        match tokio::time::timeout(t, self.fill()).await {
            Ok(r) => r,
            Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "timed out")),
        }
    }

    /// Read a request or response head; None at a clean end of stream.
    pub async fn read_head(&mut self, idle: Duration) -> io::Result<Option<Head>> {
        loop {
            if let Some(end) = find_head_end(self.buffered()) {
                if end > MAX_HEAD_BYTES {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "head too long"));
                }
                let text = String::from_utf8_lossy(&self.buffered()[..end]).into_owned();
                self.consume(end);
                return parse_head(&text).map(Some).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "malformed head"));
            }
            if self.buffered().len() > MAX_HEAD_BYTES {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "head too long"));
            }
            if self.fill_timeout(idle).await? == 0 {
                if self.buffered().iter().all(|b| b.is_ascii_whitespace()) {
                    return Ok(None);
                }
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "connection closed mid-head"));
            }
        }
    }

    /// Read the final response, consuming any bounded interim headers.
    pub(crate) async fn final_head(&mut self, idle: Duration) -> io::Result<Head> {
        // Informational responses do not determine the transfer outcome.
        for _ in 0..=8 {
            let h = self.read_head(idle).await?.ok_or_else(||
                io::Error::new(io::ErrorKind::UnexpectedEof, "remote disconnected"))?;
            if matches!(h.first.as_str(), "HTTP/1.0" | "HTTP/1.1") {
                match h.status() {
                    100 | 102..=199 => continue,
                    200..=599 => return Ok(h),
                    _ => (),
                }
            }
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid HTTP response"));
        }
        Err(io::Error::new(io::ErrorKind::InvalidData, "too many interim responses"))
    }

    pub async fn read_line(&mut self, max: usize, idle: Duration) -> io::Result<Vec<u8>> {
        loop {
            if let Some(i) = self.buffered().iter().position(|&b| b == b'\n') {
                if i + 1 > max {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
                }
                let line = self.buffered()[..=i].to_vec();
                self.consume(i + 1);
                return Ok(line);
            }
            if self.buffered().len() > max {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "line too long"));
            }
            if self.fill_timeout(idle).await? == 0 {
                let rest = self.buffered().to_vec();
                self.consume(rest.len());
                return Ok(rest);
            }
        }
    }

    /// A whole small body into memory.
    pub async fn read_small_body(&mut self, head: &Head, limit: u64, idle: Duration) -> Result<Vec<u8>, BodyError> {
        let fr = framing(head, limit)?;
        let mut out = Vec::new();
        let io_err = |e: io::Error| {
            if e.kind() == io::ErrorKind::TimedOut {
                BodyError::new(408, "request body read timed out")
            } else {
                BodyError::new(400, e.to_string())
            }
        };
        match fr {
            Framing::Length(n) => {
                while (out.len() as u64) < n {
                    if self.buffered().is_empty() && self.fill_timeout(idle).await.map_err(io_err)? == 0 {
                        return Err(BodyError::new(400, "truncated request body"));
                    }
                    let take = (n as usize - out.len()).min(self.buffered().len());
                    out.extend_from_slice(&self.buffered()[..take]);
                    self.consume(take);
                }
            }
            Framing::Chunked => loop {
                let line = self.read_line(MAX_CHUNK_LINE_BYTES, idle).await.map_err(io_err)?;
                if line.is_empty() {
                    if !out.is_empty() {
                        return Ok(out);
                    }
                    return Err(BodyError::new(400, "invalid or overlong chunk-size line"));
                }
                let size = chunk_size(&line)?;
                if size == 0 {
                    self.skip_trailers(idle).await.map_err(io_err)?;
                    return Ok(out);
                }
                if out.len() as u64 + size > limit {
                    return Err(BodyError::new(413, format!("request body exceeds {limit}-byte limit")));
                }
                let mut left = size as usize;
                while left > 0 {
                    if self.buffered().is_empty() && self.fill_timeout(idle).await.map_err(io_err)? == 0 {
                        return Err(BodyError::new(400, "truncated chunk data"));
                    }
                    let take = left.min(self.buffered().len());
                    out.extend_from_slice(&self.buffered()[..take]);
                    self.consume(take);
                    left -= take;
                }
                self.chunk_end(idle).await?;
            },
        }
        Ok(out)
    }

    /// The CRLF (or lone LF) after a chunk's data.
    pub async fn chunk_end(&mut self, idle: Duration) -> Result<(), BodyError> {
        let mut got = Vec::with_capacity(2);
        while got.len() < 2 {
            if self.buffered().is_empty() {
                match self.fill_timeout(idle).await {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::TimedOut => return Err(BodyError::new(408, "request body read timed out")),
                    Err(e) => return Err(BodyError::new(400, e.to_string())),
                }
                continue;
            }
            let b = self.buffered()[0];
            if got.is_empty() && b == b'\n' {
                self.consume(1);
                return Ok(());
            }
            got.push(b);
            self.consume(1);
            if got[0] != b'\r' {
                break;
            }
        }
        if got == b"\r\n" {
            Ok(())
        } else {
            Err(BodyError::new(400, "chunk data missing CRLF"))
        }
    }

    pub async fn skip_trailers(&mut self, idle: Duration) -> io::Result<()> {
        let mut total = 0;
        loop {
            let line = self.read_line(MAX_CHUNK_LINE_BYTES + 1, idle).await?;
            if line.is_empty() || line == b"\r\n" || line == b"\n" {
                return Ok(());
            }
            total += line.len();
            if total > MAX_TRAILER_BYTES {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid or overlong chunk trailers"));
            }
        }
    }

}
impl<S: AsyncRead + AsyncWrite + Unpin> Conn<S> {
    /// Preserve read-ahead (including an early response) across the split.
    pub(crate) fn split(self) -> (Conn<tokio::io::ReadHalf<S>>, tokio::io::WriteHalf<S>) {
        let Self { io, read_chunk, buf, pos, end, eof } = self;
        let (io, tx) = tokio::io::split(io);
        (Conn { io, read_chunk, buf, pos, end, eof }, tx)
    }

    pub async fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        self.io.write_all(data).await
    }

    pub async fn flush(&mut self) -> io::Result<()> {
        self.io.flush().await
    }

    pub async fn respond(&mut self, status: u16, headers: &[(&str, String)], body: &[u8]) -> io::Result<()> {
        let mut out = format!("HTTP/1.1 {status} {}\r\nServer: AirDrop\r\n", reason(status));
        for (k, v) in headers {
            out.push_str(k);
            out.push_str(": ");
            out.push_str(v);
            out.push_str("\r\n");
        }
        out.push_str("\r\n");
        let mut bytes = out.into_bytes();
        bytes.extend_from_slice(body);
        self.io.write_all(&bytes).await?;
        self.io.flush().await
    }
}

pub fn chunk_size(line: &[u8]) -> Result<u64, BodyError> {
    if line.len() > MAX_CHUNK_LINE_BYTES || !line.ends_with(b"\n") {
        return Err(BodyError::new(400, "invalid or overlong chunk-size line"));
    }
    let token = line.split(|&b| b == b';').next().unwrap_or(b"");
    let token = String::from_utf8_lossy(token);
    u64::from_str_radix(token.trim(), 16)
        .map_err(|_| BodyError::new(400, format!("invalid chunk size: {:?}", &token.chars().take(40).collect::<String>())))
}

fn find_head_end(b: &[u8]) -> Option<usize> {
    // Leading blank lines before a request are tolerated (RFC 9112 2.2).
    let mut i = 0;
    while i < b.len() && (b[i] == b'\r' || b[i] == b'\n') {
        i += 1;
    }
    let s = &b[i..];
    if let Some(p) = s.windows(4).position(|w| w == b"\r\n\r\n") {
        let crlf = p + 4 + i;
        let lf = s.windows(2).position(|w| w == b"\n\n").map(|q| q + 2 + i);
        return Some(lf.map_or(crlf, |l| l.min(crlf)));
    }
    s.windows(2).position(|w| w == b"\n\n").map(|q| q + 2 + i)
}

fn parse_head(text: &str) -> Option<Head> {
    let mut lines = text.trim_start_matches(['\r', '\n']).split('\n').map(|l| l.trim_end_matches('\r'));
    let first = lines.next()?;
    let mut parts = first.splitn(3, ' ');
    let a = parts.next()?.to_string();
    let b = parts.next()?.to_string();
    let mut headers = Vec::new();
    for l in lines {
        if l.is_empty() {
            break;
        }
        let (k, v) = l.split_once(':')?;
        headers.push((k.trim().to_string(), v.trim().to_string()));
    }
    Some(Head { first: a, second: b, headers })
}

pub fn reason(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        408 => "Request Timeout",
        413 => "Request Entity Too Large",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Entity",
        503 => "Service Unavailable",
        507 => "Insufficient Storage",
        _ => "Status",
    }
}

#[cfg(test)]
#[tokio::test]
async fn interim_headers_do_not_end_a_transfer() {
    let mut c = Conn::new(&b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Hint\r\n\r\nHTTP/1.1 503 Busy\r\n\r\n"[..]);
    assert_eq!(c.final_head(Duration::from_secs(1)).await.unwrap().status(), 503);
    let mut c = Conn::new(&b"HTTP/1.1 101 Switch\r\n\r\n"[..]);
    assert!(c.final_head(Duration::from_secs(1)).await.is_err());
}

#[cfg(test)]
#[tokio::test]
async fn reused_buffer_keeps_only_live_bytes_across_cancellation_and_eof() {
    let (mut writer, reader) = tokio::io::duplex(32);
    let mut conn = Conn::new(reader);
    writer.write_all(b"headerbody").await.unwrap();
    conn.fill().await.unwrap();
    conn.consume(6);
    assert_eq!(conn.fill_timeout(Duration::from_millis(5)).await.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(conn.buffered(), b"body");
    writer.write_all(b"end").await.unwrap();
    conn.fill().await.unwrap();
    assert_eq!(conn.buffered(), b"bodyend");
    conn.consume(7);
    writer.write_all(b"x").await.unwrap();
    conn.fill().await.unwrap();
    drop(writer);
    assert_eq!(conn.fill().await.unwrap(),0);
    assert_eq!(conn.buffered(),b"x");
}
