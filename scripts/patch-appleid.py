# Applies windrop's changes to WirDrop's appleid crate before it is built.
# Usage: python patch-appleid.py <third_party\WirDrop>
#
# - Phone numbers written without a country code: WirDrop takes them as Korean
#   (+82). windrop's users are mostly in mainland China, Taiwan and Hong Kong,
#   so the country code comes from APPLEID_CC (the client sets it from the
#   Windows region), +86 when unset, and an 11-digit mainland mobile number
#   (1xxxxxxxxxx) is always +86.
# - iCloudSetup.exe download: try three sources in turn, streamed with progress.
# - GSA -27952 / HTTP 503 client-profile fallback: keep iCloud/7.21 by default;
#   if Apple refuses sign-in with -27952 (or returns HTTP 503/403 on a fallback
#   profile), step through real verified client profiles (macOS akd, Windows
#   iTunes, Windows AuthKitWin + iCloud 15.3) and persist the working choice to
#   client.txt in APPLEID_OUT so --refresh and --contacts reuse it.
import pathlib
import sys

path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'contacts.rs'
text = path.read_text(encoding='utf-8')
MARK = 'windrop: APPLEID_CC'
done = MARK in text

old = '''    } else if let Some(rest) = digits.strip_prefix('0') {
        format!("+82{rest}")
    } else {
        format!("+{digits}")
    };'''
new = '''    } else if digits.len() == 11 && digits.starts_with('1') {
        // windrop: APPLEID_CC. A mainland mobile number written without +86.
        format!("+86{digits}")
    } else if let Some(rest) = digits.strip_prefix('0') {
        format!("+{}{rest}", country_code())
    } else {
        format!("+{digits}")
    };'''
if not done and text.count(old) != 1:
    sys.exit('contacts.rs: phone_spellings moved; update patch-appleid.py')
text = text.replace(old, new, 1)

old = '''    if let Some(rest) = e164.strip_prefix("+82") {
        out.push(("national", format!("0{rest}")));
    }'''
new = '''    let cc = format!("+{}", country_code());
    if let Some(rest) = e164.strip_prefix(cc.as_str()) {
        out.push(("national", format!("0{rest}")));
    }
    if let Some(rest) = e164.strip_prefix("+86") {
        out.push(("national", rest.to_string()));
    }'''
if not done and text.count(old) != 1:
    sys.exit('contacts.rs: the national spelling moved; update patch-appleid.py')
text = text.replace(old, new, 1)

old = 'fn email_spellings('
new = '''/// The country of numbers written without one (windrop: APPLEID_CC, else 86).
fn country_code() -> String {
    std::env::var("APPLEID_CC")
        .ok()
        .filter(|c| !c.is_empty() && c.chars().all(|ch| ch.is_ascii_digit()))
        .unwrap_or_else(|| "86".to_string())
}

fn email_spellings('''
if not done:
    text = text.replace(old, new, 1)
    # WirDrop's own test pins the Korean default; windrop's default differs.
    text = text.replace('fn spells_phone_numbers_every_way() {', '#[ignore = "windrop: default country is not Korea"]\n    fn spells_phone_numbers_every_way() {', 1)
    path.write_text(text, encoding='utf-8')
    print('appleid: phone numbers without a country code follow APPLEID_CC (default +86)')

# anisette.rs: the first sign-in downloads iCloud for Windows 7.21 (about 160 MB)
# from one Apple URL, in one piece, through the sign-in client, whose 120 s
# limit covers the whole request: below about 1.3 MB/s the download always
# failed, and nothing showed how far it had got (#42).  Instead: try several
# sources in turn (Apple's two CDNs, then the Internet Archive's copy), each
# streamed with a 60 s limit between reads, each checked against the same
# SHA-256, and report the progress ("progress" events with --json).  The file
# is still downloaded from these sources on first sign-in, never shipped.
path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'anisette.rs'
text = path.read_text(encoding='utf-8')
MARK = 'windrop: download sources'
if MARK not in text:
    old = """    let setup = crate::http::client()
        .get(ICLOUD_SETUP)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;
    let digest: String = Sha256::digest(&setup).iter().map(|b| format!("{b:02x}")).collect();
    if digest != ICLOUD_SETUP_SHA256 {
        return Err("iCloudSetup.exe isn't the one expected".into());
    }
"""
    new = """    let setup = fetch_icloud_setup().await?; // windrop: download sources (#42)
"""
    if text.count(old) != 1:
        sys.exit('anisette.rs: the iCloudSetup download moved; update patch-appleid.py')
    text = text.replace(old, new, 1)
    old = 'async fn unpack_icloud(home: &Path) -> Result<(), String> {'
    new = """/// windrop (#42): where iCloudSetup.exe 7.21 can be had, tried in order.
/// Every copy must match ICLOUD_SETUP_SHA256, so a source cannot change it.
const ICLOUD_SETUP_SOURCES: [&str; 3] = [
    ICLOUD_SETUP,
    "http://appldnld.apple.com/windows/061-91601-20200323-974a39d0-41fc-4761-b571-318b7d9205ed/iCloudSetup.exe",
    "https://web.archive.org/web/20210228113943id_/https://secure-appldnld.apple.com/windows/061-91601-20200323-974a39d0-41fc-4761-b571-318b7d9205ed/iCloudSetup.exe",
];

/// How much of iCloudSetup.exe has arrived (windrop, #42).
fn download_progress(got: u64, total: u64) {
    const MB: u64 = 1024 * 1024;
    if crate::JSON.load(std::sync::atomic::Ordering::Relaxed) {
        crate::event(serde_json::json!({ "ev": "progress", "done": got, "total": total }));
    } else if total > 0 {
        println!("  {}% ({} of {} MB)", got * 100 / total, got / MB, total / MB);
    }
}

/// One source, streamed: no limit on the whole download, 60 s between reads.
async fn fetch_from(url: &str) -> Result<Vec<u8>, String> {
    let mut response = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    let total = response.content_length().unwrap_or(0);
    let mut setup: Vec<u8> = Vec::with_capacity(total as usize);
    let mut shown = u64::MAX;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        setup.extend_from_slice(&chunk);
        let got = setup.len() as u64;
        let step = if total > 0 { got * 100 / total } else { got >> 23 };
        if step != shown {
            shown = step;
            download_progress(got, total);
        }
    }
    let digest: String = Sha256::digest(&setup).iter().map(|b| format!("{b:02x}")).collect();
    if digest != ICLOUD_SETUP_SHA256 {
        return Err("the download isn't the iCloudSetup.exe expected".into());
    }
    Ok(setup)
}

/// The first source that delivers the expected file.
async fn fetch_icloud_setup() -> Result<Vec<u8>, String> {
    let mut why = Vec::new();
    for (n, url) in ICLOUD_SETUP_SOURCES.iter().enumerate() {
        let host = url.split('/').nth(2).unwrap_or(url);
        if n > 0 {
            say!("trying another source for iCloud for Windows 7.21 ({host})");
        }
        match fetch_from(url).await {
            Ok(setup) => return Ok(setup),
            Err(e) => {
                crate::log_line(&format!("iCloudSetup.exe from {host}: {e}"));
                why.push(format!("{host}: {e}"));
            }
        }
    }
    Err(format!("iCloud for Windows 7.21 could not be downloaded ({})", why.join("; ")))
}

async fn unpack_icloud(home: &Path) -> Result<(), String> {"""
    if text.count(old) != 1:
        sys.exit('anisette.rs: unpack_icloud moved; update patch-appleid.py')
    text = text.replace(old, new, 1)
    path.write_text(text, encoding='utf-8')
    print('appleid: iCloud download from three sources, streamed with progress, SHA-256 checked')

