//! Extra auth signing helpers: OAuth1, Hawk, AWS SigV4, EdgeGrid, NTLM (Type1 stub).
//! Partial parity with postman-runtime auth kinds — see FEATURES.md.

use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

use super::auth_fields::{get, in_query, is_on};
use super::request::{AuthConfig, AuthType, BodyMode, KeyValue, RequestDraft};

type HmacSha1 = Hmac<Sha1>;
type HmacSha256 = Hmac<Sha256>;

/// Value the user fixed on the Authorization tab, or a fresh one.
fn fixed_or(draft: &RequestDraft, key: &str, fresh: impl FnOnce() -> String) -> String {
    let typed = get(&draft.auth, key);
    if typed.is_empty() { fresh() } else { typed }
}

/// Adds parameters to a URL that may already have a query and a fragment.
pub fn append_query(url: &str, pairs: &[(&str, &str)]) -> String {
    let (base, fragment) = url.split_once('#').map_or((url, None), |(b, f)| (b, Some(f)));
    let mut out = base.to_string();
    for (k, v) in pairs {
        out.push(if !out.contains('?') { '?' } else if out.ends_with(['?', '&']) { '\0' } else { '&' });
        out = out.trim_end_matches('\0').to_string();
        out.push_str(&format!("{}={}", pct_encode(k), pct_encode(v)));
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

fn safe_hmac_sha256(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let mut mac = HmacSha256::new_from_slice(key).ok()?;
    mac.update(data);
    Some(mac.finalize().into_bytes().to_vec())
}

fn safe_hmac_sha1(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let mut mac = HmacSha1::new_from_slice(key).ok()?;
    mac.update(data);
    Some(mac.finalize().into_bytes().to_vec())
}

/// Inject Authorization (and related) headers for advanced auth types.
pub fn inject_extra_auth(draft: &mut RequestDraft, log: &mut Vec<String>) {
    match draft.auth.auth_type {
        AuthType::Oauth1 => inject_oauth1(draft, log),
        AuthType::Hawk => inject_hawk(draft, log),
        AuthType::AwsSigV4 => inject_aws_sigv4(draft, log),
        AuthType::EdgeGrid => inject_edgegrid(draft, log),
        AuthType::Ntlm => {
            // Type1 negotiate header — full challenge/response needs connection reuse.
            let type1 = ntlm_type1_message(&draft.auth.username);
            draft.headers.push(KeyValue::new(
                "Authorization",
                format!("NTLM {type1}"),
            ));
            log.push(
                "auth: NTLM Type1 negotiate injected (full handshake needs keep-alive 401 loop — partial)"
                    .into(),
            );
        }
        _ => {}
    }
}

fn inject_oauth1(draft: &mut RequestDraft, log: &mut Vec<String>) {
    let consumer_key = draft.auth.extra.key.clone();
    let consumer_secret = draft.auth.extra.secret.clone();
    let token = draft.auth.extra.token.clone();
    let token_secret = draft.auth.extra.token_secret.clone();
    let method = if draft.auth.extra.signature_method.is_empty() {
        "HMAC-SHA1".to_string()
    } else {
        draft.auth.extra.signature_method.clone()
    };

    if consumer_key.is_empty() {
        log.push("auth: oauth1 skipped (empty consumer key)".into());
        return;
    }

    let nonce = fixed_or(draft, "nonce", || format!("{:x}", uuid::Uuid::new_v4().as_u128()));
    let timestamp = fixed_or(draft, "timestamp", || chrono::Utc::now().timestamp().to_string());
    let version = fixed_or(draft, "version", || "1.0".into());
    let (callback, verifier, realm) =
        (get(&draft.auth, "callback"), get(&draft.auth, "verifier"), get(&draft.auth, "realm"));
    let url = draft.url.split('?').next().unwrap_or(&draft.url);

    let mut params: Vec<(String, String)> = vec![
        ("oauth_consumer_key".into(), consumer_key.clone()),
        ("oauth_nonce".into(), nonce.clone()),
        ("oauth_signature_method".into(), method.clone()),
        ("oauth_timestamp".into(), timestamp.clone()),
        ("oauth_version".into(), version),
    ];
    for (key, v) in [("oauth_token", token), ("oauth_callback", callback), ("oauth_verifier", verifier)] {
        if !v.is_empty() {
            params.push((key.into(), v));
        }
    }
    let mut sent = params.clone();
    // A urlencoded body is part of the signature (RFC 5849, 3.4.1.3).
    if draft.body_mode == BodyMode::Urlencoded {
        for f in draft.body_urlencoded.iter().filter(|f| f.enabled && !f.key.is_empty()) {
            params.push((f.key.clone(), f.value.clone()));
        }
    }
    // Include query params from URL for base string
    if let Some(q) = draft.url.split_once('?').map(|(_, q)| q) {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                params.push((pct_decode_lite(k), pct_decode_lite(v)));
            }
        }
    }
    params.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let param_str = params
        .iter()
        .map(|(k, v)| format!("{}={}", pct_encode(k), pct_encode(v)))
        .collect::<Vec<_>>()
        .join("&");

    let base = format!(
        "{}&{}&{}",
        draft.method.as_str(),
        pct_encode(url),
        pct_encode(&param_str)
    );
    let key = format!(
        "{}&{}",
        pct_encode(&consumer_secret),
        pct_encode(&token_secret)
    );

    let signature = match method.to_uppercase().as_str() {
        "PLAINTEXT" => key.clone(),
        "HMAC-SHA256" => safe_hmac_sha256(key.as_bytes(), base.as_bytes())
            .map(|b| base64_encode(&b))
            .unwrap_or_default(),
        "HMAC-SHA512" => Hmac::<Sha512>::new_from_slice(key.as_bytes())
            .map(|mut mac| {
                mac.update(base.as_bytes());
                base64_encode(&mac.finalize().into_bytes())
            })
            .unwrap_or_default(),
        _ => safe_hmac_sha1(key.as_bytes(), base.as_bytes())
            .map(|b| base64_encode(&b))
            .unwrap_or_default(),
    };

    sent.push(("oauth_signature".into(), signature));
    if in_query(&draft.auth) {
        let pairs: Vec<(&str, &str)> = sent.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        draft.url = append_query(&draft.url, &pairs);
        log.push("auth: oauth1 signature added to the URL".into());
        return;
    }
    let mut parts: Vec<String> = sent.iter().map(|(k, v)| format!("{k}=\"{}\"", pct_encode(v))).collect();
    if !realm.is_empty() {
        parts.insert(0, format!("realm=\"{realm}\""));
    }
    draft.headers.push(KeyValue::new("Authorization", format!("OAuth {}", parts.join(", "))));
    log.push("auth: oauth1 Authorization injected".into());
}

