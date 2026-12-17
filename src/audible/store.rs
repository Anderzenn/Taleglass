//! The Audible store: catalog search, product details, wishlist and buying.

use anyhow::{bail, Result};
use serde_json::{json, Value};

use super::api::Api;
use crate::util::strip_html;

/// A title in the Audible catalog.
#[derive(Clone, Debug, Default)]
pub struct Product {
    pub asin: String,
    pub title: String,
    pub subtitle: String,
    pub authors: String,
    pub narrators: String,
    pub series: String,
    pub series_seq: String,
    pub runtime_min: i64,
    pub release_date: String,
    pub publisher: String,
    pub language: String,
    pub description: String,
    pub genres: String,
    pub cover_url: String,
    pub sample_url: String,
    pub rating: f32,
    pub num_ratings: i64,
    /// Cash price, ready to show ("$24.95"). Empty when Audible gave none.
    pub price: String,
    /// Whether the title can be bought with a credit.
    pub credit_price: Option<f32>,
    pub is_buyable: bool,
    /// Included in the Plus catalog (or the local equivalent) for members.
    pub in_plus: bool,
}

/// What a store listing shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Relevance,
    BestSellers,
    NewReleases,
    TopRated,
}

impl Sort {
    fn param(self) -> &'static str {
        match self {
            Sort::Relevance => "Relevance",
            Sort::BestSellers => "BestSellers",
            Sort::NewReleases => "-ReleaseDate",
            Sort::TopRated => "AvgRating",
        }
    }
}

const GROUPS: &str = "contributors,media,price,product_attrs,product_desc,product_extended_attrs,product_plans,rating,sample,series,customer_rights,category_ladders";
const DETAIL_GROUPS: &str = "contributors,media,price,product_attrs,product_desc,product_extended_attrs,product_plans,rating,sample,series,customer_rights,category_ladders";
pub const PAGE_SIZE: usize = 40;