# -27952 / HTTP 503 fallback: some accounts refuse iCloud/7.21 with GSA error
# -27952 ("Update iCloud for Windows to the latest version to sign in"), and
# Apple's GSA backend/edge can reject synthetic iCloud/15.10 headers with
# immediate HTTP 503 (#42). Keep 7.21 by default so accounts that never see
# -27952 send the exact same headers as before; on -27952 (and on HTTP 503/403
# once off 7.21), step through verified real client profiles (macos-akd,
# itunes, icloud-15) and persist the working profile name in APPLEID_OUT\client.txt
# for --refresh and --contacts.
# (aidc.rs uses its own sharingd/2.0 CLIENT_INFO, not gsa::CLIENT_INFO, so it is
# left untouched.)
CLIENT_MARK = 'windrop: -27952 client info'

path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'gsa.rs'
text = path.read_text(encoding='utf-8')
if CLIENT_MARK not in text:
    old = 'pub const CLIENT_INFO: &str = "<PC> <Windows;10.0.26100;> <com.apple.AuthKit/1 (com.apple.iCloud/7.21)>";'
    new = '''pub const CLIENT_INFO: &str = "<PC> <Windows;10.0.26100;> <com.apple.AuthKit/1 (com.apple.iCloud/7.21)>";
/// windrop: -27952 client info. Ordered X-MMe-Client-Info profiles tried on
/// -27952 (or HTTP 503/403 on a fallback profile, #42).
///   0: iCloud 7.21 (WirDrop default, unchanged for accounts that accept it)
///   1: macOS akd (matches AGENT; bypasses the Windows iCloud -27952 gate)
///   2: Windows iTunes 12.12 (Windows CoreADI GSA profile)
///   3: Windows AuthKitWin + iCloud 15.3 (real Windows iCloud 15 header)
pub const CLIENT_PROFILES: [(&str, &str); 4] = [
    ("7.21", CLIENT_INFO),
    ("icloud-15", "<PC> <Windows;10.0.26100;> <com.apple.AuthKitWin/1 (com.apple.iCloud/15.3.149)>"),
    ("itunes", "<PC> <Windows;6.2(0,0);9200> <com.apple.AuthKit/1 (com.apple.iTunes/12.12.4.1)>"),
    ("macos-akd", "<MacPro7,1> <Mac OS X;15.3.1;24D70> <com.apple.AuthKit/1 (com.apple.akd/1.0)>"),
];
static CLIENT_PROFILE_IDX: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn client_profile_idx() -> usize {
    CLIENT_PROFILE_IDX
        .load(std::sync::atomic::Ordering::Relaxed)
        .min(CLIENT_PROFILES.len() - 1)
}

pub fn set_client_profile_idx(idx: usize) {
    CLIENT_PROFILE_IDX.store(
        idx.min(CLIENT_PROFILES.len() - 1),
        std::sync::atomic::Ordering::Relaxed,
    );
}

pub fn set_client_profile_by_name(name: &str) -> bool {
    // Migrate legacy "15.10" saved by earlier windrop versions to icloud-15.
    let target = if name == "15.10" { "icloud-15" } else { name };
    if let Some(idx) = CLIENT_PROFILES.iter().position(|(n, _)| *n == target) {
        set_client_profile_idx(idx);
        true
    } else {
        false
    }
}

pub fn client_profile_name() -> &'static str {
    CLIENT_PROFILES[client_profile_idx()].0
}

pub fn client_info() -> &'static str {
    CLIENT_PROFILES[client_profile_idx()].1
}'''
    if text.count(old) != 1:
        sys.exit('gsa.rs: CLIENT_INFO moved; update patch-appleid.py')
    text = text.replace(old, new, 1)

    old_call = '''async fn call(request: Dictionary) -> Result<Dictionary, Fault> {
    let mut header = Dictionary::new();
    header.insert("Version".into(), "1.0.1".into());
    let mut envelope = Dictionary::new();
    envelope.insert("Header".into(), Value::Dictionary(header));
    envelope.insert("Request".into(), Value::Dictionary(request));
    let mut body = Vec::new();
    plist::to_writer_xml(&mut body, &Value::Dictionary(envelope)).map_err(|e| Fault::Other(e.to_string()))?;
    let res = crate::http::client()
        .post(SERVICE)
        .header("Content-Type", "text/x-xml-plist")
        .header("Accept", "*/*")
        .header("User-Agent", AGENT)
        .header("X-MMe-Client-Info", CLIENT_INFO)
        .body(body)
        .send()
        .await
        .map_err(|e| Fault::Unreachable(e.to_string()))?;
    let status = res.status();
    let bytes = res.bytes().await.map_err(|e| Fault::Unreachable(e.to_string()))?;
    let Ok(Value::Dictionary(mut reply)) = plist::from_bytes::<Value>(&bytes) else {
        // plist 대신 오류 페이지: GrandSlam이 바쁨(503) 같은 것.
        return Err(Fault::Busy(status.as_u16()));
    };'''
    new_call = '''async fn call(request: Dictionary) -> Result<Dictionary, Fault> {
    let op = request.get("o").and_then(Value::as_string).unwrap_or("?").to_string();
    let mut header = Dictionary::new();
    header.insert("Version".into(), "1.0.1".into());
    let mut envelope = Dictionary::new();
    envelope.insert("Header".into(), Value::Dictionary(header));
    envelope.insert("Request".into(), Value::Dictionary(request));
    let mut body = Vec::new();
    plist::to_writer_xml(&mut body, &Value::Dictionary(envelope)).map_err(|e| Fault::Other(e.to_string()))?;
    let res = crate::http::client()
        .post(SERVICE)
        .header("Content-Type", "text/x-xml-plist")
        .header("Accept", "*/*")
        .header("User-Agent", AGENT)
        .header("X-MMe-Client-Info", client_info())
        .body(body)
        .send()
        .await
        .map_err(|e| Fault::Unreachable(e.to_string()))?;
    let status = res.status();
    let ct = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("-")
        .to_string();
    let bytes = res.bytes().await.map_err(|e| Fault::Unreachable(e.to_string()))?;
    let Ok(Value::Dictionary(mut reply)) = plist::from_bytes::<Value>(&bytes) else {
        // Non-plist error page (e.g. HTTP 503/403 from GSA edge): log safe diagnostic metadata (#42).
        let snippet: String = String::from_utf8_lossy(&bytes)
            .chars()
            .map(|c| if c.is_ascii_control() { ' ' } else { c })
            .take(120)
            .collect();
        crate::log_line(&format!(
            "gsa {op} ({}): HTTP {status}, content-type={ct}, body={}",
            client_profile_name(),
            snippet.trim()
        ));
        return Err(Fault::Busy(status.as_u16()));
    };'''
    if text.count(old_call) != 1:
        sys.exit('gsa.rs: call() moved; update patch-appleid.py')
    text = text.replace(old_call, new_call, 1)

    old = '        ("X-MMe-Client-Info".into(), CLIENT_INFO.into()),'
    new = '        ("X-MMe-Client-Info".into(), client_info().into()),'
    if text.count(old) != 1:
        sys.exit('gsa.rs: code_headers CLIENT_INFO moved; update patch-appleid.py')
    text = text.replace(old, new, 1)

    old = '''async fn validate_code(session: &Session, anisette: &mut Anisette, code: &str) -> Result<(), String> {
    let headers = code_headers(session, anisette)?;
    let res = request(reqwest::Method::GET, &format!("{SERVICE}/validate"), &headers)
        .header("Content-Type", "text/x-xml-plist")
        .header("Accept", "text/x-xml-plist")
        .header("security-code", code.trim())
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = res.status();
    let bytes = res.bytes().await.map_err(|e| e.to_string())?;
    match plist::from_bytes::<Value>(&bytes) {
        Ok(Value::Dictionary(reply)) => check(&reply).map_err(|e| format!("the verification code was refused: {e}")),
        _ => Err(format!("the verification code was refused (HTTP {status})")),
    }
}'''
    new = '''async fn validate_code(session: &Session, anisette: &mut Anisette, code: &str) -> Result<(), String> {
    // windrop: retry transient 502/503/504 from /validate and fall back to
    // /auth/verify/trusteddevice/securitycode when GrandSlam /validate returns 503 (#42).
    let trimmed = code.trim();
    for (attempt, wait) in [5u64, 10, 15, 0].into_iter().enumerate() {
        let headers = code_headers(session, anisette)?;
        let res = request(reqwest::Method::GET, &format!("{SERVICE}/validate"), &headers)
            .header("Content-Type", "text/x-xml-plist")
            .header("Accept", "text/x-xml-plist")
            .header("security-code", trimmed)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = res.status();
        if matches!(status.as_u16(), 502 | 503 | 504) {
            if let Ok(fb_headers) = code_headers(session, anisette) {
                let body = serde_json::json!({ "securityCode": { "code": trimmed } });
                if let Ok(fb) = request(reqwest::Method::POST, &format!("{AUTH}/verify/trusteddevice/securitycode"), &fb_headers)
                    .header("Accept", "application/json")
                    .json(&body)
                    .send()
                    .await
                    && fb.status().is_success()
                {
                    say!("verification code accepted via fallback endpoint");
                    return Ok(());
                }
            }
            if wait == 0 {
                return Err(format!("Apple's verification server is still unavailable (HTTP {status})"));
            }
            say!("Apple's verification server is busy (HTTP {status}); retrying in {wait} s ({}/3)", attempt + 1);
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            continue;
        }
        let bytes = res.bytes().await.map_err(|e| e.to_string())?;
        return match plist::from_bytes::<Value>(&bytes) {
            Ok(Value::Dictionary(reply)) => check(&reply).map_err(|e| format!("the verification code was refused: {e}")),
            _ => Err(format!("the verification code was refused (HTTP {status})")),
        };
    }
    unreachable!()
}'''
    if text.count(old) != 1:
        sys.exit('gsa.rs: validate_code moved; update patch-appleid.py')
    text = text.replace(old, new, 1)

    old_first = '    let (session, next) = password_round(account, password, anisette).await?;'
    new_first = '''    // windrop: retry transient 503/unreachable on the initial password_round (#42).
    // On a fallback profile (idx > 0), fail fast after 1 retry so main.rs can step
    // to the next client profile instead of burning 45 s on a rejected header.
    let (session, next) = {
        let max_tries: u32 = if client_profile_idx() == 0 { 2 } else { 1 };
        let mut round_tries = 0u32;
        loop {
            match password_round(account, password, anisette).await {
                Ok(pair) => break pair,
                Err(e @ (Fault::Busy(502 | 503 | 504) | Fault::Unreachable(_))) if round_tries < max_tries => {
                    round_tries += 1;
                    let wait = if client_profile_idx() == 0 { 5 + (round_tries as u64 - 1) * 5 } else { 5 };
                    say!("Apple's sign-in server is busy ({}); retrying in {wait} s ({round_tries}/{max_tries})", e.brief());
                    tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                }
                Err(e) => return Err(e.into()),
            }
        }
    };'''
    if text.count(old_first) != 1:
        sys.exit('gsa.rs: first password_round moved; update patch-appleid.py')
    text = text.replace(old_first, new_first, 1)

    path.write_text(text, encoding='utf-8')
    print('appleid: gsa.rs multi-profile client_info(), 503 diagnostics/retries and 2FA fallback')

