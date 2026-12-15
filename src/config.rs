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
