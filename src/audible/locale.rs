//! Audible stores. Each has its own Amazon domain and marketplace id.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Locale {
    pub code: &'static str,
    pub name: &'static str,
    pub domain: &'static str,
    pub marketplace_id: &'static str,
}

pub const LOCALES: &[Locale] = &[
    Locale { code: "us", name: "United States", domain: "com", marketplace_id: "AF2M0KC94RCEA" },
    Locale { code: "uk", name: "United Kingdom", domain: "co.uk", marketplace_id: "A2I9A3Q2GNFNGQ" },
    Locale { code: "de", name: "Deutschland", domain: "de", marketplace_id: "AN7V1F1VY261K" },
    Locale { code: "fr", name: "France", domain: "fr", marketplace_id: "A2728XDNODOQ8T" },
    Locale { code: "ca", name: "Canada", domain: "ca", marketplace_id: "A2CQZ5RBY40XE" },
    Locale { code: "au", name: "Australia", domain: "com.au", marketplace_id: "AN7EY7DTAW63G" },
    Locale { code: "it", name: "Italia", domain: "it", marketplace_id: "A2N7FU2W2BU2ZC" },
    Locale { code: "es", name: "España", domain: "es", marketplace_id: "ALMIKO4SZCSAR" },
    Locale { code: "in", name: "India", domain: "in", marketplace_id: "AJO3FBRUE6J4S" },
    Locale { code: "jp", name: "日本", domain: "co.jp", marketplace_id: "A1QAP3MOU4173J" },
    Locale { code: "br", name: "Brasil", domain: "com.br", marketplace_id: "A10J1VAYUDTYRN" },
];

pub fn by_code(code: &str) -> Locale {
    LOCALES.iter().copied().find(|l| l.code == code).unwrap_or(LOCALES[0])
}

impl Locale {
    pub fn api_base(&self) -> String {
        // Debug builds can be pointed at a local stand-in for testing.
        #[cfg(debug_assertions)]
        if let Ok(base) = std::env::var("TALEGLASS_AUDIBLE_API") {
            return base;
        }
        format!("https://api.audible.{}", self.domain)
    }
    pub fn amazon_api(&self) -> String {
        format!("https://api.amazon.{}", self.domain)
    }
    pub fn amazon_www(&self) -> String {
        format!("https://www.amazon.{}", self.domain)
    }
}
