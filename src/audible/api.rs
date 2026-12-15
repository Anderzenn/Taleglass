//! Audible's app API: library, download licences and chapter lists.

use aes::cipher::{block_padding::NoPadding, BlockDecryptMut, KeyIvInit};
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rand::Rng;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::auth::Credentials;
use crate::library::db::Chapter;
use crate::util::strip_html;

type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(20))
        .timeout_read(std::time::Duration::from_secs(60))
        .try_proxy_from_env(true)
        .build()
}

/// A book in the user's Audible library.
#[derive(Clone, Debug, Default)]
pub struct RemoteBook {
    pub asin: String,
    pub title: String,
    pub subtitle: String,
    pub authors: String,
    pub narrators: String,
    pub series: String,
    pub series_seq: String,
    pub description: String,
    pub genres: String,
    pub publisher: String,
    pub release_date: String,
    pub duration_ms: i64,
    pub cover_url: String,
    pub finished: bool,
    pub percent_complete: f32,
}

/// Where to download a book from and how to decrypt it.
#[derive(Clone, Debug)]
pub struct License {
    pub url: String,
    pub format: String,
    /// AES key and IV for AAXC files, as hex. `None` for files without DRM.
    pub key_iv: Option<(String, String)>,
}

pub struct Api {
    pub creds: Credentials,
    agent: ureq::Agent,
}

