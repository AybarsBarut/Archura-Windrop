// SPDX-License-Identifier: GPL-2.0-only
//! PR #510 / #514 bounded 2 MiB streaming thumbnail fetch + YouTube oEmbed / Bilibili OpenGraph
//! preview extraction (`MediaHelper.cs`).

use windrop_transfer::names::is_sendable_url;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};

pub const MAX_PREVIEW_BYTES: usize = 2 * 1024 * 1024;
pub const PREVIEW_TIMEOUT: Duration = Duration::from_millis(3500);
const BILIBILI_HEAD_MAX_BYTES: usize = 98_304;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkPreview {
    pub title: Option<String>,
    pub thumb_path: Option<PathBuf>,
}

fn youtube_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{11}$").expect("valid youtube id regex"))
}

fn bvid_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"BV[0-9A-Za-z]{10}").expect("valid bvid regex"))
}

fn meta_tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<meta\b[^>]*>").expect("valid meta regex"))
}

fn meta_content_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\bcontent\s*=\s*["']([^"']+)["']"#).expect("valid meta content regex")
    })
}

fn html_title_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<title[^>]*>(.*?)</title>").expect("valid title regex"))
}

fn allowed_preview_target(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.host_str().is_some_and(|h| {
            ["b23.tv","bilibili.com","hdslb.com","youtube.com","ytimg.com"].iter()
                .any(|domain| h == *domain || h.strip_suffix(domain).is_some_and(|s| s.ends_with('.')))
        })
}

pub fn build_preview_client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && allowed_preview_target(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .timeout(PREVIEW_TIMEOUT)
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
}

/// Extracts an 11-char YouTube video ID from `youtu.be` or `youtube.com` URLs.
pub fn try_extract_youtube_id(url: &str) -> Option<String> {
    if !is_sendable_url(url) {
        return None;
    }
    let parsed = reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let candidate: Option<String> = match host.as_str() {
        "youtu.be" | "www.youtu.be" => parsed
            .path_segments()?
            .next()
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            let segs: Vec<&str> = parsed.path_segments()?.collect();
            if segs.first().is_some_and(|s| s.eq_ignore_ascii_case("watch")) {
                parsed
                    .query_pairs()
                    .find(|(k, _)| k == "v")
                    .map(|(_, v)| v.into_owned())
            } else if segs.len() >= 2
                && (segs[0].eq_ignore_ascii_case("shorts")
                    || segs[0].eq_ignore_ascii_case("embed")
                    || segs[0].eq_ignore_ascii_case("live"))
            {
                Some(segs[1].to_string())
            } else {
                None
            }
        }
        _ => None,
    };
    candidate.filter(|id| youtube_id_regex().is_match(id))
}

/// PR #510 / #514: Reads an `AsyncRead` stream up to `max_bytes`.
/// Rejects upfront if `content_length > max_bytes`, and aborts immediately when byte
/// `max_bytes + 1` arrives even when `Content-Length` is unknown.
pub async fn read_bounded_stream<R: AsyncRead + Unpin>(
    reader: &mut R,
    content_length: Option<u64>,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    if content_length.is_some_and(|len| len > max_bytes as u64) {
        return None;
    }
    let mut data = Vec::with_capacity(
        content_length
            .and_then(|l| usize::try_from(l).ok())
            .unwrap_or(0)
            .min(max_bytes),
    );
    let mut buf = [0u8; 16_384];
    loop {
        let remaining = max_bytes - data.len();
        let probe_len = buf.len().min(remaining + 1);
        let read = reader.read(&mut buf[..probe_len]).await.ok()?;
        if read > remaining {
            return None;
        }
        if read == 0 {
            return Some(data);
        }
        data.extend_from_slice(&buf[..read]);
    }
}

