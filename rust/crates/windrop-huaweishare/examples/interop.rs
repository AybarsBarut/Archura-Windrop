// SPDX-License-Identifier: GPL-3.0-only
//! Test-only loopback peer for scripts/test-huawei-interop.py. No LAN discovery.
use windrop_huaweishare::{files, identity::Identity, receive, send};
use std::{
    env,
    future::pending,
    io::{self, Write},
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().collect();
    let local = Ipv4Addr::new(127, 0, 0, 2);
    let phone = Ipv4Addr::LOCALHOST;
    let me = &Identity::load(&PathBuf::from(&args[2]))?;
    let accept = &args[3] == "accept";
    let name = "Rust PC";
    match args[1].as_str() {
        "rx" => {
            let listener = TcpListener::bind((local, 0)).await?;
            println!("{}", listener.local_addr()?.port());
            io::stdout().flush()?;
            let (stream, addr) = listener.accept().await?;
            assert_eq!(addr.ip(), phone);
            let folder = PathBuf::from(&args[4]);
            let job = receive::Job {
                me,
                name,
                local,
                phone,
                folder: &folder,
            };
            let mut asked = false;
            let got = receive::receive(
                &job,
                stream,
                pending(),
                |count, size| {
                    eprintln!("offered {count} files, {size} bytes");
                    asked = true;
                    async move { accept }
                },
                |_, _| {},
            )
            .await?;
            assert!(asked);
            assert_eq!(got.is_some(), accept);
        }
        "tx" => {
            let paths = args[5..].iter().map(PathBuf::from).collect::<Vec<_>>();
            let items = files::outgoing(&paths)?;
            let to = SocketAddrV4::new(phone, args[4].parse()?);
            let job = send::Job {
                me,
                name,
                local,
                to,
                files: &items,
            };
            let result = send::send(&job, pending(), |_| {}).await?;
            assert_eq!(
                result,
                if accept {
                    send::Sent::Delivered
                } else {
                    send::Sent::Declined
                }
            );
        }
        _ => return Err("expected tx/rx".into()),
    }
    Ok(())
}