fn inject_hawk(draft: &mut RequestDraft, log: &mut Vec<String>) {
    let id = draft.auth.extra.key.clone();
    let key = draft.auth.extra.secret.clone();
    if id.is_empty() || key.is_empty() {
        log.push("auth: hawk skipped (need id + key)".into());
        return;
    }
    let algo = if draft.auth.extra.algorithm.is_empty() {
        "sha256"
    } else {
        draft.auth.extra.algorithm.as_str()
    };
    let ts = fixed_or(draft, "timestamp", || chrono::Utc::now().timestamp().to_string());
    let nonce = fixed_or(draft, "nonce", || format!("{:08x}", uuid::Uuid::new_v4().as_u128() as u32));
    let (app, dlg) = (get(&draft.auth, "app"), get(&draft.auth, "delegation"));
    let hash = if is_on(&draft.auth, "includePayloadHash") {
        let content_type = draft
            .headers
            .iter()
            .find(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"))
            .map(|h| h.value.split(';').next().unwrap_or_default().trim().to_ascii_lowercase())
            .unwrap_or_default();
        let payload = format!("hawk.1.payload\n{content_type}\n{}\n", draft.body);
        if algo == "sha1" {
            base64_encode(&Sha1::digest(payload.as_bytes()))
        } else {
            base64_encode(&Sha256::digest(payload.as_bytes()))
        }
    } else {
        String::new()
    };
    let (host, port, path) = hawk_parts(&draft.url);
    let ext = draft.auth.extra.ext.clone();

    // Hawk MAC: header newline-form
    let mut normalized = format!(
        "hawk.1.header\n{ts}\n{nonce}\n{}\n{path}\n{host}\n{port}\n{hash}\n{ext}\n",
        draft.method.as_str().to_uppercase()
    );
    if !app.is_empty() {
        normalized.push_str(&format!("{app}\n{dlg}\n"));
    }
    let mac = match algo {
        "sha1" => safe_hmac_sha1(key.as_bytes(), normalized.as_bytes())
            .map(|b| base64_encode(&b))
            .unwrap_or_default(),
        _ => safe_hmac_sha256(key.as_bytes(), normalized.as_bytes())
            .map(|b| base64_encode(&b))
            .unwrap_or_default(),
    };
    let mut hdr = format!("Hawk id=\"{id}\", ts=\"{ts}\", nonce=\"{nonce}\", mac=\"{mac}\"");
    for (key, v) in [("hash", &hash), ("ext", &ext), ("app", &app), ("dlg", &dlg)] {
        if !v.is_empty() && (key != "dlg" || !app.is_empty()) {
            hdr.push_str(&format!(", {key}=\"{v}\""));
        }
    }
    draft
        .headers
        .push(KeyValue::new("Authorization", hdr));
    log.push(format!("auth: hawk ({algo}) injected"));
}

fn inject_aws_sigv4(draft: &mut RequestDraft, log: &mut Vec<String>) {
    let access_key = draft.auth.extra.key.clone();
    let secret_key = draft.auth.extra.secret.clone();
    if access_key.is_empty() || secret_key.is_empty() {
        log.push("auth: aws sigv4 skipped (need access + secret key)".into());
        return;
    }
    let region = if draft.auth.extra.region.is_empty() {
        "us-east-1"
    } else {
        draft.auth.extra.region.as_str()
    };
    let service = if draft.auth.extra.service.is_empty() {
        "execute-api"
    } else {
        draft.auth.extra.service.as_str()
    };
    let session = draft.auth.extra.token.clone();
    if in_query(&draft.auth) {
        draft.url = aws_presigned_url(draft, region, service, chrono::Utc::now());
        log.push(format!("auth: aws sigv4 ({service}/{region}) added to the URL"));
        return;
    }

    let now = chrono::Utc::now();
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date_stamp = now.format("%Y%m%d").to_string();

    let (host, path, query) = aws_url_parts(&draft.url);
    let payload = match draft.body_mode {
        super::request::BodyMode::None => Vec::new(),
        super::request::BodyMode::Binary => Vec::new(), // filled later; sign empty here if path body
        _ => draft.body.as_bytes().to_vec(),
    };
    let payload_hash = hex::encode(Sha256::digest(&payload));

    if !draft
        .headers
        .iter()
        .any(|h| h.key.eq_ignore_ascii_case("x-amz-date"))
    {
        draft
            .headers
            .push(KeyValue::new("x-amz-date", amz_date.clone()));
    }
    if !draft
        .headers
        .iter()
        .any(|h| h.key.eq_ignore_ascii_case("host"))
    {
        draft.headers.push(KeyValue::new("Host", host.clone()));
    }
    if !session.is_empty() {
        draft
            .headers
            .push(KeyValue::new("x-amz-security-token", session.clone()));
    }

    let mut signed_headers_list: Vec<String> = draft
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.is_empty())
        .map(|h| h.key.to_ascii_lowercase())
        .collect();
    signed_headers_list.push("host".into());
    signed_headers_list.sort();
    signed_headers_list.dedup();
    let signed_headers = signed_headers_list.join(";");

    let mut canonical_headers = String::new();
    for name in &signed_headers_list {
        let val = if name == "host" {
            host.clone()
        } else {
            draft
                .headers
                .iter()
                .find(|h| h.key.eq_ignore_ascii_case(name))
                .map(|h| h.value.trim().to_string())
                .unwrap_or_default()
        };
        canonical_headers.push_str(&format!("{name}:{val}\n"));
    }

    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        draft.method.as_str(),
        if path.is_empty() { "/" } else { &path },
        query,
        canonical_headers,
        signed_headers,
        payload_hash
    );
    let canonical_hash = hex::encode(Sha256::digest(canonical_request.as_bytes()));
    let credential_scope = format!("{date_stamp}/{region}/{service}/aws4_request");
    let string_to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{credential_scope}\n{canonical_hash}");

    let signing_key = aws_signing_key(&secret_key, &date_stamp, region, service);
    let signature = match safe_hmac_sha256(&signing_key, string_to_sign.as_bytes()) {
        Some(sig) => hex::encode(sig),
        None => {
            log.push("auth: aws sigv4 signature failed".into());
            String::new()
        }
    };

    let auth = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );
    draft
        .headers
        .push(KeyValue::new("Authorization", auth));
    log.push(format!("auth: aws sigv4 ({service}/{region}) injected"));
}

