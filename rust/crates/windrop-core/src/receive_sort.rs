// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
//! PR #498: Organize received files by type (`ReceiveFileClassifier.cs`).

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static MOVE_GATE: Mutex<()> = Mutex::new(());

pub const CATEGORIES: &[&str] = &[
    "Programs",
    "Compressed",
    "Documents",
    "Music",
    "Video",
    "Pictures",
    "Others",
];

/// Shared web links stored as .url or .webloc files are regular received shortcuts for sorting.
/// Keep other link representations (e.g. sharedText.txt) and relayed batches unchanged.
pub fn should_sort_received(
    sort_enabled: bool,
    is_url: bool,
    relay_to: Option<&str>,
    path: &Path,
) -> bool {
    let shortcut = path.extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("url") || ext.eq_ignore_ascii_case("webloc")
    });
    sort_enabled && (!is_url || shortcut) && relay_to.is_none()
}

/// Classifies a filename or path into one of the 7 canonical category names (`58b063a`).
pub fn category_for_path(path: impl AsRef<Path>) -> &'static str {
    let Some(ext) = path.as_ref().extension().and_then(|e| e.to_str()) else {
        return "Others";
    };
    match ext.to_ascii_lowercase().as_str() {
        "exe" | "msi" | "msix" | "apk" | "apks" | "xapk" | "hap" | "ipa" | "tipa" | "dmg"
        | "pkg" | "deb" => "Programs",
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "tgz" | "iso" => "Compressed",
        "txt" | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "md" | "rtf"
        | "csv" | "tsv" | "html" | "htm" | "epub" | "wps" | "et" | "dps" | "pages"
        | "numbers" | "odt" | "ods" | "odp" | "vcf" | "ics" | "notesairdropdocument" => {
            "Documents"
        }
        "mp3" | "flac" | "wav" | "aac" | "m4a" | "opus" | "wma" | "amr" | "ogg" => "Music",
        "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "flv" | "wmv" | "mpeg" | "mpg"
        | "3gp" => "Video",
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "heic" | "heif" | "avif" | "tiff"
        | "tif" | "dng" | "svg" | "ico" => "Pictures",
        _ => "Others",
    }
}

/// Returns the 7 localized folder names for `language`, falling back to `"en"`.
pub fn localized_names(language: &str) -> &'static [&'static str; 7] {
    match language {
        "zh" => &["程序", "压缩包", "文档", "音乐", "视频", "图片", "其他"],
        "tr" => &["Programlar", "Arşivler", "Belgeler", "Müzik", "Videolar", "Resimler", "Diğer"],
        "ar" => &["البرامج", "الأرشيفات", "المستندات", "الموسيقى", "الفيديو", "الصور", "أخرى"],
        "zh-Hant" => &["程式", "壓縮檔", "文件", "音樂", "影片", "圖片", "其他"],
        "ja" => &[
            "プログラム",
            "圧縮ファイル",
            "ドキュメント",
            "音楽",
            "動画",
            "画像",
            "その他",
        ],
        "ko" => &[
            "프로그램",
            "압축 파일",
            "문서",
            "음악",
            "동영상",
            "사진",
            "기타",
        ],
        "fr" => &[
            "Programmes",
            "Archives",
            "Documents",
            "Musique",
            "Vidéos",
            "Images",
            "Autres",
        ],
        "es" => &[
            "Programas",
            "Comprimidos",
            "Documentos",
            "Música",
            "Vídeos",
            "Imágenes",
            "Otros",
        ],
        "ru" => &[
            "Программы",
            "Архивы",
            "Документы",
            "Музыка",
            "Видео",
            "Изображения",
            "Прочее",
        ],
        "uk" => &[
            "Програми",
            "Архіви",
            "Документи",
            "Музика",
            "Відео",
            "Зображення",
            "Інше",
        ],
        "th" => &[
            "โปรแกรม",
            "ไฟล์บีบอัด",
            "เอกสาร",
            "เพลง",
            "วิดีโอ",
            "รูปภาพ",
            "อื่น ๆ",
        ],
        _ => &[
            "Programs",
            "Compressed",
            "Documents",
            "Music",
            "Video",
            "Pictures",
            "Others",
        ],
    }
}

