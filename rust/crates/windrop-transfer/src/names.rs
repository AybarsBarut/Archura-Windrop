// SPDX-License-Identifier: GPL-2.0-only
//! Turning sender-controlled text into one safe file-name component.
use regex::Regex;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

pub const MAX_NAME_UNITS: usize = 255;
pub const MAX_NAME_ATTEMPTS: u32 = 10_000;

fn unsafe_char() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // Separators, what Windows forbids (a colon selects an alternate data
    // stream), control characters, and bidi overrides: "gpj.<U+202E>exe"
    // shows as "exe.jpg".
    RE.get_or_init(|| {
        Regex::new(
            "[/\\\\\\x00<>:\"|?*]|[\u{202A}-\u{202E}\u{2066}-\u{2069}\u{200B}-\u{200F}\u{FEFF}]|[\\x01-\\x1f\\x7f-\\u{9f}]",
        )
        .unwrap()
    })
}

fn device_name() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // Windows resolves these to devices whatever extension follows.
    RE.get_or_init(|| Regex::new(r"(?i)^(con|prn|aux|nul|com[0-9¹²³]|lpt[0-9¹²³])$").unwrap())
}

/// Whether text holds a character no stored name may have.
pub fn has_unsafe_char(text: &str) -> bool {
    unsafe_char().is_match(text)
}

/// Python's `os.path.splitext` on a bare name: the extension starts at the
/// last dot unless every character before it is a dot.
pub fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if name[..i].chars().any(|c| c != '.') => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn finish_leaf(cleaned: &str) -> String {
    // Windows drops trailing dots and spaces itself, which would let two
    // different names land on one file.
    let cleaned = cleaned
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    let first = cleaned.split('.').next().unwrap_or("");
    if device_name().is_match(first) {
        format!("_{cleaned}")
    } else {
        cleaned.to_owned()
    }
}

fn clean_shortcut_prefix(label: &str) -> String {
    // A URL label is already a single component. Keep the host even when
    // the last URL segment contains a Windows path separator.
    let label: String = label.replace(['/', '\\'], "-").nfc().collect();
    if label.contains('\u{200d}') {
        let mut cleaned = String::with_capacity(label.len());
        for cluster in label.graphemes(true) {
            // Keep internal emoji joiners only within a single grapheme.
            if cluster.contains('\u{200d}')
                && cluster.split('\u{200d}').all(|s| !s.is_empty() && !has_unsafe_char(s))
            {
                cleaned.push_str(cluster);
            } else {
                cleaned.push_str(&unsafe_char().replace_all(cluster, ""));
            }
        }
        finish_leaf(&cleaned)
    } else {
        finish_leaf(&unsafe_char().replace_all(&label, ""))
    }
}

/// A host and URL path form one stem, even when they contain dots.
pub(crate) fn shortcut_name(label: &str) -> String {
    let budget = MAX_NAME_UNITS - format!("-{}.url", MAX_NAME_ATTEMPTS - 1).len();
    // Include one extra grapheme to detect overflow. If filtering or NFC
    // shortens the prefix, grow it geometrically until the boundary is known.
    let mut count = budget + 1;
    let mut stem = loop {
        if label.len() <= count {
            break clean_shortcut_prefix(label);
        }
        let Some((end, _)) = label.grapheme_indices(true).nth(count) else {
            break clean_shortcut_prefix(label);
        };
        let prefix = clean_shortcut_prefix(&label[..end]);
        if utf16_len(&prefix) > budget {
            break prefix;
        }
        count = count.saturating_mul(2);
    };
    let mut units = 0;
    for (i, cluster) in stem.grapheme_indices(true) {
        units += utf16_len(cluster);
        if units > budget {
            stem.truncate(i);
            break;
        }
    }
    let stem = stem.trim_end_matches(['.', ' ']);
    if stem.is_empty() {
        "link.url".into()
    } else {
        format!("{stem}.url")
    }
}

/// One non-hidden filesystem component from sender-controlled text.
pub fn safe_name(name: &str, fallback: &str) -> String {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or("");
    let leaf: String = leaf.nfc().collect();
    let cleaned = finish_leaf(&unsafe_char().replace_all(&leaf, ""));
    let (stem, ext) = split_ext(&cleaned);
    let mut stem = stem.to_string();
    while utf16_len(&stem) + utf16_len(ext) > MAX_NAME_UNITS && !stem.is_empty() {
        stem.pop();
    }
    let out = format!("{stem}{ext}");
    if out.is_empty() {
        fallback.to_string()
    } else {
        out
    }
}

