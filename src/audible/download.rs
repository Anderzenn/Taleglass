//! Downloading a book and turning it into a normal M4B file.
//!
//! The file Audible serves (.aaxc) is an MP4 whose audio is encrypted with a per-book key.
//! The licence gives us that key, so ffmpeg can copy the audio straight into an M4B without
//! re-encoding: the result sounds exactly like the original. Chapter titles, tags and the
//! cover are written into the same file so other players show them too.

use anyhow::{bail, Context, Result};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::api::{Api, License};
use crate::library::db::Chapter;
use crate::util::safe_name;

#[derive(Clone)]
pub struct Job {
    pub asin: String,
    pub title: String,
    pub authors: String,
    pub narrators: String,
    pub series: String,
    pub series_seq: String,
    pub description: String,
    pub genres: String,
    pub release_date: String,
    pub cover: Option<PathBuf>,
    pub dest_dir: PathBuf,
    pub tmp_dir: PathBuf,
    pub keep_original: bool,
    /// How files are arranged inside `dest_dir`.
    pub layout: Layout,
    /// For a title Audible sells in several parts: the parts' ASINs, in order. They're
    /// downloaded one after the other and joined into one M4B.
    pub parts: Vec<String>,
}

/// Folder layout for downloaded books.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Author/Title.m4b
    Author,
    /// Author/Series/01 Title.m4b, or Author/Title.m4b outside a series
    AuthorSeries,
    /// Title.m4b
    Flat,
}

impl Layout {
    pub fn from_index(i: i32) -> Layout {
        match i {
            1 => Layout::AuthorSeries,
            2 => Layout::Flat,
            _ => Layout::Author,
        }
    }

    /// Folder and file name (without extension) for a book.
    pub fn place(self, dest: &Path, authors: &str, series: &str, seq: &str, title: &str) -> (PathBuf, String) {
        let author = safe_name(authors.split(", ").next().filter(|s| !s.is_empty()).unwrap_or("Unknown author"));
        match self {
            Layout::Author => (dest.join(author), safe_name(title)),
            Layout::AuthorSeries if !series.is_empty() => {
                let name = match seq.parse::<f32>() {
                    Ok(n) if n.fract() == 0.0 => format!("{:02} {title}", n as i64),
                    _ if !seq.is_empty() => format!("{seq} {title}"),
                    _ => title.to_string(),
                };
                (dest.join(author).join(safe_name(series)), safe_name(&name))
            }
            Layout::AuthorSeries => (dest.join(author), safe_name(title)),
            Layout::Flat => (dest.to_path_buf(), safe_name(title)),
        }
    }
}

pub enum Progress {
    Preparing,
    Downloading {
        done: u64,
        total: u64,
    },
    /// Part `part` (from 0) of `parts`.
    DownloadingPart {
        part: usize,
        parts: usize,
        done: u64,
        total: u64,
    },
    Converting,
}

pub struct Done {
    pub path: PathBuf,
    pub size: u64,
    pub chapters: Vec<Chapter>,
    pub acr: String,
}

const DOWNLOAD_UA: &str = "Audible/671 CFNetwork/1240.0.4 Darwin/20.6.0";

