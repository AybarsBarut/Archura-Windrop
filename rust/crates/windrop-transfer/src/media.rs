// SPDX-License-Identifier: GPL-2.0-only
use std::path::Path;
/// High-level media category for folder routing and UI classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaCategory {
    Image,
    Video,
    Audio,
    Archive,
    Document,
    Other,
}

impl MediaCategory {
    pub fn default_subfolder(self) -> &'static str {
        match self {
            Self::Image => "Images",
            Self::Video => "Videos",
            Self::Audio => "Audio",
            Self::Archive => "Archives",
            Self::Document => "Documents",
            Self::Other => "Other",
        }
    }
}

/// Pure headless file-extension and folder-boundary checks shared across engines and UI.
pub struct MediaTypes;

impl MediaTypes {
    const IMAGE_EXTS: &'static [&'static str] = &[
        "png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "heic", "heif", "webp",
    ];
    const TOAST_HERO_EXTS: &'static [&'static str] = &["png", "jpg", "jpeg", "gif", "bmp"];
    const HEIC_EXTS: &'static [&'static str] = &["heic", "heif"];
    const MOTION_EXTS: &'static [&'static str] = &["mov", "mp4"];
    const VIDEO_EXTS: &'static [&'static str] = &["mov", "mp4", "m4v", "mkv", "avi", "webm", "wmv"];
    const AUDIO_EXTS: &'static [&'static str] =
        &["mp3", "m4a", "aac", "wav", "flac", "ogg", "opus"];
    const ARCHIVE_EXTS: &'static [&'static str] =
        &["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst"];
    const DOCUMENT_EXTS: &'static [&'static str] = &[
        "pdf",
        "doc",
        "docx",
        "xls",
        "xlsx",
        "ppt",
        "pptx",
        "txt",
        "md",
        "rtf",
        "csv",
        "notesairdropdocument",
    ];

    fn ext_in(path: &Path, list: &[&str]) -> bool {
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            return false;
        };
        list.iter()
            .any(|candidate| ext.eq_ignore_ascii_case(candidate))
    }

    pub fn is_image(path: impl AsRef<Path>) -> bool {
        Self::ext_in(path.as_ref(), Self::IMAGE_EXTS)
    }

    pub fn is_toast_previewable(path: impl AsRef<Path>) -> bool {
        Self::ext_in(path.as_ref(), Self::TOAST_HERO_EXTS)
    }

    pub fn is_heic(path: impl AsRef<Path>) -> bool {
        Self::ext_in(path.as_ref(), Self::HEIC_EXTS)
    }

    pub fn is_motion(path: impl AsRef<Path>) -> bool {
        Self::ext_in(path.as_ref(), Self::MOTION_EXTS)
    }

    pub fn is_video(path: impl AsRef<Path>) -> bool {
        Self::ext_in(path.as_ref(), Self::VIDEO_EXTS)
    }

    pub fn is_audio(path: impl AsRef<Path>) -> bool {
        Self::ext_in(path.as_ref(), Self::AUDIO_EXTS)
    }

    pub fn is_archive(path: impl AsRef<Path>) -> bool {
        Self::ext_in(path.as_ref(), Self::ARCHIVE_EXTS)
    }

    pub fn is_document(path: impl AsRef<Path>) -> bool {
        Self::ext_in(path.as_ref(), Self::DOCUMENT_EXTS)
    }

    /// True when `first` and `second` form an Apple Live Photo pair:
    /// same parent directory, same file stem (case-insensitive), one still image
    /// and one `.mov`/`.mp4` motion clip.
    pub fn is_live_photo_pair(first: impl AsRef<Path>, second: impl AsRef<Path>) -> bool {
        let a = first.as_ref();
        let b = second.as_ref();
        if a.parent() != b.parent() {
            return false;
        }
        let (Some(sa), Some(sb)) = (
            a.file_stem().and_then(|s| s.to_str()),
            b.file_stem().and_then(|s| s.to_str()),
        ) else {
            return false;
        };
        if !sa.eq_ignore_ascii_case(sb) {
            return false;
        }
        (Self::is_image(a) && Self::is_motion(b)) || (Self::is_motion(a) && Self::is_image(b))
    }

    pub fn classify(path: impl AsRef<Path>) -> MediaCategory {
        let p = path.as_ref();
        if Self::is_image(p) {
            MediaCategory::Image
        } else if Self::is_video(p) {
            MediaCategory::Video
        } else if Self::is_audio(p) {
            MediaCategory::Audio
        } else if Self::is_archive(p) {
            MediaCategory::Archive
        } else if Self::is_document(p) {
            MediaCategory::Document
        } else {
            MediaCategory::Other
        }
    }

    /// Security boundary for `windrop:` protocol actions and MOTW tagging:
    /// ensures `file` resolves strictly inside `folder` (case-insensitive on
    /// Windows, resolving symlinks and `..` components).
    pub fn is_inside_folder(file: impl AsRef<Path>, folder: impl AsRef<Path>) -> bool {
        crate::paths::is_inside_folder(file.as_ref(), folder.as_ref())
    }
}
