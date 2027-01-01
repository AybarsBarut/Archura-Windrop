// SPDX-License-Identifier: GPL-2.0-only
use std::{env, fs, path::PathBuf};
fn main() {
    let wiki = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../docs/wiki");
    println!("cargo:rerun-if-changed={}", wiki.display());
    let mut pages: Vec<_> = fs::read_dir(wiki)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "md")
                && !p.file_name().unwrap().to_string_lossy().starts_with('_')
        })
        .collect();
    pages.sort();
    let mut out = "const WIKI:&[(&str,&str)]=&[\n".to_string();
    for p in pages {
        let slug = p.file_stem().unwrap().to_str().unwrap();
        out += &format!("({slug:?}, include_str!({p:?})),\n");
    }
    out += "];\n";
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("wiki.rs"),
        out,
    )
    .unwrap();
}