fn names(v: &Value) -> String {
    v.as_array().map(|a| a.iter().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default()
}

impl Api {
    pub fn new(creds: Credentials) -> Api {
        Api { creds, agent: agent() }
    }

    pub(super) fn call(
        &self,
        method: &str,
        path_query: &str,
        body: Option<&Value>,
        extra: &[(&str, String)],
    ) -> Result<Value> {
        let base = self.creds.locale().api_base();
        let body_text = body.map(|b| b.to_string()).unwrap_or_default();
        let headers = self.creds.sign(method, path_query, &body_text)?;
        let mut req = self
            .agent
            .request(method, &format!("{base}{path_query}"))
            .set("Accept", "application/json")
            .set("Accept-Charset", "utf-8");
        for (k, v) in headers {
            req = req.set(k, &v);
        }
        for (k, v) in extra {
            req = req.set(k, v);
        }
        let resp = if body.is_some() {
            req.set("Content-Type", "application/json").send_string(&body_text)
        } else {
            req.call()
        };
        match resp {
            Ok(r) => {
                // Some calls (wishlist, orders) answer with an empty body.
                let text = r.into_string()?;
                if text.trim().is_empty() {
                    Ok(Value::Null)
                } else {
                    Ok(serde_json::from_str(&text)?)
                }
            }
            Err(ureq::Error::Status(401 | 403, _)) => {
                bail!("Audible didn't accept this device any more. Sign out and sign in again.")
            }
            Err(ureq::Error::Status(code, r)) => {
                let v: Value = r.into_json().unwrap_or(Value::Null);
                let msg = v["message"].as_str().or(v["error_description"].as_str()).unwrap_or("no details");
                bail!("Audible returned an error ({code}): {msg}")
            }
            Err(e) => Err(anyhow!("couldn't reach Audible: {e}")),
        }
    }

    /// Every title in the library, following the pages.
    pub fn library(&self) -> Result<Vec<RemoteBook>> {
        const GROUPS: &str = "contributors,media,product_attrs,product_desc,product_details,product_extended_attrs,series,category_ladders,is_finished,percent_complete";
        let mut out = Vec::new();
        for page in 1..=50 {
            let path =
                format!("/1.0/library?num_results=1000&page={page}&response_groups={GROUPS}&image_sizes=500,1024");
            let v = self.call("GET", &path, None, &[])?;
            let items = v["items"].as_array().cloned().unwrap_or_default();
            let n = items.len();
            for it in items {
                if let Some(b) = parse_item(&it) {
                    out.push(b);
                }
            }
            if n < 1000 {
                break;
            }
        }
        Ok(out)
    }

    /// Ask for a download licence for one book.
    pub fn license(&self, asin: &str) -> Result<License> {
        let body = json!({
            "supported_drm_types": ["Mpeg", "Adrm"],
            "quality": "High",
            "consumption_type": "Download",
            "response_groups": "last_position_heard,pdf_url,content_reference",
        });
        let mut rng = rand::thread_rng();
        let request_id: String = (0..40).map(|_| format!("{:X}", rng.gen_range(0..16))).collect();
        let extra = [
            ("X-Amzn-RequestId", request_id),
            ("X-ADP-SW", "37801821".to_string()),
            ("X-ADP-Transport", "WIFI".to_string()),
            ("X-ADP-LTO", "120".to_string()),
            ("X-Device-Type-Id", super::auth::DEVICE_TYPE.to_string()),
            ("device_idiom", "phone".to_string()),
        ];
        let v = self.call("POST", &format!("/1.0/content/{asin}/licenserequest"), Some(&body), &extra)?;
        let lic = &v["content_license"];
        if lic["status_code"].as_str() == Some("Denied") {
            let msg = lic["message"].as_str().unwrap_or("no reason given");
            bail!("Audible won't license this title for download: {msg}");
        }
        let url = lic["content_metadata"]["content_url"]["offline_url"]
            .as_str()
            .context("Audible didn't send a download address for this title")?
            .to_string();
        let format = lic["content_metadata"]["content_reference"]["content_format"].as_str().unwrap_or("").to_string();
        let key_iv = match lic["license_response"].as_str() {
            Some(voucher) if !voucher.is_empty() => {
                let asin = lic["asin"].as_str().unwrap_or(asin);
                Some(decrypt_voucher(&self.creds, asin, voucher)?)
            }
            _ => None,
        };
        Ok(License { url, format, key_iv })
    }

    /// Chapter titles and times as Audible lists them.
    pub fn chapters(&self, asin: &str) -> Result<Vec<Chapter>> {
        let path = format!(
            "/1.0/content/{asin}/metadata?response_groups=chapter_info,content_reference&quality=High&drm_type=Adrm&chapter_titles_type=Flat"
        );
        let v = self.call("GET", &path, None, &[])?;
        Ok(parse_chapters(&v["content_metadata"]["chapter_info"]["chapters"]))
    }
}

fn parse_chapters(list: &Value) -> Vec<Chapter> {
    let mut out = Vec::new();
    fn walk(list: &Value, out: &mut Vec<Chapter>) {
        for c in list.as_array().into_iter().flatten() {
            out.push(Chapter {
                title: c["title"].as_str().unwrap_or("").trim().to_string(),
                start_ms: c["start_offset_ms"].as_i64().unwrap_or(0),
                length_ms: c["length_ms"].as_i64().unwrap_or(0),
                file: None,
            });
            walk(&c["chapters"], out);
        }
    }
    walk(list, &mut out);
    out.sort_by_key(|c| c.start_ms);
    out
}

fn parse_item(it: &Value) -> Option<RemoteBook> {
    let asin = it["asin"].as_str()?.to_string();
    // Podcast shows and the parents of multi-part books can't be downloaded as one file.
    match it["content_delivery_type"].as_str() {
        Some("PodcastParent") | Some("MultiPartBook") | Some("Periodical") => return None,
        _ => {}
    }
    let s = |x: &Value| x.as_str().unwrap_or("").trim().to_string();
    let series = it["series"].as_array().and_then(|a| a.first()).cloned().unwrap_or(Value::Null);
    let cover = ["1024", "500"].iter().find_map(|k| it["product_images"][*k].as_str()).unwrap_or("").to_string();
    let mut genres = Vec::new();
    for ladder in it["category_ladders"].as_array().into_iter().flatten() {
        if let Some(last) = ladder["ladder"].as_array().and_then(|l| l.last()) {
            if let Some(n) = last["name"].as_str() {
                if !genres.contains(&n) {
                    genres.push(n);
                }
            }
        }
    }
    let summary = it["publisher_summary"].as_str().or(it["merchandising_summary"].as_str()).unwrap_or("");
    Some(RemoteBook {
        asin,
        title: s(&it["title"]),
        subtitle: s(&it["subtitle"]),
        authors: names(&it["authors"]),
        narrators: names(&it["narrators"]),
        series: s(&series["title"]),
        series_seq: s(&series["sequence"]),
        description: strip_html(summary),
        genres: genres.into_iter().take(3).collect::<Vec<_>>().join(", "),
        publisher: s(&it["publisher_name"]),
        release_date: s(&it["release_date"]),
        duration_ms: it["runtime_length_min"].as_i64().unwrap_or(0) * 60_000,
        cover_url: cover,
        finished: it["is_finished"].as_bool().unwrap_or(false),
        percent_complete: it["percent_complete"].as_f64().unwrap_or(0.0) as f32,
    })
}

/// The licence carries the file's AES key, encrypted with a key derived from this device and book.
pub fn decrypt_voucher(creds: &Credentials, asin: &str, voucher_b64: &str) -> Result<(String, String)> {
    let seed = format!("{}{}{}{}", creds.device_type, creds.device_serial, creds.customer_id, asin);
    let digest = Sha256::digest(seed.as_bytes());
    let (key, iv) = digest.split_at(16);
    let mut data = STANDARD.decode(voucher_b64.trim()).context("the licence key isn't valid base64")?;
    let usable = data.len() - data.len() % 16;
    let plain = Aes128CbcDec::new(key.into(), iv.into())
        .decrypt_padded_mut::<NoPadding>(&mut data[..usable])
        .map_err(|_| anyhow!("couldn't decrypt the licence key"))?;
    let text = String::from_utf8_lossy(plain).trim_end_matches('\0').to_string();
    if let Ok(v) = serde_json::from_str::<Value>(&text) {
        if let (Some(k), Some(i)) = (v["key"].as_str(), v["iv"].as_str()) {
            return Ok((k.to_string(), i.to_string()));
        }
    }
    // Sometimes the JSON is cut short; the key and iv come first, so read them directly.
    let grab = |name: &str| -> Option<String> {
        let start = text.find(&format!("\"{name}\":\""))? + name.len() + 4;
        let end = text[start..].find('"')? + start;
        Some(text[start..end].to_string())
    };
    match (grab("key"), grab("iv")) {
        (Some(k), Some(i)) => Ok((k, i)),
        _ => bail!("the licence didn't contain a key"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockEncryptMut;

    type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;

    fn creds() -> Credentials {
        Credentials {
            locale: "us".into(),
            adp_token: String::new(),
            device_private_key: String::new(),
            device_serial: "SERIAL".into(),
            device_type: "A2CZJZGLK2JJVM".into(),
            device_name: String::new(),
            customer_id: "amzn1.account.X".into(),
            customer_name: String::new(),
        }
    }

    #[test]
    fn decrypts_a_voucher() {
        let c = creds();
        let digest = Sha256::digest(b"A2CZJZGLK2JJVMSERIALamzn1.account.XB0TEST");
        let (key, iv) = digest.split_at(16);
        let plain =
            br#"{"key":"0123456789abcdef0123456789abcdef","iv":"fedcba9876543210fedcba9876543210","refreshDate":"x"}"#;
        let mut buf = plain.to_vec();
        buf.resize(plain.len().div_ceil(16) * 16, 0);
        let len = buf.len();
        let enc = Aes128CbcEnc::new(key.into(), iv.into()).encrypt_padded_mut::<NoPadding>(&mut buf, len).unwrap();
        let b64 = STANDARD.encode(enc);
        let (k, i) = decrypt_voucher(&c, "B0TEST", &b64).unwrap();
        assert_eq!(k, "0123456789abcdef0123456789abcdef");
        assert_eq!(i, "fedcba9876543210fedcba9876543210");
    }

    #[test]
    fn parses_library_items() {
        let v = json!({
            "asin": "B01", "title": "Book", "content_delivery_type": "SinglePartBook",
            "authors": [{"name": "A"}, {"name": "B"}], "narrators": [{"name": "N"}],
            "series": [{"title": "Saga", "sequence": "2"}], "runtime_length_min": 90,
            "product_images": {"500": "https://example.invalid/c.jpg"},
            "publisher_summary": "<p>Hi &amp; bye</p>", "is_finished": true
        });
        let b = parse_item(&v).unwrap();
        assert_eq!(b.authors, "A, B");
        assert_eq!(b.series_seq, "2");
        assert_eq!(b.duration_ms, 90 * 60_000);
        assert_eq!(b.description, "Hi & bye");
        assert!(b.finished);
        assert!(parse_item(&json!({"asin": "P", "content_delivery_type": "PodcastParent"})).is_none());
    }

    #[test]
    fn flattens_nested_chapters() {
        let v = json!([
            {"title": "Part 1", "start_offset_ms": 0, "length_ms": 10, "chapters": [
                {"title": "Ch 1", "start_offset_ms": 10, "length_ms": 100}
            ]},
            {"title": "Ch 2", "start_offset_ms": 110, "length_ms": 100}
        ]);
        let c = parse_chapters(&v);
        assert_eq!(c.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), vec!["Part 1", "Ch 1", "Ch 2"]);
    }
}
