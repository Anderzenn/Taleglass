//! The store screens: browsing the Audible catalog, the wishlist, product pages and buying.

use slint::{Model, ModelRc, VecModel};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::thread;

use super::{model, open_in_browser, post, App};
use crate::audible::api::Api;
use crate::audible::locale;
use crate::audible::store::{Product, Sort, PAGE_SIZE};
use crate::library::art;
use crate::player::{Player, Source};
use crate::util::length;
use crate::{BookItem, Page, StoreItem};

const TAB_TITLES: [&str; 5] = ["Best sellers", "New releases", "Top rated", "Wishlist", "Search results"];

pub struct Store {
    tab: i32,
    query: String,
    page: usize,
    products: Vec<Product>,
    total: usize,
    loading: bool,
    generation: u64,
    model: Rc<VecModel<StoreItem>>,
    /// ASINs on the wishlist, once it has been read.
    wished: HashSet<String>,
    wishlist_read: bool,
    /// Titles bought in this session, until the library sync brings them in.
    pub(super) bought: HashSet<String>,
    credits: Option<f32>,
    /// The title on the product page.
    product: Option<Product>,
    product_loading: bool,
    sample: Option<Player>,
    buying: bool,
    covers_pending: HashSet<String>,
}

impl Default for Store {
    fn default() -> Self {
        Store {
            tab: 0,
            query: String::new(),
            page: 1,
            products: Vec::new(),
            total: 0,
            loading: false,
            generation: 0,
            model: Rc::new(VecModel::default()),
            wished: HashSet::new(),
            wishlist_read: false,
            bought: HashSet::new(),
            credits: None,
            product: None,
            product_loading: false,
            sample: None,
            buying: false,
            covers_pending: HashSet::new(),
        }
    }
}

impl App {
    fn store_api(&self) -> Option<Api> {
        if !self.settings.audible_enabled {
            return None;
        }
        self.audible.clone().map(Api::new)
    }

    fn store_cover_path(&self, asin: &str) -> PathBuf {
        self.paths.cache_dir.join("store").join(format!("{}.jpg", crate::util::safe_name(asin)))
    }

    fn owns(&self, asin: &str) -> bool {
        self.store.bought.contains(asin) || self.books.iter().any(|b| b.asin.as_deref() == Some(asin))
    }

    fn store_item(&mut self, p: &Product) -> StoreItem {
        let sw = art::swatch_for(&p.title);
        let rgb = |c: (u8, u8, u8)| slint::Color::from_rgb_u8(c.0, c.1, c.2);
        let path = self.store_cover_path(&p.asin);
        let cover = if path.exists() { self.image(&path) } else { None };
        let first_author = p.authors.split(',').next().unwrap_or("").trim().to_string();
        let series_label = match (p.series.is_empty(), p.series_seq.is_empty()) {
            (true, _) => String::new(),
            (false, true) => p.series.clone(),
            (false, false) => format!("{}, Book {}", p.series, p.series_seq),
        };
        let glows = art::swatch_palette(&sw);
        let book = BookItem {
            id: -1,
            title: p.title.clone().into(),
            title_upper: p.title.to_uppercase().into(),
            author: p.authors.clone().into(),
            author_upper: first_author.to_uppercase().into(),
            narrator: p.narrators.clone().into(),
            series: p.series.clone().into(),
            series_label: series_label.into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
            tint: rgb(sw.tint),
            shape: rgb(sw.shape),
            ink: rgb(sw.ink),
            pattern: sw.pattern,
            ambient: rgb(glows[0]),
            ambient2: rgb(glows[1]),
            ambient3: rgb(glows[2]),
            duration: if p.runtime_min > 0 { length(p.runtime_min * 60_000).into() } else { "".into() },
            remote: true,
            ..Default::default()
        };
        StoreItem {
            asin: p.asin.clone().into(),
            book,
            narrator: p.narrators.clone().into(),
            price: p.price.clone().into(),
            credit: p.credit_price.is_some(),
            buyable: p.is_buyable,
            rating: p.rating,
            rating_label: if p.rating > 0.0 { format!("{:.1}", p.rating).into() } else { "".into() },
            ratings: match p.num_ratings {
                0 => "".into(),
                1 => "1 rating".into(),
                n => format!("{} ratings", thousands(n)).into(),
            },
            length: if p.runtime_min > 0 { length(p.runtime_min * 60_000).into() } else { "".into() },
            owned: self.owns(&p.asin),
            wished: self.store.wished.contains(&p.asin),
            in_plus: p.in_plus,
        }
    }