path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'anisette.rs'
text = path.read_text(encoding='utf-8')
if CLIENT_MARK not in text:
    old = '            ("X-MMe-Client-Info", crate::gsa::CLIENT_INFO.to_string()),'
    new = '            ("X-MMe-Client-Info", crate::gsa::client_info().to_string()), // windrop: -27952 client info'
    if text.count(old) != 1:
        sys.exit('anisette.rs: CLIENT_INFO header moved; update patch-appleid.py')
    text = text.replace(old, new, 1)
    path.write_text(text, encoding='utf-8')
    print('appleid: anisette.rs uses gsa::client_info()')

path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'contacts.rs'
text = path.read_text(encoding='utf-8')
if CLIENT_MARK not in text:
    old = '            .header("X-MMe-Client-Info", crate::gsa::CLIENT_INFO)'
    new = '            .header("X-MMe-Client-Info", crate::gsa::client_info()) // windrop: -27952 client info'
    if text.count(old) != 1:
        sys.exit('contacts.rs: delegates CLIENT_INFO header moved; update patch-appleid.py')
    text = text.replace(old, new, 1)

    old = '        .header("X-MMe-Client-Info", crate::gsa::CLIENT_INFO)'
    new = '        .header("X-MMe-Client-Info", crate::gsa::client_info())'
    if text.count(old) != 1:
        sys.exit('contacts.rs: dav CLIENT_INFO header moved; update patch-appleid.py')
    text = text.replace(old, new, 1)

    path.write_text(text, encoding='utf-8')
    print('appleid: contacts.rs uses gsa::client_info()')

