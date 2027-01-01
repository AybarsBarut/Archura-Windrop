// SPDX-License-Identifier: GPL-2.0-only
//! BLE carrier for the existing authenticated Networking service.
use super::super::*;
use super::{frame, Handoff};
use windows::{
    Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristic, GattCommunicationStatus, GattWriteOption,
    },
    Storage::Streams::DataWriter,
};

fn lan_endpoint(device: &NetworkDevice) -> Result<Option<SocketAddrV4>> {
    // Missing values are normal off Wi-Fi. Malformed targets are not.
    let address = std::str::from_utf8(device.lan_ip.as_deref().unwrap_or_default())?.trim();
    let port = u16::try_from(device.lan_port.unwrap_or_default())?;
    if address.is_empty() {
        return Ok(None);
    }
    let ip = address.parse::<Ipv4Addr>()?;
    if ip.is_unspecified() {
        return Ok(None);
    }
    ensure(ip.is_private() && !ip.is_loopback(), "invalid LAN address")?;
    Ok((port != 0).then(|| SocketAddrV4::new(ip, port)))
}

fn valid_target(local: Ipv4Addr, prefix: u8, peer: Ipv4Addr, own: &[Ipv4Addr]) -> bool {
    if !(1..=30).contains(&prefix)
        || !local.is_private()
        || !peer.is_private()
        || peer == local
        || own.contains(&peer)
    {
        return false;
    }
    let mask = u32::MAX << (32 - prefix);
    let host = u32::from(peer);
    (host ^ u32::from(local)) & mask == 0 && host & !mask != 0 && host & !mask != !mask
}

fn check_target(local: Ipv4Addr, prefix: u8, peer: Ipv4Addr) -> Result<()> {
    let own: Vec<_> = if_addrs::get_if_addrs()?
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v) => Some(v.ip),
            _ => None,
        })
        .collect();
    ensure(
        own.contains(&local) && valid_target(local, prefix, peer, &own),
        "invalid LAN target",
    )?;
    Ok(())
}

fn same_device(ble: &[u8], lan: &[u8]) -> bool {
    !ble.is_empty() && ble == lan
}

async fn verify_lan(
    ble: Session,
    ep: SocketAddrV4,
    context: &super::Context,
    name: String,
) -> Result<super::Verified> {
    let expected = ble.account.verified_leaf()?;
    let mut account = Arc::try_unwrap(ble.account).map_err(|_| "BLE account still in use")?;
    account.begin_discovery();
    let (ip, prefix) = context.network;
    check_target(ip, prefix, *ep.ip())?;
    account.expected_peer = Some(expected.clone());
    let link = Link::pinned(ip, ep).await?;
    let lan = Session::connect_over(link, account, ip, ep, &context.name, false).await?;
    let actual = lan.account.verified_leaf()?;
    ensure(same_device(&expected, &actual), "peer certificate mismatch")?;
    Ok(super::Verified {
        ep,
        name,
        leaf: expected,
    })
}

