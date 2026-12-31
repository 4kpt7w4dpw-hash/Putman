//! Signs JSON Web Tokens for the JWT Bearer and ASAP authorization types.

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use hmac::{Hmac, Mac};
use ring::rand::SystemRandom;
use ring::signature::{self, EcdsaKeyPair, RsaKeyPair};
use serde_json::{json, Map, Value};

use super::auth_fields::{is_on, value};
use super::request::{AuthConfig, AuthType};

/// Token for `auth`, whose variables are already filled in.
pub fn token(auth: &AuthConfig) -> Result<String, String> {
    match auth.auth_type {
        AuthType::Jwt => {
            let alg = value(auth, "algorithm");
            let mut header = object(&value(auth, "header"), "JWT headers")?;
            header.insert("alg".into(), json!(alg));
            header.entry("typ").or_insert(json!("JWT"));
            let claims = object(&value(auth, "payload"), "Payload")?;
            let key = if alg.starts_with("HS") {
                let secret = value(auth, "secret");
                if is_on(auth, "isSecretBase64Encoded") {
                    STANDARD.decode(secret.trim()).map_err(|e| format!("The secret is not Base64: {e}"))?
                } else {
                    secret.into_bytes()
                }
            } else {
                value(auth, "privateKey").into_bytes()
            };
            sign(&alg, header, claims, &key)
        }
        AuthType::Asap => {
            let alg = value(auth, "alg");
            let (iss, kid) = (value(auth, "iss"), value(auth, "kid"));
            let aud: Vec<String> =
                value(auth, "aud").split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
            if iss.is_empty() || kid.is_empty() || aud.is_empty() {
                return Err("ASAP needs an issuer, a key ID and an audience".into());
            }
            let now = chrono::Utc::now().timestamp();
            let mut claims = object(&value(auth, "claims"), "Additional claims")?;
            let sub = value(auth, "sub");
            claims.insert("sub".into(), json!(if sub.is_empty() { &iss } else { &sub }));
            claims.insert("iss".into(), json!(iss));
            claims.insert("aud".into(), if aud.len() == 1 { json!(aud[0]) } else { json!(aud) });
            claims.insert("iat".into(), json!(now));
            claims.insert("exp".into(), json!(now + seconds(&value(auth, "exp"))?));
            claims.insert("jti".into(), json!(uuid::Uuid::new_v4().to_string()));
            let header = Map::from_iter([
                ("alg".to_string(), json!(alg)),
                ("typ".to_string(), json!("JWT")),
                ("kid".to_string(), json!(kid)),
            ]);
            sign(&alg, header, claims, value(auth, "privateKey").as_bytes())
        }
        _ => Err("This authorization type has no JWT".into()),
    }
}

fn object(text: &str, what: &str) -> Result<Map<String, Value>, String> {
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(text) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(format!("{what} must be a JSON object")),
        Err(e) => Err(format!("{what} is not valid JSON: {e}")),
    }
}

/// "90", "90s", "15m", "1h". ASAP tokens may live an hour at most.
fn seconds(text: &str) -> Result<i64, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(3600);
    }
    let (number, unit) = text.split_at(text.trim_end_matches(char::is_alphabetic).len());
    let factor = match unit {
        "" | "s" => 1,
        "m" => 60,
        "h" => 3600,
        _ => 0,
    };
    let total = number.trim().parse::<i64>().unwrap_or(0).saturating_mul(factor);
    if (1..=3600).contains(&total) {
        Ok(total)
    } else {
        Err(format!("Expiry “{text}” must be between 1s and 1h, for example 15m"))
    }
}

