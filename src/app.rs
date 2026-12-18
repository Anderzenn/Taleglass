//! The app controller: owns the library, the player and the Audible session,
//! answers UI callbacks and keeps the UI models up to date.

use anyhow::Result;
use slint::winit_030::{winit, WinitWindowAccessor};
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::audible::{self, api::Api, auth, download, locale};
use crate::config::{Paths, Settings};
use crate::library::art;
use crate::library::db::{Book, Bookmark, Chapter, Collection, Db};
use crate::library::scan;
use crate::media_keys::{MediaCommand, MediaKeys};
use crate::player::{wave, Player, Source};
use crate::tray::{Tray, TrayCommand, TrayState};
use crate::util::{self, clock, length, parse_hex, speed_label};
use crate::{
    AppState, BookItem, BookmarkItem, ChapterItem, Choice, CompactWindow, GroupItem, MainWindow, Marketplace,
    NavCollection, Page, SmartCollection,
};

mod prefs;
mod progress;
mod store;
mod updates;

const SPEEDS: [f32; 5] = [0.8, 1.0, 1.25, 1.5, 2.0];
const SLEEPS: [&str; 4] = ["Off", "15 min", "30 min", "End of chapter"];
const WAVE_BARS: usize = 120;
/// Shown when the licence notices aren't installed next to the program (a build from source).
const LICENCE_PAGE: &str = "https://github.com/Anderzenn/Taleglass/blob/main/LICENSE";

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Run `f` with the app, if it exists and isn't already in use.
pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => guard.as_mut().map(f),
        Err(_) => {
            log::warn!("app is busy; ignoring a re-entrant call");
            None
        }
    })
}

/// Run `f` on the UI thread with the app.
fn post(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        with_app(f);
    });
}

#[derive(Clone, Debug, PartialEq)]
enum Shelf {
    All,
    Downloaded,
    Collection(i64),
    Series(String),
    Author(String),
    Narrator(String),
    Search(String),
    /// An automatic collection: "listening", "not-started", "finished" or "genre:<name>".
    Smart(String),
}

enum Sleep {
    Off,
    At(Instant),
    EndOfChapter,
}

struct Now {
    book_id: i64,
    chapters: Vec<Chapter>,
    chapter: usize,
    waves: HashMap<usize, Vec<f32>>,
    wave_pending: HashSet<usize>,
    bookmarks: Vec<Bookmark>,
}

struct Dl {
    progress: f32,
    label: String,
    cancel: Arc<AtomicBool>,
}

pub struct App {
    main: MainWindow,
    compact: CompactWindow,
    paths: Paths,
    settings: Settings,
    db: Db,
    books: Vec<Book>,
    chapter_counts: HashMap<i64, usize>,
    images: HashMap<PathBuf, Option<Image>>,
    collections: Vec<Collection>,
    player: Player,
    media: Option<MediaKeys>,
    now: Option<Now>,
    sleep: Sleep,
    sleep_index: usize,
    page: Page,
    history: Vec<Page>,
    shelf: Shelf,
    detail: Option<i64>,
    audible: Option<auth::Credentials>,
    pending_login: Option<auth::PendingLogin>,
    /// The sign-in window, while it's open.
    login_window: Option<Arc<std::sync::Mutex<std::process::Child>>>,
    /// Profile folder of a browser used for signing in, removed when it closes.
    login_profile: Option<PathBuf>,
    login_browser_tried: bool,
    login_gen: u64,
    /// Signing in through the window rather than the browser.
    login_via_window: bool,
    syncing: bool,
    downloads: HashMap<i64, Dl>,
    scanning: bool,
    last_saved: Instant,
    last_media_update: Instant,
    toast_until: Option<Instant>,
    clipboard: Option<arboard::Clipboard>,
    ffmpeg_ok: bool,
    tray: Option<Tray>,
    main_visible: bool,
    compact_visible: bool,
    /// When a position was last sent to Audible, and what was sent for each book.
    last_push: Option<Instant>,
    pushed: HashMap<String, i64>,
    /// When the current book was loaded; tells apart positions picked up from Audible.
    loaded_at: Instant,
    /// When playback was last paused, for rewinding a little on resume.
    paused_at: Option<Instant>,
    /// True once the current book has been played or moved in this copy since it was loaded
    /// (or since its position came from another device). Until then this copy has nothing new
    /// to save or send, and mustn't overwrite what another device saved.
    heard: bool,
    /// When this copy last asked Audible for the current book's position.
    last_pull: Option<Instant>,
    /// When the person last moved the position here (seeking, skipping).
    moved_at: Instant,
    /// When the current book had last been played before it was loaded.
    prev_played: i64,
    store: store::Store,
    updates: updates::Updates,
    /// Another sync was asked for while one was running.
    sync_again: bool,
    last_sync: Option<Instant>,
    /// When to look again for titles just bought that Audible hasn't listed yet.
    next_sync_at: Option<Instant>,
    purchase_retries: u32,
    started_at: Instant,
    /// Set once `shutdown` has run, so it only runs once.
    shut_down: bool,
    /// Answers copies of Taleglass started while this one runs.
    instance: Option<crate::instance::Instance>,
}

impl App {
    pub fn install(main: MainWindow, compact: CompactWindow, paths: Paths, ffmpeg_ok: bool) -> Result<()> {
        let settings = Settings::load(&paths.settings_file());
        util::set_activation_bytes(&settings.activation_bytes);
        let db = Db::open(&paths.database())?;
        let audible = auth::Credentials::load(&paths.audible_file());
        let player = Player::new(paths.tmp_dir(), &settings.output_device, settings.volume);
        let app = App {
            main,
            compact,
            paths,
            settings,
            db,
            books: Vec::new(),
            chapter_counts: HashMap::new(),
            images: HashMap::new(),
            collections: Vec::new(),
            player,
            media: None,
            now: None,
            sleep: Sleep::Off,
            sleep_index: 0,
            page: Page::Home,
            history: Vec::new(),
            shelf: Shelf::All,
            detail: None,
            audible,
            pending_login: None,
            login_window: None,
            login_profile: None,
            login_browser_tried: false,
            login_gen: 0,
            login_via_window: false,
            syncing: false,
            downloads: HashMap::new(),
            scanning: false,
            last_saved: Instant::now(),
            last_media_update: Instant::now(),
            toast_until: None,
            clipboard: None,
            tray: None,
            main_visible: true,
            compact_visible: false,
            last_push: None,
            pushed: HashMap::new(),
            loaded_at: Instant::now(),
            paused_at: None,
            heard: false,
            last_pull: None,
            moved_at: Instant::now(),
            prev_played: 0,
            store: store::Store::default(),
            updates: updates::Updates::default(),
            sync_again: false,
            last_sync: None,
            next_sync_at: None,
            purchase_retries: 0,
            started_at: Instant::now(),
            shut_down: false,
            instance: None,
            ffmpeg_ok,
        };
        APP.with(|cell| *cell.borrow_mut() = Some(app));
        with_app(|a| a.start());
        Ok(())
    }

