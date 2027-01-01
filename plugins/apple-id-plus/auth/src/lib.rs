// SPDX-License-Identifier: GPL-2.0-only
//! Experimental GSA security-key second factor. Never logs session material.
//! Protocol reference: fdkevin0/ipatool, commit 8f2c2d4 (see ../README.md).
use base64::{engine::general_purpose as b64, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;

#[cfg(windows)]
mod windows;

const BODY_LIMIT: usize = 1024 * 1024;
const AUTH: &str = "https://gsa.apple.com/auth";
const KEY: &str = "https://gsa.apple.com/auth/verify/security/key";
const RP: &str = "apple.com";

// No Debug implementations: these objects contain authentication material.
struct Challenge {
    encoded: String,
    bytes: Vec<u8>,
    credentials: Vec<Vec<u8>>,
}
struct Assertion {
    authenticator_data: Vec<u8>,
    signature: Vec<u8>,
    credential: Vec<u8>,
    user: Vec<u8>,
}

/// Phase of FIDO session establishment that produced a failure. Never carries
/// response bodies, headers, accounts, tokens or URLs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    EstablishSession,
    FetchChallenge,
    GetAssertion,
    SubmitAssertion,
}

/// Structured FIDO session failure. Only a numeric HTTP status is retained;
/// response bodies, headers, accounts, tokens and URLs are never exposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionError {
    Http { status: u16 },
    Connect,
    Timeout,
    ResponseRead,
    ResponseTooLarge,
    Cancelled,
    NoSecurityKey,
    Other,
}

fn decode(value: &str) -> Result<Vec<u8>, String> {
    for engine in [
        b64::STANDARD,
        b64::STANDARD_NO_PAD,
        b64::URL_SAFE,
        b64::URL_SAFE_NO_PAD,
    ] {
        if let Ok(bytes) = engine.decode(value) {
            return Ok(bytes);
        }
    }
    Err("invalid security-key base64".into())
}