pub fn localized_category_name(category: &str, language: &str) -> &'static str {
    let idx = CATEGORIES
        .iter()
        .position(|&c| c == category)
        .unwrap_or(CATEGORIES.len() - 1);
    localized_names(language)[idx]
}

fn normalize_reserved_key(path: &Path) -> String {
    let s = path.to_string_lossy().replace('/', "\\");
    let trimmed = s.trim_end_matches('\\');
    #[cfg(windows)]
    {
        trimmed.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        trimmed.to_string()
    }
}

/// Collects Windows known/special folders (case-insensitive normalized keys) to avoid
/// placing received files into redirected library folders (e.g. `Pictures`, `Downloads`, `Music`).
pub fn special_folders() -> HashSet<String> {
    let mut folders = HashSet::new();
    #[cfg(windows)]
    {
        // Known Folder GUIDs matching Environment.SpecialFolder + FOLDERID_Downloads.
        const KNOWN_GUIDS: &[[u8; 16]] = &[
            // FOLDERID_Downloads {374DE290-123F-4565-9164-39C4925E467B}
            0x374DE290_123F_4565_9164_39C4925E467Bu128.to_ne_bytes(),
        ];
        let _ = KNOWN_GUIDS;
        collect_windows_special_folders(&mut folders);
    }
    folders
}

