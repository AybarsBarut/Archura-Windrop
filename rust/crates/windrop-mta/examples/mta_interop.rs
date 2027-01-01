// SPDX-License-Identifier: GPL-2.0-only
fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    #[cfg(debug_assertions)]
    windrop_mta::selftest::interop()?;
    #[cfg(not(debug_assertions))]
    return Err("build the interop example in debug mode".into());
    #[cfg(debug_assertions)]
    Ok(())
}