    fn state(&self) -> AppState<'_> {
        self.main.global::<AppState>()
    }

    fn start(&mut self) {
        wire(&self.main.global::<AppState>(), false);
        store::wire(&self.main.global::<AppState>());
        prefs::wire(&self.main.global::<AppState>());
        updates::wire(&self.main.global::<AppState>());
        // Whatever an earlier update left behind.
        let _ = std::fs::remove_dir_all(self.paths.cache_dir.join("update"));
        wire(&self.compact.global::<AppState>(), true);

        // Windows and macOS get their tray icon once the event loop runs (see `attach_platform`).
        if cfg!(target_os = "linux") {
            self.tray = Tray::start(|cmd| post(move |a| a.tray_command(cmd)));
        }
        self.state().set_tray_available(self.tray.is_some() || cfg!(any(windows, target_os = "macos")));

        let st = self.state();
        st.set_marketplaces(model(
            locale::LOCALES.iter().map(|l| Marketplace { code: l.code.into(), name: l.name.into() }).collect(),
        ));
        st.set_marketplace_index(
            locale::LOCALES.iter().position(|l| l.code == self.settings.marketplace).unwrap_or(0) as i32
        );
        st.set_ffmpeg_ok(self.ffmpeg_ok);
        for s in [self.state(), self.compact.global::<AppState>()] {
            s.set_compact_pinned(self.settings.compact_pinned);
        }

        self.reload_books();
        self.refresh_settings();
        if let Some(id) = self.settings.last_book {
            if self.books.iter().any(|b| b.id == id && b.on_disk()) {
                self.load_book(id, false);
            }
        }
        self.refresh_now_playing();
        match self.settings.start_page {
            1 => self.page = Page::Library,
            2 if self.now.is_some() => self.page = Page::Player,
            _ => {}
        }
        self.refresh_page();
        if self.settings.scan_on_start {
            self.start_scan();
        }
        if self.audible.is_some() && self.settings.audible_enabled && self.settings.sync_on_start {
            self.start_sync(false);
        }
        self.update_tray();
        self.refresh_palettes();
        if !self.ffmpeg_ok {
            self.toast("FFmpeg isn't installed, so books can't be played yet. See Settings.");
        }
    }

    // ── Library data ─────────────────────────────────────────────────

    /// Libraries from before 0.6 kept one colour per cover. Work out the full palettes in
    /// the background, once.
    fn refresh_palettes(&mut self) {
        let old: Vec<i64> = self
            .books
            .iter()
            .filter(|b| b.cover_path.as_ref().is_some_and(|p| p.exists()) && !b.ambient.contains(','))
            .map(|b| b.id)
            .collect();
        if old.is_empty() {
            return;
        }
        let db_path = self.paths.database();
        thread::spawn(move || {
            let Ok(db) = Db::open(&db_path) else { return };
            let Ok(books) = db.books() else { return };
            for mut b in books.into_iter().filter(|b| old.contains(&b.id)) {
                scan::apply_colours(&mut b);
                if let Err(e) = db.save_book(&b) {
                    log::warn!("saving colours: {e:#}");
                }
            }
            post(|a| {
                a.reload_books();
                a.refresh_library_lists();
                a.refresh_now_playing();
                a.refresh_page();
            });
        });
    }

    fn reload_books(&mut self) {
        match self.db.books() {
            Ok(b) => self.books = b,
            Err(e) => log::error!("reading the library: {e:#}"),
        }
        self.chapter_counts = self.db.chapter_counts().unwrap_or_default();
        self.collections = self.db.collections().unwrap_or_default();
        self.refresh_library_lists();
    }

    fn book(&self, id: i64) -> Option<&Book> {
        self.books.iter().find(|b| b.id == id)
    }

    fn book_mut(&mut self, id: i64) -> Option<&mut Book> {
        self.books.iter_mut().find(|b| b.id == id)
    }

    fn image(&mut self, path: &Path) -> Option<Image> {
        if let Some(i) = self.images.get(path) {
            return i.clone();
        }
        let img = rounded_cover(path);
        self.images.insert(path.to_path_buf(), img.clone());
        img
    }

    fn item(&mut self, b: &Book) -> BookItem {
        let sw = art::swatch_for(&b.title);
        let rgb = |c: (u8, u8, u8)| slint::Color::from_rgb_u8(c.0, c.1, c.2);
        let cover = b.cover_path.clone().filter(|p| p.exists()).and_then(|p| self.image(&p));
        let on_disk = b.on_disk();
        let dl = self.downloads.get(&b.id);
        let speed = if b.speed > 0.0 { b.speed } else { 1.0 };
        let left_ms = ((b.duration_ms - b.position_ms).max(0) as f32 / speed) as i64;
        let status = if b.finished {
            "Finished"
        } else if b.position_ms > 0 {
            "Listening"
        } else if on_disk || !b.is_audible() {
            "Not started"
        } else {
            "Not downloaded"
        };
        let seq_status =
            if b.series_seq.is_empty() { status.to_string() } else { format!("{} · {status}", b.series_seq) };
        let glows = palette(&b.ambient, &sw);
        BookItem {
            id: b.id as i32,
            title: b.title.clone().into(),
            title_upper: b.title.to_uppercase().into(),
            author: b.authors.clone().into(),
            author_upper: b.first_author().to_uppercase().into(),
            narrator: b.narrators.clone().into(),
            series: b.series.clone().into(),
            series_label: series_label(b).into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
            tint: rgb(sw.tint),
            shape: rgb(sw.shape),
            ink: rgb(sw.ink),
            pattern: sw.pattern,
            ambient: glows[0],
            ambient2: glows[1],
            ambient3: glows[2],
            progress: b.progress(),
            duration: length(b.duration_ms).into(),
            left: if b.finished { "Finished".into() } else { format!("{} left", length(left_ms)).into() },
            status: seq_status.into(),
            on_disk,
            remote: b.is_audible(),
            downloading: dl.is_some(),
            download_progress: dl.map(|d| d.progress).unwrap_or(0.0),
            download_label: dl.map(|d| d.label.clone()).unwrap_or_default().into(),
            finished: b.finished,
        }
    }

    fn items(&mut self, books: &[Book]) -> ModelRc<BookItem> {
        let list: Vec<BookItem> = books.iter().map(|b| self.item(b)).collect();
        model(list)
    }

    fn refresh_library_lists(&mut self) {
        let mut recent: Vec<Book> =
            self.books.iter().filter(|b| !(self.settings.hide_finished_home && b.finished)).cloned().collect();
        recent.sort_by(|a, b| b.added_at.cmp(&a.added_at).then(b.id.cmp(&a.id)));
        recent.truncate(12);
        let recent_items = self.items(&recent);

        let current_id = self.now.as_ref().map(|n| n.book_id);
        let mut next: Vec<Book> =
            self.books.iter().filter(|b| Some(b.id) != current_id && !b.finished && b.on_disk()).cloned().collect();
        next.sort_by(|a, b| {
            (b.position_ms > 0)
                .cmp(&(a.position_ms > 0))
                .then(b.last_played.cmp(&a.last_played))
                .then(b.added_at.cmp(&a.added_at))
        });
        next.truncate(3);
        let next_items = self.items(&next);

        let series = self.series_groups(true);
        let downloaded = self.books.iter().filter(|b| b.on_disk()).count();
        let series_count =
            self.books.iter().filter(|b| !b.series.is_empty()).map(|b| b.series.as_str()).collect::<HashSet<_>>().len();
        let collections: Vec<NavCollection> = self
            .collections
            .iter()
            .map(|c| NavCollection {
                id: c.id as i32,
                name: c.name.clone().into(),
                colour: parse_hex(&c.colour).unwrap_or_default(),
                count: c.books.len() as i32,
            })
            .collect();

        let smart = if self.settings.auto_collections { self.smart_collections() } else { Vec::new() };

        let used: u64 = self.books.iter().filter(|b| b.on_disk()).map(|b| b.size_bytes.max(0) as u64).sum();
        let probe_dir = if self.settings.download_dir.exists() {
            self.settings.download_dir.clone()
        } else {
            directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()).unwrap_or_default()
        };
        let free = fs2::available_space(&probe_dir).unwrap_or(0);
        let total = used + free;

        // With nothing playing, the library glows take one colour each from the newest covers.
        let mut shelf: Vec<slint::Color> = recent
            .iter()
            .filter(|b| b.cover_path.is_some())
            .take(3)
            .map(|b| palette(&b.ambient, &art::swatch_for(&b.title))[0])
            .collect();
        if let Some(first) = recent.first() {
            let more = palette(&first.ambient, &art::swatch_for(&first.title));
            while shelf.len() < 3 {
                shelf.push(more[shelf.len()]);
            }
        }

        let st = self.state();
        if shelf.len() == 3 {
            st.set_shelf_glows(model(shelf));
        }
        st.set_library_empty(self.books.is_empty());
        st.set_recent(recent_items);
        st.set_up_next(next_items);
        st.set_series_progress(model(series));
        st.set_count_library(self.books.len() as i32);
        st.set_count_series(series_count as i32);
        st.set_count_downloaded(downloaded as i32);
        st.set_collections(model(collections));
        st.set_smart_collections(model(smart));
        st.set_storage_label(format!("{:.1} / {:.0} GB", gib(used), gib(total)).into());
        st.set_storage_used(if total > 0 { used as f32 / total as f32 } else { 0.0 });
    }

    /// The automatic collections: listening state first, then the most common genres.
    fn smart_collections(&self) -> Vec<SmartCollection> {
        let count = |key: &str| self.books.iter().filter(|b| smart_matches(key, b)).count();
        let mut out = Vec::new();
        for (key, colour, icon) in [
            ("listening", "#FFB46B", "headphones"),
            ("not-started", "#8FA8FF", "bookmark"),
            ("finished", "#6FD3B4", "check"),
        ] {
            let n = count(key);
            if n > 0 {
                out.push(SmartCollection {
                    key: key.into(),
                    name: smart_name(key).into(),
                    colour: parse_hex(colour).unwrap_or_default(),
                    count: n as i32,
                    icon: icon.into(),
                });
            }
        }
        let mut genres: HashMap<&str, usize> = HashMap::new();
        for b in &self.books {
            for g in b.genres.split(',').map(str::trim).filter(|g| !g.is_empty()) {
                *genres.entry(g).or_default() += 1;
            }
        }
        let mut genres: Vec<(&str, usize)> = genres.into_iter().filter(|(_, n)| *n >= 2).collect();
        genres.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        for (g, n) in genres.into_iter().take(8) {
            let (icon, colour) = genre_icon(g);
            out.push(SmartCollection {
                key: format!("genre:{g}").into(),
                name: g.into(),
                colour: parse_hex(colour).unwrap_or_default(),
                count: n as i32,
                icon: icon.into(),
            });
        }
        out
    }

    fn open_smart(&mut self, key: &str) {
        self.shelf = Shelf::Smart(key.to_string());
        self.set_page(Page::Collection);
    }

    fn series_groups(&mut self, in_progress_only: bool) -> Vec<GroupItem> {
        let mut by_series: HashMap<String, Vec<Book>> = HashMap::new();
        for b in &self.books {
            if !b.series.is_empty() {
                by_series.entry(b.series.clone()).or_default().push(b.clone());
            }
        }
        let mut groups: Vec<(i64, GroupItem)> = Vec::new();
        for (name, mut books) in by_series {
            books.sort_by(|a, b| scan::series_sort_key(&a.series_seq).total_cmp(&scan::series_sort_key(&b.series_seq)));
            let started = books.iter().any(|b| b.position_ms > 0 || b.finished);
            let all_done = books.iter().all(|b| b.finished);
            if in_progress_only && (!started || all_done) {
                continue;
            }
            let front_idx = books
                .iter()
                .position(|b| !b.finished && b.position_ms > 0)
                .or_else(|| books.iter().position(|b| !b.finished))
                .unwrap_or(0);
            let front = books[front_idx].clone();
            let back = books.iter().enumerate().find(|(i, _)| *i != front_idx).map(|(_, b)| b.clone());
            let last_played = books.iter().map(|b| b.last_played).max().unwrap_or(0);
            let seq = if front.series_seq.is_empty() { (front_idx + 1).to_string() } else { front.series_seq.clone() };
            let detail = format!("Book {seq} of {} · {}", books.len(), front.first_author());
            let segments: Vec<f32> = books.iter().map(|b| b.progress()).collect();
            let front_item = self.item(&front);
            let back = back.map(|b| self.item(&b)).unwrap_or_default();
            groups.push((
                last_played,
                GroupItem {
                    key: format!("series:{name}").into(),
                    name: name.into(),
                    detail: detail.into(),
                    count: books.len() as i32,
                    front: front_item,
                    back,
                    segments: model(segments),
                },
            ));
        }
        if in_progress_only {
            groups.sort_by_key(|g| std::cmp::Reverse(g.0));
        } else {
            groups.sort_by_key(|a| a.1.name.to_lowercase());
        }
        groups.into_iter().map(|(_, g)| g).collect()
    }

    fn people_groups(&mut self, narrators: bool) -> Vec<GroupItem> {
        let mut by: HashMap<String, Vec<Book>> = HashMap::new();
        for b in &self.books {
            let names = if narrators { &b.narrators } else { &b.authors };
            for n in names.split(", ").filter(|n| !n.is_empty()) {
                by.entry(n.to_string()).or_default().push(b.clone());
            }
        }
        let mut list: Vec<(String, Vec<Book>)> = by.into_iter().collect();
        list.sort_by_key(|a| a.0.to_lowercase());
        let prefix = if narrators { "narrator" } else { "author" };
        list.into_iter()
            .map(|(name, books)| {
                let front = self.item(&books[0]);
                let back = books.get(1).map(|b| self.item(b)).unwrap_or_default();
                let total: i64 = books.iter().map(|b| b.duration_ms).sum();
                let n = books.len();
                GroupItem {
                    key: format!("{prefix}:{name}").into(),
                    name: name.into(),
                    detail: format!("{n} {} · {}", if n == 1 { "book" } else { "books" }, length(total)).into(),
                    count: n as i32,
                    front,
                    back,
                    segments: model(Vec::new()),
                }
            })
            .collect()
    }

    fn shelf_books(&self) -> (String, Vec<Book>) {
        let mut books: Vec<Book> = match &self.shelf {
            Shelf::All if self.settings.hide_finished_library => {
                self.books.iter().filter(|b| !b.finished).cloned().collect()
            }
            Shelf::All => self.books.clone(),
            Shelf::Downloaded => self.books.iter().filter(|b| b.on_disk()).cloned().collect(),
            Shelf::Collection(id) => {
                let ids: Vec<i64> =
                    self.collections.iter().find(|c| c.id == *id).map(|c| c.books.clone()).unwrap_or_default();
                self.books.iter().filter(|b| ids.contains(&b.id)).cloned().collect()
            }
            Shelf::Series(s) => self.books.iter().filter(|b| &b.series == s).cloned().collect(),
            Shelf::Author(a) => self.books.iter().filter(|b| b.authors.split(", ").any(|x| x == a)).cloned().collect(),
            Shelf::Narrator(n) => {
                self.books.iter().filter(|b| b.narrators.split(", ").any(|x| x == n)).cloned().collect()
            }
            Shelf::Smart(key) => self.books.iter().filter(|b| smart_matches(key, b)).cloned().collect(),
            Shelf::Search(q) => {
                let q = q.to_lowercase();
                self.books
                    .iter()
                    .filter(|b| {
                        [&b.title, &b.authors, &b.narrators, &b.series, &b.subtitle]
                            .iter()
                            .any(|f| f.to_lowercase().contains(&q))
                    })
                    .cloned()
                    .collect()
            }
        };
        if matches!(self.shelf, Shelf::Series(_)) {
            books.sort_by(|a, b| scan::series_sort_key(&a.series_seq).total_cmp(&scan::series_sort_key(&b.series_seq)));
        } else {
            sort_books(&mut books, self.settings.library_sort);
        }
        let title = match &self.shelf {
            Shelf::All => "Library".to_string(),
            Shelf::Downloaded => "Downloaded".to_string(),
            Shelf::Collection(id) => {
                self.collections.iter().find(|c| c.id == *id).map(|c| c.name.clone()).unwrap_or_default()
            }
            Shelf::Series(s) | Shelf::Author(s) | Shelf::Narrator(s) => s.clone(),
            Shelf::Search(q) => format!("Results for “{q}”"),
            Shelf::Smart(key) => smart_name(key),
        };
        (title, books)
    }

    // ── Pages ────────────────────────────────────────────────────────

    fn set_page(&mut self, mut page: Page) {
        // With Audible hidden there's no store to go to.
        if !self.settings.audible_enabled && matches!(page, Page::Store | Page::Product) {
            page = Page::Home;
        }
        if page != self.page {
            if self.page != Page::Search || page == Page::Book {
                self.history.push(self.page);
            }
            if self.history.len() > 30 {
                self.history.remove(0);
            }
        }
        self.page = page;
        self.refresh_page();
    }

    fn navigate(&mut self, page: Page) {
        match page {
            Page::Library => self.shelf = Shelf::All,
            Page::Downloaded => self.shelf = Shelf::Downloaded,
            Page::Player if self.now.is_none() => {
                self.toast("Choose a book to start listening.");
                return;
            }
            _ => {}
        }
        if page != Page::Search && self.page == Page::Search {
            self.state().set_search_text("".into());
        }
        self.set_page(page);
    }

    fn go_back(&mut self) {
        if self.page == Page::Search {
            self.state().set_search_text("".into());
        }
        let prev = self.history.pop().unwrap_or(Page::Home);
        self.page = prev;
        self.refresh_page();
    }

    fn refresh_page(&mut self) {
        let page = self.page;
        match page {
            Page::Home => self.refresh_library_lists(),
            Page::Library | Page::Downloaded | Page::Collection | Page::Search => {
                let (title, books) = self.shelf_books();
                let total: i64 = books.iter().map(|b| b.duration_ms).sum();
                let subtitle = format!(
                    "{} {} · {} of listening",
                    books.len(),
                    if books.len() == 1 { "book" } else { "books" },
                    length(total)
                );
                let items = self.items(&books);
                let st = self.state();
                st.set_shelf_title(title.into());
                st.set_shelf_subtitle(subtitle.into());
                st.set_shelf(items);
                match &self.shelf {
                    Shelf::Collection(id) => {
                        st.set_active_collection(*id as i32);
                        st.set_active_smart("".into());
                    }
                    Shelf::Smart(key) => {
                        st.set_active_collection(-1);
                        st.set_active_smart(key.clone().into());
                    }
                    _ => st.set_active_smart("".into()),
                }
            }
            Page::Series | Page::Authors | Page::Narrators => {
                let groups = match page {
                    Page::Series => self.series_groups(false),
                    Page::Authors => self.people_groups(false),
                    _ => self.people_groups(true),
                };
                let (title, noun) = match page {
                    Page::Series => ("Series", "series"),
                    Page::Authors => ("Authors", if groups.len() == 1 { "author" } else { "authors" }),
                    _ => ("Narrators", if groups.len() == 1 { "narrator" } else { "narrators" }),
                };
                let st = self.state();
                st.set_shelf_title(title.into());
                st.set_shelf_subtitle(format!("{} {noun}", groups.len()).into());
                st.set_groups(model(groups));
            }
            Page::Book => self.refresh_detail(),
            Page::Settings => {
                self.state().set_breadcrumb("Library  ›  Settings".into());
                self.refresh_settings();
            }
            Page::Player => self.refresh_now_playing(),
            Page::Store => self.refresh_store(),
            Page::Product => self.refresh_product(),
        }
        if page != Page::Product {
            self.stop_sample();
        }
        self.state().set_page(page);
    }

    fn open_book(&mut self, id: i64) {
        self.detail = Some(id);
        self.set_page(Page::Book);
    }

    fn open_group(&mut self, key: &str) {
        let (kind, name) = key.split_once(':').unwrap_or(("", key));
        self.shelf = match kind {
            "series" => Shelf::Series(name.to_string()),
            "author" => Shelf::Author(name.to_string()),
            _ => Shelf::Narrator(name.to_string()),
        };
        self.set_page(Page::Library);
    }

    fn search(&mut self, q: &str) {
        let q = q.trim();
        if q.is_empty() {
            if self.page == Page::Search {
                self.go_back();
            }
            return;
        }
        self.shelf = Shelf::Search(q.to_string());
        self.set_page(Page::Search);
    }

    fn refresh_detail(&mut self) {
        let Some(id) = self.detail else { return };
        let Some(b) = self.book(id).cloned() else { return };
        let item = self.item(&b);
        let chapters = self.db.chapters(id).unwrap_or_default();
        let speed = if b.speed > 0.0 { b.speed } else { 1.0 };
        let left_ms = ((b.duration_ms - b.position_ms).max(0) as f32 / speed) as i64;

        let pos = if b.finished { b.duration_ms } else { b.position_ms };
        let current_ch = chapter_at(&chapters, pos);
        let segments: Vec<ChapterItem> = chapters
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let (state, progress) = if b.finished || c.end_ms() <= pos {
                    (0, 1.0)
                } else if i == current_ch && pos > c.start_ms {
                    (1, ((pos - c.start_ms) as f32 / c.length_ms.max(1) as f32).clamp(0.0, 1.0))
                } else {
                    (2, 0.0)
                };
                ChapterItem {
                    index: i as i32,
                    num: (i + 1).to_string().into(),
                    title: c.title.clone().into(),
                    duration: clock(c.length_ms).into(),
                    state,
                    progress,
                }
            })
            .collect();

        let mut tags: Vec<SharedString> =
            b.genres.split(", ").filter(|g| !g.is_empty()).take(3).map(|g| g.into()).collect();
        if !b.release_date.is_empty() {
            tags.push(b.release_date.get(..4).unwrap_or(&b.release_date).into());
        }
        let file_label = if b.on_disk() {
            let fmt = if b.format.is_empty() { "Audio".to_string() } else { b.format.clone() };
            format!("Offline · {fmt} · {}", util::bytes(b.size_bytes.max(0) as u64))
        } else if b.is_audible() {
            "In your Audible library".to_string()
        } else {
            "File missing".to_string()
        };
        let resume = if b.finished {
            "Listen again".to_string()
        } else if b.position_ms > 0 {
            match chapters.len() {
                0 | 1 => "Resume".to_string(),
                _ => format!("Resume · Ch. {}", current_ch + 1),
            }
        } else {
            "Start listening".to_string()
        };

        // The rest of the series
        let mut series_books: Vec<Book> = if b.series.is_empty() {
            Vec::new()
        } else {
            self.books.iter().filter(|x| x.series == b.series).cloned().collect()
        };
        series_books
            .sort_by(|a, c| scan::series_sort_key(&a.series_seq).total_cmp(&scan::series_sort_key(&c.series_seq)));
        let finished_in_series = series_books.iter().filter(|x| x.finished).count();
        let series_note = format!("{finished_in_series} of {} finished", series_books.len());
        let series_items = self.items(&series_books);

        // More from the narrator
        let narrator = b.first_narrator().to_string();
        let narrator_books: Vec<Book> = if narrator.is_empty() {
            Vec::new()
        } else {
            self.books
                .iter()
                .filter(|x| x.id != b.id && x.narrators.split(", ").any(|n| n == narrator))
                .take(4)
                .cloned()
                .collect()
        };
        let narrator_items = self.items(&narrator_books);

        let in_cols: Vec<NavCollection> = self
            .collections
            .iter()
            .map(|c| NavCollection {
                id: c.id as i32,
                name: c.name.clone().into(),
                colour: parse_hex(&c.colour).unwrap_or_default(),
                count: c.books.contains(&id) as i32,
            })
            .collect();

        let percent = (b.progress() * 100.0).round() as i32;
        let crumb = if b.series.is_empty() {
            format!("Library  ›  {}", b.title)
        } else {
            format!("Library  ›  {}  ›  {}", b.series, b.title)
        };

        let st = self.state();
        st.set_detail(item);
        st.set_breadcrumb(crumb.into());
        st.set_detail_eyebrow(series_label(&b).replace(", Book", " · Book").to_uppercase().into());
        st.set_detail_description(b.description.clone().into());
        st.set_detail_description_long(b.description.chars().count() > 220 || b.description.lines().count() > 3);
        st.set_detail_tags_few(model(tags.iter().take(2).cloned().collect()));
        st.set_detail_tags(model(tags));
        st.set_detail_file(file_label.into());
        st.set_detail_length(length(b.duration_ms).into());
        st.set_detail_chapters(if chapters.is_empty() { "—".into() } else { chapters.len().to_string().into() });
        st.set_detail_left(if b.finished { "Finished".into() } else { length(left_ms).into() });
        st.set_detail_speed(speed_label(speed).into());
        st.set_detail_percent(format!("{percent}%").into());
        st.set_detail_segments(model(segments));
        st.set_detail_resume(resume.into());
        st.set_detail_can_restart(!b.finished && b.position_ms > 0);
        st.set_detail_has_chapters(chapters.len() > 1);
        st.set_detail_series(b.series.clone().into());
        st.set_detail_series_note(series_note.into());
        st.set_detail_series_books(series_items);
        st.set_detail_narrator(if narrator_books.is_empty() { "".into() } else { narrator.into() });
        st.set_detail_narrator_books(narrator_items);
        st.set_detail_collections(model(in_cols));
    }

    fn refresh_settings(&mut self) {
        let account = self.audible.as_ref().map(|c| {
            let l = c.locale();
            let who = if c.customer_name.is_empty() { "your account".to_string() } else { c.customer_name.clone() };
            format!(
                "Signed in as {who} on audible.{}. This computer shows up as a device in your Amazon account.",
                l.domain
            )
        });
        let (name, store) = self
            .audible
            .as_ref()
            .map(|c| {
                let name =
                    if c.customer_name.is_empty() { "Audible account".to_string() } else { c.customer_name.clone() };
                (name, format!("audible.{}", c.locale().domain))
            })
            .unwrap_or_default();
        let folders: Vec<SharedString> = self.settings.folders.iter().map(|f| f.display().to_string().into()).collect();
        let st = self.state();
        st.set_audible_connected(self.audible.is_some());
        st.set_audible_account(account.unwrap_or_default().into());
        st.set_audible_name(name.clone().into());
        let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
        st.set_audible_initial(initial.into());
        st.set_audible_store(store.into());
        st.set_login_url(self.pending_login.as_ref().map(|p| p.url.clone()).unwrap_or_default().into());
        st.set_login_in_window(self.login_via_window);
        st.set_audible_busy(self.syncing);
        st.set_folders(model(folders));
        st.set_download_dir(self.settings.download_dir.display().to_string().into());
        st.set_keep_original(self.settings.keep_original);
        st.set_close_to_tray(self.settings.close_to_tray);
        self.refresh_opts();
    }

    // ── Now playing ──────────────────────────────────────────────────

    fn load_book(&mut self, id: i64, autoplay: bool) {
        self.save_progress();
        if self.now.as_ref().is_some_and(|n| n.book_id != id) {
            self.push_position(true);
        }
        let Some(book) = self.book(id).cloned() else { return };
        if !book.on_disk() {
            if book.is_audible() {
                self.start_download(id);
            } else {
                self.toast("That book's file can't be found. Was the folder moved?");
            }
            return;
        }
        let path = book.path.clone().unwrap_or_default();
        let mut chapters = self.db.chapters(id).unwrap_or_default();
        if chapters.is_empty() {
            chapters.push(Chapter { title: book.title.clone(), start_ms: 0, length_ms: book.duration_ms, file: None });
        }
        let source = if book.is_dir {
            Source::Files(chapters.iter().filter_map(|c| c.file.clone()).collect())
        } else {
            Source::File(path)
        };
        let mut pos = book.position_ms;
        if book.finished || pos >= book.duration_ms - 5_000 {
            pos = 0;
        }
        // Coming back after a while: go back a little, as when resuming from pause.
        let away = util::now_unix() - book.last_played;
        if pos > 0 && book.last_played > 0 && away >= 60 {
            pos = (pos - self.settings.rewind_on_resume_secs as i64 * 1000).max(0);
        }
        let never_played = book.position_ms == 0 && book.last_played == 0 && !book.finished;
        let speed = if never_played || !self.settings.speed_per_book {
            self.settings.default_speed
        } else if book.speed > 0.0 {
            book.speed
        } else {
            1.0
        };
        self.prev_played = book.last_played;
        self.loaded_at = Instant::now();
        self.paused_at = None;
        self.player.load(source, pos, speed);
        if autoplay {
            self.player.play();
        }
        let chapter = chapter_at(&chapters, pos);
        self.now = Some(Now {
            book_id: id,
            chapters,
            chapter,
            waves: HashMap::new(),
            wave_pending: HashSet::new(),
            bookmarks: self.db.bookmarks(id).unwrap_or_default(),
        });
        if book.finished {
            if let Some(b) = self.book_mut(id) {
                b.finished = false;
                b.position_ms = 0;
            }
        }
        self.settings.last_book = Some(id);
        self.save_settings();
        // Only listening saves the position (see `heard`): loading a book changes nothing yet.
        self.heard = autoplay;
        self.update_media_metadata();
        self.refresh_now_playing();
        self.refresh_library_lists();
        self.request_wave();
        self.pull_position_for_current();
    }

    fn play_book(&mut self, id: i64) {
        if self.now.as_ref().map(|n| n.book_id) == Some(id) {
            if !self.player.is_playing() {
                self.toggle_play();
            }
        } else {
            self.load_book(id, true);
        }
        if self.now.as_ref().map(|n| n.book_id) == Some(id) {
            self.set_page(Page::Player);
        }
    }

    /// Plays a book from its very start, or from the start of the chapter you're in.
    fn start_over(&mut self, id: i64, whole: bool) {
        let current = self.now.as_ref().map(|n| n.book_id) == Some(id);
        // Where you actually were, before any rewind-on-resume moves it back.
        let was_at =
            if current { self.player.position_ms() } else { self.book(id).map(|b| b.position_ms).unwrap_or(0) };
        if !current {
            self.load_book(id, false);
        }
        let Some(now) = self.now.as_ref().filter(|n| n.book_id == id) else { return };
        let target = if whole {
            0
        } else {
            now.chapters.get(chapter_at(&now.chapters, was_at)).map(|c| c.start_ms).unwrap_or(0)
        };
        self.seek_to(target);
        if !self.player.is_playing() {
            self.toggle_play();
        }
        self.set_page(Page::Player);
    }

    fn current_book(&self) -> Option<&Book> {
        self.now.as_ref().and_then(|n| self.book(n.book_id))
    }

    fn refresh_now_playing(&mut self) {
        let Some(now) = &self.now else {
            for st in [self.state(), self.compact.global::<AppState>()] {
                st.set_has_current(false);
            }
            return;
        };
        let book_id = now.book_id;
        let Some(book) = self.book(book_id).cloned() else { return };
        let item = self.item(&book);
        let now = self.now.as_ref().unwrap();
        let cur = now.chapter;
        let chapters: Vec<ChapterItem> = now
            .chapters
            .iter()
            .enumerate()
            .map(|(i, c)| ChapterItem {
                index: i as i32,
                num: (i + 1).to_string().into(),
                title: c.title.clone().into(),
                duration: clock(c.length_ms).into(),
                state: if i < cur {
                    0
                } else if i == cur {
                    1
                } else {
                    2
                },
                progress: 0.0,
            })
            .collect();
        let bookmarks: Vec<BookmarkItem> = now
            .bookmarks
            .iter()
            .map(|bm| BookmarkItem {
                id: bm.id as i32,
                chapter: chapter_name(&now.chapters, chapter_at(&now.chapters, bm.position_ms)).into(),
                time: clock(bm.position_ms).into(),
                note: bm.note.clone().into(),
            })
            .collect();
        let latest = now.bookmarks.iter().max_by_key(|b| (b.created_at, b.id)).map(|bm| {
            let ci = chapter_at(&now.chapters, bm.position_ms);
            let in_ch = bm.position_ms - now.chapters.get(ci).map(|c| c.start_ms).unwrap_or(0);
            BookmarkItem {
                id: bm.id as i32,
                chapter: chapter_name(&now.chapters, ci).into(),
                time: if now.chapters.len() > 1 {
                    format!("Ch. {} · {}", ci + 1, clock(in_ch))
                } else {
                    clock(bm.position_ms)
                }
                .into(),
                note: bm.note.clone().into(),
            }
        });
        let count = now.chapters.len();
        let (label, short) = chapter_labels(&now.chapters, cur);
        let wave = now.waves.get(&cur).cloned().unwrap_or_else(|| wave::flat(WAVE_BARS));

        let added = chrono::DateTime::from_timestamp(book.added_at, 0)
            .map(|d| d.format("%-d %B %Y").to_string())
            .unwrap_or_default();
        let mut details: Vec<(&str, String)> = vec![
            ("Author", book.authors.clone()),
            ("Narrator", book.narrators.clone()),
            ("Series", series_label(&book)),
            ("Length", length(book.duration_ms)),
            (
                "Format",
                if book.size_bytes > 0 {
                    format!("{} · {}", book.format, util::bytes(book.size_bytes as u64))
                } else {
                    book.format.clone()
                },
            ),
            ("Publisher", book.publisher.clone()),
            ("Released", book.release_date.clone()),
            ("Added", added),
            ("File", book.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()),
        ];
        details.retain(|(_, v)| !v.is_empty());

        let speed = self.player.speed();
        let speeds: Vec<Choice> = SPEEDS
            .iter()
            .map(|s| Choice { label: speed_label(*s).into(), selected: (s - speed).abs() < 0.01 })
            .collect();

        let st = self.state();
        st.set_details_keys(model(details.iter().map(|(k, _)| SharedString::from(*k)).collect()));
        st.set_details_values(model(details.iter().map(|(_, v)| SharedString::from(v.as_str())).collect()));
        st.set_chapters(model(chapters));
        st.set_chapter_index(cur as i32);
        st.set_chapter_count(format!("{count} {}", if count == 1 { "chapter" } else { "chapters" }).into());
        st.set_bookmarks(model(bookmarks));
        for st in [self.state(), self.compact.global::<AppState>()] {
            st.set_has_current(true);
            st.set_current(item.clone());
            st.set_ambient(item.ambient);
            st.set_chapter_label(label.clone().into());
            st.set_chapter_short(short.clone().into());
            st.set_wave(model(wave.clone()));
            st.set_speeds(model(speeds.clone()));
            st.set_speed_label(speed_label(speed).into());
            st.set_has_bookmark(latest.is_some());
            if let Some(l) = &latest {
                st.set_latest_bookmark(l.clone());
            }
        }
        self.refresh_sleep_ui();
        self.refresh_outputs();
        self.tick_position();
    }

    fn refresh_sleep_ui(&self) {
        let sleeps: Vec<Choice> = SLEEPS
            .iter()
            .enumerate()
            .map(|(i, s)| Choice { label: (*s).into(), selected: i == self.sleep_index })
            .collect();
        let label = match &self.sleep {
            Sleep::Off => "Off".to_string(),
            Sleep::At(t) => {
                let mins = t.saturating_duration_since(Instant::now()).as_secs().div_ceil(60);
                format!("{mins} min")
            }
            Sleep::EndOfChapter => "End of ch.".to_string(),
        };
        for st in [self.state(), self.compact.global::<AppState>()] {
            st.set_sleeps(model(sleeps.clone()));
            st.set_sleep_label(label.clone().into());
            st.set_sleep_active(!matches!(self.sleep, Sleep::Off));
        }
    }

    fn refresh_outputs(&self) {
        let current = self.player.device_name().to_string();
        let mut outs = vec![Choice { label: "System default".into(), selected: current.is_empty() }];
        let names = Player::devices();
        for n in &names {
            outs.push(Choice { label: n.as_str().into(), selected: *n == current });
        }
        let label = if current.is_empty() { "System default".to_string() } else { current };
        let st = self.state();
        st.set_outputs(model(outs));
        st.set_output_label(label.into());
    }

    /// Update the time displays. Called several times a second.
    fn tick_position(&mut self) {
        let Some(now) = &mut self.now else { return };
        let pos = self.player.position_ms();
        let new_chapter = chapter_at(&now.chapters, pos);
        let changed = new_chapter != now.chapter;
        now.chapter = new_chapter;
        let ch = now.chapters.get(new_chapter).cloned().unwrap_or_default();
        let book_id = now.book_id;
        let speed = self.player.speed();
        let playing = self.player.is_playing();
        let (dur, _title) = self.book(book_id).map(|b| (b.duration_ms, b.title.clone())).unwrap_or_default();
        if let Some(b) = self.book_mut(book_id) {
            b.position_ms = pos;
        }
        let in_ch = (pos - ch.start_ms).clamp(0, ch.length_ms.max(0));
        let ch_progress = if ch.length_ms > 0 { in_ch as f32 / ch.length_ms as f32 } else { 0.0 };
        let left = ((dur - pos).max(0) as f32 / speed) as i64;
        for st in [self.state(), self.compact.global::<AppState>()] {
            st.set_playing(playing);
            st.set_elapsed(clock(in_ch).into());
            st.set_remaining(format!("−{}", clock(ch.length_ms - in_ch)).into());
            st.set_chapter_progress(ch_progress);
            st.set_book_progress(if dur > 0 { (pos as f32 / dur as f32).clamp(0.0, 1.0) } else { 0.0 });
            st.set_book_left(format!("{} left in book", length(left)).into());
            st.set_book_remaining(format!("−{}", clock(left)).into());
        }
        if changed {
            self.refresh_now_playing();
            self.update_media_metadata();
            self.request_wave();
        }
    }

    pub fn tick(&mut self) {
        self.update_tray();
        self.tick_pull();
        self.tick_updates();
        self.tick_sync();
        if let Some(t) = self.toast_until {
            if Instant::now() >= t {
                self.toast_until = None;
                self.state().set_toast("".into());
            }
        }
        if let Some(err) = self.player.take_error() {
            self.state().set_player_error(err.into());
        }
        self.tick_sample();
        if self.now.is_none() {
            return;
        }
        self.tick_position();
        let pos = self.player.position_ms();

        // Sleep timer
        match self.sleep {
            Sleep::At(t) => {
                let left = t.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    self.player.pause();
                    self.player.set_volume(self.settings.volume);
                    // You were probably drifting off: go back to the last part you heard.
                    let back = self.settings.sleep_rewind_secs as i64 * 1000;
                    if back > 0 {
                        self.player.seek((pos - back).max(0));
                    }
                    self.set_sleep(0);
                    self.save_progress();
                    self.toast("Sleep timer: paused.");
                } else if left < Duration::from_secs(10) && self.settings.sleep_fade {
                    self.player.set_volume(self.settings.volume * left.as_secs_f32() / 10.0);
                }
                if self.player.is_playing() {
                    self.refresh_sleep_ui();
                }
            }
            Sleep::EndOfChapter => {
                if let Some(now) = &self.now {
                    if let Some(ch) = now.chapters.get(now.chapter) {
                        let is_last = now.chapter + 1 >= now.chapters.len();
                        if self.player.is_playing() && !is_last && pos >= ch.end_ms() - 300 {
                            let end = ch.end_ms();
                            self.player.pause();
                            self.player.seek(end);
                            self.set_sleep(0);
                            self.save_progress();
                            self.toast("Sleep timer: paused at the end of the chapter.");
                        }
                    }
                }
            }
            Sleep::Off => {}
        }

        // End of the book
        if self.player.is_playing() && self.player.ended() {
            self.player.pause();
            if let Some(id) = self.now.as_ref().map(|n| n.book_id) {
                let title = self.book(id).map(|b| b.title.clone()).unwrap_or_default();
                if let Some(b) = self.book_mut(id) {
                    b.finished = true;
                    b.position_ms = 0;
                }
                let speed = self.player.speed();
                let _ = self.db.save_progress(id, 0, speed, true);
                self.player.seek(0);
                self.set_sleep(0);
                self.refresh_library_lists();
                match self.next_in_series(id).filter(|_| self.settings.continue_series) {
                    Some(next) => {
                        let next_title = self.book(next).map(|b| b.title.clone()).unwrap_or_default();
                        self.toast(&format!("Finished “{title}”. Starting “{next_title}”."));
                        self.load_book(next, true);
                    }
                    None => self.toast(&format!("Finished “{title}”.")),
                }
                self.after_finishing(id);
            }
        }

        if self.player.is_playing() && self.last_saved.elapsed() > Duration::from_secs(5) {
            self.save_progress();
        }
        if self.last_media_update.elapsed() > Duration::from_secs(2) {
            self.last_media_update = Instant::now();
            let playing = self.player.is_playing();
            if let Some(m) = &mut self.media {
                m.set_state(playing, pos);
            }
        }
    }

    /// The next unfinished book in the same series, if it can be played now.
    fn next_in_series(&self, id: i64) -> Option<i64> {
        let b = self.book(id)?;
        if b.series.is_empty() {
            return None;
        }
        let seq = |s: &str| s.trim().parse::<f32>().unwrap_or(f32::MAX);
        let here = seq(&b.series_seq);
        self.books
            .iter()
            .filter(|o| o.id != id && o.series == b.series && !o.finished && o.on_disk() && seq(&o.series_seq) > here)
            .min_by(|x, y| seq(&x.series_seq).total_cmp(&seq(&y.series_seq)))
            .map(|o| o.id)
    }

    fn save_progress(&mut self) {
        self.last_saved = Instant::now();
        if !self.heard {
            return;
        }
        let Some(id) = self.now.as_ref().map(|n| n.book_id) else { return };
        let pos = self.player.position_ms();
        let speed = self.player.speed();
        let finished = self.book(id).map(|b| b.finished).unwrap_or(false);
        if let Err(e) = self.db.save_progress(id, pos, speed, finished) {
            log::warn!("saving progress: {e:#}");
        }
        if let Some(b) = self.book_mut(id) {
            b.position_ms = pos;
            b.speed = speed;
            b.last_played = util::now_unix();
        }
        self.push_position(false);
    }

    fn toggle_play(&mut self) {
        if self.now.is_none() {
            if let Some(id) = self.settings.last_book.filter(|id| self.book(*id).map(|b| b.on_disk()).unwrap_or(false))
            {
                self.load_book(id, true);
            } else {
                self.toast("Choose a book to start listening.");
            }
            return;
        }
        if self.player.is_playing() {
            self.player.pause();
            self.paused_at = Some(Instant::now());
            self.save_progress();
            self.push_position(true);
            self.finish_if_near_end();
        } else {
            self.state().set_player_error("".into());
            self.player.set_volume(self.settings.volume);
            let rewind = self.settings.rewind_on_resume_secs as i64 * 1000;
            if rewind > 0 && self.paused_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(60)) {
                let pos = self.player.position_ms();
                self.player.seek((pos - rewind).max(0));
            }
            self.paused_at = None;
            // Another device may have moved on since this copy last looked.
            if self.last_pull.map_or(true, |t| t.elapsed() > Duration::from_secs(30)) {
                self.pull_position_for_current();
            }
            self.heard = true;
            self.player.play();
        }
        self.last_media_update = Instant::now() - Duration::from_secs(5);
        self.tick_position();
        self.refresh_library_lists();
    }

    fn seek_to(&mut self, ms: i64) {
        self.heard = true;
        self.moved_at = Instant::now();
        let dur = self.current_book().map(|b| b.duration_ms).unwrap_or(0);
        let ms = ms.clamp(0, (dur - 500).max(0));
        self.player.seek(ms);
        self.tick_position();
        self.save_progress();
    }

    /// A skip button or arrow key: `dir` < 0 goes back, otherwise forward, by the amounts in Settings.
    fn skip(&mut self, dir: i32) {
        let secs = self.skip_secs(dir);
        let pos = self.player.position_ms();
        self.seek_to(pos + secs as i64 * 1000);
    }

    fn seek_chapter(&mut self, frac: f32) {
        let Some(now) = &self.now else { return };
        let Some(ch) = now.chapters.get(now.chapter) else { return };
        let ms = ch.start_ms + (ch.length_ms as f32 * frac.clamp(0.0, 1.0)) as i64;
        self.seek_to(ms);
    }

    fn pick_chapter(&mut self, idx: usize) {
        let Some(start) = self.now.as_ref().and_then(|n| n.chapters.get(idx)).map(|c| c.start_ms) else { return };
        self.seek_to(start);
        if !self.player.is_playing() {
            self.player.play();
        }
    }

    fn prev_chapter(&mut self) {
        let Some(now) = &self.now else { return };
        let pos = self.player.position_ms();
        let cur = now.chapter;
        let start = now.chapters.get(cur).map(|c| c.start_ms).unwrap_or(0);
        // Like a CD player: a few seconds in, go back to the start of this chapter.
        let target = if pos - start > 3_000 || cur == 0 { start } else { now.chapters[cur - 1].start_ms };
        self.seek_to(target);
    }

    fn next_chapter(&mut self) {
        let Some(now) = &self.now else { return };
        if let Some(c) = now.chapters.get(now.chapter + 1) {
            let s = c.start_ms;
            self.seek_to(s);
        }
    }

    fn set_speed(&mut self, speed: f32) {
        self.player.set_speed(speed);
        self.save_progress();
        self.refresh_now_playing();
        if self.page == Page::Book {
            self.refresh_detail();
        }
    }

    fn cycle_speed(&mut self) {
        let s = self.player.speed();
        let next = SPEEDS.iter().copied().find(|x| *x > s + 0.01).unwrap_or(SPEEDS[0]);
        self.set_speed(next);
    }

    fn nudge_speed(&mut self, dir: i32) {
        let s = self.player.speed() + 0.05 * dir as f32;
        self.set_speed((s * 20.0).round() / 20.0);
        self.toast(&format!("Speed {}", speed_label(self.player.speed())));
    }

    fn set_sleep(&mut self, idx: usize) {
        self.sleep_index = idx;
        self.sleep = match idx {
            1 => Sleep::At(Instant::now() + Duration::from_secs(15 * 60)),
            2 => Sleep::At(Instant::now() + Duration::from_secs(30 * 60)),
            3 => Sleep::EndOfChapter,
            _ => Sleep::Off,
        };
        self.player.set_volume(self.settings.volume);
        self.refresh_sleep_ui();
    }

    fn pick_output(&mut self, idx: usize) {
        let name = if idx == 0 { String::new() } else { Player::devices().get(idx - 1).cloned().unwrap_or_default() };
        self.player.set_device(&name);
        self.settings.output_device = name;
        self.save_settings();
        self.refresh_outputs();
    }

    fn request_wave(&mut self) {
        let Some(now) = &mut self.now else { return };
        let idx = now.chapter;
        if now.waves.contains_key(&idx) || now.wave_pending.contains(&idx) {
            return;
        }
        let Some(ch) = now.chapters.get(idx).cloned() else { return };
        let Some((source, list)) = self.player.source() else { return };
        now.wave_pending.insert(idx);
        let book_id = now.book_id;
        thread::spawn(move || {
            let w = wave::chapter_wave(&source, list.as_deref(), ch.start_ms, ch.length_ms, WAVE_BARS);
            post(move |a| {
                if let Some(now) = &mut a.now {
                    if now.book_id != book_id {
                        return;
                    }
                    now.wave_pending.remove(&idx);
                    if let Some(w) = w {
                        now.waves.insert(idx, w.clone());
                        if now.chapter == idx {
                            for st in [a.state(), a.compact.global::<AppState>()] {
                                st.set_wave(model(w.clone()));
                            }
                        }
                    }
                }
            });
        });
    }

    // ── Bookmarks ────────────────────────────────────────────────────

    fn add_bookmark(&mut self) {
        let Some(id) = self.now.as_ref().map(|n| n.book_id) else {
            self.toast("Start a book to add bookmarks.");
            return;
        };
        let pos = self.player.position_ms();
        if self.db.add_bookmark(id, pos).is_ok() {
            self.reload_bookmarks();
            self.toast(&format!("Bookmark added at {}.", clock(pos)));
        }
    }

    fn reload_bookmarks(&mut self) {
        if let Some(now) = &mut self.now {
            now.bookmarks = self.db.bookmarks(now.book_id).unwrap_or_default();
        }
        self.refresh_now_playing();
    }

    fn play_bookmark(&mut self, id: i64) {
        let Ok(Some(bm)) = self.db.bookmark(id) else { return };
        if self.now.as_ref().map(|n| n.book_id) != Some(bm.book_id) {
            self.load_book(bm.book_id, false);
        }
        self.seek_to(bm.position_ms);
        self.player.play();
        self.tick_position();
    }

    // ── Collections ─────────────────────────────────────────────────

    fn new_collection(&mut self, name: &str) {
        let colour = art::COLLECTION_COLOURS[self.collections.len() % art::COLLECTION_COLOURS.len()];
        if let Ok(id) = self.db.add_collection(name.trim(), colour) {
            self.collections = self.db.collections().unwrap_or_default();
            self.refresh_library_lists();
            if self.detail.is_some() && self.page == Page::Book {
                self.refresh_detail();
            }
            let _ = id;
        }
    }

    fn open_collection(&mut self, id: i64) {
        self.shelf = Shelf::Collection(id);
        self.set_page(Page::Collection);
    }

    fn delete_collection(&mut self, id: i64) {
        let _ = self.db.delete_collection(id);
        self.collections = self.db.collections().unwrap_or_default();
        self.refresh_library_lists();
        self.history.clear();
        self.page = Page::Home;
        self.refresh_page();
    }

    fn toggle_collection(&mut self, book: i64, collection: i64) {
        if let Ok(added) = self.db.toggle_in_collection(collection, book) {
            self.collections = self.db.collections().unwrap_or_default();
            let name = self.collections.iter().find(|c| c.id == collection).map(|c| c.name.clone()).unwrap_or_default();
            self.toast(&if added { format!("Added to {name}.") } else { format!("Removed from {name}.") });
            self.refresh_library_lists();
            self.refresh_detail();
        }
    }

    fn mark_finished(&mut self, id: i64, finished: bool) {
        let Some(b) = self.book_mut(id) else { return };
        b.finished = finished;
        if !finished {
            b.position_ms = 0;
        }
        let (pos, speed) = (b.position_ms, b.speed);
        let _ = self.db.save_progress(id, pos, speed, finished);
        if !finished && self.now.as_ref().map(|n| n.book_id) == Some(id) {
            self.player.seek(0);
        }
        self.refresh_detail();
        self.refresh_library_lists();
        if finished {
            self.after_finishing(id);
        }
    }

    /// Paused this close to the end: count the book as finished.
    fn finish_if_near_end(&mut self) {
        let margin = self.settings.finish_margin_secs as i64 * 1000;
        let Some(id) = self.now.as_ref().map(|n| n.book_id) else { return };
        let Some(b) = self.book(id) else { return };
        if margin <= 0 || b.finished || b.duration_ms <= 0 {
            return;
        }
        if b.duration_ms - self.player.position_ms() <= margin {
            let title = b.title.clone();
            self.mark_finished(id, true);
            self.toast(&format!("Marked “{title}” as finished."));
        }
    }

    /// Once a book is finished, free its space if asked to. Only downloaded Audible books:
    /// your own files are never deleted.
    fn after_finishing(&mut self, id: i64) {
        if !self.settings.remove_finished_downloads {
            return;
        }
        if self.book(id).is_some_and(|b| b.is_audible() && b.on_disk()) {
            self.remove_download(id);
        }
    }

    // ── Folders ──────────────────────────────────────────────────────

    fn scan_roots(&self) -> Vec<PathBuf> {
        let mut roots = self.settings.folders.clone();
        if !roots.contains(&self.settings.download_dir) {
            roots.push(self.settings.download_dir.clone());
        }
        roots
    }

    fn start_scan(&mut self) {
        if self.scanning || !self.ffmpeg_ok {
            return;
        }
        self.scanning = true;
        let roots = self.scan_roots();
        let db_path = self.paths.database();
        let covers = self.paths.covers_dir();
        thread::spawn(move || {
            let report = Db::open(&db_path).map(|mut db| scan::scan(&mut db, &roots, &covers));
            post(move |a| a.scan_finished(report));
        });
    }

    fn scan_finished(&mut self, report: Result<scan::ScanReport>) {
        self.scanning = false;
        match report {
            Ok(r) => {
                for e in &r.errors {
                    log::warn!("scan: {e}");
                }
                if r.added > 0 || r.removed > 0 {
                    self.reload_books();
                    self.refresh_page();
                }
                if r.added > 0 {
                    self.toast(&format!(
                        "Added {} {} to your library.",
                        r.added,
                        if r.added == 1 { "book" } else { "books" }
                    ));
                }
            }
            Err(e) => log::error!("scan failed: {e:#}"),
        }
    }

    fn add_folder(&mut self) {
        thread::spawn(|| {
            let picked = rfd::FileDialog::new().set_title("Choose a folder with audiobooks").pick_folder();
            if let Some(p) = picked {
                post(move |a| {
                    if !a.settings.folders.contains(&p) {
                        a.settings.folders.push(p);
                        a.save_settings();
                        a.refresh_settings();
                        a.start_scan();
                        a.toast("Looking for audiobooks…");
                    }
                });
            }
        });
    }

    fn remove_folder(&mut self, idx: usize) {
        if idx >= self.settings.folders.len() {
            return;
        }
        let root = self.settings.folders.remove(idx);
        self.save_settings();
        let gone: Vec<i64> = self
            .books
            .iter()
            .filter(|b| !b.is_audible() && b.path.as_ref().map(|p| p.starts_with(&root)).unwrap_or(false))
            .filter(|b| !b.path.as_ref().map(|p| p.starts_with(&self.settings.download_dir)).unwrap_or(false))
            .map(|b| b.id)
            .collect();
        if gone.iter().any(|id| self.now.as_ref().map(|n| n.book_id) == Some(*id)) {
            self.player.unload();
            self.now = None;
            self.refresh_now_playing();
        }
        for id in &gone {
            let _ = self.db.delete_book(*id);
        }
        self.reload_books();
        self.refresh_settings();
    }

    fn choose_download_dir(&mut self) {
        thread::spawn(|| {
            if let Some(p) = rfd::FileDialog::new().set_title("Where should downloads go?").pick_folder() {
                post(move |a| {
                    a.settings.download_dir = p;
                    a.save_settings();
                    a.refresh_settings();
                });
            }
        });
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&self.paths.settings_file()) {
            log::warn!("saving settings: {e:#}");
        }
    }

    // ── Audible ──────────────────────────────────────────────────────

    fn audible_start_login(&mut self, idx: usize) {
        let code = locale::LOCALES.get(idx).map(|l| l.code).unwrap_or("us");
        self.settings.marketplace = code.to_string();
        self.save_settings();
        let pending = auth::start_login(code);
        self.close_login_window();
        self.state().set_audible_status("".into());
        // Sign in inside our own window when the helper works (Linux and macOS); else in a
        // browser window we can watch (always Edge on Windows); and only as a last resort in the
        // default browser, with the address pasted back.
        self.login_browser_tried = false;
        if !self.open_login_window(&pending.url) && !self.open_browser_login(&pending.url) {
            open_in_browser(&pending.url);
        }
        self.pending_login = Some(pending);
        self.refresh_settings();
    }

    /// Start the sign-in window. Returns false when it isn't available.
    fn open_login_window(&mut self, url: &str) -> bool {
        // Windows signs in through Edge instead, which every copy of Windows 10 and 11 has
        // (see browser_login). Only Linux and macOS ship the sign-in window.
        if cfg!(windows) {
            return false;
        }
        let Some(helper) = login_helper() else { return false };
        let data = self.paths.cache_dir.join("signin-window");
        let _ = std::fs::remove_dir_all(&data);
        let child = std::process::Command::new(&helper)
            .arg(url)
            .arg(&data)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn();
        let child = match child {
            Ok(c) => Arc::new(std::sync::Mutex::new(c)),
            Err(e) => {
                log::warn!("couldn't start {}: {e}", helper.display());
                return false;
            }
        };
        self.login_gen += 1;
        let generation = self.login_gen;
        self.login_window = Some(child.clone());
        self.login_profile = Some(data);
        self.login_via_window = true;
        thread::spawn(move || {
            // Poll rather than wait, so Cancel can kill the window meanwhile.
            let status = loop {
                match child.lock().map(|mut c| c.try_wait()) {
                    Ok(Ok(Some(st))) => break st.code(),
                    Ok(Ok(None)) => {}
                    _ => break None,
                }
                thread::sleep(Duration::from_millis(200));
            };
            let mut out = String::new();
            let mut err = String::new();
            if let Ok(mut c) = child.lock() {
                use std::io::Read;
                if let Some(mut so) = c.stdout.take() {
                    let _ = so.read_to_string(&mut out);
                }
                if let Some(mut se) = c.stderr.take() {
                    let _ = se.read_to_string(&mut err);
                }
            }
            post(move |a| a.login_window_closed(generation, status, out.trim().to_string(), err.trim().to_string()));
        });
        true
    }

    fn login_window_closed(&mut self, generation: u64, status: Option<i32>, url: String, err: String) {
        if generation != self.login_gen || self.login_window.is_none() {
            return; // cancelled, or replaced by a newer sign-in
        }
        self.login_window = None;
        if let Some(p) = self.login_profile.take() {
            let _ = std::fs::remove_dir_all(p);
        }
        match status {
            Some(0) if !url.is_empty() => self.audible_finish_login(&url),
            Some(2) => {
                self.login_via_window = false;
                self.pending_login = None;
                self.state().set_audible_status("Sign-in window closed before finishing.".into());
            }
            _ => {
                // The window couldn't run (no WebKitGTK or WebView2, for instance). Try a browser
                // window we can watch, then the default browser.
                log::warn!("sign-in window failed ({status:?}): {err}");
                self.login_via_window = false;
                let url = self.pending_login.as_ref().map(|p| p.url.clone()).unwrap_or_default();
                if url.is_empty() {
                    return;
                }
                if self.open_browser_login(&url) {
                    self.state().set_audible_status("".into());
                } else {
                    open_in_browser(&url);
                    let why = err.lines().last().unwrap_or("").trim();
                    self.state().set_audible_status(
                        if why.is_empty() {
                            "The sign-in window couldn't open, so Amazon's page opened in your browser instead.".to_string()
                        } else {
                            format!("The sign-in window couldn't open ({why}), so Amazon's page opened in your browser instead.")
                        }
                        .into(),
                    );
                }
            }
        }
        self.refresh_settings();
    }

    fn close_login_window(&mut self) {
        self.login_via_window = false;
        if let Some(c) = self.login_window.take() {
            if let Ok(mut c) = c.lock() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        if let Some(p) = self.login_profile.take() {
            let _ = std::fs::remove_dir_all(p);
        }
    }

    /// Sign in through an installed Chromium-based browser, watched over its debugging port.
    /// Returns false when there's no such browser (or it was already tried).
    fn open_browser_login(&mut self, url: &str) -> bool {
        if self.login_browser_tried {
            return false;
        }
        self.login_browser_tried = true;
        let Some(browser) = audible::browser_login::find_browser() else { return false };
        let profile = self.paths.cache_dir.join("signin-browser");
        let session = match audible::browser_login::open(&browser, url, &profile) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("couldn't start {}: {e}", browser.display());
                return false;
            }
        };
        log::info!("signing in through {}", browser.display());
        let port = session.port;
        let child = Arc::new(std::sync::Mutex::new(session.child));
        self.login_gen += 1;
        let generation = self.login_gen;
        self.login_window = Some(child.clone());
        self.login_profile = Some(profile.clone());
        self.login_via_window = true;
        thread::spawn(move || {
            let started = Instant::now();
            let mut answered = false;
            let (status, found) = loop {
                thread::sleep(Duration::from_millis(300));
                match child.lock().map(|mut c| c.try_wait()) {
                    Ok(Ok(None)) => {}
                    // Closed by the person, or killed by Cancel.
                    _ => break (if answered { Some(2) } else { Some(1) }, String::new()),
                }
                match audible::browser_login::pages(port) {
                    Some(pages) => {
                        answered = true;
                        if let Some(u) = pages.iter().find(|u| audible::browser_login::is_landing(u)) {
                            break (Some(0), u.clone());
                        }
                        // The app window was closed but the browser kept running in the background.
                        if pages.is_empty() && started.elapsed() > Duration::from_secs(5) {
                            break (Some(2), String::new());
                        }
                    }
                    None if !answered && started.elapsed() > Duration::from_secs(20) => break (Some(1), String::new()),
                    None => {}
                }
            };
            if let Ok(mut c) = child.lock() {
                audible::browser_login::close(&mut c, &profile);
            }
            let err = if status == Some(1) { "the browser didn't respond".to_string() } else { String::new() };
            post(move |a| a.login_window_closed(generation, status, found, err));
        });
        true
    }

    /// Switch from the sign-in window to the browser, pasting the address back by hand.
    fn audible_use_browser(&mut self) {
        self.close_login_window();
        if let Some(p) = &self.pending_login {
            open_in_browser(&p.url);
        }
        self.refresh_settings();
    }

    fn audible_finish_login(&mut self, pasted: &str) {
        let Some(pending) = self.pending_login.clone() else { return };
        if let Err(e) = auth::authorization_code(pasted) {
            self.state().set_audible_status(format!("{e}").into());
            return;
        }
        self.syncing = true;
        self.state().set_audible_status("Connecting to Audible…".into());
        self.refresh_settings();
        let pasted = pasted.to_string();
        thread::spawn(move || {
            let result = auth::finish_login(&audible::api::agent(), &pending, &pasted);
            post(move |a| {
                a.syncing = false;
                a.last_sync = Some(Instant::now());
                match result {
                    Ok(creds) => {
                        if let Err(e) = creds.save(&a.paths.audible_file()) {
                            a.state().set_audible_status(
                                format!("Signed in, but the credentials couldn't be saved: {e}").into(),
                            );
                        }
                        a.audible = Some(creds);
                        a.pending_login = None;
                        a.refresh_settings();
                        a.start_sync(true);
                    }
                    Err(e) => {
                        // The code can only be used once, so start over from the button.
                        a.login_via_window = false;
                        a.pending_login = None;
                        a.state().set_audible_status(format!("Signing in didn't work: {e:#}").into());
                        a.refresh_settings();
                    }
                }
            });
        });
    }

    fn audible_cancel_login(&mut self) {
        self.close_login_window();
        self.pending_login = None;
        self.state().set_audible_status("".into());
        self.refresh_settings();
    }

    fn audible_sign_out(&mut self) {
        let Some(creds) = self.audible.take() else { return };
        let _ = std::fs::remove_file(self.paths.audible_file());
        thread::spawn(move || {
            if let Err(e) = auth::deregister(&audible::api::agent(), &creds) {
                log::warn!("couldn't remove the device from the account: {e:#}");
            }
        });
        // Books that were only listed (not downloaded) go; downloaded files stay playable.
        let listed_only: Vec<i64> =
            self.books.iter().filter(|b| b.is_audible() && !b.on_disk()).map(|b| b.id).collect();
        for id in listed_only {
            let _ = self.db.delete_book(id);
        }
        self.reload_books();
        self.store_reset();
        self.state().set_audible_status("Signed out. Downloaded books stay in your library.".into());
        self.refresh_settings();
    }

    fn start_sync(&mut self, announce: bool) {
        if self.syncing {
            self.sync_again = true;
            return;
        }
        let Some(creds) = self.audible.clone() else { return };
        self.syncing = true;
        if announce {
            self.state().set_audible_status("Reading your Audible library…".into());
        }
        self.refresh_settings();
        let db_path = self.paths.database();
        let covers = self.paths.covers_dir();
        let positions = self.settings.sync_progress;
        // The first sync brings in the whole library; only later ones count as new purchases.
        let first_sync = !self.books.iter().any(|b| b.is_audible());
        thread::spawn(move || {
            let result = sync_library(creds, &db_path, &covers, positions);
            post(move |a| {
                a.syncing = false;
                match result {
                    Ok(done) => {
                        let added = done.added.len();
                        a.state().set_audible_status(
                            format!("{} titles in your Audible library. {added} new since the last sync.", done.total)
                                .into(),
                        );
                        a.reload_books();
                        a.follow_saved_position();
                        a.store_update_rows(None);
                        a.refresh_page();
                        if added > 0 {
                            a.toast(&format!(
                                "{added} new {} from Audible.",
                                if added == 1 { "book" } else { "books" }
                            ));
                        }
                        if a.settings.auto_download && !first_sync {
                            let ids: Vec<i64> = a
                                .books
                                .iter()
                                .filter(|b| b.asin.as_ref().is_some_and(|x| done.added.contains(x)) && !b.on_disk())
                                .map(|b| b.id)
                                .collect();
                            for id in ids {
                                a.start_download(id);
                            }
                        }
                    }
                    Err(e) => {
                        a.state().set_audible_status(format!("Sync failed: {e:#}").into());
                    }
                }
                a.refresh_settings();
                a.plan_next_sync();
            });
        });
    }

    /// After a sync: run the one asked for meanwhile, or, while a title bought here hasn't shown
    /// up in the library yet (Audible can take a little while to list it), look again soon.
    fn plan_next_sync(&mut self) {
        if std::mem::take(&mut self.sync_again) {
            self.start_sync(false);
            return;
        }
        let waiting = self.store.bought.iter().any(|asin| !self.books.iter().any(|b| b.asin.as_deref() == Some(asin)));
        if waiting && self.purchase_retries < 8 {
            const WAIT: [u64; 8] = [5, 10, 15, 30, 30, 60, 120, 300];
            let secs = WAIT[self.purchase_retries as usize];
            self.purchase_retries += 1;
            self.next_sync_at = Some(Instant::now() + Duration::from_secs(secs));
        } else {
            self.purchase_retries = 0;
            self.next_sync_at = None;
        }
    }

    /// Called from `tick`: the follow-up syncs after buying, and one every half hour so titles
    /// bought elsewhere (the phone app, the website) turn up without asking.
    fn tick_sync(&mut self) {
        if self.syncing || self.audible.is_none() {
            return;
        }
        if self.next_sync_at.is_some_and(|t| Instant::now() >= t) {
            self.next_sync_at = None;
            self.start_sync(false);
        } else if self.last_sync.is_some_and(|t| t.elapsed() > Duration::from_secs(30 * 60)) {
            self.start_sync(false);
        }
    }

    fn start_download(&mut self, id: i64) {
        if self.downloads.contains_key(&id) {
            return;
        }
        if !self.ffmpeg_ok {
            self.toast("FFmpeg is needed to convert downloads. See Settings.");
            return;
        }
        let Some(creds) = self.audible.clone() else {
            self.toast("Sign in to Audible in Settings to download this book.");
            return;
        };
        let Some(b) = self.book(id).cloned() else { return };
        let Some(asin) = b.asin.clone() else { return };
        let job = download::Job {
            asin: asin.clone(),
            title: b.title.clone(),
            authors: b.authors.clone(),
            narrators: b.narrators.clone(),
            series: b.series.clone(),
            series_seq: b.series_seq.clone(),
            description: b.description.clone(),
            genres: b.genres.clone(),
            release_date: b.release_date.clone(),
            cover: b.cover_path.clone(),
            dest_dir: self.settings.download_dir.clone(),
            tmp_dir: self.paths.tmp_dir(),
            keep_original: self.settings.keep_original,
            layout: download::Layout::from_index(self.settings.file_layout),
            parts: self.db.parts(&asin).unwrap_or_default(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloads.insert(id, Dl { progress: 0.0, label: "Getting ready…".into(), cancel: cancel.clone() });
        self.toast(&format!("Downloading “{}”…", b.title));
        self.refresh_downloads();
        thread::spawn(move || {
            let api = Api::new(creds);
            let result = download::run(&api, &job, cancel, |p| {
                let (progress, label) = match p {
                    download::Progress::Preparing => (0.0, "Getting ready…".to_string()),
                    download::Progress::Downloading { done, total } => {
                        let f = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                        let label = if total > 0 {
                            format!("Downloading · {}%", (f * 100.0) as i32)
                        } else {
                            format!("Downloading · {}", util::bytes(done))
                        };
                        (f * 0.95, label)
                    }
                    download::Progress::DownloadingPart { part, parts, done, total } => {
                        let f = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                        let overall = (part as f32 + f) / parts as f32;
                        (overall * 0.95, format!("Part {} of {parts} · {}%", part + 1, (f * 100.0) as i32))
                    }
                    download::Progress::Converting => (0.97, "Saving as M4B…".to_string()),
                };
                post(move |a| {
                    if let Some(d) = a.downloads.get_mut(&id) {
                        d.progress = progress;
                        d.label = label;
                    }
                    a.refresh_downloads();
                });
            });
            post(move |a| a.download_finished(id, result));
        });
    }

    fn refresh_downloads(&mut self) {
        if self.page == Page::Book {
            if let Some(id) = self.detail {
                if let Some(b) = self.book(id).cloned() {
                    let item = self.item(&b);
                    self.state().set_detail(item);
                }
            }
        }
    }

    fn download_finished(&mut self, id: i64, result: Result<download::Done>) {
        self.downloads.remove(&id);
        match result {
            Ok(done) => {
                if let Some(mut b) = self.book(id).cloned() {
                    b.path = Some(done.path);
                    b.size_bytes = done.size as i64;
                    b.format = "M4B".into();
                    b.is_dir = false;
                    if let Some(last) = done.chapters.last() {
                        b.duration_ms = b.duration_ms.max(last.end_ms());
                    }
                    if let Err(e) = self.db.save_book(&b) {
                        log::error!("saving download: {e:#}");
                    }
                    if let (Some(asin), false) = (&b.asin, done.acr.is_empty()) {
                        let _ = self.db.set_acr(asin, &done.acr);
                    }
                    let chapters = if done.chapters.is_empty() {
                        b.path
                            .as_ref()
                            .and_then(|p| crate::library::probe::probe(p).ok())
                            .map(|p| p.chapters)
                            .unwrap_or_default()
                    } else {
                        done.chapters
                    };
                    let _ = self.db.set_chapters(id, &chapters);
                    self.toast(&format!("“{}” is ready to play.", b.title));
                }
                self.reload_books();
            }
            Err(e) => {
                let msg = format!("{e:#}");
                if msg != "cancelled" {
                    self.toast(&format!("Download failed: {msg}"));
                    log::error!("download {id}: {msg}");
                }
            }
        }
        self.refresh_page();
    }

    fn cancel_download(&mut self, id: i64) {
        if let Some(d) = self.downloads.get(&id) {
            d.cancel.store(true, Ordering::SeqCst);
        }
    }

    fn remove_download(&mut self, id: i64) {
        let Some(b) = self.book(id).cloned() else { return };
        if !b.is_audible() {
            return;
        }
        let Some(path) = b.path.clone() else { return };
        if self.now.as_ref().map(|n| n.book_id) == Some(id) {
            self.save_progress();
            self.player.unload();
            self.now = None;
            self.refresh_now_playing();
        }
        if let Err(e) = std::fs::remove_file(&path) {
            self.toast(&format!("Couldn't delete the file: {e}"));
            return;
        }
        let mut b = b;
        b.path = None;
        b.size_bytes = 0;
        let _ = self.db.save_book(&b);
        self.reload_books();
        self.refresh_page();
        self.toast("Download removed. The book stays in your Audible library.");
    }

    // ── System ───────────────────────────────────────────────────────

    fn media_command(&mut self, cmd: MediaCommand) {
        match cmd {
            MediaCommand::Play => {
                if !self.player.is_playing() {
                    self.toggle_play();
                }
            }
            MediaCommand::Pause | MediaCommand::Stop => {
                if self.player.is_playing() {
                    self.toggle_play();
                }
            }
            MediaCommand::Toggle => self.toggle_play(),
            MediaCommand::Next if self.settings.media_keys_skip => self.skip(1),
            MediaCommand::Previous if self.settings.media_keys_skip => self.skip(-1),
            MediaCommand::Next => self.next_chapter(),
            MediaCommand::Previous => self.prev_chapter(),
            MediaCommand::SeekBy(ms) => {
                let p = self.player.position_ms();
                self.seek_to(p + ms);
            }
            MediaCommand::SetPosition(ms) => self.seek_to(ms),
            MediaCommand::Raise => self.show_main(),
            MediaCommand::Quit => self.quit(),
        }
    }

    /// Whether to start without showing the window.
    pub fn start_hidden(&self) -> bool {
        let tray_possible = self.tray.is_some() || cfg!(any(windows, target_os = "macos"));
        self.settings.start_hidden && tray_possible
    }

    /// Things that need the event loop running (and on Windows, the window): the tray icon on
    /// Windows and macOS, media keys and the desktop's media controls.
    pub fn attach_platform(&mut self) {
        if self.state().get_custom_chrome() {
            util::round_corners(self.main.window());
        }
        if self.tray.is_none() && cfg!(any(windows, target_os = "macos")) {
            self.tray = Tray::start(|cmd| post(move |a| a.tray_command(cmd)));
            self.state().set_tray_available(self.tray.is_some());
            if self.tray.is_none() && !self.main_visible {
                // Started hidden but there's nowhere to come back from: show the window after all.
                self.show_main();
            }
            self.update_tray();
        }
        if self.media.is_some() {
            return;
        }
        #[cfg(windows)]
        let hwnd = self
            .main
            .window()
            .with_winit_window(|w: &winit::window::Window| {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                match w.window_handle().ok()?.as_raw() {
                    RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
                    _ => None,
                }
            })
            .flatten();
        #[cfg(not(windows))]
        let hwnd = None;
        self.media = MediaKeys::new(hwnd, |cmd| post(move |a| a.media_command(cmd)));
        self.update_media_metadata();
    }

    fn update_media_metadata(&mut self) {
        let Some(now) = &self.now else { return };
        let Some(b) = self.book(now.book_id) else { return };
        let (_, short) = chapter_labels(&now.chapters, now.chapter);
        let title = b.title.clone();
        let author = b.authors.clone();
        let cover = b.cover_path.as_ref().map(|p| p.display().to_string());
        let dur = b.duration_ms;
        if let Some(m) = &mut self.media {
            m.set_book(&title, &author, &short, cover.as_deref(), dur);
        }
    }

    fn toast(&mut self, msg: &str) {
        self.state().set_toast(msg.into());
        self.toast_until = Some(Instant::now() + Duration::from_millis(3500));
    }

    fn copy_text(&mut self, text: &str) {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        match self.clipboard.as_mut().map(|c| c.set_text(text.to_string())) {
            Some(Ok(())) => self.toast("Copied."),
            _ => self.toast("Couldn't reach the clipboard."),
        }
    }

    fn window_op(&mut self, compact: bool, op: WindowOp) {
        let window = if compact { self.compact.window() } else { self.main.window() };
        match op {
            WindowOp::Drag => {
                window.with_winit_window(|w: &winit::window::Window| {
                    let _ = w.drag_window();
                });
                self.release_after_drag(compact);
            }
            WindowOp::Resize(dir) => {
                use winit::window::ResizeDirection as R;
                let d = match dir {
                    0 => R::North,
                    1 => R::South,
                    2 => R::West,
                    3 => R::East,
                    4 => R::NorthWest,
                    5 => R::NorthEast,
                    6 => R::SouthWest,
                    _ => R::SouthEast,
                };
                window.with_winit_window(|w: &winit::window::Window| {
                    let _ = w.drag_resize_window(d);
                });
                self.release_after_drag(compact);
            }
            WindowOp::Minimize => window.set_minimized(true),
            WindowOp::Maximize => {
                let m = !window.is_maximized();
                window.set_maximized(m);
                self.state().set_maximized(m);
            }
        }
    }

    /// Once the compositor runs a move or resize, the button release goes to
    /// it, not to us (Wayland, and the Windows move loop). Slint would keep the
    /// title bar "pressed" and send it every later click, so let go ourselves.
    fn release_after_drag(&self, compact: bool) {
        let main = self.main.as_weak();
        let small = self.compact.as_weak();
        slint::Timer::single_shot(Duration::ZERO, move || {
            use slint::platform::{PointerEventButton, WindowEvent};
            let release = |w: &slint::Window| {
                let outside = slint::LogicalPosition::new(-1.0, -1.0);
                w.dispatch_event(WindowEvent::PointerReleased { position: outside, button: PointerEventButton::Left });
                w.dispatch_event(WindowEvent::PointerExited);
            };
            if compact {
                if let Some(c) = small.upgrade() {
                    release(c.window());
                }
            } else if let Some(m) = main.upgrade() {
                release(m.window());
            }
        });
    }

    fn open_compact(&mut self) {
        if self.now.is_none() {
            return;
        }
        self.refresh_now_playing();
        let _ = self.compact.show();
        util::round_corners(self.compact.window());
        let _ = self.main.hide();
        self.compact_visible = true;
        self.main_visible = false;
    }

    fn close_compact(&mut self, to_player: bool) {
        let _ = self.main.show();
        let _ = self.compact.hide();
        self.compact_visible = false;
        self.main_visible = true;
        if to_player && self.now.is_some() {
            self.set_page(Page::Player);
        }
    }

    /// The mini player closed by the window manager: go back to the main window.
    pub fn close_compact_window(&mut self) {
        self.close_compact(false);
    }

    fn set_pinned(&mut self, pinned: bool) {
        self.settings.compact_pinned = pinned;
        self.save_settings();
        for st in [self.state(), self.compact.global::<AppState>()] {
            st.set_compact_pinned(pinned);
        }
    }

    /// The main window's close button. With a tray icon, playback carries on in the background.
    pub fn close_main(&mut self) {
        if self.tray.is_some() && self.settings.close_to_tray {
            self.save_progress();
            let _ = self.main.hide();
            self.main_visible = false;
            self.update_tray();
        } else {
            self.quit();
        }
    }

    fn show_main(&mut self) {
        if self.last_pull.map_or(true, |t| t.elapsed() > Duration::from_secs(20)) && !self.player.is_playing() {
            self.pull_position_for_current();
        }
        if self.compact_visible {
            let _ = self.compact.hide();
            self.compact_visible = false;
        }
        let _ = self.main.show();
        self.main_visible = true;
        if self.state().get_custom_chrome() {
            util::round_corners(self.main.window());
        }
        self.main.window().with_winit_window(|w: &winit::window::Window| {
            w.set_minimized(false);
            w.focus_window();
        });
        if self.media.is_none() {
            // Started hidden: on Windows, media keys need the window, which exists only now.
            self.attach_platform();
        }
        self.update_tray();
    }

    /// Taleglass started in the tray, without showing the window.
    pub fn note_hidden_start(&mut self) {
        self.main_visible = false;
        self.update_tray();
    }

    fn tray_command(&mut self, cmd: TrayCommand) {
        match cmd {
            TrayCommand::ToggleWindow => {
                if self.main_visible || self.compact_visible {
                    self.save_progress();
                    let _ = self.main.hide();
                    let _ = self.compact.hide();
                    self.main_visible = false;
                    self.compact_visible = false;
                } else {
                    self.show_main();
                }
            }
            TrayCommand::ShowWindow => self.show_main(),
            TrayCommand::TogglePlay => self.toggle_play(),
            TrayCommand::PrevChapter => self.prev_chapter(),
            TrayCommand::NextChapter => self.next_chapter(),
            TrayCommand::MiniPlayer => self.open_compact(),
            TrayCommand::Update => self.update_from_tray(),
            TrayCommand::Quit => self.quit(),
        }
        self.update_tray();
    }

    fn update_tray(&mut self) {
        if self.tray.is_none() {
            return;
        }
        let (has_book, title, chapter) = match &self.now {
            Some(now) => {
                let title = self.book(now.book_id).map(|b| b.title.clone()).unwrap_or_default();
                let chapter =
                    if now.chapters.len() > 1 { chapter_labels(&now.chapters, now.chapter).1 } else { String::new() };
                (true, title, chapter)
            }
            None => (false, String::new(), String::new()),
        };
        let state = TrayState {
            has_book,
            playing: self.player.is_playing(),
            title,
            chapter,
            window_visible: self.main_visible || self.compact_visible,
            update: self.update_menu_label(),
        };
        if let Some(t) = &mut self.tray {
            t.set(state);
        }
    }

    pub fn set_instance(&mut self, instance: Option<crate::instance::Instance>) {
        self.instance = instance;
    }

    /// Another copy of Taleglass was started: show this one instead.
    pub fn show_for_other_copy() {
        post(|a| a.show_main());
    }

    /// Runs once, when Taleglass quits (from the menu or the tray, or when the event loop ends).
    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        // Before restarting into an update: the new copy mustn't find this one still answering.
        if let Some(i) = &self.instance {
            i.close();
        }
        if let Some(t) = &self.tray {
            t.stop();
        }
        self.save_progress();
        self.player.pause();
        self.push_position_now();
        if let Some(m) = &mut self.media {
            m.clear();
        }
        for d in self.downloads.values() {
            d.cancel.store(true, Ordering::SeqCst);
        }
        self.finish_update();
    }

    fn quit(&mut self) {
        self.shutdown();
        let _ = slint::quit_event_loop();
    }
}