/// `name` with `-number` before its extension; 0 is the bare name.
pub fn numbered(name: &str, number: u32) -> String {
    if number == 0 {
        return name.to_string();
    }
    let suffix = format!("-{number}");
    let budget = MAX_NAME_UNITS - suffix.len();
    let (stem, ext) = split_ext(name);
    if name.len() <= budget || utf16_len(name) <= budget {
        return format!("{stem}{suffix}{ext}");
    }
    // If the extension alone would consume the budget, number the entire
    // component instead of losing the stem or inventing a shorter extension.
    let ext_units = utf16_len(ext);
    let (stem, ext, left) = if ext_units >= budget {
        (name, "", budget)
    } else {
        (stem, ext, budget - ext_units)
    };
    format!("{}{suffix}{ext}", fit_stem(stem, left))
}

/// Longest whole-grapheme prefix within a Windows UTF-16 component budget.
pub fn fit_stem(stem: &str, mut left: usize) -> &str {
    if stem.len() <= left || utf16_len(stem) <= left {
        return stem;
    }
    let mut end = 0;
    for cluster in stem.graphemes(true) {
        let Some(rest) = left.checked_sub(utf16_len(cluster)) else {
            break;
        };
        left = rest;
        end += cluster.len();
    }
    &stem[..end]
}

/// Unicode case folding close enough for comparing stored names.
pub fn casefold(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

/// Longest sanitized incoming name. Room is left for collision suffixes and
/// temporary file suffixes added later.
const MAX_NAME_LEN: usize = 200;

/// Strict http(s) URL check used before handing a web link to the sender.
/// Whitespace and control characters are rejected, matching `SendRules`.
pub fn is_sendable_url(s: &str) -> bool {
    if s.is_empty() || s.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return false;
    }
    parse_sendable_url(s)
}

/// Reduces an incoming file name to a single safe Windows file name.
///
/// Removes path components (including `..` traversal), control and Unicode
/// formatting characters, invalid Windows filename characters, trailing dots
/// and spaces, and protects reserved device names. Falls back to `"file"`.
pub fn sanitize_incoming_name(raw: &str) -> String {
    sanitize_incoming_name_with_fallback(raw, "file")
}

/// Sanitizes an incoming relative path (e.g. LocalSend folder transfer `a/b/c.txt`)
/// into safe directory segments plus a safe leaf file name.
///
/// Splits on `/` and `\`, drops empty segments, `.`, `..`, and Windows drive prefixes
/// (`C:`), sanitizes each segment for Windows safety, and bounds depth and total
/// directory length so final paths stay strictly inside the target save folder.
/// Ordinary single-file names return an empty directory list and match
/// [`sanitize_incoming_name`].
pub fn sanitize_incoming_relative_path(raw: &str) -> (Vec<String>, String) {
    const MAX_DIR_DEPTH: usize = 32;
    const MAX_DIR_UTF16_LEN: usize = 180;

    let unified = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in unified.split('/') {
        let trimmed = seg.trim();
        if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
            continue;
        }
        // Drop bare Windows drive prefixes like "C:" or strip a leading "C:" from the first segment.
        if parts.is_empty() {
            let bytes = trimmed.as_bytes();
            if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                let rest = trimmed[2..].trim();
                if !rest.is_empty() && rest != "." && rest != ".." {
                    parts.push(rest);
                }
                continue;
            }
        }
        parts.push(trimmed);
    }

    let Some(last) = parts.pop() else {
        return (Vec::new(), "file".to_owned());
    };
    let leaf = sanitize_incoming_name(last);

    // Decide each name from its prefix only. A longer child must never
    // change the album name used for files directly inside that album.
    const SUFFIX: usize = 17; // '~' and 16 hex digits
    let mut dirs: Vec<String> = Vec::new();
    let mut remaining = MAX_DIR_UTF16_LEN;
    for (index, &seg) in parts.iter().enumerate() {
        let mut name = sanitize_incoming_name_with_fallback(seg, "");
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        let len = utf16_len(&name);
        // Always reserve one terminal alias, even for a direct file: its
        // siblings may arrive in a later batch with additional subfolders.
        let available = remaining - (SUFFIX + 1);
        if dirs.len() + 1 == MAX_DIR_DEPTH || available <= len.min(SUFFIX) {
            // The reserve can still hold several short names (e.g. c/sub).
            // Only fold a tail if the actual sanitized path cannot fit.
            let start = dirs.len();
            for &part in &parts[index..] {
                let next = sanitize_incoming_name_with_fallback(part, "");
                if next.is_empty() {
                    continue;
                }
                let cost = utf16_len(&next) + 1;
                if cost > remaining || dirs.len() == MAX_DIR_DEPTH {
                    // No room for every level. Preserve distinct paths and
                    // leaf names rather than merging files into an ancestor.
                    dirs.truncate(start);
                    dirs.push(directory_suffix(&parts.join("/")));
                    break;
                }
                remaining -= cost;
                dirs.push(next);
            }
            break;
        }
        if len >= available {
            // Hash the full component, not the leaf sanitizer's first
            // 199 UTF-16 units. Keep room for ordinary subfolders, too.
            let limit = (available - 1).min(120);
            let prefix = fit_stem(&name, limit - SUFFIX).trim_end_matches(is_trailing_pad);
            name = format!("{prefix}{}", directory_suffix(seg));
        }
        remaining -= utf16_len(&name) + 1;
        dirs.push(name);
    }
    (dirs, leaf)
}

