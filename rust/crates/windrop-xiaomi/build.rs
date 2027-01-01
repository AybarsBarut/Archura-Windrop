// SPDX-License-Identifier: GPL-2.0-only
fn main() -> std::io::Result<()> {
    let dir = std::path::Path::new("../../../app/protocols/xiaomi");
    let schema = ["auth.proto", "lyra.proto", "features.proto"].map(|p| dir.join(p));
    println!("cargo:rerun-if-changed={}", dir.display());
    prost_build::Config::new()
        .protoc_executable(protoc_bin_vendored::protoc_bin_path().expect("protoc"))
        .compile_protos(&schema, &[dir])
}
