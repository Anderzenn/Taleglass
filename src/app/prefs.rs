//! The settings screen: showing the options and applying changes.

use slint::ComponentHandle;

use super::{with_app, App, SPEEDS};
use crate::{AppState, Opts, Theme};

/// Choices offered for the skip buttons, in seconds.
pub const SKIPS: [i32; 6] = [5, 10, 15, 30, 45, 60];
/// Choices for rewinding when resuming or after a sync, in seconds.
pub const REWINDS: [i32; 6] = [0, 2, 3, 5, 10, 30];
/// How close to the end counts as finished, in seconds.
pub const FINISH_MARGINS: [i32; 5] = [0, 30, 60, 300, 600];
/// How far to go back when the sleep timer stops playback, in seconds.
pub const SLEEP_REWINDS: [i32; 5] = [0, 30, 60, 120, 300];

fn index_of(list: &[i32], v: i32) -> i32 {
    list.iter().position(|x| *x == v).unwrap_or(0) as i32
}

impl App {
    pub(super) fn refresh_opts(&mut self) {
        for theme in [self.main.global::<Theme>(), self.compact.global::<Theme>()] {
            theme.set_mode(self.settings.theme);
            theme.set_accent_index(self.settings.accent);
            theme.set_glow_level(self.settings.glow_level);
            theme.set_reduce_motion(self.settings.reduce_motion);
        }
        let s = &self.settings;
        let opts = Opts {
            start_page: s.start_page,
            start_hidden: s.start_hidden,
            close_to_tray: s.close_to_tray,
            skip_back: index_of(&SKIPS, s.skip_back_secs),
            skip_forward: index_of(&SKIPS, s.skip_forward_secs),
            default_speed: SPEEDS.iter().position(|x| (*x - s.default_speed).abs() < 0.01).unwrap_or(1) as i32,
            rewind: index_of(&REWINDS, s.rewind_on_resume_secs),
            rewind_sync: index_of(&REWINDS, s.rewind_after_sync_secs),
            continue_series: s.continue_series,
            sleep_fade: s.sleep_fade,
            scan_on_start: s.scan_on_start,
            auto_collections: s.auto_collections,
            library_sort: s.library_sort,
            hide_finished_home: s.hide_finished_home,
            sync_on_start: s.sync_on_start,
            sync_progress: s.sync_progress,
            auto_download: s.auto_download,
            file_layout: s.file_layout,
            keep_original: s.keep_original,
            activation_bytes: s.activation_bytes.clone().into(),
            cover_tint: s.cover_tint,
            theme: s.theme,
            finish_margin: index_of(&FINISH_MARGINS, s.finish_margin_secs),
            sleep_rewind: index_of(&SLEEP_REWINDS, s.sleep_rewind_secs),
            cover_size: s.cover_size,
            accent: s.accent,
            glow_level: s.glow_level,
            audible_enabled: s.audible_enabled,
            media_keys_skip: s.media_keys_skip,
            speed_per_book: s.speed_per_book,
            hide_finished_library: s.hide_finished_library,
            home_up_next: s.home_up_next,
            home_recent: s.home_recent,
            home_series: s.home_series,
            reduce_motion: s.reduce_motion,
            remove_finished_downloads: s.remove_finished_downloads,
            show_time_left: s.show_time_left,
            check_updates: s.check_updates,
            auto_update: s.auto_update,
        };
        let back = s.skip_back_secs.to_string();
        let forward = s.skip_forward_secs.to_string();
        let data_dir = self.paths.data_dir.display().to_string();
        for st in [self.state(), self.compact.global::<AppState>()] {
            st.set_opts(opts.clone());
            st.set_skip_back_label(back.clone().into());
            st.set_skip_forward_label(forward.clone().into());
            st.set_app_version(env!("CARGO_PKG_VERSION").into());
            st.set_data_dir(data_dir.clone().into());
        }
    }

    /// Every option back to its default, keeping what isn't a preference: folders, where
    /// downloads go, the Audible store, the output and volume, and the last book.
    fn reset_settings(&mut self) {
        let old = std::mem::take(&mut self.settings);
        let s = &mut self.settings;
        s.folders = old.folders;
        s.download_dir = old.download_dir;
        s.marketplace = old.marketplace;
        s.output_device = old.output_device;
        s.volume = old.volume;
        s.last_book = old.last_book;
        s.compact_pinned = old.compact_pinned;
        s.activation_bytes = old.activation_bytes;
        self.save_settings();
        self.refresh_opts();
        self.refresh_library_lists();
        self.refresh_page();
        self.toast("Settings are back to their defaults.");
    }

