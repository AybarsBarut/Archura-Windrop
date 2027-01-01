// SPDX-License-Identifier: GPL-2.0-only
//! MTA v2 GATT 9999, characteristics 9897/9898 (read) and 9896 (write).
use super::*;
use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use p256::{
    ecdh::EphemeralSecret,
    pkcs8::{DecodePublicKey, EncodePublicKey},
    PublicKey,
};
use sha2::{Digest, Sha256};

pub struct LinkKey(EphemeralSecret);
pub struct Session([u8; 16]);
const IV: &[u8; 16] = b"0102030405060708";

impl LinkKey {
    pub fn generate() -> Self {
        Self(EphemeralSecret::random(&mut rand::rngs::OsRng))
    }
    fn public(&self) -> Result<String> {
        Ok(B64.encode(self.0.public_key().to_public_key_der()?.as_bytes()))
    }
    pub fn state(&self, busy: bool) -> Result<Value> {
        Ok(json!({"key":self.public()?,"state":busy as u8,"version":"10014","isFast":0,"pv":4}))
    }
    pub fn agree(&self, peer: &Value) -> Result<Session> {
        if peer["state"].as_i64().unwrap_or(0) != 0 {
            return Err("MTA peer busy".into());
        }
        let der = B64.decode(peer["key"].as_str().ok_or("no GATT public key")?)?;
        let public = PublicKey::from_public_key_der(&der)?;
        let shared = self.0.diffie_hellman(&public);
        let mut key = [0u8; 16];
        key.copy_from_slice(&B64.encode(shared.raw_secret_bytes()).as_bytes()[..16]);
        Ok(Session(key))
    }
    pub fn init(&self, session: &Session, name: &str, count: usize, mime: &str) -> Result<Value> {
        Ok(
            json!({"key":self.public()?,"version":session.encrypt("10014"),"pv":4,"isFast":0,
    "number":session.encrypt(&count.to_string()),"type":session.encrypt(mime),
    "device_name":session.encrypt(name),"random_code":session.encrypt("")}),
        )
    }
}
impl Session {
    pub fn encrypt(&self, s: &str) -> String {
        B64.encode(
            cbc::Encryptor::<aes::Aes128>::new((&self.0).into(), IV.into())
                .encrypt_padded_vec_mut::<Pkcs7>(s.as_bytes()),
        )
    }
    pub fn decrypt(&self, v: &Value) -> Result<String> {
        let bytes = B64.decode(v.as_str().ok_or("missing field")?)?;
        Ok(String::from_utf8(
            cbc::Decryptor::<aes::Aes128>::new((&self.0).into(), IV.into())
                .decrypt_padded_vec_mut::<Pkcs7>(&bytes)
                .map_err(|_| "invalid GATT value")?,
        )?)
    }
    pub fn offer(&self, addr: SocketAddrV4) -> Value {
        json!({"wlan":"wlan","ip":self.encrypt(&addr.ip().to_string()),"port":self.encrypt(&addr.port().to_string())})
    }
    pub fn route(&self, v: &Value, local: Ipv4Addr, prefix: u8) -> Result<SocketAddrV4> {
        let ip: Ipv4Addr = self.decrypt(&v["ip"])?.parse()?;
        let port: u16 = self.decrypt(&v["port"])?.parse()?;
        if !local.is_private()
            || !ip.is_private()
            || ip == local
            || prefix == 0
            || prefix > 32
            || port == 0
            || (u32::from(ip) ^ u32::from(local)) >> (32 - prefix) != 0
        {
            return Err("not a LAN peer".into());
        }
        Ok(SocketAddrV4::new(ip, port))
    }
}

pub fn peer(identity: &str, name: &str) -> Option<(String, String)> {
    let parts: Vec<_> = identity.trim_end_matches('\0').split('-').collect();
    if !identity.is_empty() && !matches!(parts.get(1), Some(&"r" | &"sr")) {
        return None;
    }
    let flags = if parts.len() == 6 && parts[4] == "11" {
        parts[5].parse::<u8>().unwrap_or_default()
    } else {
        0
    };
    let kind = if flags & 2 != 0 { "tablet" } else { "phone" };
    let brand = match flags & 24 {
        8 => "OPPO",
        16 => "realme",
        _ => "OPPO/OnePlus",
    };
    let key = if parts[0].len() == 12
        && parts[0] != "000000000000"
        && parts[0].bytes().all(|b| b.is_ascii_hexdigit())
    {
        format!("mta11:{}", parts[0].to_ascii_lowercase())
    } else {
        let hash = Sha256::digest(format!("{}|{kind}", name.trim().to_lowercase()));
        format!("n:{}", hex::encode(&hash[..6]))
    };
    Some((format!("mta:{key}"), format!("{brand} {kind}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn masked_rpa() {
        let (a, m) = peer("000000000000-r-a-b-11-18", "MiX").unwrap();
        assert_eq!(m, "realme tablet");
        assert_eq!(a, peer("000000000000-r-x-y-11-18", "mix").unwrap().0);
        assert!(peer("123-s-a-b-11-18", "x").is_none());
    }
    #[test]
    fn gatt_route_rejects_other_networks() -> Result<()> {
        let a = LinkKey::generate();
        let b = LinkKey::generate();
        let sender = a.agree(&b.state(false)?)?;
        let init = a.init(&sender, "电脑", 3, "*/*")?;
        let receiver = b.agree(&init)?;
        assert_eq!(receiver.decrypt(&init["device_name"])?, "电脑");
        let local = "192.168.1.2".parse()?;
        let addr = "192.168.1.5:38771".parse()?;
        assert_eq!(receiver.route(&sender.offer(addr), local, 24)?, addr);
        for ip in [
            "127.0.0.1:5",
            "192.168.2.5:38771",
            "192.168.1.2:22",
            "192.168.1.5:0",
        ] {
            assert!(receiver
                .route(&sender.offer(ip.parse()?), local, 24)
                .is_err())
        }
        assert!(a.agree(&b.state(true)?).is_err());
        Ok(())
    }
}