#[cfg(windows)]
fn collect_windows_special_folders(out: &mut HashSet<String>) {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    #[repr(C)]
    #[allow(non_snake_case)]
    struct Guid {
        Data1: u32,
        Data2: u16,
        Data3: u16,
        Data4: [u8; 8],
    }

    type ShGetKnownFolderPathFn = unsafe extern "system" fn(
        rfid: *const Guid,
        dw_flags: u32,
        h_token: *mut core::ffi::c_void,
        ppsz_path: *mut *mut u16,
    ) -> i32;
    type CoTaskMemFreeFn = unsafe extern "system" fn(pv: *mut core::ffi::c_void);

    // Common Environment.SpecialFolder GUIDs + Downloads
    const FOLDER_IDS: &[(u32, u16, u16, [u8; 8])] = &[
        // Downloads: {374DE290-123F-4565-9164-39C4925E467B}
        (0x374DE290, 0x123F, 0x4565, [0x91, 0x64, 0x39, 0xC4, 0x92, 0x5E, 0x46, 0x7B]),
        // Desktop: {B4BFCC3A-DB2C-424C-B029-7FE99A87C641}
        (0xB4BFCC3A, 0xDB2C, 0x424C, [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41]),
        // Documents: {FDD39AD0-238F-46AF-ADB4-6C85480369C7}
        (0xFDD39AD0, 0x238F, 0x46AF, [0xAD, 0xB4, 0x6C, 0x85, 0x48, 0x03, 0x69, 0xC7]),
        // Pictures: {33E28130-4E1E-4676-835A-98395C3BC3BB}
        (0x33E28130, 0x4E1E, 0x4676, [0x83, 0x5A, 0x98, 0x39, 0x5C, 0x3B, 0xC3, 0xBB]),
        // Music: {4BD8D571-6D19-48D3-BE97-422220080E43}
        (0x4BD8D571, 0x6D19, 0x48D3, [0xBE, 0x97, 0x42, 0x22, 0x20, 0x08, 0x0E, 0x43]),
        // Videos: {18989B1D-99B5-455B-841C-AB7C74E4DDFC}
        (0x18989B1D, 0x99B5, 0x455B, [0x84, 0x1C, 0xAB, 0x7C, 0x74, 0xE4, 0xDD, 0xFC]),
        // Profile: {5E6C858F-0E22-4760-9AFE-EA3317B67173}
        (0x5E6C858F, 0x0E22, 0x4760, [0x9A, 0xFE, 0xEA, 0x33, 0x17, 0xB6, 0x71, 0x73]),
        // ProgramFiles: {905E63B6-C1BF-494E-B29C-65B732D3D21A}
        (0x905E63B6, 0xC1BF, 0x494E, [0xB2, 0x9C, 0x65, 0xB7, 0x32, 0xD3, 0xD2, 0x1A]),
        // ProgramFilesX86: {7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}
        (0x7C5A40EF, 0xA0FB, 0x4BFC, [0x87, 0x4A, 0xC0, 0xF2, 0xE0, 0xB9, 0xFA, 0x8E]),
        // Windows: {F38BF404-1D43-42F2-9305-67DE0B28FC23}
        (0xF38BF404, 0x1D43, 0x42F2, [0x93, 0x05, 0x67, 0xDE, 0x0B, 0x28, 0xFC, 0x23]),
        // System: {1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}
        (0x1AC14E77, 0x02E7, 0x4E5D, [0xB7, 0x44, 0x2E, 0xB1, 0xAE, 0x51, 0x98, 0xB7]),
        // RoamingAppData: {3EB685DB-65F9-4CF6-A03A-E3EF65729F3D}
        (0x3EB685DB, 0x65F9, 0x4CF6, [0xA0, 0x3A, 0xE3, 0xEF, 0x65, 0x72, 0x9F, 0x3D]),
        // LocalAppData: {F1B32785-6FBA-4FCF-9D55-7B8E7F157091}
        (0xF1B32785, 0x6FBA, 0x4FCF, [0x9D, 0x55, 0x7B, 0x8E, 0x7F, 0x15, 0x70, 0x91]),
        // StartMenu: {625B53C3-AB48-4EC1-BA1F-A1EF4146FC19}
        (0x625B53C3, 0xAB48, 0x4EC1, [0xBA, 0x1F, 0xA1, 0xEF, 0x41, 0x46, 0xFC, 0x19]),
    ];

    unsafe {
        let shell32_name: Vec<u16> = "shell32.dll\0".encode_utf16().collect();
        let ole32_name: Vec<u16> = "ole32.dll\0".encode_utf16().collect();
        let shell32 = LoadLibraryW(shell32_name.as_ptr());
        let ole32 = LoadLibraryW(ole32_name.as_ptr());
        if shell32.is_null() || ole32.is_null() {
            return;
        }
        let Some(get_known) = GetProcAddress(shell32, b"SHGetKnownFolderPath\0".as_ptr()) else {
            return;
        };
        let Some(free_mem) = GetProcAddress(ole32, b"CoTaskMemFree\0".as_ptr()) else {
            return;
        };
        let get_known: ShGetKnownFolderPathFn = core::mem::transmute(get_known);
        let free_mem: CoTaskMemFreeFn = core::mem::transmute(free_mem);

        for &(d1, d2, d3, d4) in FOLDER_IDS {
            let guid = Guid {
                Data1: d1,
                Data2: d2,
                Data3: d3,
                Data4: d4,
            };
            let mut ptr: *mut u16 = core::ptr::null_mut();
            let hr = get_known(&guid, 0x4000, core::ptr::null_mut(), &mut ptr);
            if hr >= 0 && !ptr.is_null() {
                let mut len = 0usize;
                while *ptr.add(len) != 0 {
                    len += 1;
                }
                let s = OsString::from_wide(core::slice::from_raw_parts(ptr, len));
                let p = PathBuf::from(s);
                if p.is_absolute() {
                    out.insert(normalize_reserved_key(&p));
                }
            }
            if !ptr.is_null() {
                free_mem(ptr.cast());
            }
        }
    }
}

