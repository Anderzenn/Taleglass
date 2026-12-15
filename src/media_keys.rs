//! System media controls: MPRIS on Linux, Now Playing on macOS, SMTC on Windows.

use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::time::Duration;

pub struct MediaKeys {
    controls: MediaControls,
}

pub enum MediaCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    SeekBy(i64),
    SetPosition(i64),
    Raise,
    Quit,
}

impl MediaKeys {
    /// `hwnd` is only needed on Windows.
    pub fn new(
        hwnd: Option<*mut std::ffi::c_void>,
        on_command: impl Fn(MediaCommand) + Send + 'static,
    ) -> Option<MediaKeys> {
        #[cfg(all(unix, not(target_os = "macos")))]
        if !session_bus_available() {
            log::info!("no D-Bus session bus, so no media key support");
            return None;
        }
        #[cfg(windows)]
        if hwnd.is_none() {
            log::warn!("no window handle, so no media key support");
            return None;
        }
        let config = PlatformConfig { dbus_name: "taleglass", display_name: "Taleglass", hwnd };
        let mut controls = match MediaControls::new(config) {
            Ok(c) => c,
            Err(e) => {
                log::warn!("media controls unavailable: {e:?}");
                return None;
            }
        };
        let attached = controls.attach(move |event| {
            let cmd = match event {
                MediaControlEvent::Play => MediaCommand::Play,
                MediaControlEvent::Pause => MediaCommand::Pause,
                MediaControlEvent::Toggle => MediaCommand::Toggle,
                MediaControlEvent::Next => MediaCommand::Next,
                MediaControlEvent::Previous => MediaCommand::Previous,
                MediaControlEvent::Stop => MediaCommand::Stop,
                MediaControlEvent::Seek(dir) => MediaCommand::SeekBy(match dir {
                    souvlaki::SeekDirection::Forward => 30_000,
                    souvlaki::SeekDirection::Backward => -15_000,
                }),
                MediaControlEvent::SeekBy(dir, d) => {
                    let ms = d.as_millis() as i64;
                    MediaCommand::SeekBy(match dir {
                        souvlaki::SeekDirection::Forward => ms,
                        souvlaki::SeekDirection::Backward => -ms,
                    })
                }
                MediaControlEvent::SetPosition(MediaPosition(d)) => MediaCommand::SetPosition(d.as_millis() as i64),
                MediaControlEvent::Raise => MediaCommand::Raise,
                MediaControlEvent::Quit => MediaCommand::Quit,
                _ => return,
            };
            on_command(cmd);
        });
        if let Err(e) = attached {
            log::warn!("media controls unavailable: {e:?}");
            return None;
        }
        Some(MediaKeys { controls })
    }

    pub fn set_book(&mut self, title: &str, author: &str, chapter: &str, cover: Option<&str>, duration_ms: i64) {
        let cover_url = cover.map(|p| format!("file://{p}"));
        let _ = self.controls.set_metadata(MediaMetadata {
            title: Some(title),
            artist: Some(author),
            album: Some(chapter),
            cover_url: cover_url.as_deref(),
            duration: Some(Duration::from_millis(duration_ms.max(0) as u64)),
        });
    }

    pub fn set_state(&mut self, playing: bool, position_ms: i64) {
        let progress = Some(MediaPosition(Duration::from_millis(position_ms.max(0) as u64)));
        let _ = self.controls.set_playback(if playing {
            MediaPlayback::Playing { progress }
        } else {
            MediaPlayback::Paused { progress }
        });
    }

    pub fn clear(&mut self) {
        let _ = self.controls.set_playback(MediaPlayback::Stopped);
    }
}

/// The MPRIS backend gives up noisily without a session bus (for example over SSH).
#[cfg(all(unix, not(target_os = "macos")))]
fn session_bus_available() -> bool {
    if let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        return match addr.strip_prefix("unix:path=") {
            Some(path) => std::path::Path::new(path.split(',').next().unwrap_or(path)).exists(),
            None => !addr.is_empty(),
        };
    }
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    !runtime.is_empty() && std::path::Path::new(&runtime).join("bus").exists()
}
