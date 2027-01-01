// SPDX-License-Identifier: GPL-3.0-only
//! DFile over TCP: the encrypted file channel.
use crate::{
    files::{Outgoing, Staged},
    wire::{self, bad, open_dfile, seal_dfile, Key},
};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader, BufWriter},
    net::TcpStream,
    sync::mpsc,
    time::timeout,
};

pub const CHUNK: usize = 1422;
pub const MAX_FILES: usize = u16::MAX as usize;
/// Data chunks are numbered in 32 bits.
pub const MAX_FILE: u64 = (CHUNK as u64) << 32;
const IDLE: Duration = Duration::from_secs(60);

const HEADERS: u8 = 1;
const REQUEST: u8 = 2;
const REQUEST_AGAIN: u8 = 3;
const DATA: u8 = 4;
const ACK: u8 = 5;
const DONE: u8 = 6;
const DONE_ACK: u8 = 7;
const SETTINGS: u8 = 8;
const RESET: u8 = 9;
const HEARTBEAT: u8 = 11;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: u8,
    pub flags: u8,
    pub session: u16,
    pub transaction: u16,
    pub payload: Vec<u8>,
}

impl Frame {
    fn new(kind: u8, transaction: u16, payload: Vec<u8>) -> Self {
        Self {
            kind,
            flags: 0,
            session: 0,
            transaction,
            payload,
        }
    }

    fn pack(&self) -> Vec<u8> {
        let mut out = vec![self.kind, self.flags];
        out.extend(self.session.to_be_bytes());
        out.extend(self.transaction.to_be_bytes());
        out.extend((self.payload.len() as u16).to_be_bytes());
        out.extend(&self.payload);
        out
    }

    /// Control frames are encrypted whole, behind a timestamp.
    fn seal(mut self, key: &Key) -> Vec<u8> {
        static START: OnceLock<Instant> = OnceLock::new();
        let now = START.get_or_init(Instant::now).elapsed().as_micros() as u64;
        let mut plain = now.to_be_bytes().to_vec();
        plain.extend(self.pack());
        self.payload = seal_dfile(key, &plain);
        self.pack()
    }

    fn open(&self, key: &Key) -> io::Result<Vec<u8>> {
        let mut plain = open_dfile(key, &self.payload)?;
        let body = plain.split_off(plain.len().min(16));
        let same = Self {
            payload: body,
            ..self.clone()
        };
        if plain.get(8..) != Some(&same.pack()[..8]) {
            return Err(bad("DFile header mismatch"));
        }
        Ok(same.payload)
    }
}

pub async fn read<R: AsyncRead + Unpin>(stream: &mut R) -> io::Result<Frame> {
    let mut head = [0; 8];
    stream.read_exact(&mut head).await?;
    let word = |at: usize| u16::from_be_bytes([head[at], head[at + 1]]);
    let size = usize::from(word(6));
    if !(1..=14).contains(&head[0]) || size > 14720 {
        return Err(bad("invalid DFile frame"));
    }
    let mut payload = vec![0; size];
    stream.read_exact(&mut payload).await?;
    Ok(Frame {
        kind: head[0],
        flags: head[1],
        session: word(2),
        transaction: word(4),
        payload,
    })
}

/// WLAN, AES-GCM, encrypted headers.
fn settings() -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend(1472u16.to_be_bytes());
    payload.extend(2u16.to_be_bytes());
    for word in [1u32, 0, 0, 1472, 0x100] {
        payload.extend(word.to_be_bytes());
    }
    payload.resize(91, 0);
    payload.push(1);
    payload.extend([0, 0, 0, 0, 0, 0, 0, 1]);
    Frame::new(SETTINGS, 0, payload).pack()
}

fn check_settings(frame: &Frame) -> io::Result<()> {
    let p = &frame.payload;
    let good = frame.kind == SETTINGS
        && p.len() >= 100
        && p[2..4] == [0, 2]
        && p[22] & 1 != 0
        && p[91] == 1
        && p[99] & 1 != 0;
    if good {
        Ok(())
    } else {
        Err(bad("unsupported DFile settings"))
    }
}

fn ids(payload: &[u8], count: usize) -> io::Result<Vec<u16>> {
    let list: Vec<_> = payload
        .chunks(2)
        .map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]))
        .collect();
    let unique: HashSet<_> = list.iter().collect();
    let known = list.iter().all(|i| (1..=count).contains(&usize::from(*i)));
    if list.is_empty() || !payload.len().is_multiple_of(2) || unique.len() != list.len() || !known {
        return Err(bad("unknown or repeated file ID"));
    }
    Ok(list)
}

fn pack_ids(ids: &[u16]) -> Vec<u8> {
    ids.iter().flat_map(|i| i.to_be_bytes()).collect()
}

