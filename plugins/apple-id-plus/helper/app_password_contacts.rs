// Apple ID Plus: app passwords go only to Apple's HTTPS CardDAV origins.
fn app_password_url(url: &reqwest::Url) -> bool {
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    ["icloud.com", "icloud.com.cn"].iter().any(|suffix| {
        let Some(label) = host.strip_suffix(suffix).and_then(|s| s.strip_suffix('.')) else {
            return false;
        };
        label == "contacts"
            || label
                .strip_prefix('p')
                .and_then(|s| s.strip_suffix("-contacts"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn resolve_href(app_password: bool, base: &str, href: &str) -> Result<String, String> {
    if !app_password {
        return Ok(absolute(base, href));
    }
    let url = reqwest::Url::parse(base)
        .and_then(|u| u.join(&unescape(href)))
        .map_err(|_| "invalid CardDAV resource URL")?;
    if !app_password_url(&url) {
        return Err("unexpected CardDAV resource origin".into());
    }
    Ok(url.to_string())
}

async fn contacts_dav(
    app_password: bool,
    method: &str,
    url: &str,
    auth: &str,
    depth: &str,
    body: &str,
) -> Result<(u16, String, String), String> {
    if !app_password {
        return dav(method, url, auth, depth, body)
            .await
            .map(|(status, xml)| (status, xml, url.into()));
    }
    static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let client = HTTP.get_or_init(|| {
        reqwest::Client::builder()
            .add_root_certificate(
                reqwest::Certificate::from_der(crate::http::APPLE_ROOT_CA)
                    .expect("bundled Apple Root CA"),
            )
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .expect("CardDAV HTTP client")
    });
    let method =
        reqwest::Method::from_bytes(method.as_bytes()).map_err(|_| "invalid CardDAV method")?;
    let mut url = reqwest::Url::parse(url).map_err(|_| "invalid CardDAV URL")?;
    let mut tried_partition = false;
    for _ in 0..=5 {
        if !app_password_url(&url) {
            return Err("refusing credentials for an unexpected CardDAV origin".into());
        }
        let mut auth = reqwest::header::HeaderValue::from_str(auth)
            .map_err(|_| "invalid CardDAV authorization")?;
        auth.set_sensitive(true);
        let mut response = match client
            .request(method.clone(), url.clone())
            .header(reqwest::header::AUTHORIZATION, auth)
            .header("Depth", depth)
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(body.to_owned())
            .send()
            .await
        {
            Ok(r) => r,
            Err(_) if !tried_partition => {
                tried_partition = true;
                url = mainland_partition(url.as_str())
                    .and_then(|s| reqwest::Url::parse(&s).ok())
                    .ok_or("CardDAV connection failed")?;
                continue;
            }
            Err(_) => return Err("CardDAV connection failed".into()),
        };
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 307 | 308) {
            url = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|s| s.to_str().ok())
                .and_then(|s| url.join(s).ok())
                .ok_or("invalid CardDAV redirect")?;
            continue;
        }
        if status != 207 {
            return Ok((status, String::new(), url.to_string()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "CardDAV response interrupted")?
        {
            if bytes.len().saturating_add(chunk.len()) > 32 * 1024 * 1024 {
                return Err("CardDAV response too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let xml = String::from_utf8(bytes).map_err(|_| "invalid CardDAV response")?;
        // Don't interpret a truncated/malformed REPORT as an empty address book.
        let tail = xml.trim_end().rsplit('<').next().unwrap_or_default();
        if !tail.starts_with('/')
            || tail
                .strip_suffix('>')
                .and_then(|s| s.rsplit([':', '/']).next())
                != Some("multistatus")
        {
            return Err("incomplete CardDAV multistatus".into());
        }
        return Ok((status, xml, url.to_string()));
    }
    Err("too many CardDAV redirects".into())
}

pub async fn sync_app_password(out: &Path, input: &serde_json::Value) -> Result<String, String> {
    let email = input["email"].as_str().unwrap_or_default();
    let password = input["password"].as_str().unwrap_or_default();
    if email.is_empty()
        || email.len() > 254
        || !email.contains('@')
        || email.contains(':')
        || password.is_empty()
        || password.len() > 128
        || email.chars().chain(password.chars()).any(char::is_control)
    {
        return Err("invalid CardDAV credentials".into());
    }
    let auth = format!("Basic {}", b64(&format!("{email}:{password}")));
    let (cards, ids, _) = read_address_books(&[auth], None).await?;
    store_contacts(out, cards, ids, None)
}

#[cfg(test)]
mod app_password_tests {
    use super::*;

    #[test]
    fn discovery_resolves_relative_urls_against_the_redirected_shard() {
        let shard = "https://p218-contacts.icloud.com.cn/123/principal/";
        assert_eq!(
            resolve_href(true, shard, "../carddavhome/").unwrap(),
            "https://p218-contacts.icloud.com.cn/123/carddavhome/"
        );
        assert!(resolve_href(true, shard, "//example.org/").is_err());
    }

    #[test]
    fn accepts_only_apple_contacts_origins() {
        for uri in [
            "https://contacts.icloud.com/",
            "https://p218-contacts.icloud.com.cn:443/home",
        ] {
            assert!(app_password_url(&reqwest::Url::parse(uri).unwrap()));
        }
        for uri in [
            "http://contacts.icloud.com/",
            "https://contacts.icloud.com:8000/",
            "https://contacts.icloud.com.example.com/",
            "https://contacts.icloud.com@example.com/",
            "https://user@contacts.icloud.com/",
            "https://www.icloud.com/",
        ] {
            assert!(!app_password_url(&reqwest::Url::parse(uri).unwrap()));
        }
    }
}
