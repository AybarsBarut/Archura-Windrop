// SPDX-License-Identifier: GPL-2.0-only
//! Transfer notification policy. Keep activation IDs tied to the saved record,
//! never to a URL or file name supplied by the external protocol handler.
use super::*;
use windrop_core::media_and_folders::MediaTypes;
use windrop_media::preview::{self, LinkPreview};
use windrop_win_shell::{contract::ToastPayload, toast::show_toast};

pub(super) fn link(msg: &Value, paths: &[String], trusted: bool) -> String {
    if paths.len() > 1 {
        return String::new();
    }
    // A sender's URL hint must not override the actual shared text.
    if let Some(path) = paths.first().map(Path::new).filter(|p| {
        p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
    }) {
        return if trusted && !path.is_symlink() {
            TransferHistory::try_read_url_file(path)
        } else {
            String::new()
        };
    }
    if let Some(url) = msg["urls"]
        .as_array()
        .filter(|urls| urls.len() == 1)
        .and_then(|urls| urls[0].as_str())
        .filter(|u| TransferHistory::is_web_url(u))
    {
        return url.to_owned();
    }
    // AirDrop stores .url and reports only names, not urls, in "stored".
    if let Some(path) = paths.first().map(Path::new).filter(|p| {
        trusted
            && !p.is_symlink()
            && p.metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 256 * 1024)
    }) {
        return TransferHistory::try_read_url_file(path);
    }
    String::new()
}

pub(super) fn copy_text(paths: &[String], url: &str, trusted: bool) -> Option<String> {
    if !url.is_empty() {
        return Some(url.to_owned());
    }
    if !trusted {
        return None;
    }
    windrop_core::media_and_folders::ReceivedText::try_read_batch(paths)
}

pub(super) fn icon(protocol: &str, msg: &Value) -> Option<PathBuf> {
    if protocol != "airdrop" {
        return None;
    }
    let path = PathBuf::from(msg["icon"].as_str()?);
    if path.parent()? != std::env::temp_dir().join("windrop-previews")
        || !path.file_name()?.to_str()?.starts_with("ask-")
        || path.is_symlink()
        || path.metadata().ok()?.len() > preview::MAX_PREVIEW_BYTES as u64
    {
        return None;
    }
    if MediaTypes::is_toast_previewable(&path) || path.extension()? == "jp2" {
        return windrop_media::jp2::prepare_toast_preview(&path);
    }
    None
}

fn media_path(item: &TransferRecord) -> Option<PathBuf> {
    let valid = |p: &&Path| !p.is_symlink() && p.is_file();
    let mut paths = item.paths.iter().map(Path::new).filter(valid);
    paths
        .clone()
        .find(|p| MediaTypes::is_image(p))
        .or_else(|| paths.find(|p| MediaTypes::is_video(p)))
        .map(Path::to_owned)
}

fn payload(
    item: &TransferRecord,
    token: String,
    folder: PathBuf,
    preview: LinkPreview,
) -> ToastPayload {
    let link = item.is_link();
    let title = L::f(
        if link {
            "done.receivedLink"
        } else {
            "done.received"
        },
        &[&item.peer],
    );
    let count = item.paths.len();
    if !link && count == 0 {
        return ToastPayload::Done {
            id: token,
            title,
            body: L::f("done.savedTo", &[&folder.display()]),
            folder: Some(folder),
        };
    }
    let subtitle = preview
        .title
        .as_ref()
        .map(|_| TransferHistory::short_url_label(&item.url));
    let body = if link {
        preview.title.unwrap_or_else(|| item.url.clone())
    } else if count > 1 {
        L::f("send.summary", &[&item.name, &count, &(count - 1)])
    } else if item.bytes > 0 {
        format!(
            "{} · {}",
            item.name,
            TransferRecord::format_bytes(item.bytes)
        )
    } else {
        item.name.clone()
    };
    ToastPayload::Received {
        id: token,
        title,
        body,
        folder,
        record_id: Some(item.id.clone()),
        hero_image_path: preview.thumb_path,
        is_link: link,
        // GPUI persists all batch paths together in one history record.
        batch_id: None,
        subtitle,
        open_link_label: L::t("toast.openLink"),
        copy_link_label: L::t("toast.copyLink"),
        copy_label: L::t("toast.copy"),
        open_folder_label: L::t("main.openFolder"),
    }
}

