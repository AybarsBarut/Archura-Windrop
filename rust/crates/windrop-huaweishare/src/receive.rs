// SPDX-License-Identifier: GPL-3.0-only
//! One incoming transfer.
use crate::{
    dfile,
    files::free_space,
    handshake::{self, *},
    identity::Identity,
    wire::{
        bad, field, open12, parse_json, read_frame, tlv, tlvs, write, Frame, Header, Key, Session,
        MAGIC,
    },
};
use serde_json::json;
use std::{
    future::Future,
    io,
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::BufReader,
    net::{
        tcp::{OwnedReadHalf, OwnedWriteHalf},
        TcpListener, TcpStream,
    },
    sync::mpsc,
    task::JoinSet,
    time::timeout,
};

/// The firewall opens this range.
pub const PORTS: std::ops::Range<u16> = 38790..38820;
const SILENCE: Duration = Duration::from_secs(30);
const DAY: Duration = Duration::from_secs(86_400);

pub async fn listen(address: Ipv4Addr) -> io::Result<TcpListener> {
    let mut last = io::ErrorKind::AddrInUse.into();
    for port in PORTS {
        match TcpListener::bind((address, port)).await {
            Ok(listener) => return Ok(listener),
            Err(e) => last = e,
        }
    }
    Err(last)
}

pub struct Job<'a> {
    pub me: &'a Identity,
    pub name: &'a str,
    pub local: Ipv4Addr,
    pub phone: Ipv4Addr,
    pub folder: &'a Path,
}

enum Input {
    Control(Frame),
    BytesOpen(OwnedWriteHalf, Header, Key),
    Bytes(Vec<u8>),
    FileOpen(OwnedWriteHalf),
    File(dfile::Frame),
    Lost(&'static str, io::Error),
}
type Inputs = mpsc::Receiver<Input>;

/// None: declined or cancelled, by either side. `ask` gets the number of files
/// and their size.
pub async fn receive<A, F>(
    job: &Job<'_>,
    mut stream: TcpStream,
    stop: impl Future<Output = ()>,
    ask: A,
    progress: impl FnMut(u64, u64),
) -> io::Result<Option<Vec<PathBuf>>>
where
    A: FnOnce(usize, u64) -> F,
    F: Future<Output = bool>,
{
    stream.set_nodelay(true)?;
    let handshake = handshake::accept(&mut stream, job.me);
    let (session, offer) = timeout(Duration::from_secs(24), handshake)
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))?;
    let (reader, mut control) = stream.into_split();
    let (tx, mut inputs) = mpsc::channel(64);
    let mut tasks = JoinSet::new();
    tasks.spawn(read_control(reader, tx.clone()));
    tokio::pin!(stop);

    let needed = offer.total.saturating_add(16 << 20);
    let fits = free_space(job.folder).is_none_or(|free| free > needed);
    if !fits {
        eprintln!("Huawei Share: not enough disk space for the offer");
    }
    let accepted = fits
        && tokio::select! {
            yes = ask(offer.count, offer.total) => yes,
            // The phone's user can give up before anyone here answered.
            _ = gone(&mut inputs, &session) => return Ok(None),
            _ = &mut stop => false,
        };
    if !accepted {
        let no = session.app(&word(1, "user_reject"), 5);
        write(&mut control, &no).await?;
        return Ok(None);
    }
    let yes = session.app(&word(1, "user_confirm"), 0);
    write(&mut control, &yes).await?;
    let mut transfer = Transfer {
        job,
        session: &session,
        control: &mut control,
        tx,
        tasks: &mut tasks,
        bytes: None,
        file: None,
        receiver: None,
        preview_done: false,
        meta_sent: false,
        offer: &offer,
    };
    let result = tokio::select! {
        result = transfer.run(&mut inputs, progress) => result,
        _ = &mut stop => Ok(None),
    };
    if !matches!(result, Ok(Some(_))) {
        let cancel = session.app(&word(4, "receiverCancel"), 100);
        if write(&mut control, &cancel).await.is_ok() {
            let _ = timeout(Duration::from_secs(3), answered(&mut inputs)).await;
        }
    }
    result
}

async fn answered(inputs: &mut Inputs) {
    while let Some(input) = inputs.recv().await {
        if matches!(input, Input::Control(_) | Input::Lost("control", _)) {
            return;
        }
    }
}

async fn gone(inputs: &mut Inputs, session: &Session) {
    while let Some(Input::Control(frame)) = inputs.recv().await {
        let body = session.open_message(&frame.payload);
        if refused(&body.unwrap_or_default()) {
            return;
        }
    }
}

struct Transfer<'a> {
    job: &'a Job<'a>,
    session: &'a Session,
    control: &'a mut OwnedWriteHalf,
    tx: mpsc::Sender<Input>,
    tasks: &'a mut JoinSet<()>,
    bytes: Option<(OwnedWriteHalf, Key)>,
    file: Option<OwnedWriteHalf>,
    receiver: Option<dfile::Receiver>,
    preview_done: bool,
    meta_sent: bool,
    offer: &'a Offer,
}

