// SPDX-License-Identifier: GPL-2.0-only
//! The sharing conversation on an encrypted session: pairing, the offer, the
//! answer and the payloads, in both directions.
use crate::{
    nearby::{self, PayloadHeader, PayloadTransfer},
    proto::sharing::{self, *},
    session::{bad, chunk, pairing_frames, payload_id, Session, MAX_CONTROL},
};
use windrop_transfer::{atomic::AtomicTempFile, disk, names};
use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{io::AsyncReadExt, sync::oneshot, time::timeout};

pub const MAX_FILES: usize = 64;
const MAX_TOTAL: u64 = 128 << 30;
const MAX_TEXT: u64 = 64 << 10;
const DECISION_WAIT: Duration = Duration::from_secs(45);

/// What the phone wants to send, as shown to the user.
pub struct Offer {
    pub names: Vec<String>,
    pub total: u64,
}

struct FileIn {
    name: String,
    size: u64,
    /// Taken once all bytes are in.
    open: Option<AtomicTempFile>,
    done: Option<AtomicTempFile>,
}
struct TextIn {
    name: &'static str,
    size: u64,
    body: Option<Vec<u8>>,
}

/// Runs the receiving side. `asked` shows the offer, `progress` gets the bytes
/// received so far. None: declined, or the phone cancelled.
pub async fn receive(
    session: &mut Session,
    folder: &Path,
    mut decision: oneshot::Receiver<bool>,
    mut asked: impl FnMut(&Offer),
    mut progress: impl FnMut(u64),
) -> io::Result<Option<Vec<PathBuf>>> {
    let [pairing, unable] = pairing_frames();
    session.send_sharing(pairing).await?;
    let mut unable = Some(unable);
    let mut files: HashMap<i64, FileIn> = HashMap::new();
    let mut texts: HashMap<i64, TextIn> = HashMap::new();
    let mut order = Vec::new();
    let mut messages: HashMap<i64, Vec<u8>> = HashMap::new();
    let mut introduced = false;
    let mut received = 0;
    loop {
        let payload = session.next().await?;
        if stopped(&payload) {
            return Ok(None);
        }
        let (Some(nearby::DATA), Some(header), Some(part)) =
            (payload.packet_type, payload.header, payload.chunk)
        else {
            continue;
        };
        let id = header.id.unwrap_or_default();
        let last = part.flags.unwrap_or(0) & nearby::LAST_CHUNK != 0;
        let offset = part.offset.unwrap_or_default();
        let body = part.body.unwrap_or_default();
        match header.kind {
            Some(nearby::BYTES) => {
                if files.contains_key(&id) {
                    return Err(bad("wrong payload type for a file"));
                }
                let held: usize = messages.values().map(Vec::len).sum();
                if held + body.len() > MAX_CONTROL
                    || messages.len() >= 8 && !messages.contains_key(&id)
                {
                    return Err(bad("control message budget exceeded"));
                }
                let message = messages.entry(id).or_default();
                if let Some(text) = texts.get(&id) {
                    let end = message.len() + body.len();
                    if text.body.is_some()
                        || offset != message.len() as i64
                        || end as u64 > text.size
                        || header.total_size.is_some_and(|n| n != text.size as i64)
                        || last && end as u64 != text.size
                    {
                        return Err(bad("unexpected text range"));
                    }
                }
                message.extend_from_slice(&body);
                if !last {
                    continue;
                }
                let message = messages.remove(&id).unwrap_or_default();
                if let Some(text) = texts.get_mut(&id) {
                    std::str::from_utf8(&message).map_err(|_| bad("the text is not UTF-8"))?;
                    received += message.len() as u64;
                    let size = message.len() as u64;
                    text.body = Some(message);
                    session
                        .send_control(id, nearby::PAYLOAD_RECEIVED_ACK, size)
                        .await?;
                    progress(received);
                } else {
                    let frame =
                        sharing::parse(&message).ok_or_else(|| bad("not a sharing frame"))?;
                    match frame.kind {
                        Some(PAIRED_KEY_ENCRYPTION) => {
                            if let Some(unable) = unable.take() {
                                session.send_sharing(unable).await?;
                            }
                        }
                        Some(CANCEL) => return Ok(None),
                        Some(INTRODUCTION) => {
                            if std::mem::replace(&mut introduced, true) {
                                return Err(bad("a second introduction is not allowed"));
                            }
                            let intro = frame.introduction.unwrap_or_default();
                            let clash = |id: i64| messages.contains_key(&id);
                            let accepted = match plan(intro, folder, clash) {
                                Some((offer, new_files, new_texts, ids)) => {
                                    asked(&offer);
                                    let yes = answer(session, &mut decision).await?;
                                    (files, texts, order) = (new_files, new_texts, ids);
                                    yes
                                }
                                None => false,
                            };
                            if accepted {
                                for file in files.values_mut() {
                                    let size = file.size;
                                    file.open = Some(AtomicTempFile::new(folder, size, false)?);
                                }
                            }
                            session.send_sharing(respond(accepted)).await?;
                            if !accepted {
                                return Ok(None);
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
            }
            Some(nearby::FILE) => {
                let file = files
                    .get_mut(&id)
                    .ok_or_else(|| bad("unknown file payload"))?;
                let have = match (&file.open, &file.done) {
                    (Some(open), _) => open.bytes_written(),
                    _ => file.size,
                };
                if header.total_size.is_some_and(|n| n != file.size as i64)
                    || offset != have as i64
                    || body.len() as u64 > file.size - have
                    || last && have + body.len() as u64 != file.size
                {
                    return Err(bad("unexpected file range"));
                }
                // The empty last chunk of a file that is already complete.
                let Some(open) = &mut file.open else { continue };
                open.write_all(&body)?;
                received += body.len() as u64;
                if open.bytes_written() == file.size {
                    file.done = file.open.take();
                    let size = file.size;
                    session
                        .send_control(id, nearby::PAYLOAD_RECEIVED_ACK, size)
                        .await?;
                }
                progress(received);
            }
            _ => continue,
        }
        let complete = introduced
            && files.values().all(|f| f.done.is_some())
            && texts.values().all(|t| t.body.is_some());
        if complete {
            let mut stored = Vec::new();
            for id in order {
                if let Some(file) = files.remove(&id) {
                    let data = file.done.ok_or_else(|| bad("the file is not complete"))?;
                    stored.push(data.commit(&file.name)?);
                } else if let Some(text) = texts.remove(&id) {
                    let body = text.body.unwrap_or_default();
                    let mut out = AtomicTempFile::new(folder, text.size, false)?;
                    out.write_all(&body)?;
                    stored.push(out.commit(text.name)?);
                }
            }
            return Ok(Some(stored));
        }
    }
}

type Plan = (Offer, HashMap<i64, FileIn>, HashMap<i64, TextIn>, Vec<i64>);

/// None when the offer is malformed, too big or does not fit on the disk.
fn plan(intro: Introduction, folder: &Path, clash: impl Fn(i64) -> bool) -> Option<Plan> {
    let count = intro.files.len() + intro.texts.len();
    if count == 0 || count > MAX_FILES {
        return None;
    }
    let (mut files, mut texts) = (HashMap::new(), HashMap::new());
    let (mut order, mut shown, mut used) = (Vec::new(), Vec::new(), HashSet::new());
    let (mut total, mut text_total) = (0u64, 0u64);
    for meta in intro.files {
        let size = u64::try_from(meta.size.unwrap_or(0)).ok()?;
        total = total.checked_add(size)?;
        let raw = String::from_utf8_lossy(meta.name.as_deref().unwrap_or_default()).into_owned();
        let base = names::sanitize_incoming_name(&raw);
        let name = (0..)
            .map(|n| names::numbered(&base, n))
            .find(|n| used.insert(names::casefold(n)))?;
        shown.push(name.clone());
        let id = meta.payload_id?;
        order.push(id);
        let file = FileIn {
            name,
            size,
            open: None,
            done: None,
        };
        files.insert(id, file);
    }
    for meta in intro.texts {
        let size = u64::try_from(meta.size.unwrap_or(0)).ok()?;
        text_total += size;
        // Stored as text even for a link, so nothing opens or previews it unasked.
        let name = match meta.kind {
            Some(TEXT) => "Quick Share text.txt",
            Some(URL) => "Quick Share link.txt",
            _ => return None,
        };
        if size > MAX_TEXT {
            return None;
        }
        shown.push(name.into());
        let id = meta.payload_id?;
        order.push(id);
        let text = TextIn {
            name,
            size,
            body: None,
        };
        texts.insert(id, text);
    }
    total = total.checked_add(text_total)?;
    let unique: HashSet<_> = order.iter().collect();
    if unique.len() != count
        || text_total > MAX_CONTROL as u64
        || total > MAX_TOTAL
        || order.iter().any(|id| clash(*id))
        || disk::free_bytes(folder).is_ok_and(|free| total > free)
    {
        return None;
    }
    let offer = Offer {
        names: shown,
        total,
    };
    Some((offer, files, texts, order))
}

async fn answer(session: &mut Session, decision: &mut oneshot::Receiver<bool>) -> io::Result<bool> {
    let deadline = Instant::now() + DECISION_WAIT;
    while Instant::now() < deadline {
        match timeout(Duration::from_millis(200), &mut *decision).await {
            Ok(answer) => return Ok(answer.unwrap_or(false)),
            Err(_) => session.tend().await?,
        }
    }
    Ok(false)
}

fn respond(accept: bool) -> V1Frame {
    V1Frame {
        kind: Some(RESPONSE),
        connection_response: Some(ConnectionResponse {
            status: Some(if accept { ACCEPT } else { REJECT }),
        }),
        ..Default::default()
    }
}

/// The other side gave up, or could not store a payload.
fn stopped(payload: &PayloadTransfer) -> bool {
    payload.packet_type == Some(nearby::CONTROL)
        && matches!(
            payload.control.as_ref().and_then(|c| c.event),
            Some(nearby::PAYLOAD_CANCELED | nearby::PAYLOAD_ERROR)
        )
}

fn acknowledged(payload: &PayloadTransfer, id: i64) -> bool {
    payload.packet_type == Some(nearby::CONTROL)
        && payload.header.as_ref().and_then(|h| h.id) == Some(id)
        && payload.control.as_ref().and_then(|c| c.event) == Some(nearby::PAYLOAD_RECEIVED_ACK)
}

#[derive(Clone)]
pub enum Payload {
    Files(Vec<PathBuf>),
    Urls(Vec<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    Delivered,
    Declined,
    Cancelled,
}

struct FileOut {
    path: PathBuf,
    name: String,
    id: i64,
    size: u64,
}

/// Runs the sending side; `progress` gets bytes sent and the total.
pub async fn send(
    session: &mut Session,
    payload: &Payload,
    progress: impl FnMut(u64, u64),
) -> io::Result<Sent> {
    let [pairing, unable] = pairing_frames();
    for frame in [pairing, unable] {
        session.send_sharing(frame).await?;
        session.sharing().await?;
    }
    match payload {
        Payload::Files(paths) => send_files(session, paths, progress).await,
        Payload::Urls(urls) => send_urls(session, urls, progress).await,
    }
}

async fn offer(session: &mut Session, introduction: Introduction) -> io::Result<bool> {
    session
        .send_sharing(V1Frame {
            kind: Some(INTRODUCTION),
            introduction: Some(introduction),
            ..Default::default()
        })
        .await?;
    let reply = session.sharing().await?;
    if reply.kind != Some(RESPONSE) {
        return Err(bad("expected an answer to the offer"));
    }
    Ok(reply.connection_response.and_then(|r| r.status) == Some(ACCEPT))
}

async fn send_files(
    session: &mut Session,
    paths: &[PathBuf],
    mut progress: impl FnMut(u64, u64),
) -> io::Result<Sent> {
    let mut files = Vec::new();
    for path in paths {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        files.push(FileOut {
            path: path.clone(),
            name: name.into_owned(),
            id: payload_id(),
            size: tokio::fs::metadata(path).await?.len(),
        });
    }
    let metadata = files.iter().enumerate().map(|(i, f)| {
        let (kind, mime) = file_type(&f.path);
        FileMetadata {
            name: Some(f.name.clone().into_bytes()),
            kind: Some(kind),
            payload_id: Some(f.id),
            size: Some(f.size as i64),
            mime_type: Some(mime.into()),
            id: Some(i as i64),
        }
    });
    let introduction = Introduction {
        files: metadata.collect(),
        texts: Vec::new(),
        start_transfer: Some(true),
    };
    if !offer(session, introduction).await? {
        return Ok(Sent::Declined);
    }
    let total = files.iter().map(|f| f.size).sum();
    let last_id = files.last().map_or(0, |f| f.id);
    let mut sent = 0;
    for file in &files {
        let mut source = tokio::fs::File::open(&file.path).await?;
        let header = PayloadHeader {
            id: Some(file.id),
            kind: Some(nearby::FILE),
            total_size: Some(file.size as i64),
            is_sensitive: None,
            file_name: Some(file.name.clone().into_bytes()),
        };
        let mut offset = 0;
        loop {
            // A refusal or a closed connection here is the phone's cancel button.
            loop {
                match session.poll().await {
                    Ok(Some(seen)) if stopped(&seen) => return Ok(Sent::Cancelled),
                    Ok(Some(seen)) if offset == file.size && file.id == last_id => {
                        if acknowledged(&seen, last_id) {
                            return Ok(Sent::Delivered);
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => return Ok(Sent::Cancelled),
                }
            }
            let want = (file.size - offset).min(session.chunk_size() as u64) as usize;
            let mut body = vec![0; want];
            source.read_exact(&mut body).await.map_err(|e| {
                io::Error::new(e.kind(), format!("{} changed while being sent", file.name))
            })?;
            let flags = if want == 0 { nearby::LAST_CHUNK } else { 0 };
            let frame = chunk(header.clone(), flags, offset, body);
            if session.send(frame).await.is_err() {
                return Ok(Sent::Cancelled);
            }
            if want == 0 {
                break;
            }
            offset += want as u64;
            sent += want as u64;
            progress(sent, total);
        }
    }
    Ok(delivered(session, last_id).await)
}

async fn send_urls(
    session: &mut Session,
    urls: &[String],
    mut progress: impl FnMut(u64, u64),
) -> io::Result<Sent> {
    let ids: Vec<_> = urls.iter().map(|_| payload_id()).collect();
    let metadata = urls.iter().zip(&ids).enumerate().map(|(i, (url, id))| {
        let title: String = url.chars().take(120).collect();
        TextMetadata {
            title: Some(title.into_bytes()),
            kind: Some(URL),
            payload_id: Some(*id),
            size: Some(url.len() as i64),
            id: Some(i as i64 + 1),
        }
    });
    let introduction = Introduction {
        files: Vec::new(),
        texts: metadata.collect(),
        start_transfer: Some(true),
    };
    if !offer(session, introduction).await? {
        return Ok(Sent::Declined);
    }
    let total = urls.iter().map(|u| u.len() as u64).sum();
    let mut sent = 0;
    for (url, id) in urls.iter().zip(&ids) {
        if session.send_bytes(*id, url.as_bytes()).await.is_err() {
            return Ok(Sent::Cancelled);
        }
        sent += url.len() as u64;
        progress(sent, total);
    }
    Ok(delivered(session, ids.last().copied().unwrap_or(0)).await)
}

/// Phones may acknowledge the last payload or just close: they advertise no
/// need to, so a closed connection after the last chunk is a success.
async fn delivered(session: &mut Session, last_id: i64) -> Sent {
    while let Ok(payload) = session.next().await {
        if stopped(&payload) {
            return Sent::Cancelled;
        }
        if acknowledged(&payload, last_id) {
            break;
        }
    }
    Sent::Delivered
}

/// `FileMetadata.Type` and the MIME type, which Android uses to pick an app.
fn file_type(path: &Path) -> (i32, &'static str) {
    const IMAGE: i32 = 1;
    const VIDEO: i32 = 2;
    const APK: i32 = 3;
    const AUDIO: i32 = 4;
    const DOCUMENT: i32 = 5;
    let ext = path.extension().unwrap_or_default().to_string_lossy();
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => (IMAGE, "image/jpeg"),
        "png" => (IMAGE, "image/png"),
        "gif" => (IMAGE, "image/gif"),
        "webp" => (IMAGE, "image/webp"),
        "heic" => (IMAGE, "image/heic"),
        "bmp" => (IMAGE, "image/bmp"),
        "mp4" => (VIDEO, "video/mp4"),
        "mov" => (VIDEO, "video/quicktime"),
        "mkv" => (VIDEO, "video/x-matroska"),
        "webm" => (VIDEO, "video/webm"),
        "mp3" => (AUDIO, "audio/mpeg"),
        "m4a" => (AUDIO, "audio/mp4"),
        "wav" => (AUDIO, "audio/x-wav"),
        "flac" => (AUDIO, "audio/flac"),
        "ogg" => (AUDIO, "audio/ogg"),
        "apk" => (APK, "application/vnd.android.package-archive"),
        "pdf" => (DOCUMENT, "application/pdf"),
        "txt" => (DOCUMENT, "text/plain"),
        "doc" => (DOCUMENT, "application/msword"),
        "docx" => (
            DOCUMENT,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ),
        "xlsx" => (
            DOCUMENT,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        "pptx" => (
            DOCUMENT,
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        ),
        "zip" => (0, "application/zip"),
        _ => (0, "application/octet-stream"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: i64, id: i64) -> FileMetadata {
        FileMetadata {
            name: Some(name.as_bytes().to_vec()),
            size: Some(size),
            payload_id: Some(id),
            ..Default::default()
        }
    }

    #[test]
    fn offers_are_checked_before_anyone_is_asked() {
        let dir = tempfile::tempdir().unwrap();
        let check = |files: Vec<FileMetadata>, texts: Vec<TextMetadata>| {
            let intro = Introduction {
                files,
                texts,
                start_transfer: None,
            };
            plan(intro, dir.path(), |id| id == 99).map(|p| p.0.names)
        };
        let names = check(vec![file("..\\a.txt", 1, 1), file("A.TXT", 0, 2)], vec![]).unwrap();
        assert_eq!(names, ["a.txt", "A-1.TXT"]);
        assert!(check(vec![], vec![]).is_none());
        assert!(check(vec![file("a", -1, 1)], vec![]).is_none());
        assert!(check(vec![file("a", i64::MAX, 1)], vec![]).is_none());
        assert!(check(vec![file("a", 1, 1), file("b", 1, 1)], vec![]).is_none());
        assert!(check(vec![file("a", 1, 99)], vec![]).is_none());
        assert!(check((0..65).map(|i| file("a", 0, i)).collect(), vec![]).is_none());
        let text = |kind, size| TextMetadata {
            kind: Some(kind),
            size: Some(size),
            payload_id: Some(7),
            ..Default::default()
        };
        assert_eq!(
            check(vec![], vec![text(URL, 5)]).unwrap(),
            ["Quick Share link.txt"]
        );
        assert!(check(vec![], vec![text(TEXT, 70_000)]).is_none());
        assert!(
            check(vec![], vec![text(9, 5)]).is_none(),
            "Wi-Fi credentials and the like"
        );
    }
}