fn directory_suffix(raw: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(raw.nfc().collect::<String>().as_bytes());
    format!("~{}", hex::encode(&digest[..8]))
}

/// The fallback must itself be a trusted leaf name.
pub fn sanitize_incoming_name_with_fallback(raw: &str, fallback: &str) -> String {
    // Keep only the final component, treating both separators as path breaks.
    let unified = raw.replace('\\', "/");
    let leaf = unified.rsplit('/').next().unwrap_or("");

    let mut cleaned = String::with_capacity(leaf.len());
    static FORMAT: OnceLock<Regex> = OnceLock::new();
    let format_chars = FORMAT.get_or_init(|| Regex::new(r"\p{Cf}").unwrap());
    for ch in leaf.nfc() {
        // Zero-width joiners are legitimate in emoji and Persian/Indic words.
        if ch == '\u{200C}' || ch == '\u{200D}' {
            cleaned.push(ch);
        } else if ch.is_control() || format_chars.is_match(ch.encode_utf8(&mut [0; 4])) {
            continue;
        } else if is_invalid_filename_char(ch) {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }

    let mut name = cleaned.trim().trim_end_matches(is_trailing_pad).to_string();
    if name.is_empty() {
        return fallback.to_owned();
    }

    if utf16_len(&name) > MAX_NAME_LEN - 1 {
        let extension = name_extension(&name);
        let extension = if utf16_len(&extension) > 50 {
            String::new()
        } else {
            extension
        };
        let mut keep = (MAX_NAME_LEN - 1).saturating_sub(utf16_len(&extension));
        let stem: String = name
            .chars()
            .take_while(|c| {
                if c.len_utf16() > keep {
                    return false;
                }
                keep -= c.len_utf16();
                true
            })
            .collect();
        let stem = stem.trim_end_matches(is_trailing_pad);
        name = format!("{stem}{extension}");
    }

    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    if is_reserved_device_name(stem) {
        name.insert(0, '_');
    }
    name
}

fn parse_sendable_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return false;
    }

    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let Some((host, port)) = split_host_port(host_port) else {
        return false;
    };
    if host.is_empty()
        || host.chars().any(|ch| {
            ch.is_whitespace()
                || ch.is_control()
                || matches!(
                    ch,
                    '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`' | '/' | '?' | '#'
                )
        })
    {
        return false;
    }
    if let Some(port) = port {
        if port.is_empty()
            || !port.bytes().all(|byte| byte.is_ascii_digit())
            || port.parse::<u16>().is_err()
        {
            return false;
        }
    }
    true
}

fn split_host_port(authority: &str) -> Option<(&str, Option<&str>)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        let tail = &rest[end + 1..];
        let port = if tail.is_empty() {
            None
        } else {
            Some(tail.strip_prefix(':')?)
        };
        return Some((host, port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => Some((host, Some(port))),
        Some(_) => None,
        None => Some((authority, None)),
    }
}

fn is_invalid_filename_char(ch: char) -> bool {
    matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

fn is_trailing_pad(ch: char) -> bool {
    ch == ' ' || ch == '.'
}

fn name_extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => {
            format!(".{extension}")
        }
        _ => String::new(),
    }
}

fn is_reserved_device_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || is_numbered_device(&upper, "COM")
        || is_numbered_device(&upper, "LPT")
}

fn is_numbered_device(stem: &str, prefix: &str) -> bool {
    let Some(rest) = stem.strip_prefix(prefix) else {
        return false;
    };
    let mut chars = rest.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some(digit), None) if matches!(digit, '1'..='9' | '¹' | '²' | '³')
    )
}

#[cfg(test)]
mod relative_path_tests {
    use super::*;

    #[test]
    fn preserves_nested_dirs_and_hidden_leaf() {
        let (dirs, leaf) = sanitize_incoming_relative_path("相册/2024/00000001.webp");
        assert_eq!(dirs, vec!["相册", "2024"]);
        assert_eq!(leaf, "00000001.webp");

        let (dirs, leaf) = sanitize_incoming_relative_path(r"album\sub\.ehviewer");
        assert_eq!(dirs, vec!["album", "sub"]);
        assert_eq!(leaf, ".ehviewer");
    }