    // ── Listing ──────────────────────────────────────────────────────

    pub(super) fn refresh_store(&mut self) {
        let st = self.state();
        st.set_store_items(ModelRc::from(self.store.model.clone()));
        st.set_store_tab(self.store.tab);
        st.set_store_title(TAB_TITLES[self.store.tab as usize].into());
        st.set_store_loading(self.store.loading);
        let has_more = self.store.tab != 3 && self.store.products.len() < self.store.total;
        st.set_store_has_more(has_more);
        let subtitle = match self.store.tab {
            _ if self.store.products.is_empty() && self.store.tab != 3 => String::new(),
            3 => format!(
                "{} {} on your wishlist",
                self.store.products.len(),
                if self.store.products.len() == 1 { "title" } else { "titles" }
            ),
            4 => format!("{} results for “{}”", thousands(self.store.total as i64), self.store.query),
            t => format!("{} · {} titles", TAB_TITLES[t as usize], thousands(self.store.total as i64)),
        };
        st.set_store_subtitle(subtitle.into());
        st.set_store_credits(match self.store.credits {
            Some(c) if (c - 1.0).abs() < 0.01 => "1 credit".into(),
            Some(c) if c.fract().abs() < 0.01 => format!("{} credits", c as i64).into(),
            Some(c) => format!("{c:.1} credits").into(),
            None => "".into(),
        });
        if self.audible.is_some() && self.store.products.is_empty() && !self.store.loading && self.store.generation == 0
        {
            self.store_load(true);
            self.store_read_account();
        }
    }

    /// Credits and the wishlist, read once per visit to the store.
    fn store_read_account(&mut self) {
        let Some(api) = self.store_api() else { return };
        thread::spawn(move || {
            let credits = api.credits();
            let wished = api.wishlist().ok().map(|w| w.into_iter().map(|p| p.asin).collect::<HashSet<_>>());
            post(move |a| {
                a.store.credits = credits;
                if let Some(w) = wished {
                    a.store.wished = w;
                    a.store.wishlist_read = true;
                    a.store_update_rows(None);
                }
                a.refresh_store();
            });
        });
    }

    fn store_load(&mut self, reset: bool) {
        let Some(api) = self.store_api() else { return };
        self.store.generation += 1;
        let generation = self.store.generation;
        if reset {
            self.store.products.clear();
            self.store.model.set_vec(Vec::new());
            self.store.page = 1;
            self.store.total = 0;
        }
        self.store.loading = true;
        self.state().set_store_error("".into());
        let (tab, query, page) = (self.store.tab, self.store.query.clone(), self.store.page);
        thread::spawn(move || {
            let result = match tab {
                3 => api.wishlist().map(|w| {
                    let n = w.len();
                    (w, n)
                }),
                4 => api.search(&query, Sort::Relevance, page),
                t => {
                    let sort = [Sort::BestSellers, Sort::NewReleases, Sort::TopRated][t as usize];
                    api.search("", sort, page)
                }
            };
            post(move |a| a.store_loaded(generation, result));
        });
        self.refresh_store();
    }

    fn store_loaded(&mut self, generation: u64, result: anyhow::Result<(Vec<Product>, usize)>) {
        if generation != self.store.generation {
            return;
        }
        self.store.loading = false;
        match result {
            Ok((list, total)) => {
                if self.store.tab == 3 {
                    self.store.wished = list.iter().map(|p| p.asin.clone()).collect();
                    self.store.wishlist_read = true;
                }
                // Audible sometimes repeats a title across pages.
                let known: HashSet<String> = self.store.products.iter().map(|p| p.asin.clone()).collect();
                let fresh: Vec<Product> = list.into_iter().filter(|p| !known.contains(&p.asin)).collect();
                self.store.total = if fresh.is_empty() { self.store.products.len() } else { total };
                for p in &fresh {
                    let item = self.store_item(p);
                    self.store.model.push(item);
                }
                self.store_fetch_covers(&fresh);
                self.store.products.extend(fresh);
            }
            Err(e) => {
                log::warn!("store: {e:#}");
                self.state().set_store_error(format!("Couldn't reach the Audible store: {e:#}").into());
            }
        }
        self.refresh_store();
    }