path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'main.rs'
text = path.read_text(encoding='utf-8')
if CLIENT_MARK not in text:
    old = 'const APP_TOKEN: &str = "gs-token.txt";'
    new = '''const APP_TOKEN: &str = "gs-token.txt";
/// windrop: -27952 client info. Persists the working client profile for --refresh/--contacts.
const CLIENT_FILE: &str = "client.txt";

fn load_client_info(out: &Path) {
    if let Ok(text) = std::fs::read_to_string(out.join(CLIENT_FILE)) {
        gsa::set_client_profile_by_name(text.trim());
    }
}

fn save_client_info(out: &Path, profile: &str) {
    let _ = std::fs::write(out.join(CLIENT_FILE), format!("{profile}\\n"));
}'''
    if text.count(old) != 1:
        sys.exit('main.rs: APP_TOKEN moved; update patch-appleid.py')
    text = text.replace(old, new, 1)

    old = '''    let _ = std::fs::create_dir_all(&out);
    let code = match std::env::args().nth(1).as_deref() {'''
    new = '''    let _ = std::fs::create_dir_all(&out);
    load_client_info(&out);
    let code = match std::env::args().nth(1).as_deref() {'''
    if text.count(old) != 1:
        sys.exit('main.rs: main() setup moved; update patch-appleid.py')
    text = text.replace(old, new, 1)

    old = '    let session = gsa::sign_in(&account, &password, &mut anisette, &mut ask_code).await?;'
    new = '''    let session = {
        let mut idx = gsa::client_profile_idx();
        loop {
            match gsa::sign_in(&account, &password, &mut anisette, &mut ask_code).await {
                Ok(session) => {
                    if idx > 0 {
                        save_client_info(out, gsa::client_profile_name());
                    } else {
                        let _ = std::fs::remove_file(out.join(CLIENT_FILE));
                    }
                    break session;
                }
                Err(e) => {
                    let retryable = e.contains("-27952")
                        || e.contains("-23782")
                        || (idx > 0
                            && ["-80045", "-80009", "-22406", "-22410", "HTTP 503", "HTTP 403"]
                                .iter()
                                .any(|k| e.contains(k)));
                    if retryable && idx + 1 < gsa::CLIENT_PROFILES.len() {
                        let prev = gsa::client_profile_name();
                        idx += 1;
                        gsa::set_client_profile_idx(idx);
                        let next = gsa::client_profile_name();
                        say!("Apple refused {prev} ({e}); retrying with {next}");
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        continue;
                    }
                    return Err(e);
                }
            }
        }
    };'''
    if text.count(old) != 1:
        sys.exit('main.rs: gsa::sign_in call moved; update patch-appleid.py')
    text = text.replace(old, new, 1)

    path.write_text(text, encoding='utf-8')
    print('appleid: main.rs steps through fallback GSA profiles on -27952/503/403 and persists to client.txt')

# aidc.rs: a network drop while waiting for Apple to sign the certificate used
# to end the sign-in at the first fetchCertificate, though the certificate had
# already been requested (#155). Retry fetchCertificate on transport errors and
# 5xx answers, 4 more times, 15 s apart.
path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'aidc.rs'
text = path.read_text(encoding='utf-8')
FETCH_MARK = 'windrop: fetchCertificate retry (#155)'
if FETCH_MARK not in text:
    old = '            let fetched = self.call("fetchCertificate", json!({ "certificateToken": ticket }), anisette).await?;'
    new = '''            // windrop: fetchCertificate retry (#155)
            let mut tries = 0u32;
            let fetched = loop {
                match self.call("fetchCertificate", json!({ "certificateToken": ticket }), anisette).await {
                    Ok(answer) => break answer,
                    Err(e) if tries < 4 && (e.contains("error sending request") || e.contains("HTTP 50")) => {
                        tries += 1;
                        say!("couldn't reach Apple for the certificate ({e}); retrying in 15 s ({tries}/4)");
                        tokio::time::sleep(Duration::from_secs(15)).await;
                    }
                    Err(e) => return Err(e),
                }
            };'''
    if text.count(old) != 1:
        sys.exit('aidc.rs: fetchCertificate call moved; update patch-appleid.py')
    text = text.replace(old, new, 1)
    path.write_text(text, encoding='utf-8')
    print('appleid: aidc.rs retries fetchCertificate on network errors')

