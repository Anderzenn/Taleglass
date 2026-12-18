# Taleglass

An audiobook player for Linux, Windows and macOS, with Audible built in.

[Website](https://anderzenn.github.io/Taleglass/) · [Download](https://github.com/Anderzenn/Taleglass/releases) · [Sponsor](https://thanks.dev/u/gh/anderzenn)

![Home screen](docs/home.png)

Taleglass plays the audiobooks on your computer and, if you sign in, your Audible library too.
Books you download from Audible are saved as M4B files with chapters and covers.

Not affiliated with Amazon or Audible.

## Why Taleglass

Most of my listening goes through Audible, and on Linux that meant the web player in a browser
tab or a handful of command-line tools to get the files out. There are good players for local
audiobooks, but none of them knew about Audible, and the Audible tools never felt like something
you'd keep open all day. Taleglass started as a small project to get one program that does both
and fits in on the desktop. It grew from there, and now runs on Windows and macOS too.

## Features

- Remembers your place in every book and syncs it with Audible, so you can switch between devices.
- Chapters, bookmarks with notes, a sleep timer and speeds from 0.8× to 2×.
- Sorts your library into in progress, not started, finished and genres. Series, authors,
  narrators and your own collections.
- The Audible store: search, samples, wishlist, and buying with credits or your card.
- Downloads your Audible books as M4B. Books sold in parts become one file.
- Plays your own M4B, MP3 and other audio files. Audible can be hidden entirely if you don't use it.
- Dark, light or system theme, six accent colours, and background colours taken from your covers.
- Lots of settings: rewind after a pause or the sleep timer, count books as finished before the
  credits, choose what Home shows, cover size, reduced motion and more.
- Mini player, tray icon, media keys and MPRIS.
- Updates itself.

| Now playing | Store |
| --- | --- |
| ![Now playing](docs/player.png) | ![Store](docs/store.png) |
| **Book** | **Mini player** |
| ![Book page](docs/book.png) | ![Mini player](docs/compact.png) |
| **Light mode** | **Settings** |
| ![Light mode](docs/home-light.png) | ![Settings](docs/settings.png) |

## Install

Download from [Releases](https://github.com/Anderzenn/Taleglass/releases). FFmpeg is included.
[VirusTotal results](https://anderzenn.github.io/Taleglass/#virus-scans) are on the website.

| System | File |
| --- | --- |
| Windows 10 and 11 | `Taleglass-…-windows-x64-setup.exe` |
| macOS 11+ (Apple Silicon and Intel) | `Taleglass-…-macos.dmg` |
| Linux x86_64 | `Taleglass-…-x86_64.AppImage` or `taleglass-…-linux-x86_64.tar.gz` |
| Linux ARM64 | `Taleglass-…-aarch64.AppImage` or `taleglass-…-linux-aarch64.tar.gz` |

- **Windows:** if SmartScreen stops it, choose **More info → Run anyway**.
- **macOS:** the first time, allow it under **System Settings → Privacy & Security → Open Anyway**.
- **Linux:** make the AppImage executable and run it, or unpack the tarball and run `./install.sh`
  (`./install.sh --uninstall` removes it).

### Build from source

Needs [Rust](https://rustup.rs) and FFmpeg. On Linux also:

```bash
# Debian / Ubuntu
sudo apt install build-essential pkg-config libasound2-dev libfontconfig-dev libxkbcommon-dev libgtk-3-dev libwebkit2gtk-4.1-dev
```

```bash
# Fedora
sudo dnf install gcc pkgconf-pkg-config alsa-lib-devel fontconfig-devel libxkbcommon-devel gtk3-devel webkit2gtk4.1-devel
```

```bash
# Arch
sudo pacman -S base-devel alsa-lib fontconfig libxkbcommon gtk3 webkit2gtk-4.1
```

```bash
git clone https://github.com/Anderzenn/Taleglass.git
```

```bash
cd Taleglass && cargo build --release --workspace
```

Run `target/release/taleglass`. Keep `taleglass-login` (the sign-in window) in the same folder.

## Your own books

Add a folder in **Settings → Library**. Taleglass reads M4B, M4A, MP3, Opus, FLAC and more. A
folder of MP3s counts as one book with a chapter per file. Covers come from the file or a
`cover.jpg` next to it.

Only using your own files? Turn off **Show Audible features** in **Settings → General** and the
store, sign-in and syncing are hidden.

## Audible

Sign in from the sidebar or **Settings → Audible**. You sign in on Amazon's own page, and
Taleglass shows up as a device on your account. Signing out removes it again. Downloaded books
keep working.

Downloads go to `~/Audiobooks/Author/Title.m4b` by default. The folder and naming can be changed
in **Settings → Downloads**.

Older `.aax` files play once you enter your activation bytes in **Settings → Library**.

## Shortcuts

| Keys | Action |
| --- | --- |
| `Space` | Play / pause |
| `←` / `→` | Skip back / forward |
| `Ctrl` + `←` / `→` | Previous / next chapter |
| `B` | Bookmark |
| `[` / `]` | Slower / faster |
| `Ctrl` + `K` | Search |
| `Esc` | Back |

## Files

| | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Settings and sign-in | `~/.config/taleglass` | `%APPDATA%\taleglass` | `~/Library/Application Support/taleglass` |
| Library and covers | `~/.local/share/taleglass` | `%APPDATA%\taleglass` | `~/Library/Application Support/taleglass` |
| Cache | `~/.cache/taleglass` | `%LOCALAPPDATA%\taleglass` | `~/Library/Caches/taleglass` |

## Troubleshooting

- **No sound:** pick an output with the headphones button in the player.
- **Tray icon missing on GNOME:** install the AppIndicator extension.
- **Sign-in window won't open on Linux:** install WebKitGTK 4.1.
- **Prefer your desktop's title bar:** start with `TALEGLASS_SYSTEM_TITLEBAR=1`.
- **Anything else:** run with `RUST_LOG=taleglass=debug` and
  [open an issue](https://github.com/Anderzenn/Taleglass/issues).

## Releases

Bumping `version` in `Cargo.toml` and `login/Cargo.toml` and pushing to `main` builds and
publishes a release. Add a `VT_API_KEY` secret to have the files scanned on VirusTotal.

## Privacy

Taleglass only connects to GitHub (update checks, which can be turned off) and, once you sign in,
Audible. No analytics or tracking. See [privacy](https://anderzenn.github.io/Taleglass/privacy.html).

## Legal

Taleglass is an independent project. It isn't affiliated with, endorsed by or sponsored by Amazon
or Audible, which are trademarks of Amazon.com, Inc. or its affiliates.

Taleglass doesn't support piracy. It doesn't host, sell or give away any audiobooks, and it only
downloads books your own Audible account has access to. Don't share the files.

Copyright © 2026 Anderzenn. Released under the [GNU GPL, version 3 or later](LICENSE), without
warranty. Bundled software keeps its own licence; see `THIRD-PARTY-NOTICES.txt` in each download
or **Settings → About → Licences**.

Built with [Rust](https://www.rust-lang.org), [Slint](https://slint.dev),
[FFmpeg](https://ffmpeg.org), [Geist](https://vercel.com/font) and [Lucide](https://lucide.dev).
