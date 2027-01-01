// SPDX-License-Identifier: GPL-3.0-only
//! One outgoing transfer.
use crate::{
    dfile,
    files::Outgoing,
    handshake::{self, *},
    identity::Identity,
    wire::{
        bad, field, json, parse_json, random, read_frame, tlv, tlvs, write, Header, Key, Session,
    },
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::json;
use std::{
    future::Future,
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream},
    time::{timeout, timeout_at, Instant},
};

#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    Delivered,
    Declined,
    Cancelled,
}

pub struct Job<'a> {
    pub me: &'a Identity,
    pub name: &'a str,
    /// This PC on the phone's LAN: what the phone is told and sees.
    pub local: Ipv4Addr,
    pub to: SocketAddrV4,
    pub files: &'a [Outgoing],
}

impl Job<'_> {
    async fn dial(&self, port: u16) -> io::Result<TcpStream> {
        let socket = TcpSocket::new_v4()?;
        socket.bind(SocketAddrV4::new(self.local, 0).into())?;
        let to = SocketAddr::new((*self.to.ip()).into(), port);
        let stream = timeout(Duration::from_secs(3), socket.connect(to))
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
            .map_err(|e| io::Error::new(e.kind(), format!("no connection to port {port}: {e}")))?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }

    fn is_phone(&self, address: &serde_json::Value) -> bool {
        *address == self.to.ip().to_string()
    }
}

struct Progress<'a, F: FnMut(u64)> {
    accepted: bool,
    /// How far it got, for the log.
    step: &'static str,
    report: &'a mut F,
}

pub async fn send(
    job: &Job<'_>,
    stop: impl Future<Output = ()>,
    mut report: impl FnMut(u64),
) -> io::Result<Sent> {
    tokio::pin!(stop);
    let mut stream = job
        .dial(job.to.port())
        .await
        .map_err(|e| send_error("control connection", e))?;
    let session = tokio::select! {
        session = handshake::connect(&mut stream, job.me) => session?,
        _ = &mut stop => return Ok(Sent::Cancelled),
    };
    let offer = session.app(&handshake::offer(job.files, job.name), 5);
    write(&mut stream, &offer)
        .await
        .map_err(|e| send_error("sending offer", e))?;
    let mut progress = Progress {
        accepted: false,
        step: "offer sent",
        report: &mut report,
    };
    let result = tokio::select! {
        result = exchange(job, &mut stream, &session, &mut progress) => result,
        _ = &mut stop => Ok(Sent::Cancelled),
    };
    let result = result.map_err(|e| send_error(progress.step, e));
    if matches!(result, Ok(Sent::Delivered)) {
        // Lets the last DFile frame and the phone's own words drain.
        tokio::spawn(async move {
            let _ = read_frame(&mut stream, Duration::from_secs(2)).await;
        });
    } else if progress.accepted {
        let cancel = session.app(&word(2, "senderCancel"), 100);
        if write(&mut stream, &cancel).await.is_ok() {
            let _ = read_frame(&mut stream, Duration::from_secs(2)).await;
        }
    }
    result
}