/// Reads a `reqwest::Response` bounded to `max_bytes`, checking `Content-Length` upfront
/// and aborting immediately if a chunk pushes total bytes past `max_bytes`.
pub async fn read_bounded_response(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    if !response.status().is_success() {
        return None;
    }
    if response
        .content_length()
        .is_some_and(|len| len > max_bytes as u64)
    {
        return None;
    }
    let mut data = Vec::with_capacity(
        response
            .content_length()
            .and_then(|l| usize::try_from(l).ok())
            .unwrap_or(0)
            .min(max_bytes),
    );
    while let Some(chunk) = response.chunk().await.ok()? {
        if data.len() + chunk.len() > max_bytes {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    Some(data)
}

/// Fetches `request` with a total `PREVIEW_TIMEOUT` (3500 ms) covering both headers and body,
/// rejecting payloads exceeding `MAX_PREVIEW_BYTES` (2 MiB).
pub async fn fetch_preview_bytes(
    client: &reqwest::Client,
    request: reqwest::Request,
) -> Option<Vec<u8>> {
    tokio::time::timeout(PREVIEW_TIMEOUT, async {
        let response = client.execute(request).await.ok()?;
        read_bounded_response(response, MAX_PREVIEW_BYTES).await
    })
    .await
    .ok()
    .flatten()
}

/// Fetches a 16:9 cover thumbnail and video title for YouTube and Bilibili URLs
/// within `3500 ms`, falling back silently to `existing_thumb` on offline/timeout.
pub async fn try_fetch_link_preview(url: &str, existing_thumb: Option<&Path>) -> LinkPreview {
    let fallback = LinkPreview {
        title: None,
        thumb_path: existing_thumb.map(Path::to_path_buf),
    };
    if !is_sendable_url(url) {
        return fallback;
    }
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return fallback;
    };
    let Ok(client) = build_preview_client() else {
        return fallback;
    };

    if let Some(yt_id) = try_extract_youtube_id(url) {
        let (title, thumb) = tokio::join!(
            fetch_youtube_title(&client, &yt_id),
            fetch_youtube_thumb_16x9(&client, &yt_id),
        );
        return LinkPreview {
            title,
            thumb_path: thumb.or(fallback.thumb_path),
        };
    }

    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    if matches!(
        host.as_str(),
        "b23.tv" | "www.b23.tv" | "bilibili.com" | "www.bilibili.com" | "m.bilibili.com"
    ) {
        let mut target = parsed;
        if target.set_scheme("https").is_ok() && allowed_preview_target(&target) {
            return fetch_bilibili_preview(&client, target.as_str(), existing_thumb).await;
        }
    }

    fallback
}

async fn fetch_youtube_title(client: &reqwest::Client, video_id: &str) -> Option<String> {
    let oembed = format!(
        "https://www.youtube.com/oembed?url=https://www.youtube.com/watch?v={video_id}&format=json"
    );
    let req = client.get(oembed).build().ok()?;
    let bytes = fetch_preview_bytes(client, req).await?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    val.get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

async fn fetch_youtube_thumb_16x9(client: &reqwest::Client, video_id: &str) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("windrop-previews");
    std::fs::create_dir_all(&dir).ok()?;
    let target = dir.join(format!("yt16x9-{video_id}.jpg"));
    if target
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 1000)
    {
        return Some(target);
    }
    for variant in ["maxresdefault.jpg", "mqdefault.jpg"] {
        let img_url = format!("https://i.ytimg.com/vi/{video_id}/{variant}");
        let Ok(req) = client.get(img_url).build() else {
            continue;
        };
        let Some(bytes) = fetch_preview_bytes(client, req).await else {
            continue;
        };
        if bytes.len() < 1000 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
            continue;
        }
        if write_atomic_preview(&target, &bytes).is_ok() {
            return Some(target);
        }
    }
    None
}

