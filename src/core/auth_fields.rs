//! Fields of every authorization type, under the names Postman uses in collection files.
//!
//! One table drives the Authorization form, import and export, sync, and variable resolution,
//! so a field added here works in all of them.

use serde_json::{json, Value};

use super::request::{AuthConfig, AuthType};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    /// Masked, and never synced or shared.
    Secret,
    /// Several lines, such as a key or a payload.
    Area,
    SecretArea,
    Check,
    /// The first option is the default.
    Choice(&'static [&'static str]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthField {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
    pub placeholder: &'static str,
    pub advanced: bool,
}

impl AuthField {
    pub fn is_secret(&self) -> bool {
        matches!(self.kind, FieldKind::Secret | FieldKind::SecretArea)
    }
}

const fn field(key: &'static str, label: &'static str, kind: FieldKind, placeholder: &'static str) -> AuthField {
    AuthField { key, label, kind, placeholder, advanced: false }
}

const fn more(key: &'static str, label: &'static str, kind: FieldKind, placeholder: &'static str) -> AuthField {
    AuthField { key, label, kind, placeholder, advanced: true }
}

use FieldKind::{Area, Check, Choice, Secret, SecretArea, Text};

pub const JWT_ALGORITHMS: &[&str] = &[
    "HS256", "HS384", "HS512", "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384",
];
const ASAP_ALGORITHMS: &[&str] = &["RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384"];
const ADD_TO: &[&str] = &["header", "query"];

const BEARER: &[AuthField] = &[field("token", "Token", Secret, "Token")];
const BASIC: &[AuthField] = &[
    field("username", "Username", Text, "Username"),
    field("password", "Password", Secret, "Password"),
];
const API_KEY: &[AuthField] = &[
    field("key", "Key", Text, "X-Api-Key"),
    field("value", "Value", Secret, "Value"),
    field("in", "Add to", Choice(ADD_TO), ""),
];
const DIGEST: &[AuthField] = &[
    field("username", "Username", Text, "Username"),
    field("password", "Password", Secret, "Password"),
    more("disableRetryRequest", "Do not answer the server's challenge", Check, ""),
    more("realm", "Realm", Text, "testrealm@example.com"),
    more("nonce", "Nonce", Text, "Nonce"),
    more("algorithm", "Algorithm", Choice(&["MD5", "MD5-sess"]), ""),
    more("qop", "qop", Text, "auth"),
    more("nonceCount", "Nonce Count", Text, "00000001"),
    more("clientNonce", "Client Nonce", Text, "Client nonce"),
    more("opaque", "Opaque", Text, "Opaque"),
];
const OAUTH1: &[AuthField] = &[
    field("signatureMethod", "Signature Method", Choice(&["HMAC-SHA1", "HMAC-SHA256", "HMAC-SHA512", "PLAINTEXT"]), ""),
    field("consumerKey", "Consumer Key", Text, "Consumer key"),
    field("consumerSecret", "Consumer Secret", Secret, "Consumer secret"),
    field("token", "Access Token", Secret, "Access token"),
    field("tokenSecret", "Token Secret", Secret, "Token secret"),
    field("addParamsToHeader", "Add authorization data to", Choice(&["header", "query"]), ""),
    more("callback", "Callback URL", Text, "Callback URL"),
    more("verifier", "Verifier", Text, "Verifier"),
    more("timestamp", "Timestamp", Text, "Set when sending"),
    more("nonce", "Nonce", Text, "Set when sending"),
    more("version", "Version", Text, "1.0"),
    more("realm", "Realm", Text, "testrealm@example.com"),
];
const HAWK: &[AuthField] = &[
    field("authId", "Hawk Auth ID", Text, "Hawk auth ID"),
    field("authKey", "Hawk Auth Key", Secret, "Hawk auth key"),
    field("algorithm", "Algorithm", Choice(&["sha256", "sha1"]), ""),
    more("nonce", "Nonce", Text, "Set when sending"),
    more("extraData", "ext", Text, "Extra data"),
    more("app", "app", Text, "Application ID"),
    more("delegation", "dlg", Text, "Delegated by"),
    more("timestamp", "Timestamp", Text, "Set when sending"),
    more("includePayloadHash", "Include payload hash", Check, ""),
];
const AWS: &[AuthField] = &[
    field("accessKey", "AccessKey", Secret, "Access key"),
    field("secretKey", "SecretKey", Secret, "Secret key"),
    field("addAuthDataToQuery", "Add authorization data to", Choice(ADD_TO), ""),
    more("region", "AWS Region", Text, "us-east-1"),
    more("service", "Service Name", Text, "execute-api"),
    more("sessionToken", "Session Token", Secret, "Session token"),
];
const NTLM: &[AuthField] = &[
    field("username", "Username", Text, "Username"),
    field("password", "Password", Secret, "Password"),
    more("domain", "Domain", Text, "Domain"),
    more("workstation", "Workstation", Text, "Workstation"),
];
const EDGEGRID: &[AuthField] = &[
    field("accessToken", "Access Token", Secret, "Access token"),
    field("clientToken", "Client Token", Secret, "Client token"),
    field("clientSecret", "Client Secret", Secret, "Client secret"),
    more("nonce", "Nonce", Text, "Set when sending"),
    more("timestamp", "Timestamp", Text, "Set when sending"),
    more("baseURL", "Base URL", Text, "Host of the request"),
    more("headersToSign", "Headers to Sign", Text, "X-Header1, X-Header2"),
];
const JWT: &[AuthField] = &[
    field("addTokenTo", "Add JWT token to", Choice(ADD_TO), ""),
    field("algorithm", "Algorithm", Choice(JWT_ALGORITHMS), ""),
    field("secret", "Secret", Secret, "Secret"),
    field("isSecretBase64Encoded", "Secret Base64 encoded", Check, ""),
    field("privateKey", "Private key", SecretArea, "-----BEGIN PRIVATE KEY-----"),
    field("payload", "Payload", Area, "{\n  \"sub\": \"1234567890\"\n}"),
    more("headerPrefix", "Request header prefix", Text, "Bearer"),
    more("queryParamKey", "Query param key", Text, "token"),
    more("header", "JWT headers", Area, "{}"),
];
const ASAP: &[AuthField] = &[
    field("alg", "Algorithm", Choice(ASAP_ALGORITHMS), ""),
    field("iss", "Issuer", Text, "Issuer"),
    field("aud", "Audience", Text, "Audience, several separated by commas"),
    field("kid", "Key ID", Text, "issuer/key-id"),
    field("privateKey", "Private key", SecretArea, "-----BEGIN PRIVATE KEY-----"),
    more("sub", "Subject", Text, "Same as the issuer"),
    more("exp", "Expiry", Text, "1h"),
    more("claims", "Additional claims", Area, "{}"),
];
const OAUTH2: &[AuthField] = &[
    field("accessToken", "Token", Secret, "Token"),
    field("headerPrefix", "Header Prefix", Text, "Bearer"),
    field("addTokenTo", "Add authorization data to", Choice(ADD_TO), ""),
];

