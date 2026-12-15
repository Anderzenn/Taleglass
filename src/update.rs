//! Updates from the GitHub releases page.
//!
//! How an update is put in place depends on how Taleglass was installed:
//! - AppImage: the new AppImage replaces the old file straight away.
//! - Linux tarball (install.sh): the new tarball is unpacked and its install.sh is run.
//! - Windows installer: the new installer runs silently once Taleglass has quit.
//! - macOS app: a small script swaps the .app bundle once Taleglass has quit.
//!
//! Anything else (a build from source, a distribution package) only gets told that a
//! new version is out, with a link to the releases page.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

const REPO: &str = "Anderzenn/taleglass";
pub const RELEASES_PAGE: &str = "https://github.com/Anderzenn/taleglass/releases/latest";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// How this copy of Taleglass was installed.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// Path of the .AppImage file.
    AppImage(PathBuf),
    /// The folder install.sh put the program in (~/.local/lib/taleglass).
    Tarball(PathBuf),
    /// The folder the Windows installer put the program in.
    WindowsInstaller(PathBuf),
    /// Path of the Taleglass.app bundle.
    MacApp(PathBuf),
    /// Built from source or packaged by someone else: only report new versions.
    Unmanaged,
}

impl Kind {
    pub fn detect() -> Kind {
        if std::env::var_os("TALEGLASS_NO_UPDATE").is_some() {
            return Kind::Unmanaged;
        }
        let Ok(exe) = std::env::current_exe().and_then(|p| p.canonicalize()) else {
            return Kind::Unmanaged;
        };
        let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        if cfg!(target_os = "linux") {
            if let Some(a) = std::env::var_os("APPIMAGE") {
                return Kind::AppImage(PathBuf::from(a));
            }
            if let Some(b) = directories::BaseDirs::new() {
                if dir == b.home_dir().join(".local/lib/taleglass") {
                    return Kind::Tarball(dir);
                }
            }
        }
        if cfg!(windows) && dir.join("unins000.exe").exists() {
            return Kind::WindowsInstaller(dir);
        }
        if cfg!(target_os = "macos") {
            // .../Taleglass.app/Contents/MacOS/taleglass
            if let Some(app) = dir.parent().and_then(Path::parent) {
                if app.extension().is_some_and(|e| e == "app") {
                    return Kind::MacApp(app.to_path_buf());
                }
            }
        }
        Kind::Unmanaged
    }

    pub fn can_install(&self) -> bool {
        *self != Kind::Unmanaged
    }

    /// The release file this kind of install wants, if any.
    fn wants(&self, name: &str) -> bool {
        let arch = std::env::consts::ARCH; // x86_64 or aarch64
        match self {
            Kind::AppImage(_) => name.ends_with(&format!("-{arch}.AppImage")),
            Kind::Tarball(_) => name.ends_with(&format!("-linux-{arch}.tar.gz")),
            Kind::WindowsInstaller(_) => name.ends_with("-windows-x64-setup.exe"),
            Kind::MacApp(_) => name.ends_with("-macos.dmg"),
            Kind::Unmanaged => false,
        }
    }

    /// True when the update is complete as soon as it's downloaded and unpacked
    /// (only a restart is left), false when it has to wait until Taleglass quits.
    pub fn applies_while_running(&self) -> bool {
        matches!(self, Kind::AppImage(_) | Kind::Tarball(_))
    }
}

#[derive(Clone, Debug)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub sha_url: Option<String>,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub page: String,
    pub asset: Option<Asset>,
}

fn api_base() -> String {
    std::env::var("TALEGLASS_UPDATE_API").unwrap_or_else(|_| "https://api.github.com".into())
}

fn agent() -> ureq::Agent {
    crate::audible::api::agent()
}

/// "v1.2.3" or "1.2.3-beta" → (1, 2, 3). Missing parts count as 0.
fn parse_version(v: &str) -> (u64, u64, u64) {
    let v = v.trim().trim_start_matches('v');
    let core = v.split(['-', '+']).next().unwrap_or("");
    let mut it = core.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    parse_version(candidate) > parse_version(current)
}

/// The latest release, if it's newer than this build.
pub fn check(kind: &Kind) -> Result<Option<Release>> {
    let url = format!("{}/repos/{REPO}/releases/latest", api_base());
    let v: Value = agent()
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .set("User-Agent", &format!("Taleglass/{CURRENT}"))
        .call()
        .context("couldn't reach GitHub")?
        .into_json()?;
    Ok(release_from(&v, kind).filter(|r| is_newer(&r.version, CURRENT)))
}

