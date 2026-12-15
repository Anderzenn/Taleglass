//! Audible account support: sign in, read the library, download books as M4B.

pub mod api;
pub mod auth;
pub mod browser_login;
pub mod download;
pub mod locale;
pub mod store;

/// Fetch a cover image to `to`. Returns true on success.
pub fn fetch_cover(url: &str, to: &std::path::Path) -> bool {
    if url.is_empty() {
        return false;
    }
    let Ok(resp) = api::agent().get(url).call() else { return false };
    let mut bytes = Vec::new();
    if std::io::Read::read_to_end(&mut resp.into_reader(), &mut bytes).is_err() || bytes.is_empty() {
        return false;
    }
    std::fs::write(to, bytes).is_ok()
}