pub(super) fn received(
    item: TransferRecord,
    token: String,
    folder: PathBuf,
    icon: Option<PathBuf>,
    trusted: bool,
) {
    tokio::spawn(async move {
        let mut result = LinkPreview {
            title: None,
            thumb_path: icon,
        };
        if trusted && item.is_link() {
            if let Ok(found) = tokio::time::timeout(
                preview::PREVIEW_TIMEOUT,
                preview::try_fetch_link_preview(&item.url, result.thumb_path.as_deref()),
            )
            .await
            {
                result = found;
            }
        } else if trusted {
            if let Some(path) = media_path(&item) {
                if MediaTypes::is_toast_previewable(&path) {
                    result.thumb_path = Some(path);
                } else if result.thumb_path.is_none() || MediaTypes::is_video(&path) {
                    #[cfg(windows)]
                    if let Ok(Ok(thumb)) = tokio::time::timeout(
                        std::time::Duration::from_secs(2),
                        tokio::task::spawn_blocking(move || {
                            preview::shell_thumbnail(&path, MediaTypes::is_video(&path))
                        }),
                    )
                    .await
                    {
                        result.thumb_path = thumb.or(result.thumb_path);
                    }
                }
            }
        }
        let _ = show_toast(&payload(&item, token, folder, result));
    });
}

pub(super) fn done(id: &str, title: String, body: String, folder: Option<PathBuf>) {
    let _ = show_toast(&ToastPayload::Done {
        id: id.to_owned(),
        title,
        body,
        folder,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use windrop_win_shell::toast::build_toast_xml;

    #[test]
    fn mixed_text_wins_over_url_hint_only_for_trusted_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("share.TXT");
        let text = "  标题 https://example.org/\r\n第二行  ";
        std::fs::write(&path, text).unwrap();
        let paths = vec![path.to_string_lossy().into_owned()];
        let msg = json!({"urls":["https://example.org/"]});
        for trusted in [false, true] {
            let url = link(&msg, &paths, trusted);
            assert!(url.is_empty());
            assert_eq!(copy_text(&paths, &url, trusted).as_deref(), trusted.then_some(text));
        }
        std::fs::write(path, "https://example.org/another\r\n").unwrap();
        assert_eq!(link(&msg, &paths, true), "https://example.org/another");
        assert_eq!(link(&msg, &[], false), "https://example.org/");
    }

    #[test]
    fn stored_shortcut_becomes_an_actionable_link_without_urls_field() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("video.url");
        std::fs::write(
            &path,
            "[InternetShortcut]\r\nURL=https://b23.tv/example\r\n",
        )
        .unwrap();
        let paths = vec![path.to_string_lossy().into_owned()];
        let msg = json!({"names":["video.url"]});
        assert_eq!(link(&msg, &paths, false), "");
        let url = link(&msg, &paths, true);
        assert_eq!(url, "https://b23.tv/example");
        let row = TransferRecord {
            id: "row".into(),
            paths,
            url,
            ..Default::default()
        };
        let cover = dir.path().join("预览 #.jpg");
        std::fs::write(&cover, b"fixture").unwrap();
        let preview = LinkPreview {
            title: Some("A & B".into()),
            thumb_path: Some(cover),
        };
        let (xml, _, clear) =
            build_toast_xml(&payload(&row, "offer".into(), dir.path().into(), preview));
        assert_eq!(clear.as_deref(), Some("ask-offer"));
        for value in [
            "placement=\"hero\"",
            "%20%23.jpg",
            "A &amp; B",
            "b23.tv/example",
            "windrop:openurl?id=row",
            "windrop:copy?id=row",
        ] {
            assert!(xml.contains(value), "{xml}");
        }
        let (fallback, _, _) = build_toast_xml(&payload(
            &row,
            "offer".into(),
            dir.path().into(),
            LinkPreview::default(),
        ));
        assert!(fallback.contains("https://b23.tv/example") && fallback.contains("openurl?id=row"));
        std::fs::write(&path, "[InternetShortcut]\nURL=file:///C:/secret").unwrap();
        assert!(link(&msg, &row.paths, true).is_empty());
    }

    #[test]
    fn batch_uses_photo_and_file_actions_not_link_actions() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.JPG");
        let movie = dir.path().join("movie.MOV");
        std::fs::write(&photo, b"fixture").unwrap();
        std::fs::write(&movie, b"fixture").unwrap();
        let mut row = TransferRecord {
            id: "row".into(),
            name: "movie.MOV".into(),
            paths: vec![movie.display().to_string(), photo.display().to_string()],
            ..Default::default()
        };
        assert_eq!(media_path(&row), Some(photo));
        let preview = LinkPreview {
            title: None,
            thumb_path: media_path(&row),
        };
        let (xml, _, _) =
            build_toast_xml(&payload(&row, "offer".into(), dir.path().into(), preview));
        assert!(
            xml.contains("placement=\"hero\"")
                && xml.contains("copy?id=row")
                && xml.contains("folder?path=")
        );
        assert!(!xml.contains("openurl"));
        row.paths.pop();
        assert_eq!(media_path(&row), Some(movie));
        row.paths.clear();
        assert!(matches!(
            payload(
                &row,
                "offer".into(),
                dir.path().into(),
                LinkPreview::default()
            ),
            ToastPayload::Done { .. }
        ));
    }
}

