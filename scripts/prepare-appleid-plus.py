#!/usr/bin/env python3
"""Prepare an isolated Apple ID Plus helper; never replaces the installed appleid.exe.

Usage: python scripts/prepare-appleid-plus.py third_party/WirDrop <new-output-dir>
The input must be the pristine WirDrop revision pinned by fetch-deps.ps1.
"""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f"upstream patch anchor changed: {old[:70]!r}")
    return text.replace(old, new, 1)


def prepare(source, destination):
    root = Path(__file__).resolve().parent.parent
    source = source.resolve()
    destination = destination.resolve()
    if destination.exists():
        raise ValueError("output directory already exists; choose a new directory")
    crate = destination / "crates" / "appleid"
    certificate = Path("vendor/owly-airdrop/src/proto/apple_root_ca.der")
    if not (source / certificate).is_file():
        raise ValueError("pinned source is missing the bundled Apple root certificate")
    shutil.copytree(source / "crates" / "appleid", crate)
    anisette = destination / "crates" / "appleid-anisette"
    shutil.copytree(source / "crates" / "appleid-anisette", anisette)
    anisette_manifest = anisette / "Cargo.toml"
    anisette_manifest.write_text(
        anisette_manifest.read_text(encoding="utf-8")
        + "\n# Build independently of WirDrop's other crates.\n[workspace]\n",
        encoding="utf-8",
    )
    (destination / certificate).parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source / certificate, destination / certificate)
    # Apply the same production fixes to the isolated copy, not to third_party.
    subprocess.run([sys.executable, str(root / "scripts" / "patch-appleid.py"), str(destination)], check=True)
    path = crate / "src" / "gsa.rs"
    text = path.read_text(encoding="utf-8")
    start = "    match next {\n        Next::Nothing => return Ok(session),"
    if text.count(start) != 1:
        raise ValueError("sign-in second-factor anchor changed")
    first = text.index(start)
    end_marker = "    // 코드가 확인된 상태로 한 번 더."
    last = text.index(end_marker, first)
    text = text[:first] + '''    let mut fido_verified = false;
    match next {
        Next::Nothing => return Ok(session),
        next => {
            let headers = code_headers(&session, anisette)?;
            match windrop_appleid_fido::fetch_web_challenge(
                &headers,
                crate::http::APPLE_ROOT_CA,
                crate::status,
            )
            .await
            {
                Ok(challenge) => {
                    let assertion = crate::webview_fido::run_webview_ceremony(challenge.clone())
                        .map_err(|e| format!("Apple ID Plus second factor failed: {e}"))?;
                    windrop_appleid_fido::submit_web_assertion(
                        &headers,
                        crate::http::APPLE_ROOT_CA,
                        &challenge,
                        &assertion,
                        crate::status,
                    )
                    .await
                    .map_err(|e| format!("Apple ID Plus second factor failed: {e:?}"))?;
                    fido_verified = true;
                }
                Err(e) if windrop_appleid_fido::is_no_security_key(&e) => {
                    // Non-FIDO account: keep the standard appleid verification flow.
                    match next {
                        Next::DeviceCode => {
                            let sent = push_code(&session, anisette).await;
                            validate_code(&session, anisette, &code(sent)).await?;
                        }
                        Next::TextCode => {
                            match text_code(&session, anisette).await {
                                Ok(phone) => verify_text_code(&session, anisette, phone, &code(true)).await?,
                                Err(e) => {
                                    say!("{e}; asking the account's devices for a code instead");
                                    let sent = push_code(&session, anisette).await;
                                    validate_code(&session, anisette, &code(sent)).await?;
                                }
                            }
                        }
                        Next::Nothing => unreachable!(),
                    }
                }
                Err(e) => return Err(format!("Apple ID Plus second factor failed: {e:?}")),
            }
        }
    }
''' + text[last:]
    text = replace_once(text, "            Ok((session, _)) => return Ok(session),", '''            Ok((session, next)) => {
                if fido_verified && (next != Next::Nothing || session.pet().is_none()) {
                    return Err("Apple ID Plus second factor failed: SRP still requires authentication or returned no PET".into());
                }
                return Ok(session);
            },''')
    # One SMS request at most per sign-in attempt. Retrying another address can
    # send a second message; if this request fails, fall back to a device code.
    text = replace_once(
        text,
        '''    // windrop: text code address (#421)
    let mut refused = String::new();
    let mut texted = false;
    for url in [format!("{AUTH}/verify/phone"), format!("{AUTH}/verify/phone/")] {
        let status = request(reqwest::Method::PUT, &url, &headers)
            .header("Accept", "application/json")
            .json(&serde_json::json!({ "phoneNumber": { "id": phone }, "mode": "sms" }))
            .send()
            .await
            .map_err(|e| e.to_string())?
            .status();
        if status.is_success() {
            texted = true;
            break;
        }
        refused = format!("Apple didn't text a verification code (HTTP {status})");
        if !matches!(status.as_u16(), 404 | 405) {
            break;
        }
    }
    if !texted {
        return Err(refused);
    }
''',
        '''    // Apple ID Plus: one SMS request per sign-in attempt.
    let response = request(reqwest::Method::PUT, &format!("{AUTH}/verify/phone"), &headers)
        .header("Accept", "application/json")
        .json(&serde_json::json!({ "phoneNumber": { "id": phone }, "mode": "sms" }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = response.status();
    crate::log_line(&format!("text code request: HTTP {status}"));
    if !status.is_success() {
        return Err(format!("Apple didn't text a verification code (HTTP {status})"));
    }
''',
    )
    # Match the Windows iCloud 15 client profile captured from the official
    # iCloud client; keep the password round and FIDO verification on it.
    text = replace_once(
        text,
        'pub const AGENT: &str = "akd/1.0 CFNetwork/3860.100.1 Darwin/25.7.0";',
        'pub const AGENT: &str = "akd/1.0 CFNetwork/978.0.7 Darwin/18.7.0";',
    )
    text = replace_once(
        text,
        'pub const CLIENT_INFO: &str = "<PC> <Windows;10.0.26100;> <com.apple.AuthKit/1 (com.apple.iCloud/7.21)>";',
        'pub const CLIENT_INFO: &str = "<PC> <Windows;11 (26100);26100> <com.apple.AuthKitWin/7.3 (com.apple.iCloud/15.11)>";',
    )
    # ipatool sends anisette in BOTH the HTTP headers and the CPD plist. Reuse
    # the same CPD snapshot, never generate a second OTP or forward arbitrary keys.
    text = replace_once(text,
        "async fn call(request: Dictionary) -> Result<Dictionary, Fault> {",
        "async fn call(request: Dictionary) -> Result<Dictionary, Fault> {\n    let cpd_headers = gsa_anisette_headers(&request)?;")
    text = replace_once(text, ".post(SERVICE)\n", ".post(SERVICE)\n        .headers(cpd_headers.clone())\n")
    text += '''
// Apple ID Plus: mirror the current CPD snapshot into bounded HTTP headers.
fn gsa_anisette_headers(request: &Dictionary) -> Result<reqwest::header::HeaderMap, Fault> {
    let cpd = request.get("cpd").and_then(Value::as_dictionary)
        .ok_or_else(|| Fault::Other("missing GSA client data".into()))?;
    let mut headers = reqwest::header::HeaderMap::new();
    for name in ["X-Apple-I-MD", "X-Apple-I-MD-M", "X-Apple-I-MD-RINFO",
        "X-Apple-I-MD-LU", "X-Apple-I-Client-Time", "X-Apple-I-TimeZone",
        "X-Apple-Locale", "X-Mme-Device-Id", "X-Apple-I-SRL-NO"] {
        if let Some(value) = cpd.get(name).and_then(Value::as_string) {
            if value.len() > 8192 || value.bytes().any(|b| matches!(b, 0 | 10 | 13)) {
                return Err(Fault::Other("invalid GSA anisette header".into()));
            }
            headers.insert(reqwest::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| Fault::Other("invalid GSA header name".into()))?,
                reqwest::header::HeaderValue::from_str(value)
                    .map_err(|_| Fault::Other("invalid GSA header value".into()))?);
        }
    }
    Ok(headers)
}
#[cfg(test)]
mod plus_headers_tests {
    use super::*;
    #[test]
    fn copies_only_anisette_without_changing_snapshot() {
        let mut cpd = Dictionary::new();
        cpd.insert("X-Apple-I-MD".into(), "synthetic-otp".into());
        cpd.insert("X-Mme-Device-Id".into(), "synthetic-device".into());
        cpd.insert("password".into(), "not-a-header".into());
        cpd.insert("Authorization".into(), "not-a-header".into());
        let mut request = Dictionary::new();
        request.insert("cpd".into(), Value::Dictionary(cpd));
        let headers = gsa_anisette_headers(&request).unwrap();
        assert_eq!(headers.len(), 2);
        assert_eq!(headers["X-Apple-I-MD"], "synthetic-otp");
        assert_eq!(headers["X-Mme-Device-Id"], "synthetic-device");
    }
    #[test]
    fn rejects_header_injection_and_oversize() {
        for value in ["bad\\r\\nHeader: injected".to_string(), "x".repeat(8193)] {
            let mut cpd = Dictionary::new();
            cpd.insert("X-Apple-I-MD".into(), value.into());
            let mut request = Dictionary::new();
            request.insert("cpd".into(), Value::Dictionary(cpd));
            assert!(gsa_anisette_headers(&request).is_err());
        }
        assert!(gsa_anisette_headers(&Dictionary::new()).is_err());
    }
}
'''
    # Diagnostic observer only: retain the existing check/error semantics.
    shutil.copy2(root / "plugins" / "apple-id-plus" / "helper" / "gsa_diagnostics.rs",
                 crate / "src" / "gsa_diagnostics.rs")
    shutil.copy2(root / "plugins" / "apple-id-plus" / "helper" / "webview_fido.rs",
                 crate / "src" / "webview_fido.rs")
    text = replace_once(text, "    check(&response)?;",
        "    if crate::JSON.load(std::sync::atomic::Ordering::Relaxed) {\n"
        "        crate::event(crate::gsa_diagnostics::summarize(&response, status.as_u16()));\n"
        "    }\n    check(&response)?;")
    text = replace_once(text, '("7.21", CLIENT_INFO)', '("15.11", CLIENT_INFO)')
    path.write_text(text, encoding="utf-8")
    http = crate / "src" / "http.rs"
    http.write_text(replace_once(http.read_text(encoding="utf-8"),
        "const APPLE_ROOT_CA:", "pub(crate) const APPLE_ROOT_CA:"), encoding="utf-8")
    main = crate / "src" / "main.rs"
    text = main.read_text(encoding="utf-8")
    text = replace_once(text, "mod gsa;", "mod gsa;\nmod gsa_diagnostics;\nmod webview_fido;\nmod tpm_identity;")
    text = replace_once(text, 'pub fn log_line(line: &str) {', '''static MIGRATION_LOG: std::sync::OnceLock<std::sync::Mutex<std::fs::File>> = std::sync::OnceLock::new();

pub fn log_line(line: &str) {
    if let Some(file) = MIGRATION_LOG.get() {
        if let Ok(mut file) = file.lock() {
            let _ = writeln!(file, "{} {line}", anisette::utc_now());
        }
        return;
    }''')
    text = replace_once(text, "    let _ = std::fs::create_dir_all(&out);", '''    if std::env::args().nth(1).as_deref() == Some("--migrate-tpm") {
        let log = tpm_identity::migration_log_path(&out).and_then(|path| {
            std::fs::OpenOptions::new().create(true).append(true).open(path)
                .map_err(|err| format!("Could not open TPM migration log: {err}"))
        });
        match log {
            Ok(file) => { let _ = MIGRATION_LOG.set(std::sync::Mutex::new(file)); }
            Err(err) => { eprintln!("{err}"); std::process::exit(1); }
        }
        log_line("TPM migration: started");
        if !plus_flag("APPLEID_PLUS_NO_HEADER_FALLBACK") {
            load_client_info(&out.with_file_name("appleid"));
        }
        let mut request = read_request();
        let password = request.as_object_mut().and_then(|obj| obj.remove("appPassword"));
        let password = match password {
            Some(Value::String(value)) => Some(zeroize::Zeroizing::new(value)),
            _ => None,
        };
        let code = match tpm_identity::migrate(&out, password.as_deref().map(String::as_str), async |staging| refresh(staging).await).await {
            Ok(()) => { log_line("TPM migration: published protected profile"); 0 }
            Err(err) => { log_line(&format!("TPM migration: failed: {err}")); eprintln!("{err}"); 1 }
        };
        std::process::exit(code);
    }
    if let Err(err) = tpm_identity::check_profile(&out) {
        eprintln!("{err}");
        std::process::exit(1);
    }
    let _ = std::fs::create_dir_all(&out);''')
    text = replace_once(text, "                    let retryable = e.contains(\"-27952\")", '''                    if e.starts_with("Apple ID Plus second factor failed:") {
                        return Err(e);
                    }
                    let retryable = e.contains("-27952")''')
    text = replace_once(text, '    load_client_info(&out);', '''    if !plus_flag("APPLEID_PLUS_NO_HEADER_FALLBACK") {
        load_client_info(&out);
    }''')
    text = replace_once(text, 'if retryable && idx + 1 < gsa::CLIENT_PROFILES.len()',
        'if !plus_flag("APPLEID_PLUS_NO_HEADER_FALLBACK") && retryable && idx + 1 < gsa::CLIENT_PROFILES.len()')
    text = replace_once(text, '        Some("--contacts") => match', '''        Some("--contacts-app-password") if plus_flag("APPLEID_PLUS_APP_PASSWORD_CONTACTS") => {
            let input = read_request();
            match contacts::sync_app_password(&out, &input).await {
                Ok(_) => 0,
                Err(e) => { say!("contacts not read: {e}"); 1 }
            }
        }
        Some("--contacts") if !plus_flag("APPLEID_PLUS_APP_PASSWORD_CONTACTS") => match''')
    start = text.index('    match session.pet() {')
    end = text.index('    save_session(out, &session)?;', start)
    text = text[:start] + '    if !plus_flag("APPLEID_PLUS_APP_PASSWORD_CONTACTS") {\n' + ''.join(
        '    ' + line for line in text[start:end].splitlines(keepends=True)
    ) + '    }\n' + text[end:]
    text = replace_once(text, '    if let Err(e) = contacts::sync(out).await {',
        '    if !plus_flag("APPLEID_PLUS_APP_PASSWORD_CONTACTS")\n        && let Err(e) = contacts::sync(out).await {')
    text += '''\nfn plus_flag(name: &str) -> bool {
    std::env::var(name).as_deref() == Ok("1")
}
'''
    main.write_text(text, encoding="utf-8")
    patch_contacts(root, crate / "src" / "contacts.rs")
    manifest = crate / "Cargo.toml"
    text = manifest.read_text(encoding="utf-8")
    text = replace_once(text, 'name = "wirdrop-appleid"', 'name = "windrop-appleid-plus-prototype"')
    text = replace_once(text, 'name = "appleid"', 'name = "appleid-plus"')
    auth_dir = (root / "plugins" / "apple-id-plus" / "auth").resolve()
    if sys.platform.startswith("cygwin"):
        auth_path = subprocess.check_output(["cygpath", "-w", str(auth_dir)], text=True).strip()
    else:
        auth_path = str(auth_dir)
    auth = json.dumps(auth_path.replace("\\", "/"))
    tpm_dir = (root / "rust" / "crates" / "windrop-appleid-tpm").resolve()
    tpm_path = subprocess.check_output(["cygpath", "-w", str(tpm_dir)], text=True).strip() if sys.platform.startswith("cygwin") else str(tpm_dir)
    tpm = json.dumps(tpm_path.replace("\\", "/"))
    text = replace_once(text, "[dependencies]\n", f"[dependencies]\nwindrop-appleid-fido = {{ path = {auth} }}\nwindrop-appleid-tpm = {{ path = {tpm} }}\ntempfile = \"3\"\nzeroize = \"1\"\nwry = \"0.55.1\"\ntao = \"0.35.3\"\nhttp = \"1\"\n")
    text += '\n[dev-dependencies]\nrcgen = { version = "0.13", features = ["x509-parser"] }\n'
    text += "\n# Build independently of WirDrop's other crates.\n[workspace]\n"
    manifest.write_text(text, encoding="utf-8")
    aidc_path = crate / "src" / "aidc.rs"
    aidc_text = aidc_path.read_text(encoding="utf-8")
    aidc_text = replace_once(aidc_text,
        '.header("User-Agent", AGENT)',
        '.header("User-Agent", crate::gsa::agent())')
    aidc_text = replace_once(aidc_text,
        '.header("X-MMe-Client-Info", CLIENT_INFO)',
        '.header("X-MMe-Client-Info", crate::gsa::client_info())')
    aidc_text = '\n'.join(line for line in aidc_text.split('\n')
        if not line.startswith(('const AGENT: &str =', 'const CLIENT_INFO: &str =')))
    # Only the isolated Plus copy unwraps CMS. Keep the standard helper's
    # upstream record parsing and its original stored CMS unchanged.
    aidc_text = replace_once(aidc_text, "use std::path::Path;",
        'mod aidv_cms { include!("aidv_cms.rs"); }\n\nuse std::path::Path;')
    aidc_text = replace_once(aidc_text, 'record_hashes(&record)?',
        'record_hashes(&aidv_cms::content(&record)?)?')
    aidc_text = replace_once(aidc_text, 'let hashes = record_hashes(record)?;',
        'let hashes = record_hashes(&aidv_cms::content(record)?)?;')
    aidc_text = replace_once(aidc_text,
        'let record = record_plist(&std::fs::read(dir.join("validation_record.cms")).map_err(|e| e.to_string())?)?;',
        'let cms = std::fs::read(dir.join("validation_record.cms")).map_err(|e| e.to_string())?;\n    let record = record_plist(&aidv_cms::content(&cms)?)?;')
    shutil.copy2(root / "scripts" / "patches" / "aidv-cms.rs",
                 crate / "src" / "aidv_cms.rs")
    aidc_text = replace_once(aidc_text, '        let (key, csr) = key_and_request()?;', '''        if crate::tpm_identity::enabled() { crate::log_line("TPM AirDrop: creating signing key and CSR"); }
        let (mut key, csr) = crate::tpm_identity::Enrollment::prepare(key_and_request)?;
        if crate::tpm_identity::enabled() { crate::log_line("TPM AirDrop: CSR ready, requesting Apple certificate"); }''')
    aidc_text = replace_once(aidc_text, '''        write_identity(dir, &key, &certificate, &intermediate, &record)?;
        write_status(dir, model)?;''', '''        key.commit(dir, &certificate, |key, target| {
            write_identity(target, key, &certificate, &intermediate, &record)?;
            write_status(target, model)?;
            Ok(())
        })?;''')
    aidc_text = replace_once(aidc_text, 'fn write_identity(dir: &Path, key: &[u8],',
        'fn write_identity(dir: &Path, key: &crate::tpm_identity::Enrollment,')
    aidc_text = replace_once(aidc_text, '    put(dir, "key.pk8.der", key)?;',
        '    let (key_file, key_data) = key.key_file();\n    put(dir, key_file, key_data)?;')
    aidc_path.write_text(aidc_text, encoding="utf-8")
    secret = crate / "src" / "secret.rs"
    secret_text = secret.read_text(encoding="utf-8")
    for signature, route in [
        ('pub fn write(path: &Path, data: &[u8]) -> Result<(), String> {', 'write_secret(path, data)'),
        ('pub fn read(path: &Path) -> Result<Vec<u8>, String> {', 'read_secret(path)'),
    ]:
        secret_text = replace_once(secret_text, signature, signature +
            f'\n    if crate::tpm_identity::enabled() {{\n        return crate::tpm_identity::{route};\n    }}')
    secret_text = replace_once(secret_text, '    let mut out = MAGIC.to_vec();', '''    write_legacy(path, data)
}

fn write_legacy(path: &Path, data: &[u8]) -> Result<(), String> {
    let mut out = MAGIC.to_vec();''')
    secret_text += '''
#[cfg(test)]
pub(crate) fn write_legacy_fixture(path: &Path, data: &[u8]) -> Result<(), String> {
    write_legacy(path, data)
}
'''
    secret_text = replace_once(secret_text, '    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;', '''    read_legacy(path)
}

pub(crate) fn read_legacy(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let cap = 1024 * 1024 + 8192;
    std::fs::File::open(path).and_then(|file| file.take(cap).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 == cap { return Err("legacy credential exceeds the size limit".into()); }''')
    secret.write_text(secret_text, encoding="utf-8")
    shutil.copy2(root / "plugins" / "apple-id-plus" / "helper" / "tpm_identity.rs",
                 crate / "src" / "tpm_identity.rs")
    print(f"Prepared isolated FIDO helper: {manifest}")
    print(f"Prepared 32-bit anisette helper: {anisette_manifest}")
    print("Build both, then copy appleid-anisette.exe next to appleid-plus.exe:")
    print("  rustup target add i686-pc-windows-msvc")
    print(f"  cargo build --manifest-path {crate / 'Cargo.toml'} --ignore-rust-version")
    print(f"  cargo build --manifest-path {anisette_manifest} --target i686-pc-windows-msvc --ignore-rust-version")
    print("  copy crates/appleid-anisette/target/i686-pc-windows-msvc/debug/appleid-anisette.exe next to appleid-plus.exe")
    print("Not installed. No account requests have been made.")


