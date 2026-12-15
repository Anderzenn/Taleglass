//! Signing in to Audible.
//!
//! This follows the same steps as the official mobile app (and tools like audible-cli and
//! OpenAudible): the app registers itself as a new device on your account.
//!
//! 1. We build an Amazon sign-in link with a one-time PKCE code challenge and open it in the browser.
//! 2. After signing in, Amazon redirects to a `/ap/maplanding` page. That address carries an
//!    authorization code. The user pastes the address back into the app.
//! 3. We exchange the code for device credentials: an ADP token and an RSA private key that is used
//!    to sign every API request, plus the device serial and customer id needed to decrypt downloads.
//!
//! Your Amazon password never passes through this app.

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use rand::Rng;
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::RsaPrivateKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

use super::locale::{self, Locale};

pub const DEVICE_TYPE: &str = "A2CZJZGLK2JJVM";
const APP_VERSION: &str = "4.60";
const SOFTWARE_VERSION: &str = "46000856";
const OS_VERSION: &str = "26.2";
const DEVICE_NAME: &str = "%FIRST_NAME%%FIRST_NAME_POSSESSIVE_STRING%%DUPE_STRATEGY_1ST%Audible for iPhone";

/// Saved device credentials.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Credentials {
    pub locale: String,
    pub adp_token: String,
    pub device_private_key: String,
    pub device_serial: String,
    pub device_type: String,
    pub device_name: String,
    pub customer_id: String,
    pub customer_name: String,
}

/// A sign-in that is waiting for the user to paste the final address back.
#[derive(Clone, Debug)]
pub struct PendingLogin {
    pub locale: Locale,
    pub serial: String,
    pub code_verifier: String,
    pub url: String,
}

fn random_serial() -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::thread_rng();
    (0..40).map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char).collect()
}

fn client_id(serial: &str) -> String {
    hex::encode(format!("{serial}#{DEVICE_TYPE}"))
}

pub fn start_login(locale_code: &str) -> PendingLogin {
    let locale = locale::by_code(locale_code);
    let serial = random_serial();
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill(&mut bytes);
    let code_verifier = URL_SAFE_NO_PAD.encode(bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));
    let base = locale.amazon_www();

    let params: [(&str, String); 18] = [
        ("openid.oa2.response_type", "code".into()),
        ("openid.oa2.code_challenge_method", "S256".into()),
        ("openid.oa2.code_challenge", challenge),
        ("openid.return_to", format!("{base}/ap/maplanding")),
        ("openid.assoc_handle", format!("amzn_audible_ios_{}", locale.code)),
        ("openid.identity", "http://specs.openid.net/auth/2.0/identifier_select".into()),
        ("pageId", "amzn_audible_ios".into()),
        ("accountStatusPolicy", "P1".into()),
        ("openid.claimed_id", "http://specs.openid.net/auth/2.0/identifier_select".into()),
        ("openid.mode", "checkid_setup".into()),
        ("openid.ns.oa2", "http://www.amazon.com/ap/ext/oauth/2".into()),
        ("openid.oa2.client_id", format!("device:{}", client_id(&serial))),
        ("openid.ns.pape", "http://specs.openid.net/extensions/pape/1.0".into()),
        ("marketPlaceId", locale.marketplace_id.into()),
        ("openid.oa2.scope", "device_auth_access".into()),
        ("forceMobileLayout", "true".into()),
        ("openid.ns", "http://specs.openid.net/auth/2.0".into()),
        ("openid.pape.max_auth_age", "0".into()),
    ];
    let mut url = url::Url::parse(&format!("{base}/ap/signin")).expect("valid base url");
    url.query_pairs_mut().extend_pairs(params.iter().map(|(k, v)| (*k, v.as_str())));
    PendingLogin { locale, serial, code_verifier, url: url.into() }
}