async fn exchange<F: FnMut(u64)>(
    job: &Job<'_>,
    stream: &mut TcpStream,
    session: &Session,
    progress: &mut Progress<'_, F>,
) -> io::Result<Sent> {
    let deadline = Instant::now() + Duration::from_secs(60);
    let local = job.local.to_string();
    let mut last = 5;
    let mut next = || {
        last += 1;
        last
    };
    let channel = |module| Header {
        magic: CHANNEL,
        ..Header::new(module, rand::random())
    };
    let (mut network_asked, mut lan_sent, mut port_asked) = (false, false, false);
    let mut meta_sent = false;
    let mut bytes: Option<(TcpStream, Key)> = None;
    let file_key: Key = random();
    let mine = json(&meta(job.name, &job.me.node_id()));
    loop {
        // A phone introduces itself first; speaking before it is not what its own
        // software does. Another PC may wait for the sender, so help it along.
        let quiet = Duration::from_secs(3);
        let waiting = lan_sent && !meta_sent;
        if waiting && timeout(quiet, stream.peek(&mut [0])).await.is_err() {
            meta_sent = true;
            let info = Header {
                magic: META_INFO,
                ..Header::new(5, 0)
            };
            write(stream, &session.channel(info, &mine, next())).await?;
        }
        let frame = timeout_at(deadline, read_frame(stream, Duration::from_secs(60)))
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))?;
        if frame.header.module == 9 {
            let body = session.open_message(&frame.payload)?;
            if refused(&body) {
                return Ok(match progress.accepted {
                    true => Sent::Cancelled,
                    false => Sent::Declined,
                });
            }
            if body == word(1, "user_confirm") && !std::mem::replace(&mut network_asked, true) {
                (progress.accepted, progress.step) = (true, "accepted");
                let mut ask = [1, 2, 3].map(|tag| tlv(tag, b"")).concat();
                ask.extend(tlv(4, local.as_bytes()));
                write(stream, &session.app(&tlv(4, &ask), next())).await?;
            }
            for (tag, value) in tlvs(&body)? {
                if tag == 5 && !std::mem::replace(&mut lan_sent, true) {
                    progress.step = "network answer";
                    write(stream, &session.app(&logical(job.local), next())).await?;
                }
                let phone = job.to.ip().to_string();
                if tag == 10 && field(&tlvs(value)?, 1) != Some(phone.as_bytes()) {
                    return Err(bad("the phone moved to another address"));
                }
            }
            continue;
        }
        if frame.header.module != 21 {
            return Err(bad("unexpected frame"));
        }
        let (header, plain) = session.open_inner(&frame.payload)?;
        match (header.magic, header.module, header.flags) {
            (META_INFO, ..) => {
                progress.step = "device information";
                parse_json(&plain)?;
                if !std::mem::replace(&mut meta_sent, true) {
                    write(stream, &session.channel(header, &mine, next())).await?;
                }
            }
            (META_ACK, ..) if plain == META_ACK_TEXT => {
                progress.step = "channel request";
                write(stream, &session.channel(header, META_ACK_TEXT, next())).await?;
                if !std::mem::replace(&mut port_asked, true) {
                    // Huawei's sender also names a port it has just released.
                    let free = TcpListener::bind((job.local, 0)).await?;
                    let ask = verify_lan(job.local, free.local_addr()?.port());
                    drop(free);
                    write(stream, &session.channel(channel(16), &ask, next())).await?;
                }
            }
            (CHANNEL, 16, 1) => {
                let value = parse_json(&plain)?;
                if value["CODE"] != 3 || !job.is_phone(&value["P2P_IP"]) {
                    return Err(bad("unexpected channel endpoint"));
                }
                bytes = Some(byte_channel(job, session, port(&value)?).await?);
                progress.step = "byte channel";
                let ask = object(json!({
                    "MY_CHANNEL_ID": 1, "MY_IP": local, "DEVICE_ID": job.me.sender_id(),
                    "CODE": 1538, "API_VERSION": 2, "BUSINESS_TYPE": 3, "STREAM_TYPE": 255,
                    "CHANNEL_TYPE": 1, "UDP_CONN_TYPE": 1, "BUS_NAME": "IShareReceiverFileSession",
                    "CLIENT_BUS_NAME": "IShareSenderFileSession", "PKG_NAME": PACKAGE,
                    "TRANS_CAPABILITY": 0, "SESSION_KEY": STANDARD.encode(file_key),
                }));
                write(stream, &session.channel(channel(17), &ask, next())).await?;
            }
            (CHANNEL, 17, 1) => {
                let value = parse_json(&plain)?;
                if value["CODE"] != 1538 || !job.is_phone(&value["MY_IP"]) {
                    return Err(bad("unexpected file endpoint"));
                }
                let (mut bytes, byte_key) = bytes.ok_or_else(|| bad("no byte channel"))?;
                let file = job.dial(port(&value)?).await?;
                let mut file = dfile::Sender::open(file, file_key).await?;
                progress.step = "file channel";
                // Only now: the preview ends the phone's readiness for new channels.
                show_preview(&mut bytes, &byte_key, session, job.files).await?;
                progress.step = "file data";
                return tokio::select! {
                    result = file.send(job.files, &mut *progress.report) => {
                        result.map(|()| Sent::Delivered)
                    }
                    _ = cancelled(stream, session) => Ok(Sent::Cancelled),
                };
            }
            _ => return Err(bad("unexpected channel message")),
        }
    }
}

/// Waits for the phone's cancel button. Its control connection may also just
/// close; then only the file channel decides.
async fn cancelled(stream: &mut TcpStream, session: &Session) {
    while let Ok(frame) = read_frame(stream, Duration::from_secs(86_400)).await {
        let body = session.open_message(&frame.payload).unwrap_or_default();
        if frame.header.module == 9 && refused(&body) {
            return;
        }
    }
    std::future::pending().await
}

async fn byte_channel(job: &Job<'_>, session: &Session, port: u16) -> io::Result<(TcpStream, Key)> {
    let mut stream = job.dial(port).await?;
    let key: Key = random();
    let mut header = Header::new(6, rand::random());
    header.flags = 0x94;
    let ask = object(json!({
        "CODE": 1, "API_VERSION": 2, "BUS_NAME": "IShareReceiverBytesSession",
        "CLIENT_BUS_NAME": "IShareSenderBytesSession", "PKG_NAME": PACKAGE,
        "MTU_SIZE": 4194304, "TRANS_CAPABILITY": 0, "ROUTE_TYPE": 2,
        "DEVICE_ID": job.me.sender_id(), "BUSINESS_TYPE": 1, "TRANS_FLAGS": 2,
        "SESSION_KEY": STANDARD.encode(key),
    }));
    write(&mut stream, &session.inner(header, &ask)).await?;
    let answer = read_frame(&mut stream, Duration::from_secs(5)).await?;
    let value = parse_json(&crate::wire::open12(&session.key, &answer.payload)?)?;
    let good = answer.header.module == 6 && answer.header.flags == 0x95;
    if !good || value["CODE"] != 1 || !value["ERR_CODE"].is_null() {
        return Err(bad("the phone refused the byte channel"));
    }
    Ok((stream, key))
}

/// Names the files. The phone may send its picture before it confirms.
async fn show_preview(
    stream: &mut TcpStream,
    key: &Key,
    session: &Session,
    files: &[Outgoing],
) -> io::Result<()> {
    let names = session.message(&preview(files));
    write(stream, &bytes_frame(key, &names)).await?;
    for _ in 0..4 {
        let answer = timeout(Duration::from_secs(8), read_bytes(stream, key))
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))?;
        if session.open_message(&answer)? == word(8, "previewOK") {
            return Ok(());
        }
    }
    Err(bad("the phone did not confirm the file names"))
}
