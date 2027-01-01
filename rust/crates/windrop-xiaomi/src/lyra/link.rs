// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use std::io::{self, Write};

const KCP_CONVERSATION: u32 = 0x1234_5678;
const KCP_HEADER_BYTES: usize = 24;
const KCP_CMD_PUSH: u8 = 81;

struct Output(std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>);
impl Write for Output {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().push(b.to_vec());
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub struct Link {
    pub port: u16,
    sender: mpsc::Sender<Vec<u8>>,
    reader: mpsc::Receiver<Vec<u8>>,
}

/// A fresh KCP conversation always begins with a PUSH segment whose send
/// sequence number is zero.  The public listener reuses one advertised UDP
/// port across sessions, so trailing ACKs and retransmissions from the last
/// session can arrive on the next listen socket.  Accepting any packet with
/// the fixed conversation id would turn one of those packets into a new
/// session that waits for a handshake that never comes.
fn starts_kcp_conversation(packet: &[u8]) -> bool {
    let mut rest = packet;
    let mut fresh_push = false;
    while !rest.is_empty() {
        if rest.len() < KCP_HEADER_BYTES {
            return false;
        }
        let conv = u32::from_le_bytes(rest[0..4].try_into().unwrap());
        if conv != KCP_CONVERSATION {
            return false;
        }
        let command = rest[4];
        let length = u32::from_le_bytes(rest[20..24].try_into().unwrap()) as usize;
        let end = match KCP_HEADER_BYTES.checked_add(length) {
            Some(end) if end <= rest.len() => end,
            _ => return false,
        };
        if command == KCP_CMD_PUSH {
            let sequence = u32::from_le_bytes(rest[12..16].try_into().unwrap());
            if sequence == 0 {
                if !super::public::starts_physical_sync(&rest[KCP_HEADER_BYTES..end], rest[5] != 0) {
                    return false;
                }
                fresh_push = true;
            }
        }
        rest = &rest[end..];
    }
    fresh_push
}

impl Link {
    pub async fn connect(ip: Ipv4Addr, peer: SocketAddrV4) -> Result<Self> {
        let s = UdpSocket::bind((ip, 0)).await?;
        let _ = windrop_transfer::netif::pin_unicast_if_v4(&s, ip);
        s.connect(peer).await?;
        Self::start(s, None)
    }
    pub async fn accept(s: UdpSocket, peer: Ipv4Addr) -> Result<Self> {
        if let Ok(std::net::SocketAddr::V4(local)) = s.local_addr() {
            let _ = windrop_transfer::netif::pin_unicast_if_v4(&s, *local.ip());
        }
        let mut buf = vec![0u8; 65536];
        loop {
            let (n, a) = s.recv_from(&mut buf).await?;
            if a.ip() != peer || n < KCP_HEADER_BYTES || buf[..4] != KCP_CONVERSATION.to_le_bytes()
            {
                continue;
            }
            s.connect(a).await?;
            buf.truncate(n);
            return Self::start(s, Some(buf));
        }
    }
    pub async fn accept_lan(
        s: UdpSocket,
        local: Ipv4Addr,
        prefix: u8,
        eligible: impl Fn(Ipv4Addr) -> bool,
    ) -> Result<(Self, Ipv4Addr)> {
        let _ = windrop_transfer::netif::pin_unicast_if_v4(&s, local);
        let mask = u32::MAX
            .checked_shl(32 - prefix.min(32) as u32)
            .unwrap_or(0);
        let mut buf = vec![0u8; 65536];
        loop {
            let (n, a) = s.recv_from(&mut buf).await?;
            let ip = match a.ip() {
                std::net::IpAddr::V4(ip) => ip,
                _ => continue,
            };
            if ip == local
                || ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_broadcast()
                || (u32::from(ip) ^ u32::from(local)) & mask != 0
                || a.port() < 1024
                || n < KCP_HEADER_BYTES
                || !eligible(ip)
                || !starts_kcp_conversation(&buf[..n])
            {
                continue;
            }
            s.connect(a).await?;
            buf.truncate(n);
            return Self::start(s, Some(buf)).map(|link| (link, ip));
        }
    }
    fn start(s: UdpSocket, first: Option<Vec<u8>>) -> Result<Self> {
        let port = s.local_addr()?.port();
        let (sender, tx) = mpsc::channel(128);
        let (rx, reader) = mpsc::channel(128);
        tokio::spawn(async move {
            if let Err(e) = pump(s, first, tx, rx).await {
                eprintln!("Lyra KCP: {e}")
            }
        });
        Ok(Self {
            port,
            sender,
            reader,
        })
    }
    pub async fn send(&self, b: Vec<u8>) -> Result<()> {
        self.sender.send(b).await.map_err(|_| "link stopped")?;
        Ok(())
    }
    pub async fn recv(&mut self) -> Result<Vec<u8>> {
        Ok(self.reader.recv().await.ok_or("Lyra connection closed")?)
    }
}
async fn pump(
    socket: UdpSocket,
    first: Option<Vec<u8>>,
    mut tx: mpsc::Receiver<Vec<u8>>,
    rx: mpsc::Sender<Vec<u8>>,
) -> Result<()> {
    let output = Arc::default();
    let mut k = kcp::Kcp::new(KCP_CONVERSATION, Output(Arc::clone(&output)));
    k.set_nodelay(true, 10, 2, true);
    k.set_wndsize(4096, 4096);
    let start = Instant::now();
    k.update(0)?;
    let mut tick = tokio::time::interval(Duration::from_millis(10));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut buf = vec![0; 65536];
    let mut closed = None;
    if let Some(packet) = first {
        k.input(&packet)?;
    }
    loop {
        k.update(start.elapsed().as_millis() as u32)?;
        while let Ok(n) = k.peeksize() {
            ensure(n <= 256 * 1024, "oversize KCP packet")?;
            let mut data = vec![0; n];
            k.recv(&mut data)?;
            if !rx.is_closed() {
                rx.try_send(data).map_err(|_| "KCP consumer stalled")?
            }
        }
        let packets = std::mem::take(&mut *output.lock().unwrap());
        for b in packets {
            socket.send(&b).await?;
        }
        if k.is_dead_link() || closed.is_some_and(|d| Instant::now() > d || k.wait_snd() == 0) {
            return Ok(());
        }
        tokio::select! {
        m=tx.recv(),if closed.is_none()&&k.wait_snd()<256=>match m{
        Some(data)=>{k.send(&data)?;k.flush()?;},
        None=>closed=Some(Instant::now()+Duration::from_secs(1))
        },
        n=socket.recv(&mut buf)=>{let n=n?;k.input(&buf[..n])?;},
        _=tick.tick()=>{}
        }
    }
}

#[cfg(test)]
#[test]
fn only_fresh_kcp_push_starts_reused_lan_listener() {
    fn segment(command: u8, sequence: u32, payload: &[u8]) -> Vec<u8> {
        let mut packet = vec![0u8; KCP_HEADER_BYTES];
        packet[0..4].copy_from_slice(&KCP_CONVERSATION.to_le_bytes());
        packet[4] = command;
        packet[12..16].copy_from_slice(&sequence.to_le_bytes());
        packet[20..24].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        packet.extend_from_slice(payload);
        packet
    }

    let sync = super::public::physical(msg!(PhysicalFrameInner, kind: 1,
        sync_request: msg!(PhysicalSync, medium: 128))).unwrap();
    let fresh = segment(KCP_CMD_PUSH, 0, &sync);
    assert!(starts_kcp_conversation(&fresh));
    assert!(!starts_kcp_conversation(&segment(KCP_CMD_PUSH, 0, &[])));
    assert!(!starts_kcp_conversation(&segment(KCP_CMD_PUSH, 0, &[1, 2, 3])));
    let mut split = segment(KCP_CMD_PUSH, 0, &sync[..5]);
    assert!(!starts_kcp_conversation(&split));
    split[5] = 1;
    assert!(starts_kcp_conversation(&split));
    assert!(!starts_kcp_conversation(&segment(
        KCP_CMD_PUSH,
        1,
        &[1, 2, 3]
    )));
    assert!(!starts_kcp_conversation(&segment(82, 0, &[])));

    let mut concatenated = segment(82, 9, &[]);
    concatenated.extend_from_slice(&fresh);
    assert!(starts_kcp_conversation(&concatenated));

    assert!(!starts_kcp_conversation(&fresh[..fresh.len() - 1]));
    let mut wrong_conversation = fresh.clone();
    wrong_conversation[0] ^= 1;
    assert!(!starts_kcp_conversation(&wrong_conversation));
}

#[cfg(test)]
#[tokio::test]
async fn segmented_messages() -> Result<()> {
    let ip = Ipv4Addr::LOCALHOST;
    let s = UdpSocket::bind((ip, 0)).await?;
    let mut a = Link::connect(ip, SocketAddrV4::new(ip, s.local_addr()?.port())).await?;
    a.send(vec![17; 62000]).await?;
    let mut b = timeout(Duration::from_secs(3), Link::accept(s, ip)).await??;
    assert_eq!(
        timeout(Duration::from_secs(5), b.recv()).await??,
        vec![17; 62000]
    );
    b.send(vec![1, 2, 3]).await?;
    assert_eq!(
        timeout(Duration::from_secs(5), a.recv()).await??,
        vec![1, 2, 3]
    );
    Ok(())
}

#[cfg(windows)]
impl Link {
    pub(super) async fn pinned(ip: Ipv4Addr, peer: SocketAddrV4) -> Result<Self> {
        let socket = UdpSocket::bind((ip, 0)).await?;
        ensure(windrop_transfer::netif::pin_unicast_if_v4(&socket, ip)?, "interface not pinned")?;
        socket.connect(peer).await?;
        Self::start(socket, None)
    }

    pub(super) fn ble_transport(
        sender: mpsc::Sender<Vec<u8>>,
        reader: mpsc::Receiver<Vec<u8>>,
    ) -> Self {
        Self { port: 0, sender, reader }
    }
}
