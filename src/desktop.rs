//! Linux desktop integration. Docks, task bars and app switchers find a window's icon by
//! matching its app id ("taleglass") to a `taleglass.desktop` file. The tarball's install.sh
//! puts one in place, but an AppImage has nobody to do that, so it does it itself here.

use std::fs;
use std::path::{Path, PathBuf};

pub const APP_ID: &str = "taleglass";

const ENTRY: &str = include_str!("../packaging/taleglass.desktop");
const ICON_PNG: &[u8] = include_bytes!("../assets/taleglass.png");
const ICON_SVG: &[u8] = include_bytes!("../assets/taleglass.svg");
/// Marks the entries Taleglass wrote, so it only ever changes its own.
const MARK: &str = "X-Taleglass-Written-By-App=true";

/// Adds the app menu entry and icon for this copy of Taleglass, if it needs them.
pub fn integrate() {
    let Some(data_home) = directories::BaseDirs::new().map(|d| d.data_dir().to_path_buf()) else {
        return;
    };
    // An AppImage tells us where it is. Anything else only gets an entry when there's none at all.
    let exe = match std::env::var_os("APPIMAGE") {
        Some(p) => PathBuf::from(p),
        None if cfg!(debug_assertions) => return,
        None => {
            if installed_anywhere(&data_home) {
                return;
            }
            match std::env::current_exe() {
                Ok(p) => p,
                Err(_) => return,
            }
        }
    };
    if let Err(e) = write(&data_home, &exe) {
        log::warn!("couldn't add Taleglass to the app menu: {e}");
    }
}

fn installed_anywhere(data_home: &Path) -> bool {
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    std::iter::once(data_home.to_path_buf())
        .chain(system.split(':').filter(|s| !s.is_empty()).map(PathBuf::from))
        .any(|d| d.join("applications/taleglass.desktop").exists())
}

fn write(data_home: &Path, exe: &Path) -> std::io::Result<()> {
    let file = data_home.join("applications/taleglass.desktop");
    let entry = entry_for(exe);
    match fs::read_to_string(&file) {
        // Someone else's entry (from install.sh, a package or by hand): leave it alone.
        Ok(old) if !old.contains(MARK) => return Ok(()),
        Ok(old) if old == entry => {}
        _ => {
            fs::create_dir_all(file.parent().unwrap())?;
            fs::write(&file, entry)?;
            log::info!("added Taleglass to the app menu ({})", file.display());
        }
    }
    let icons = data_home.join("icons/hicolor");
    put(&icons.join("256x256/apps/taleglass.png"), ICON_PNG)?;
    put(&icons.join("scalable/apps/taleglass.svg"), ICON_SVG)?;
    Ok(())
}

fn put(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, bytes)
}

fn entry_for(exe: &Path) -> String {
    let mut out = String::new();
    for line in ENTRY.lines() {
        if line.starts_with("Exec=") {
            out.push_str(&format!("Exec={}\n", quote(&exe.to_string_lossy())));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str(MARK);
    out.push('\n');
    out
}

/// Quotes a path for the Exec line of a desktop entry.
fn quote(path: &str) -> String {
    let mut s = String::from("\"");
    for c in path.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('"');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_an_entry_for_the_appimage() {
        let e = entry_for(Path::new("/home/me/Apps/Tale glass $1.AppImage"));
        assert!(e.contains("Exec=\"/home/me/Apps/Tale glass \\$1.AppImage\"\n"));
        assert!(e.contains("Icon=taleglass\n"));
        assert!(e.contains("StartupWMClass=taleglass\n"));
        assert!(e.ends_with(&format!("{MARK}\n")));
    }

    #[test]
    fn leaves_other_entries_alone() {
        let dir = std::env::temp_dir().join(format!("taleglass-desktop-{}", std::process::id()));
        let file = dir.join("applications/taleglass.desktop");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "[Desktop Entry]\nExec=/opt/taleglass\n").unwrap();
        write(&dir, Path::new("/x/Taleglass.AppImage")).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "[Desktop Entry]\nExec=/opt/taleglass\n");

        fs::remove_file(&file).unwrap();
        write(&dir, Path::new("/x/Taleglass.AppImage")).unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains("Exec=\"/x/Taleglass.AppImage\""));
        write(&dir, Path::new("/y/Taleglass.AppImage")).unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains("Exec=\"/y/Taleglass.AppImage\""));
        assert!(dir.join("icons/hicolor/256x256/apps/taleglass.png").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
