# Taleglass

An audiobook player for Linux, Windows and macOS that can also download the books you own on Audible.

**Website:** [anderzenn.github.io/Taleglass](https://anderzenn.github.io/Taleglass/) ·
**Sponsor:** [thanks.dev](https://thanks.dev/u/gh/anderzenn)

> Taleglass is an independent project and isn't affiliated with, endorsed by or sponsored by Amazon or Audible. See [Legal](#legal).

![Home screen](docs/home.png)

Taleglass plays the audiobooks already on your computer (M4B, M4A, MP3, Opus, FLAC and more) and
remembers where you stopped in each one. If you sign in with your Audible account, your Audible
library shows up next to your own files. Any title you download is saved as a normal M4B file with
chapters and cover art, so it also plays in any other player and stays yours after you sign out.

## What it does

- Picks up where you left off in every book, and shows how much is left at your speed. A book
  you've started also has buttons to play it from the start, or from the start of the chapter
  you're in.
- Keeps your place in step with Audible, so you can switch between Taleglass and your phone.
- Chapters, a waveform of the current chapter, and skip buttons (15 s back and 30 s forward to
  start with; you can change both).
- Speed from 0.8× to 2× without the chipmunk effect. Point at the speed button and pick one from
  the list.
- Sleep timer: 15 or 30 minutes (fading out over the last few seconds), or the end of the chapter.
- Bookmarks with notes.
- Sorts your library for you: books you're in the middle of, ones you haven't started, finished
  ones, and a shelf for each genre. You can also make your own collections and sort any list by
  title, author, length or what you played last.
- Moves on to the next book in a series when one ends.
- Podcasts show up as their separate episodes. Titles Audible sells in several parts show up as
  one book, and download as one file.
- Browse and search the Audible store, listen to samples, keep a wishlist and buy books with a
  credit or with your card. New purchases show up in your library on their own, and the library
  syncs again every 30 minutes while Taleglass is open.
- A small always-on-top player for when you're doing other things.
- A tray icon on Linux, Windows and macOS to pause or skip chapters without opening the window.
  Closing the window keeps the book playing in the tray (you can turn that off in Settings).
- Updates itself. New versions are downloaded in the background and used from the next start.
- Media keys and the desktop's media controls (MPRIS) work.
- Choose the output device (speakers, headphones, Bluetooth).
- Every book tints the window with a colour taken from its cover.

| Now playing | Book |
| --- | --- |
| ![Now playing](docs/player.png) | ![Book page](docs/book.png) |
| **Settings** | **Mini player** |
| ![Settings](docs/settings.png) | ![Mini player](docs/compact.png) |

## Installing

### Ready-to-go downloads

Get the latest version from the [Releases page](https://github.com/Anderzenn/Taleglass/releases).
FFmpeg is included, so there's nothing else to install. Every file is scanned on VirusTotal; the
results are [on the website](https://anderzenn.github.io/Taleglass/#virus-scans) and in the release
notes.

| System | Download | How |
| --- | --- | --- |
| Windows 10 and 11 | `Taleglass-…-windows-x64-setup.exe` | Run it. It installs for your user account and adds Taleglass to the Start menu. |
| macOS 11 or newer | `Taleglass-…-macos.dmg` | Open it and drag Taleglass into Applications. Works on Apple Silicon and Intel Macs. |
| Linux | `Taleglass-…-x86_64.AppImage` | Make it executable (`chmod +x`, or tick "Allow executing" in its file properties) and run it. It adds itself to your app menu the first time. |
| Linux | `taleglass-…-linux-x86_64.tar.gz` | Unpack it and run `./install.sh`. Taleglass then shows up in your app menu. |
| Linux on ARM | `…-aarch64.AppImage` or `…-linux-aarch64.tar.gz` | The same, for 64-bit ARM computers such as a Raspberry Pi 4 or 5. |

**First start on Windows.** The installer isn't signed with a paid Microsoft certificate, so
SmartScreen may say it "protected your PC". Choose **More info**, then **Run anyway**.

**First start on macOS.** The app isn't notarised by Apple, so the first time you open it macOS
says it can't check it for malicious software. Open **System Settings → Privacy & Security**,
scroll down and choose **Open Anyway**. On macOS 14 and older you can instead right-click the app
and choose **Open**. You only need to do this once.

**Linux.** The Linux downloads work on 64-bit Linux from the last few years (Ubuntu 22.04,
Debian 12, Fedora 36 or newer, Arch and so on). To remove a tarball install again, run
`./install.sh --uninstall`. Your library and settings are left alone.

**Updates.** All of these downloads update themselves. Taleglass looks for a new version shortly
after it starts and every hour after that, downloads it in the background, checks it against
the checksum published with the release, and uses it from the next start. A **Restart to update**
button appears at the top when it's ready. On Windows and macOS the update is put in place when
Taleglass quits. You can turn either part off in **Settings → About**. A copy you built yourself
only tells you when a new version is out.

### Building it yourself

You need a recent stable [Rust](https://rustup.rs) and FFmpeg (`ffmpeg` and `ffprobe` on your
`PATH`, or next to the Taleglass program). On Linux you also need a few development packages.

Debian / Ubuntu / Mint / Pop!_OS:

```bash
sudo apt install ffmpeg build-essential pkg-config libasound2-dev libfontconfig-dev libxkbcommon-dev \
  libgtk-3-dev libwebkit2gtk-4.1-dev
```

Fedora:

```bash
sudo dnf install ffmpeg gcc pkgconf-pkg-config alsa-lib-devel fontconfig-devel libxkbcommon-devel \
  gtk3-devel webkit2gtk4.1-devel
```

Arch / Manjaro:

```bash
sudo pacman -S ffmpeg base-devel alsa-lib fontconfig libxkbcommon gtk3 webkit2gtk-4.1
```

Then get the code and build it. The first build takes a few minutes.

```bash
git clone https://github.com/Anderzenn/Taleglass.git
```

```bash
cd Taleglass
```

```bash
cargo build --release --workspace
```

This builds two programs in `target/release`: `taleglass` itself, and `taleglass-login`, the small
Audible sign-in window. Keep them in the same folder (or both on your `PATH`, for example in
`~/.local/bin`). Start Taleglass with `target/release/taleglass`.

On Windows and macOS, `cargo build --release --workspace` is all you need. For macOS, FFmpeg from
Homebrew (`brew install ffmpeg`) is found automatically.

The GTK and WebKitGTK packages are only needed for `taleglass-login`. If you don't want it, build
just the player with `cargo build --release`. Signing in then uses another browser (see
[Signing in](#signing-in)).

## Adding your own books

Open **Settings** (the cog at the top right), choose **Add folder** and pick the folder where you
keep audiobooks. Taleglass looks through it and every folder inside it:

- A single `.m4b`, `.m4a`, `.aac` or `.mp4` file is one book.
- A folder with several `.mp3`, `.opus`, `.ogg`, `.flac`, `.wav` or `.wma` files is one book, with
  one chapter per file, in filename order (`2` comes before `10`).
- A single MP3 on its own is also a book.

Title, author, narrator, series and description are read from the files' tags. For covers it uses
the picture embedded in the file, or an image called `cover.jpg`, `folder.jpg` (or `.png`) next to
the book.

New files are picked up each time Taleglass starts (you can turn that off in **Settings →
Library**). Press **Scan again** there to look straight away.

## Using it with Audible

Taleglass isn't an Amazon or Audible product. It uses your own account, and only for the books
you've bought.

Taleglass signs in the same way as the Audible app on a phone, so it gets the same access the app
has: your library, the store, and the right to download the books you've bought. It never sees
your Amazon password. You sign in on Amazon's own page, and Taleglass only receives the one-time
code Amazon hands back at the end.

### Signing in

1. In **Settings → Audible**, pick the store you buy from (audible.com, audible.co.uk, audible.de
   and so on), then press **Sign in with Audible**.
2. A window with Amazon's sign-in page opens. Sign in as usual, including any two-step check.
3. That's it. The window closes by itself and Taleglass connects. Nothing needs copying.

Taleglass then registers itself as a device on your account (you'll see it under *Devices* on
Amazon, named like "Your Audible for iPhone"), and reads your library. This can take a little while
for big libraries.

The sign-in window uses the web view that's part of the system: WebView2 on Windows, WebKit on
macOS and WebKitGTK on Linux. If it can't start (on Linux, usually because WebKitGTK isn't
installed), Taleglass opens the same page in Chrome, Chromium, Edge, Brave or Vivaldi instead, if
one of them is installed. It runs as a separate small window with its own empty profile, which is
deleted afterwards, and Taleglass notices on its own when you've signed in. This is how
[OpenAudible](https://openaudible.org) does it too: it shows Amazon's page in a browser that's
built into the app and reads the result from there.

**Signing in by copying the address.** Only when neither of those works, or you press **Use my
browser instead**, does the page open in your normal browser. Sign in there. Amazon then shows a
"page not found" error, which is expected. Copy the whole address from the address bar (it starts
with `https://www.amazon…/ap/maplanding`), paste it into Taleglass and press **Connect**. The
address holds a one-time code that expires after a few minutes, so if connecting fails, press
**Cancel** and start again.

### The store

**Store** in the sidebar shows Audible's best sellers, new releases and top rated titles, plus
your wishlist, and you can search the whole catalog. Prices and credits are the ones on your own
account. Click a title to see its details, play the sample, add it to your wishlist or buy it.

Buying always asks first. **Buy with 1 credit** uses a credit, and **Buy for …** charges the
payment method saved on your Audible account. The book goes straight into your library and is
ready to download a few seconds later. If Audible takes a while to list it, Taleglass keeps
checking for a few minutes. Titles included with your Audible Plus membership have an
**Add to library with Plus** button instead.

### Keeping your place in step with Audible

While you listen, Taleglass tells Audible where you are, about once a minute and whenever you
pause or switch books. When you open a book, it asks Audible for the latest position, so if you
listened further on your phone, Taleglass jumps there and says so. Turn it off with **Sync
listening progress** in **Settings → Audible**.

### Podcasts and titles in several parts

Podcasts you follow on Audible show up with one entry per episode, grouped as a series under the
podcast's name.

Some long books are sold in several parts. Taleglass shows those as a single book. When you
download it, the parts are downloaded one after another and joined into one M4B, with the
chapters of every part in order. Audible keeps your position separately for each part, so
listening positions for these books aren't synced with Audible.

### Old .aax files

Books downloaded from Audible's website years ago come as `.aax` files, which need your account's
"activation bytes" (an 8-character code) to play. If you have yours (tools like
[audible-cli](https://github.com/mkb79/audible-cli) can read it for you), enter it in
**Settings → Library** and Taleglass plays those files like any other. Books downloaded through
Taleglass don't need it.

### Downloading

Books you haven't downloaded show a **Download** button. Pressing it:

1. asks Audible for a download licence, which includes the book's decryption key,
2. downloads the book (an `.aaxc` file),
3. uses FFmpeg to copy the audio into an M4B, together with the chapter titles, cover and details.

The audio isn't re-encoded, so the M4B sounds exactly like the original and is about the same
size. Files are saved as `~/Audiobooks/Author/Title.m4b` by default. In **Settings → Downloads**
you can pick another folder, put series in their own folder (`Author/Series/01 Title.m4b`), keep
everything in one folder, and have new purchases download on their own.

If you'd like to keep the original encrypted download as well, turn on **Keep the original
files** in **Settings → Downloads**. The `.aaxc` and a `.voucher` file with its key are then kept next to the M4B.

This is the same approach [OpenAudible](https://openaudible.org) and
[audible-cli](https://github.com/mkb79/audible-cli) use. It only works for books in your own
library, and is meant for listening to what you've bought on a computer Audible doesn't support.
Please don't share the files.

### Signing out

**Sign out** in Settings removes the device from your Amazon account and deletes the saved
credentials. Books you downloaded stay in your library and keep working. Books you hadn't
downloaded disappear from the list until you sign in again.

## Settings

Open **Settings** with the cog at the top right. It's split into sections:

| Section | What's in it |
| --- | --- |
| General | The screen Taleglass opens on, keeping it in the tray, starting in the tray. |
| Playback | Skip lengths, the speed new books start at, rewinding a few seconds when you resume, moving on to the next book in a series, the sleep timer fade, the output device. |
| Library | Your book folders, scanning on start, automatic collections, the sort order, hiding finished books on Home, activation bytes for `.aax` files. |
| Audible | Signing in and out, syncing the library on start, keeping your position in step with Audible. |
| Downloads | Where downloads go and how files are named, downloading new purchases automatically, keeping the original `.aaxc` files. |
| Appearance | Tinting the window with the cover colour, and whether the player bar counts down to the end of the chapter or the book. |
| Keyboard | The shortcuts below. |
| About | The version, updates, and the folder where Taleglass keeps its data. |

## Keyboard shortcuts

| Keys | Does |
| --- | --- |
| `Space` | Play / pause |
| `←` / `→` | Skip back / forward |
| `Ctrl` + `←` / `→` | Previous / next chapter |
| `B` | Add a bookmark |
| `[` / `]` | Slower / faster |
| `Ctrl` + `K` or `Ctrl` + `F` | Search |
| `Esc` | Go back |

## Where things are kept

| What | Where |
| --- | --- |
| Settings | `~/.config/taleglass/settings.json` |
| Audible sign-in | `~/.config/taleglass/audible.json` (only readable by you) |
| Library, progress, bookmarks | `~/.local/share/taleglass/library.sqlite` |
| Cover images | `~/.local/share/taleglass/covers/` |
| Unfinished downloads, store covers and updates | `~/.cache/taleglass/` |

Those are the Linux folders. On Windows the same files are in `%APPDATA%\taleglass` and
`%LOCALAPPDATA%\taleglass`, and on macOS in `~/Library/Application Support/taleglass` and
`~/Library/Caches/taleglass`.

Removing a folder from Settings only removes its books from the list. Nothing on disk is deleted.

## Troubleshooting

**No sound.** Click the headphones icon in the mini player and pick the device you want. If the
list is empty, check that PipeWire or PulseAudio is running.

**"FFmpeg isn't installed".** The downloads include FFmpeg, so this only happens when you built
Taleglass yourself. Install the `ffmpeg` package (see above) and restart Taleglass.

**Window buttons look out of place on my desktop.** Taleglass draws its own title bar. To use your
desktop's normal one instead, start it with:

```bash
TALEGLASS_SYSTEM_TITLEBAR=1 taleglass
```

**The sign-in window doesn't open.** Taleglass shows the reason under the sign-in button. On
Linux, installing WebKitGTK (`libwebkit2gtk-4.1-0` on Debian and Ubuntu, `webkit2gtk4.1` on
Fedora, `webkit2gtk-4.1` on Arch) brings the built-in window back.

**Buying failed.** Taleglass shows Audible's reason under the buttons. Common ones: no credits
left, no payment method saved on the account, or a title that can't be bought in your country.
Check the order on the Audible website before trying again, so you don't buy it twice.

**Something else went wrong.** Start it from a terminal with more logging and look at the messages:

```bash
RUST_LOG=taleglass=debug taleglass
```

## Things it doesn't do (yet)

- The store can't use gift cards or promotions. Use the Audible website for those.
- Buying, adding Plus titles and syncing your position talk to the same Audible services the phone
  app uses, but Audible doesn't document them. If Audible changes them, those parts may stop
  working until Taleglass catches up. Your downloaded books keep working regardless.
- On Linux, the tray icon needs a desktop with tray support. KDE, Cinnamon, XFCE, MATE and Budgie
  have it. On GNOME, install the "AppIndicator and KStatusNotifierItem Support" extension. Without
  it, closing the window simply quits.
- The Windows download is for 64-bit Intel and AMD PCs. Windows on ARM runs it through Windows'
  own emulation.

## Making a release

Pushing to `main` builds and tests Taleglass on GitHub. To publish a new version, change
`version` in `Cargo.toml` (and in `login/Cargo.toml`, so they match) and push. The build then makes the Windows installer, the macOS disk
image, the AppImages and the Linux tarballs (x86_64 and aarch64), attaches them to a new release and tags it (for
example `v0.3.0`). Each download carries a copy of FFmpeg, fetched during the build from
[johnvansickle.com](https://johnvansickle.com/ffmpeg/) (Linux), [gyan.dev](https://www.gyan.dev/ffmpeg/builds/)
(Windows) and [ffmpeg.martin-riedl.de](https://ffmpeg.martin-riedl.de) (macOS).

To have the files scanned on VirusTotal, save a VirusTotal API key (a free account is enough) as
a repository secret called `VT_API_KEY`. The results then go in the release notes, and the website
shows them from there. To
scan a release that's already out, run the **VirusTotal** workflow by hand with its tag.

### Version numbers

Versions are written `MAJOR.MINOR.PATCH`, for example `0.5.1`.

- **PATCH** (`0.5.0` → `0.5.1`): bug fixes and small additions, such as a new button or a layout
  fix. Most releases are this.
- **MINOR** (`0.5.x` → `0.6.0`): a bigger new feature, such as the Audible store or automatic
  updates, or a change in how something works that you'd notice.
- **MAJOR**: stays at `0` until Taleglass is considered finished and stable, then `1.0.0`. After
  that it only goes up for changes that break something, like an old library that can't be read
  any more.

## Supporting Taleglass

Taleglass is free and always will be. If it's useful to you and you'd like to give something back,
you can [sponsor it on thanks.dev](https://thanks.dev/u/gh/anderzenn). Bug reports and ideas in the
[issues](https://github.com/Anderzenn/Taleglass/issues) help too.

## Legal

Taleglass is an independent project and isn't affiliated with, endorsed by or sponsored by Amazon
or Audible. Amazon and Audible are trademarks of Amazon.com, Inc. or its affiliates.

Taleglass only downloads books that your own account is allowed to download, and only for your
own listening. Don't share the files, and check that what you do with them is allowed where you
live and under Audible's terms. Taleglass comes as is, without any warranty (see the licence
below), and you use it at your own risk.

## Licence

Taleglass is released under the [MIT License](LICENSE). You can use, change and share it freely, as
long as the licence and copyright notice stay with it.

The software it's built with keeps its own licence. Every download includes a
`THIRD-PARTY-NOTICES.txt` with all of them (**Settings → About → Licences** opens it), made by
`packaging/third_party.py` when a release is built.

## Built with

- [Rust](https://www.rust-lang.org) and the libraries listed in `Cargo.toml` (MIT, Apache 2.0 and
  similar licences).
- [Slint](https://slint.dev) for the interface, under the Slint Royalty-free License 2.0. Its
  "Made with Slint" credit is shown in **Settings → About** and on the website, as that licence
  asks.
- [FFmpeg](https://ffmpeg.org) for audio. The downloads include `ffmpeg` and `ffprobe`, which run
  as separate programs and are under the GPL version 3; the notices file says where their source
  is.
- [Geist](https://vercel.com/font) fonts, under the SIL Open Font License (`ui/fonts/OFL.txt`).
- [Lucide](https://lucide.dev) icons, under the ISC licence.