/// Fields of the Authorization form, in Postman's order. OAuth 2.0 also has its own token form.
pub fn fields(auth_type: AuthType) -> &'static [AuthField] {
    match auth_type {
        AuthType::Inherit | AuthType::NoAuth => &[],
        AuthType::Bearer => BEARER,
        AuthType::Basic => BASIC,
        AuthType::ApiKey => API_KEY,
        AuthType::Digest => DIGEST,
        AuthType::Oauth2 => OAUTH2,
        AuthType::Oauth1 => OAUTH1,
        AuthType::Hawk => HAWK,
        AuthType::Ntlm => NTLM,
        AuthType::AwsSigV4 => AWS,
        AuthType::EdgeGrid => EDGEGRID,
        AuthType::Jwt => JWT,
        AuthType::Asap => ASAP,
    }
}

/// OAuth 2.0 settings kept in files besides [`fields`]: key, and whether it is secret.
const OAUTH2_TOKEN_KEYS: &[(&str, bool)] = &[
    ("grant_type", false),
    ("authUrl", false),
    ("accessTokenUrl", false),
    ("deviceAuthUrl", false),
    ("clientId", false),
    ("clientSecret", true),
    ("scope", false),
    ("redirect_uri", false),
    ("refreshToken", true),
];

/// Postman's name of the type in collection files.
pub fn type_key(auth_type: AuthType) -> &'static str {
    match auth_type {
        AuthType::Inherit => "inherit",
        AuthType::NoAuth => "noauth",
        AuthType::Bearer => "bearer",
        AuthType::Basic => "basic",
        AuthType::ApiKey => "apikey",
        AuthType::Digest => "digest",
        AuthType::Oauth2 => "oauth2",
        AuthType::Oauth1 => "oauth1",
        AuthType::Hawk => "hawk",
        AuthType::Ntlm => "ntlm",
        AuthType::AwsSigV4 => "awsv4",
        AuthType::EdgeGrid => "edgegrid",
        AuthType::Jwt => "jwt",
        AuthType::Asap => "asap",
    }
}

