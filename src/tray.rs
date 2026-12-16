//! Icon in the system tray. On Linux it's a StatusNotifierItem (KDE, Cinnamon, XFCE, Budgie and
//! GNOME with the AppIndicator extension); on Windows the notification area; on macOS the menu bar.

/// What the tray menu asks the app to do.
#[derive(Clone, Copy, Debug)]
pub enum TrayCommand {
    ToggleWindow,
    ShowWindow,
    TogglePlay,
    PrevChapter,
    NextChapter,
    MiniPlayer,
    /// Install the update that's waiting (or restart into it).
    Update,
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
    /// Menu entry for a waiting update, like "Update to 0.6.0". Empty when there's none.
    pub update: String,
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
            // No name, only the picture below. Some trays (Quickshell, which DMS and others are
            // built on) use the name whenever there is one and show a "missing" icon if the
            // theme doesn't have it, instead of falling back to the picture.
            String::new()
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
            if !s.update.is_empty() {
                items.push(entry(&s.update, "system-software-update", true, TrayCommand::Update));
            }
            items.push(entry("Quit", "application-exit", true, TrayCommand::Quit));
            items
        }
    }

    /// The app icon as ARGB pixmaps in a couple of sizes.
    fn icons() -> Vec<ksni::Icon> {
        let Ok(img) = image::load_from_memory(include_bytes!("../assets/taleglass.png")) else {
            return Vec::new();
        };
        [16u32, 22, 24, 32, 48, 64, 128]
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

#[cfg(any(windows, target_os = "macos"))]
mod imp {
    //! Windows notification area and the macOS menu bar, through the tray-icon crate.
    use super::{TrayCommand, TrayState};
    use std::sync::Arc;
    use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct Tray {
        icon: TrayIcon,
        now: MenuItem,
        play: MenuItem,
        prev: MenuItem,
        next: MenuItem,
        window: MenuItem,
        mini: MenuItem,
        update: MenuItem,
        menu: Menu,
        quit_sep: PredefinedMenuItem,
        last: TrayState,
    }

    fn load_icon() -> Option<Icon> {
        let img = image::load_from_memory(include_bytes!("../assets/taleglass.png")).ok()?.into_rgba8();
        let size = if cfg!(target_os = "macos") { 44 } else { 32 };
        let img = image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3);
        Icon::from_rgba(img.into_raw(), size, size).ok()
    }

    impl Tray {
        /// Must be called on the main thread once the event loop runs (macOS needs that).
        pub fn start(send: impl Fn(TrayCommand) + Send + Sync + 'static) -> Option<Tray> {
            let send: Arc<dyn Fn(TrayCommand) + Send + Sync> = Arc::new(send);
            let now = MenuItem::new("Nothing playing", false, None);
            let play = MenuItem::new("Play", false, None);
            let prev = MenuItem::new("Previous chapter", false, None);
            let next = MenuItem::new("Next chapter", false, None);
            let window = MenuItem::new("Hide window", true, None);
            let mini = MenuItem::new("Mini player", false, None);
            let update = MenuItem::new("Update", true, None);
            let quit = MenuItem::new("Quit Taleglass", true, None);
            let menu = Menu::new();
            let sep = PredefinedMenuItem::separator();
            let sep2 = PredefinedMenuItem::separator();
            let sep3 = PredefinedMenuItem::separator();
            if let Err(e) = menu.append_items(&[&now, &sep, &play, &prev, &next, &sep2, &window, &mini, &sep3, &quit]) {
                log::info!("no system tray: {e}");
                return None;
            }

            let ids: Vec<(MenuId, TrayCommand)> = vec![
                (play.id().clone(), TrayCommand::TogglePlay),
                (prev.id().clone(), TrayCommand::PrevChapter),
                (next.id().clone(), TrayCommand::NextChapter),
                (window.id().clone(), TrayCommand::ToggleWindow),
                (mini.id().clone(), TrayCommand::MiniPlayer),
                (update.id().clone(), TrayCommand::Update),
                (quit.id().clone(), TrayCommand::Quit),
            ];
            let on_menu = send.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
                if let Some((_, cmd)) = ids.iter().find(|(id, _)| *id == e.id) {
                    on_menu(*cmd);
                }
            })));
            // Clicking the icon itself brings the window back (the menu opens on right-click).
            let on_click = send.clone();
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    on_click(TrayCommand::ShowWindow);
                }
            }));

            let mut builder = TrayIconBuilder::new()
                .with_id("taleglass")
                .with_menu(Box::new(menu.clone()))
                .with_tooltip("Taleglass")
                .with_menu_on_left_click(cfg!(target_os = "macos"));
            if let Some(icon) = load_icon() {
                builder = builder.with_icon(icon);
            }
            match builder.build() {
                Ok(icon) => Some(Tray {
                    icon,
                    now,
                    play,
                    prev,
                    next,
                    window,
                    mini,
                    update,
                    menu,
                    quit_sep: sep3,
                    last: TrayState::default(),
                }),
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
            self.now.set_text(if state.has_book { state.title.as_str() } else { "Nothing playing" });
            self.play.set_text(if state.playing { "Pause" } else { "Play" });
            self.play.set_enabled(state.has_book);
            self.prev.set_enabled(state.has_book);
            self.next.set_enabled(state.has_book);
            self.mini.set_enabled(state.has_book);
            self.window.set_text(if state.window_visible { "Hide window" } else { "Show Taleglass" });
            if state.update != self.last.update {
                // The entry sits right above Quit, and only while there's an update.
                let _ = self.menu.remove(&self.update);
                if !state.update.is_empty() {
                    self.update.set_text(&state.update);
                    let at = self.menu.items().iter().position(|i| i.id() == self.quit_sep.id()).map_or(0, |p| p + 1);
                    let _ = self.menu.insert(&self.update, at);
                }
            }
            let tip = if state.has_book {
                format!("{}: {}\n{}", if state.playing { "Playing" } else { "Paused" }, state.title, state.chapter)
            } else {
                "Taleglass".to_string()
            };
            let _ = self.icon.set_tooltip(Some(tip));
            self.last = state;
        }

        pub fn stop(&self) {
            let _ = self.icon.set_visible(false);
        }
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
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