async fn bootstrap(
    account: Account,
    primary: Link,
    name: &str,
) -> Result<(Session, NetworkDevice)> {
    const BLE: u64 = 2;
    let nonce = rand::random::<[u8; 32]>().to_vec();
    let cred = msg!(DeviceCredential,signature:account.sign(&nonce),nonce:nonce,certificate:account.cert.clone());
    // No LAN listener exists at bootstrap. Do not advertise a bogus port.
    let device = msg!(NetworkDevice,name:name.into(),market_name:name.into(),device_type:account.kind,
        full_id:account.full.as_bytes().to_vec(),account_id:sha(&account.uid).into_bytes(),
        supported_medium:384,short_id:account.short().into(),
        group:msg!(DeviceGroupOuter,version:1,group:msg!(DeviceGroupInner,kind:3,credential:cred)));
    let local = msg!(PhysicalDevice,short_id:account.short().as_bytes().to_vec(),version:1,
        account_id:device.account_id()[..4].to_vec(),device_type:account.kind,name:name.into(),supported_medium:128|BLE);
    let mut s = Session {
        primary,
        account: Arc::new(account),
        device,
        peer_id: String::new(),
        peer_type: 0,
        network: Channel::default(),
        ip: Ipv4Addr::UNSPECIFIED,
        peer: Ipv4Addr::UNSPECIFIED,
    };
    s.physical(msg!(PhysicalFrameInner,id:1,kind:1,sync_request:msg!(PhysicalSync,timestamp:now(),device:local,medium:BLE,medium_dup:BLE))).await?;
    let (_, body) = s.next(1).await?;
    let peer = PhysicalFrameInner::decode(body.as_slice())?
        .sync_reply
        .and_then(|r| r.device)
        .ok_or("no physical device")?;
    ensure(peer.device_type() == 1, "unexpected device type")?;
    s.peer_type = peer.device_type();
    s.peer_id = std::str::from_utf8(peer.short_id().get(..8).ok_or("short id")?)?.to_owned();
    eprintln!("Lyra BLE: starting account authentication");
    s.network = s.join(NET, 1).await?;
    eprintln!("Lyra BLE: account authenticated");
    s.sync_services().await?;
    let (_, body) = s.next(4).await?;
    let reply = NetworkingReplyBody::decode(body.as_slice())?;
    ensure(reply.status() == 0, "networking refused")?;
    let peer = reply.device.ok_or("missing networking device")?;
    Ok((s, peer))
}

fn share_target(peer: &NetworkDevice) -> Result<Handoff<(SocketAddrV4, String)>> {
    // Networking stays available with Mi Share off. The phone may omit status
    // even when sharing is enabled, so check the advertised service itself.
    if !advertises_share(peer) {
        eprintln!("Lyra BLE: miLyraShare not advertised; skipping LAN");
        return Ok(Handoff::Skipped);
    }
    let Some(ep) = lan_endpoint(peer)? else {
        return Ok(Handoff::AwaitingLan);
    };
    let name = [peer.name(), peer.market_name()]
        .into_iter()
        .map(str::trim)
        .find(|n| !n.is_empty() && n.len() <= 256 && !n.chars().any(char::is_control))
        .unwrap_or("Xiaomi HyperOS")
        .to_owned();
    Ok(Handoff::Ready((ep, name)))
}

async fn write_fragment(ch: &GattCharacteristic, bytes: &[u8]) -> Result<()> {
    let data = DataWriter::new()?;
    data.WriteBytes(bytes)?;
    let op =
        ch.WriteValueWithOptionAsync(&data.DetachBuffer()?, GattWriteOption::WriteWithResponse)?;
    ensure(
        super::gatt(op).await? == GattCommunicationStatus::Success,
        "GATT write rejected",
    )
}

pub(super) async fn exchange(
    mut account: Account,
    writer: &GattCharacteristic,
    mtu: u16,
    incoming: mpsc::Receiver<Vec<u8>>,
    name: &str,
) -> Result<(Session, NetworkDevice)> {
    account.begin_discovery();
    let (tx, mut outgoing) = mpsc::channel(8);
    let link = Link::ble_transport(tx, incoming);
    let handshake = bootstrap(account, link, name);
    tokio::pin!(handshake);
    let mut index = 0u16;
    loop {
        tokio::select! {
            result=&mut handshake=>return result,
            Some(packet)=outgoing.recv()=> {
                for part in frame::fragment(mtu,index,&packet)? {
                    write_fragment(writer,&part).await?;
                }
                index=index.wrapping_add(1);
            }
        }
    }
}

// No subscription is needed to validate the returned LAN endpoint.
pub(super) async fn finish(
    (ble, peer): (Session, NetworkDevice),
    context: &super::Context,
) -> Result<Handoff<super::Verified>> {
    let (ep, name) = match share_target(&peer)? {
        Handoff::Ready(target) => target,
        Handoff::Skipped => return Ok(Handoff::Skipped),
        Handoff::AwaitingLan => return Ok(Handoff::AwaitingLan),
    };
    let mut stop = context.stop.clone();
    tokio::select! {
        biased;
        _ = stop.wait_for(|quit| *quit) => Err("discovery stopped".into()),
        result = timeout(Duration::from_secs(55), verify_lan(ble, ep, context, name)) =>
            result?.map(Handoff::Ready),
    }
}