fn has_skip_attributes(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return true;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        let attrs = meta.file_attributes();
        return (attrs
            & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_REPARSE_POINT))
            != 0;
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn is_reparse_point(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        return (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Resolves or creates the target category folder, skipping reserved special folders and
/// hidden/system/reparse-point directories.
pub fn category_folder(
    root: &Path,
    category: &str,
    reserved: &HashSet<String>,
    language: &str,
) -> io::Result<PathBuf> {
    let localized = localized_category_name(category, language);
    for n in 0..10_000 {
        let name = if n == 0 {
            localized.to_string()
        } else {
            format!("{localized} ({n})")
        };
        let path = root.join(name);
        if reserved.contains(&normalize_reserved_key(&path)) {
            continue;
        }
        if path.is_file() {
            continue;
        }
        if path.is_dir() {
            if !has_skip_attributes(&path) {
                return Ok(path);
            }
            continue;
        }
        match fs::create_dir_all(&path) {
            Ok(()) => {
                if !has_skip_attributes(&path) {
                    return Ok(path);
                }
            }
            Err(_) if path.is_file() => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No available category directory.",
    ))
}

/// Builds a numbered filename (`stem + suffix + ext`) clamping `stem` so the combined
/// length never exceeds `255` UTF-16 code units and never splits a UTF-16 surrogate pair.
pub fn numbered_name(path: &Path, suffix: &str) -> io::Result<String> {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let (stem, ext) = match file_name.rfind('.') {
        Some(dot) if dot > 0 => (&file_name[..dot], &file_name[dot..]),
        _ => (file_name, ""),
    };
    let suffix_u16 = suffix.encode_utf16().count();
    let ext_u16 = ext.encode_utf16().count();
    let limit = 255usize.saturating_sub(suffix_u16 + ext_u16);
    if limit == 0 && stem.encode_utf16().count() > 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "No room for a numbered filename.",
        ));
    }

    let mut clamped = String::new();
    let mut count_u16 = 0usize;
    for ch in stem.chars() {
        let len = ch.len_utf16();
        if count_u16 + len > limit {
            break;
        }
        clamped.push(ch);
        count_u16 += len;
    }
    Ok(format!("{clamped}{suffix}{ext}"))
}

/// Organizes a batch of received files (`paths`) atomically into a localized category
/// subfolder under `folder`, using `MoveGate` serialization, UTF-16 255-char clamping,
/// and full rollback on any move failure.
pub fn organize(
    folder: &Path,
    original: &Path,
    paths: &mut Vec<PathBuf>,
    live: bool,
    reserved: Option<&HashSet<PathBuf>>,
    language: &str,
) {
    let _gate = MOVE_GATE.lock().unwrap_or_else(|e| e.into_inner());

    let owned_reserved: HashSet<String> = match reserved {
        Some(set) => set.iter().map(|p| normalize_reserved_key(p)).collect(),
        None => special_folders(),
    };
    move_group(folder, original, paths, live, &owned_reserved, language);
}

