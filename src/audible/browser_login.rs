//! Signing in through a Chromium-based browser that's already installed (Edge, Chrome,
//! Brave, Chromium, Vivaldi). This is how Windows signs in (Edge comes with Windows), and
//! what Linux and macOS fall back to when the built-in sign-in window can't run.
//!
//! The browser runs as a separate app window with its own temporary profile and a debugging
//! port open on this computer only. Taleglass asks that port which page the window shows,
//! and when Amazon lands on its "maplanding" address the sign-in code is read from it
//! and the window is closed. Nothing needs copying by hand.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// The address Amazon finishes on, with the sign-in code in it.
pub fn is_landing(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else { return false };
    let (host_path, query) = rest.split_once('?').unwrap_or((rest, ""));
    host_path.ends_with("/ap/maplanding") && query.contains("openid.oa2.authorization_code=")
}

fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(windows) {
        let roots = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
            .iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        for root in &roots {
            for rel in [
                r"Microsoft\Edge\Application\msedge.exe",
                r"Google\Chrome\Application\chrome.exe",
                r"BraveSoftware\Brave-Browser\Application\brave.exe",
                r"Chromium\Application\chrome.exe",
                r"Vivaldi\Application\vivaldi.exe",
            ] {
                out.push(root.join(rel));
            }
        }
    } else if cfg!(target_os = "macos") {
        for app in ["Google Chrome", "Microsoft Edge", "Brave Browser", "Chromium", "Vivaldi"] {
            let bin = if app == "Brave Browser" { "Brave Browser".to_string() } else { app.to_string() };
            out.push(PathBuf::from(format!("/Applications/{app}.app/Contents/MacOS/{bin}")));
        }
    } else {
        let names = [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "brave-browser",
            "brave",
            "microsoft-edge",
            "microsoft-edge-stable",
            "vivaldi",
            "vivaldi-stable",
        ];
        let paths = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
        for n in names {
            for d in &paths {
                // Snap packages can't use a profile in a hidden folder or see our temp folder.
                if d.starts_with("/snap") {
                    continue;
                }
                out.push(d.join(n));
            }
        }
    }
    out
}

/// The first Chromium-based browser found on this computer.
pub fn find_browser() -> Option<PathBuf> {
    candidates().into_iter().find(|p| p.is_file())
}

fn free_port() -> Option<u16> {
    TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok().map(|a| a.port())
}

/// A sign-in window running in another browser.
pub struct Session {
    pub child: Child,
    pub port: u16,
}

/// Open the sign-in page in `browser` as a small app window.
pub fn open(browser: &Path, url: &str, profile: &Path) -> std::io::Result<Session> {
    let _ = std::fs::remove_dir_all(profile);
    std::fs::create_dir_all(profile)?;
    let port = free_port().ok_or_else(|| std::io::Error::other("no free port"))?;
    let child = Command::new(browser)
        .arg(format!("--app={url}"))
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(format!("--remote-debugging-port={port}"))
        .arg("--remote-debugging-address=127.0.0.1")
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            "--disable-extensions",
            "--disable-features=Translate,SigninInterception",
            "--window-size=480,800",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(Session { child, port })
}

fn local_agent() -> ureq::Agent {
    // Talks to 127.0.0.1 only, so no proxy.
    ureq::AgentBuilder::new().timeout(Duration::from_secs(2)).build()
}

/// What the window shows now. `None` while the browser isn't answering yet.
pub fn pages(port: u16) -> Option<Vec<String>> {
    let v: serde_json::Value =
        local_agent().get(&format!("http://127.0.0.1:{port}/json/list")).call().ok()?.into_json().ok()?;
    Some(
        v.as_array()?
            .iter()
            .filter(|t| t["type"].as_str() == Some("page"))
            .filter_map(|t| t["url"].as_str().map(String::from))
            .collect(),
    )
}

/// Close the window and throw away its profile (it holds Amazon cookies).
pub fn close(child: &mut Child, profile: &Path) {
    let _ = child.kill();
    let _ = child.wait();
    for _ in 0..10 {
        if std::fs::remove_dir_all(profile).is_ok() || !profile.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_the_landing_address() {
        assert!(is_landing("https://www.amazon.de/ap/maplanding?openid.oa2.authorization_code=AN1&x=1"));
        assert!(!is_landing("https://www.amazon.com/ap/signin?openid.return_to=https://www.amazon.com/ap/maplanding"));
    }
}

#[cfg(test)]
mod live {
    use super::*;

    /// Run by hand: needs a display, a Chromium-based browser and TALEGLASS_TEST_SIGNIN_URL
    /// pointing at a page that redirects to .../ap/maplanding?openid.oa2.authorization_code=...
    #[test]
    #[ignore]
    fn catches_the_landing_page() {
        let url = std::env::var("TALEGLASS_TEST_SIGNIN_URL").unwrap();
        let browser = find_browser().expect("no browser");
        let profile = std::env::temp_dir().join("taleglass-signin-test");
        let mut s = open(&browser, &url, &profile).unwrap();
        let mut found = None;
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(300));
            if let Some(p) = pages(s.port) {
                if let Some(u) = p.into_iter().find(|u| is_landing(u)) {
                    found = Some(u);
                    break;
                }
            }
        }
        close(&mut s.child, &profile);
        assert!(found.unwrap().contains("authorization_code=TESTCODE"));
        assert!(!profile.exists());
    }
}