    fn set_flag(&mut self, key: &str, on: bool) {
        let s = &mut self.settings;
        match key {
            "start-hidden" => s.start_hidden = on,
            "close-to-tray" => s.close_to_tray = on,
            "continue-series" => s.continue_series = on,
            "sleep-fade" => s.sleep_fade = on,
            "scan-on-start" => s.scan_on_start = on,
            "auto-collections" => s.auto_collections = on,
            "hide-finished-home" => s.hide_finished_home = on,
            "sync-on-start" => s.sync_on_start = on,
            "sync-progress" => s.sync_progress = on,
            "auto-download" => s.auto_download = on,
            "keep-original" => s.keep_original = on,
            "cover-tint" => s.cover_tint = on,
            "show-time-left" => s.show_time_left = on,
            "check-updates" => s.check_updates = on,
            "auto-update" => s.auto_update = on,
            "audible-enabled" => s.audible_enabled = on,
            "media-keys-skip" => s.media_keys_skip = on,
            "speed-per-book" => s.speed_per_book = on,
            "hide-finished-library" => s.hide_finished_library = on,
            "home-up-next" => s.home_up_next = on,
            "home-recent" => s.home_recent = on,
            "home-series" => s.home_series = on,
            "reduce-motion" => s.reduce_motion = on,
            "remove-finished-downloads" => s.remove_finished_downloads = on,
            _ => {
                log::warn!("unknown setting {key}");
                return;
            }
        }
        self.save_settings();
        self.refresh_opts();
        match key {
            "auto-collections" | "hide-finished-home" => self.refresh_library_lists(),
            "show-time-left" => self.refresh_now_playing(),
            "sync-progress" if on => self.pull_position_for_current(),
            "hide-finished-library" => self.refresh_page(),
            "home-up-next" | "home-recent" | "home-series" => self.refresh_library_lists(),
            "audible-enabled" => {
                self.update_tray();
                let page = self.page;
                self.set_page(page);
            }
            _ => {}
        }
    }

    fn set_choice(&mut self, key: &str, i: i32) {
        let idx = i.max(0) as usize;
        let s = &mut self.settings;
        match key {
            "start-page" => s.start_page = i.clamp(0, 2),
            "skip-back" => s.skip_back_secs = SKIPS[idx.min(SKIPS.len() - 1)],
            "skip-forward" => s.skip_forward_secs = SKIPS[idx.min(SKIPS.len() - 1)],
            "default-speed" => s.default_speed = SPEEDS[idx.min(SPEEDS.len() - 1)],
            "rewind" => s.rewind_on_resume_secs = REWINDS[idx.min(REWINDS.len() - 1)],
            "rewind-sync" => s.rewind_after_sync_secs = REWINDS[idx.min(REWINDS.len() - 1)],
            "library-sort" => s.library_sort = i.clamp(0, 4),
            "file-layout" => s.file_layout = i.clamp(0, 2),
            "theme" => s.theme = i.clamp(0, 2),
            "finish-margin" => s.finish_margin_secs = FINISH_MARGINS[idx.min(FINISH_MARGINS.len() - 1)],
            "sleep-rewind" => s.sleep_rewind_secs = SLEEP_REWINDS[idx.min(SLEEP_REWINDS.len() - 1)],
            "cover-size" => s.cover_size = i.clamp(0, 2),
            "accent" => s.accent = i.clamp(0, 5),
            "glow-level" => s.glow_level = i.clamp(0, 3),
            _ => {
                log::warn!("unknown setting {key}");
                return;
            }
        }
        self.save_settings();
        self.refresh_opts();
        if key == "library-sort" {
            self.refresh_library_lists();
            self.refresh_page();
        }
    }

    fn set_text(&mut self, key: &str, value: &str) {
        match key {
            "activation-bytes" => {
                let v = value.trim().to_lowercase();
                if !v.is_empty() && (v.len() != 8 || !v.chars().all(|c| c.is_ascii_hexdigit())) {
                    self.toast("Activation bytes are 8 characters, using 0–9 and a–f.");
                    return;
                }
                self.settings.activation_bytes = v.clone();
                crate::util::set_activation_bytes(&v);
                self.save_settings();
                self.refresh_opts();
                if v.is_empty() {
                    self.toast("Activation bytes removed.");
                } else {
                    self.toast("Saved. Scanning for .aax files…");
                    self.start_scan();
                }
            }
            _ => log::warn!("unknown setting {key}"),
        }
    }

    fn open_data_dir(&mut self) {
        if let Err(e) = open::that(&self.paths.data_dir) {
            self.toast(&format!("Couldn't open the folder: {e}"));
        }
    }

    /// Seconds for a skip button press: negative is back.
    pub(super) fn skip_secs(&self, dir: i32) -> i32 {
        if dir < 0 {
            -self.settings.skip_back_secs
        } else {
            self.settings.skip_forward_secs
        }
    }
}

pub(super) fn wire(st: &AppState) {
    st.on_set_flag(|k, v| {
        with_app(|a| a.set_flag(&k, v));
    });
    st.on_reset_settings(|| {
        with_app(|a| a.reset_settings());
    });
    st.on_set_choice(|k, i| {
        with_app(|a| a.set_choice(&k, i));
    });
    st.on_set_text(|k, v| {
        with_app(|a| a.set_text(&k, &v));
    });
    st.on_open_data_dir(|| {
        with_app(|a| a.open_data_dir());
    });
}
