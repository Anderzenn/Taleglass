//! Checking for, downloading and installing new versions (see `crate::update`).

use slint::ComponentHandle;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::{post, with_app, App};
use crate::update::{self, Kind, Release};
use crate::AppState;

/// How often to look for a new version while Taleglass stays open.
const EVERY: Duration = Duration::from_secs(60 * 60);
/// How soon to try again after a check failed (offline, GitHub down).
const RETRY: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, Default)]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    UpToDate,
    /// A newer version is out. Downloading it is up to the person (or it can't be installed from here).
    Available(Release),
    Downloading(Release, f32),
    /// Downloaded (and, for AppImage/tarball installs, already in place).
    Ready(Release, PathBuf),
    Failed(String),
}

pub struct Updates {
    pub kind: Kind,
    pub phase: Phase,
    pub last_check: Option<Instant>,
    pub restart: bool,
    cancel: Arc<AtomicBool>,
}

impl Default for Updates {
    fn default() -> Self {
        Updates { kind: Kind::detect(), phase: Phase::Idle, last_check: None, restart: false, cancel: Arc::default() }
    }
}

impl App {
    /// Called from `tick`: the first check comes shortly after starting, then every hour.
    /// An update that was found but not installed is checked again too, in case there's a newer one.
    pub(super) fn tick_updates(&mut self) {
        if !self.settings.check_updates {
            return;
        }
        let wait = match self.updates.phase {
            Phase::Idle | Phase::UpToDate | Phase::Available(_) => EVERY,
            Phase::Failed(_) => RETRY,
            _ => return,
        };
        let due = match self.updates.last_check {
            None => self.started_at.elapsed() > Duration::from_secs(20),
            Some(t) => t.elapsed() > wait,
        };
        if due {
            self.check_for_update(false);
        }
    }

    pub(super) fn check_for_update(&mut self, by_hand: bool) {
        if matches!(self.updates.phase, Phase::Checking | Phase::Downloading(..) | Phase::Ready(..)) {
            return;
        }
        self.updates.last_check = Some(Instant::now());
        // Keep showing a found update while looking again in the background.
        if by_hand || !matches!(self.updates.phase, Phase::Available(_)) {
            self.updates.phase = Phase::Checking;
            self.show_update();
        }
        let kind = self.updates.kind.clone();
        thread::spawn(move || {
            let result = update::check(&kind);
            post(move |a| a.update_checked(result, by_hand));
        });
    }

    fn update_checked(&mut self, result: anyhow::Result<Option<Release>>, by_hand: bool) {
        let known = match &self.updates.phase {
            Phase::Available(r) => Some(r.version.clone()),
            _ => None,
        };
        match result {
            Ok(None) => self.updates.phase = Phase::UpToDate,
            Ok(Some(r)) => {
                log::info!("Taleglass {} is available", r.version);
                let can = self.updates.kind.can_install() && r.asset.is_some();
                if can && self.settings.auto_update {
                    self.updates.phase = Phase::Available(r);
                    self.download_update();
                    return;
                }
                if !by_hand && known.as_deref() != Some(r.version.as_str()) {
                    self.toast(&format!("Taleglass {} is out.", r.version));
                }
                self.updates.phase = Phase::Available(r);
            }
            Err(_) if known.is_some() && !by_hand => {}
            Err(e) => {
                log::warn!("update check failed: {e:#}");
                self.updates.phase = Phase::Failed(if by_hand {
                    "Couldn't check for updates. Are you online?".into()
                } else {
                    String::new()
                });
            }
        }
        self.show_update();
    }

    /// Download the available update (or, when it can't be installed from here, open the releases page).
    pub(super) fn download_update(&mut self) {
        let Phase::Available(r) = self.updates.phase.clone() else { return };
        let Some(asset) = r.asset.clone().filter(|_| self.updates.kind.can_install()) else {
            let _ = open::that(&r.page);
            return;
        };
        self.updates.phase = Phase::Downloading(r.clone(), 0.0);
        self.show_update();
        let dir = self.paths.cache_dir.join("update");
        let kind = self.updates.kind.clone();
        let cancel = self.updates.cancel.clone();
        thread::spawn(move || {
            let mut last = Instant::now();
            let result = update::download(&asset, &dir, &cancel, |p| {
                if last.elapsed() > Duration::from_millis(200) {
                    last = Instant::now();
                    post(move |a| {
                        if let Phase::Downloading(_, f) = &mut a.updates.phase {
                            *f = p;
                        }
                        a.show_update();
                    });
                }
            })
            .and_then(|file| {
                if kind.applies_while_running() {
                    update::apply_now(&kind, &file)?;
                }
                Ok(file)
            });
            post(move |a| a.update_downloaded(r, result));
        });
    }