pub fn run(api: &Api, job: &Job, cancel: Arc<AtomicBool>, mut progress: impl FnMut(Progress)) -> Result<Done> {
    if job.parts.len() > 1 {
        return run_parts(api, job, cancel, progress);
    }
    let one;
    let job = if job.parts.len() == 1 {
        one = Job { asin: job.parts[0].clone(), parts: Vec::new(), ..job.clone() };
        &one
    } else {
        job
    };
    progress(Progress::Preparing);
    let license = api.license(&job.asin)?;
    let chapters = api.chapters(&job.asin).unwrap_or_else(|e| {
        log::warn!("no chapter list for {}: {e:#}", job.asin);
        Vec::new()
    });

    let (folder, base) = job.layout.place(&job.dest_dir, &job.authors, &job.series, &job.series_seq, &job.title);
    fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
    let target = folder.join(format!("{base}.m4b"));

    log::info!("licence for {}: format {:?}, encrypted: {}", job.asin, license.format, license.key_iv.is_some());
    let source_ext = if license.key_iv.is_some() { "aaxc" } else { "mp4" };
    let raw = job.tmp_dir.join(format!("{}.{source_ext}", job.asin));
    download_file(&license, &raw, &cancel, &mut progress)?;
    if cancel.load(Ordering::SeqCst) {
        let _ = fs::remove_file(&raw);
        bail!("cancelled");
    }

    progress(Progress::Converting);
    let meta = job.tmp_dir.join(format!("{}.ffmeta", job.asin));
    fs::write(&meta, ffmetadata(job, &chapters))?;
    let partial = target.with_extension("m4b.part");
    let result = convert(&raw, license.key_iv.as_ref(), &meta, job.cover.as_deref(), !chapters.is_empty(), &partial);
    let _ = fs::remove_file(&meta);
    if let Err(e) = result {
        let _ = fs::remove_file(&partial);
        let _ = fs::remove_file(&raw);
        return Err(e);
    }
    fs::rename(&partial, &target)?;

    if job.keep_original {
        let kept = folder.join(format!("{base}.{source_ext}"));
        if fs::rename(&raw, &kept).is_err() {
            let _ = fs::copy(&raw, &kept);
            let _ = fs::remove_file(&raw);
        }
        if let Some((k, iv)) = &license.key_iv {
            // Same layout audible-cli uses, so other tools can open the original too.
            let voucher = serde_json::json!({ "content_license": { "license_response": { "key": k, "iv": iv } } });
            let _ = fs::write(folder.join(format!("{base}.voucher")), voucher.to_string());
        }
    } else {
        let _ = fs::remove_file(&raw);
    }

    let size = fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    Ok(Done { path: target, size, chapters, acr: license.acr })
}

/// A title sold in several parts: download and decrypt each part, then join them (without
/// re-encoding) into one M4B with all the chapters in a row.
fn run_parts(api: &Api, job: &Job, cancel: Arc<AtomicBool>, mut progress: impl FnMut(Progress)) -> Result<Done> {
    progress(Progress::Preparing);
    let (folder, base) = job.layout.place(&job.dest_dir, &job.authors, &job.series, &job.series_seq, &job.title);
    fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
    let target = folder.join(format!("{base}.m4b"));
    let parts = job.parts.len();
    let mut pieces: Vec<(PathBuf, Vec<Chapter>, i64)> = Vec::new();
    let clean = |pieces: &[(PathBuf, Vec<Chapter>, i64)]| {
        for (p, _, _) in pieces {
            let _ = fs::remove_file(p);
        }
    };

    for (i, asin) in job.parts.iter().enumerate() {
        let step = (|| -> Result<(PathBuf, Vec<Chapter>, i64)> {
            let license = api.license(asin)?;
            let chapters = api.chapters(asin).unwrap_or_else(|e| {
                log::warn!("no chapter list for {asin}: {e:#}");
                Vec::new()
            });
            let ext = if license.key_iv.is_some() { "aaxc" } else { "mp4" };
            let raw = job.tmp_dir.join(format!("{asin}.{ext}"));
            download_file(&license, &raw, &cancel, &mut |p| match p {
                Progress::Downloading { done, total } => {
                    progress(Progress::DownloadingPart { part: i, parts, done, total })
                }
                other => progress(other),
            })?;
            let plain = job.tmp_dir.join(format!("{asin}.m4a"));
            let result = decrypt(&raw, license.key_iv.as_ref(), &plain);
            if job.keep_original && result.is_ok() {
                let kept = folder.join(format!("{base} - Part {}.{ext}", i + 1));
                if fs::rename(&raw, &kept).is_err() {
                    let _ = fs::copy(&raw, &kept);
                }
                if let Some((k, iv)) = &license.key_iv {
                    let voucher =
                        serde_json::json!({ "content_license": { "license_response": { "key": k, "iv": iv } } });
                    let _ = fs::write(folder.join(format!("{base} - Part {}.voucher", i + 1)), voucher.to_string());
                }
            }
            let _ = fs::remove_file(&raw);
            result?;
            let length = crate::library::probe::probe(&plain)
                .map(|p| p.duration_ms)
                .ok()
                .filter(|d| *d > 0)
                .unwrap_or_else(|| chapters.last().map(|c| c.end_ms()).unwrap_or(0));
            Ok((plain, chapters, length))
        })();
        match step {
            Ok(piece) => pieces.push(piece),
            Err(e) => {
                clean(&pieces);
                return Err(e.context(format!("part {} of {parts}", i + 1)));
            }
        }
        if cancel.load(Ordering::SeqCst) {
            clean(&pieces);
            bail!("cancelled");
        }
    }

    progress(Progress::Converting);
    let chapters = join_chapters(&pieces.iter().map(|(_, c, l)| (c.clone(), *l)).collect::<Vec<_>>());
    let list = job.tmp_dir.join(format!("{}.parts.txt", job.asin));
    fs::write(&list, concat_list(pieces.iter().map(|(p, _, _)| p.as_path())))?;
    let meta = job.tmp_dir.join(format!("{}.ffmeta", job.asin));
    fs::write(&meta, ffmetadata(job, &chapters))?;
    let partial = target.with_extension("m4b.part");
    let result = join(&list, &meta, job.cover.as_deref(), &partial);
    let _ = fs::remove_file(&meta);
    let _ = fs::remove_file(&list);
    clean(&pieces);
    if let Err(e) = result {
        let _ = fs::remove_file(&partial);
        return Err(e);
    }
    fs::rename(&partial, &target)?;
    let size = fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    // Listening positions on Audible are kept per part, so a joined book isn't synced.
    Ok(Done { path: target, size, chapters, acr: String::new() })
}