/// Pull the authorization code out of the address the user pasted.
pub fn authorization_code(pasted: &str) -> Result<String> {
    let text = pasted.trim();
    let url = url::Url::parse(text).context("that doesn't look like a web address")?;
    url.query_pairs()
        .find(|(k, _)| k == "openid.oa2.authorization_code")
        .map(|(_, v)| v.to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("the address has no authorization code in it. Copy the address of the page Amazon shows after you sign in."))
}

/// Register this app as a device and return its credentials.
pub fn finish_login(agent: &ureq::Agent, pending: &PendingLogin, pasted_url: &str) -> Result<Credentials> {
    let code = authorization_code(pasted_url)?;
    let body = json!({
        "requested_token_type": ["bearer", "mac_dms", "website_cookies", "store_authentication_cookie"],
        "cookies": { "website_cookies": [], "domain": format!(".amazon.{}", pending.locale.domain) },
        "registration_data": {
            "domain": "Device",
            "app_version": APP_VERSION,
            "device_serial": pending.serial,
            "device_type": DEVICE_TYPE,
            "device_name": DEVICE_NAME,
            "os_version": OS_VERSION,
            "software_version": SOFTWARE_VERSION,
            "device_model": "iPhone",
            "app_name": "Audible",
        },
        "auth_data": {
            "client_id": client_id(&pending.serial),
            "authorization_code": code,
            "code_verifier": pending.code_verifier,
            "code_algorithm": "SHA-256",
            "client_domain": "DeviceLegacy",
        },
        "requested_extensions": ["device_info", "customer_info"],
    });
    let url = format!("{}/auth/register", pending.locale.amazon_api());
    let resp = agent
        .post(&url)
        .set("Accept", "application/json")
        .set("Content-Type", "application/json")
        .send_string(&body.to_string());
    let v: Value = match resp {
        Ok(r) => r.into_json()?,
        Err(ureq::Error::Status(code, r)) => {
            let v: Value = r.into_json().unwrap_or(Value::Null);
            let msg = v["response"]["error"]["message"].as_str().unwrap_or("no details");
            bail!("Amazon refused the registration ({code}): {msg}. Sign-in links only work once and expire after a few minutes, so start again.");
        }
        Err(e) => return Err(e.into()),
    };
    let success = &v["response"]["success"];
    let tokens = &success["tokens"];
    let device = &success["extensions"]["device_info"];
    let customer = &success["extensions"]["customer_info"];
    let s = |x: &Value| x.as_str().map(str::to_string);
    let creds = Credentials {
        locale: pending.locale.code.to_string(),
        adp_token: s(&tokens["mac_dms"]["adp_token"]).context("no ADP token in Amazon's reply")?,
        device_private_key: s(&tokens["mac_dms"]["device_private_key"]).context("no device key in Amazon's reply")?,
        device_serial: s(&device["device_serial_number"]).unwrap_or_else(|| pending.serial.clone()),
        device_type: s(&device["device_type"]).unwrap_or_else(|| DEVICE_TYPE.to_string()),
        device_name: s(&device["device_name"]).unwrap_or_default(),
        customer_id: s(&customer["user_id"]).context("no customer id in Amazon's reply")?,
        customer_name: s(&customer["given_name"]).or_else(|| s(&customer["name"])).unwrap_or_default(),
    };
    // Make sure the key works before we save it.
    creds.signing_key()?;
    Ok(creds)
}

/// Remove this device from the account.
pub fn deregister(agent: &ureq::Agent, creds: &Credentials) -> Result<()> {
    let locale = locale::by_code(&creds.locale);
    let url = format!("{}/auth/deregister", locale.amazon_api());
    let body = json!({ "deregister_all_existing_accounts": false }).to_string();
    let headers = creds.sign("POST", "/auth/deregister", &body)?;
    let mut req = agent.post(&url).set("Content-Type", "application/json").set("Accept", "application/json");
    for (k, v) in &headers {
        req = req.set(k, v);
    }
    req.send_string(&body)?;
    Ok(())
}

