//! The helper that finishes an update on Windows and macOS, where the new version can only be
//! put in place once Taleglass has quit. Taleglass starts a copy of itself with
//! `--finish-update`; that copy shows a small window while it waits for Taleglass to close,
//! runs the installer, and then starts the new version.

use anyhow::{bail, Context, Result};
use slint::ComponentHandle;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::{OsKind, Theme, UpdateWindow};

pub const FLAG: &str = "--finish-update";
/// Where the splash was, so the helper's window opens in the same place ("x,y", physical pixels).
pub const POSITION_VAR: &str = "TALEGLASS_SPLASH_AT";
/// The theme the app was using, so the splash matches it.
pub const THEME_VAR: &str = "TALEGLASS_THEME";

#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    /// Run the Inno Setup installer `file` over the install in `target`.
    Windows,
    /// Swap the app bundle `target` for the one in the disk image `file`.
    Macos,
    /// Debug builds only: pretend to install, for trying the window out.
    Test,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub mode: Mode,
    pub version: String,
    /// Taleglass's process id, to wait for.
    pub pid: u32,
    pub relaunch: bool,
    pub file: PathBuf,
    pub target: PathBuf,
}

impl Job {
    pub fn to_args(&self) -> Vec<String> {
        let mode = match self.mode {
            Mode::Windows => "windows",
            Mode::Macos => "macos",
            Mode::Test => "test",
        };
        vec![
            FLAG.into(),
            mode.into(),
            self.version.clone(),
            self.pid.to_string(),
            if self.relaunch { "1" } else { "0" }.into(),
            self.file.display().to_string(),
            self.target.display().to_string(),
        ]
    }

    /// The job, when this process was started as the helper.
    pub fn from_args() -> Option<Job> {
        let a: Vec<String> = std::env::args().collect();
        if a.get(1).map(String::as_str) != Some(FLAG) || a.len() < 8 {
            return None;
        }
        let mode = match a[2].as_str() {
            "windows" => Mode::Windows,
            "macos" => Mode::Macos,
            "test" if cfg!(debug_assertions) => Mode::Test,
            _ => return None,
        };
        Some(Job {
            mode,
            version: a[3].clone(),
            pid: a[4].parse().ok()?,
            relaunch: a[5] == "1",
            file: PathBuf::from(&a[6]),
            target: PathBuf::from(&a[7]),
        })
    }
}

/// Show the window and do the job. Returns when it's done.
pub fn run(job: Job) -> Result<()> {
    let w = UpdateWindow::new()?;
    w.global::<Theme>().set_platform(if cfg!(target_os = "macos") {
        OsKind::Macos
    } else if cfg!(windows) {
        OsKind::Windows
    } else {
        OsKind::Linux
    });
    w.global::<Theme>().set_mode(std::env::var(THEME_VAR).ok().and_then(|v| v.parse().ok()).unwrap_or(0));
    w.window().on_close_requested(|| slint::CloseRequestResponse::KeepWindowShown);
    w.set_heading(format!("Updating to {}", job.version).into());
    w.set_status("Waiting for Taleglass to close…".into());
    w.set_progress(-1.0);
    if let Some((x, y)) = std::env::var(POSITION_VAR).ok().and_then(|v| {
        let (x, y) = v.split_once(',')?;
        Some((x.parse().ok()?, y.parse().ok()?))
    }) {
        w.window().set_position(slint::PhysicalPosition::new(x, y));
    }
    w.show()?;

    let weak = w.as_weak();
    thread::spawn(move || {
        let say = |status: String, failed: bool| {
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = weak.upgrade() {
                    w.set_status(status.into());
                    w.set_failed(failed);
                }
            });
        };
        wait_for_exit(&job);
        say(format!("Installing Taleglass {}…", job.version), false);
        let started = Instant::now();
        let result = install(&job);
        // Long enough to read, even when the install was quick.
        thread::sleep(Duration::from_millis(900).saturating_sub(started.elapsed()));
        match &result {
            Ok(()) if job.relaunch => say(format!("Starting Taleglass {}…", job.version), false),
            Ok(()) => say(format!("Taleglass {} is installed.", job.version), false),
            Err(e) => {
                log::warn!("update failed: {e:#}");
                say(format!("The update didn't install: {e}"), true);
            }
        }
        if job.relaunch {
            relaunch(&job);
        }
        thread::sleep(if result.is_ok() { Duration::from_millis(1500) } else { Duration::from_secs(5) });
        let _ = std::fs::remove_file(&job.file);
        let _ = slint::invoke_from_event_loop(|| {
            let _ = slint::quit_event_loop();
        });
    });
    slint::run_event_loop_until_quit()?;
    Ok(())
}