enum WindowOp {
    Drag,
    Resize(i32),
    Minimize,
    Maximize,
}

/// Read the Audible library and merge it into the database. Runs off the UI thread.
struct Synced {
    /// ASINs that weren't in the library before.
    added: Vec<String>,
    total: usize,
}

fn sync_library(creds: auth::Credentials, db_path: &Path, covers: &Path, positions: bool) -> Result<Synced> {
    let api = Api::new(creds);
    let remote = api.library()?;
    let db = Db::open(db_path)?;
    let mut added = Vec::new();
    for r in &remote {
        let existing = db.book_by_asin(&r.asin)?;
        let is_new = existing.is_none();
        let mut b = existing.unwrap_or_default();
        b.asin = Some(r.asin.clone());
        b.title = r.title.clone();
        b.subtitle = r.subtitle.clone();
        b.authors = r.authors.clone();
        b.narrators = r.narrators.clone();
        b.series = r.series.clone();
        b.series_seq = r.series_seq.clone();
        if !r.description.is_empty() {
            b.description = r.description.clone();
        }
        b.genres = r.genres.clone();
        b.publisher = r.publisher.clone();
        b.release_date = r.release_date.clone();
        if b.duration_ms == 0 || b.path.is_none() {
            b.duration_ms = r.duration_ms;
        }
        b.cover_url = r.cover_url.clone();
        b.source = "audible".into();
        if is_new {
            b.finished = r.finished;
            if !r.finished && r.percent_complete > 0.0 && r.duration_ms > 0 {
                b.position_ms = (r.duration_ms as f32 * r.percent_complete / 100.0) as i64;
            }
        }
        let cover_file = covers.join(format!("{}.jpg", util::safe_name(&r.asin)));
        if !cover_file.exists() && audible::fetch_cover(&r.cover_url, &cover_file) {
            b.cover_path = Some(cover_file.clone());
            b.ambient.clear();
        } else if cover_file.exists() {
            b.cover_path = Some(cover_file);
        }
        if b.ambient.is_empty() {
            scan::apply_colours(&mut b);
        }
        db.save_book(&b)?;
        db.set_parts(&r.asin, &r.parts)?;
        // Earlier versions listed each part as a book of its own. Those entries go, unless the
        // part was downloaded: then the file stays in the library until it's removed.
        let mut had_parts = false;
        for part in &r.parts {
            if let Some(old) = db.book_by_asin(part)? {
                had_parts = true;
                if !old.on_disk() {
                    db.delete_book(old.id)?;
                }
            }
        }
        // Not new to the person if its parts were already listed.
        if is_new && !had_parts {
            added.push(r.asin.clone());
        }
    }
    if positions {
        match progress::pull_positions(&api, &db) {
            Ok(n) if n > 0 => log::info!("picked up {n} listening positions from Audible"),
            Ok(_) => {}
            Err(e) => log::info!("couldn't read listening positions from Audible: {e:#}"),
        }
    }
    Ok(Synced { added, total: remote.len() })
}