def patch_contacts(root, path):
    text = path.read_text(encoding="utf-8")
    text = replace_once(text, '    let pair = b64(&format!("{dsid}:{token}"));', '''    let pair = b64(&format!("{dsid}:{token}"));
    read_address_books(&[
        format!("X-MobileMe-AuthToken {pair}"), format!("Basic {pair}")
    ], Some(dsid)).await
}

async fn read_address_books(auths: &[String], dsid: Option<&str>)
    -> Result<(usize, Vec<(bool, String)>, Option<String>), String>
{
    let app_password = dsid.is_none();''')
    for method, count in [('PROPFIND', 3), ('REPORT', 1)]:
        old = f'dav("{method}",'
        if text.count(old) != count:
            raise ValueError(f'CardDAV {method} call sites moved')
        text = text.replace(old, f'contacts_dav(app_password, "{method}",')
    text = replace_once(text, '    for auth in [format!("X-MobileMe-AuthToken {pair}"), format!("Basic {pair}")] {',
        '    for auth in auths {')
    text = replace_once(text, 'let (status, xml) = contacts_dav(app_password, "PROPFIND", &format!("{CARDDAV}/")',
        'let (status, xml, origin) = contacts_dav(app_password, "PROPFIND", &format!("{CARDDAV}/")')
    text = replace_once(text, '            chosen = Some((auth, principal.unwrap_or_else(|| format!("/{dsid}/principal/"))));', '''            let principal = principal.or_else(|| dsid.map(|id| format!("/{id}/principal/")))
                .ok_or("CardDAV did not return an account principal")?;
            chosen = Some((auth, resolve_href(app_password, &origin, &principal)?));''')
    text = replace_once(text, '    let principal_url = absolute(CARDDAV, &principal);\n    let (status, xml) = contacts_dav(app_password, "PROPFIND", &principal_url',
        '    let (status, xml, principal_url) = contacts_dav(app_password, "PROPFIND", &principal')
    text = replace_once(text, '.and_then(|h| elements(h, "href").first().map(|s| absolute(&principal_url, s)));',
        '.and_then(|h| elements(h, "href").first().copied())\n        .map(|s| resolve_href(app_password, &principal_url, s)).transpose()?;')
    text = replace_once(text, '    let (status, xml) = contacts_dav(app_password, "PROPFIND", &home,',
        '    let (status, xml, home) = contacts_dav(app_password, "PROPFIND", &home,')
    text = replace_once(text, '.filter_map(|r| elements(r, "href").first().map(|h| absolute(&home, h)))\n        .collect();',
        '.filter_map(|r| elements(r, "href").first().copied())\n        .map(|h| resolve_href(app_password, &home, h))\n        .collect::<Result<_, _>>()?;')
    text = replace_once(text, '        let (status, xml) = contacts_dav(app_password, "REPORT",',
        '        let (status, xml, _) = contacts_dav(app_password, "REPORT",')
    text = replace_once(text, '        for card in elements(&xml, "address-data") {', '''        if app_password && elements(&xml, "response").iter().any(|r| elements(r, "address-data").is_empty()) {
            return Err("CardDAV returned an incomplete address book".into());
        }
        for card in elements(&xml, "address-data") {''')
    # A partial result must never overwrite the previous address book in app-password mode.
    text = replace_once(text, '        if status != 207 {\n            say!("address book read failed:',
        '        if status != 207 {\n            if app_password { return Err(format!("CardDAV address book failed (HTTP {status})")); }\n            say!("address book read failed:')
    for label in ['let name = elements', 'let books: Vec<String>']:
        text = replace_once(text, f'    {label}',
            f'    if app_password && status != 207 {{ return Err(format!("CardDAV discovery failed (HTTP {{status}})")); }}\n    {label}')
    text = replace_once(text, '    say!("account name from iCloud:', '''    store_contacts(out, cards, ids, name)
}

fn store_contacts(out: &Path, cards: usize, ids: Vec<(bool, String)>, name: Option<String>) -> Result<String, String> {
    say!("account name from iCloud:''')
    text = replace_once(text, '    crate::name::save(out, name.as_deref(), None, true);\n', '')
    text = replace_once(text, '    std::fs::write(dir.join(HASHES_FILE), body.join("\\n")).map_err(|e| e.to_string())?;', '''    use std::io::Write;
    let temporary = dir.join(format!(".{HASHES_FILE}.{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true)
        .open(&temporary).map_err(|e| e.to_string())?;
    let result = file.write_all(body.join("\\n").as_bytes());
    drop(file);
    let result = result.and_then(|()| std::fs::rename(&temporary, dir.join(HASHES_FILE)));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&temporary);
        return Err(e.to_string());
    }
    crate::name::save(out, name.as_deref(), None, true);''')
    text += (root / "plugins" / "apple-id-plus" / "helper" / "app_password_contacts.rs").read_text(encoding="utf-8")
    path.write_text(text, encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    try:
        prepare(args.source, args.destination)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