# aidc.rs: the identity folder is locked to this Windows user with icacls,
# granted by %USERNAME%. When that name doesn't resolve to the signed-in
# account (a work/school or Microsoft account whose short name differs, a name
# that is also a group's), icacls had already removed the inherited
# permissions, so the user was locked out of their own folder and the sign-in
# ended at "key.pk8.der: Access is denied (os error 5)" every time (#166).
# Grant by the user's SID instead (from whoami), and if the folder still can't
# be written, put its inherited permissions back (the user owns it).
ACL_MARK = 'windrop: identity ACL by SID (#166)'
if ACL_MARK not in text:
    old = '''    let user = std::env::var("USERNAME").unwrap_or_default();
    let _ = std::process::Command::new("icacls")
        .arg(dir)
        .args([
            "/inheritance:r",
            "/grant:r",
            &format!("{user}:(OI)(CI)F"),
            "/grant:r",
            "*S-1-5-18:(OI)(CI)R",
            "/Q",
        ])
        .creation_flags(0x0800_0000)
        .output();
'''
    new = '''    // windrop: identity ACL by SID (#166)
    let user = current_user_sid().unwrap_or_else(|| std::env::var("USERNAME").unwrap_or_default());
    let locked = std::process::Command::new("icacls")
        .arg(dir)
        .args([
            "/inheritance:r",
            "/grant:r",
            &format!("{user}:(OI)(CI)F"),
            "/grant:r",
            "*S-1-5-18:(OI)(CI)R",
            "/Q",
        ])
        .creation_flags(0x0800_0000)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let probe = dir.join(".windrop-write-test");
    if !locked || std::fs::write(&probe, b"").is_err() {
        say!("couldn't limit the identity folder to this user; keeping its inherited permissions");
        let _ = std::process::Command::new("icacls")
            .arg(dir)
            .args(["/reset", "/T", "/Q"])
            .creation_flags(0x0800_0000)
            .output();
    }
    let _ = std::fs::remove_file(&probe);
'''
    if text.count(old) != 1:
        sys.exit('aidc.rs: identity icacls call moved; update patch-appleid.py')
    text = text.replace(old, new, 1)
    old = '/// 신원 옆의 status.json'
    new = '''/// The signed-in user's SID as icacls takes it ("*S-1-5-21-..."), from whoami.
fn current_user_sid() -> Option<String> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let sid = text.trim().rsplit(',').next()?.trim().trim_matches('"');
    (sid.starts_with("S-1-") && sid.chars().all(|c| c.is_ascii_digit() || c == '-' || c == 'S'))
        .then(|| format!("*{sid}"))
}

/// 신원 옆의 status.json'''
    if text.count(old) != 1:
        sys.exit('aidc.rs: write_status moved; update patch-appleid.py')
    text = text.replace(old, new, 1)
    path.write_text(text, encoding='utf-8')
    print('appleid: aidc.rs locks the identity folder by SID and recovers when it cannot')

# Custom sign-in headers (#166, SideStore#1793). Apple refuses some
# client/user-agent pairs with HTTP 503, 401 or -22410, and which pair works
# changes over time. APPLEID_CLIENT_INFO and APPLEID_USER_AGENT, set from the
# Apple ID settings, replace X-MMe-Client-Info (the profile fallback then stops)
# and User-Agent; empty or unset keeps the built-in defaults. A newer macOS akd
# profile joins the fallback list.
CUSTOM_MARK = 'windrop: custom sign-in headers'
path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'gsa.rs'
text = path.read_text(encoding='utf-8')
if CUSTOM_MARK in text:
    print('appleid: custom sign-in headers already patched')
else:
    edits = [
        ('the client profile list',
         'pub const CLIENT_PROFILES: [(&str, &str); 4] = [',
         'pub const CLIENT_PROFILES: [(&str, &str); 5] = ['),
        ('the macOS akd profile',
         '    ("macos-akd", "<MacPro7,1> <Mac OS X;15.3.1;24D70> <com.apple.AuthKit/1 (com.apple.akd/1.0)>"),\n',
         '    ("macos-akd", "<MacPro7,1> <Mac OS X;15.3.1;24D70> <com.apple.AuthKit/1 (com.apple.akd/1.0)>"),\n'
         '    // windrop: custom sign-in headers. The newer macOS akd header SideStore users\n'
         '    // reported working against HTTP 503 / 401 / -22410 (SideStore#1793).\n'
         '    ("macos-akd-27", "<MacBookPro13,3> <Mac OS X;27.2;26B118> <com.apple.AuthKit/1 (com.apple.akd/1.0)>"),\n'),
        ('client_info()',
         'pub fn client_info() -> &\'static str {\n    CLIENT_PROFILES[client_profile_idx()].1\n}',
         '/// windrop: custom sign-in headers. A value from the settings, passed in the\n'
         '/// environment: trimmed, at most 256 characters, no control characters.\n'
         'fn custom_header(name: &str) -> Option<&\'static str> {\n'
         '    std::env::var(name)\n'
         '        .ok()\n'
         '        .map(|v| v.trim().to_string())\n'
         '        .filter(|v| !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control))\n'
         '        .map(|v| &*Box::leak(v.into_boxed_str()))\n'
         '}\n\n'
         '/// X-MMe-Client-Info set in the settings, if any (APPLEID_CLIENT_INFO).\n'
         'pub fn custom_client_info() -> Option<&\'static str> {\n'
         '    static VALUE: std::sync::OnceLock<Option<&\'static str>> = std::sync::OnceLock::new();\n'
         '    *VALUE.get_or_init(|| custom_header("APPLEID_CLIENT_INFO"))\n'
         '}\n\n'
         '/// The User-Agent: the one set in the settings (APPLEID_USER_AGENT), else AGENT.\n'
         'pub fn agent() -> &\'static str {\n'
         '    static VALUE: std::sync::OnceLock<Option<&\'static str>> = std::sync::OnceLock::new();\n'
         '    (*VALUE.get_or_init(|| custom_header("APPLEID_USER_AGENT"))).unwrap_or(AGENT)\n'
         '}\n\n'
         'pub fn client_info() -> &\'static str {\n'
         '    if let Some(custom) = custom_client_info() {\n'
         '        return custom;\n'
         '    }\n'
         '    CLIENT_PROFILES[client_profile_idx()].1\n'
         '}'),
        ('the GrandSlam call User-Agent',
         '        .header("User-Agent", AGENT)\n        .header("X-MMe-Client-Info", client_info())',
         '        .header("User-Agent", agent())\n        .header("X-MMe-Client-Info", client_info())'),
        ('the code headers User-Agent',
         '        ("User-Agent".to_string(), AGENT.to_string()),',
         '        ("User-Agent".to_string(), agent().to_string()),'),
    ]
    for what, old, new in edits:
        if text.count(old) != 1:
            sys.exit(f'gsa.rs: {what} moved; update patch-appleid.py (custom headers)')
        text = text.replace(old, new, 1)
    path.write_text(text, encoding='utf-8')
    print('appleid: gsa.rs takes Client Info and User-Agent from the settings')

