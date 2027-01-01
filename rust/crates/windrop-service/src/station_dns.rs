// SPDX-License-Identifier: GPL-2.0-only
use crate::{storage::*, wlan_ipv4::*};
use std::{
    fs,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, sync::Mutex, time::timeout};
use uuid::Uuid;
const FILE: &str = "station-dns.json";
#[derive(PartialEq, Debug)]
pub enum DnsStep {
    None,
    CheckOverride,
    TryParked,
}
pub fn next_step(
    dhcp: bool,
    set: &[String],
    from: &[String],
    park: &[String],
    encrypted: bool,
    new_join: bool,
) -> DnsStep {
    use DnsStep::*;
    if !dhcp || from.is_empty() {
        return None;
    }
    if set.is_empty() {
        return if new_join && !park.is_empty() {
            TryParked
        } else {
            None
        };
    }
    if encrypted
        || set == from
        || set
            .iter()
            .any(|s| s.parse::<Ipv4Addr>().is_ok_and(|a| a.is_loopback()))
    {
        None
    } else {
        CheckOverride
    }
}
pub fn parked(dir: &Path) -> Vec<String> {
    let file = dir.join(FILE);
    check(&file)
        .ok()
        .and_then(|_| fs::read(file).ok())
        .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|s| usable_ipv4(s))
        .collect()
}
pub fn forget(dir: &Path) {
    let _ = fs::remove_file(dir.join(FILE));
}
pub fn build_dns_query(id: u16) -> Vec<u8> {
    let mut b = id.to_be_bytes().to_vec();
    b.extend(b"\x01\0\0\x01\0\0\0\0\0\0\x03www\x0fmsftconnecttest\x03com\0\0\x01\0\x01");
    b
}
pub async fn dns_answers(server: SocketAddr, source: Option<Ipv4Addr>, limit: Duration) -> bool {
    let query = build_dns_query((Uuid::new_v4().as_u128() as u16).max(1));
    matches!(
        timeout(limit, async {
            let socket = UdpSocket::bind((source.unwrap_or(Ipv4Addr::UNSPECIFIED), 0)).await?;
            socket.connect(server).await?;
            socket.send(&query).await?;
            let mut b = [0; 1500];
            loop {
                let n = socket.recv(&mut b).await?;
                if n >= 12 && b[..2] == query[..2] && b[2] & 128 != 0 {
                    return Ok::<_, std::io::Error>(());
                }
            }
        })
        .await,
        Ok(Ok(()))
    )
}
async fn answers(servers: &[String], src: Option<Ipv4Addr>) -> bool {
    for _ in 0..2 {
        let mut tasks = tokio::task::JoinSet::new();
        for s in servers {
            if let Ok(ip) = s.parse() {
                tasks.spawn(dns_answers(
                    SocketAddr::new(ip, 53),
                    src,
                    Duration::from_secs(2),
                ));
            }
        }
        while let Some(r) = tasks.join_next().await {
            if r.unwrap_or(false) {
                return true;
            }
        }
    }
    false
}
fn encrypted(id: Uuid) -> bool {
    use windows_sys::Win32::System::Registry::*;
    unsafe {
        let mut k = std::ptr::null_mut();
        let p = wide(&format!(
            r"SYSTEM\CurrentControlSet\Services\Dnscache\InterfaceSpecificParameters\{}\DohInterfaceSettings",
            id.braced()
        ));
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, p.as_ptr(), 0, KEY_READ, &mut k) != 0 {
            return false;
        }
        let mut len = 256;
        let status = RegEnumKeyExW(
            k,
            0,
            [0u16; 256].as_mut_ptr(),
            &mut len,
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        RegCloseKey(k);
        status == 0
    }
}
#[derive(Default)]
struct State {
    dead: u8,
    servers: Vec<String>,
    tried: Option<Instant>,
}
#[derive(Default)]
pub struct StationDns(Arc<Mutex<State>>);
impl StationDns {
    pub fn check(&self, dir: &Path, id: Uuid, name: String, source: Ipv4Addr, joined: Instant) {
        let Ok(mut state) = self.0.clone().try_lock_owned() else {
            return;
        };
        let dir = dir.to_owned();
        tokio::spawn(async move {
            let k = key_path(id);
            let get = |key| multi(&reg(&k, key).unwrap_or_default());
            let set = get("NameServer");
            let from = get("DhcpNameServer");
            let park = parked(&dir);
            let dhcp = reg(&k, "EnableDHCP").as_deref() == Some("1");
            let src = Some(source);
            match next_step(
                dhcp,
                &set,
                &from,
                &park,
                encrypted(id),
                state.tried != Some(joined),
            ) {
                DnsStep::CheckOverride => {
                    if state.servers != set {
                        state.servers = set.clone();
                        state.dead = 0
                    }
                    if answers(&set, None).await
                        || answers(&set, src).await
                        || !answers(&from, src).await
                    {
                        state.dead = 0;
                        return;
                    }
                    state.dead += 1;
                    if state.dead < 2 {
                        return;
                    }
                    state.dead = 0;
                    if get("NameServer") != set || encrypted(id) {
                        return;
                    }
                    if atomic(&dir.join(FILE), &serde_json::to_vec(&set).unwrap()).is_ok() {
                        state.tried = Some(joined);
                        tokio::task::spawn_blocking(move || netsh(dhcp_args(&name, "dnsservers")))
                            .await
                            .ok();
                    }
                }
                DnsStep::TryParked => {
                    state.tried = Some(joined);
                    if answers(&park, src).await
                        && get("NameServer").is_empty()
                        && tokio::task::spawn_blocking(move || set_dns(&name, park))
                            .await
                            .unwrap_or(false)
                    {
                        forget(&dir)
                    }
                }
                _ => {}
            }
        });
    }
}
#[cfg_attr(test, test)]
pub fn selftest() {
    let v = multi("26.26.26.53");
    let i = multi("202.98.192.67 202.98.198.167");
    let l = multi("127.0.0.1");
    let n = vec![];
    use DnsStep::*;
    for (dhcp, set, from, park, encrypted, new, want) in [
        (true, &v, &i, &n, false, true, CheckOverride),
        (true, &n, &i, &n, false, true, None),
        (true, &i, &i, &n, false, true, None),
        (false, &v, &i, &v, false, true, None),
        (true, &v, &n, &n, false, true, None),
        (true, &l, &i, &n, false, true, None),
        (true, &v, &i, &n, true, true, None),
        (true, &n, &i, &v, false, true, TryParked),
        (true, &n, &i, &v, false, false, None),
    ] {
        assert_eq!(next_step(dhcp, set, from, park, encrypted, new), want)
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let a = s.local_addr().unwrap();
            assert!(!dns_answers(a, Option::None, Duration::from_millis(100)).await);
            let mut b = [0; 512];
            s.recv_from(&mut b).await.unwrap();
            let task = tokio::spawn(dns_answers(
                a,
                Some(Ipv4Addr::LOCALHOST),
                Duration::from_secs(2),
            ));
            let (n, from) = timeout(Duration::from_secs(2), s.recv_from(&mut b))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(n, 41);
            b[0] ^= 1;
            b[2] |= 128;
            b[3] = 2;
            s.send_to(&b[..n], from).await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(!task.is_finished());
            b[0] ^= 1;
            s.send_to(&b[..n], from).await.unwrap();
            assert!(task.await.unwrap())
        })
}
