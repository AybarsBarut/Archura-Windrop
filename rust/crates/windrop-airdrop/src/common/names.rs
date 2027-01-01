// SPDX-License-Identifier: GPL-2.0-only
pub use windrop_transfer::names::*;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(safe_name("../../etc/passwd", "f"), "passwd");
        assert_eq!(safe_name("a\\b\\c.txt", "f"), "c.txt");
        assert_eq!(safe_name("gpj.\u{202E}exe", "f"), "gpj.exe");
        assert_eq!(safe_name("CON.txt", "f"), "_CON.txt");
        assert_eq!(safe_name("...", "f"), "f");
        assert_eq!(safe_name(" .hidden. ", "f"), "hidden");
        assert_eq!(safe_name("a:b", "f"), "ab");
        assert_eq!(numbered("photo.jpg", 2), "photo-2.jpg");
        assert_eq!(numbered(".bashrc", 1), ".bashrc-1");
        let long = "x".repeat(300) + ".jpg";
        assert_eq!(safe_name(&long, "f").encode_utf16().count(), 255);
    }
}
