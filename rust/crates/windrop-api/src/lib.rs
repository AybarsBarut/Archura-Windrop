// SPDX-License-Identifier: GPL-2.0-only
//! Transport-neutral desktop operations. The app pipe does not accept MCP tool names.
pub mod controls;
pub mod identity;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const LIMIT: u64 = 65_536;
pub const VERSION: u32 = 1;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub id: String,
    pub protocol: String,
    pub generation: String,
    pub revision: u64,
}
impl Target {
    pub fn capture(p: &Value, revision: u64) -> Option<Self> {
        Some(Self {
            id: p["id"].as_str()?.into(),
            protocol: p["protocol"].as_str()?.into(),
            generation: p["generation"].as_str()?.into(),
            revision,
        })
    }
    pub fn send(&self, files: &[String]) -> Value {
        json!({"deviceIds":[self.id],"files":files,
               "linkGuard":{"generation":self.generation,"protocol":self.protocol,"revision":self.revision}})
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Status {},
    Devices {},
    SendFiles { target: Target, paths: Vec<String> },
    SendLink { target: Target, url: String },
    Transfer { id: String },
    Watch { id: String, after: u64 },
    Cancel { id: String },
}
pub fn local_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() > 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && matches!(b[2], b'/' | b'\\')
        && !s[2..].contains(':')
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
impl Request {
    pub fn valid(&self) -> bool {
        let target_ok = |p: &Target| !p.generation.is_empty() && !p.protocol.is_empty();
        match self {
            Self::SendFiles { target, paths } => {
                target_ok(target)
                    && paths.iter().all(|p| local_path(p))
                    && controls::find("send_files")
                        .is_some_and(|t| t.valid(&json!({"device":target.id,"paths":paths})))
            }
            Self::SendLink { target, url } => {
                target_ok(target)
                    && (url.starts_with("https://") || url.starts_with("http://"))
                    && !url.chars().any(|c| c.is_control() || c.is_whitespace())
                    && controls::find("send_link")
                        .is_some_and(|t| t.valid(&json!({"device":target.id,"url":url})))
            }
            Self::Transfer { id } | Self::Watch { id, .. } | Self::Cancel { id } => {
                !id.is_empty() && id.len() <= 64
            }
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_admin_passthrough_or_remote_paths() {
        for v in [
            json!({"op":"status","name":"send_clipboard"}),
            json!({"op":"update_install"}),
            json!({"op":"devices","user":"trusted.exe"}),
            json!({"op":"history_list"}),
        ] {
            assert!(serde_json::from_value::<Request>(v).is_err());
        }
        for f in [
            r"\\remote\share\a",
            "http://host",
            "relative",
            r"C:\doc:stream",
            "--send",
        ] {
            assert!(!local_path(f));
        }
    }
    #[test]
    fn exact_endpoint_guard() {
        let t =
            Target::capture(&json!({"id":"a","protocol":"airdrop","generation":"v"}), 9).unwrap();
        assert_eq!(
            t.send(&["file".into()]),
            json!({"deviceIds":["a"],"files":["file"],
            "linkGuard":{"generation":"v","protocol":"airdrop","revision":9}})
        );
        let files = |paths| Request::SendFiles {
            target: t.clone(),
            paths,
        };
        assert!(files(vec![r"C:\文件\my video.mp4".into()]).valid());
        assert!(!files(vec![]).valid());
        assert!(!files(vec![r"C:\x".into(); 17]).valid());
    }
}