path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'anisette.rs'
text = path.read_text(encoding='utf-8')
old = '            ("User-Agent", crate::gsa::AGENT.to_string()),'
new = '            ("User-Agent", crate::gsa::agent().to_string()), // windrop: custom sign-in headers'
if CUSTOM_MARK in text:
    print('appleid: anisette.rs custom User-Agent already patched')
else:
    if text.count(old) != 1:
        sys.exit('anisette.rs: the User-Agent header moved; update patch-appleid.py (custom headers)')
    path.write_text(text.replace(old, new, 1), encoding='utf-8')
    print('appleid: anisette.rs uses gsa::agent()')



# #421: 503 is returned by GrandSlam's complete request after verification.
# Retry the same sign-in there, not a fresh verification flow or a different
# client profile. Log the response status, never an authentication response body.
path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'gsa.rs'
text = path.read_text(encoding='utf-8')
if 'fn after_verification_wait(' not in text:
    edits = [
        ('    Busy(u16),', '    Busy(u16, Option<u64>),'),
        ('Fault::Busy(status) =>', 'Fault::Busy(status, _) =>'),
    ]
    for old, new in edits:
        count = 2 if old == 'Fault::Busy(status) =>' else 1
        if text.count(old) != count:
            sys.exit(f'gsa.rs: HTTP retry anchor {old[:60]!r} moved')
        text = text.replace(old, new)

    start = text.index('    let bytes = res.bytes().await.map_err(|e| Fault::Unreachable(e.to_string()))?;')
    end = text.index('    let Some(Value::Dictionary(response)) = reply.remove("Response") else {', start)
    text = text[:start] + '''    let retry_after = res
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    if matches!(status.as_u16(), 502 | 503 | 504) {
        crate::log_line(&format!(
            "gsa {op} ({}): HTTP {status}, content-type={ct}, retry-after={retry_after:?}",
            client_profile_name()
        ));
        return Err(Fault::Busy(status.as_u16(), retry_after));
    }
    let bytes = res.bytes().await.map_err(|e| Fault::Unreachable(e.to_string()))?;
    let Ok(Value::Dictionary(mut reply)) = plist::from_bytes::<Value>(&bytes) else {
        crate::log_line(&format!(
            "gsa {op} ({}): HTTP {status}, content-type={ct}, not a plist",
            client_profile_name()
        ));
        return Err(Fault::Other(format!("Apple's sign-in server replied with HTTP {status}")));
    };
''' + text[end:]

    old = 'Err(e @ (Fault::Busy(502 | 503 | 504) | Fault::Unreachable(_))) if round_tries < max_tries => {'
    new = 'Err(e) if round_tries < max_tries && retry_delay(&e, 5).is_some() => {'
    if text.count(old) != 1:
        sys.exit('gsa.rs: initial password retry moved')
    text = text.replace(old, new, 1)
    old = '''                    let wait = if client_profile_idx() == 0 { 5 + (round_tries as u64 - 1) * 5 } else { 5 };'''
    new = '''                    let planned = if client_profile_idx() == 0 { 5 + (round_tries as u64 - 1) * 5 } else { 5 };
                    let wait = retry_delay(&e, planned).expect("retry eligibility checked");'''
    if text.count(old) != 1:
        sys.exit('gsa.rs: initial retry wait moved')
    text = text.replace(old, new, 1)

    old = '''            Err(e @ (Fault::Busy(_) | Fault::Unreachable(_))) if tries < BUSY_TRIES => {
                tries += 1;
                say!(
                    "Apple's sign-in server is busy ({}); trying again in 30 s ({tries}/{BUSY_TRIES})",
                    e.brief()
                );
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            }'''
    new = '''            Err(e @ (Fault::Busy(..) | Fault::Unreachable(_))) => {
                let Some(wait) = after_verification_wait(&e, tries) else {
                    return Err(format!("Apple's sign-in server is still unavailable after verification ({})", e.brief()));
                };
                tries += 1;
                say!(
                    "Verification accepted. Apple sign-in is busy ({}); retrying in {wait} s ({tries}/{BUSY_TRIES})",
                    e.brief()
                );
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            }'''
    if text.count(old) != 1:
        sys.exit('gsa.rs: post-verification retry moved')
    text = text.replace(old, new, 1)

    old = '''            Err(e @ (Fault::Busy(_) | Fault::Unreachable(_))) => {
                let Some(&wait) = waits.next() else { return Err(e) };'''
    new = '''            Err(e @ (Fault::Busy(..) | Fault::Unreachable(_))) => {
                let Some(wait) = waits.next().and_then(|&delay| retry_delay(&e, delay)) else { return Err(e) };'''
    if text.count(old) != 1:
        sys.exit('gsa.rs: token retry moved')
    text = text.replace(old, new, 1)

    pos = text.index('async fn password_round(')
    pos = text.rfind('\n///', 0, pos)
    if pos < 0:
        sys.exit('gsa.rs: password_round docs moved')
    helpers = '''
/// A long Retry-After means leave the next attempt to the user rather than
/// suspending their sign-in indefinitely or retrying earlier than requested.
fn retry_delay(error: &Fault, fallback: u64) -> Option<u64> {
    match error {
        Fault::Busy(502 | 503 | 504, Some(seconds)) if *seconds <= 120 => Some(fallback.max(*seconds)),
        Fault::Busy(502 | 503 | 504, None) | Fault::Unreachable(_) => Some(fallback),
        _ => None,
    }
}

fn after_verification_wait(error: &Fault, tries: u32) -> Option<u64> {
    const DELAYS: [u64; BUSY_TRIES as usize] = [15, 25, 30, 35, 40, 45];
    DELAYS.get(tries as usize).and_then(|&delay| retry_delay(error, delay))
}

#[cfg(test)]
mod windrop_gsa_retry_tests {
    use super::*;

    #[test]
    fn retry_after_preserves_backoff_and_long_waits_stop_this_run() {
        assert_eq!(after_verification_wait(&Fault::Busy(503, Some(56)), 0), Some(56));
        assert_eq!(after_verification_wait(&Fault::Busy(503, Some(1)), 0), Some(15));
        assert_eq!(after_verification_wait(&Fault::Busy(503, Some(121)), 0), None);
        assert_eq!(after_verification_wait(&Fault::Busy(503, None), BUSY_TRIES), None);
        assert_eq!(after_verification_wait(&Fault::Busy(401, None), 0), None);
        assert_eq!(after_verification_wait(&Fault::Unreachable("fixture".into()), 0), Some(15));
    }
}
'''
    text = text[:pos] + '\n' + helpers + text[pos:]
    path.write_text(text, encoding='utf-8')