/// Signature in the query string, as in a presigned URL valid for a day.
fn aws_presigned_url(draft: &RequestDraft, region: &str, service: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let x = &draft.auth.extra;
    let (amz_date, day) = (now.format("%Y%m%dT%H%M%SZ").to_string(), now.format("%Y%m%d").to_string());
    let scope = format!("{day}/{region}/{service}/aws4_request");
    let credential = format!("{}/{scope}", x.key);
    let mut pairs = vec![
        ("X-Amz-Algorithm", "AWS4-HMAC-SHA256"),
        ("X-Amz-Credential", credential.as_str()),
        ("X-Amz-Date", amz_date.as_str()),
        ("X-Amz-Expires", "86400"),
        ("X-Amz-SignedHeaders", "host"),
    ];
    if !x.token.is_empty() {
        pairs.push(("X-Amz-Security-Token", x.token.as_str()));
    }
    let url = append_query(draft.url.split('#').next().unwrap_or_default(), &pairs);
    let (host, path, query) = aws_url_parts(&url);
    let mut sorted: Vec<&str> = query.split('&').filter(|p| !p.is_empty()).collect();
    sorted.sort_unstable();
    // Only S3 takes a request whose body is not signed.
    let payload = if service == "s3" { "UNSIGNED-PAYLOAD".into() } else { hex::encode(Sha256::digest(draft.body.as_bytes())) };
    let canonical =
        format!("{}\n{path}\n{}\nhost:{host}\n\nhost\n{payload}", draft.method.as_str(), sorted.join("&"));
    let to_sign =
        format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", hex::encode(Sha256::digest(canonical.as_bytes())));
    let key = aws_signing_key(&x.secret, &day, region, service);
    let signature = safe_hmac_sha256(&key, to_sign.as_bytes()).map(hex::encode).unwrap_or_default();
    append_query(&url, &[("X-Amz-Signature", &signature)])
}