#[cfg(test)]
#[test]
fn asked_through_stored_persists_url_and_expires_pending_tokens() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let folder = root.join("inbox");
    std::fs::create_dir(&folder).unwrap();
    let core = CoreRuntime::new(
        windrop_core::persistence::AppPaths::new(root, root),
        vec![],
    );
    core.update_settings(
        &json!({"SaveFolder":folder,"AutoAcceptMode":"off","AutoCopyReceivedText":false}),
    )
    .unwrap();
    let mut tr = Transfers::default();
    tr.set_foreground(true);
    let event = |data| json!({"protocol":"airdrop","data":data});
    let ask = event(json!({"event":"asked","id":"rx","sender":"Phone","waits":true,"links":1}));
    assert!(tr.event(&core, &ask).unwrap());
    let token = tr.incoming["rx"].token.clone();
    assert_eq!(tr.pending_token(&token).as_deref(), Some("rx"));
    assert!(tr.pending_token("rx").is_none());
    tr.event(
        &core,
        &event(json!({"event":"answered","id":"rx","how":"expired"})),
    )
    .unwrap();
    assert!(tr.finished() && !tr.radio_activity().0 && tr.pending_token(&token).is_none());
    tr.event(
        &core,
        &event(json!({"event":"asked","id":"rx","sender":"Phone","waits":false,"links":1})),
    )
    .unwrap();
    assert!(tr.radio_activity().0);
    std::fs::write(
        folder.join("example.url"),
        "[InternetShortcut]\r\nURL=https://example.com/ok\r\n",
    )
    .unwrap();
    tr.event(
        &core,
        &event(json!({"event":"stored","id":"rx","folder":folder,"names":["example.url"]})),
    )
    .unwrap();
    assert!(tr.finished() && !tr.radio_activity().0);
    assert_eq!(core.history()[0].url, "https://example.com/ok");
}

#[cfg(test)]
#[test]
fn received_shortcut_sort_preserves_link_and_history_path() {
    assert_received_shortcut_sort_preserves_link_and_history_path(
        "url",
        "[InternetShortcut]\r\nURL=https://example.com/received\r\n",
        "[InternetShortcut]\r\nURL=https://example.org/old\r\n",
    );
}

#[cfg(test)]
#[test]
fn received_shortcut_sort_preserves_link_and_history_path_webloc() {
    assert_received_shortcut_sort_preserves_link_and_history_path(
        "webloc",
        "<plist><dict><key>URL</key><string>https://example.com/received</string></dict></plist>",
        "<plist><dict><key>URL</key><string>https://example.org/old</string></dict></plist>",
    );
}

#[cfg(test)]
fn assert_received_shortcut_sort_preserves_link_and_history_path(
    ext: &str,
    shortcut: &str,
    existing_shortcut: &str,
) {
    for sort in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let folder = root.join("inbox");
        std::fs::create_dir_all(folder.join("Others")).unwrap();
        let core = CoreRuntime::new(
            windrop_core::persistence::AppPaths::new(root, root),
            vec![],
        );
        core.update_settings(&json!({
            "SaveFolder": folder,
            "AutoAcceptMode": "off",
            "AutoCopyReceivedText": false,
            "SortReceivedFiles": sort,
            "SortFolderLanguage": "en"
        }))
        .unwrap();
        let mut tr = Transfers::default();
        tr.set_foreground(true);
        let event = |data| json!({"protocol":"airdrop","data":data});
        let name = format!("example.{ext}");
        let url = "https://example.com/received";
        let original = folder.join(&name);
        let existing = folder.join("Others").join(&name);
        std::fs::write(&existing, existing_shortcut).unwrap();
        std::fs::write(&original, shortcut).unwrap();
        tr.event(
            &core,
            &event(json!({"event":"asked","id":"rx","sender":"Phone","waits":false,"links":1})),
        )
        .unwrap();
        tr.event(
            &core,
            &event(json!({"event":"stored","id":"rx","folder":folder,"names":[name]})),
        )
        .unwrap();
        let expected = if sort {
            assert!(!original.exists());
            folder.join("Others").join(format!("example (1).{ext}"))
        } else {
            original
        };
        assert_eq!(std::fs::read_to_string(&expected).unwrap(), shortcut);
        assert_eq!(
            TransferHistory::try_read_url_file(&existing),
            "https://example.org/old"
        );
        let history = core.history();
        assert_eq!(history.len(), 1);
        let item = &history[0];
        assert_eq!(item.url, url);
        assert!(item.is_link());
        assert_eq!(item.paths, vec![expected.to_string_lossy().into_owned()]);
        assert_eq!(copy_text(&item.paths, &item.url, true).as_deref(), Some(url));
        let (xml, _, _) = windrop_win_shell::toast::build_toast_xml(&payload(
            item, "offer".into(), folder, LinkPreview::default(),
        ));
        assert!(xml.contains("windrop:openurl"));
        assert!(xml.contains("windrop:copy"));
    }
}
