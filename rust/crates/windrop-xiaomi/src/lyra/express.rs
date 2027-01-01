// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use std::collections::BTreeMap;

pub fn tlv(kind: u16, tag: u16, data: &[u8]) -> Vec<u8> {
    let mut v = kind.to_be_bytes().to_vec();
    v.extend(tag.to_be_bytes());
    v.extend((data.len() as u32).to_be_bytes());
    v.extend(data);
    v
}
pub fn int(t: u16, x: u32) -> Vec<u8> {
    tlv(3, t, &x.to_be_bytes())
}
pub fn long(t: u16, x: u64) -> Vec<u8> {
    tlv(4, t, &x.to_be_bytes())
}
pub fn bytes(t: u16, d: &[u8]) -> Vec<u8> {
    tlv(5, t, d)
}
pub fn frame(k: u16, fields: &[Vec<u8>]) -> Vec<u8> {
    let mut v = k.to_be_bytes().to_vec();
    v.extend(tlv(256, k, &fields.concat()));
    tlv(257, 65535, &v)
}
pub fn initial() -> Vec<u8> {
    format!(
        "{}\0",
        B64.encode(frame(1, &[bytes(0, &[]), tlv(1, 1, &[0])]))
    )
    .into_bytes()
}
pub struct Frame {
    pub kind: u16,
    fields: BTreeMap<u16, Vec<u8>>,
}
impl Frame {
    pub fn parse(b: &[u8]) -> Result<Self> {
        ensure(
            b.len() >= 18
                && b[..4] == [1, 1, 255, 255]
                && b[10..12] == [1, 0]
                && b[8..10] == b[12..14],
            "invalid MiExpress frame",
        )?;
        ensure(
            u32::from_be_bytes(b[4..8].try_into()?) as usize == b.len() - 8
                && u32::from_be_bytes(b[14..18].try_into()?) as usize == b.len() - 18,
            "invalid frame length",
        )?;
        let mut fields = BTreeMap::new();
        let mut input = &b[18..];
        while !input.is_empty() {
            ensure(input.len() >= 8 && fields.len() < 64, "invalid TLV")?;
            let tag = u16::from_be_bytes([input[2], input[3]]);
            let len = u32::from_be_bytes(input[4..8].try_into()?) as usize;
            input = &input[8..];
            ensure(len <= input.len(), "truncated TLV")?;
            ensure(
                fields.insert(tag, input[..len].to_vec()).is_none(),
                "duplicate TLV",
            )?;
            input = &input[len..];
        }
        Ok(Self {
            kind: u16::from_be_bytes([b[8], b[9]]),
            fields,
        })
    }
    pub fn get(&self, k: u16) -> Result<&[u8]> {
        Ok(self.fields.get(&k).ok_or("missing field")?)
    }
    pub fn num(&self, k: u16) -> Result<u32> {
        let b = self.get(k)?;
        Ok(match b {
            [x] => *x as u32,
            [x, y] => u16::from_be_bytes([*x, *y]) as u32,
            _ => u32::from_be_bytes(b.try_into()?),
        })
    }
    pub fn size(&self, k: u16) -> Result<u64> {
        Ok(u64::from_be_bytes(self.get(k)?.try_into()?))
    }
}
pub struct Media {
    link: Link,
    key: [u8; 32],
    serial: u32,
}
impl Media {
    async fn packet(&mut self, association: bool) -> Result<Frame> {
        let b = timeout(Duration::from_secs(120), self.link.recv()).await??;
        if association && b.starts_with(&[1, 1, 255, 255]) {
            return Frame::parse(&b);
        }
        ensure(
            b.len() >= 8
                && b[1] & 15 == 8
                && b[4..8] == [0, 0, 0, 1]
                && usize::from(u16::from_be_bytes([b[2], b[3]])) == b.len(),
            "bad SDK header",
        )?;
        Frame::parse(&open(&self.key, &b[8..])?)
    }
    async fn associate(&mut self, id: u32) -> Result<()> {
        let r = self.packet(true).await?;
        ensure(
            matches!(r.kind, 0 | 4) && r.num(0)? == id,
            "wrong association",
        )
    }
    pub async fn client(link: Link, key: [u8; 32], id: u32) -> Result<Self> {
        let mut m = Self {
            link,
            key,
            serial: 0,
        };
        m.link
            .send(frame(0, &[int(0, id), int(1, 1), int(2, 0xff00)]))
            .await?;
        m.associate(id).await?;
        Ok(m)
    }
    pub async fn server(link: Link, key: [u8; 32], id: u32) -> Result<Self> {
        let mut m = Self {
            link,
            key,
            serial: 0,
        };
        m.associate(id).await?;
        m.link.send(frame(4, &[int(0, id), int(1, 0xff00)])).await?;
        sleep(Duration::from_millis(400)).await;
        Ok(m)
    }
    /// Public (everyone) lane: the phone sends a bare token frame first.
    pub async fn lane(link: Link, token: u32, key: [u8; 32]) -> Result<Self> {
        let mut m = Self {
            link,
            key,
            serial: 0,
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("public lane token timeout".into());
            }
            let raw = timeout(remaining, m.link.recv()).await??;
            let f = Frame::parse(&raw)?;
            if f.kind == 0 && f.num(0).ok() == Some(token) {
                break;
            }
        }
        m.link
            .send(frame(4, &[int(0, token), int(1, 0xff00)]))
            .await?;
        Ok(m)
    }
    pub async fn send(&mut self, kind: u16, fields: &[Vec<u8>]) -> Result<()> {
        let mut f = vec![int(0, self.serial)];
        f.extend_from_slice(fields);
        self.serial = self.serial.wrapping_add(1);
        let raw = seal(&self.key, &frame(1, &[bytes(0, &frame(kind, &f))]))?;
        let mut packet = vec![0x82, 0x58];
        packet.extend(u16::try_from(raw.len() + 8)?.to_be_bytes());
        packet.extend([0, 0, 0, 1]);
        packet.extend(raw);
        self.link.send(packet).await
    }
    pub async fn recv(&mut self, kind: u16) -> Result<Frame> {
        let sdk = self.packet(false).await?;
        ensure(sdk.kind == 1, "expected SDK data")?;
        let event = Frame::parse(sdk.get(0)?)?;
        ensure(
            event.kind == kind,
            "unexpected MiExpress event or cancellation",
        )?;
        Ok(event)
    }
    pub async fn envelope(&mut self, e: FileSendEnvelope) -> Result<()> {
        let data = e.encode_to_vec();
        let serial = self.serial;
        let mut chunks = data.chunks(48000).peekable();
        while let Some(chunk) = chunks.next() {
            self.serial = serial;
            self.send(
                2,
                &[
                    bytes(1, chunk),
                    tlv(1, 2, &[u8::from(chunks.peek().is_some())]),
                ],
            )
            .await?;
        }
        Ok(())
    }
    pub async fn body(&mut self, tag: i32) -> Result<Vec<u8>> {
        let mut data = vec![];
        let mut serial = None;
        loop {
            let m = self.recv(2).await?;
            let n = m.num(0)?;
            ensure(*serial.get_or_insert(n) == n, "wrong control serial")?;
            data.extend_from_slice(m.get(1)?);
            ensure(data.len() <= 16 * 1024 * 1024, "oversize control message")?;
            if m.num(2)? == 0 {
                break;
            }
        }
        let env = FileSendEnvelope::decode(&data[..])?;
        ensure(env.tag() == tag, "unexpected file response or cancellation")?;
        Ok(env.body.unwrap_or_default())
    }
}
pub async fn chunk(s: &mut TcpStream, key: &[u8], id: u32, offset: u64, data: &[u8]) -> Result<()> {
    let meta = frame(
        256,
        &[
            bytes(0, &[]),
            int(1, id),
            long(2, offset),
            int(3, data.len() as u32),
        ],
    );
    let mut clear = data.to_vec();
    clear.extend_from_slice(&meta);
    clear.extend((meta.len() as u16).to_be_bytes());
    let sealed = seal(key, &clear)?;
    let n = sealed.len();
    let mut packet = vec![0; 6];
    packet.extend((n as u32).to_be_bytes());
    packet.extend_from_slice(&sealed[..12]);
    packet.extend_from_slice(&sealed[n - 16..]);
    packet.extend_from_slice(&sealed[12..n - 16]);
    timeout(Duration::from_secs(120), s.write_all(&packet)).await??;
    Ok(())
}
pub struct Chunk {
    pub id: u32,
    pub offset: u64,
    pub data: Vec<u8>,
}
/// The largest chunk taken from a phone. They grow with the file, past 2 MiB (#487).
pub const MAX_CHUNK: usize = 16 * 1024 * 1024;
/// The next chunk on a lane, or None once the phone has closed it between chunks.
pub async fn read_chunk(s: &mut TcpStream, key: &[u8]) -> Result<Option<Chunk>> {
    let mut h = [0; 10];
    let got = s.read(&mut h).await?;
    if got == 0 {
        return Ok(None);
    }
    s.read_exact(&mut h[got..]).await?;
    let n = u32::from_be_bytes(h[6..].try_into()?) as usize;
    if !(30..=MAX_CHUNK).contains(&n) {
        return Err(format!("invalid TCP chunk length {n}").into());
    }
    let mut b = vec![0; n];
    s.read_exact(&mut b).await?;
    b[12..].rotate_left(16);
    let mut data = open(key, &b)?;
    let len = u16::from_be_bytes(data[data.len() - 2..].try_into()?) as usize;
    let pos = (data.len() - 2)
        .checked_sub(len)
        .ok_or("missing chunk metadata")?;
    let f = Frame::parse(&data[pos..pos + len])?;
    ensure(
        f.kind == 256 && f.num(3)? as usize == pos,
        "wrong streamlet length",
    )?;
    data.truncate(pos);
    Ok(Some(Chunk {
        id: f.num(1)?,
        offset: f.size(2)?,
        data,
    }))
}
#[cfg(test)]
#[tokio::test]
async fn large_chunks_and_a_closed_lane() -> Result<()> {
    let key = [9; 16];
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let mut phone = TcpStream::connect(listener.local_addr()?).await?;
    let (mut pc, _) = listener.accept().await?;
    let sizes = [1usize, 2 * 1024 * 1024, 4 * 1024 * 1024, 12 * 1024 * 1024];
    let sender = tokio::spawn(async move {
        for n in sizes {
            chunk(&mut phone, &key, 1, n as u64, &vec![n as u8; n])
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok::<_, String>(phone)
    });
    for n in sizes {
        let c = read_chunk(&mut pc, &key).await?.ok_or("closed early")?;
        assert!(c.id == 1 && c.offset == n as u64 && c.data == vec![n as u8; n]);
    }
    let mut phone = sender.await??;
    let mut header = [0; 10];
    header[6..].copy_from_slice(&(MAX_CHUNK as u32 + 1).to_be_bytes());
    phone.write_all(&header).await?;
    let e = read_chunk(&mut pc, &key).await.err().ok_or("took an oversize chunk")?;
    assert!(e.to_string().contains("16777217"), "{e}");
    drop(phone);
    assert!(read_chunk(&mut pc, &key).await?.is_none());
    Ok(())
}
#[test]
fn media_wire() {
    let a = frame(0, &[int(0, 2), int(1, 1), int(2, 0xff00)]);
    assert_eq!(hex::encode(&a),"0101ffff0000002e0000010000000000002400030000000000040000000200030001000000040000000100030002000000040000ff00");
    for n in 0..a.len() {
        assert!(Frame::parse(&a[..n]).is_err())
    }
}
