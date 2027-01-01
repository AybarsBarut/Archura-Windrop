// SPDX-License-Identifier: GPL-3.0-only
use crate::{files, identity::Identity, receive, send};
use std::{
    future::pending,
    io,
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};
use tokio::{net::TcpListener, time::timeout};

/// Exercise both roles on loopback without advertising, using disposable identities.
pub async fn run() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let src = temp.path().join("src");
    let dst = temp.path().join("dst");
    std::fs::create_dir(&src)?;
    std::fs::create_dir(&dst)?;
    let paths = [src.join("照片.jpg"), src.join("test.bin")];
    let payload: Vec<u8> = (0..100_000).map(|i| (i % 251) as u8).collect();
    std::fs::write(&paths[0], &payload)?;
    std::fs::write(&paths[1], b"second")?;
    let items = files::outgoing(&paths)?;
    let a = Identity::generate()?;
    let b = Identity::generate()?;
    let local = Ipv4Addr::LOCALHOST;
    // #885: an EOF before the offer used to surface as just "early eof",
    // without the failed stage in either the transfer result or the sender log.
    for (opened, stage) in [(false, "session opening"), (true, "device capabilities")] {
        let listener = TcpListener::bind((local, 0)).await?;
        let tx = send::Job {
            me: &a,
            name: "Sender",
            local,
            to: SocketAddrV4::new(local, listener.local_addr()?.port()),
            files: &items,
        };
        let peer = async {
            use crate::wire::{read_frame, write, Header};
            let (mut stream, _) = listener.accept().await?;
            let wait = Duration::from_secs(5);
            let hello = read_frame(&mut stream, wait).await?;
            assert_eq!(hello.header.module, 8);
            if opened {
                let mut reply = Header::new(8, 0);
                reply.flags = 1;
                write(&mut stream, &reply.pack(b"{\"CODE\":4}\0")).await?;
                assert_eq!(read_frame(&mut stream, wait).await?.header.module, 9);
            }
            tokio::io::AsyncWriteExt::shutdown(&mut stream).await
        };
        let (sent, closed) = timeout(Duration::from_secs(15), async {
            tokio::join!(send::send(&tx, pending(), |_| panic!("unexpected progress")), peer)
        })
        .await
        .map_err(|_| io::Error::other("Huawei pre-offer test timed out"))?;
        closed?;
        let error = sent.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert!(error.to_string().starts_with(&format!("{stage}: ")));
    }
    for accept in [false, true] {
        let listener = TcpListener::bind((local, 0)).await?;
        let to = SocketAddrV4::new(local, listener.local_addr()?.port());
        let tx = send::Job {
            me: &a,
            name: "Sender",
            local,
            to,
            files: &items,
        };
        let rx = receive::Job {
            me: &b,
            name: "Receiver",
            local,
            phone: local,
            folder: &dst,
        };
        let receiver = async {
            let (stream, _) = listener.accept().await?;
            receive::receive(
                &rx,
                stream,
                pending(),
                |count, size| async move {
                    assert_eq!((count, size), (2, 100006));
                    accept
                },
                |_, _| {},
            )
            .await
        };
        let (sent, received) = timeout(Duration::from_secs(45), async {
            tokio::join!(send::send(&tx, pending(), |_| {}), receiver)
        })
        .await
        .map_err(|_| io::Error::other("Huawei loopback timed out"))?;
        let sent = sent?;
        let received = received?;
        if accept {
            assert_eq!(sent, send::Sent::Delivered);
            assert_eq!(received.unwrap().len(), 2);
            for file in &paths {
                assert_eq!(
                    std::fs::read(file)?,
                    std::fs::read(dst.join(file.file_name().unwrap()))?
                );
            }
        } else {
            assert_eq!(sent, send::Sent::Declined);
            assert!(received.is_none());
            assert_eq!(std::fs::read_dir(&dst)?.count(), 0);
        }
    }
    Ok(())
}
#[tokio::test]
async fn loopback() {
    run().await.unwrap()
}
