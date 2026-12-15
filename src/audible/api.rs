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
    /// For a title Audible sells in several parts: the parts' ASINs, in order. Downloading the
    /// book fetches every part and joins them into one file.
    pub parts: Vec<String>,
}

/// Where Audible thinks a book was last listened to.
#[derive(Clone, Debug)]
pub struct LastPosition {
    pub position_ms: i64,
    /// Unix time of the last update, 0 when unknown.
    pub updated: i64,
}

const LIBRARY_GROUPS: &str = "contributors,media,product_attrs,product_desc,product_details,product_extended_attrs,series,category_ladders,is_finished,percent_complete,relationships";

/// Parent titles whose parts or episodes are separate items.
/// For one part of a multi-part title: the title's ASIN and the part's place in it.
fn component_parent(it: &Value) -> Option<(String, i64)> {
    it["relationships"].as_array()?.iter().find_map(|r| {
        let is_parent = r["relationship_to_product"].as_str() == Some("parent");
        let is_part = r["relationship_type"].as_str() == Some("component");
        if !(is_parent && is_part) {
            return None;
        }
        let sort = r["sort"].as_str().and_then(|s| s.parse().ok()).or(r["sort"].as_i64()).unwrap_or(0);
        Some((r["asin"].as_str()?.to_string(), sort))
    })
}

/// "The Silmarillion, Part 2" → "The Silmarillion". Titles without a part number stay as they are.
pub fn strip_part(title: &str) -> String {
    let lower = title.to_lowercase();
    if let Some(i) = lower.rfind("part ") {
        let rest = lower[i + 5..].trim_end_matches(')').trim();
        let number = rest.split(" of ").next().unwrap_or("");
        let is_number = !number.is_empty()
            && (number.chars().all(|c| c.is_ascii_digit())
                || ["one", "two", "three", "four", "five", "six"].contains(&number));
        if is_number && i > 0 {
            let head = title[..i].trim_end_matches(|c: char| c.is_whitespace() || ",:-–—(".contains(c));
            if !head.is_empty() {
                return head.to_string();
            }
        }
    }
    title.to_string()
}

/// One book made of the parts Audible sells a title in.
fn merge_parts(parent: Option<RemoteBook>, mut parts: Vec<(i64, RemoteBook)>) -> Option<RemoteBook> {
    parts.sort_by_key(|(sort, _)| *sort);
    parts.dedup_by(|a, b| a.1.asin == b.1.asin);
    let first = parts.first().map(|p| p.1.clone());
    let mut book = parent.or_else(|| {
        let mut b = first.clone()?;
        b.title = strip_part(&b.title);
        b.asin = String::new();
        Some(b)
    })?;
    let total: i64 = parts.iter().map(|p| p.1.duration_ms).sum();
    book.duration_ms = book.duration_ms.max(total);
    if let Some(f) = &first {
        for (field, from) in [
            (&mut book.authors, &f.authors),
            (&mut book.narrators, &f.narrators),
            (&mut book.cover_url, &f.cover_url),
            (&mut book.description, &f.description),
            (&mut book.genres, &f.genres),
        ] {
            if field.is_empty() {
                *field = from.clone();
            }
        }
    }
    book.finished = !parts.is_empty() && parts.iter().all(|p| p.1.finished);
    book.parts = parts.into_iter().map(|p| p.1.asin).collect();
    Some(book)
}

fn has_children(it: &Value) -> bool {
    matches!(it["content_delivery_type"].as_str(), Some("PodcastParent") | Some("MultiPartBook") | Some("Periodical"))
}

/// Where to download a book from and how to decrypt it.
#[derive(Clone, Debug)]
pub struct License {
    pub url: String,
    pub format: String,
    /// AES key and IV for AAXC files, as hex. `None` for files without DRM.
    pub key_iv: Option<(String, String)>,
    /// Which edition of the book this is; needed to save positions back to Audible.
    pub acr: String,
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