    fn store_fetch_covers(&mut self, products: &[Product]) {
        let dir = self.paths.cache_dir.join("store");
        let _ = std::fs::create_dir_all(&dir);
        let mut jobs = Vec::new();
        for p in products {
            let path = self.store_cover_path(&p.asin);
            if p.cover_url.is_empty() || path.exists() || self.store.covers_pending.contains(&p.asin) {
                continue;
            }
            self.store.covers_pending.insert(p.asin.clone());
            jobs.push((p.asin.clone(), p.cover_url.clone(), path));
        }
        if jobs.is_empty() {
            return;
        }
        // A few downloads at a time is plenty and keeps Audible's CDN happy.
        let chunk = jobs.len().div_ceil(4);
        for part in jobs.chunks(chunk.max(1)) {
            let part = part.to_vec();
            thread::spawn(move || {
                for (asin, url, path) in part {
                    let tmp = path.with_extension("part");
                    let ok = crate::audible::fetch_cover(&url, &tmp) && std::fs::rename(&tmp, &path).is_ok();
                    post(move |a| {
                        a.store.covers_pending.remove(&asin);
                        if ok {
                            a.store_update_rows(Some(&asin));
                        }
                    });
                }
            });
        }
    }

    /// Rebuild the listed rows (all of them, or the ones for one title) and the product page.
    pub(super) fn store_update_rows(&mut self, asin: Option<&str>) {
        let products: Vec<(usize, Product)> = self
            .store
            .products
            .iter()
            .enumerate()
            .filter(|(_, p)| asin.map_or(true, |a| a == p.asin))
            .map(|(i, p)| (i, p.clone()))
            .collect();
        for (i, p) in products {
            let item = self.store_item(&p);
            if i < self.store.model.row_count() {
                self.store.model.set_row_data(i, item);
            }
        }
        if let Some(p) = self.store.product.clone() {
            if asin.map_or(true, |a| a == p.asin) {
                let item = self.store_item(&p);
                self.state().set_product(item);
            }
        }
    }

    fn store_pick_tab(&mut self, tab: i32) {
        if tab == self.store.tab && !self.store.products.is_empty() {
            return;
        }
        self.store.tab = tab.clamp(0, 4);
        if tab != 4 {
            self.store.query.clear();
            self.state().set_store_query("".into());
        }
        self.store_load(true);
    }

    fn store_search(&mut self, q: &str) {
        let q = q.trim();
        if q.is_empty() {
            self.store_pick_tab(0);
            return;
        }
        self.store.tab = 4;
        self.store.query = q.to_string();
        self.store_load(true);
    }

    fn store_more(&mut self) {
        if self.store.loading || self.store.tab == 3 {
            return;
        }
        self.store.page = self.store.products.len() / PAGE_SIZE + 1;
        self.store_load(false);
    }

    /// Forget everything about the store, after signing out.
    pub(super) fn store_reset(&mut self) {
        self.stop_sample();
        self.store = Store::default();
        self.refresh_store();
    }

    // ── Product page ─────────────────────────────────────────────────

    fn store_open(&mut self, asin: &str) {
        let Some(p) = self.store.products.iter().find(|p| p.asin == asin).cloned() else { return };
        if self.store.product.as_ref().map(|x| &x.asin) != Some(&p.asin) {
            self.stop_sample();
        }
        self.store.product = Some(p);
        self.store.product_loading = true;
        self.state().set_product_error("".into());
        self.set_page(Page::Product);

        let Some(api) = self.store_api() else { return };
        let asin = asin.to_string();
        thread::spawn(move || {
            let result = api.product(&asin);
            post(move |a| {
                if a.store.product.as_ref().map(|p| &p.asin) != Some(&asin) {
                    return;
                }
                a.store.product_loading = false;
                match result {
                    Ok(mut full) => {
                        // Keep what the listing had if the detail call left it out.
                        if let Some(old) = &a.store.product {
                            if full.cover_url.is_empty() {
                                full.cover_url = old.cover_url.clone();
                            }
                            if full.price.is_empty() {
                                full.price = old.price.clone();
                            }
                        }
                        a.store.product = Some(full);
                    }
                    Err(e) => log::warn!("product details: {e:#}"),
                }
                if a.page == Page::Product {
                    a.refresh_product();
                }
            });
        });
    }