/// Wait (up to a minute) until Taleglass has exited.
fn wait_for_exit(job: &Job) {
    let until = Instant::now() + Duration::from_secs(60);
    while Instant::now() < until {
        let running = match job.mode {
            // A program that's running can't be opened for writing on Windows.
            Mode::Windows => std::fs::OpenOptions::new().append(true).open(job.target.join("taleglass.exe")).is_err(),
            _ => Command::new("kill").args(["-0", &job.pid.to_string()]).status().is_ok_and(|s| s.success()),
        };
        if !running {
            break;
        }
        thread::sleep(Duration::from_millis(250));
    }
    thread::sleep(Duration::from_millis(300));
}

fn install(job: &Job) -> Result<()> {
    match job.mode {
        Mode::Windows => {
            // Ask for admin rights only when the install is somewhere that needs them
            // (Program Files). Without this, Setup decides for itself.
            let probe = job.target.join(".taleglass-update-check");
            let per_user = std::fs::write(&probe, b"").is_ok();
            let _ = std::fs::remove_file(&probe);
            let status = Command::new(&job.file)
                .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS"])
                .arg(if per_user { "/CURRENTUSER" } else { "/ALLUSERS" })
                .status()
                .context("couldn't start the installer")?;
            if !status.success() {
                bail!("the installer stopped ({})", status.code().map_or("cancelled".into(), |c| format!("code {c}")));
            }
            Ok(())
        }
        Mode::Macos => install_mac(job),
        Mode::Test => {
            thread::sleep(Duration::from_secs(3));
            if std::env::var_os("TALEGLASS_UPDATE_FAIL").is_some() {
                bail!("the installer stopped (code 1)");
            }
            Ok(())
        }
    }
}

fn install_mac(job: &Job) -> Result<()> {
    let mnt = std::env::temp_dir().join(format!("taleglass-update-{}", std::process::id()));
    std::fs::create_dir_all(&mnt)?;
    let ok = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mnt)
        .arg(&job.file)
        .status()?
        .success();
    if !ok {
        let _ = std::fs::remove_dir(&mnt);
        bail!("couldn't open the disk image");
    }
    let app = &job.target;
    let old = app.with_extension("app.old");
    let _ = std::fs::remove_dir_all(&old);
    let result = (|| -> Result<()> {
        std::fs::rename(app, &old).context("couldn't move the old version aside")?;
        let copied = Command::new("ditto").arg(mnt.join("Taleglass.app")).arg(app).status()?.success();
        if !copied {
            let _ = std::fs::remove_dir_all(app);
            std::fs::rename(&old, app)?;
            bail!("couldn't copy the new version");
        }
        let _ = std::fs::remove_dir_all(&old);
        Ok(())
    })();
    let _ = Command::new("hdiutil").arg("detach").arg(&mnt).status();
    let _ = std::fs::remove_dir(&mnt);
    result
}

fn relaunch(job: &Job) {
    let r = match job.mode {
        Mode::Windows => Command::new(job.target.join("taleglass.exe")).current_dir(&job.target).spawn().map(drop),
        Mode::Macos => Command::new("open").arg(&job.target).spawn().map(drop),
        Mode::Test => Ok(()),
    };
    if let Err(e) = r {
        log::warn!("couldn't start Taleglass again: {e}");
    }
}
