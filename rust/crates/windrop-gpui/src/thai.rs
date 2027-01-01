// SPDX-License-Identifier: GPL-2.0-only
//! GPUI 0.2.2 treats every Thai code point as a place to break a line, so a
//! line can end inside a word and the next can start with a vowel or tone mark.
//! Thai text is broken here instead, at the word boundaries of the ICU that
//! ships with Windows, before GPUI lays it out. Arabic needs the same
//! logical line breaking before DirectWrite reorders each line visually.
use super::*;
use unicode_segmentation::UnicodeSegmentation;
use windows_sys::Win32::Globalization::{ubrk_close, ubrk_next, ubrk_open, UBRK_LINE, U_ZERO_ERROR};

pub fn has_thai(text: &str) -> bool {
    text.chars().any(|c| matches!(c, '\u{0E00}'..='\u{0E7F}'))
}

pub fn needs_wrap(text: &str) -> bool {
    has_thai(text) || (rtl() && has_arabic(text))
}

/// Vowels and tone marks drawn above or below a consonant: they add no width.
#[cfg(test)]
fn is_mark(c: char) -> bool {
    matches!(c, '\u{0E31}' | '\u{0E34}'..='\u{0E3A}' | '\u{0E47}'..='\u{0E4E}')
}

/// Byte offsets at which a line may end, in order. Empty if ICU fails.
fn break_points(text: &str) -> Vec<usize> {
    let locale = if has_arabic(text) && !has_thai(text) { b"ar\0" } else { b"th\0" };
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut status = U_ZERO_ERROR;
    // SAFETY: `wide` outlives the iterator, which is closed before returning.
    let ends = unsafe {
        let iter = ubrk_open(UBRK_LINE, locale.as_ptr(), wide.as_ptr(), wide.len() as i32, &mut status);
        if iter.is_null() { return Vec::new(); }
        // Positive ICU statuses are errors; negative values are warnings.
        if status > U_ZERO_ERROR {
            ubrk_close(iter);
            return Vec::new();
        }
        let ends: Vec<usize> = std::iter::from_fn(|| usize::try_from(ubrk_next(iter)).ok()).collect();
        ubrk_close(iter);
        ends
    };
    // ICU counts UTF-16 units; turn them into byte offsets.
    let mut chars = text.chars();
    let (mut units, mut bytes) = (0, 0);
    ends.into_iter()
        .map(|end| {
            while units < end {
                let Some(c) = chars.next() else { break };
                units += c.len_utf16();
                bytes += c.len_utf8();
            }
            bytes
        })
        .collect()
}

/// Prefer ICU word boundaries. Fixed-width popups cannot rely on GPUI to
/// break long tokens, and its character breaks can split a Thai cluster.
pub fn reflow(text: &str, fits: impl FnMut(&str) -> bool) -> String {
    reflow_with(text, fits, break_points)
}

fn reflow_with(
    text: &str,
    mut fits: impl FnMut(&str) -> bool,
    breaks: impl Fn(&str) -> Vec<usize>,
) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for (i, paragraph) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if paragraph.is_empty() { continue; }
        let (mut start, mut last) = (0, 0);
        // Always visit the tail, even if ICU could not open an iterator.
        for end in breaks(paragraph).into_iter().chain(std::iter::once(paragraph.len())) {
            if end <= last { continue; }
            if fits(paragraph[start..end].trim_end()) {
                last = end;
                continue;
            }
            if last > start {
                out.push_str(paragraph[start..last].trim_end());
                out.push('\n');
                start = last;
                if fits(paragraph[start..end].trim_end()) {
                    last = end;
                    continue;
                }
            }
            // One word is too wide (or no word boundaries were available).
            // A single over-wide grapheme must stay intact and make progress.
            let token = start;
            for (offset, cluster) in paragraph[token..end].grapheme_indices(true) {
                let at = token + offset;
                if at > start && !fits(paragraph[start..at + cluster.len()].trim_end()) {
                    out.push_str(paragraph[start..at].trim_end());
                    out.push('\n');
                    start = at;
                }
            }
            last = end;
        }
        out.push_str(&paragraph[start..]);
    }
    out
}

/// `text` broken for a box `width` wide, set in the interface font at `size`.
/// Measures as `module_fields::wrapped_height` does, so the two agree.
pub fn wrap(cx: &App, text: String, width: f32, size: f32) -> String {
    if !needs_wrap(&text) {
        return text;
    }
    let mut wrapper = cx.text_system().line_wrapper(font(ui_face()), px(size));
    reflow(&text, |line| {
        let fragments = [LineFragment::Text { text: line }];
        let fits = wrapper.wrap_line(&fragments, px(width - 4.), IndentAdjustment::NoIndent).next().is_none();
        fits
    })
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob would shadow the built-in `test` attribute.
    use super::{break_points, has_thai, is_mark, reflow, reflow_with};
    use unicode_segmentation::UnicodeSegmentation;

    const HINT: &str = "เมื่อปิด จะรับไฟล์จากอุปกรณ์ใกล้เคียงทันที";

    #[test]
    fn breaks_only_between_words() {
        let text = "จากอุปกรณ์";
        assert_eq!(break_points(text), ["จาก".len(), text.len()]);
    }

    #[test]
    fn no_line_starts_with_a_mark_or_overflows() {
        let width = |line: &str| line.chars().filter(|&c| !is_mark(c)).count();
        for limit in 8..30 {
            let out = reflow(HINT, |line| width(line) <= limit);
            for line in out.lines() {
                assert!(!line.starts_with(is_mark), "{limit}: {line}");
                assert!(width(line) <= limit, "{limit}: {line}");
            }
            assert_eq!(out.replace(['\n', ' '], ""), HINT.replace(' ', ""));
        }
    }

    #[test]
    fn missing_icu_preserves_clusters_and_blank_lines() {
        let text = "กิ้ข👩‍💻ค\n\nง";
        let out = reflow_with(text, |s| s.graphemes(true).count() <= 2, |_| vec![]);
        assert_eq!(out, "กิ้ข\n👩‍💻ค\n\nง");
    }

    #[test]
    fn arabic_paragraph_breaks_before_visual_reordering() {
        let text = "يعمل windrop بصلاحيات المسؤول";
        let lines = reflow(text, |line| line.chars().count() <= 14);
        assert!(lines.starts_with("يعمل windrop\n"));
        assert_eq!(lines.replace('\n', " "), text);
    }

    #[test]
    fn oversized_token_wraps_without_splitting_a_cluster() {
        let text = "ก้ABCDEFGHI";
        let out = reflow_with(text, |s| s.graphemes(true).count() <= 3, |_| vec!["ก้".len(), text.len()]);
        assert_eq!(out, "ก้\nABC\nDEF\nGHI");
        assert_eq!(reflow_with("ก้ข", |_| false, |_| vec![]), "ก้\nข");
    }

    #[test]
    fn keeps_paragraphs_and_text_that_fits() {
        assert_eq!(reflow("หนึ่ง\nสอง", |_| true), "หนึ่ง\nสอง");
        assert!(has_thai(HINT));
        assert!(!has_thai("Wi-Fi 無線 Ελληνικά"));
    }
}