    pub(super) fn refresh_product(&mut self) {
        let Some(p) = self.store.product.clone() else { return };
        let item = self.store_item(&p);
        let eyebrow = match (p.series.is_empty(), p.series_seq.is_empty()) {
            (true, _) => String::new(),
            (false, true) => p.series.to_uppercase(),
            (false, false) => format!("{} · BOOK {}", p.series.to_uppercase(), p.series_seq),
        };
        let mut tags: Vec<slint::SharedString> = Vec::new();
        if p.runtime_min > 0 {
            tags.push(length(p.runtime_min * 60_000).into());
        }
        for g in p.genres.split(',').map(str::trim).filter(|g| !g.is_empty()).take(3) {
            tags.push(g.into());
        }
        if p.in_plus {
            tags.push("Included with Plus".into());
        }
        let mut keys: Vec<slint::SharedString> = Vec::new();
        let mut values: Vec<slint::SharedString> = Vec::new();
        let mut fact = |k: &str, v: &str| {
            if !v.is_empty() {
                keys.push(k.into());
                values.push(v.into());
            }
        };
        fact("Subtitle", &p.subtitle);
        fact("Narrated by", &p.narrators);
        fact("Length", &if p.runtime_min > 0 { length(p.runtime_min * 60_000) } else { String::new() });
        fact("Released", &p.release_date);
        fact("Publisher", &p.publisher);
        fact("Language", &capitalise(&p.language));
        let description = if p.description.is_empty() && !self.store.product_loading {
            "Audible has no description for this title.".to_string()
        } else {
            p.description.clone()
        };

        let st = self.state();
        st.set_product(item);
        st.set_product_loading(self.store.product_loading);
        st.set_product_description(description.into());
        st.set_product_eyebrow(eyebrow.into());
        st.set_product_tags(model(tags));
        st.set_product_facts_keys(model(keys));
        st.set_product_facts_values(model(values));
        st.set_buying(self.store.buying);
        st.set_sample_playing(self.sample_playing());
        st.set_breadcrumb(format!("Store  ›  {}", p.title).into());
    }

    fn sample_playing(&self) -> bool {
        self.store.sample.as_ref().is_some_and(|s| s.is_playing())
    }

    pub(super) fn stop_sample(&mut self) {
        if let Some(s) = &mut self.store.sample {
            s.unload();
        }
        self.state().set_sample_playing(false);
    }

    fn product_sample(&mut self) {
        if self.sample_playing() {
            self.stop_sample();
            return;
        }
        let Some(p) = &self.store.product else { return };
        if p.sample_url.is_empty() {
            self.toast("Audible has no sample for this title.");
            return;
        }
        if !self.ffmpeg_ok {
            self.toast("Samples need FFmpeg. See Settings.");
            return;
        }
        let url = p.sample_url.clone();
        if self.player.is_playing() {
            self.toggle_play();
        }
        let sample = self.store.sample.get_or_insert_with(|| {
            Player::new(self.paths.tmp_dir(), &self.settings.output_device, self.settings.volume)
        });
        sample.load(Source::File(PathBuf::from(url)), 0, 1.0);
        sample.play();
        self.state().set_sample_playing(true);
    }

    /// Called from the main tick.
    pub(super) fn tick_sample(&mut self) {
        let Some(s) = &mut self.store.sample else { return };
        if s.is_playing() && s.ended() {
            self.stop_sample();
        }
        if let Some(err) = self.store.sample.as_ref().and_then(|s| s.take_error()) {
            self.stop_sample();
            self.toast(&format!("Couldn't play the sample: {err}"));
        }
    }

    fn product_wish(&mut self) {
        let Some(p) = self.store.product.clone() else { return };
        let Some(api) = self.store_api() else { return };
        let add = !self.store.wished.contains(&p.asin);
        self.set_wished(&p.asin, add);
        let asin = p.asin.clone();
        thread::spawn(move || {
            let result = if add { api.wishlist_add(&asin) } else { api.wishlist_remove(&asin) };
            post(move |a| match result {
                Ok(()) => {
                    a.toast(if add { "Added to your wishlist." } else { "Removed from your wishlist." });
                }
                Err(e) => {
                    a.set_wished(&asin, !add);
                    a.toast(&format!("Couldn't change the wishlist: {e:#}"));
                }
            });
        });
    }