fn inject_edgegrid(draft: &mut RequestDraft, log: &mut Vec<String>) {
    let client_token = draft.auth.extra.key.clone();
    let client_secret = draft.auth.extra.secret.clone();
    let access_token = draft.auth.extra.token.clone();
    let host = if !draft.auth.extra.token_secret.is_empty() {
        draft.auth.extra.token_secret.clone()
    } else {
        draft
            .url
            .split("://")
            .nth(1)
            .unwrap_or("")
            .split('/')
            .next()
            .unwrap_or("")
            .to_string()
    };
    if client_token.is_empty() || client_secret.is_empty() || access_token.is_empty() {
        log.push("auth: edgegrid skipped (need client_token, client_secret, access_token)".into());
        return;
    }
    let timestamp = fixed_or(draft, "timestamp", || chrono::Utc::now().format("%Y%m%dT%H:%M:%S+0000").to_string());
    let nonce = fixed_or(draft, "nonce", || uuid::Uuid::new_v4().to_string());
    // Base URL may be typed with its scheme.
    let host = host.trim_end_matches('/').rsplit("://").next().unwrap_or_default().to_string();
    let signed_headers: String = get(&draft.auth, "headersToSign")
        .split(',')
        .map(str::trim)
        .filter_map(|name| draft.headers.iter().find(|h| h.enabled && h.key.eq_ignore_ascii_case(name)))
        .map(|h| format!("{}:{}\t", h.key.to_ascii_lowercase(), h.value.split_whitespace().collect::<Vec<_>>().join(" ")))
        .collect();
    let path_query = {
        let rest = draft.url.split("://").nth(1).unwrap_or(&draft.url);
        rest.find('/')
            .map(|i| &rest[i..])
            .unwrap_or("/")
            .to_string()
    };
    // EdgeGrid data-to-sign (simplified EG1)
    let body_hash = {
        let b = draft.body.as_bytes();
        if b.is_empty() {
            String::new()
        } else {
            let mut hasher = Sha256::new();
            hasher.update(b);
            base64_encode(&hasher.finalize())
        }
    };
    let scheme = draft.url.split("://").next().unwrap_or("https").to_ascii_lowercase();
    // Only POST bodies are hashed.
    let body_hash = if draft.method == super::request::HttpMethod::Post { body_hash } else { String::new() };
    let auth = format!(
        "EG1-HMAC-SHA256 client_token={client_token};access_token={access_token};timestamp={timestamp};nonce={nonce};"
    );
    let data_to_sign = format!(
        "{}\t{scheme}\t{host}\t{path_query}\t{signed_headers}\t{body_hash}\t{auth}",
        draft.method.as_str().to_ascii_uppercase()
    );
    // Signing key = HMAC(client_secret, timestamp)
    let Some(signing_key) = safe_hmac_sha256(client_secret.as_bytes(), timestamp.as_bytes()) else {
        log.push("auth: edgegrid key derivation failed".into());
        return;
    };
    let signing_key = base64_encode(&signing_key);
    let Some(sig_bytes) = safe_hmac_sha256(signing_key.as_bytes(), data_to_sign.as_bytes()) else {
        log.push("auth: edgegrid signing failed".into());
        return;
    };
    let signature = base64_encode(&sig_bytes);
    let hdr = format!(
        "EG1-HMAC-SHA256 client_token={client_token};access_token={access_token};timestamp={timestamp};nonce={nonce};signature={signature}"
    );
    draft
        .headers
        .push(KeyValue::new("Authorization", hdr));
    log.push("auth: edgegrid EG1 injected".into());
}

