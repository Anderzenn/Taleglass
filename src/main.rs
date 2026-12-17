// Hide the console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audible;
mod config;
#[cfg(target_os = "linux")]
mod desktop;
mod instance;
mod library;
mod media_keys;
mod player;
mod tray;
mod update;
mod updater;
mod util;

use anyhow::Result;
use slint::ComponentHandle;
use std::time::Duration;

slint::include_modules!();

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("taleglass=info")).init();

    // Started by an update to install the new version (see updater.rs).
    if let Some(job) = updater::Job::from_args() {
        return updater::run(job);
    }

    let paths = config::Paths::new()?;
    if instance::signal_running(&paths.data_dir) {
        log::info!("Taleglass is already running; showing that window instead");
        return Ok(());
    }
    let ffmpeg_ok = library::probe::ffmpeg_available();
    if !ffmpeg_ok {
        log::warn!("ffmpeg/ffprobe not found on PATH");
    }

    let main = MainWindow::new()?;
    let compact = CompactWindow::new()?;

    // Lets docks and task bars match the windows to taleglass.desktop, and so show the right icon.
    #[cfg(target_os = "linux")]
    {
        // Only on Wayland: on X11 the window class already defaults to the program's name.
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            if let Err(e) = slint::set_xdg_app_id(desktop::APP_ID) {
                log::warn!("couldn't set the app id: {e}");
            }
        }
        std::thread::spawn(desktop::integrate);
    }

    // Debug builds can borrow another system's look, for checking it: TALEGLASS_LOOK=windows|macos.
    let look = if cfg!(debug_assertions) { std::env::var("TALEGLASS_LOOK").unwrap_or_default() } else { String::new() };
    let platform = if look == "macos" {
        OsKind::Macos
    } else if look == "windows" {
        OsKind::Windows
    } else if cfg!(target_os = "macos") {
        OsKind::Macos
    } else if cfg!(target_os = "windows") {
        OsKind::Windows
    } else {
        OsKind::Linux
    };
    // Draw our own title bar unless asked not to.
    let custom_chrome = std::env::var("TALEGLASS_SYSTEM_TITLEBAR").map(|v| v.is_empty() || v == "0").unwrap_or(true);
    for theme in [main.global::<Theme>(), compact.global::<Theme>()] {
        theme.set_platform(platform);
    }
    for st in [main.global::<AppState>(), compact.global::<AppState>()] {
        st.set_custom_chrome(custom_chrome);
    }

    main.window().on_close_requested(|| {
        // Either hides to the tray or quits.
        app::with_app(|a| a.close_main());
        slint::CloseRequestResponse::HideWindow
    });
    compact.window().on_close_requested(|| {
        app::with_app(|a| a.close_compact_window());
        slint::CloseRequestResponse::HideWindow
    });

    let data_dir = paths.data_dir.clone();
    app::App::install(main.clone_strong(), compact.clone_strong(), paths, ffmpeg_ok)?;
    let listener = instance::listen(&data_dir, app::App::show_for_other_copy);
    app::with_app(|a| a.set_instance(listener));

    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(250), || {
        app::with_app(|a| a.tick());
    });

    let hidden = app::with_app(|a| a.start_hidden()).unwrap_or(false);
    if hidden {
        app::with_app(|a| a.note_hidden_start());
    } else {
        main.show()?;
    }
    // Some window managers (and none at all) start at the minimum size; ask for the real one.
    let weak = main.as_weak();
    slint::Timer::single_shot(Duration::from_millis(50), move || {
        if let Some(w) = weak.upgrade() {
            if !hidden {
                w.window().set_size(slint::LogicalSize::new(1360.0, 880.0));
            }
        }
        app::with_app(|a| a.attach_platform());
    });
    slint::run_event_loop_until_quit()?;
    app::with_app(|a| a.shutdown());
    Ok(())
}