fn wire(st: &AppState, compact: bool) {
    st.on_navigate(move |p| {
        with_app(|a| a.navigate(p));
    });
    st.on_go_back(|| {
        with_app(|a| a.go_back());
    });
    st.on_start_drag(move || {
        with_app(|a| a.window_op(compact, WindowOp::Drag));
    });
    st.on_start_resize(move |d| {
        with_app(|a| a.window_op(compact, WindowOp::Resize(d)));
    });
    st.on_minimize(move || {
        with_app(|a| a.window_op(compact, WindowOp::Minimize));
    });
    st.on_toggle_maximize(move || {
        with_app(|a| a.window_op(compact, WindowOp::Maximize));
    });
    st.on_close_window(move || {
        with_app(|a| if compact { a.close_compact(false) } else { a.close_main() });
    });
    st.on_open_compact(|| {
        with_app(|a| a.open_compact());
    });
    st.on_close_compact(|| {
        with_app(|a| a.close_compact(true));
    });
    st.on_set_pinned(|p| {
        with_app(|a| a.set_pinned(p));
    });
    st.on_search(|q| {
        with_app(|a| a.search(&q));
    });
    st.on_open_book(|id| {
        with_app(|a| a.open_book(id as i64));
    });
    st.on_play_book(|id| {
        with_app(|a| a.play_book(id as i64));
    });
    st.on_open_group(|k| {
        with_app(|a| a.open_group(&k));
    });
    st.on_open_smart(|k| {
        with_app(|a| a.open_smart(&k));
    });
    st.on_open_collection(|id| {
        with_app(|a| a.open_collection(id as i64));
    });
    st.on_new_collection(|n| {
        with_app(|a| a.new_collection(&n));
    });
    st.on_delete_collection(|id| {
        with_app(|a| a.delete_collection(id as i64));
    });
    st.on_toggle_play(|| {
        with_app(|a| a.toggle_play());
    });
    st.on_skip(|s| {
        with_app(|a| a.skip(s));
    });
    st.on_prev_chapter(|| {
        with_app(|a| a.prev_chapter());
    });
    st.on_next_chapter(|| {
        with_app(|a| a.next_chapter());
    });
    st.on_seek_chapter(|f| {
        with_app(|a| a.seek_chapter(f));
    });
    st.on_seek_book(|f| {
        with_app(|a| {
            let d = a.current_book().map(|b| b.duration_ms).unwrap_or(0);
            a.seek_to((d as f32 * f) as i64);
        });
    });
    st.on_pick_chapter(|i| {
        with_app(|a| a.pick_chapter(i.max(0) as usize));
    });
    st.on_pick_speed(|i| {
        with_app(|a| a.set_speed(SPEEDS.get(i.max(0) as usize).copied().unwrap_or(1.0)));
    });
    st.on_cycle_speed(|| {
        with_app(|a| a.cycle_speed());
    });
    st.on_nudge_speed(|d| {
        with_app(|a| a.nudge_speed(d));
    });
    st.on_pick_sleep(|i| {
        with_app(|a| a.set_sleep(i.max(0) as usize));
    });
    st.on_cycle_sleep(|| {
        with_app(|a| {
            let next = (a.sleep_index + 1) % SLEEPS.len();
            a.set_sleep(next);
            let label = SLEEPS[next];
            a.toast(&format!("Sleep timer: {}", label.to_lowercase()));
        });
    });
    st.on_pick_output(|i| {
        with_app(|a| a.pick_output(i.max(0) as usize));
    });
    st.on_add_bookmark(|| {
        with_app(|a| a.add_bookmark());
    });
    st.on_play_bookmark(|id| {
        with_app(|a| a.play_bookmark(id as i64));
    });
    st.on_delete_bookmark(|id| {
        with_app(|a| {
            let _ = a.db.delete_bookmark(id as i64);
            a.reload_bookmarks();
        });
    });
    st.on_save_note(|id, note| {
        with_app(|a| {
            let _ = a.db.set_bookmark_note(id as i64, note.trim());
            a.reload_bookmarks();
        });
    });
    st.on_download(|id| {
        with_app(|a| a.start_download(id as i64));
    });
    st.on_cancel_download(|id| {
        with_app(|a| a.cancel_download(id as i64));
    });
    st.on_remove_download(|id| {
        with_app(|a| a.remove_download(id as i64));
    });
    st.on_toggle_collection(|b, c| {
        with_app(|a| a.toggle_collection(b as i64, c as i64));
    });
    st.on_show_author(|n| {
        with_app(|a| a.open_group(&format!("author:{}", n.split(", ").next().unwrap_or(&n))));
    });
    st.on_show_narrator(|n| {
        with_app(|a| a.open_group(&format!("narrator:{}", n.split(", ").next().unwrap_or(&n))));
    });
    st.on_show_series(|n| {
        with_app(|a| a.open_group(&format!("series:{n}")));
    });
    st.on_start_over(|id, whole| {
        with_app(|a| a.start_over(id as i64, whole));
    });
    st.on_mark_finished(|id, f| {
        with_app(|a| a.mark_finished(id as i64, f));
    });
    st.on_audible_start_login(|i| {
        with_app(|a| a.audible_start_login(i.max(0) as usize));
    });
    st.on_audible_finish_login(|u| {
        with_app(|a| a.audible_finish_login(&u));
    });
    st.on_audible_use_browser(|| {
        with_app(|a| a.audible_use_browser());
    });
    st.on_audible_cancel_login(|| {
        with_app(|a| a.audible_cancel_login());
    });
    st.on_audible_sync(|| {
        with_app(|a| a.start_sync(true));
    });
    st.on_audible_sign_out(|| {
        with_app(|a| a.audible_sign_out());
    });
    st.on_open_url(|u| {
        let _ = open::that(u.as_str());
    });
    st.on_open_licences(|| {
        let _ = open::that(util::licence_notices().unwrap_or_else(|| LICENCE_PAGE.into()));
    });
    st.on_copy_text(|t| {
        with_app(|a| a.copy_text(&t));
    });
    st.on_add_folder(|| {
        with_app(|a| a.add_folder());
    });
    st.on_remove_folder(|i| {
        with_app(|a| a.remove_folder(i.max(0) as usize));
    });
    st.on_rescan(|| {
        with_app(|a| {
            a.start_scan();
            a.toast("Looking for new audiobooks…");
        });
    });
    st.on_choose_download_dir(|| {
        with_app(|a| a.choose_download_dir());
    });
    st.on_set_close_to_tray(|k| {
        with_app(|a| {
            a.settings.close_to_tray = k;
            a.save_settings();
            a.refresh_settings();
        });
    });
    st.on_set_keep_original(|k| {
        with_app(|a| {
            a.settings.keep_original = k;
            a.save_settings();
            a.refresh_settings();
        });
    });
}