fn aws_signing_key(secret: &str, date: &str, region: &str, service: &str) -> Vec<u8> {
    let k_date = match safe_hmac_sha256(format!("AWS4{secret}").as_bytes(), date.as_bytes()) {
        Some(k) => k,
        None => return Vec::new(),
    };
    let k_region = match safe_hmac_sha256(&k_date, region.as_bytes()) {
        Some(k) => k,
        None => return Vec::new(),
    };
    let k_service = match safe_hmac_sha256(&k_region, service.as_bytes()) {
        Some(k) => k,
        None => return Vec::new(),
    };
    safe_hmac_sha256(&k_service, b"aws4_request").unwrap_or_default()
}

fn aws_url_parts(url: &str) -> (String, String, String) {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let (host_port, path_q) = rest
        .split_once('/')
        .map(|(h, p)| (h, format!("/{p}")))
        .unwrap_or((rest, "/".into()));
    let host = host_port.to_string();
    let (path, query) = path_q
        .split_once('?')
        .map(|(p, q)| (p.to_string(), q.to_string()))
        .unwrap_or((path_q, String::new()));
    (host, path, query)
}

fn hawk_parts(url: &str) -> (String, String, String) {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let scheme_https = url.starts_with("https");
    let (host_port, path) = rest
        .split_once('/')
        .map(|(h, p)| (h, format!("/{p}")))
        .unwrap_or((rest, "/".into()));
    // The resource includes the query, not the fragment.
    let path = path.split('#').next().unwrap_or(&path).to_string();
    if let Some((h, p)) = host_port.split_once(':') {
        (h.to_string(), p.to_string(), path)
    } else {
        (
            host_port.to_string(),
            if scheme_https { "443" } else { "80" }.into(),
            path,
        )
    }
}

fn ntlm_type1_message(domain_user: &str) -> String {
    // Minimal Type 1 NTLMSSP negotiate (flags OEM + NTLM + Unicode).
    let mut msg = Vec::new();
    msg.extend_from_slice(b"NTLMSSP\0");
    msg.extend_from_slice(&1u32.to_le_bytes()); // type 1
    msg.extend_from_slice(&0x0008_8207u32.to_le_bytes()); // flags
    // domain / workstation empty buffers
    for _ in 0..4 {
        msg.extend_from_slice(&0u16.to_le_bytes()); // len
        msg.extend_from_slice(&0u16.to_le_bytes()); // maxlen
        msg.extend_from_slice(&0u32.to_le_bytes()); // offset
    }
    let _ = domain_user; // username used in Type3 only
    base64_encode(&msg)
}

fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn pct_decode_lite(s: &str) -> String {
    urlencoding::decode(s)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| s.to_string())
}