fn release_from(v: &Value, kind: &Kind) -> Option<Release> {
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let tag = v["tag_name"].as_str()?;
    let assets = v["assets"].as_array().cloned().unwrap_or_default();
    let url_of = |name: &str| {
        assets
            .iter()
            .find(|a| a["name"].as_str() == Some(name))
            .and_then(|a| a["browser_download_url"].as_str())
            .map(String::from)
    };
    let asset = assets.iter().find(|a| a["name"].as_str().is_some_and(|n| kind.wants(n))).and_then(|a| {
        let name = a["name"].as_str()?.to_string();
        Some(Asset {
            url: a["browser_download_url"].as_str()?.to_string(),
            sha_url: url_of(&format!("{name}.sha256")),
            size: a["size"].as_u64().unwrap_or(0),
            name,
        })
    });
    Some(Release {
        version: tag.trim_start_matches('v').to_string(),
        page: v["html_url"].as_str().unwrap_or(RELEASES_PAGE).to_string(),
        asset,
    })
}

/// Download the release file into `dir`, checking it against the published SHA-256.
/// `progress` gets 0.0 to 1.0.
pub fn download(asset: &Asset, dir: &Path, cancel: &AtomicBool, mut progress: impl FnMut(f32)) -> Result<PathBuf> {
    let sha_url = asset.sha_url.as_ref().ok_or_else(|| anyhow!("the release has no checksum for {}", asset.name))?;
    let expected = agent().get(sha_url).call()?.into_string()?;
    let expected = expected.split_whitespace().next().unwrap_or("").to_lowercase();
    if expected.len() != 64 {
        bail!("the checksum file for {} is malformed", asset.name);
    }

    fs::create_dir_all(dir)?;
    let dest = dir.join(&asset.name);
    let part = dir.join(format!("{}.part", asset.name));
    let resp = agent().get(&asset.url).call().context("download failed")?;
    let total = resp.header("Content-Length").and_then(|s| s.parse::<u64>().ok()).unwrap_or(asset.size).max(1);
    let mut reader = resp.into_reader();
    let mut out = fs::File::create(&part)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut got = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            drop(out);
            let _ = fs::remove_file(&part);
            bail!("cancelled");
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        got += n as u64;
        progress((got as f32 / total as f32).min(1.0));
    }
    out.flush()?;
    drop(out);
    let actual = format!("{:x}", hash.finalize());
    if actual != expected {
        let _ = fs::remove_file(&part);
        bail!("the download didn't match its checksum");
    }
    fs::rename(&part, &dest)?;
    Ok(dest)
}

/// Put a downloaded AppImage or tarball in place. The running copy keeps working;
/// the new version starts next time.
pub fn apply_now(kind: &Kind, file: &Path) -> Result<()> {
    match kind {
        Kind::AppImage(target) => {
            let staged = target.with_extension("AppImage.new");
            fs::copy(file, &staged).context("couldn't write next to the AppImage")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
            }
            fs::rename(&staged, target)?;
            let _ = fs::remove_file(file);
            Ok(())
        }
        Kind::Tarball(_) => {
            let work = file.with_extension("unpacked");
            let _ = fs::remove_dir_all(&work);
            fs::create_dir_all(&work)?;
            let ok = Command::new("tar").arg("-xzf").arg(file).arg("-C").arg(&work).status()?.success();
            if !ok {
                bail!("couldn't unpack the update");
            }
            let script = fs::read_dir(&work)?
                .filter_map(|e| e.ok())
                .map(|e| e.path().join("install.sh"))
                .find(|p| p.exists())
                .ok_or_else(|| anyhow!("the update has no install.sh"))?;
            let ok = Command::new("sh").arg(&script).status()?.success();
            let _ = fs::remove_dir_all(&work);
            let _ = fs::remove_file(file);
            if !ok {
                bail!("install.sh failed");
            }
            Ok(())
        }
        _ => bail!("this kind of install is updated when Taleglass quits"),
    }
}

