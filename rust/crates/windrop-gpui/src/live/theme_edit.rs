// SPDX-License-Identifier: GPL-2.0-only
//! Replaces one picture, icon or font of the current theme. The first change
//! to any theme the user did not make here is written to a copy of it.
use super::*;
use crate::{commands::packs, parts};
use image::ImageDecoder;
use std::{
    collections::HashMap,
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
};

const ASSET: usize = 4 * 1024 * 1024;
const PREFIX: &str = "assets/custom-";

fn place(slot: &str) -> Option<Vec<&str>> {
    Some(match slot {
        "font" => vec!["text", "font"],
        _ => match slot.split_once(':') {
            Some(("icon", name)) if parts::glyph(name).is_some() => vec!["icons", name],
            Some(("hub", state)) if parts::HUB.contains(&state) => vec!["art", "hub", state],
            None => vec!["art", *parts::PICTURES.iter().find(|p| **p == slot)?],
            _ => return None,
        },
    })
}
fn picture(path: &Path) -> Option<(Vec<u8>, &'static str)> {
    let bytes = fs::read(path).ok().filter(|b| b.len() <= 64 * 1024 * 1024)?;
    let mut reader = image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format().ok()?;
    let png = reader.format() == Some(image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let turn = decoder.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turn) = turn {
        img.apply_orientation(turn);
    }
    // Always written anew: a photo's place and time must not travel in a pack.
    let clear = img.color().has_alpha() && img.to_rgba8().pixels().any(|p| p.0[3] < 255);
    let mut side = 2560;
    loop {
        if img.width().max(img.height()) > side {
            img = img.resize(side, side, image::imageops::FilterType::Lanczos3);
        }
        if clear || png {
            let mut out = Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).ok()?;
            if out.get_ref().len() <= ASSET {
                return Some((out.into_inner(), "png"));
            }
        }
        if !clear {
            let mut out = Vec::new();
            let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
            img.to_rgb8().write_with_encoder(encoder).ok()?;
            if out.len() <= ASSET {
                return Some((out, "jpg"));
            }
        }
        side = side * 7 / 10;
        if side < 64 {
            return None;
        }
    }
}
fn put(t: &mut Value, path: &[&str], v: Option<Value>) {
    let Some((last, parents)) = path.split_last() else { return };
    let mut at = t;
    for key in parents {
        if !at[*key].is_object() {
            if v.is_none() {
                return;
            }
            // One picture for every state becomes the picture of the idle one.
            let old = at[*key].take();
            at[*key] = if *key == "hub" && !old.is_null() { json!({"idle":old}) } else { json!({}) };
        } else if *key == "hub" && (at["hub"]["src"].is_string() || at["hub"]["rows"].is_array()) {
            let old = at["hub"].take();
            at["hub"] = json!({"idle":old});
        }
        at = &mut at[*key];
    }
    match (v, at.as_object_mut()) {
        (Some(v), Some(obj)) => {
            obj.insert((*last).into(), v);
        }
        (None, Some(obj)) => {
            obj.remove(*last);
        }
        _ => {}
    }
}
fn fork(folder: &Path, t: &mut Value) {
    let (mut id, mut n) = ("my-theme".to_owned(), 1);
    while folder.join(format!("{id}.windroptheme")).exists() {
        n += 1;
        id = format!("my-theme-{n}");
    }
    let tail = if n == 1 { String::new() } else { format!(" {n}") };
    t["id"] = json!(id);
    t["name"] = json!({"zh":format!("我的主题{tail}"),"en":format!("My theme{tail}")});
    t["schemaVersion"] = json!(3);
    t["editable"] = json!(true);
    if let Some(obj) = t.as_object_mut() {
        obj.retain(|k, _| !k.starts_with('_') && k != "order" && k != "author");
    }
}
/// Writes the changed pack to `out` and leaves the installed one alone.
pub(super) fn change(
    folder: &Path, current: &Value, slot: &str, file: Option<&Path>, out: &Path,
) -> Result<PathBuf, String> {
    let path = place(slot).ok_or("unknown theme slot")?;
    let source = current["_source"].as_str().map(Path::new);
    let mut files: HashMap<String, Vec<u8>> = source.map(packs::resources).unwrap_or_default();
    let mut t = match files.remove("theme.json") {
        Some(raw) => {
            serde_json::from_slice(raw.strip_prefix(&[239, 187, 191]).unwrap_or(&raw)).map_err(err)?
        }
        None => current.clone(),
    };
    if t["editable"] != true || source.is_none() {
        fork(folder, &mut t);
    }
    let value = match file {
        None => None,
        Some(file) => {
            use sha2::Digest;
            let (bytes, name) = if slot == "font" {
                let bytes = fs::read(file).map_err(err)?;
                let ext = match bytes.get(..4) {
                    Some(b"OTTO") => "otf",
                    Some([0, 1, 0, 0]) => "ttf",
                    _ => return Err(L::t("theme.err.badFont")),
                };
                if bytes.len() > packs::FONT {
                    return Err(L::t("theme.err.badFont"));
                }
                (bytes, format!("fonts/custom.{ext}"))
            } else {
                let (bytes, ext) = picture(file).ok_or_else(|| L::t("theme.err.badImage"))?;
                (bytes, format!("{PREFIX}{}.{ext}", slot.replace(':', "-")))
            };
            // The name changes with the content, which is how windows notice.
            let hash = format!("{:x}", sha2::Sha256::digest(&bytes));
            let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, ""));
            let name = format!("{stem}-{}.{ext}", &hash[..8]).to_ascii_lowercase();
            files.insert(name.clone(), bytes);
            Some(json!(name))
        }
    };
    if let ["icons", name] = path[..] {
        // `settings` and `e713` are the same icon.
        let same = parts::glyph(name);
        for section in ["/icons", "/light/icons", "/dark/icons", "/art/devices"] {
            if let Some(obj) = t.pointer_mut(section).and_then(Value::as_object_mut) {
                obj.retain(|k, _| parts::glyph(k) != same);
            }
        }
    }
    for tone in ["light", "dark"] {
        if t[tone].is_object() {
            put(&mut t[tone], &path, None);
        }
    }
    put(&mut t, &path, value);
    save(&t, files, out)?;
    Ok(out.to_owned())
}
/// Packs a manifest with the files it still mentions.
pub(super) fn save(t: &Value, mut files: HashMap<String, Vec<u8>>, out: &Path) -> Result<(), String> {
    files.remove("theme.json");
    let text = serde_json::to_string_pretty(t).map_err(err)?;
    files.retain(|name, _| {
        !(name.starts_with(PREFIX) || name.starts_with("fonts/custom-")) || text.contains(name.as_str())
    });
    let mut names: Vec<_> = files.into_iter().collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    let mut zip = zip::ZipWriter::new(fs::File::create(out).map_err(err)?);
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("theme.json", options).map_err(err)?;
    zip.write_all(text.as_bytes()).map_err(err)?;
    for (name, bytes) in names {
        zip.start_file(name, options).map_err(err)?;
        zip.write_all(&bytes).map_err(err)?;
    }
    zip.finish().map_err(err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_change_copies_and_later_ones_edit_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("themes");
        fs::create_dir_all(&folder).unwrap();
        let shot = dir.path().join("shot.png");
        image::RgbaImage::from_pixel(16, 16, image::Rgba([1, 2, 3, 200])).save(&shot).unwrap();
        let builtin = crate::skin::builtins().into_iter().find(|t| t["id"] == "comic").unwrap();
        let first = change(&folder, &builtin, "windowBackground", Some(&shot), &folder.join("my-theme.windroptheme")).unwrap();
        let t = packs::load(&first).unwrap();
        assert_eq!((&t["id"], &t["editable"]), (&json!("my-theme"), &json!(true)));
        assert_eq!(t["_warnings"], json!([]));
        assert_eq!(t["colors"], builtin["colors"]);
        let name = t["art"]["windowBackground"].as_str().unwrap().to_owned();
        assert!(packs::resources(&first).contains_key(&name));

        let next = dir.path().join("next.windroptheme");
        change(&folder, &t, "hub:done", Some(&shot), &next).unwrap();
        let t = packs::load(&next).unwrap();
        assert_eq!(t["id"], "my-theme");
        assert!(t["art"]["hub"]["done"].is_string());

        let last = dir.path().join("last.windroptheme");
        change(&folder, &t, "windowBackground", None, &last).unwrap();
        let t = packs::load(&last).unwrap();
        assert!(t["art"]["windowBackground"].is_null());
        assert!(!packs::resources(&last).contains_key(&name));
    }
    #[test]
    fn a_single_hub_picture_becomes_the_idle_one() {
        let mut t = json!({"art":{"hub":"cat"}});
        put(&mut t, &["art", "hub", "done"], Some(json!("x")));
        assert_eq!(t["art"]["hub"], json!({"idle":"cat","done":"x"}));
        put(&mut t, &["art", "hub", "idle"], None);
        assert_eq!(t["art"]["hub"], json!({"done":"x"}));
        put(&mut t, &["icons", "e713"], None);
        assert!(t["icons"].is_null());
        for bad in ["", "hub:maybe", "icon:nothing", "../x", "art"] {
            assert!(place(bad).is_none(), "{bad}");
        }
    }
    #[test]
    fn unreadable_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("note.png");
        fs::write(&bad, b"not a picture").unwrap();
        let out = dir.path().join("out.windroptheme");
        let t = json!({"id":"","name":"x"});
        for slot in ["brandMark", "font"] {
            assert!(change(dir.path(), &t, slot, Some(&bad), &out).is_err());
        }
        assert!(!out.exists());
    }
}