fn sign(alg: &str, header: Map<String, Value>, claims: Map<String, Value>, key: &[u8]) -> Result<String, String> {
    let part = |map: Map<String, Value>| URL_SAFE_NO_PAD.encode(Value::Object(map).to_string());
    let message = format!("{}.{}", part(header), part(claims));
    let signature = signature_of(alg, message.as_bytes(), key)?;
    Ok(format!("{message}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

fn signature_of(alg: &str, message: &[u8], key: &[u8]) -> Result<Vec<u8>, String> {
    macro_rules! hmac {
        ($hash:ty) => {{
            let mut mac = Hmac::<$hash>::new_from_slice(key).map_err(|e| e.to_string())?;
            mac.update(message);
            Ok(mac.finalize().into_bytes().to_vec())
        }};
    }
    let rsa: &'static dyn signature::RsaEncoding = match alg {
        "HS256" | "HS384" | "HS512" if key.is_empty() => return Err("Enter the secret that signs the token".into()),
        "HS256" => return hmac!(sha2::Sha256),
        "HS384" => return hmac!(sha2::Sha384),
        "HS512" => return hmac!(sha2::Sha512),
        "ES256" => return ecdsa(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, message, key),
        "ES384" => return ecdsa(&signature::ECDSA_P384_SHA384_FIXED_SIGNING, message, key),
        "RS256" => &signature::RSA_PKCS1_SHA256,
        "RS384" => &signature::RSA_PKCS1_SHA384,
        "RS512" => &signature::RSA_PKCS1_SHA512,
        "PS256" => &signature::RSA_PSS_SHA256,
        "PS384" => &signature::RSA_PSS_SHA384,
        "PS512" => &signature::RSA_PSS_SHA512,
        _ => return Err(format!("Algorithm {alg} is not supported")),
    };
    let (label, der) = pem(key)?;
    let pair = if label == "RSA PRIVATE KEY" { RsaKeyPair::from_der(&der) } else { RsaKeyPair::from_pkcs8(&der) }
        .map_err(|e| format!("The private key cannot be used with {alg}: {e}"))?;
    let mut out = vec![0; pair.public().modulus_len()];
    pair.sign(rsa, &SystemRandom::new(), message, &mut out).map_err(|_| "The token could not be signed".to_string())?;
    Ok(out)
}

fn ecdsa(alg: &'static signature::EcdsaSigningAlgorithm, message: &[u8], key: &[u8]) -> Result<Vec<u8>, String> {
    let (label, der) = pem(key)?;
    if label == "EC PRIVATE KEY" {
        return Err("Convert the key to PKCS#8 first: openssl pkcs8 -topk8 -nocrypt -in key.pem".into());
    }
    let random = SystemRandom::new();
    let pair = EcdsaKeyPair::from_pkcs8(alg, &der, &random)
        .map_err(|e| format!("The private key does not fit this algorithm: {e}"))?;
    let signed = pair.sign(&random, message).map_err(|_| "The token could not be signed".to_string())?;
    Ok(signed.as_ref().to_vec())
}

/// Label and bytes of a PEM block. Accepts `\n` typed as two characters, as in JSON key files.
fn pem(key: &[u8]) -> Result<(String, Vec<u8>), String> {
    let text = String::from_utf8_lossy(key).replace("\\n", "\n");
    let bad = || "The private key must be a PEM block that starts with -----BEGIN PRIVATE KEY-----".to_string();
    let (_, rest) = text.split_once("-----BEGIN ").ok_or_else(bad)?;
    let (label, rest) = rest.split_once("-----").ok_or_else(bad)?;
    let (body, _) = rest.split_once("-----END").ok_or_else(bad)?;
    if label.contains("ENCRYPTED") || body.contains("ENCRYPTED") {
        return Err("The private key is encrypted. Remove its passphrase first".into());
    }
    let body: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    Ok((label.to_string(), STANDARD.decode(body).map_err(|_| bad())?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::auth_fields::set;

    fn jwt(pairs: &[(&str, &str)]) -> AuthConfig {
        let mut auth = AuthConfig { auth_type: AuthType::Jwt, ..Default::default() };
        pairs.iter().for_each(|(k, v)| set(&mut auth, k, v.to_string()));
        auth
    }

    #[test]
    fn hs256_matches_a_known_signature() {
        // Example of RFC 7515, appendix A.1.
        let key = URL_SAFE_NO_PAD
            .decode("AyM1SysPpbyDfgZld3umj1qzKObwVMkoqQ-EstJQLr_T-1qS0gZH75aKtMN3Yj0iPS4hcgUuTwjAzZr1Z9CAow")
            .unwrap();
        let message = "eyJ0eXAiOiJKV1QiLA0KICJhbGciOiJIUzI1NiJ9.eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ";
        let got = URL_SAFE_NO_PAD.encode(signature_of("HS256", message.as_bytes(), &key).unwrap());
        assert_eq!(got, "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
    }

    #[test]
    fn claims_and_headers_are_in_the_token() {
        let t = token(&jwt(&[("secret", "s"), ("payload", r#"{"sub":"1"}"#), ("header", r#"{"kid":"k"}"#)])).unwrap();
        let parts: Vec<Value> = t
            .split('.')
            .take(2)
            .map(|p| serde_json::from_slice(&URL_SAFE_NO_PAD.decode(p).unwrap()).unwrap())
            .collect();
        assert_eq!(parts, [json!({"alg": "HS256", "typ": "JWT", "kid": "k"}), json!({"sub": "1"})]);
    }

    #[test]
    fn es256_signs_with_a_generated_key() {
        let pkcs8 =
            EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new()).unwrap();
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----", STANDARD.encode(pkcs8.as_ref()));
        let t = token(&jwt(&[("algorithm", "ES256"), ("privateKey", &pem)])).unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(t.rsplit('.').next().unwrap()).unwrap().len(), 64);
    }

    #[test]
    fn mistakes_are_explained() {
        assert!(token(&jwt(&[])).unwrap_err().contains("secret"));
        assert!(token(&jwt(&[("secret", "s"), ("payload", "[1]")])).unwrap_err().contains("JSON object"));
        assert!(token(&jwt(&[("algorithm", "RS256"), ("privateKey", "abc")])).unwrap_err().contains("PEM"));
        assert_eq!(seconds("15m"), Ok(900));
        assert!(seconds("2h").is_err());
    }
}