    /// Every title in the library, following the pages. Podcasts and books Audible sells in
    /// several parts come as one item per episode or part, grouped like a series.
    pub fn library(&self) -> Result<Vec<RemoteBook>> {
        let mut out = Vec::new();
        let mut parents = Vec::new();
        // Parts of multi-part titles, by the title's ASIN.
        let mut parts: std::collections::HashMap<String, Vec<(i64, RemoteBook)>> = Default::default();
        for page in 1..=50 {
            let path = format!(
                "/1.0/library?num_results=1000&page={page}&response_groups={LIBRARY_GROUPS}&image_sizes=500,1024"
            );
            let v = self.call("GET", &path, None, &[])?;
            let items = v["items"].as_array().cloned().unwrap_or_default();
            let n = items.len();
            for it in items {
                if has_children(&it) {
                    parents.push(it);
                } else if let Some((parent, sort)) = component_parent(&it) {
                    if let Some(b) = parse_item(&it) {
                        parts.entry(parent).or_default().push((sort, b));
                    }
                } else if let Some(b) = parse_item(&it) {
                    out.push(b);
                }
            }
            if n < 1000 {
                break;
            }
        }
        let known: std::collections::HashSet<String> = out.iter().map(|b| b.asin.clone()).collect();
        for parent in parents {
            let asin = parent["asin"].as_str().unwrap_or_default().to_string();
            let podcast = parent["content_delivery_type"].as_str() == Some("PodcastParent");
            let children = match self.children(&parent) {
                Ok(c) => c,
                Err(e) => {
                    log::warn!("parts of {asin}: {e:#}");
                    Vec::new()
                }
            };
            if podcast {
                // Podcast episodes stay separate, grouped as a series under the podcast's name.
                out.extend(children.into_iter().filter(|c| !known.contains(&c.asin)));
                continue;
            }
            let mut list = parts.remove(&asin).unwrap_or_default();
            for (i, c) in children.into_iter().enumerate() {
                if !list.iter().any(|(_, p)| p.asin == c.asin) {
                    list.push((i as i64 + 1, c));
                }
            }
            if let Some(b) = merge_parts(parse_item(&parent), list) {
                out.push(b);
            }
        }
        // Parts whose title wasn't listed itself: still one book, named after the parts.
        for (asin, list) in parts {
            if let Some(mut b) = merge_parts(None, list) {
                b.asin = asin;
                out.push(b);
            }
        }
        Ok(out)
    }

    /// The episodes of a podcast or the parts of a multi-part book.
    fn children(&self, parent: &Value) -> Result<Vec<RemoteBook>> {
        let asin = parent["asin"].as_str().unwrap_or_default();
        let podcast = parent["content_delivery_type"].as_str() == Some("PodcastParent");
        let mut items: Vec<Value> = Vec::new();
        for page in 1..=20 {
            let path = format!(
                "/1.0/library?parent_asin={asin}&num_results=1000&page={page}&response_groups={LIBRARY_GROUPS}&image_sizes=500,1024"
            );
            let v = self.call("GET", &path, None, &[])?;
            let list = v["items"].as_array().cloned().unwrap_or_default();
            let n = list.len();
            items.extend(list);
            if n < 1000 {
                break;
            }
        }
        // Podcast episodes aren't always listed in the library itself; the catalog knows them.
        if items.is_empty() {
            let v =
                self.call("GET", &format!("/1.0/catalog/products/{asin}?response_groups=relationships"), None, &[])?;
            let mut kids: Vec<(i64, String)> = v["product"]["relationships"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["relationship_to_product"].as_str() == Some("child"))
                .filter_map(|r| {
                    let sort = r["sort"].as_str().and_then(|s| s.parse().ok()).or(r["sort"].as_i64()).unwrap_or(0);
                    Some((sort, r["asin"].as_str()?.to_string()))
                })
                .collect();
            kids.sort();
            for chunk in kids.chunks(40) {
                let asins = chunk.iter().map(|(_, a)| a.as_str()).collect::<Vec<_>>().join(",");
                let v = self.call(
                    "GET",
                    &format!(
                        "/1.0/catalog/products?asins={asins}&response_groups={LIBRARY_GROUPS}&image_sizes=500,1024"
                    ),
                    None,
                    &[],
                )?;
                items.extend(v["products"].as_array().cloned().unwrap_or_default());
            }
        }
        let parent_book = parse_item(parent);
        let parent_title = parent_book.as_ref().map(|p| p.title.clone()).unwrap_or_default();
        let mut out = Vec::new();
        for (i, it) in items.iter().enumerate() {
            let Some(mut b) = parse_item(it) else { continue };
            b.series = parent_title.clone();
            b.series_seq = (i + 1).to_string();
            if let Some(p) = &parent_book {
                if b.cover_url.is_empty() {
                    b.cover_url = p.cover_url.clone();
                }
                if b.authors.is_empty() {
                    b.authors = p.authors.clone();
                }
            }
            if podcast && !b.genres.split(", ").any(|g| g == "Podcasts") {
                b.genres = if b.genres.is_empty() { "Podcasts".into() } else { format!("Podcasts, {}", b.genres) };
            }
            out.push(b);
        }
        Ok(out)
    }