fn parse(body: &[u8]) -> Result<Challenge, String> {
    if body.len() > BODY_LIMIT {
        return Err("security-key response exceeds limit".into());
    }
    let marker = b"\"fsaChallenge\"";
    let positions: Vec<_> = body
        .windows(marker.len())
        .enumerate()
        .filter_map(|(i, v)| (v == marker).then_some(i))
        .collect();
    if positions.is_empty() {
        return Err("missing fsaChallenge".into());
    }
    let mut found: Option<Challenge> = None;
    for pos in positions {
        let rest = &body[pos + marker.len()..];
        let colon = rest
            .iter()
            .position(|b| !b.is_ascii_whitespace())
            .filter(|&i| rest[i] == b':')
            .ok_or("invalid security-key challenge")?;
        let value = serde_json::Deserializer::from_slice(&rest[colon + 1..])
            .into_iter::<Value>()
            .next()
            .ok_or("missing security-key challenge")?
            .map_err(|_| "invalid security-key challenge JSON")?;
        if value["rpId"].as_str() != Some(RP) {
            return Err("unexpected security-key RP ID".into());
        }
        let encoded = value["challenge"]
            .as_str()
            .ok_or("missing challenge bytes")?;
        let bytes = decode(encoded)?;
        if !(16..=1024).contains(&bytes.len()) {
            return Err("invalid challenge size".into());
        }
        let ids: Vec<&str> = match value.get("keyHandles") {
            Some(Value::Array(ids)) if !ids.is_empty() => ids
                .iter()
                .map(|id| id.as_str().ok_or("invalid credential type"))
                .collect::<Result<_, _>>()?,
            None | Some(Value::Array(_)) => value["allowedCredentials"]
                .as_str()
                .ok_or("missing allowed credentials")?
                .split(',')
                .collect(),
            _ => return Err("invalid keyHandles type".into()),
        };
        if !(1..=64).contains(&ids.len()) {
            return Err("invalid credential count".into());
        }
        let credentials = ids
            .iter()
            .map(|id| {
                let bytes = decode(id.trim())?;
                if !(1..=1024).contains(&bytes.len()) {
                    return Err("invalid credential size".into());
                }
                Ok(bytes)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let candidate = Challenge {
            encoded: encoded.into(),
            bytes,
            credentials,
        };
        if let Some(previous) = &found {
            if previous.encoded != candidate.encoded
                || previous.bytes != candidate.bytes
                || previous.credentials != candidate.credentials
            {
                return Err("conflicting security-key challenges in response".into());
            }
        } else {
            found = Some(candidate);
        }
    }
    found.ok_or_else(|| "missing security-key challenge".into())
}

fn client_data(c: &Challenge) -> Vec<u8> {
    // Match the observed IDMSA iframe ceremony, not a generic localhost login.
    serde_json::to_vec(&json!({
        "type": "webauthn.get", "challenge": b64::URL_SAFE_NO_PAD.encode(&c.bytes),
        "origin": "https://idmsa.apple.com", "crossOrigin": true,
        "topOrigin": "https://account.apple.com"
    }))
    .expect("serializing strings and booleans cannot fail")
}

fn payload(c: &Challenge, data: &[u8], a: Assertion) -> Result<Value, String> {
    if !(37..=65536).contains(&a.authenticator_data.len())
        || a.authenticator_data[..32] != Sha256::digest(RP.as_bytes())[..]
        || a.authenticator_data[32] & 1 == 0
        || a.signature.is_empty()
        || a.signature.len() > 8192
        || a.user.len() > 64
    {
        return Err("invalid security-key assertion".into());
    }
    if !c.credentials.contains(&a.credential) {
        return Err("security key returned an unrequested credential".into());
    }
    let mut result = json!({
        "challenge": c.encoded, "rpId": RP,
        "clientData": b64::STANDARD.encode(data),
        "signatureData": b64::STANDARD.encode(a.signature),
        "authenticatorData": b64::STANDARD.encode(a.authenticator_data),
        "credentialID": b64::STANDARD.encode(a.credential)
    });
    if !a.user.is_empty() {
        result["userHandle"] = b64::STANDARD.encode(a.user).into();
    }
    Ok(result)
}

fn classify_send(error: reqwest::Error) -> SessionError {
    if error.is_timeout() {
        SessionError::Timeout
    } else if error.is_connect() {
        SessionError::Connect
    } else {
        SessionError::Other
    }
}

fn classify_read(error: reqwest::Error) -> SessionError {
    if error.is_timeout() {
        SessionError::Timeout
    } else {
        SessionError::ResponseRead
    }
}

async fn read_body(mut res: reqwest::Response) -> Result<Vec<u8>, SessionError> {
    if res.content_length().is_some_and(|n| n > BODY_LIMIT as u64) {
        return Err(SessionError::ResponseTooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(classify_read)? {
        if chunk.len() > BODY_LIMIT - body.len() {
            return Err(SessionError::ResponseTooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn response(request: reqwest::RequestBuilder) -> Result<Vec<u8>, SessionError> {
    let res = request.send().await.map_err(classify_send)?;
    let status = res.status();
    let body = read_body(res).await?;
    if !status.is_success() {
        // Parsed challenges are handled by fetch_web_challenge; for other
        // endpoints refuse without exposing the body.
        return Err(SessionError::Http {
            status: status.as_u16(),
        });
    }
    Ok(body)
}

fn verification_headers(
    headers: &[(String, String)],
) -> Result<reqwest::header::HeaderMap, String> {
    let mut mapped = reqwest::header::HeaderMap::new();
    for (key, value) in headers {
        mapped.insert(
            reqwest::header::HeaderName::from_bytes(key.as_bytes())
                .map_err(|_| "invalid authentication header name")?,
            reqwest::header::HeaderValue::from_str(value)
                .map_err(|_| "invalid authentication header value")?,
        );
    }
    // The security-key endpoints expect the Xcode auth identity; reuse the
    // login profile's akd User-Agent and Windows client info causes HTTP 403.
    mapped.insert("User-Agent", "Xcode".parse().unwrap());
    mapped.insert(
        "X-MMe-Client-Info",
        "<MacBookPro13,3> <Mac OS X;10.12.6;16G29> <com.apple.AuthKit/1 (com.apple.akd/1.0)>"
            .parse()
            .unwrap(),
    );
    mapped.remove("Loc");
    mapped.insert("Accept", "application/json, text/html".parse().unwrap());
    mapped.insert(
        "X-Apple-App-Info",
        "com.apple.gs.xcode.auth".parse().unwrap(),
    );
    mapped.insert("X-Xcode-Version", "11.2 (11B41)".parse().unwrap());
    Ok(mapped)
}

/// Verify only the second factor. Caller MUST repeat SRP and check its state;
/// this function does not promise a PET, AirDrop token, or ADP compatibility.
/// Headers must come from the current GSA session, never from plugin settings.
pub async fn verify(
    headers: &[(String, String)],
    apple_root: &[u8],
    status: impl Fn(&str),
) -> Result<(), String> {
    verify_mapped(verification_headers(headers)?, apple_root, status)
        .await
        .map_err(describe_failure)
}

/// Keep the current provider's session headers, without applying legacy overrides.
pub async fn verify_provider(
    headers: &[(String, String)],
    apple_root: &[u8],
    status: impl Fn(&str),
) -> Result<(), String> {
    let mut mapped = reqwest::header::HeaderMap::new();
    for (key, value) in headers {
        let name = reqwest::header::HeaderName::from_bytes(key.as_bytes())
            .map_err(|_| "invalid provider header name")?;
        let mut field = reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| "invalid provider header value")?;
        field.set_sensitive(true);
        mapped.append(name, field);
    }
    verify_mapped(mapped, apple_root, status)
        .await
        .map_err(describe_failure)
}

/// Structured variant for the isideload helper: returns a (Stage, SessionError)
/// pair so the caller routes failures without parsing text. Never exposes
/// response bodies, headers, accounts, tokens or URLs.
fn apply_security_key_headers(mapped: &mut reqwest::header::HeaderMap) {
    // Match the captured iCloud 15 WebView2 document request to gsa.apple.com/auth.
    mapped.remove("Content-Type");
    mapped.remove("Connection");
    mapped.remove("X-Apple-App-Info");
    mapped.remove("X-Xcode-Version");
    mapped.remove("X-Apple-I-TimeZone");
    mapped.remove("X-Apple-Locale");
    mapped.insert(
        "User-Agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/105.0.0.0 Safari/537.36"
            .parse()
            .unwrap(),
    );
    mapped.insert(
        "Accept",
        "text/html,application/xhtml+xml,application/xml;q=0.9,image/webp,image/apng,*/*;q=0.8"
            .parse()
            .unwrap(),
    );
    mapped.insert("Accept-Language", "zh-CN".parse().unwrap());
    mapped.insert("Upgrade-Insecure-Requests", "1".parse().unwrap());
    mapped.insert("Sec-Fetch-Dest", "document".parse().unwrap());
    mapped.insert("Sec-Fetch-Mode", "navigate".parse().unwrap());
    mapped.insert("Sec-Fetch-Site", "none".parse().unwrap());
    mapped.insert("Sec-Fetch-User", "?1".parse().unwrap());
    mapped.insert("X-Mme-Country", "CN".parse().unwrap());
}

fn provider_header_map(
    headers: &[(String, String)],
) -> Result<reqwest::header::HeaderMap, (Stage, SessionError)> {
    let mut mapped = reqwest::header::HeaderMap::new();
    for (key, value) in headers {
        let name = reqwest::header::HeaderName::from_bytes(key.as_bytes())
            .map_err(|_| (Stage::EstablishSession, SessionError::Other))?;
        let mut field = reqwest::header::HeaderValue::from_str(value)
            .map_err(|_| (Stage::EstablishSession, SessionError::Other))?;
        field.set_sensitive(true);
        mapped.append(name, field);
    }
    apply_security_key_headers(&mut mapped);
    Ok(mapped)
}

fn security_key_client(
    mapped: reqwest::header::HeaderMap,
    apple_root: &[u8],
) -> Result<reqwest::Client, (Stage, SessionError)> {
    let root = reqwest::Certificate::from_der(apple_root)
        .map_err(|_| (Stage::EstablishSession, SessionError::Other))?;
    reqwest::Client::builder()
        .add_root_certificate(root)
        .http1_title_case_headers()
        .default_headers(mapped)
        .cookie_store(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|_| (Stage::EstablishSession, SessionError::Other))
}

pub async fn verify_provider_diagnose(
    headers: &[(String, String)],
    apple_root: &[u8],
    status: impl Fn(&str),
) -> Result<(), (Stage, SessionError)> {
    let mapped = provider_header_map(headers)?;
    verify_mapped(mapped, apple_root, status).await
}

fn serialize_web_challenge(c: &Challenge) -> String {
    json!({
        "encoded": c.encoded,
        "rpId": RP,
        "credentials": c.credentials.iter().map(|id| b64::STANDARD.encode(id)).collect::<Vec<_>>()
    })
    .to_string()
}

/// Fetch a challenge for a WebView WebAuthn ceremony. An initial /auth refusal
/// is tolerated because some accounts only expose the challenge on the key endpoint.
pub fn is_no_security_key(error: &(Stage, SessionError)) -> bool {
    matches!(error, (Stage::FetchChallenge, SessionError::NoSecurityKey))
}

pub async fn fetch_web_challenge(
    headers: &[(String, String)],
    apple_root: &[u8],
    status: impl Fn(&str),
) -> Result<String, (Stage, SessionError)> {
    let mapped = provider_header_map(headers)?;
    let client = security_key_client(mapped, apple_root)?;
    status("security-key: establishing verification session");
    let auth = client
        .get(AUTH)
        .send()
        .await
        .map_err(|e| (Stage::EstablishSession, classify_send(e)))?;
    let auth_body = read_body(auth)
        .await
        .map_err(|e| (Stage::EstablishSession, e))?;
    if let Ok(challenge) = parse(&auth_body) {
        return Ok(serialize_web_challenge(&challenge));
    }
    status("security-key: fetching challenge");
    let key = client
        .get(KEY)
        .send()
        .await
        .map_err(|e| (Stage::FetchChallenge, classify_send(e)))?;
    let key_status = key.status();
    let key_body = read_body(key)
        .await
        .map_err(|e| (Stage::FetchChallenge, e))?;
    if let Ok(challenge) = parse(&key_body) {
        return Ok(serialize_web_challenge(&challenge));
    }
    // A malformed challenge is not evidence that the account lacks a security
    // key; keep it as an error instead of triggering a verification-code flow.
    let marker = b"\"fsaChallenge\"";
    let has_marker = |body: &[u8]| body.windows(marker.len()).any(|w| w == marker);
    if has_marker(&auth_body) || has_marker(&key_body) {
        return Err((Stage::FetchChallenge, SessionError::Other));
    }
    if key_status.is_success() || matches!(key_status.as_u16(), 400 | 401 | 403 | 404) {
        return Err((Stage::FetchChallenge, SessionError::NoSecurityKey));
    }
    if !key_status.is_success() {
        return Err((
            Stage::FetchChallenge,
            SessionError::Http {
                status: key_status.as_u16(),
            },
        ));
    }
    Err((Stage::FetchChallenge, SessionError::Other))
}

fn web_challenge_from_json(text: &str) -> Result<Challenge, (Stage, SessionError)> {
    let value: Value =
        serde_json::from_str(text).map_err(|_| (Stage::GetAssertion, SessionError::Other))?;
    if value["rpId"].as_str() != Some(RP) {
        return Err((Stage::GetAssertion, SessionError::Other));
    }
    let encoded = value["encoded"]
        .as_str()
        .ok_or((Stage::GetAssertion, SessionError::Other))?;
    let bytes = decode(encoded).map_err(|_| (Stage::GetAssertion, SessionError::Other))?;
    if !(16..=1024).contains(&bytes.len()) {
        return Err((Stage::GetAssertion, SessionError::Other));
    }
    let ids = value["credentials"]
        .as_array()
        .ok_or((Stage::GetAssertion, SessionError::Other))?;
    if !(1..=64).contains(&ids.len()) {
        return Err((Stage::GetAssertion, SessionError::Other));
    }
    let credentials = ids
        .iter()
        .map(|id| {
            let raw = id
                .as_str()
                .ok_or((Stage::GetAssertion, SessionError::Other))?;
            let bytes = decode(raw).map_err(|_| (Stage::GetAssertion, SessionError::Other))?;
            if !(1..=1024).contains(&bytes.len()) {
                return Err((Stage::GetAssertion, SessionError::Other));
            }
            Ok(bytes)
        })
        .collect::<Result<Vec<_>, (Stage, SessionError)>>()?;
    Ok(Challenge {
        encoded: encoded.to_owned(),
        bytes,
        credentials,
    })
}

fn serialized_web_assertion(text: &str) -> Result<Value, (Stage, SessionError)> {
    let value: Value =
        serde_json::from_str(text).map_err(|_| (Stage::SubmitAssertion, SessionError::Other))?;
    for key in [
        "credentialID",
        "authenticatorData",
        "signature",
        "clientData",
    ] {
        let raw = value[key]
            .as_str()
            .ok_or((Stage::SubmitAssertion, SessionError::Other))?;
        decode(raw).map_err(|_| (Stage::SubmitAssertion, SessionError::Other))?;
    }
    if let Some(user) = value.get("userHandle").and_then(Value::as_str) {
        let raw = decode(user).map_err(|_| (Stage::SubmitAssertion, SessionError::Other))?;
        if raw.len() > 64 {
            return Err((Stage::SubmitAssertion, SessionError::Other));
        }
    }
    Ok(value)
}

/// Submit a WebView/WebAuthn assertion. Challenge and assertion are bounded
/// JSON emitted by fetch_web_challenge and the local WebView bridge.
pub async fn submit_web_assertion(
    headers: &[(String, String)],
    apple_root: &[u8],
    challenge_json: &str,
    assertion_json: &str,
    status: impl Fn(&str),
) -> Result<(), (Stage, SessionError)> {
    let challenge = web_challenge_from_json(challenge_json)?;
    let assertion = serialized_web_assertion(assertion_json)?;
    let credential = decode(assertion["credentialID"].as_str().unwrap())
        .map_err(|_| (Stage::SubmitAssertion, SessionError::Other))?;
    if !challenge.credentials.contains(&credential) {
        return Err((Stage::SubmitAssertion, SessionError::Other));
    }
    let client_data = assertion["clientData"].as_str().unwrap();
    let data_assertion = Assertion {
        authenticator_data: decode(assertion["authenticatorData"].as_str().unwrap())
            .map_err(|_| (Stage::SubmitAssertion, SessionError::Other))?,
        signature: decode(assertion["signature"].as_str().unwrap())
            .map_err(|_| (Stage::SubmitAssertion, SessionError::Other))?,
        credential,
        user: assertion
            .get("userHandle")
            .and_then(Value::as_str)
            .and_then(|s| decode(s).ok())
            .unwrap_or_default(),
    };
    let mut body = json!({
        "challenge": challenge.encoded, "rpId": RP,
        "clientData": client_data,
        "signatureData": b64::STANDARD.encode(&data_assertion.signature),
        "authenticatorData": b64::STANDARD.encode(&data_assertion.authenticator_data),
        "credentialID": b64::STANDARD.encode(&data_assertion.credential)
    });
    if !data_assertion.user.is_empty() {
        body["userHandle"] = b64::STANDARD.encode(&data_assertion.user).into();
    }
    status("security-key: submitting assertion");
    let mapped = provider_header_map(headers)?;
    let client = security_key_client(mapped, apple_root)?;
    response(
        client
            .post(KEY)
            .header("Accept", "application/json")
            .json(&body),
    )
    .await
    .map_err(|e| (Stage::SubmitAssertion, e))?;
    Ok(())
}

fn assertion_error(error: &str) -> SessionError {
    match error {
        "Windows security-key verification cancelled" => SessionError::Cancelled,
        _ => SessionError::Other,
    }
}

fn describe_failure((stage, error): (Stage, SessionError)) -> String {
    let detail = match error {
        SessionError::Http { status } => format!("security-key request refused (HTTP {status})"),
        SessionError::Connect => "security-key request failed (connection)".to_string(),
        SessionError::Timeout => "security-key request failed (timeout)".to_string(),
        SessionError::ResponseRead => "security-key response interrupted".to_string(),
        SessionError::ResponseTooLarge => "security-key response exceeds limit".to_string(),
        SessionError::Cancelled => "Windows security-key verification cancelled".to_string(),
        SessionError::NoSecurityKey => "no security-key challenge is available".to_string(),
        SessionError::Other => "security-key verification failed".to_string(),
    };
    match stage {
        Stage::EstablishSession => format!("establish session: {detail}"),
        Stage::FetchChallenge => format!("fetch challenge: {detail}"),
        Stage::GetAssertion => format!("collect assertion: {detail}"),
        Stage::SubmitAssertion => format!("submit assertion: {detail}"),
    }
}

async fn verify_mapped(
    mapped: reqwest::header::HeaderMap,
    apple_root: &[u8],
    status: impl Fn(&str),
) -> Result<(), (Stage, SessionError)> {
    let root = reqwest::Certificate::from_der(apple_root)
        .map_err(|_| (Stage::EstablishSession, SessionError::Other))?;
    let client = reqwest::Client::builder()
        .add_root_certificate(root)
        .http1_title_case_headers()
        .default_headers(mapped)
        .cookie_store(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|_| (Stage::EstablishSession, SessionError::Other))?;
    status("security-key: establishing verification session");
    response(client.get(AUTH))
        .await
        .map_err(|e| (Stage::EstablishSession, e))?;
    status("security-key: fetching challenge");
    let challenge = parse(
        &response(client.get(KEY))
            .await
            .map_err(|e| (Stage::FetchChallenge, e))?,
    )
    .map_err(|_| (Stage::FetchChallenge, SessionError::Other))?;
    let data = client_data(&challenge);
    status("security-key: use the Windows Security dialog (cancel there to stop)");
    let assertion =
        get_assertion(&challenge, &data).map_err(|e| (Stage::GetAssertion, assertion_error(&e)))?;
    let body = payload(&challenge, &data, assertion)
        .map_err(|_| (Stage::SubmitAssertion, SessionError::Other))?;
    status("security-key: submitting assertion");
    response(
        client
            .post(KEY)
            .header("Accept", "application/json")
            .json(&body),
    )
    .await
    .map_err(|e| (Stage::SubmitAssertion, e))?;
    Ok(())
}

#[cfg(windows)]
fn get_assertion(c: &Challenge, data: &[u8]) -> Result<Assertion, String> {
    windows::get_assertion(c, data)
}
#[cfg(not(windows))]
fn get_assertion(_: &Challenge, _: &[u8]) -> Result<Assertion, String> {
    Err("this experimental backend requires Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Value {
        json!({"rpId": RP, "challenge": b64::STANDARD.encode([42; 32]),
            "keyHandles": [b64::STANDARD.encode([7; 16])]})
    }
    fn wrap(v: Value) -> Vec<u8> {
        format!("<script>const a = {{\"fsaChallenge\":{v}}};</script>").into_bytes()
    }
    fn assertion() -> Assertion {
        let mut auth = Sha256::digest(RP.as_bytes()).to_vec();
        auth.extend_from_slice(&[1, 0, 0, 0, 0]);
        Assertion {
            authenticator_data: auth,
            signature: vec![1; 64],
            credential: vec![7; 16],
            user: vec![],
        }
    }
    #[test]
    fn security_key_headers_match_xcode_profile() {
        let headers = vec![
            ("User-Agent".to_string(), "akd/1.0".to_string()),
            ("X-MMe-Client-Info".to_string(), "<PC>".to_string()),
            ("Loc".to_string(), "en_US".to_string()),
            ("X-Apple-Identity-Token".to_string(), "token".to_string()),
        ];
        let mapped = verification_headers(&headers).unwrap();
        assert_eq!(mapped.get("User-Agent").unwrap(), "Xcode");
        assert_eq!(
            mapped.get("X-MMe-Client-Info").unwrap(),
            "<MacBookPro13,3> <Mac OS X;10.12.6;16G29> <com.apple.AuthKit/1 (com.apple.akd/1.0)>"
        );
        assert!(mapped.get("Loc").is_none());
        assert_eq!(mapped.get("X-Apple-Identity-Token").unwrap(), "token");
        assert_eq!(
            mapped.get("X-Apple-App-Info").unwrap(),
            "com.apple.gs.xcode.auth"
        );
        assert_eq!(mapped.get("X-Xcode-Version").unwrap(), "11.2 (11B41)");
    }
    #[test]
    fn html_challenge_and_client_data() {
        let c = parse(&wrap(fixture())).unwrap();
        let data: Value = serde_json::from_slice(&client_data(&c)).unwrap();
        assert_eq!(data["type"], "webauthn.get");
        assert_eq!(data["origin"], "https://idmsa.apple.com");
        assert_eq!(data["challenge"], b64::URL_SAFE_NO_PAD.encode([42; 32]));
        assert_eq!(data["crossOrigin"], true);
        assert_eq!(data["topOrigin"], "https://account.apple.com");
    }
    #[test]
    fn all_base64_variants() {
        for e in [
            b64::STANDARD,
            b64::STANDARD_NO_PAD,
            b64::URL_SAFE,
            b64::URL_SAFE_NO_PAD,
        ] {
            assert_eq!(decode(&e.encode([255; 32])).unwrap(), vec![255; 32]);
        }
        assert!(decode("not base64!").is_err());
    }
    #[test]
    fn reject_bad_challenges() {
        for (key, value) in [
            ("rpId", json!("evil.example")),
            ("challenge", json!("AA==")),
            ("keyHandles", json!([""])),
            ("keyHandles", json!([false])),
            ("keyHandles", json!(["%%%"])),
            ("keyHandles", json!("wrong type")),
        ] {
            let mut v = fixture();
            v[key] = value;
            assert!(parse(&wrap(v)).is_err(), "{key}");
        }
        assert!(parse(&vec![0; BODY_LIMIT + 1]).is_err());
        assert!(parse(b"no challenge").is_err());
        let single = wrap(fixture());
        let mut twice = single.clone();
        twice.extend(single.clone());
        assert!(parse(&twice).is_ok());
        let mut other = fixture();
        other["challenge"] = json!(b64::STANDARD.encode([9; 32]));
        let mut conflicting = single;
        conflicting.extend(wrap(other));
        assert!(parse(&conflicting).is_err());
        let mut v = fixture();
        v["keyHandles"] = json!(vec![b64::STANDARD.encode([7]); 65]);
        assert!(parse(&wrap(v)).is_err());
    }
    #[test]
    fn fallback_credentials() {
        let mut v = fixture();
        v.as_object_mut().unwrap().remove("keyHandles");
        v["allowedCredentials"] = format!(" {} ", b64::STANDARD.encode([7; 16])).into();
        assert_eq!(parse(&wrap(v)).unwrap().credentials, vec![vec![7; 16]]);
    }
    #[test]
    fn assertion_validation() {
        let c = parse(&wrap(fixture())).unwrap();
        let data = client_data(&c);
        let result = payload(&c, &data, assertion()).unwrap();
        assert!(result.get("userHandle").is_none());
        assert_eq!(
            decode(result["clientData"].as_str().unwrap()).unwrap(),
            data
        );
        let mut a = assertion();
        a.authenticator_data[0] ^= 1;
        assert!(payload(&c, &data, a).is_err());
        let mut a = assertion();
        a.authenticator_data[32] = 0;
        assert!(payload(&c, &data, a).is_err());
        let mut a = assertion();
        a.credential[0] ^= 1;
        assert!(payload(&c, &data, a).is_err());
        let mut a = assertion();
        a.signature.clear();
        assert!(payload(&c, &data, a).is_err());
        let mut a = assertion();
        a.authenticator_data.clear();
        assert!(payload(&c, &data, a).is_err());
    }
    #[test]
    fn structured_failure_maps_session_http_statuses() {
        for status in [401u16, 403, 429, 503] {
            assert_eq!(
                describe_failure((Stage::EstablishSession, SessionError::Http { status })),
                format!("establish session: security-key request refused (HTTP {status})")
            );
        }
    }
    #[test]
    fn structured_failure_distinguishes_transport_errors() {
        assert_eq!(
            describe_failure((Stage::EstablishSession, SessionError::Connect)),
            "establish session: security-key request failed (connection)"
        );
        assert_eq!(
            describe_failure((Stage::FetchChallenge, SessionError::Timeout)),
            "fetch challenge: security-key request failed (timeout)"
        );
        assert_eq!(
            describe_failure((Stage::SubmitAssertion, SessionError::ResponseRead)),
            "submit assertion: security-key response interrupted"
        );
        assert_eq!(
            describe_failure((Stage::FetchChallenge, SessionError::ResponseTooLarge)),
            "fetch challenge: security-key response exceeds limit"
        );
        assert_eq!(
            describe_failure((Stage::GetAssertion, SessionError::Cancelled)),
            "collect assertion: Windows security-key verification cancelled"
        );
        assert_eq!(
            describe_failure((Stage::FetchChallenge, SessionError::NoSecurityKey)),
            "fetch challenge: no security-key challenge is available"
        );
        assert!(is_no_security_key(&(
            Stage::FetchChallenge,
            SessionError::NoSecurityKey
        )));
        assert!(!is_no_security_key(&(
            Stage::GetAssertion,
            SessionError::NoSecurityKey
        )));
    }
    #[test]
    fn structured_failure_is_fixed_and_redacted() {
        // SessionError is Copy and carries only a numeric HTTP status, so no
        // response body, header, account, token or URL can reach the output.
        for stage in [
            Stage::EstablishSession,
            Stage::FetchChallenge,
            Stage::GetAssertion,
            Stage::SubmitAssertion,
        ] {
            for error in [
                SessionError::Http { status: 401 },
                SessionError::Http { status: 403 },
                SessionError::Http { status: 429 },
                SessionError::Connect,
                SessionError::Timeout,
                SessionError::ResponseRead,
                SessionError::ResponseTooLarge,
                SessionError::Cancelled,
                SessionError::NoSecurityKey,
                SessionError::Other,
            ] {
                let text = describe_failure((stage, error));
                for forbidden in [
                    "://",
                    "Authorization",
                    "Cookie",
                    "Bearer",
                    "gsa.apple.com",
                    "@apple",
                    "token",
                    "password",
                ] {
                    assert!(!text.contains(forbidden), "{text}");
                }
                assert!(text.len() < 128, "{text}");
            }
        }
    }
}