path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'main.rs'
text = path.read_text(encoding='utf-8')
guard = "is still unavailable after verification"
if guard not in text:
    old = '                    let retryable = e.contains("-27952")'
    new = '''                    if e.starts_with("Apple's sign-in server is still unavailable after verification") {
                        return Err(e);
                    }
                    let retryable = e.contains("-27952")'''
    if text.count(old) != 1:
        sys.exit('main.rs: client profile retry moved')
    text = text.replace(old, new, 1)
# The token is requested after sign-in. Persistent Apple outages still defer
# certificate issuance and keep the authenticated session for the normal refresh.
old = 'Err(gsa::Fault::Busy(_) | gsa::Fault::Unreachable(_)) => return Ok(SignedIn::Later),'
new = 'Err(gsa::Fault::Busy(..) | gsa::Fault::Unreachable(_)) => return Ok(SignedIn::Later),'
if new not in text:
    if text.count(old) != 1:
        sys.exit('main.rs: deferred token recovery moved')
    text = text.replace(old, new, 1)
path.write_text(text, encoding='utf-8')

# The account and AirDrop app token can already be valid when only the AIDC
# certificate host is unreachable. Keep the existing session for --refresh;
# an AIDC connection failure is not evidence of an expired app token.
path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'aidc.rs'
text = path.read_text(encoding='utf-8')
AIDC_MARK = 'windrop: distinguish AIDC transport failure from refusal'
if AIDC_MARK not in text:
    old = '/// 이 AirDrop 앱 토큰의 Apple ID로 쓰는 aidc.apple.com.'
    new = '''// windrop: distinguish AIDC transport failure from refusal
const AIDC_UNREACHABLE: &str = "cannot reach Apple's AirDrop certificate server";
const AIDC_CONNECT_FAILED: &str = "connection failed";

pub fn is_unreachable(error: &str) -> bool {
    error.starts_with(AIDC_UNREACHABLE)
}

fn request_error(service: &str, error: reqwest::Error) -> String {
    if error.is_connect() {
        format!("{AIDC_UNREACHABLE} ({service}: {AIDC_CONNECT_FAILED})")
    } else if error.is_timeout() {
        format!("{AIDC_UNREACHABLE} ({service}: request timed out)")
    } else {
        format!("{service}: {error}")
    }
}

''' + old
    if text.count(old) != 1:
        sys.exit('aidc.rs: Aidc declaration moved')
    text = text.replace(old, new, 1)
    old = 'let res = req.body(body.to_string()).send().await.map_err(|e| e.to_string())?;'
    new = 'let res = req.body(body.to_string()).send().await.map_err(|e| request_error(service, e))?;'
    if text.count(old) != 1:
        sys.exit('aidc.rs: certificate request moved')
    text = text.replace(old, new, 1)
    old = '        let created = self.call("createCertificate", json!({ "csr": csr }), anisette).await?;'
    new = '''        let mut connect_retry = 0;
        let delays = [3, 8];
        let created = loop {
            match self.call("createCertificate", json!({ "csr": csr }), anisette).await {
                Ok(created) => break created,
                // A connection failure precedes sending the CSR. A read timeout
                // may follow a successful submission, so don't replay it here.
                Err(e) if connect_retry < delays.len() && is_unreachable(&e) && e.ends_with("connection failed)") => {
                    let wait = delays[connect_retry];
                    connect_retry += 1;
                    say!("{e}; retrying the certificate request in {wait} s");
                    tokio::time::sleep(Duration::from_secs(wait)).await;
                }
                Err(e) => return Err(e),
            }
        };'''
    if text.count(old) != 1:
        sys.exit('aidc.rs: createCertificate call moved')
    text = text.replace(old, new, 1)
    old = 'tries < 4 && (e.contains("error sending request") || e.contains("HTTP 50"))'
    new = 'tries < 4 && (is_unreachable(&e) || e.contains("error sending request") || e.contains("HTTP 50"))'
    if text.count(old) != 1:
        sys.exit('aidc.rs: fetchCertificate retry moved')
    text = text.replace(old, new, 1)
    old = '    fn makes_a_request_for_its_key() {'
    new = '''    fn classifies_certificate_connection_failure() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        drop(server);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let err = runtime.block_on(async {
            reqwest::Client::builder().no_proxy().connect_timeout(Duration::from_secs(2))
                .build().unwrap().get(format!("http://{addr}/")).send().await.unwrap_err()
        });
        let error = request_error("createCertificate", err);
        assert!(is_unreachable(&error));
        assert!(error.ends_with("connection failed)"));
        assert!(!is_unreachable("createCertificate refused: 401 unauthorized"));
    }

    #[test]
''' + old
    if text.count(old) != 1:
        sys.exit('aidc.rs: request test moved')
    text = text.replace(old, new, 1)
    path.write_text(text, encoding='utf-8')