/// For the installers that can't replace a running program: start the work that
/// finishes the update once this process has exited. Call it right before exiting.
pub fn apply_on_exit(kind: &Kind, file: &Path, relaunch: bool) -> Result<()> {
    match kind {
        Kind::WindowsInstaller(_) => {
            let mut c = Command::new(file);
            c.args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS"]);
            if relaunch {
                c.arg("/RELAUNCH");
            }
            c.spawn().context("couldn't start the installer")?;
            Ok(())
        }
        Kind::MacApp(app) => {
            let script = file.with_extension("sh");
            fs::write(&script, MAC_SCRIPT)?;
            Command::new("/bin/sh")
                .arg(&script)
                .arg(std::process::id().to_string())
                .arg(file)
                .arg(app)
                .arg(if relaunch { "1" } else { "0" })
                .spawn()
                .context("couldn't start the updater")?;
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Waits for Taleglass to exit, then swaps the .app bundle for the one in the disk image.
const MAC_SCRIPT: &str = r#"#!/bin/sh
pid="$1"; dmg="$2"; app="$3"; relaunch="$4"
while kill -0 "$pid" 2>/dev/null; do sleep 0.5; done
mnt=$(mktemp -d)
if hdiutil attach -nobrowse -readonly -mountpoint "$mnt" "$dmg" >/dev/null; then
    rm -rf "$app.old"
    if mv "$app" "$app.old" && ditto "$mnt/Taleglass.app" "$app"; then
        rm -rf "$app.old"
    else
        rm -rf "$app"; mv "$app.old" "$app"
    fi
    hdiutil detach "$mnt" >/dev/null 2>&1
fi
rmdir "$mnt" 2>/dev/null
rm -f "$dmg" "$0"
[ "$relaunch" = 1 ] && open "$app"
"#;

/// Start the (already updated) program again. Call it right before exiting.
pub fn relaunch(kind: &Kind) {
    let target = match kind {
        Kind::AppImage(p) => p.clone(),
        Kind::Tarball(dir) => dir.join("taleglass"),
        _ => return,
    };
    let mut c = Command::new(target);
    // Don't hand the old AppImage's mount point to the new one.
    c.env_remove("APPIMAGE").env_remove("APPDIR").env_remove("ARGV0").env_remove("OWD");
    if let Err(e) = c.spawn() {
        log::warn!("couldn't restart Taleglass: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_versions() {
        assert!(is_newer("v0.4.0", "0.3.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.99.0"));
        assert!(!is_newer("v0.3.0", "0.3.0"));
        assert!(!is_newer("0.2.9", "0.3.0"));
        assert!(!is_newer("garbage", "0.3.0"));
    }

    #[test]
    fn picks_the_right_file() {
        let v = json!({
            "tag_name": "v9.0.0", "html_url": "https://example.invalid/r",
            "assets": [
                {"name": "Taleglass-9.0.0-windows-x64-setup.exe", "browser_download_url": "https://x/w", "size": 1},
                {"name": "Taleglass-9.0.0-windows-x64-setup.exe.sha256", "browser_download_url": "https://x/w.sha", "size": 1},
                {"name": "Taleglass-9.0.0-macos.dmg", "browser_download_url": "https://x/m", "size": 1},
                {"name": "Taleglass-9.0.0-x86_64.AppImage", "browser_download_url": "https://x/a", "size": 1},
                {"name": "Taleglass-9.0.0-aarch64.AppImage", "browser_download_url": "https://x/a64", "size": 1},
                {"name": "taleglass-9.0.0-linux-x86_64.tar.gz", "browser_download_url": "https://x/t", "size": 1}
            ]
        });
        let r = release_from(&v, &Kind::WindowsInstaller(PathBuf::new())).unwrap();
        assert_eq!(r.version, "9.0.0");
        let a = r.asset.unwrap();
        assert_eq!(a.url, "https://x/w");
        assert_eq!(a.sha_url.as_deref(), Some("https://x/w.sha"));
        let a = release_from(&v, &Kind::MacApp(PathBuf::new())).unwrap().asset.unwrap();
        assert_eq!(a.url, "https://x/m");
        assert!(a.sha_url.is_none());
        if std::env::consts::ARCH == "x86_64" {
            assert_eq!(release_from(&v, &Kind::AppImage(PathBuf::new())).unwrap().asset.unwrap().url, "https://x/a");
            assert_eq!(release_from(&v, &Kind::Tarball(PathBuf::new())).unwrap().asset.unwrap().url, "https://x/t");
        }
        assert!(release_from(&v, &Kind::Unmanaged).unwrap().asset.is_none());
        assert!(release_from(&json!({"tag_name": "v9", "prerelease": true}), &Kind::Unmanaged).is_none());
    }
}