/// Load a cover and round its corners. Slint can't clip pictures to a rounded rectangle,
/// so the corners are made transparent in the bitmap itself.
fn rounded_cover(path: &Path) -> Option<Image> {
    let img = image::open(path).ok()?;
    let img = if img.width() > 640 || img.height() > 640 {
        img.resize_to_fill(640, 640, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let r = (w.min(h) as f32 * 0.07).max(2.0);
    for y in 0..h {
        for x in 0..w {
            // Distance into the corner arc, if this pixel is in a corner square.
            let cx = if (x as f32) < r {
                r
            } else if (x as f32) > w as f32 - r {
                w as f32 - r
            } else {
                continue;
            };
            let cy = if (y as f32) < r {
                r
            } else if (y as f32) > h as f32 - r {
                h as f32 - r
            } else {
                continue;
            };
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let cover = (r - d + 0.5).clamp(0.0, 1.0);
            let p = rgba.get_pixel_mut(x, y);
            p[3] = (p[3] as f32 * cover) as u8;
        }
    }
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(rgba.as_raw(), w, h);
    Some(Image::from_rgba8(buf))
}

fn open_in_browser(url: &str) {
    if let Err(e) = open::that(url) {
        log::warn!("could not open the browser: {e}");
    }
}

/// The sign-in window program: next to our own, or anywhere on PATH.
fn login_helper() -> Option<PathBuf> {
    let p = util::tool("taleglass-login");
    if p.is_file() {
        return Some(p);
    }
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(&p)).find(|p| p.is_file()))
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

fn gib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

/// An icon and a colour for a genre shelf, picked from words in Audible's genre names.
fn genre_icon(genre: &str) -> (&'static str, &'static str) {
    let g = genre.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| g.contains(w));
    if has(&["science fiction", "sci-fi", "space"]) {
        ("rocket", "#7FB2FF")
    } else if has(&["fantasy", "myth", "dragon", "magic", "fairy", "paranormal", "spiritual", "religio"]) {
        ("sparkles", "#C49BFF")
    } else if has(&["mystery", "thriller", "suspense", "crime", "detective"]) {
        ("search", "#8FA8FF")
    } else if has(&["horror"]) {
        ("moon", "#B0B6C8")
    } else if has(&["romance", "love", "relationship"]) {
        ("heart", "#FF8FA8")
    } else if has(&["biograph", "memoir"]) {
        ("user", "#F2C38B")
    } else if has(&["comedy", "humour", "humor", "funny"]) {
        ("smile", "#FFD36B")
    } else if has(&["history", "historical", "politic", "social", "law", "war"]) {
        ("landmark", "#D9A77A")
    } else if has(&["adventure", "action", "travel", "sport", "outdoor"]) {
        ("compass", "#6FD3B4")
    } else if has(&["business", "career", "money", "finance", "economic"]) {
        ("briefcase", "#9AC7E0")
    } else if has(&["self", "health", "wellness", "psycholog", "personal", "parenting"]) {
        ("lightbulb", "#FFE08A")
    } else if has(&["science", "technology", "engineering", "math", "nature"]) {
        ("flask", "#7FDBD0")
    } else if has(&["growing up", "teen", "young adult"]) {
        ("sprout", "#93D98B")
    } else if has(&["children", "kids", "chapter book", "picture book", "early reader"]) {
        ("star", "#FFC46B")
    } else if has(&["podcast"]) {
        ("mic", "#FF9F7A")
    } else if has(&["literature", "fiction", "classic", "poetry", "drama", "education", "language"]) {
        ("book-open", "#E8B28A")
    } else {
        ("tag", "#A9B4C8")
    }
}