pub const ALL_TYPES: [(AuthType, &str); 14] = [
    (AuthType::Inherit, "Inherit auth from parent"),
    (AuthType::NoAuth, "No Auth"),
    (AuthType::Basic, "Basic Auth"),
    (AuthType::Bearer, "Bearer Token"),
    (AuthType::Jwt, "JWT Bearer"),
    (AuthType::Digest, "Digest Auth"),
    (AuthType::Oauth1, "OAuth 1.0"),
    (AuthType::Oauth2, "OAuth 2.0"),
    (AuthType::Hawk, "Hawk Authentication"),
    (AuthType::AwsSigV4, "AWS Signature"),
    (AuthType::Ntlm, "NTLM Authentication"),
    (AuthType::ApiKey, "API Key"),
    (AuthType::EdgeGrid, "Akamai EdgeGrid"),
    (AuthType::Asap, "ASAP (Atlassian)"),
];

pub fn type_from_key(key: &str) -> Option<AuthType> {
    ALL_TYPES.iter().map(|(t, _)| *t).find(|t| type_key(*t) == key)
}

pub fn type_label(auth_type: AuthType) -> &'static str {
    ALL_TYPES.iter().find(|(t, _)| *t == auth_type).map_or("", |(_, l)| l)
}

/// Older parts of [`AuthConfig`] with a place of their own; everything else is in `extra.params`.
fn slot<'a>(auth: &'a mut AuthConfig, key: &str) -> Option<&'a mut String> {
    let x = &mut auth.extra;
    Some(match (auth.auth_type, key) {
        (AuthType::Bearer, "token") | (AuthType::ApiKey, "value") => &mut auth.token,
        (AuthType::ApiKey, "key") => &mut auth.api_key_header,
        (AuthType::Basic | AuthType::Digest | AuthType::Ntlm, "username") => &mut auth.username,
        (AuthType::Basic | AuthType::Digest | AuthType::Ntlm, "password") => &mut auth.password,
        (AuthType::Oauth1, "signatureMethod") => &mut x.signature_method,
        (AuthType::Oauth1, "consumerKey") => &mut x.key,
        (AuthType::Oauth1, "consumerSecret") => &mut x.secret,
        (AuthType::Oauth1, "token") => &mut x.token,
        (AuthType::Oauth1, "tokenSecret") => &mut x.token_secret,
        (AuthType::Hawk, "authId") => &mut x.key,
        (AuthType::Hawk, "authKey") => &mut x.secret,
        (AuthType::Hawk, "algorithm") => &mut x.algorithm,
        (AuthType::Hawk, "extraData") => &mut x.ext,
        (AuthType::AwsSigV4, "accessKey") => &mut x.key,
        (AuthType::AwsSigV4, "secretKey") => &mut x.secret,
        (AuthType::AwsSigV4, "sessionToken") => &mut x.token,
        (AuthType::AwsSigV4, "region") => &mut x.region,
        (AuthType::AwsSigV4, "service") => &mut x.service,
        (AuthType::EdgeGrid, "clientToken") => &mut x.key,
        (AuthType::EdgeGrid, "clientSecret") => &mut x.secret,
        (AuthType::EdgeGrid, "accessToken") => &mut x.token,
        (AuthType::EdgeGrid, "baseURL") => &mut x.token_secret,
        (AuthType::Oauth2, "accessToken") => &mut auth.oauth2.access_token,
        (AuthType::Oauth2, "authUrl") => &mut auth.oauth2.auth_url,
        (AuthType::Oauth2, "accessTokenUrl") => &mut auth.oauth2.token_url,
        (AuthType::Oauth2, "deviceAuthUrl") => &mut auth.oauth2.device_auth_url,
        (AuthType::Oauth2, "clientId") => &mut auth.oauth2.client_id,
        (AuthType::Oauth2, "clientSecret") => &mut auth.oauth2.client_secret,
        (AuthType::Oauth2, "scope") => &mut auth.oauth2.scope,
        (AuthType::Oauth2, "redirect_uri") => &mut auth.oauth2.redirect_uri,
        (AuthType::Oauth2, "refreshToken") => &mut auth.oauth2.refresh_token,
        _ => return None,
    })
}

/// Key in `extra.params`: types keep their values apart when the user switches between them.
fn param_key(auth_type: AuthType, key: &str) -> String {
    format!("{}.{key}", type_key(auth_type))
}

