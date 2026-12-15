//! Icon in the system tray (StatusNotifierItem, as used by KDE, Cinnamon, XFCE, Budgie and
//! GNOME with the AppIndicator extension).

/// What the tray menu asks the app to do.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum TrayCommand {
    ToggleWindow,
    ShowWindow,
    TogglePlay,
    PrevChapter,
    NextChapter,
    MiniPlayer,
    Quit,
}

/// What the tray shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrayState {
    pub has_book: bool,
    pub playing: bool,
    pub title: String,
    pub chapter: String,
    pub window_visible: bool,
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{TrayCommand, TrayState};
    use ksni::blocking::TrayMethods;
    use ksni::menu::{MenuItem, StandardItem};
    use std::sync::Arc;

    type Sender = Arc<dyn Fn(TrayCommand) + Send + Sync>;

    struct Item {
        state: TrayState,
        icons: Vec<ksni::Icon>,
        send: Sender,
    }

    fn entry(label: &str, icon: &str, enabled: bool, cmd: TrayCommand) -> MenuItem<Item> {
        StandardItem {
            label: label.into(),
            icon_name: icon.into(),
            enabled,
            activate: Box::new(move |t: &mut Item| (t.send)(cmd)),
            ..Default::default()
        }
        .into()
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "taleglass".into()
        }
        fn title(&self) -> String {
            "Taleglass".into()
        }
        fn category(&self) -> ksni::Category {
            ksni::Category::ApplicationStatus
        }
        fn icon_name(&self) -> String {
            // Used if the desktop has the icon installed; the pixmap below otherwise.
            "taleglass".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.icons.clone()
        }
        fn tool_tip(&self) -> ksni::ToolTip {
            let s = &self.state;
            let description = if s.has_book {
                let what = if s.playing { "Playing" } else { "Paused" };
                if s.chapter.is_empty() {
                    format!("{what}: {}", s.title)
                } else {
                    format!("{what}: {}\n{}", s.title, s.chapter)
                }
            } else {
                String::new()
            };
            ksni::ToolTip { title: "Taleglass".into(), description, ..Default::default() }
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            (self.send)(TrayCommand::ToggleWindow);
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            let s = &self.state;
            let mut items = Vec::new();
            if s.has_book {
                let label =
                    if s.chapter.is_empty() { s.title.clone() } else { format!("{} · {}", s.title, s.chapter) };
                items.push(StandardItem { label, enabled: false, ..Default::default() }.into());
                items.push(MenuItem::Separator);
            }
            let (play_label, play_icon) =
                if s.playing { ("Pause", "media-playback-pause") } else { ("Play", "media-playback-start") };
            items.push(entry(play_label, play_icon, s.has_book, TrayCommand::TogglePlay));
            items.push(entry("Previous chapter", "media-skip-backward", s.has_book, TrayCommand::PrevChapter));
            items.push(entry("Next chapter", "media-skip-forward", s.has_book, TrayCommand::NextChapter));
            items.push(MenuItem::Separator);
            if s.window_visible {
                items.push(entry("Hide window", "", true, TrayCommand::ToggleWindow));
            } else {
                items.push(entry("Show Taleglass", "", true, TrayCommand::ShowWindow));
            }
            items.push(entry("Mini player", "", s.has_book, TrayCommand::MiniPlayer));
            items.push(MenuItem::Separator);
            items.push(entry("Quit", "application-exit", true, TrayCommand::Quit));
            items
        }
    }

    /// The app icon as ARGB pixmaps in a couple of sizes.
    fn icons() -> Vec<ksni::Icon> {
        let Ok(img) = image::load_from_memory(include_bytes!("../assets/taleglass.png")) else {
            return Vec::new();
        };
        [22u32, 32, 48, 64]
            .iter()
            .map(|&size| {
                let rgba = img.resize_exact(size, size, image::imageops::FilterType::Lanczos3).to_rgba8();
                let mut data = rgba.into_raw();
                // RGBA → ARGB
                for px in data.chunks_exact_mut(4) {
                    px.rotate_right(1);
                }
                ksni::Icon { width: size as i32, height: size as i32, data }
            })
            .collect()
    }

    pub struct Tray {
        handle: ksni::blocking::Handle<Item>,
        last: TrayState,
    }

    impl Tray {
        pub fn start(send: impl Fn(TrayCommand) + Send + Sync + 'static) -> Option<Tray> {
            let item = Item { state: TrayState::default(), icons: icons(), send: Arc::new(send) };
            match item.spawn() {
                Ok(handle) => Some(Tray { handle, last: TrayState::default() }),
                Err(e) => {
                    log::info!("no system tray: {e}");
                    None
                }
            }
        }

        pub fn set(&mut self, state: TrayState) {
            if state == self.last {
                return;
            }
            self.last = state.clone();
            self.handle.update(move |t: &mut Item| t.state = state);
        }

        pub fn stop(&self) {
            let _ = self.handle.shutdown();
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::{TrayCommand, TrayState};

    pub struct Tray;

    impl Tray {
        pub fn start(_send: impl Fn(TrayCommand) + Send + Sync + 'static) -> Option<Tray> {
            None
        }
        pub fn set(&mut self, _state: TrayState) {}
        pub fn stop(&self) {}
    }
}

pub use imp::Tray;