fn seal_chunk(
    key: &Key,
    file: u16,
    sequence: u32,
    transaction: u16,
    flags: u8,
    data: &[u8],
) -> Vec<u8> {
    let mut plain = file.to_be_bytes().to_vec();
    plain.extend(sequence.to_be_bytes());
    let mut payload = plain.clone();
    plain.extend(transaction.to_be_bytes());
    plain.extend(data);
    payload.extend(seal_dfile(key, &plain));
    let mut frame = Frame::new(DATA, transaction, payload);
    frame.flags = flags;
    frame.pack()
}

fn open_chunk(key: &Key, frame: &Frame, sequence: u32) -> io::Result<Vec<u8>> {
    let mut plain = open_dfile(key, frame.payload.get(6..).unwrap_or_default())?;
    let data = plain.split_off(plain.len().min(8));
    let mut expected = frame.payload[..2].to_vec();
    expected.extend(sequence.to_be_bytes());
    expected.extend(frame.transaction.to_be_bytes());
    if plain != expected || frame.payload[..6] != expected[..6] {
        return Err(bad("unexpected DFile chunk"));
    }
    Ok(data)
}

/// 3: the last chunk of a file, 0: the first, 1: any other.
fn chunk_flags(first: bool, last: bool) -> u8 {
    match (first, last) {
        (_, true) => 3,
        (true, _) => 0,
        _ => 1,
    }
}

// ---- sending ----

pub struct Sender {
    out: BufWriter<tokio::net::tcp::OwnedWriteHalf>,
    controls: mpsc::Receiver<io::Result<Frame>>,
    key: Key,
}

impl Sender {
    pub async fn open(stream: TcpStream, key: Key) -> io::Result<Self> {
        stream.set_nodelay(true)?;
        let (reader, mut writer) = stream.into_split();
        let mut reader = BufReader::with_capacity(crate::tuning::size("huaweishare", "streamRead"), reader);
        wire::write(&mut writer, &settings()).await?;
        let answer = timeout(Duration::from_secs(4), read(&mut reader))
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))?;
        check_settings(&answer)?;
        // Read all the time: a phone that cannot write its ACKs stops reading.
        let (tx, controls) = mpsc::channel(1024);
        tokio::spawn(async move {
            loop {
                let frame = read(&mut reader).await;
                let failed = frame.is_err();
                let skip = frame
                    .as_ref()
                    .is_ok_and(|f| matches!(f.kind, ACK | HEARTBEAT));
                if !skip && tx.send(frame).await.is_err() || failed {
                    return;
                }
            }
        });
        Ok(Self {
            out: BufWriter::with_capacity(crate::tuning::size("huaweishare", "streamWrite"), writer),
            controls,
            key,
        })
    }

    async fn write(&mut self, data: &[u8]) -> io::Result<()> {
        timeout(IDLE, self.out.write_all(data))
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
    }
    async fn flush(&mut self) -> io::Result<()> {
        timeout(IDLE, self.out.flush())
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
    }

    async fn control(&mut self) -> io::Result<(u8, Vec<u8>)> {
        let frame = timeout(IDLE, self.controls.recv())
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
            .unwrap_or_else(|| Err(io::ErrorKind::UnexpectedEof.into()))?;
        let sane = frame.session == 0 && frame.transaction == 1 && frame.flags == 0;
        if !sane || !matches!(frame.kind, REQUEST | REQUEST_AGAIN | DONE | RESET) {
            return Err(bad("unexpected DFile control frame"));
        }
        if frame.kind == RESET {
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        // An unencrypted empty confirmation comes before the real one.
        let empty = frame.kind == REQUEST && frame.payload.is_empty();
        let payload = if empty {
            Vec::new()
        } else {
            frame.open(&self.key)?
        };
        Ok((frame.kind, payload))
    }

    pub async fn send(
        &mut self,
        files: &[Outgoing],
        mut progress: impl FnMut(u64),
    ) -> io::Result<()> {
        for payload in headers(files) {
            let packet = Frame::new(HEADERS, 1, payload).seal(&self.key);
            self.write(&packet).await?;
        }
        self.flush().await?;
        let (mut sent, mut done, mut bytes) = (HashSet::new(), HashSet::new(), 0);
        while done.len() < files.len() {
            let (kind, payload) = self.control().await?;
            if payload.is_empty() && kind == REQUEST {
                continue;
            }
            for id in ids(&payload, files.len())? {
                if kind == DONE {
                    if !sent.contains(&id) {
                        return Err(bad("DFile completion before the data"));
                    }
                    done.insert(id);
                } else if sent.insert(id) {
                    let file = &files[usize::from(id) - 1];
                    self.file(id, file, &mut bytes, &mut progress).await?;
                }
            }
        }
        let packet = Frame::new(DONE_ACK, 1, Vec::new()).seal(&self.key);
        self.write(&packet).await?;
        self.flush().await
    }

    async fn file(
        &mut self,
        id: u16,
        file: &Outgoing,
        bytes: &mut u64,
        progress: &mut impl FnMut(u64),
    ) -> io::Result<()> {
        let mut source =
            BufReader::with_capacity(crate::tuning::size("huaweishare", "fileRead"), tokio::fs::File::open(&file.path).await?);
        let mut body = vec![0; CHUNK];
        let mut left = file.size;
        for sequence in 0u32.. {
            if left == 0 {
                break;
            }
            let size = left.min(CHUNK as u64) as usize;
            source.read_exact(&mut body[..size]).await?;
            left -= size as u64;
            let flags = chunk_flags(sequence == 0, left == 0);
            let packet = seal_chunk(&self.key, id, sequence, 1, flags, &body[..size]);
            self.write(&packet).await?;
            *bytes += size as u64;
            progress(*bytes);
        }
        if source.read(&mut [0]).await? != 0 {
            return Err(bad("a file grew while it was being sent"));
        }
        self.flush().await
    }
}