impl Transfer<'_> {
    async fn run(
        &mut self,
        inputs: &mut Inputs,
        mut progress: impl FnMut(u64, u64),
    ) -> io::Result<Option<Vec<PathBuf>>> {
        loop {
            let input = timeout(SILENCE, inputs.recv()).await;
            let silent = |_| io::Error::new(io::ErrorKind::TimedOut, "the phone went silent");
            match input.map_err(silent)?.ok_or_else(|| bad("no channel"))? {
                Input::Control(frame) if frame.header.module == 9 => {
                    let body = self.session.open_message(&frame.payload)?;
                    if refused(&body) {
                        return Ok(None);
                    }
                    self.command(&body).await?;
                }
                Input::Control(frame) => self.channel(&frame).await?,
                Input::BytesOpen(mut writer, mut header, key) => {
                    let reply = object(json!({
                        "CODE": 1, "API_VERSION": 2, "MTU_SIZE": PREVIEW_MTU,
                        "DEVICE_ID": self.job.me.node_id(), "PKG_NAME": PACKAGE,
                        "TRANS_CAPABILITY": 0, "AUTH_STATE": "",
                    }));
                    header.flags |= 1;
                    write(&mut writer, &self.session.inner(header, &reply)).await?;
                    self.bytes = Some((writer, key));
                }
                Input::Bytes(message) => {
                    let body = self.session.open_message(&message)?;
                    if refused(&body) {
                        return Ok(None);
                    }
                    // Names and thumbnails are only advice: DFile names the files.
                    let preview = tlvs(&body)?.iter().any(|f| f.0 == 8);
                    if preview && !std::mem::replace(&mut self.preview_done, true) {
                        let reply = self.session.message(&word(8, "previewOK"));
                        if let Some((writer, key)) = &mut self.bytes {
                            write(writer, &bytes_frame(key, &reply)).await?;
                        }
                    }
                }
                Input::FileOpen(writer) => self.file = Some(writer),
                Input::File(frame) => {
                    let receiver = self.receiver.as_mut().ok_or_else(|| bad("no file key"))?;
                    let (mut out, before) = (Vec::new(), receiver.received);
                    let folder = self.job.folder;
                    let stored = receiver.handle(&frame, self.preview_done, folder, &mut out)?;
                    if receiver.received != before {
                        progress(receiver.received, self.offer.total);
                    }
                    if let Some(writer) = self.file.as_mut().filter(|_| !out.is_empty()) {
                        write(writer, &out).await?;
                    }
                    if stored.is_some() {
                        return Ok(stored);
                    }
                }
                // Pictures close their preview channel before the files are through.
                Input::Lost("bytes", _) if self.preview_done => {}
                Input::Lost(channel, e) => {
                    return Err(io::Error::new(e.kind(), format!("{channel} channel: {e}")));
                }
            }
        }
    }

    async fn command(&mut self, body: &[u8]) -> io::Result<()> {
        let phone = self.job.phone.to_string();
        let local = self.job.local;
        for (tag, value) in tlvs(body)? {
            let reply = match tag {
                4 => {
                    let fields = tlvs(value)?;
                    let address = field(&fields, 4).unwrap_or_default();
                    if !address.is_empty() && address != phone.as_bytes() {
                        return Err(bad("the phone asks for another network"));
                    }
                    let mut reply = [tlv(1, b""), tlv(2, b""), tlv(3, b"true")].concat();
                    reply.extend(tlv(4, local.to_string().as_bytes()));
                    tlv(5, &reply)
                }
                10 if field(&tlvs(value)?, 1) == Some(phone.as_bytes()) => logical(local),
                10 => return Err(bad("the phone moved to another address")),
                _ => continue,
            };
            write(self.control, &self.session.app(&reply, 0)).await?;
            if tag == 10 && self.offer.desktop_sender {
                self.send_meta().await?;
            }
        }
        Ok(())
    }

    async fn reply(&mut self, header: Header, plain: &[u8]) -> io::Result<()> {
        write(self.control, &self.session.channel(header, plain, 0)).await
    }

    async fn send_meta(&mut self) -> io::Result<()> {
        if !self.meta_sent {
            let info = Header {
                magic: META_INFO,
                ..Header::new(5, 0)
            };
            let mine = object(meta(self.job.name, &self.job.me.node_id()));
            self.reply(info, &mine).await?;
            self.meta_sent = true;
        }
        Ok(())
    }
    async fn channel(&mut self, frame: &Frame) -> io::Result<()> {
        let (header, plain) = self.session.open_inner(&frame.payload)?;
        let answer = Header { flags: 1, ..header };
        let (phone, local) = (self.job.phone, self.job.local);
        match (header.magic, header.module, header.flags) {
            (META_INFO, ..) => {
                // HarmonyOS phones send metadata first. Do not send ours twice.
                parse_json(&plain)?;

                let ack = Header {
                    magic: META_ACK,
                    ..Header::new(5, header.sequence)
                };
                self.send_meta().await?;
                self.reply(ack, META_ACK_TEXT).await
            }
            (META_ACK, ..) if plain == META_ACK_TEXT => Ok(()),
            (CHANNEL, 16, 0) => {
                let value = parse_json(&plain)?;
                let ours = value["CODE"] == 3 && value["P2P_IP"] == phone.to_string();
                if !ours || self.bytes.is_some() {
                    return Err(bad("unexpected byte channel request"));
                }
                let listener = listen(local).await?;
                let port = listener.local_addr()?.port();
                let (tx, session) = (self.tx.clone(), self.session.clone());
                self.tasks.spawn(async move {
                    if let Err(e) = read_byte_channel(listener, phone, session, &tx).await {
                        let _ = tx.send(Input::Lost("bytes", e)).await;
                    }
                });
                self.reply(answer, &verify_lan(local, port)).await
            }
            (CHANNEL, 17, 0) => {
                let value = parse_json(&plain)?;
                let ours = value["CODE"] == 1538
                    && value["MY_IP"] == phone.to_string()
                    && value["BUS_NAME"] == "IShareReceiverFileSession"
                    && value["BUSINESS_TYPE"] == 3;
                if !ours || self.receiver.is_some() {
                    return Err(bad("unexpected file channel request"));
                }
                let (key, offer) = (channel_key(&value)?, self.offer);
                self.receiver = Some(dfile::Receiver::new(key, offer.count, offer.total));
                let listener = listen(local).await?;
                let port = listener.local_addr()?.port();
                let tx = self.tx.clone();
                self.tasks.spawn(async move {
                    if let Err(e) = read_file_channel(listener, phone, &tx).await {
                        let _ = tx.send(Input::Lost("file", e)).await;
                    }
                });
                let reply = object(json!({
                    "MY_CHANNEL_ID": 1, "P2P_PORT": port, "MY_IP": local.to_string(),
                    "CODE": 1538, "STREAM_TYPE": 255, "PKG_NAME": PACKAGE, "BUSINESS_TYPE": 3,
                    "API_VERSION": 0, "TRANS_CAPABILITY": 0, "UDP_CHANNEL_CAPABILITY": 0,
                }));
                self.reply(answer, &reply).await
            }
            _ => Err(bad("unexpected channel message")),
        }
    }
}

