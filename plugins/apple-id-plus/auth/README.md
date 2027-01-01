# Apple ID Plus FIDO library

The standalone Rust library implements GSA security-key challenge parsing,
WebView2/FIDO assertion collection on the real `gsa.apple.com` origin, and
bounded HTTPS verification. The user triggers WebAuthn with an explicit button
click; the PIN or key touch is handled by the browser/OS credential UI, never by
windrop. A genuine FIDO failure does not downgrade; accounts whose session has
no security-key challenge fall back to the standard device/SMS verification-code
flow. The built-in `appleidplus` account module uses this helper when explicitly
enabled; the standard Apple ID helper remains the default.

`../../../scripts/prepare-appleid-plus.py` copies the pinned WirDrop appleid
crate into a **new external directory**, applies windrop's existing fixes, adds
this library, and names the result `appleid-plus.exe`. It refuses to overwrite an
existing output directory. It does not modify the production helper or install
anything. After second-factor verification it repeats SRP and requires no further
authentication plus a PET before proceeding to the existing AirDrop token,
certificate and contacts flow. Successful HTTP verification alone is not login.

## Build and offline checks

From the repository root, in an MSVC-enabled shell:

```text
cargo test --manifest-path plugins/apple-id-plus/auth/Cargo.toml --locked
python scripts/prepare-appleid-plus.py third_party/WirDrop ../windrop-appleid-plus-test
rustup target add i686-pc-windows-msvc
cargo test --manifest-path ../windrop-appleid-plus-test/crates/appleid/Cargo.toml --ignore-rust-version
cargo build --manifest-path ../windrop-appleid-plus-test/crates/appleid/Cargo.toml --ignore-rust-version
cargo build --manifest-path ../windrop-appleid-plus-test/crates/appleid-anisette/Cargo.toml --target i686-pc-windows-msvc --ignore-rust-version
copy ..\windrop-appleid-plus-test\crates\appleid-anisette\target\i686-pc-windows-msvc\debug\appleid-anisette.exe ..\windrop-appleid-plus-test\crates\appleid\target\debug\
```

The helper needs the 32-bit `appleid-anisette.exe` next to `appleid-plus.exe`
(`anisette.rs` looks it up beside `current_exe()`).

The source must be pristine WirDrop revision
`7c5308ca7fb9ee3d375e4c4ca93f7f9d6a7542a6` from `scripts/fetch-deps.ps1`.
The generated helper retains WirDrop's declared Rust 1.95 requirement. Local
experimental checks used Rust 1.92 with `--ignore-rust-version`; that is **not**
a supported-toolchain release validation, and no global toolchain was changed.

Offline results so far: library 22 passed, 1 ignored; generated helper tests pass
with the existing phone-country-code test ignored by windrop's patch. Real-account
FIDO login and AirDrop certificate issuance were verified in the isolated prototype;
core UI end-to-end verification is still pending.

## Interactive validation

Use either interactive input:

```text
scripts/test-appleid-plus.ps1 -Helper <absolute-path-to-appleid-plus.exe>
```

or a local config file outside Git:

```powershell
scripts/test-appleid-plus.ps1 -Config "$env:LOCALAPPDATA\Windrop\AppleIdPlusTests\config.json"
```

The config contains `helper`, `email`, `password`, `armed`, and `stop_at_code`.
Set `stop_at_code` to `true` to stop after the helper reports `need_code` without
submitting a code; set it to `false` to enter the code locally and continue.
The script sends credentials over the child's stdin and uses a fresh directory
beneath `%LOCALAPPDATA%\Windrop\AppleIdPlusTests`. Nothing is imported into the
core account. The helper may download Apple's legacy iCloud components for
anisette on first sign-in; existing download hash checks remain. Do not run it
with a copied session or with the core account directory as output. Do not share
passwords, PINs, cookies, session files, or recovery keys.

## Protocol source and license

Ported/adapted from the protocol and validation logic in
[fdkevin0/ipatool](https://github.com/fdkevin0/ipatool/blob/8f2c2d4838e695678e8d415699d2f4d0d4c541a2/internal/securitykey/securitykey.go),
branch `feat/security-key-login`, commit `8f2c2d4838e695678e8d415699d2f4d0d4c541a2`.
The Windows backend is new. This does not replace GSA or prove ADP-specific
account behavior beyond the locally verified FIDO flow. Upstream's MIT notice is
retained below.

MIT License

Copyright (c) 2021 Majd Alfhaily

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
