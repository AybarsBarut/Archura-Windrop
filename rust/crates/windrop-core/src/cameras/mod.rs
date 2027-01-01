// SPDX-License-Identifier: GPL-2.0-only
//! Local display names only. Never use a match as proof of identity or trust.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path, sync::OnceLock, time::Duration};

const URL: &str =
    "https://raw.githubusercontent.com/AybarsBarut/Archura-Windrop/camera-data/cameras-v1.json";
const LIMIT: usize = 128 * 1024;
const TTL: Duration = Duration::from_secs(24 * 3600);

fn embedded() -> &'static [&'static str] {
    static INDEX: OnceLock<Vec<&'static str>> = OnceLock::new();
    INDEX.get_or_init(|| include_str!("names.txt").lines().collect())
}

fn matches_name<T: AsRef<str>>(names: &[T], name: &str) -> bool {
    names
        .binary_search_by(|entry| {
            entry
                .as_ref()
                .bytes()
                .cmp(name.bytes().map(|b| b.to_ascii_uppercase()))
        })
        .is_ok()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Feed {
    version: u32,
    sha256: String,
    names: String,
}

#[derive(Default)]
pub struct Catalog {
    extra: Vec<String>,
}

impl Catalog {
    pub fn contains(&self, name: &str) -> bool {
        matches_name(embedded(), name) || matches_name(&self.extra, name)
    }

    fn parse(bytes: &[u8]) -> Option<(Self, Feed)> {
        if bytes.len() > LIMIT {
            return None;
        }
        let feed: Feed = serde_json::from_slice(bytes).ok()?;
        if feed.version != 1
            || !feed.names.ends_with('\n')
            || hex::encode(Sha256::digest(feed.names.as_bytes())) != feed.sha256
        {
            return None;
        }
        let mut previous = "";
        let mut extra = Vec::new();
        let mut count = 0;
        for name in feed.names.strip_suffix('\n')?.split('\n') {
            count += 1;
            if count > 4096 || name <= previous || !valid_name(name) {
                return None;
            }
            previous = name;
            if embedded().binary_search(&name).is_err() {
                extra.push(name.to_owned());
            }
        }
        (count >= 1000).then_some((Self { extra }, feed))
    }

    fn cached(path: &Path) -> Option<(Self, Option<Duration>)> {
        let file = File::open(path).ok()?;
        let age = file.metadata().ok()?.modified().ok()?.elapsed().ok();
        let mut data = Vec::new();
        file.take(LIMIT as u64 + 1).read_to_end(&mut data).ok()?;
        Some((Self::parse(&data)?.0, age))
    }

    pub fn load(path: &Path) -> Self {
        Self::cached(path)
            .map(|(catalog, _)| catalog)
            .unwrap_or_default()
    }

    // Called by the existing opt-in update loop. No peer data leaves the client.
    pub async fn refresh(path: &Path) -> Option<Self> {
        if matches!(Self::cached(path), Some((_, Some(age))) if age < TTL) {
            return None;
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?;
        let mut response = client.get(URL).send().await.ok()?;
        if response.status() != reqwest::StatusCode::OK {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > LIMIT - bytes.len() {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        let (catalog, feed) = Self::parse(&bytes)?;
        crate::persistence::save_json(path, &feed).ok()?;
        Some(catalog)
    }
}

fn valid_name(name: &str) -> bool {
    let Some((make, model)) = name.split_once(' ') else {
        return false;
    };
    if model.is_empty()
        || model.trim() != model
        || name.len() > 96
        || !name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || " α.*/+-".contains(c))
        || [
            "PHONE", "GALAXY", "IPAD", "PIXEL", "XPERIA", "ANDROID", "TABLET", "MOBILE",
        ]
        .iter()
        .any(|token| name.contains(*token))
    {
        return false;
    }
    match make {
        "GR" => matches!(model, "III" | "IIIX" | "IV"),
        "SAMSUNG" => ["EX", "GX", "HZ", "NX", "PRO815", "S85", "TL", "WB"]
            .iter()
            .any(|prefix| model.starts_with(*prefix)),
        "PANASONIC" if model.starts_with("DMC-CM1") => false,
        "AGFA" | "AGFAPHOTO" | "BLACKMAGIC" | "CANON" | "CASIO" | "CONTAX" | "DJI" | "EPSON"
        | "FUJIFILM" | "GITUP" | "GOPRO" | "HASSELBLAD" | "KODAK" | "LEICA" | "LUMIX"
        | "MAMIYA" | "MINOLTA" | "NIKON" | "OLYMPUS" | "OM" | "PANASONIC" | "PENTAX"
        | "PHASEONE" | "RICOH" | "SIGMA" | "SONY" | "ZEISS" | "ZENIT" => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(names: String) -> Vec<u8> {
        serde_json::to_vec(&Feed {
            version: 1,
            sha256: hex::encode(Sha256::digest(names.as_bytes())),
            names,
        })
        .unwrap()
    }

    #[test]
    fn camera_cache_extends_embedded_and_falls_back_offline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cameras-v1.json");
        let mut rows = embedded().to_vec();
        rows.push("NIKON Z TEST");
        rows.sort_unstable();
        let data = feed(rows.join("\n") + "\n");
        let (catalog, doc) = Catalog::parse(&data).unwrap();
        assert!(catalog.contains("Nikon Z Test"));
        assert!(!catalog.contains("Nikon Z Test Phone"));
        crate::persistence::save_json(&path, &doc).unwrap();
        assert!(Catalog::load(&path).contains("NIKON Z TEST"));
        std::fs::write(&path, b"broken").unwrap();
        let fallback = Catalog::load(&path);
        assert!(!fallback.contains("NIKON Z TEST"));
        assert!(fallback.contains("Ricoh GR IIIx"));
    }

    #[test]
    fn camera_feed_rejects_invalid_data_and_mobile_devices() {
        let names = embedded().join("\n") + "\n";
        let bytes = feed(names.clone());
        let mut bad: Feed = serde_json::from_slice(&bytes).unwrap();
        bad.sha256.clear();
        assert!(Catalog::parse(&serde_json::to_vec(&bad).unwrap()).is_none());
        assert!(Catalog::parse(&feed(names.clone() + "ZENIT Z\nZENIT Z\n")).is_none());
        assert!(Catalog::parse(&feed("NIKON ZR\n".into())).is_none());
        assert!(Catalog::parse(&vec![0; LIMIT + 1]).is_none());
        for invalid in [
            "APPLE IPHONE 15",
            "SONY XPERIA 1",
            "SAMSUNG SM-S928B",
            "SAMSUNG GALAXY S24",
            "GOOGLE PIXEL 8",
            "PANASONIC DMC-CM1",
            "GR TEST",
            "NIKON \0",
        ] {
            assert!(!valid_name(invalid), "{invalid}");
        }
    }

    #[test]
    fn camera_names_are_sorted_unique_and_match_only_complete_names() {
        let catalog = Catalog::default();
        let names = embedded();
        assert!(names.windows(2).all(|pair| pair[0] < pair[1]));
        for &name in names {
            assert!(!name.is_empty() && name.trim() == name);
            assert!(catalog.contains(&name.to_ascii_lowercase()), "{name}");
        }
        for name in [
            "Nikon Z6III",
            "Canon EOS R5 Mark II",
            "Sony ILCE-7M4",
            "Sony α7R V",
            "FUJIFILM X100VI",
            "Lumix S5 II",
            "Leica Q3",
            "OM SYSTEM OM-1 Mark II",
            "Hasselblad X2D 100C",
            "RICOH GR IV HDF",
        ] {
            assert!(catalog.contains(name), "{name}");
        }
        for name in [
            "",
            "Z8",
            "A7",
            "X100",
            "Nikon",
            "Nikon Z",
            "Ricoh GR IV Studio",
            "My Canon EOS R5",
            "Canon EOS R5 ",
            "Apple iPhone 13",
            "Sony Xperia 1 IV",
            "Samsung Galaxy S23 Ultra",
            "Google Pixel 8 Pro",
            "LAPTOP-WINDROP",
        ] {
            assert!(!catalog.contains(name), "{name}");
        }
    }
}
