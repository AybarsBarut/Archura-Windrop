// SPDX-License-Identifier: GPL-2.0-only
//! Offline checks for service polling on a BLE-verified LAN session.

#[tokio::test]
async fn idle_poll_preserves_interleaved_logical_frames() -> super::Result<()> {
    use super::{
        mpsc, timeout, Account, Arc, Channel, DeviceService, Duration, Ipv4Addr, Link,
        LogicalInner, NetworkDevice, NetworkingEnvelope, NetworkingReplyBody, ServicePoll, Session,
    };
    // In-memory links; no radios, sockets or file channels.
    let (a, b) = mpsc::channel(8);
    let (c, d) = mpsc::channel(8);
    let make = |primary| Session {
        primary,
        account: Arc::new(Account::fixture()),
        device: NetworkDevice::default(),
        peer_id: String::new(),
        peer_type: 1,
        network: Channel {
            key: Some([7; 32]),
            ..Default::default()
        },
        ip: Ipv4Addr::LOCALHOST,
        peer: Ipv4Addr::LOCALHOST,
    };
    let mut pc = make(Link::ble_transport(a, d));
    let mut phone = make(Link::ble_transport(c, b));
    let (tx, mut states) = mpsc::unbounded_channel();
    let report = |v| tx.send(v).unwrap();
    let mut poll = ServicePoll::new(&report);
    // Start as an mDNS receiver with an overdue query. Pinning the same
    // device must wake the blocked reader without restarting the session.
    let (pin, rx) = super::watch::channel(None);
    let identity = Arc::new(super::auth::ReceiverIdentity::new(rx));
    identity.verify(&[1])?;
    poll.awaiting_pin = Some(identity);
    let mut device = NetworkDevice::default();
    device
        .services
        .push(msg!(DeviceService,name:"other".into()));
    for visible in [false, true] {
        if visible {
            device.services.push(msg!(DeviceService,app:"com.miui.mishare.connectivity".into(),name:"miLyraShare".into()));
        }
        poll.next = tokio::time::Instant::now();
        let reply = msg!(NetworkingReplyBody,status:0,device:device.clone());
        let peer = async {
            if !visible {
                assert!(timeout(Duration::from_millis(20), phone.primary.recv())
                    .await
                    .is_err());
                pin.send_replace(Some(Arc::from([1])));
            }
            assert_eq!(phone.primary.recv().await?[0] >> 3, 4);
            phone
                .net_send(4, 0, msg!(NetworkingEnvelope,kind:2,reply:reply))
                .await?;
            phone
                .write(
                    &Channel {
                        full: 42,
                        ..Default::default()
                    },
                    LogicalInner::default(),
                )
                .await
        };
        let (frame, _) = timeout(Duration::from_secs(2), async {
            tokio::try_join!(pc.frame(None, Some(&mut poll)), peer)
        })
        .await??;
        assert_eq!(frame.full(), 42);
        assert_eq!(states.try_recv().unwrap(), visible);
    }
    // An offer arriving before a reply must not be swallowed by the query.
    poll.next = tokio::time::Instant::now();
    let offer = async {
        phone.primary.recv().await?;
        phone
            .write(
                &Channel {
                    full: 43,
                    ..Default::default()
                },
                LogicalInner::default(),
            )
            .await
    };
    let (frame, _) = timeout(Duration::from_secs(2), async {
        tokio::try_join!(pc.frame(None, Some(&mut poll)), offer)
    })
    .await??;
    assert_eq!(frame.full(), 43);
    poll.reply(&NetworkingReplyBody::default());
    assert!(states.try_recv().is_err());
    poll.deadline = Some(tokio::time::Instant::now());
    assert!(poll.receive(&mut pc).await.is_err());
    assert!(states.try_recv().is_err());
    Ok(())
}

#[test]
fn service_poll_distinguishes_missing_services_from_unset_status() {
    use super::{mpsc, DeviceService, NetworkDevice, NetworkingReplyBody, ServicePoll};
    let (tx, mut states) = mpsc::unbounded_channel();
    let report = |visible| tx.send(visible).unwrap();
    let mut poll = ServicePoll::new(&report);
    poll.deadline = Some(poll.next);

    let mut device = NetworkDevice::default();
    poll.reply(&NetworkingReplyBody::default());
    poll.reply(&msg!(NetworkingReplyBody, device:device.clone()));
    device
        .services
        .push(msg!(DeviceService,app:"other".into(),name:"miLyraShare".into()));
    poll.reply(&msg!(NetworkingReplyBody, status:1, device:device.clone()));
    assert!(states.try_recv().is_err());
    assert!(poll.deadline.is_some());

    poll.reply(&msg!(NetworkingReplyBody, device:device.clone()));
    assert!(!states.try_recv().unwrap());
    assert!(poll.deadline.is_none());

    poll.deadline = Some(poll.next);
    device.services.push(
        msg!(DeviceService,app:"com.miui.mishare.connectivity".into(),name:"miLyraShare".into()),
    );
    poll.reply(&msg!(NetworkingReplyBody, device:device));
    assert!(states.try_recv().unwrap());
    assert!(poll.deadline.is_none());
}