fn headers(files: &[Outgoing]) -> Vec<Vec<u8>> {
    let count = (files.len() as u16).to_be_bytes();
    let mut out = vec![count.to_vec()];
    for (i, file) in files.iter().enumerate() {
        let mut unit = (i as u16 + 1).to_be_bytes().to_vec();
        unit.extend(file.size.to_be_bytes());
        unit.extend((file.name.len() as u16).to_be_bytes());
        unit.extend(file.name.as_bytes());
        let last = out.last_mut().expect("starts with one");
        if last.len() > 2 && last.len() + unit.len() > 1400 {
            out.push(count.to_vec());
        }
        out.last_mut().expect("starts with one").extend(unit);
    }
    out
}

// ---- receiving ----

struct Incoming {
    file: Staged,
    size: u64,
    have: u64,
    sequence: u32,
}

/// The receiving end, fed with one frame at a time.
pub struct Receiver {
    key: Key,
    count: usize,
    total: u64,
    agreed: bool,
    transaction: Option<u16>,
    files: HashMap<u16, Incoming>,
    open: usize,
    pub received: u64,
    /// The whole offer is stored; only the phone's last word is missing.
    stored: Option<Vec<std::path::PathBuf>>,
}

impl Receiver {
    pub fn new(key: Key, count: usize, total: u64) -> Self {
        Self {
            key,
            count,
            total,
            agreed: false,
            transaction: None,
            files: HashMap::new(),
            open: 0,
            received: 0,
            stored: None,
        }
    }

    /// Answers into `out`. Returns the stored files after the phone confirmed
    /// the end.
    pub fn handle(
        &mut self,
        frame: &Frame,
        preview_done: bool,
        folder: &Path,
        out: &mut Vec<u8>,
    ) -> io::Result<Option<Vec<std::path::PathBuf>>> {
        let ours = self.transaction == Some(frame.transaction) && frame.session == 0;
        match frame.kind {
            HEARTBEAT => return Ok(None),
            SETTINGS if !self.agreed => {
                check_settings(frame)?;
                self.agreed = true;
                out.extend(settings());
                return Ok(None);
            }
            HEADERS if self.agreed && preview_done && self.stored.is_none() => {
                let first = self.transaction.is_none() && frame.session == 0;
                if !(ours || first) || frame.flags != 0 {
                    return Err(bad("DFile transaction mismatch"));
                }
                self.transaction = Some(frame.transaction);
                let part = self.headers(&frame.open(&self.key)?, folder)?;
                out.extend(Frame::new(REQUEST, frame.transaction, pack_ids(&part)).seal(&self.key));
            }
            DATA if ours && self.stored.is_none() => self.data(frame)?,
            DONE_ACK if ours && frame.flags == 0 && self.stored.is_some() => {
                if !frame.open(&self.key)?.is_empty() {
                    return Err(bad("invalid DFile completion"));
                }
                return Ok(self.stored.take());
            }
            RESET => return Err(io::ErrorKind::ConnectionReset.into()),
            _ => return Err(bad(format!("unexpected DFile frame {}", frame.kind))),
        }
        if self.files.len() == self.count && self.open == 0 {
            let mut files: Vec<_> = std::mem::take(&mut self.files).into_iter().collect();
            files.sort_by_key(|f| f.0);
            let list: Vec<_> = files.iter().map(|f| f.0).collect();
            let files = files.into_iter().map(|f| f.1.file).collect();
            self.stored = Some(Staged::publish(files, folder)?);
            for part in list.chunks(7000) {
                out.extend(Frame::new(DONE, frame.transaction, pack_ids(part)).seal(&self.key));
            }
        }
        Ok(None)
    }

