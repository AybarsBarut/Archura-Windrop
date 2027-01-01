// SPDX-License-Identifier: GPL-2.0-only
//! Files and text previews share one prepare/upload/cancel transaction.
use crate::{
    engine::random_id,
    http::{self, escape, Endpoint},
    Engine, Error, Result, PEER_PREFIX,
};
use windrop_transfer::{
    names::is_sendable_url,
    progress::{ProgressTracker, TransferCancellation},
    time::FileTimestamps,
};
use serde_json::{json, Value};
use std::{io, path::Path, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    task::JoinHandle,
    time::timeout,
};

const UNREACHABLE: &str = "Could not reach the receiver's LocalSend: make sure LocalSend is open on it and in the foreground (it may stop receiving when locked or in the background), on the same network";

struct Item {
    index: usize,
    id: String,
    size: u64,
    source: String,
    name: String,
    meta: Value,
}
fn mime(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "bmp" => "image/bmp",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "txt" => "text/plain",
        "apk" => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
}
impl Item {
    async fn build(index: usize, source: String, links: bool, preserve: bool) -> Option<Self> {
        // Keep the input order in serde_json's sorted object map.
        let id = format!("{index:08x}{}", random_id());
        let (name, size, extra) = if links {
            if !is_sendable_url(&source) {
                return None;
            }
            (
                format!("{id}.txt"),
                source.len() as u64,
                json!({"preview":source}),
            )
        } else {
            let path = Path::new(&source);
            let info = tokio::fs::metadata(path).await.ok()?;
            if !info.is_file() {
                return None;
            }
            let mut times = json!({});
            for (k, t) in [
                ("modified", info.modified()),
                ("accessed", info.accessed()),
                ("created", info.created()),
            ] {
                if k == "created" && !preserve {
                    continue;
                }
                if let Some(value) = t.ok().and_then(FileTimestamps::format_iso_utc) {
                    times[k] = json!(value)
                }
            }
            (
                path.file_name()?.to_string_lossy().into_owned(),
                info.len(),
                json!({"metadata":times}),
            )
        };
        let mut meta = json!({"id":id,"fileName":name,"size":size,"fileType":mime(&name)});
        meta.as_object_mut()?.extend(extra.as_object()?.clone());
        Some(Self {
            index,
            id,
            size,
            source,
            name,
            meta,
        })
    }
}
impl Engine {
    pub fn send_files(self: &Arc<Self>, id: &str, peer: &str, files: &[String]) -> JoinHandle<()> {
        self.start_send(id, peer, files, false)
    }
    pub fn send_urls(self: &Arc<Self>, id: &str, peer: &str, urls: &[String]) -> JoinHandle<()> {
        self.start_send(id, peer, urls, true)
    }
    fn start_send(
        self: &Arc<Self>,
        id: &str,
        peer: &str,
        paths: &[String],
        links: bool,
    ) -> JoinHandle<()> {
        // Older engines cannot resolve this selector and fail closed.
        let pinned = peer.starts_with("pinned:ls:");
        let peer = if pinned { &peer[7..] } else { peer };
        let key = peer
            .strip_prefix(PEER_PREFIX)
            .unwrap_or(peer)
            .to_ascii_lowercase();
        let cancel = self.stop.child();
        let mut sends = self.sends.lock().unwrap_or_else(|e| e.into_inner());
        if sends.contains_key(id) {
            return tokio::spawn(async {});
        }
        sends.insert(id.into(), cancel.clone());
        drop(sends);
        let endpoint = {
            let peers = self.peers.lock().unwrap_or_else(|e| e.into_inner());
            let found = peers.get(&key);
            // A stale selector may survive a worker restart. Repair a missed
            // removal before register() can announce a new peer with this ID.
            // A known HTTP peer rejected by a TLS pin is not offline.
            if found.is_none() && peer.starts_with(PEER_PREFIX) && !key.is_empty() && key.len() <= 256 {
                self.emit(json!({"event":"peer_gone","id":peer}));
            }
            found.filter(|p| !pinned || p.endpoint.https).map(|p| p.endpoint.clone())
        };
        let this = self.clone();
        let id = id.to_owned();
        let paths = paths.to_owned();
        tokio::spawn(async move {
            let result = match endpoint {
                Some(endpoint) => this.transfer(&id, endpoint, paths, links, pinned, &cancel).await,
                None => Err(Error::Protocol("peer_gone".into())),
            };
            let mut event = result.unwrap_or_else(|e| {
                let reason = match e {
                    Error::Transport(_) => UNREACHABLE.into(),
                    _ => e.to_string(),
                };
                json!({"state":"failed","reason":reason})
            });
            event["id"] = json!(id);
            event["event"] = json!("send");
            this.sends.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            this.emit(event);
        })
    }
    async fn transfer(
        &self,
        id: &str,
        mut receiver: Endpoint,
        paths: Vec<String>,
        links: bool,
        pinned: bool,
        cancel: &TransferCancellation,
    ) -> Result<Value> {
        let requested = paths.len();
        let preserve = self.config.lock().unwrap_or_else(|e| e.into_inner()).preserve_timestamps;
        let mut items = vec![];
        let mut files = json!({});
        for (i, path) in paths.into_iter().enumerate() {
            let item = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(Error::Cancelled),
                item = Item::build(i, path, links, preserve) => item,
            };
            if let Some(mut item) = item {
                files[&item.id] = item.meta.take();
                items.push(item)
            }
        }
        if items.is_empty() {
            return Err(Error::Protocol("nothing to send".into()));
        }
        let prepare = json!({"info":self.info(true),"files":files}).to_string();
        self.emit(json!({"event":"send","id":id,"state":"asking"}));
        let ask = async {
            let first = receiver
                .post(&self.identity, "prepare-upload", prepare.as_bytes())
                .await;
            if !pinned && matches!(first, Err(Error::Transport(_))) && !cancel.is_cancelled() {
                receiver.https = !receiver.https;
                return receiver
                    .post(&self.identity, "prepare-upload", prepare.as_bytes())
                    .await;
            }
            first
        };
        let (code, answer) = tokio::select! {
            biased;
            result = timeout(Duration::from_secs(180), ask) => {
                result.map_err(|_| Error::Protocol("timed out".into()))??
            },
            _ = cancel.cancelled() => return Err(Error::Cancelled),
        };
        let sent = |indices: Vec<usize>, bytes: u64| json!({"state":"sent","sentItems":indices,"allFilesSent":indices.len()==requested,"done":bytes,"total":bytes});
        match code {
            204 => {
                return Ok(sent(
                    if links || items.iter().all(|x| x.size == 0) {
                        items.iter().map(|x| x.index).collect()
                    } else {
                        vec![]
                    },
                    0,
                ))
            }
            401 => {
                return Err(Error::Protocol(
                    "The receiver asks for a PIN, which is not supported yet".into(),
                ))
            }
            409 => {
                return Err(Error::Protocol(
                    "The receiver is busy with another transfer; try again shortly".into(),
                ))
            }
            403 => return Ok(json!({"state":"declined"})),
            200 => {}
            _ => return Err(Error::Protocol(format!("HTTP {code}"))),
        }
        let session = escape(
            answer["sessionId"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| Error::Protocol("no sessionId".into()))?,
        );
        // From here onward only use this snapshot, including after a peer update.
        let uploads = async {
            let accepted: Vec<_> = items
                .iter()
                .filter_map(|x| answer["files"][&x.id].as_str().map(|t| (x, t)))
                .collect();
            let total = accepted
                .iter()
                .try_fold(0u64, |n, (item, _)| n.checked_add(item.size))
                .ok_or_else(|| Error::Protocol("total size overflow".into()))?;
            let mut tracker = ProgressTracker::new(total);
            let mut indices = vec![];
            let mut done = 0;
            let mut buf = vec![0; windrop_transfer::tuning::size("localsend","fileRead")];
            for (item, token) in accepted {
                let path = format!(
                    "upload?sessionId={session}&fileId={}&token={}",
                    item.id,
                    escape(token)
                );
                let mut source: Box<dyn tokio::io::AsyncRead + Unpin + Send> = if links {
                    Box::new(item.source.as_bytes())
                } else {
                    Box::new(tokio::fs::File::open(&item.source).await?)
                };
                let mut wire = receiver
                    .open(&self.identity, &path, item.size, "application/octet-stream")
                    .await?;
                let mut left = item.size;
                while left > 0 {
                    let limit = left.min(buf.len() as u64) as usize;
                    let n = source.read(&mut buf[..limit]).await?;
                    if n == 0 {
                        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
                    }
                    wire.write_all(&buf[..n]).await?;
                    left -= n as u64;
                    done += n as u64;
                    if let Some(p) = tracker.update(done) {
                        self.emit(json!({"event":"send","id":id,"state":"sending","done":p.done,"total":p.total}))
                    }
                }
                let (code, _) = http::response(&mut wire).await?;
                if !(200..300).contains(&code) {
                    let what = if links {
                        "link".into()
                    } else {
                        format!("of {}", item.name)
                    };
                    return Err(Error::Protocol(format!("upload {what}: HTTP {code}")));
                }
                indices.push(item.index);
            }
            Ok(sent(indices, done))
        };
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(Error::Cancelled),
            result = uploads => result,
        };
        if result.is_err() {
            let path = format!("cancel?sessionId={session}");
            let _ = timeout(
                Duration::from_secs(3),
                receiver.post(&self.identity, &path, &[]),
            )
            .await;
        }
        result
    }
}