    #[test]
    fn long_albums_keep_their_own_directories() {
        let album = "长".repeat(170);
        let path = |s: &str| sanitize_incoming_relative_path(s).0;
        let fitting = "长".repeat(152);
        assert_eq!(path(&format!("download/{fitting}/a")), ["download", fitting.as_str()]);
        // Includes the old exact-fit boundary: a 170-unit name used to
        // leave no space at all for a subfolder in a later transfer.
        for len in [152, 153, 154, 169, 170, 171] {
            let parent = format!("download/{}", "长".repeat(len));
            let direct = path(&format!("{parent}/a"));
            let nested = path(&format!("{parent}/sub/b"));
            assert_eq!(direct.len(), 2);
            assert_eq!(nested.len(), 3);
            assert_eq!(direct, nested[..2]);
            assert_eq!(nested[2], "sub");
        }
        let dirs = path(&format!("download/{album}长/00000001.webp"));
        assert_eq!(dirs.len(), 2);
        assert_eq!(dirs[0], "download");
        assert!(dirs[1].starts_with('长'));
        assert_eq!(dirs, path(&format!(r"download\{album}长\.ehviewer")));
        for child in ["sub".to_owned(), "c".repeat(50), "长".repeat(200)] {
            let nested = path(&format!("download/{album}长/{child}/b"));
            assert_eq!(nested.len(), 3);
            assert_eq!(dirs, nested[..2]);
            assert!(nested.iter().map(|s| utf16_len(s) + 1).sum::<usize>() <= 180);
        }
        assert!(dirs.iter().map(|s| utf16_len(s) + 1).sum::<usize>() <= 180);

        let shared = "x".repeat(220);
        assert_ne!(path(&format!("{shared}a/a")), path(&format!("{shared}b/a")));
        let emoji = "👩‍💻".repeat(40);
        let shortened = path(&format!("{emoji}/a"));
        let (prefix, _) = shortened[0].split_once('~').unwrap();
        assert!(prefix.graphemes(true).all(|g| g == "👩‍💻"));
    }

    #[test]
    fn terminal_reserve_keeps_short_subtrees_together() {
        // 9 + 153 used, 18 left. A direct file and c/sub must share c.
        let parent = format!("download/{}/c", "x".repeat(152));
        let direct = sanitize_incoming_relative_path(&format!("{parent}/.ehviewer")).0;
        let nested = sanitize_incoming_relative_path(&format!("{parent}/sub/page.webp")).0;
        assert_eq!(direct[2], "c");
        assert_eq!(direct, nested[..3]);
        assert_eq!(nested[3], "sub");
        let exact = sanitize_incoming_relative_path(&format!("{parent}/123456789012345/a")).0;
        assert_eq!(exact.iter().map(|s| utf16_len(s) + 1).sum::<usize>(), 180);
        assert_eq!(direct, exact[..3]);
    }

    #[test]
    fn exhausted_budgets_never_flatten_distinct_tails() {
        for parent in [
            "a/".repeat(32),
            format!("{}/", "x".repeat(179)),
            "zzzzzzzzzzzzzzzzzzzz/".repeat(11),
        ] {
            let a = sanitize_incoming_relative_path(&format!("{parent}left/file")).0;
            let b = sanitize_incoming_relative_path(&format!("{parent}right/file")).0;
            assert_ne!(a, b);
            assert!(!a.is_empty() && a.len() <= 32);
            assert!(a.iter().map(|s| utf16_len(s) + 1).sum::<usize>() <= 180);
        }
    }

    #[test]
    fn single_file_has_empty_dirs() {
        let (dirs, leaf) = sanitize_incoming_relative_path("report.txt");
        assert!(dirs.is_empty());
        assert_eq!(leaf, "report.txt");
    }

    #[test]
    fn strips_traversal_drive_letters_and_reserved_names() {
        let (dirs, leaf) = sanitize_incoming_relative_path("../../evil.txt");
        assert!(dirs.is_empty());
        assert_eq!(leaf, "evil.txt");

        let (dirs, leaf) = sanitize_incoming_relative_path(r"C:\Windows\System32\CON.txt");
        assert_eq!(dirs, vec!["Windows", "System32"]);
        assert_eq!(leaf, "_CON.txt");

        let (dirs, leaf) = sanitize_incoming_relative_path("/etc/passwd");
        assert_eq!(dirs, vec!["etc"]);
        assert_eq!(leaf, "passwd");

        let (dirs, leaf) = sanitize_incoming_relative_path("a/./../b/../../c.bin");
        assert_eq!(dirs, vec!["a", "b"]);
        assert_eq!(leaf, "c.bin");

        let (dirs, leaf) = sanitize_incoming_relative_path("../../../");
        assert!(dirs.is_empty());
        assert_eq!(leaf, "file");
    }
}