fn names(v: &Value) -> String {
    v.as_array().map(|a| a.iter().filter_map(|x| x["name"].as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default()
}

fn str_of(v: &Value) -> String {
    v.as_str().unwrap_or("").trim().to_string()
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// "$24.95", "24.95 €", "¥1,500"…
pub fn format_price(amount: f64, currency: &str) -> String {
    match currency {
        "USD" => format!("${amount:.2}"),
        "CAD" => format!("CA${amount:.2}"),
        "AUD" => format!("A${amount:.2}"),
        "GBP" => format!("£{amount:.2}"),
        "EUR" => format!("{:.2} €", amount).replace('.', ","),
        "INR" => format!("₹{amount:.0}"),
        "JPY" => format!("¥{amount:.0}"),
        "BRL" => format!("R$ {:.2}", amount).replace('.', ","),
        "" => format!("{amount:.2}"),
        other => format!("{amount:.2} {other}"),
    }
}

pub fn parse_product(p: &Value) -> Option<Product> {
    let asin = str_of(&p["asin"]);
    if asin.is_empty() {
        return None;
    }
    let images = &p["product_images"];
    let cover_url = ["500", "1024", "408", "360"]
        .iter()
        .find_map(|k| images[*k].as_str())
        .or_else(|| images.as_object().and_then(|o| o.values().find_map(|v| v.as_str())))
        .unwrap_or("")
        .to_string();
    let (series, series_seq) = p["series"]
        .as_array()
        .and_then(|a| a.first())
        .map(|s| (str_of(&s["title"]), str_of(&s["sequence"])))
        .unwrap_or_default();
    let description = [&p["merchandising_summary"], &p["publisher_summary"], &p["extended_product_description"]]
        .iter()
        .map(|v| strip_html(v.as_str().unwrap_or("")))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let genres = p["category_ladders"]
        .as_array()
        .map(|ladders| {
            let mut out: Vec<String> = Vec::new();
            for l in ladders {
                if let Some(last) = l["ladder"].as_array().and_then(|x| x.last()) {
                    let n = str_of(&last["name"]);
                    if !n.is_empty() && !out.contains(&n) {
                        out.push(n);
                    }
                }
            }
            out.join(", ")
        })
        .unwrap_or_default();

    let rating_dist = &p["rating"]["overall_distribution"];
    let rating =
        num(&rating_dist["display_average_rating"]).or_else(|| num(&rating_dist["average_rating"])).unwrap_or(0.0);
    let num_ratings = num(&rating_dist["num_ratings"]).unwrap_or(0.0) as i64;

    let price_v = &p["price"];
    let list = if price_v["lowest_price"].is_object() { &price_v["lowest_price"] } else { &price_v["list_price"] };
    let price = match num(&list["base"]) {
        Some(a) if a > 0.0 => format_price(a, list["currency_code"].as_str().unwrap_or("")),
        _ => String::new(),
    };
    let credit_price = num(&price_v["credit_price"]).map(|c| c as f32).filter(|c| *c > 0.0);
    let is_buyable =
        price_v["is_buyable"].as_bool().or_else(|| p["customer_rights"]["is_buyable"].as_bool()).unwrap_or(true);

    let in_plus = p["plans"].as_array().is_some_and(|plans| {
        plans.iter().any(|pl| {
            let n = pl["plan_name"].as_str().unwrap_or("");
            n.contains("Minerva") || n.contains("AYCE") || n.contains("Plus") || n.contains("Rodizio")
        })
    });

    Some(Product {
        asin,
        title: str_of(&p["title"]),
        subtitle: str_of(&p["subtitle"]),
        authors: names(&p["authors"]),
        narrators: names(&p["narrators"]),
        series,
        series_seq,
        runtime_min: num(&p["runtime_length_min"]).unwrap_or(0.0) as i64,
        release_date: str_of(&p["release_date"]),
        publisher: str_of(&p["publisher_name"]),
        language: str_of(&p["language"]),
        description,
        genres,
        cover_url,
        sample_url: str_of(&p["sample_url"]),
        rating: rating as f32,
        num_ratings,
        price,
        credit_price,
        is_buyable,
        in_plus,
    })
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

impl Api {
    /// Search the catalog, or list it in some order when `keywords` is empty.
    /// Returns the products and how many there are in total.
    pub fn search(&self, keywords: &str, sort: Sort, page: usize) -> Result<(Vec<Product>, usize)> {
        let mut q = format!(
            "/1.0/catalog/products?num_results={PAGE_SIZE}&page={page}&products_sort_by={}&response_groups={GROUPS}&image_sizes=500",
            sort.param()
        );
        if !keywords.trim().is_empty() {
            q.push_str(&format!("&keywords={}", enc(keywords.trim())));
        }
        let v = self.call("GET", &q, None, &[])?;
        let list: Vec<Product> =
            v["products"].as_array().map(|a| a.iter().filter_map(parse_product).collect()).unwrap_or_default();
        let total = num(&v["total_results"]).map(|t| t as usize).unwrap_or(list.len());
        Ok((list, total))
    }

    pub fn product(&self, asin: &str) -> Result<Product> {
        let q = format!("/1.0/catalog/products/{}?response_groups={DETAIL_GROUPS}&image_sizes=500", enc(asin));
        let v = self.call("GET", &q, None, &[])?;
        match parse_product(&v["product"]) {
            Some(p) => Ok(p),
            None => bail!("Audible didn't return that title"),
        }
    }

    pub fn wishlist(&self) -> Result<Vec<Product>> {
        let mut out = Vec::new();
        for page in 0..20 {
            let q = format!(
                "/1.0/wishlist?num_results=50&page={page}&sort_by=-DateAdded&response_groups={GROUPS}&image_sizes=500"
            );
            let v = self.call("GET", &q, None, &[])?;
            let items: Vec<Product> =
                v["products"].as_array().map(|a| a.iter().filter_map(parse_product).collect()).unwrap_or_default();
            let n = items.len();
            out.extend(items);
            if n < 50 {
                break;
            }
        }
        Ok(out)
    }

    pub fn wishlist_add(&self, asin: &str) -> Result<()> {
        self.call("POST", "/1.0/wishlist", Some(&json!({ "asin": asin })), &[])?;
        Ok(())
    }

    pub fn wishlist_remove(&self, asin: &str) -> Result<()> {
        self.call("DELETE", &format!("/1.0/wishlist/{}", enc(asin)), None, &[])?;
        Ok(())
    }

    /// Buy a title, with a credit or with the account's default payment method.
    pub fn buy(&self, asin: &str, use_credit: bool) -> Result<()> {
        let body = json!({ "asin": asin, "audiblecreditapplied": if use_credit { "true" } else { "false" } });
        let v = self.call("POST", "/1.0/orders", Some(&body), &[])?;
        // A refused order can still come back as 200 with a status inside.
        let status = v["order_status"].as_str().or(v["status"].as_str()).unwrap_or("").to_lowercase();
        if status.contains("fail") || status.contains("denied") || status.contains("error") {
            let msg = v["message"].as_str().or(v["status_reason"].as_str()).unwrap_or(&status).to_string();
            bail!("Audible didn't complete the order: {msg}");
        }
        Ok(())
    }

    /// Credits left on the account, when Audible says.
    ///
    /// Audible doesn't document where the balance lives, and marketplaces
    /// differ, so ask a few places and take the first answer.
    pub fn credits(&self) -> Option<f32> {
        const PLACES: &[&str] = &[
            "/1.0/account/information?response_groups=customer_benefits",
            "/1.0/account/information?response_groups=customer_benefits,subscription_details,plan_summary",
            "/1.0/account/information?response_groups=subscription_details,plan_summary",
            "/1.0/customer/information?response_groups=subscription_details_rodizio,subscription_details_premium,customer_segment",
            "/1.0/customer/status?response_groups=benefits_status,member_giving_status,prime_benefits_status,prime_status",
        ];
        for place in PLACES {
            match self.call("GET", place, None, &[]) {
                Ok(v) => {
                    if let Some(c) = find_credits(&v, false) {
                        log::info!("credit balance {c} from {place}");
                        return Some(c);
                    }
                    let mut keys = Vec::new();
                    credit_keys(&v, "", &mut keys);
                    log::info!("no credit balance in {place}; credit fields: {keys:?}");
                }
                Err(e) => log::info!("credit balance from {place}: {e:#}"),
            }
        }
        None
    }
}

/// Look for a credit balance anywhere in the account information.
/// `in_credit` is true inside an object whose own name mentions credits,
/// where a plain "balance" or "available" is enough.
fn find_credits(v: &Value, in_credit: bool) -> Option<f32> {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                let k = k.to_lowercase();
                let about_credit = in_credit || k.contains("credit");
                let is_amount = k.contains("balance")
                    || k.contains("available")
                    || k.contains("remaining")
                    || k.contains("count")
                    || k == "amount"
                    || k == "value";
                let is_other = k.contains("pending")
                    || k.contains("per_")
                    || k.contains("monthly")
                    || k.contains("renewal")
                    || k.contains("limit")
                    || k.contains("max");
                if about_credit && is_amount && !is_other {
                    if let Some(n) = num(val) {
                        return Some(n as f32);
                    }
                    if let Some(n) = find_credits(val, true) {
                        return Some(n);
                    }
                }
            }
            map.iter().find_map(|(k, val)| find_credits(val, in_credit || k.to_lowercase().contains("credit")))
        }
        Value::Array(a) => a.iter().find_map(|x| find_credits(x, in_credit)),
        _ => None,
    }
}

/// Paths of fields that mention credits, for the log.
fn credit_keys(v: &Value, at: &str, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (k, val) in map {
                let path = if at.is_empty() { k.clone() } else { format!("{at}.{k}") };
                if k.to_lowercase().contains("credit") {
                    out.push(path.clone());
                }
                credit_keys(val, &path, out);
            }
        }
        Value::Array(a) => {
            for x in a {
                credit_keys(x, &format!("{at}[]"), out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_catalog_product() {
        let v = json!({
            "asin": "B0TEST",
            "title": "The Long Signal",
            "authors": [{"name": "Mara Ellison"}],
            "narrators": [{"name": "Daniel Okafor"}],
            "series": [{"title": "The Meridian Cycle", "sequence": "2"}],
            "runtime_length_min": 754,
            "publisher_summary": "<p>A relay station <b>keeps</b> listening.</p>",
            "product_images": {"500": "https://example.com/c.jpg"},
            "sample_url": "https://example.com/s.mp3",
            "rating": {"overall_distribution": {"display_average_rating": "4.6", "num_ratings": 1234}},
            "price": {"credit_price": 1.0, "is_buyable": true, "list_price": {"base": 24.95, "currency_code": "USD"}},
            "plans": [{"plan_name": "US Minerva"}],
            "category_ladders": [{"ladder": [{"name": "Science Fiction & Fantasy"}, {"name": "Science Fiction"}]}]
        });
        let p = parse_product(&v).unwrap();
        assert_eq!(p.authors, "Mara Ellison");
        assert_eq!(p.series_seq, "2");
        assert_eq!(p.description, "A relay station keeps listening.");
        assert_eq!(p.price, "$24.95");
        assert_eq!(p.credit_price, Some(1.0));
        assert!((p.rating - 4.6).abs() < 0.01);
        assert_eq!(p.num_ratings, 1234);
        assert!(p.in_plus);
        assert_eq!(p.genres, "Science Fiction");
        assert!(parse_product(&json!({"title": "no asin"})).is_none());
    }

    #[test]
    fn formats_prices() {
        assert_eq!(format_price(24.95, "USD"), "$24.95");
        assert_eq!(format_price(19.9, "EUR"), "19,90 €");
        assert_eq!(format_price(1500.0, "JPY"), "¥1500");
    }

    #[test]
    fn finds_credit_balance() {
        let v = json!({"customer_benefits": {"credit_summary": {"available_credit_count": 3, "next_credit": "2027-01-01"}}});
        assert_eq!(find_credits(&v, false), Some(3.0));
        assert_eq!(find_credits(&json!({"x": 1}), false), None);
        let nested = json!({"credit_summary": {"pending": 1, "balance": {"amount": "2.0"}}});
        assert_eq!(find_credits(&nested, false), Some(2.0));
        let wallet = json!({"credits": [{"balance": 4}]});
        assert_eq!(find_credits(&wallet, false), Some(4.0));
    }
}