/// Value as typed; empty when unset.
pub fn get(auth: &AuthConfig, key: &str) -> String {
    use super::request::OAuth2Grant;
    if auth.auth_type == AuthType::Oauth2 && key == "grant_type" {
        return match auth.oauth2.grant {
            OAuth2Grant::ClientCredentials => "client_credentials",
            OAuth2Grant::AuthorizationCode if auth.oauth2.use_pkce => "authorization_code_with_pkce",
            OAuth2Grant::AuthorizationCode => "authorization_code",
            OAuth2Grant::DeviceCode => "device_code",
        }
        .into();
    }
    let mut copy = auth.clone();
    match slot(&mut copy, key) {
        Some(value) => std::mem::take(value),
        None => auth.extra.params.get(&param_key(auth.auth_type, key)).cloned().unwrap_or_default(),
    }
}

/// Value to use: the default option when nothing was chosen.
pub fn value(auth: &AuthConfig, key: &str) -> String {
    let typed = get(auth, key);
    if !typed.is_empty() {
        return typed;
    }
    match fields(auth.auth_type).iter().find(|f| f.key == key).map(|f| f.kind) {
        Some(Choice(options)) => options.first().copied().unwrap_or_default().into(),
        _ => typed,
    }
}

pub fn is_on(auth: &AuthConfig, key: &str) -> bool {
    get(auth, key) == "true"
}

/// The signature or token goes in the URL instead of a header.
pub fn in_query(auth: &AuthConfig) -> bool {
    let key = match auth.auth_type {
        AuthType::ApiKey => "in",
        AuthType::Oauth1 => "addParamsToHeader",
        AuthType::AwsSigV4 => "addAuthDataToQuery",
        AuthType::Jwt | AuthType::Oauth2 => "addTokenTo",
        _ => return false,
    };
    value(auth, key) == "query"
}

pub fn set(auth: &mut AuthConfig, key: &str, value: String) {
    use super::request::OAuth2Grant;
    if auth.auth_type == AuthType::Oauth2 && key == "grant_type" {
        auth.oauth2.use_pkce = value == "authorization_code_with_pkce";
        auth.oauth2.grant = match value.as_str() {
            "authorization_code" | "authorization_code_with_pkce" => OAuth2Grant::AuthorizationCode,
            "device_code" => OAuth2Grant::DeviceCode,
            _ => OAuth2Grant::ClientCredentials,
        };
        return;
    }
    let param = param_key(auth.auth_type, key);
    if let Some(place) = slot(auth, key) {
        *place = value;
    } else if value.is_empty() {
        auth.extra.params.remove(&param);
    } else {
        auth.extra.params.insert(param, value);
    }
}

/// Every stored text of `auth`, e.g. to fill in variables.
pub fn for_each_text(auth: &mut AuthConfig, mut f: impl FnMut(&mut String)) {
    let o = &mut auth.oauth2;
    for s in [
        &mut o.auth_url,
        &mut o.token_url,
        &mut o.device_auth_url,
        &mut o.client_id,
        &mut o.client_secret,
        &mut o.scope,
        &mut o.redirect_uri,
        &mut o.access_token,
        &mut o.refresh_token,
    ] {
        f(s);
    }
    let x = &mut auth.extra;
    for s in [
        &mut x.key,
        &mut x.secret,
        &mut x.token,
        &mut x.token_secret,
        &mut x.signature_method,
        &mut x.region,
        &mut x.service,
        &mut x.algorithm,
        &mut x.ext,
    ] {
        f(s);
    }
    x.params.values_mut().for_each(&mut f);
    for s in [&mut auth.token, &mut auth.username, &mut auth.password, &mut auth.api_key_header] {
        f(s);
    }
}

fn is_secret_param(param: &str) -> bool {
    param.split_once('.').is_some_and(|(ty, key)| {
        type_from_key(ty).is_some_and(|t| fields(t).iter().any(|f| f.key == key && f.is_secret()))
    })
}

/// Clears the secrets kept in `extra.params`.
pub fn redact_params(auth: &mut AuthConfig) {
    auth.extra.params.retain(|k, _| !is_secret_param(k));
}