    fn set_wished(&mut self, asin: &str, on: bool) {
        if on {
            self.store.wished.insert(asin.to_string());
        } else {
            self.store.wished.remove(asin);
        }
        self.store_update_rows(Some(asin));
    }

    fn product_buy(&mut self, with_credit: bool) {
        if self.store.buying {
            return;
        }
        let Some(p) = self.store.product.clone() else { return };
        let Some(api) = self.store_api() else { return };
        self.store.buying = true;
        self.state().set_buying(true);
        self.state().set_product_error("".into());
        thread::spawn(move || {
            let result = api.buy(&p.asin, with_credit);
            let credits = if result.is_ok() { api.credits() } else { None };
            post(move |a| {
                a.store.buying = false;
                a.state().set_buying(false);
                match result {
                    Ok(()) => {
                        a.store.bought.insert(p.asin.clone());
                        a.purchase_retries = 0;
                        if credits.is_some() {
                            a.store.credits = credits;
                        }
                        a.store_update_rows(Some(&p.asin));
                        a.refresh_store();
                        a.toast(&format!("Bought “{}”. It's on its way to your library.", p.title));
                        a.start_sync(false);
                    }
                    Err(e) => {
                        log::warn!("order for {}: {e:#}", p.asin);
                        a.state().set_product_error(format!("{e:#}").into());
                    }
                }
            });
        });
    }

    /// Add a title that comes with the account's plan (Audible Plus) to the library.
    fn product_add(&mut self) {
        if self.store.buying {
            return;
        }
        let Some(p) = self.store.product.clone() else { return };
        let Some(api) = self.store_api() else { return };
        self.store.buying = true;
        self.state().set_buying(true);
        self.state().set_product_error("".into());
        thread::spawn(move || {
            let result = api.add_to_library(&p.asin);
            post(move |a| {
                a.store.buying = false;
                a.state().set_buying(false);
                match result {
                    Ok(()) => {
                        a.store.bought.insert(p.asin.clone());
                        a.purchase_retries = 0;
                        a.store_update_rows(Some(&p.asin));
                        a.toast(&format!("Added “{}” to your library.", p.title));
                        a.start_sync(false);
                    }
                    Err(e) => {
                        log::warn!("adding {} to the library: {e:#}", p.asin);
                        a.state().set_product_error(
                            format!("Audible didn't add it: {e:#}. You can add it on the Audible website instead.")
                                .into(),
                        );
                    }
                }
            });
        });
    }

    fn product_web(&mut self) {
        let Some(p) = &self.store.product else { return };
        let code = self.audible.as_ref().map(|c| c.locale.clone()).unwrap_or_else(|| self.settings.marketplace.clone());
        let domain = locale::by_code(&code).domain;
        open_in_browser(&format!("https://www.audible.{domain}/pd/{}", p.asin));
    }

    fn product_library(&mut self) {
        let Some(p) = &self.store.product else { return };
        let asin = p.asin.clone();
        match self.books.iter().find(|b| b.asin.as_deref() == Some(asin.as_str())).map(|b| b.id) {
            Some(id) => self.open_book(id),
            None => {
                self.toast("Still bringing it in from Audible. It'll show up in a moment.");
                self.start_sync(false);
            }
        }
    }
}

pub(super) fn wire(st: &crate::AppState) {
    use super::with_app;
    st.on_store_search(|q| {
        with_app(|a| a.store_search(&q));
    });
    st.on_store_pick_tab(|t| {
        with_app(|a| a.store_pick_tab(t));
    });
    st.on_store_more(|| {
        with_app(|a| a.store_more());
    });
    st.on_store_open(|asin| {
        with_app(|a| a.store_open(&asin));
    });
    st.on_product_sample(|| {
        with_app(|a| a.product_sample());
    });
    st.on_product_wish(|| {
        with_app(|a| a.product_wish());
    });
    st.on_product_buy(|credit| {
        with_app(|a| a.product_buy(credit));
    });
    st.on_product_web(|| {
        with_app(|a| a.product_web());
    });
    st.on_product_add(|| {
        with_app(|a| a.product_add());
    });
    st.on_product_library(|| {
        with_app(|a| a.product_library());
    });
}

fn thousands(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1234), "1,234");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn capitalises() {
        assert_eq!(capitalise("english"), "English");
        assert_eq!(capitalise(""), "");
    }
}