    fn update_downloaded(&mut self, r: Release, result: anyhow::Result<PathBuf>) {
        match result {
            Ok(file) => {
                self.toast(&format!("Taleglass {} is ready. Restart to use it.", r.version));
                self.updates.phase = Phase::Ready(r, file);
            }
            Err(e) => {
                log::warn!("update failed: {e:#}");
                self.updates.phase = Phase::Failed(format!("The update didn't install: {e}"));
            }
        }
        self.show_update();
    }

    /// The tray menu's entry for a waiting update, or "" when there's nothing to do.
    pub(super) fn update_menu_label(&self) -> String {
        match &self.updates.phase {
            Phase::Available(r) if self.updates.kind.can_install() && r.asset.is_some() => {
                format!("Update to {}", r.version)
            }
            Phase::Available(r) => format!("Get Taleglass {}", r.version),
            Phase::Ready(..) => "Restart to update".into(),
            _ => String::new(),
        }
    }

    pub(super) fn update_from_tray(&mut self) {
        match self.updates.phase {
            Phase::Ready(..) => self.restart_to_update(),
            Phase::Available(_) => {
                self.show_main();
                self.download_update();
            }
            _ => {}
        }
    }

    fn restart_to_update(&mut self) {
        if matches!(self.updates.phase, Phase::Ready(..)) {
            self.updates.restart = true;
            self.quit();
        }
    }

    /// Run at exit: finish an update that's waiting, and start the new version if asked.
    pub(super) fn finish_update(&mut self) {
        let Phase::Ready(_, file) = &self.updates.phase else { return };
        let kind = &self.updates.kind;
        if kind.applies_while_running() {
            if self.updates.restart {
                update::relaunch(kind);
            }
        } else if let Err(e) = update::apply_on_exit(kind, file, self.updates.restart) {
            log::warn!("couldn't install the update: {e:#}");
        }
    }

    pub(super) fn show_update(&self) {
        let u = &self.updates;
        let (phase, text, progress, version) = match &u.phase {
            Phase::Idle => (0, String::new(), 0.0, String::new()),
            Phase::Checking => (1, "Checking for updates…".to_string(), 0.0, String::new()),
            Phase::UpToDate => (2, "You have the latest version.".into(), 0.0, String::new()),
            Phase::Available(r) => (
                3,
                if u.kind.can_install() && r.asset.is_some() {
                    format!("Version {} is available.", r.version)
                } else {
                    format!(
                        "Version {} is available. This copy can't update itself; get it from the releases page.",
                        r.version
                    )
                },
                0.0,
                r.version.clone(),
            ),
            Phase::Downloading(r, p) => {
                (4, format!("Downloading {}… {:.0}%", r.version, p * 100.0), *p, r.version.clone())
            }
            Phase::Ready(r, _) => (
                5,
                if u.kind.applies_while_running() {
                    format!("Version {} is installed. Restart to start using it.", r.version)
                } else {
                    format!("Version {} is downloaded. It installs when you restart or quit Taleglass.", r.version)
                },
                1.0,
                r.version.clone(),
            ),
            Phase::Failed(m) => (6, m.clone(), 0.0, String::new()),
        };
        let can_install = u.kind.can_install();
        for st in [self.state(), self.compact.global::<AppState>()] {
            st.set_update_phase(phase);
            st.set_update_text(text.clone().into());
            st.set_update_progress(progress);
            st.set_update_version(version.clone().into());
            st.set_update_can_install(can_install);
        }
    }
}

pub(super) fn wire(st: &AppState) {
    st.on_check_update(|| {
        with_app(|a| a.check_for_update(true));
    });
    st.on_get_update(|| {
        with_app(|a| a.download_update());
    });
    st.on_restart_to_update(|| {
        with_app(|a| a.restart_to_update());
    });
}