fn smart_matches(key: &str, b: &Book) -> bool {
    match key {
        "listening" => !b.finished && b.position_ms > 0,
        "not-started" => !b.finished && b.position_ms == 0,
        "finished" => b.finished,
        _ => key
            .strip_prefix("genre:")
            .is_some_and(|g| b.genres.split(',').map(str::trim).any(|x| x.eq_ignore_ascii_case(g))),
    }
}

fn smart_name(key: &str) -> String {
    match key {
        "listening" => "In progress".into(),
        "not-started" => "Not started".into(),
        "finished" => "Finished".into(),
        _ => key.strip_prefix("genre:").unwrap_or(key).to_string(),
    }
}

/// Sort a list of books the way Settings says: 0 recently played, 1 recently added, 2 title,
/// 3 author (then series order), 4 length.
fn sort_books(books: &mut [Book], order: i32) {
    match order {
        0 => books.sort_by(|a, b| {
            b.last_played
                .cmp(&a.last_played)
                .then(b.added_at.cmp(&a.added_at))
                .then(sort_title(&a.title).cmp(&sort_title(&b.title)))
        }),
        1 => books.sort_by(|a, b| b.added_at.cmp(&a.added_at).then(b.id.cmp(&a.id))),
        3 => books.sort_by(|a, b| {
            sort_title(a.first_author())
                .cmp(&sort_title(b.first_author()))
                .then(a.series.cmp(&b.series))
                .then(scan::series_sort_key(&a.series_seq).total_cmp(&scan::series_sort_key(&b.series_seq)))
                .then(sort_title(&a.title).cmp(&sort_title(&b.title)))
        }),
        4 => books
            .sort_by(|a, b| a.duration_ms.cmp(&b.duration_ms).then(sort_title(&a.title).cmp(&sort_title(&b.title)))),
        _ => books.sort_by_key(|b| sort_title(&b.title)),
    }
}