/// The chapters of every part, one after another. When the parts reuse chapter names
/// ("Chapter 1" in each), they're told apart with the part number.
fn join_chapters(parts: &[(Vec<Chapter>, i64)]) -> Vec<Chapter> {
    let mut titles = std::collections::HashSet::new();
    let repeats = parts.iter().flat_map(|(c, _)| c.iter()).any(|c| !titles.insert(c.title.clone()));
    let mut out = Vec::new();
    let mut offset = 0;
    for (i, (chapters, length)) in parts.iter().enumerate() {
        if chapters.is_empty() {
            out.push(Chapter { title: format!("Part {}", i + 1), start_ms: offset, length_ms: *length, file: None });
        }
        for c in chapters {
            let title = if repeats { format!("Part {} · {}", i + 1, c.title) } else { c.title.clone() };
            let start = c.start_ms.min(*length);
            let len = c.length_ms.min(length - start);
            out.push(Chapter { title, start_ms: offset + start, length_ms: len, file: None });
        }
        offset += length;
    }
    out
}

/// The list of files for ffmpeg's concat reader, quoted so any file name works.
fn concat_list<'a>(files: impl Iterator<Item = &'a Path>) -> String {
    let mut text = String::from("ffconcat version 1.0\n");
    for p in files {
        text.push_str(&format!("file '{}'\n", p.display().to_string().replace('\'', "'\\''")));
    }
    text
}

/// Decrypt a downloaded part into a plain audio file, nothing else.
fn decrypt(input: &Path, key_iv: Option<&(String, String)>, out: &Path) -> Result<()> {
    let mut cmd = crate::util::command("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    if let Some((key, iv)) = key_iv {
        cmd.args(["-audible_key", key, "-audible_iv", iv]);
    }
    cmd.arg("-i").arg(input);
    cmd.args(["-map", "0:a:0", "-c:a", "copy", "-map_chapters", "-1", "-f", "mp4"]).arg(out);
    ffmpeg(cmd, "decrypt a part of the download")
}

/// Join the decrypted parts listed in `list` into one M4B with tags, chapters and the cover.
fn join(list: &Path, meta: &Path, cover: Option<&Path>, out: &Path) -> Result<()> {
    let mut cmd = crate::util::command("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-f", "concat", "-safe", "0", "-i"]).arg(list);
    cmd.args(["-f", "ffmetadata", "-i"]).arg(meta);
    let cover = cover.filter(|c| c.exists());
    if let Some(c) = cover {
        cmd.arg("-i").arg(c);
    }
    cmd.args(["-map", "0:a:0", "-c:a", "copy", "-map_metadata", "1", "-map_chapters", "1"]);
    if cover.is_some() {
        cmd.args(["-map", "2:v:0", "-c:v", "copy", "-disposition:v:0", "attached_pic"]);
    }
    cmd.args(["-movflags", "+faststart", "-f", "mp4"]).arg(out);
    ffmpeg(cmd, "join the parts")
}

fn ffmpeg(mut cmd: std::process::Command, what: &str) -> Result<()> {
    let output = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("could not run ffmpeg")?;
    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr);
        bail!("ffmpeg couldn't {what}: {}", msg.lines().last().unwrap_or("unknown error"));
    }
    Ok(())
}