async fn fetch_bilibili_preview(
    client: &reqwest::Client,
    url: &str,
    existing_thumb: Option<&Path>,
) -> LinkPreview {
    let fallback = LinkPreview {
        title: None,
        thumb_path: existing_thumb.map(Path::to_path_buf),
    };
    let Ok(Ok(mut resp)) = tokio::time::timeout(
        PREVIEW_TIMEOUT,
        client
            .get(url)
            .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
            .send(),
    )
    .await
    else {
        return fallback;
    };
    if !resp.status().is_success() {
        return fallback;
    }
    let final_url = resp.url().clone();
    let final_host = final_url.host_str().unwrap_or("").to_ascii_lowercase();
    if !final_host.ends_with("bilibili.com") && !final_host.ends_with("b23.tv") {
        return fallback;
    }

    let mut head_bytes = Vec::with_capacity(BILIBILI_HEAD_MAX_BYTES);
    let _ = tokio::time::timeout(PREVIEW_TIMEOUT, async {
        while head_bytes.len() < BILIBILI_HEAD_MAX_BYTES {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    let take = (BILIBILI_HEAD_MAX_BYTES - head_bytes.len()).min(chunk.len());
                    head_bytes.extend_from_slice(&chunk[..take]);
                }
                _ => break,
            }
        }
    })
    .await;

    let html = String::from_utf8_lossy(&head_bytes);
    let title = parse_bilibili_title(&html);

    let mut thumb = fallback.thumb_path;
    if let Some(mut pic) = extract_meta_content(&html, "og:image") {
        if pic.starts_with("//") {
            pic = format!("https:{pic}");
        } else if pic.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("http://")) {
            pic = format!("https://{}", &pic[7..]);
        }
        if let Ok(pic_uri) = reqwest::Url::parse(&pic) {
            if allowed_preview_target(&pic_uri) && pic_uri
                .host_str()
                .is_some_and(|h| h.to_ascii_lowercase().ends_with(".hdslb.com"))
            {
                let key = bvid_regex()
                    .find(final_url.as_str())
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_else(|| hex::encode(Sha256::digest(pic.as_bytes()))[..12].to_string());
                if let Some(dl) =
                    download_preview_image(client, &pic, &format!("bili-{key}.jpg"), "https://www.bilibili.com/")
                        .await
                {
                    thumb = Some(dl);
                }
            }
        }
    }

    LinkPreview {
        title,
        thumb_path: thumb,
    }
}

