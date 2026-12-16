//! Small helpers: time formatting, file names, colours.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// Where to find a program Taleglass runs (ffmpeg, ffprobe, taleglass-login).
///
/// Release builds carry their own copies next to the Taleglass program, so those come first.
/// On macOS, apps started from the Dock don't see the shell's PATH, so the usual Homebrew and
/// MacPorts folders are tried too. Otherwise the plain name is looked up on PATH.
pub fn tool(name: &str) -> PathBuf {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        dirs.push(dir.clone());
        dirs.push(dir.join("ffmpeg"));
        dirs.push(dir.join("../Resources"));
    }
    if cfg!(target_os = "macos") {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(PathBuf::from));
    }
    dirs.into_iter().map(|d| d.join(&file)).find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from(file))
}

static ACTIVATION_BYTES: std::sync::RwLock<String> = std::sync::RwLock::new(String::new());

/// The account's activation bytes, for old Audible .aax files.
pub fn set_activation_bytes(bytes: &str) {
    if let Ok(mut b) = ACTIVATION_BYTES.write() {
        *b = bytes.trim().to_string();
    }
}

/// FFmpeg options that must come before `-i` for this input: the activation bytes for .aax.
pub fn input_options(path: &Path) -> Vec<String> {
    let is_aax = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("aax"));
    match ACTIVATION_BYTES.read() {
        Ok(b) if is_aax && !b.is_empty() => vec!["-activation_bytes".into(), b.clone()],
        _ => Vec::new(),
    }
}

/// A command for one of those programs. On Windows it runs without flashing up a console window.
pub fn command(name: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(tool(name));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// "13:22" or "1:04:09".
/// THIRD-PARTY-NOTICES.txt from the download: next to the program (Windows, the Linux tarball),
/// in usr/share/doc/taleglass (AppImage) or in the app's Resources folder (macOS).
pub fn licence_notices() -> Option<String> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let dir = exe.parent()?;
    [dir.to_path_buf(), dir.join("../share/doc/taleglass"), dir.join("../Resources")]
        .into_iter()
        .map(|d| d.join("THIRD-PARTY-NOTICES.txt"))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

pub fn clock(ms: i64) -> String {
    let s = (ms.max(0) / 1000) as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// "14 h 38 m", "38 m", "45 s".
pub fn length(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    let (h, m) = (s / 3600, (s / 60) % 60);
    if h > 0 {
        format!("{h} h {m:02} m")
    } else if m > 0 {
        format!("{m} m")
    } else {
        format!("{s} s")
    }
}

/// "412 MB", "1.3 GB".
pub fn bytes(n: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let f = n as f64;
    if f >= GB {
        format!("{:.1} GB", f / GB)
    } else {
        format!("{:.0} MB", (f / MB).max(1.0))
    }
}

/// Speed as shown on the buttons: "1.0×", "1.25×".
pub fn speed_label(speed: f32) -> String {
    let s = format!("{:.2}", speed);
    let s = s.trim_end_matches('0');
    let s = if s.ends_with('.') { format!("{s}0") } else { s.to_string() };
    format!("{s}×")
}

/// Make a string safe to use as a file or folder name on every platform.
pub fn safe_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    let mut out: String = trimmed.chars().take(120).collect();
    if out.is_empty() {
        out = "Untitled".into();
    }
    out
}

pub fn parse_hex(s: &str) -> Option<slint::Color> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(slint::Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn to_hex(c: (u8, u8, u8)) -> String {
    format!("#{:02X}{:02X}{:02X}", c.0, c.1, c.2)
}

pub fn stable_hash(s: &str) -> u64 {
    // FNV-1a: stable between runs, unlike the std hasher.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Strip HTML tags and decode the few entities Audible uses in summaries.
pub fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    let mut tag = String::new();
    for c in s.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' if in_tag => {
                in_tag = false;
                let t = tag.trim_start_matches('/').to_ascii_lowercase();
                if (t.starts_with('p') || t.starts_with("br")) && !out.ends_with("\n\n") && !out.is_empty() {
                    out.push_str("\n\n");
                }
            }
            _ if in_tag => tag.push(c),
            _ => out.push(c),
        }
    }
    let out = out
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    out.trim().to_string()
}

/// Natural sort key so "Part 2" comes before "Part 10".
pub fn natural_key(s: &str) -> Vec<(u8, u64, String)> {
    let mut out = Vec::new();
    let mut num = String::new();
    let mut text = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_digit() {
            if !text.is_empty() {
                out.push((1, 0, std::mem::take(&mut text)));
            }
            num.push(c);
        } else {
            if !num.is_empty() {
                out.push((0, num.parse().unwrap_or(u64::MAX), String::new()));
                num.clear();
            }
            text.push(c);
        }
    }
    if !num.is_empty() {
        out.push((0, num.parse().unwrap_or(u64::MAX), String::new()));
    }
    if !text.is_empty() {
        out.push((1, 0, text));
    }
    out
}

pub fn file_stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

/// Ask Windows 11 to round the corners of a window we draw the frame for ourselves.
/// Earlier versions of Windows ignore it.
#[cfg(windows)]
pub fn round_corners(window: &slint::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::winit_030::{winit, WinitWindowAccessor};

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut std::ffi::c_void,
            attr: u32,
            value: *const std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;

    let hwnd = window
        .with_winit_window(|w: &winit::window::Window| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
            _ => None,
        })
        .flatten();
    if let Some(hwnd) = hwnd {
        let pref = DWMWCP_ROUND;
        // SAFETY: hwnd is a live window owned by this process; the value is a u32 as documented.
        unsafe {
            DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &pref as *const u32 as *const _, 4);
        }
    }
}

#[cfg(not(windows))]
pub fn round_corners(_window: &slint::Window) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_time() {
        assert_eq!(clock(802_000), "13:22");
        assert_eq!(clock(3_849_000), "1:04:09");
        assert_eq!(length(52_680_000), "14 h 38 m");
        assert_eq!(length(2_280_000), "38 m");
    }

    #[test]
    fn formats_speed() {
        assert_eq!(speed_label(1.0), "1.0×");
        assert_eq!(speed_label(1.25), "1.25×");
        assert_eq!(speed_label(0.8), "0.8×");
        assert_eq!(speed_label(2.0), "2.0×");
    }

    #[test]
    fn cleans_names() {
        assert_eq!(safe_name("AC/DC: Live?"), "AC_DC_ Live_");
        assert_eq!(safe_name("  "), "Untitled");
    }

    #[test]
    fn strips_html() {
        assert_eq!(strip_html("<p>One &amp; two</p><p>Three</p>"), "One & two\n\nThree");
    }

    #[test]
    fn sorts_naturally() {
        let mut v = vec!["Part 10", "Part 2", "Part 1"];
        v.sort_by_key(|s| natural_key(s));
        assert_eq!(v, vec!["Part 1", "Part 2", "Part 10"]);
    }
}