fn download_file(license: &License, to: &Path, cancel: &AtomicBool, progress: &mut impl FnMut(Progress)) -> Result<()> {
    let agent = super::api::agent();
    let resp = agent.get(&license.url).set("User-Agent", DOWNLOAD_UA).call().context("the download didn't start")?;
    let total: u64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut reader = resp.into_reader();
    let mut file = File::create(to).with_context(|| format!("creating {}", to.display()))?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    let mut last_report = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            drop(file);
            let _ = fs::remove_file(to);
            bail!("cancelled");
        }
        let n = reader.read(&mut buf).context("the download was interrupted")?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        done += n as u64;
        if done - last_report > 2 * 1024 * 1024 || done == total {
            last_report = done;
            progress(Progress::Downloading { done, total });
        }
    }
    file.flush()?;
    if total > 0 && done < total {
        bail!("the download stopped early ({done} of {total} bytes)");
    }
    Ok(())
}

fn convert(
    input: &Path,
    key_iv: Option<&(String, String)>,
    meta: &Path,
    cover: Option<&Path>,
    has_chapters: bool,
    out: &Path,
) -> Result<()> {
    let mut cmd = crate::util::command("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    if let Some((key, iv)) = key_iv {
        cmd.args(["-audible_key", key, "-audible_iv", iv]);
    }
    cmd.arg("-i").arg(input);
    cmd.args(["-f", "ffmetadata", "-i"]).arg(meta);
    let cover = cover.filter(|c| c.exists());
    if let Some(c) = cover {
        cmd.arg("-i").arg(c);
    }
    cmd.args(["-map", "0:a:0", "-c:a", "copy", "-map_metadata", "1"]);
    cmd.args(["-map_chapters", if has_chapters { "1" } else { "0" }]);
    if cover.is_some() {
        cmd.args(["-map", "2:v:0", "-c:v", "copy", "-disposition:v:0", "attached_pic"]);
    }
    cmd.args(["-movflags", "+faststart", "-f", "mp4"]).arg(out);
    let output = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("could not run ffmpeg")?;
    if !output.status.success() {
        let msg = String::from_utf8_lossy(&output.stderr);
        bail!("ffmpeg could not convert the download: {}", msg.lines().last().unwrap_or("unknown error"));
    }
    Ok(())
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '=' | ';' | '#' | '\\' | '\n') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Tags and chapters in ffmpeg's metadata file format.
fn ffmetadata(job: &Job, chapters: &[Chapter]) -> String {
    let mut s = String::from(";FFMETADATA1\n");
    let mut tag = |k: &str, v: &str| {
        if !v.is_empty() {
            s.push_str(&format!("{k}={}\n", escape(v)));
        }
    };
    tag("title", &job.title);
    tag("album", &job.title);
    tag("artist", &job.authors);
    tag("album_artist", &job.authors);
    tag("composer", &job.narrators);
    tag("genre", if job.genres.is_empty() { "Audiobook" } else { &job.genres });
    tag("date", job.release_date.get(..4).unwrap_or(&job.release_date));
    tag("comment", &job.description);
    tag("description", &job.description);
    tag("series", &job.series);
    tag("series-part", &job.series_seq);
    tag("asin", &job.asin);
    for c in chapters {
        s.push_str(&format!(
            "[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n",
            c.start_ms,
            c.end_ms(),
            escape(&c.title)
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_file_escapes_values() {
        let job = Job {
            asin: "B0".into(),
            title: "A=B; C".into(),
            authors: "X".into(),
            narrators: String::new(),
            series: String::new(),
            series_seq: String::new(),
            description: "line\nnext".into(),
            genres: String::new(),
            release_date: "2021-04-01".into(),
            cover: None,
            dest_dir: PathBuf::new(),
            tmp_dir: PathBuf::new(),
            layout: Layout::Author,
            parts: Vec::new(),
            keep_original: false,
        };
        let ch = vec![Chapter { title: "One".into(), start_ms: 0, length_ms: 1500, file: None }];
        let m = ffmetadata(&job, &ch);
        assert!(m.starts_with(";FFMETADATA1\n"));
        assert!(m.contains("title=A\\=B\\; C\n"));
        assert!(m.contains("comment=line\\\nnext\n"));
        assert!(m.contains("date=2021\n"));
        assert!(m.contains("[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1500\ntitle=One\n"));
        assert!(!m.contains("composer="));
    }

    /// Runs ffmpeg for real on a short unencrypted file: chapters, tags and cover must survive.
    #[test]
    fn converts_to_m4b_with_chapters_and_cover() {
        if !crate::library::probe::ffmpeg_available() {
            eprintln!("ffmpeg not installed; skipping");
            return;
        }
        let dir = std::env::temp_dir().join(format!("taleglass-convert-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("in.m4a");
        let made = crate::util::command("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=3",
                "-c:a",
                "aac",
                "-b:a",
                "32k",
            ])
            .arg(&input)
            .status()
            .unwrap();
        assert!(made.success());
        let cover = dir.join("cover.jpg");
        image::RgbImage::from_pixel(32, 32, image::Rgb([200, 120, 40])).save(&cover).unwrap();

        let job = Job {
            asin: "B000TEST".into(),
            title: "Test Book".into(),
            authors: "Some Author".into(),
            narrators: "Some Narrator".into(),
            series: String::new(),
            series_seq: String::new(),
            description: String::new(),
            genres: String::new(),
            release_date: String::new(),
            cover: Some(cover.clone()),
            dest_dir: dir.clone(),
            tmp_dir: dir.clone(),
            layout: Layout::Author,
            parts: Vec::new(),
            keep_original: false,
        };
        let chapters = vec![
            Chapter { title: "Opening".into(), start_ms: 0, length_ms: 1500, file: None },
            Chapter { title: "Closing".into(), start_ms: 1500, length_ms: 1500, file: None },
        ];
        let meta = dir.join("meta.txt");
        fs::write(&meta, ffmetadata(&job, &chapters)).unwrap();
        let out = dir.join("out.m4b");
        convert(&input, None, &meta, Some(&cover), true, &out).unwrap();

        let p = crate::library::probe::probe(&out).unwrap();
        assert_eq!(p.tag(&["title"]), "Test Book");
        assert_eq!(p.tag(&["artist"]), "Some Author");
        assert_eq!(p.chapters.len(), 2);
        assert_eq!(p.chapters[1].title, "Closing");
        assert!(p.has_picture, "cover should be embedded");
        assert!((p.duration_ms - 3000).abs() < 200);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn joins_parts_into_one_book() {
        if !crate::library::probe::ffmpeg_available() {
            eprintln!("ffmpeg not installed; skipping");
            return;
        }
        let dir = std::env::temp_dir().join(format!("taleglass-join-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut pieces = Vec::new();
        for (i, secs) in [(1, 3), (2, 2)] {
            let raw = dir.join(format!("part{i}.mp4"));
            let made = crate::util::command("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
                .arg(format!("sine=frequency={}:duration={secs}", 300 * i))
                .args(["-c:a", "aac", "-b:a", "32k", "-f", "mp4"])
                .arg(&raw)
                .status()
                .unwrap();
            assert!(made.success());
            // An unencrypted part goes through the same step as an encrypted one.
            let plain = dir.join(format!("it's part {i}.m4a"));
            decrypt(&raw, None, &plain).unwrap();
            let len = crate::library::probe::probe(&plain).unwrap().duration_ms;
            let chapters = vec![
                Chapter { title: "Chapter 1".into(), start_ms: 0, length_ms: 1000, file: None },
                Chapter { title: "Chapter 2".into(), start_ms: 1000, length_ms: len - 1000, file: None },
            ];
            pieces.push((plain, chapters, len));
        }
        let chapters = join_chapters(&pieces.iter().map(|(_, c, l)| (c.clone(), *l)).collect::<Vec<_>>());
        assert_eq!(chapters.len(), 4);
        assert_eq!(chapters[2].title, "Part 2 · Chapter 1");
        assert_eq!(chapters[2].start_ms, pieces[0].2);

        let list = dir.join("list.txt");
        fs::write(&list, concat_list(pieces.iter().map(|(p, _, _)| p.as_path()))).unwrap();
        let job = Job {
            asin: "JOINED".into(),
            title: "Joined".into(),
            authors: "A".into(),
            narrators: String::new(),
            series: String::new(),
            series_seq: String::new(),
            description: String::new(),
            genres: String::new(),
            release_date: String::new(),
            cover: None,
            dest_dir: dir.clone(),
            tmp_dir: dir.clone(),
            keep_original: false,
            layout: Layout::Flat,
            parts: vec!["P1".into(), "P2".into()],
        };
        let meta = dir.join("meta.txt");
        fs::write(&meta, ffmetadata(&job, &chapters)).unwrap();
        let out = dir.join("Joined.m4b");
        join(&list, &meta, None, &out).unwrap();
        let p = crate::library::probe::probe(&out).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!((p.duration_ms - 5000).abs() < 300, "joined length {}", p.duration_ms);
        assert_eq!(p.chapters.len(), 4);
        assert_eq!(p.chapters[3].title, "Part 2 · Chapter 2");
    }
}