async fn read_control(mut reader: OwnedReadHalf, tx: mpsc::Sender<Input>) {
    loop {
        let frame = read_frame(&mut reader, DAY).await;
        let failed = frame.is_err();
        let input = frame.map_or_else(|e| Input::Lost("control", e), Input::Control);
        if tx.send(input).await.is_err() || failed {
            return;
        }
    }
}

/// Only the phone of this transfer may connect.
async fn connection(listener: TcpListener, phone: Ipv4Addr) -> io::Result<TcpStream> {
    loop {
        let (stream, from) = listener.accept().await?;
        if from.ip() == IpAddr::V4(phone) {
            stream.set_nodelay(true)?;
            return Ok(stream);
        }
    }
}

async fn read_byte_channel(
    listener: TcpListener,
    phone: Ipv4Addr,
    session: Session,
    tx: &mpsc::Sender<Input>,
) -> io::Result<()> {
    let (mut reader, writer) = connection(listener, phone).await?.into_split();
    let frame = read_frame(&mut reader, Duration::from_secs(4)).await?;
    let value = parse_json(&open12(&session.key, &frame.payload)?)?;
    let header = frame.header;
    let asks = header.magic == MAGIC && header.module == 6 && matches!(header.flags, 0x90 | 0x94);
    if !asks || value["CODE"] != 1 || value["BUS_NAME"] != "IShareReceiverBytesSession" {
        return Err(bad("unsupported request"));
    }
    let key = channel_key(&value)?;
    let mut sent = tx.send(Input::BytesOpen(writer, header, key)).await;
    while sent.is_ok() {
        let message = read_bytes(&mut reader, &key).await?;
        sent = tx.send(Input::Bytes(message)).await;
    }
    Ok(())
}

async fn read_file_channel(
    listener: TcpListener,
    phone: Ipv4Addr,
    tx: &mpsc::Sender<Input>,
) -> io::Result<()> {
    let (reader, writer) = connection(listener, phone).await?.into_split();
    let mut reader = BufReader::with_capacity(crate::tuning::size("huaweishare", "controlRead"), reader);
    let mut sent = tx.send(Input::FileOpen(writer)).await;
    while sent.is_ok() {
        let frame = dfile::read(&mut reader).await?;
        sent = tx.send(Input::File(frame)).await;
    }
    Ok(())
}