fn move_group(
    folder: &Path,
    original: &Path,
    paths: &mut [PathBuf],
    live: bool,
    reserved: &HashSet<String>,
    language: &str,
) {
    if paths.is_empty() {
        return;
    }
    let root_key = normalize_reserved_key(folder);
    for p in paths.iter() {
        let Some(parent) = p.parent() else {
            return;
        };
        if normalize_reserved_key(parent) != root_key || !p.is_file() || is_reparse_point(p) {
            return;
        }
    }

    let category = if live {
        "Pictures"
    } else {
        category_for_path(original)
    };
    let Ok(target) = category_folder(folder, category, reserved, language) else {
        return;
    };

    let before: Vec<PathBuf> = paths.to_vec();
    let mut moved = 0usize;
    for n in 0..10_000 {
        let suffix = if n == 0 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let mut destinations = Vec::with_capacity(before.len());
        for p in &before {
            let Ok(name) = numbered_name(p, &suffix) else {
                return;
            };
            destinations.push(target.join(name));
        }
        if destinations.iter().any(|d| d.exists()) {
            continue;
        }
        for i in 0..before.len() {
            if fs::rename(&before[i], &destinations[i]).is_err() {
                for j in (0..moved).rev() {
                    if fs::rename(&paths[j], &before[j]).is_ok() {
                        paths[j] = before[j].clone();
                    }
                }
                return;
            }
            paths[i] = destinations[i].clone();
            moved += 1;
        }
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification_and_localized_names_match_58b063a() {
        assert_eq!(category_for_path("app.hap"), "Programs");
        assert_eq!(category_for_path("doc.odt"), "Documents");
        assert_eq!(category_for_path("sheet.ods"), "Documents");
        assert_eq!(category_for_path("deck.odp"), "Documents");
        assert_eq!(category_for_path("card.vcf"), "Documents");
        assert_eq!(category_for_path("cal.ics"), "Documents");
        assert_eq!(category_for_path("note.notesairdropdocument"), "Documents");
        assert_eq!(category_for_path("voice.amr"), "Music");
        assert_eq!(category_for_path("song.ogg"), "Music");
        assert_eq!(category_for_path("clip.mov"), "Video");
        assert_eq!(category_for_path("photo.heic"), "Pictures");
        assert_eq!(category_for_path("raw.bin"), "Others");

        assert_eq!(localized_category_name("Programs", "en"), "Programs");
        assert_eq!(localized_category_name("Compressed", "zh"), "压缩包");
        assert_eq!(localized_category_name("Video", "zh-Hant"), "影片");
        assert_eq!(localized_category_name("Pictures", "tr"), "Resimler");
        assert_eq!(localized_category_name("Pictures", "ja"), "画像");
        assert_eq!(localized_category_name("Music", "ko"), "음악");
        assert_eq!(localized_category_name("Documents", "fr"), "Documents");
        assert_eq!(localized_category_name("Others", "es"), "Otros");
        assert_eq!(localized_category_name("Programs", "ru"), "Программы");
        assert_eq!(localized_category_name("Pictures", "uk"), "Зображення");
        assert_eq!(localized_category_name("Pictures", "ar"), "الصور");
        assert_eq!(localized_category_name("Pictures", "th"), "รูปภาพ");
    }

    #[test]
    fn received_url_shortcuts_follow_sort_setting_and_relay_policy() {
        for name in [
            "example.url",
            "example.URL",
            "example.webloc",
            "example.WEBLOC",
        ] {
            let path = Path::new(name);
            assert_eq!(category_for_path(path), "Others");
            assert!(should_sort_received(true, true, None, path));
            assert!(!should_sort_received(false, true, None, path));
            assert!(!should_sort_received(true, true, Some("relay"), path));
            assert!(should_sort_received(true, false, None, path));
        }
        let text = Path::new("sharedText.txt");
        assert!(!should_sort_received(true, true, None, text));
        assert!(should_sort_received(true, false, None, text));
        assert!(!should_sort_received(false, false, None, text));
        assert!(!should_sort_received(true, false, Some("relay"), text));
    }

    #[test]
    fn numbered_name_clamps_utf16_without_splitting_surrogates() {
        let emoji = "😀"; // 2 UTF-16 code units
        let stem = emoji.repeat(130); // 260 UTF-16 code units
        let path = PathBuf::from(format!("{stem}.jpg"));
        let res = numbered_name(&path, " (12)").unwrap();
        let u16_len = res.encode_utf16().count();
        assert!(u16_len <= 255, "got {u16_len} > 255");
        assert!(res.ends_with(" (12).jpg"));
        // Valid UTF-8 string guarantees no broken surrogate pair
        assert_eq!((u16_len - " (12).jpg".len()) % 2, 0);
    }

    #[test]
    fn organize_live_photo_collision_and_reserved_skip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut reserved = HashSet::new();
        reserved.insert(root.join("Pictures"));

        let heic1 = root.join("IMG_1.heic");
        let mov1 = root.join("IMG_1.mov");
        fs::write(&heic1, b"h1").unwrap();
        fs::write(&mov1, b"m1").unwrap();

        let mut batch1 = vec![heic1.clone(), mov1.clone()];
        organize(root, &heic1, &mut batch1, true, Some(&reserved), "en");

        // "Pictures" was reserved, so "Pictures (1)" must be chosen!
        let target_dir = root.join("Pictures (1)");
        assert_eq!(batch1[0], target_dir.join("IMG_1.heic"));
        assert_eq!(batch1[1], target_dir.join("IMG_1.mov"));
        assert!(batch1[0].is_file());
        assert!(batch1[1].is_file());

        // Second colliding batch gets " (1)" suffix atomically for the whole group
        let heic2 = root.join("IMG_1.heic");
        let mov2 = root.join("IMG_1.mov");
        fs::write(&heic2, b"h2").unwrap();
        fs::write(&mov2, b"m2").unwrap();
        let mut batch2 = vec![heic2.clone(), mov2.clone()];
        organize(root, &heic2, &mut batch2, true, Some(&reserved), "en");
        assert_eq!(batch2[0], target_dir.join("IMG_1 (1).heic"));
        assert_eq!(batch2[1], target_dir.join("IMG_1 (1).mov"));
    }
}
