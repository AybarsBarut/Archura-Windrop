// SPDX-License-Identifier: GPL-2.0-only
//! Transfer path rules, mirroring `app/Windrop.Core/Transfers/SendRules.cs`
//! and `app/Windrop.Core/Transfers/IncomingFileName.cs`.

pub use windrop_transfer::{
    names::{is_sendable_url, sanitize_incoming_name, sanitize_incoming_name_with_fallback},
    paths::{is_inside_folder, unique_destination_path},
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    fn test_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("transfers-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create transfers test directory");
        dir
    }

    #[test]
    fn accepts_only_sendable_web_urls() {
        assert!(is_sendable_url("https://example.com/file.zip"));
        assert!(is_sendable_url("http://192.168.1.5:8080/a?b=c#d"));
        assert!(is_sendable_url("HTTPS://EXAMPLE.COM/"));
        assert!(is_sendable_url("https://[::1]:443/file"));

        assert!(!is_sendable_url(""));
        assert!(!is_sendable_url("   "));
        assert!(!is_sendable_url("example.com"));
        assert!(!is_sendable_url("ftp://example.com/file"));
        assert!(!is_sendable_url("https://"));
        assert!(!is_sendable_url("https:///path"));
        assert!(!is_sendable_url("https://example.com/a b"));
        assert!(!is_sendable_url("https://exa\tmple.com/"));
        assert!(!is_sendable_url("https://example.com:notaport/"));
    }

    #[test]
    fn strips_path_traversal_and_control_characters() {
        assert_eq!(sanitize_incoming_name("../../etc/passwd"), "passwd");
        assert_eq!(
            sanitize_incoming_name(r"..\..\Windows\System32\evil.dll"),
            "evil.dll"
        );
        assert_eq!(sanitize_incoming_name(".."), "file");
        assert_eq!(sanitize_incoming_name("../"), "file");
        assert_eq!(sanitize_incoming_name("/"), "file");
        assert_eq!(sanitize_incoming_name(""), "file");
        assert_eq!(sanitize_incoming_name("   "), "file");
        assert_eq!(sanitize_incoming_name("..."), "file");
        assert_eq!(sanitize_incoming_name("C:\\Windows\\note.txt"), "note.txt");

        assert_eq!(sanitize_incoming_name("bad\u{0}name.txt"), "badname.txt");
        assert_eq!(sanitize_incoming_name("\u{202E}evil.txt"), "evil.txt");
        assert_eq!(sanitize_incoming_name("a\u{200D}b.txt"), "a\u{200D}b.txt");
        assert_eq!(
            sanitize_incoming_name("a<b>c:d\"e|f?g*h.txt"),
            "a_b_c_d_e_f_g_h.txt"
        );
        assert_eq!(sanitize_incoming_name("report . . "), "report");
        assert_eq!(sanitize_incoming_name("photo.jpg. "), "photo.jpg");
    }

    #[test]
    fn protects_reserved_windows_device_names() {
        assert_eq!(sanitize_incoming_name("CON"), "_CON");
        assert_eq!(sanitize_incoming_name("con.txt"), "_con.txt");
        assert_eq!(sanitize_incoming_name("PRN"), "_PRN");
        assert_eq!(sanitize_incoming_name("AUX.log"), "_AUX.log");
        assert_eq!(sanitize_incoming_name("NUL"), "_NUL");
        assert_eq!(sanitize_incoming_name("COM1"), "_COM1");
        assert_eq!(sanitize_incoming_name("LPT9.txt"), "_LPT9.txt");
        assert_eq!(sanitize_incoming_name("conin$"), "_conin$");

        assert_eq!(sanitize_incoming_name("COM0.txt"), "COM0.txt");
        assert_eq!(sanitize_incoming_name("COM10.txt"), "COM10.txt");
        assert_eq!(sanitize_incoming_name("console.txt"), "console.txt");
    }

    #[test]
    fn truncates_long_names_but_keeps_the_extension() {
        let long = format!("{}.jpg", "a".repeat(300));
        let sanitized = sanitize_incoming_name(&long);
        assert_eq!(sanitized.chars().count(), 199);
        assert!(sanitized.ends_with(".jpg"));

        let no_extension = "b".repeat(300);
        assert_eq!(
            sanitize_incoming_name(&no_extension).chars().count(),
            199
        );
    }

    #[test]
    fn numbers_colliding_destination_names() {
        let dir = test_dir("collisions");
        let first = unique_destination_path(&dir, "photo.jpg");
        assert_eq!(first, dir.join("photo.jpg"));
        fs::write(&first, b"one").unwrap();

        let second = unique_destination_path(&dir, "photo.jpg");
        assert_eq!(second, dir.join("photo (1).jpg"));
        fs::write(&second, b"two").unwrap();

        assert_eq!(
            unique_destination_path(&dir, "photo.jpg"),
            dir.join("photo (2).jpg")
        );

        fs::write(dir.join("notes"), b"note").unwrap();
        assert_eq!(
            unique_destination_path(&dir, "notes"),
            dir.join("notes (1)")
        );

        fs::write(dir.join("archive.tar.gz"), b"archive").unwrap();
        assert_eq!(
            unique_destination_path(&dir, "archive.tar.gz"),
            dir.join("archive.tar (1).gz")
        );
    }

    #[test]
    fn keeps_destinations_inside_the_drop_folder() {
        let dir = test_dir("inside");
        let folder = dir.join("drop");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("inside.txt"), b"x").unwrap();

        assert!(is_inside_folder(&folder.join("inside.txt"), &folder));
        assert!(is_inside_folder(&folder.join("not-created.txt"), &folder));
        assert!(is_inside_folder(
            &folder.join("sub").join("deep.txt"),
            &folder
        ));

        assert!(!is_inside_folder(&folder, &folder));
        assert!(!is_inside_folder(
            &folder.join("..").join("outside.txt"),
            &folder
        ));
        assert!(!is_inside_folder(
            &dir.join("drop-other").join("x.txt"),
            &folder
        ));
    }
}