pub fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Human labels for AuthConfig (pipeline logs).
pub fn auth_type_label(t: AuthType) -> &'static str {
    match t {
        AuthType::NoAuth => "noauth",
        AuthType::Inherit => "inherit",
        AuthType::Bearer => "bearer",
        AuthType::Basic => "basic",
        AuthType::ApiKey => "apikey",
        AuthType::Digest => "digest",
        AuthType::Oauth2 => "oauth2",
        AuthType::Oauth1 => "oauth1",
        AuthType::Hawk => "hawk",
        AuthType::Ntlm => "ntlm",
        AuthType::AwsSigV4 => "aws_sigv4",
        AuthType::EdgeGrid => "edgegrid",
        AuthType::Jwt => "jwt",
        AuthType::Asap => "asap",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::request::AuthExtra;

    #[test]
    fn query_parameters_are_added_before_the_fragment() {
        assert_eq!(append_query("http://a/b#c", &[("k", "v w"), ("x", "1")]), "http://a/b?k=v%20w&x=1#c");
        assert_eq!(append_query("http://a/b?q=1", &[("k", "v")]), "http://a/b?q=1&k=v");
        assert_eq!(append_query("http://a/b?", &[("k", "v")]), "http://a/b?k=v");
    }

    #[test]
    fn aws_presigned_url_matches_the_aws_example() {
        let mut d = RequestDraft { url: "https://examplebucket.s3.amazonaws.com/test.txt".into(), ..Default::default() };
        d.auth.auth_type = AuthType::AwsSigV4;
        d.auth.extra.key = "AKIAIOSFODNN7EXAMPLE".into();
        d.auth.extra.secret = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into();
        let at = chrono::DateTime::parse_from_rfc3339("2013-05-24T00:00:00Z").unwrap().to_utc();
        let url = aws_presigned_url(&d, "us-east-1", "s3", at);
        assert!(url.ends_with("X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"), "{url}");
    }

    #[test]
    fn hawk_matches_the_specification() {
        let mut d = RequestDraft { url: "http://example.com:8000/resource/1?b=1&a=2".into(), ..Default::default() };
        d.auth.auth_type = AuthType::Hawk;
        for (k, v) in [
            ("authId", "dh37fgj492je"),
            ("authKey", "werxhqb98rpaxn39848xrunpaw3489ruxnpa98w4rxn"),
            ("timestamp", "1353832234"),
            ("nonce", "j4h3g2"),
            ("extraData", "some-app-ext-data"),
        ] {
            crate::core::auth_fields::set(&mut d.auth, k, v.into());
        }
        inject_extra_auth(&mut d, &mut Vec::new());
        let header = &d.headers.iter().find(|h| h.key == "Authorization").unwrap().value;
        assert!(header.contains("mac=\"6R4rV5iE+NPoym+WwjeHzjAGXUtLNIxmo1vpMofpLAE=\""), "{header}");
    }

    #[test]
    fn oauth1_sets_authorization() {
        let mut d = RequestDraft {
            url: "https://api.example.com/resource".into(),
            ..Default::default()
        };
        d.auth.auth_type = AuthType::Oauth1;
        d.auth.extra = AuthExtra {
            key: "ck".into(),
            secret: "cs".into(),
            token: "tk".into(),
            token_secret: "ts".into(),
            signature_method: "HMAC-SHA1".into(),
            ..Default::default()
        };
        let mut log = Vec::new();
        inject_extra_auth(&mut d, &mut log);
        assert!(d
            .headers
            .iter()
            .any(|h| h.key == "Authorization" && h.value.starts_with("OAuth ")));
    }

    #[test]
    fn hawk_sets_authorization() {
        let mut d = RequestDraft {
            url: "https://example.com/resource".into(),
            ..Default::default()
        };
        d.auth.auth_type = AuthType::Hawk;
        d.auth.extra.key = "dh37fgj492je".into();
        d.auth.extra.secret = "werxhqb98rpaxn39848xrunpaw3489ruxnpa98w4rxn".into();
        let mut log = Vec::new();
        inject_extra_auth(&mut d, &mut log);
        assert!(d
            .headers
            .iter()
            .any(|h| h.value.starts_with("Hawk ")));
    }

    #[test]
    fn aws_sigv4_sets_authorization() {
        let mut d = RequestDraft {
            method: crate::core::request::HttpMethod::Get,
            url: "https://service.region.amazonaws.com/path".into(),
            ..Default::default()
        };
        d.auth.auth_type = AuthType::AwsSigV4;
        d.auth.extra.key = "AKID".into();
        d.auth.extra.secret = "secret".into();
        d.auth.extra.region = "us-east-1".into();
        d.auth.extra.service = "service".into();
        let mut log = Vec::new();
        inject_extra_auth(&mut d, &mut log);
        assert!(d
            .headers
            .iter()
            .any(|h| h.value.starts_with("AWS4-HMAC-SHA256")));
    }
}