#[tokio::test]
async fn physical_sync_uses_ble_and_stops_on_disconnect() -> Result<()> {
    let (tx, mut writes) = mpsc::channel(1);
    let (phone, rx) = mpsc::channel(1);
    let mut account = Account::fixture();
    account.full = "A".repeat(64);
    let mut pending = Box::pin(bootstrap(account, Link::ble_transport(tx, rx), "Windrop"));
    let packet = tokio::select! {
        _=&mut pending=>return Err("ended before request".into()),
        packet=writes.recv()=>packet.ok_or("missing request")?,
    };
    assert_eq!(packet[0] >> 3, 1);
    let sync = PhysicalOuter::decode(&packet[4..])?
        .envelope
        .unwrap()
        .frame
        .unwrap()
        .sync_request
        .unwrap();
    assert_eq!((sync.medium(), sync.medium_dup()), (2, 2));
    assert_eq!(sync.device.unwrap().supported_medium(), 130);
    drop(phone);
    assert!(timeout(Duration::from_secs(1), pending).await?.is_err());
    assert!(writes.try_recv().is_err());
    Ok(())
}

#[test]
fn ble_handoff_requires_advertised_mi_share() -> Result<()> {
    let mut peer = msg!(NetworkDevice,lan_ip:b"192.168.1.7".to_vec(),lan_port:10000);
    assert!(matches!(share_target(&peer)?, Handoff::Skipped));
    let app = "com.miui.mishare.connectivity";
    peer.services
        .push(msg!(DeviceService,app:app.into(),name:"miLyraShareTransfer".into()));
    peer.services
        .push(msg!(DeviceService,app:"other".into(),name:"miLyraShare".into()));
    assert!(matches!(share_target(&peer)?, Handoff::Skipped));
    peer.services
        .push(msg!(DeviceService,app:app.into(),name:"miLyraShare".into()));
    assert!(matches!(share_target(&peer)?, Handoff::Ready((ep, _)) if ep.port() == 10000));
    peer.lan_port = None;
    assert!(matches!(share_target(&peer)?, Handoff::AwaitingLan));
    peer.lan_port = Some(10000);
    peer.lan_ip = None;
    assert!(matches!(share_target(&peer)?, Handoff::AwaitingLan));
    peer.lan_ip = Some(b"0.0.0.0".to_vec());
    assert!(matches!(share_target(&peer)?, Handoff::AwaitingLan));
    peer.lan_ip = Some(b"127.0.0.1".to_vec());
    assert!(share_target(&peer).is_err());
    Ok(())
}

#[test]
fn validate_endpoint() {
    let mut d = msg!(NetworkDevice,lan_ip:b"192.168.1.7".to_vec(),lan_port:10000);
    assert_eq!(lan_endpoint(&d).unwrap().unwrap().port(), 10000);
    d.lan_port = Some(0);
    assert!(lan_endpoint(&d).unwrap().is_none());
    d.lan_port = Some(65536);
    assert!(lan_endpoint(&d).is_err());
    d.lan_port = Some(1);
    d.lan_ip = Some(b"0.0.0.0".to_vec());
    assert!(lan_endpoint(&d).unwrap().is_none());
    for bad in ["127.0.0.1", "224.0.0.251", "example.com", "8.8.8.8"] {
        d.lan_ip = Some(bad.as_bytes().to_vec());
        assert!(lan_endpoint(&d).is_err());
    }
}

#[test]
fn reject_other_subnets_local_aliases_and_reserved_hosts() {
    let ip = |n| Ipv4Addr::new(192, 168, 1, n);
    let own = [ip(2), ip(3)];
    assert!(valid_target(ip(2), 25, ip(4), &own));
    for last in [0, 2, 3, 127, 129, 255] {
        assert!(!valid_target(ip(2), 25, ip(last), &own));
    }
    for prefix in [0, 31, 32, 33] {
        assert!(!valid_target(ip(2), prefix, ip(4), &own));
    }
}

#[test]
fn require_identical_verified_leaves() {
    assert!(same_device(b"leaf", b"leaf"));
    assert!(!same_device(b"same-prefix-A", b"same-prefix-B"));
    assert!(!same_device(&[], &[]));
}