impl Credentials {
    pub fn locale(&self) -> Locale {
        locale::by_code(&self.locale)
    }

    pub fn load(path: &Path) -> Option<Credentials> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::config::write_private(path, serde_json::to_string_pretty(self)?.as_bytes())
    }

    fn signing_key(&self) -> Result<SigningKey<Sha256>> {
        let pem = self.device_private_key.trim();
        let key = RsaPrivateKey::from_pkcs1_pem(pem)
            .or_else(|_| RsaPrivateKey::from_pkcs8_pem(pem))
            .context("the saved device key could not be read")?;
        Ok(SigningKey::<Sha256>::new(key))
    }

    /// Headers that sign a request with the device key.
    /// `path` is the path plus query string, e.g. `/1.0/library?page=1`.
    pub fn sign(&self, method: &str, path: &str, body: &str) -> Result<Vec<(&'static str, String)>> {
        // Same format Python's isoformat() gives for an aware UTC time, plus a trailing Z.
        let date = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.6f+00:00Z").to_string();
        let data = format!("{method}\n{path}\n{date}\n{body}\n{}", self.adp_token);
        let signature = self.signing_key()?.sign(data.as_bytes());
        Ok(vec![
            ("x-adp-token", self.adp_token.clone()),
            ("x-adp-alg", "SHA256withRSA:1.0".to_string()),
            ("x-adp-signature", format!("{}:{date}", STANDARD.encode(signature.to_bytes()))),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_link_has_the_right_parts() {
        let p = start_login("uk");
        assert_eq!(p.serial.len(), 40);
        assert_eq!(p.code_verifier.len(), 43);
        let url = url::Url::parse(&p.url).unwrap();
        assert_eq!(url.host_str(), Some("www.amazon.co.uk"));
        let q: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(q["openid.assoc_handle"], "amzn_audible_ios_uk");
        assert_eq!(q["openid.return_to"], "https://www.amazon.co.uk/ap/maplanding");
        assert_eq!(q["marketPlaceId"], "A2I9A3Q2GNFNGQ");
        assert!(q["openid.oa2.client_id"].starts_with("device:"));
        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(p.code_verifier.as_bytes()));
        assert_eq!(q["openid.oa2.code_challenge"], expected);
    }

    #[test]
    fn client_id_is_hex_of_serial_and_type() {
        assert_eq!(client_id("AB"), hex::encode("AB#A2CZJZGLK2JJVM"));
    }

    #[test]
    fn reads_code_from_pasted_address() {
        let url = "https://www.amazon.com/ap/maplanding?openid.oa2.authorization_code=ANabc123&openid.mode=id_res";
        assert_eq!(authorization_code(url).unwrap(), "ANabc123");
        assert!(authorization_code("https://www.amazon.com/ap/maplanding?x=1").is_err());
        assert!(authorization_code("not a url").is_err());
    }

    #[test]
    fn signs_requests() {
        use rsa::pkcs1::EncodeRsaPrivateKey;
        let mut rng = rand::thread_rng();
        let key = RsaPrivateKey::new(&mut rng, 1024).unwrap();
        let pem = key.to_pkcs1_pem(rsa::pkcs1::LineEnding::LF).unwrap().to_string();
        let c = Credentials {
            locale: "us".into(),
            adp_token: "{enc:abc}".into(),
            device_private_key: pem,
            device_serial: "s".into(),
            device_type: DEVICE_TYPE.into(),
            device_name: String::new(),
            customer_id: "c".into(),
            customer_name: String::new(),
        };
        let h = c.sign("GET", "/1.0/library", "").unwrap();
        assert_eq!(h[1].1, "SHA256withRSA:1.0");
        let sig = &h[2].1;
        let (b64, date) = sig.split_once(':').unwrap();
        assert!(date.ends_with("+00:00Z"));
        assert_eq!(STANDARD.decode(b64).unwrap().len(), 128);
    }
}