pub fn parse_bilibili_title(html: &str) -> Option<String> {
    let mut title = extract_meta_content(html, "og:title").or_else(|| {
        html_title_regex()
            .captures(html)
            .and_then(|c| c.get(1))
            .map(|m| html_unescape(m.as_str()).trim().to_string())
    })?;

    for suffix in [
        "_哔哩哔哩_bilibili",
        "-哔哩哔哩",
        " - 哔哩哔哩",
        "_bilibili",
    ] {
        if title.len() >= suffix.len()
            && title[title.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        {
            title = title[..title.len() - suffix.len()].trim().to_string();
            break;
        }
    }
    if title.is_empty()
        || title.contains("视频去哪了呢")
        || title.starts_with("哔哩哔哩")
    {
        return None;
    }
    Some(title)
}

pub fn extract_meta_content(html: &str, property: &str) -> Option<String> {
    let dq = format!("\"{property}\"");
    let sq = format!("'{property}'");
    let dq_lower = dq.to_ascii_lowercase();
    let sq_lower = sq.to_ascii_lowercase();

    for m in meta_tag_regex().find_iter(html) {
        let tag = m.as_str();
        let tag_lower = tag.to_ascii_lowercase();
        if !tag_lower.contains(&dq_lower) && !tag_lower.contains(&sq_lower) {
            continue;
        }
        if let Some(cm) = meta_content_regex().captures(tag).and_then(|c| c.get(1)) {
            let val = html_unescape(cm.as_str()).trim().to_string();
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

async fn download_preview_image(
    client: &reqwest::Client,
    img_url: &str,
    file_name: &str,
    referer: &str,
) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("windrop-previews");
    std::fs::create_dir_all(&dir).ok()?;
    let target = dir.join(file_name);
    if target
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() > 1000)
    {
        return Some(target);
    }
    let req = client
        .get(img_url)
        .header(reqwest::header::REFERER, referer)
        .build()
        .ok()?;
    let bytes = fetch_preview_bytes(client, req).await?;
    if bytes.len() < 1000 {
        return None;
    }
    let is_jpg = bytes[0] == 0xFF && bytes[1] == 0xD8;
    let is_png = bytes[0] == 0x89 && bytes[1] == 0x50;
    if !is_jpg && !is_png {
        return None;
    }
    write_atomic_preview(&target, &bytes).ok()?;
    Some(target)
}

fn write_atomic_preview(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp_name = target.as_os_str().to_os_string();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    std::fs::write(&tmp, bytes)?;
    if std::fs::rename(&tmp, target).is_err() {
        let _ = std::fs::remove_file(target);
        std::fs::rename(&tmp, target)?;
    }
    Ok(())
}


/// Called on a blocking worker, never the UI or transfer event loop.
/// Ask Windows for actual artwork, not the associated application's icon.
#[cfg(windows)]
pub fn shell_thumbnail(path: &Path, video: bool) -> Option<PathBuf> {
    // A newly closed MP4 may briefly return only the associated app icon.
    thumbnail_once(path, video).or_else(|| {
        std::thread::sleep(Duration::from_millis(250));
        thumbnail_once(path, video)
    })
}

#[cfg(windows)]
fn thumbnail_once(path: &Path, video: bool) -> Option<PathBuf> {
    use windows::{
        core::HSTRING,
        Storage::{
            FileProperties::{ThumbnailMode, ThumbnailType},
            StorageFile, Streams::DataReader,
        },
    };
    let mode = if video { ThumbnailMode::VideosView } else { ThumbnailMode::PicturesView };
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str())).ok()?.get().ok()?;
    let thumb = file.GetThumbnailAsyncOverloadDefaultOptions(mode, 640).ok()?.get().ok()?;
    if thumb.Type().ok()? != ThumbnailType::Image {
        return None;
    }
    let size = thumb.Size().ok()?;
    if !(1..=MAX_PREVIEW_BYTES as u64).contains(&size) {
        return None;
    }
    let reader = DataReader::CreateDataReader(&thumb.GetInputStreamAt(0).ok()?).ok()?;
    if reader.LoadAsync(size as u32).ok()?.get().ok()? as u64 != size {
        return None;
    }
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let ext = match image::guess_format(&bytes).ok()? {
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::Png => "png",
        _ => return None,
    };
    let dir = std::env::temp_dir().join("windrop-previews");
    std::fs::create_dir_all(&dir).ok()?;
    // Not every protocol has an AirDrop FileIcon to trigger cache maintenance.
    // Bound our own generated stills without touching received media.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut recent = entries.flatten().filter_map(|entry| {
            let path = entry.path();
            if !path.file_name()?.to_str()?.starts_with("thumb-") { return None; }
            Some((entry.metadata().ok()?.modified().ok()?, path))
        }).collect::<Vec<_>>();
        recent.sort_unstable_by_key(|(time,_)| std::cmp::Reverse(*time));
        for (_,old) in recent.into_iter().skip(23) {
            let _ = std::fs::remove_file(old);
        }
    }
    let target = dir.join(format!("thumb-{}.{ext}", uuid::Uuid::new_v4()));
    write_atomic_preview(&target, &bytes).ok()?;
    Some(target)
}

#[cfg(test)]
#[test]
fn preview_redirects_stay_on_media_hosts() {
    for (url, ok) in [
        ("https://www.bilibili.com/video/", true),
        ("https://i.ytimg.com/", true),
        ("https://notbilibili.com/", false),
        ("https://b23.tv.example.org/", false),
        ("https://127.0.0.1/", false),
        ("https://www.bilibili.com:8443/", false),
    ] {
        assert_eq!(allowed_preview_target(&reqwest::Url::parse(url).unwrap()), ok);
    }
}

#[cfg(all(test,windows))]
#[test]
#[ignore = "requires local MP4 fixture and Windows thumbnail provider"]
fn video_thumbnail_smoke() {
    let video = PathBuf::from(std::env::var_os("WINDROP_TEST_VIDEO").unwrap());
    let cover = shell_thumbnail(&video, true).expect("video still");
    let (w,h) = image::image_dimensions(&cover).unwrap();
    assert!(w > 64 && w > h);
    println!("Windows video thumbnail: {w} x {h}");
    std::fs::remove_file(cover).unwrap();
}