    fn headers(&mut self, mut data: &[u8], folder: &Path) -> io::Result<Vec<u16>> {
        let short = || bad("truncated DFile header");
        let count = data.split_off(..2).ok_or_else(short)?;
        if usize::from(u16::from_be_bytes([count[0], count[1]])) != self.count {
            return Err(bad("the file count differs from the offer"));
        }
        let mut part = Vec::new();
        while !data.is_empty() {
            let head = data.split_off(..12).ok_or_else(short)?;
            let id = u16::from_be_bytes([head[0], head[1]]);
            let size = u64::from_be_bytes(head[2..10].try_into().expect("8 bytes"));
            let length = usize::from(u16::from_be_bytes([head[10], head[11]]));
            let name = data.split_off(..length).ok_or_else(short)?;
            let name = std::str::from_utf8(name).map_err(|_| bad("a file name is not UTF-8"))?;
            if !(1..=self.count).contains(&usize::from(id)) || size > MAX_FILE || part.contains(&id)
            {
                return Err(bad("invalid DFile header"));
            }
            part.push(id);
            if let Some(known) = self.files.get(&id) {
                if known.size != size || !known.file.is_named(name) {
                    return Err(bad("a DFile header changed"));
                }
                continue;
            }
            self.open += usize::from(size > 0);
            let file = Incoming {
                file: Staged::new(name, folder),
                size,
                have: 0,
                sequence: 0,
            };
            self.files.insert(id, file);
        }
        let total = self
            .files
            .values()
            .try_fold(0u64, |n, f| n.checked_add(f.size));
        let full = self.files.len() == self.count;
        if total.is_none_or(|n| n > self.total || full && n != self.total) || part.is_empty() {
            return Err(bad("the total size differs from the offer"));
        }
        Ok(part)
    }

    fn data(&mut self, frame: &Frame) -> io::Result<()> {
        let unknown = || bad("data for an unknown or complete file");
        let id = frame.payload.get(..2).ok_or_else(unknown)?;
        let id = u16::from_be_bytes([id[0], id[1]]);
        let file = self
            .files
            .get_mut(&id)
            .filter(|f| f.have < f.size)
            .ok_or_else(unknown)?;
        let chunk = open_chunk(&self.key, frame, file.sequence)?;
        let size = chunk.len() as u64;
        let last = file.have + size == file.size;
        if size == 0
            || size > file.size - file.have
            || frame.flags != chunk_flags(file.sequence == 0, last)
        {
            return Err(bad("unexpected DFile data size"));
        }
        file.file.write(&chunk, last)?;
        file.have += size;
        file.sequence = file.sequence.wrapping_add(1);
        self.received += size;
        self.open -= usize::from(last);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Key = [9; 32];

    #[test]
    fn controls_and_chunks_are_bound_to_their_headers() {
        let frame = Frame::new(REQUEST, 1, vec![0, 1]);
        let packed = frame.clone().seal(&KEY);
        let mut seen = Frame {
            payload: packed[8..].to_vec(),
            ..frame
        };
        assert_eq!(seen.open(&KEY).unwrap(), [0, 1]);
        seen.transaction = 2;
        assert!(seen.open(&KEY).is_err());
        let packed = seal_chunk(&KEY, 3, 16384, 1, 1, b"data");
        let mut frame = Frame::new(DATA, 1, packed[8..].to_vec());
        assert_eq!(open_chunk(&KEY, &frame, 16384).unwrap(), b"data");
        assert!(open_chunk(&KEY, &frame, 16385).is_err());
        frame.payload[1] = 4;
        assert!(open_chunk(&KEY, &frame, 16384).is_err());
    }

    #[test]
    fn headers_are_split_and_checked_against_the_offer() {
        let file = |name: &str, size| Outgoing {
            path: Default::default(),
            name: name.into(),
            size,
        };
        let files: Vec<_> = (0..40)
            .map(|i| file(&format!("{i}{}", "x".repeat(60)), 1))
            .collect();
        let packets = headers(&files);
        assert!(packets.len() > 1 && packets.iter().all(|p| p.len() <= 1400));
        let dir = tempfile::tempdir().unwrap();
        let mut receiver = Receiver::new(KEY, 40, 40);
        for packet in &packets {
            receiver.headers(packet, dir.path()).unwrap();
        }
        assert_eq!(receiver.files.len(), 40);
        assert!(Receiver::new(KEY, 40, 39)
            .headers(&packets[0], dir.path())
            .is_ok());
        let one = &headers(&[file("a", 5)])[0];
        assert!(Receiver::new(KEY, 1, 4).headers(one, dir.path()).is_err());
        assert!(Receiver::new(KEY, 2, 5).headers(one, dir.path()).is_err());
        assert!(Receiver::new(KEY, 1, 5)
            .headers(&one[..9], dir.path())
            .is_err());
        assert!(ids(&[0, 1, 0, 1], 2).is_err() && ids(&[0, 3], 2).is_err());
    }
}