/// Puts back local secrets that sync left out.
pub fn restore_params(auth: &mut AuthConfig, local: &AuthConfig) {
    for (k, v) in &local.extra.params {
        if is_secret_param(k) {
            auth.extra.params.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}

/// `auth` object of a Postman collection. `secrets: false` leaves secret values empty.
pub fn to_postman(auth: &AuthConfig, secrets: bool) -> Value {
    if auth.auth_type == AuthType::Inherit {
        return Value::Null;
    }
    let ty = type_key(auth.auth_type);
    let mut out = json!({ "type": ty });
    let mut rows: Vec<Value> = Vec::new();
    for f in fields(auth.auth_type) {
        let mut v = if matches!(f.kind, Choice(_)) { value(auth, f.key) } else { get(auth, f.key) };
        if f.is_secret() && !secrets {
            v.clear();
        } else if v.is_empty() && f.advanced {
            continue;
        }
        rows.push(match (f.key, f.kind) {
            // Postman keeps "Add to" of these two as true or false.
            ("addParamsToHeader", _) => json!({ "key": f.key, "value": v == "header", "type": "boolean" }),
            ("addAuthDataToQuery", _) => json!({ "key": f.key, "value": v == "query", "type": "boolean" }),
            ("addTokenTo", _) if auth.auth_type == AuthType::Oauth2 && v == "query" => {
                json!({ "key": f.key, "value": "queryParams", "type": "string" })
            }
            (_, Check) => json!({ "key": f.key, "value": v == "true", "type": "boolean" }),
            _ => json!({ "key": f.key, "value": v, "type": "string" }),
        });
    }
    if auth.auth_type == AuthType::Oauth2 {
        for (key, secret) in OAUTH2_TOKEN_KEYS {
            let v = if *secret && !secrets { String::new() } else { get(auth, key) };
            if !v.is_empty() {
                rows.push(json!({ "key": key, "value": v, "type": "string" }));
            }
        }
    }
    if !rows.is_empty() {
        out[ty] = Value::Array(rows);
    }
    out
}

/// Reads [`to_postman`] output or a Postman file. `None` for a type PutMan does not know.
pub fn from_postman(auth: &Value) -> Option<AuthConfig> {
    let ty = auth.get("type").and_then(Value::as_str).unwrap_or("noauth");
    let mut cfg = AuthConfig { auth_type: type_from_key(ty)?, ..Default::default() };
    let text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        // JWT payloads are sometimes stored as objects.
        Value::Object(_) | Value::Array(_) => serde_json::to_string_pretty(v).unwrap_or_default(),
        other => other.to_string(),
    };
    let rows: Vec<(String, String)> = match auth.get(ty) {
        Some(Value::Array(rows)) => rows
            .iter()
            .filter_map(|r| Some((r.get("key")?.as_str()?.to_string(), text(r.get("value")?))))
            .collect(),
        // Collection format 2.0 uses an object.
        Some(Value::Object(map)) => map.iter().map(|(k, v)| (k.clone(), text(v))).collect(),
        _ => Vec::new(),
    };
    for (key, v) in rows {
        let v = match key.as_str() {
            "addParamsToHeader" => if v == "false" { "query" } else { "header" }.to_string(),
            "addAuthDataToQuery" => if v == "true" { "query" } else { "header" }.to_string(),
            "addTokenTo" if v == "queryParams" => "query".into(),
            // Older PutMan files.
            "tokenUrl" if cfg.auth_type == AuthType::Oauth2 => {
                set(&mut cfg, "accessTokenUrl", v);
                continue;
            }
            _ => v,
        };
        let known = fields(cfg.auth_type).iter().any(|f| f.key == key)
            || (cfg.auth_type == AuthType::Oauth2 && OAUTH2_TOKEN_KEYS.iter().any(|(k, _)| *k == key));
        if known && v != "false" {
            set(&mut cfg, &key, v);
        }
    }
    Some(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_survives_export_and_import() {
        for (auth_type, _) in ALL_TYPES.iter().filter(|(t, _)| *t != AuthType::Inherit) {
            let mut auth = AuthConfig { auth_type: *auth_type, ..Default::default() };
            for f in fields(*auth_type) {
                let v = match f.kind {
                    Check => "true".to_string(),
                    Choice(options) => options[options.len() - 1].to_string(),
                    _ => format!("v-{}", f.key),
                };
                set(&mut auth, f.key, v.clone());
                assert_eq!(get(&auth, f.key), v, "{auth_type:?} {}", f.key);
            }
            assert_eq!(from_postman(&to_postman(&auth, true)), Some(auth), "{auth_type:?}");
        }
    }

    #[test]
    fn secrets_stay_local() {
        let mut auth = AuthConfig { auth_type: AuthType::Jwt, ..Default::default() };
        set(&mut auth, "secret", "hush".into());
        set(&mut auth, "privateKey", "pem".into());
        set(&mut auth, "payload", "{}".into());
        assert!(!to_postman(&auth, false).to_string().contains("hush"));
        let mut shared = auth.clone();
        redact_params(&mut shared);
        assert_eq!((get(&shared, "secret"), get(&shared, "payload")), (String::new(), "{}".into()));
        restore_params(&mut shared, &auth);
        assert_eq!(shared, auth);
    }

    #[test]
    fn unknown_types_are_reported() {
        assert_eq!(from_postman(&json!({ "type": "something-new" })), None);
    }
}
