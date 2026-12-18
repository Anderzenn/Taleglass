//! Where things live on disk, and the small settings file.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl Paths {
    pub fn new() -> Result<Self> {
        let dirs =
            directories::ProjectDirs::from("", "", "taleglass").context("could not work out a home directory")?;
        let p = Paths {
            config_dir: dirs.config_dir().to_path_buf(),
            data_dir: dirs.data_dir().to_path_buf(),
            cache_dir: dirs.cache_dir().to_path_buf(),
        };
        for d in [&p.config_dir, &p.data_dir, &p.cache_dir, &p.covers_dir(), &p.tmp_dir()] {
            fs::create_dir_all(d).with_context(|| format!("creating {}", d.display()))?;
        }
        Ok(p)
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }
    pub fn audible_file(&self) -> PathBuf {
        self.config_dir.join("audible.json")
    }
    pub fn database(&self) -> PathBuf {
        self.data_dir.join("library.sqlite")
    }
    pub fn covers_dir(&self) -> PathBuf {
        self.data_dir.join("covers")
    }
    pub fn tmp_dir(&self) -> PathBuf {
        self.cache_dir.join("tmp")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Folders scanned for audiobooks.
    pub folders: Vec<PathBuf>,
    /// Where Audible downloads are saved.
    pub download_dir: PathBuf,
    /// Keep the encrypted .aaxc file and its key next to the converted M4B.
    pub keep_original: bool,
    /// Audible store last used for signing in (e.g. "us", "uk", "de").
    pub marketplace: String,
    /// Output device name; empty means the system default.
    pub output_device: String,
    pub volume: f32,
    pub last_book: Option<i64>,
    pub compact_pinned: bool,
    /// With a tray icon, closing the window keeps playing in the background.
    pub close_to_tray: bool,

    // General
    /// Screen shown at start: 0 home, 1 library, 2 now playing.
    pub start_page: i32,
    /// Start in the tray without showing the window.
    pub start_hidden: bool,

    // Playback
    pub skip_back_secs: i32,
    pub skip_forward_secs: i32,
    /// Speed for books that haven't been played yet.
    pub default_speed: f32,
    /// Go back this many seconds when resuming after a break of a minute or more.
    pub rewind_on_resume_secs: i32,
    /// Start this many seconds before a position that came from another device.
    pub rewind_after_sync_secs: i32,
    /// When a book in a series ends, start the next one.
    pub continue_series: bool,
    /// Fade out over the last seconds of the sleep timer.
    pub sleep_fade: bool,

    // Library
    pub scan_on_start: bool,
    /// Show automatic collections (genres, in progress, finished…) in the sidebar.
    pub auto_collections: bool,
    /// Sort order for book lists: see `library::sort::Sort`.
    pub library_sort: i32,
    /// Leave finished books out of "Recently added" on the home screen.
    pub hide_finished_home: bool,

    // Audible
    pub sync_on_start: bool,
    /// Send listening positions to Audible and pick up positions from other devices.
    pub sync_progress: bool,
    /// Download new purchases as soon as they appear.
    pub auto_download: bool,
    /// Folder layout for downloads: 0 Author/Title, 1 Author/Series/Title, 2 all in one folder.
    pub file_layout: i32,
    /// For old .aax files: the account's activation bytes, as 8 hex digits.
    pub activation_bytes: String,

    // Appearance
    /// Tint the window with colours from the cover of the current book.
    pub cover_tint: bool,
    /// 0 dark, 1 light, 2 follow the system.
    pub theme: i32,
    /// Show time left in the book rather than the chapter's end time.
    pub show_time_left: bool,
    /// Look for new versions on GitHub.
    pub check_updates: bool,
    /// Download and install new versions without asking.
    pub auto_update: bool,
    /// Show Audible: the store, sign-in and syncing.
    pub audible_enabled: bool,
    /// Next/previous media keys skip by the skip amounts instead of changing chapter.
    pub media_keys_skip: bool,
    /// Count a book as finished when you stop this close to the end (0 off).
    pub finish_margin_secs: i32,
    /// Go back this far when the sleep timer stops playback.
    pub sleep_rewind_secs: i32,
    /// Each book keeps its own speed; off uses the default speed for everything.
    pub speed_per_book: bool,
    /// Cover size in grids: 0 small, 1 medium, 2 large.
    pub cover_size: i32,
    /// Leave finished books out of the Library list.
    pub hide_finished_library: bool,
    /// Show Up next on Home.
    pub home_up_next: bool,
    /// Show Recently added on Home.
    pub home_recent: bool,
    /// Show Series in progress on Home.
    pub home_series: bool,
    /// Accent colour: amber, rose, violet, blue, teal, green.
    pub accent: i32,
    /// Background glow: 0 off, 1 subtle, 2 normal, 3 strong.
    pub glow_level: i32,
    /// Turn off most animations.
    pub reduce_motion: bool,
    /// Delete downloaded Audible books once they are finished (they stay in the library).
    pub remove_finished_downloads: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let base =
            directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()).unwrap_or_else(|| PathBuf::from("."));
        Settings {
            folders: Vec::new(),
            download_dir: base.join("Audiobooks"),
            keep_original: false,
            marketplace: "us".into(),
            output_device: String::new(),
            volume: 1.0,
            last_book: None,
            compact_pinned: true,
            close_to_tray: true,
            start_page: 0,
            start_hidden: false,
            skip_back_secs: 15,
            skip_forward_secs: 30,
            default_speed: 1.0,
            rewind_on_resume_secs: 3,
            rewind_after_sync_secs: 5,
            continue_series: true,
            sleep_fade: true,
            scan_on_start: true,
            auto_collections: true,
            library_sort: 0,
            hide_finished_home: false,
            sync_on_start: true,
            sync_progress: true,
            auto_download: false,
            file_layout: 0,
            activation_bytes: String::new(),
            cover_tint: true,
            theme: 0,
            show_time_left: false,
            check_updates: true,
            auto_update: true,
            audible_enabled: true,
            media_keys_skip: false,
            finish_margin_secs: 0,
            sleep_rewind_secs: 0,
            speed_per_book: true,
            cover_size: 1,
            hide_finished_library: false,
            home_up_next: true,
            home_recent: true,
            home_series: true,
            accent: 0,
            glow_level: 2,
            reduce_motion: false,
            remove_finished_downloads: false,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Settings {
        match fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                log::warn!("settings file is not valid, using defaults: {e}");
                Settings::default()
            }),
            Err(_) => Settings::default(),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_private(path, serde_json::to_string_pretty(self)?.as_bytes())
    }
}

/// Write a file atomically, readable only by the current user where the OS supports it.
pub fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data).with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).with_context(|| format!("saving {}", path.display()))?;
    Ok(())
}