fn series_label(b: &Book) -> String {
    match (b.series.is_empty(), b.series_seq.is_empty()) {
        (true, _) => String::new(),
        (false, true) => b.series.clone(),
        (false, false) => format!("{}, Book {}", b.series, b.series_seq),
    }
}

/// Ignore leading articles when sorting titles.
fn sort_title(t: &str) -> String {
    let l = t.to_lowercase();
    for a in ["the ", "a ", "an "] {
        if let Some(rest) = l.strip_prefix(a) {
            return rest.to_string();
        }
    }
    l
}

fn chapter_at(chapters: &[Chapter], pos: i64) -> usize {
    chapters.iter().rposition(|c| c.start_ms <= pos).unwrap_or(0)
}

fn chapter_name(chapters: &[Chapter], idx: usize) -> String {
    chapters.get(idx).map(|c| c.title.clone()).unwrap_or_default()
}

/// ("Chapter 14 · The Drowned Archive", "Ch. 14 · The Drowned Archive")
fn chapter_labels(chapters: &[Chapter], idx: usize) -> (String, String) {
    let Some(c) = chapters.get(idx) else { return (String::new(), String::new()) };
    if chapters.len() <= 1 {
        return (c.title.clone(), c.title.clone());
    }
    let n = idx + 1;
    let lower = c.title.to_lowercase();
    let generic = lower.starts_with("chapter")
        || lower.starts_with("kapitel")
        || lower.starts_with("chapitre")
        || lower.trim() == n.to_string();
    if generic {
        (c.title.clone(), c.title.replacen("Chapter", "Ch.", 1))
    } else {
        (format!("Chapter {n} · {}", c.title), format!("Ch. {n} · {}", c.title))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(t: &str, s: i64, l: i64) -> Chapter {
        Chapter { title: t.into(), start_ms: s, length_ms: l, file: None }
    }

    #[test]
    fn finds_the_chapter_for_a_position() {
        let c = vec![ch("A", 0, 100), ch("B", 100, 100), ch("C", 200, 100)];
        assert_eq!(chapter_at(&c, 0), 0);
        assert_eq!(chapter_at(&c, 150), 1);
        assert_eq!(chapter_at(&c, 999), 2);
    }

    #[test]
    fn labels_chapters() {
        let c = vec![ch("Opening", 0, 1), ch("The Drowned Archive", 1, 1)];
        assert_eq!(chapter_labels(&c, 1).0, "Chapter 2 · The Drowned Archive");
        assert_eq!(chapter_labels(&c, 1).1, "Ch. 2 · The Drowned Archive");
        let g = vec![ch("Chapter 1", 0, 1), ch("Chapter 2", 1, 1)];
        assert_eq!(chapter_labels(&g, 1), ("Chapter 2".into(), "Ch. 2".into()));
    }

    #[test]
    fn sorts_titles_without_articles() {
        assert_eq!(sort_title("The Long Signal"), "long signal");
        assert_eq!(sort_title("A Field Guide"), "field guide");
    }
}

/// A book's three glow colours, from the list saved with it. Older libraries saved only one:
/// the others come from the title's swatch until the cover is looked at again.
fn palette(saved: &str, sw: &art::Swatch) -> [slint::Color; 3] {
    let fallback = art::swatch_palette(sw);
    let mut out = fallback.map(|c| slint::Color::from_rgb_u8(c.0, c.1, c.2));
    for (i, c) in saved.split(',').filter_map(parse_hex).take(3).enumerate() {
        out[i] = c;
    }
    out
}