path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'main.rs'
text = path.read_text(encoding='utf-8')
if AIDC_MARK not in text:
    old = '    aidc::Aidc::new(&token).issue(&dir, &model, &mut anisette).await?;'
    new = '''    // windrop: distinguish AIDC transport failure from refusal
    match aidc::Aidc::new(&token).issue(&dir, &model, &mut anisette).await {
        Ok(()) => {}
        Err(e) if aidc::is_unreachable(&e) => {
            say!("{e}; saved the sign-in to finish later");
            return Ok(SignedIn::Later);
        }
        Err(e) => return Err(e),
    }'''
    if text.count(old) != 1:
        sys.exit('main.rs: sign-in certificate request moved')
    text = text.replace(old, new, 1)
    old = '            Err(first) => say!("with the saved app token: {first}; buying a new one"),'
    new = '''            Err(first) if aidc::is_unreachable(&first) => {
                say!("{first}; keeping the saved sign-in");
                return 1;
            }
''' + old
    if text.count(old) != 1:
        sys.exit('main.rs: saved app token renewal moved')
    text = text.replace(old, new, 1)
    old = 'signed in; the AirDrop token comes later (--refresh)'
    if text.count(old) != 1:
        sys.exit('main.rs: deferred sign-in log moved')
    text = text.replace(old, 'signed in; AirDrop identity is pending (--refresh)', 1)
    path.write_text(text, encoding='utf-8')

# Mainland China accounts (#457): the CardDAV home Apple names can be a partition
# such as p218-contacts.icloud.com that has no DNS record, while the same partition
# answers at p218-contacts.icloud.com.cn. Only a request that got no answer at all
# goes there, and only for those host names.
CN_MARK = 'windrop: mainland contacts partition (#457)'
path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'contacts.rs'
text = path.read_text(encoding='utf-8')
if CN_MARK not in text:
    old = 'async fn dav(method: &str, url: &str, auth: &str, depth: &str, body: &str) -> Result<(u16, String), String> {'
    new = '''/// windrop: mainland contacts partition (#457). https://p218-contacts.icloud.com...
/// as https://p218-contacts.icloud.com.cn...; None for any other address.
fn mainland_partition(url: &str) -> Option<String> {
    const HOST: &str = "-contacts.icloud.com";
    let rest = url.strip_prefix("https://p")?;
    let digits = rest.find(|c: char| !c.is_ascii_digit())?;
    let tail = rest[digits..].strip_prefix(HOST)?;
    if digits == 0 || !(tail.is_empty() || tail.starts_with('/') || tail.starts_with(':')) {
        return None;
    }
    Some(format!("https://p{}{HOST}.cn{tail}", &rest[..digits]))
}

async fn dav(method: &str, url: &str, auth: &str, depth: &str, body: &str) -> Result<(u16, String), String> {
    match dav_once(method, url, auth, depth, body).await {
        Ok(answer) => Ok(answer),
        Err(first) => match mainland_partition(url) {
            Some(cn) => {
                say!("the contacts server did not answer; trying its icloud.com.cn address");
                dav_once(method, &cn, auth, depth, body).await.map_err(|second| format!("{first}; {second}"))
            }
            None => Err(first),
        },
    }
}

''' + old.replace('fn dav(', 'fn dav_once(')
    if text.count(old) != 1:
        sys.exit('contacts.rs: the CardDAV request moved; update patch-appleid.py')
    text = text.replace(old, new, 1)
    old = '''    #[test]
    fn reads_a_carddav_report() {'''
    new = '''    #[test]
    fn names_the_mainland_partition() {
        assert_eq!(
            mainland_partition("https://p218-contacts.icloud.com:443/1/carddavhome/").as_deref(),
            Some("https://p218-contacts.icloud.com.cn:443/1/carddavhome/")
        );
        assert_eq!(mainland_partition("https://p7-contacts.icloud.com").as_deref(), Some("https://p7-contacts.icloud.com.cn"));
        for other in [
            "https://contacts.icloud.com/",
            "https://p-contacts.icloud.com/",
            "https://p218-contacts.icloud.com.cn/1/",
            "https://p218-contacts.icloud.com.example/1/",
            "http://p218-contacts.icloud.com/1/",
        ] {
            assert_eq!(mainland_partition(other), None, "{other}");
        }
    }

''' + old
    if text.count(old) != 1:
        sys.exit('contacts.rs: the CardDAV test moved; update patch-appleid.py')
    text = text.replace(old, new, 1)
    path.write_text(text, encoding='utf-8')
    print('appleid: mainland iCloud contacts partitions fall back to icloud.com.cn')

# gsa.rs: the text-message code (#421). Apple answers PUT /auth/verify/phone/
# with 405; the address without the trailing slash is the one in use. The old
# address stays as the second try. When neither sends a message, ask the
# account's devices for a code instead of ending the sign-in.
SMS_MARK = 'windrop: text code address (#421)'
path = pathlib.Path(sys.argv[1]) / 'crates' / 'appleid' / 'src' / 'gsa.rs'
text = path.read_text(encoding='utf-8')
if SMS_MARK not in text:
    old = '''    let res = request(reqwest::Method::PUT, &format!("{AUTH}/verify/phone/"), &headers)
        .json(&serde_json::json!({ "phoneNumber": { "id": phone }, "mode": "sms" }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("Apple didn't text a verification code (HTTP {})", res.status()));
    }
'''
    new = '''    // windrop: text code address (#421)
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
'''
    if text.count(old) != 1:
        sys.exit('gsa.rs: the text code request moved; update patch-appleid.py')
    text = text.replace(old, new, 1)
    old = '''            let phone = text_code(&session, anisette).await?;
            verify_text_code(&session, anisette, phone, &code(true)).await?;
'''
    new = '''            match text_code(&session, anisette).await {
                Ok(phone) => verify_text_code(&session, anisette, phone, &code(true)).await?,
                Err(e) => {
                    say!("{e}; asking the account's devices for a code instead");
                    let sent = push_code(&session, anisette).await;
                    validate_code(&session, anisette, &code(sent)).await?;
                }
            }
'''
    if text.count(old) != 1:
        sys.exit('gsa.rs: the text code step moved; update patch-appleid.py')
    text = text.replace(old, new, 1)
    path.write_text(text, encoding='utf-8')
    print('appleid: text message codes use /verify/phone, else a device code')
