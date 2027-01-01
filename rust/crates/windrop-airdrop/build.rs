// SPDX-License-Identifier: GPL-2.0-only
// Bluetooth activation uses COM both directly and through windows-core.
// Resolve those imports only if the beacon is actually started.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=windrop-airdrop=/DELAYLOAD:ole32.dll");
        println!("cargo:rustc-link-arg-bin=windrop-airdrop=delayimp.lib");
    }
}