    /// Where Audible last saw each of these books, for the ones it knows about.
    pub fn last_positions(&self, asins: &[String]) -> Result<std::collections::HashMap<String, LastPosition>> {
        let mut out = std::collections::HashMap::new();
        for chunk in asins.chunks(25) {
            let v =
                self.call("GET", &format!("/1.0/annotations/lastpositions?asins={}", chunk.join(",")), None, &[])?;
            for a in v["asin_last_position_heard_annots"].as_array().into_iter().flatten() {
                let (Some(asin), heard) = (a["asin"].as_str(), &a["last_position_heard"]) else { continue };
                if heard["status"].as_str() == Some("DoesNotExist") {
                    continue;
                }
                let Some(pos) = heard["position_ms"].as_i64() else { continue };
                let updated = heard["last_updated"].as_str().map(parse_time).unwrap_or(0);
                out.insert(asin.to_string(), LastPosition { position_ms: pos, updated });
            }
        }
        Ok(out)
    }

    /// Tell Audible where you are in a book, so the phone app carries on from there.
    pub fn set_last_position(&self, asin: &str, acr: &str, position_ms: i64) -> Result<()> {
        let body = json!({ "acr": acr, "asin": asin, "position_ms": position_ms.max(0) });
        self.call("PUT", &format!("/1.0/lastpositions/{asin}"), Some(&body), &[])?;
        Ok(())
    }

    /// The content reference Audible wants alongside a saved position.
    pub fn content_reference(&self, asin: &str) -> Result<String> {
        let v = self.call(
            "GET",
            &format!("/1.0/content/{asin}/metadata?response_groups=content_reference&quality=High&drm_type=Adrm"),
            None,
            &[],
        )?;
        v["content_metadata"]["content_reference"]["acr"]
            .as_str()
            .map(str::to_string)
            .context("Audible didn't say which edition of the book this is")
    }

    /// Add a title that's free with the account's plan (Audible Plus and the like) to the library.
    pub fn add_to_library(&self, asin: &str) -> Result<()> {
        self.call("POST", "/1.0/library/item", Some(&json!({ "asin": asin })), &[])?;
        Ok(())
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
        let acr = lic["content_metadata"]["content_reference"]["acr"].as_str().unwrap_or("").to_string();
        Ok(License { url, format, key_iv, acr })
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

/// "2026-03-01T18:22:05.123Z" and similar, as Unix time.
fn parse_time(s: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|t| t.timestamp())
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").map(|t| t.and_utc().timestamp()))
        .unwrap_or(0)
}

fn parse_item(it: &Value) -> Option<RemoteBook> {
    let asin = it["asin"].as_str()?.to_string();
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
        parts: Vec::new(),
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
        assert!(has_children(&json!({"asin": "P", "content_delivery_type": "PodcastParent"})));
        assert!(!has_children(&v));
    }

    #[test]
    fn joins_the_parts_of_a_title() {
        assert_eq!(strip_part("The Silmarillion, Part 2"), "The Silmarillion");
        assert_eq!(strip_part("The Silmarillion Part 1"), "The Silmarillion");
        assert_eq!(strip_part("Shogun (Part 2 of 3)"), "Shogun");
        assert_eq!(strip_part("Part 1"), "Part 1");
        assert_eq!(strip_part("The Fellowship of the Ring"), "The Fellowship of the Ring");
        assert_eq!(strip_part("Party Games"), "Party Games");
        let part = |asin: &str, title: &str, sort: i64| {
            json!({"asin": asin, "title": title, "runtime_length_min": 60,
                   "authors": [{"name": "J. R. R. Tolkien"}],
                   "relationships": [{"asin": "SILM", "relationship_to_product": "parent",
                                      "relationship_type": "component", "sort": sort.to_string()},
                                     {"asin": "SER", "relationship_to_product": "parent",
                                      "relationship_type": "series", "sort": "9"}]})
        };
        let p2 = part("P2", "The Silmarillion, Part 2", 2);
        let p1 = part("P1", "The Silmarillion, Part 1", 1);
        assert_eq!(component_parent(&p1), Some(("SILM".to_string(), 1)));
        assert_eq!(
            component_parent(&json!({"asin": "X", "relationships": [
            {"asin": "SER", "relationship_to_product": "parent", "relationship_type": "series"}]})),
            None
        );
        let list = vec![(2, parse_item(&p2).unwrap()), (1, parse_item(&p1).unwrap())];
        let b = merge_parts(None, list).unwrap();
        assert_eq!(b.title, "The Silmarillion");
        assert_eq!(b.parts, vec!["P1", "P2"]);
        assert_eq!(b.duration_ms, 120 * 60_000);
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
