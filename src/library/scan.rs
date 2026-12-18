//! Finding audiobooks in folders.
//!
//! A single M4B / M4A / AAC file is one book. A folder with several MP3, Opus, Ogg or FLAC files
//! (and no M4B) is one book, with one chapter per file.

use anyhow::Result;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::art;
use super::db::{Book, Chapter, Db};
use super::probe;
use crate::util::{file_stem, natural_key};

const SINGLE_EXT: &[&str] = &["m4b", "m4a", "aac", "mp4", "aax"];
const PART_EXT: &[&str] = &["mp3", "opus", "ogg", "oga", "flac", "wav", "wma"];
const COVER_NAMES: &[&str] = &["cover", "folder", "front", "album", "artwork"];

#[derive(Default, Debug)]
pub struct ScanReport {
    pub added: usize,
    pub removed: usize,
    pub errors: Vec<String>,
}

fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Walk the folders and return candidate books: (path, is_dir, files).
fn candidates(roots: &[PathBuf]) -> Vec<(PathBuf, bool, Vec<PathBuf>)> {
    let mut found = Vec::new();
    let mut stack: Vec<PathBuf> = roots.iter().filter(|p| p.is_dir()).cloned().collect();
    let mut seen = HashSet::new();
    while let Some(dir) = stack.pop() {
        let Ok(canon) = fs::canonicalize(&dir) else { continue };
        if !seen.insert(canon) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut singles = Vec::new();
        let mut parts = Vec::new();
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else {
                let x = ext(&p);
                if SINGLE_EXT.contains(&x.as_str()) {
                    singles.push(p);
                } else if PART_EXT.contains(&x.as_str()) {
                    parts.push(p);
                }
            }
        }
        for s in singles {
            found.push((s.clone(), false, vec![s]));
        }
        match parts.len() {
            0 => {}
            1 => found.push((parts[0].clone(), false, parts)),
            _ => {
                parts.sort_by_key(|p| natural_key(&p.file_name().unwrap_or_default().to_string_lossy()));
                found.push((dir.clone(), true, parts));
            }
        }
    }
    found
}

fn find_cover_file(dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut images: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| matches!(ext(p).as_str(), "jpg" | "jpeg" | "png" | "webp"))
        .collect();
    images.sort_by_key(|p| {
        let stem = file_stem(p).to_lowercase();
        if COVER_NAMES.iter().any(|n| stem == *n) {
            0
        } else {
            1
        }
    });
    images.into_iter().next()
}

/// Fill in a book's colours from its cover (or from the palette when it has none).
pub fn apply_colours(book: &mut Book) {
    let palette = book
        .cover_path
        .as_deref()
        .and_then(art::cover_palette)
        .unwrap_or_else(|| art::swatch_palette(&art::swatch_for(&book.title)));
    book.ambient = palette.iter().map(|c| crate::util::to_hex(*c)).collect::<Vec<_>>().join(",");
}

/// `alone`: the book is the only one in its folder, so a cover.jpg there belongs to it.
fn read_book(
    path: &Path,
    is_dir: bool,
    alone: bool,
    files: &[PathBuf],
    covers_dir: &Path,
) -> Result<(Book, Vec<Chapter>)> {
    let first = probe::probe(&files[0])?;
    let mut book = Book { path: Some(path.to_path_buf()), is_dir, source: "local".into(), ..Default::default() };
    let mut chapters = Vec::new();

    if is_dir {
        let mut start = 0i64;
        for (i, f) in files.iter().enumerate() {
            let p = if i == 0 { first.clone() } else { probe::probe(f)? };
            let title = p.tag(&["title"]);
            chapters.push(Chapter {
                title: if title.is_empty() { file_stem(f) } else { title },
                start_ms: start,
                length_ms: p.duration_ms,
                file: Some(f.clone()),
            });
            start += p.duration_ms;
            book.size_bytes += fs::metadata(f).map(|m| m.len() as i64).unwrap_or(0);
        }
        book.duration_ms = start;
        let album = first.tag(&["album"]);
        book.title = if album.is_empty() { file_stem(path) } else { album };
        book.format = ext(&files[0]).to_uppercase();
    } else {
        book.duration_ms = first.duration_ms;
        book.size_bytes = fs::metadata(path).map(|m| m.len() as i64).unwrap_or(0);
        let title = first.tag(&["title", "album"]);
        book.title = if title.is_empty() { file_stem(path) } else { title };
        book.format = ext(path).to_uppercase();
        chapters = first.chapters.clone();
        if chapters.is_empty() {
            chapters.push(Chapter { title: book.title.clone(), start_ms: 0, length_ms: book.duration_ms, file: None });
        }
    }

    book.authors = first.tag(&["album_artist", "artist", "author", "writer"]);
    book.narrators = first.tag(&["narrator", "narratedby", "composer", "performer"]);
    if book.narrators == book.authors {
        book.narrators.clear();
    }
    book.series = first.tag(&["series", "mvnm", "movementname", "grouping", "show"]);
    book.series_seq = first.tag(&["series-part", "series_part", "seriespart", "mvin", "movement", "episode_id"]);
    book.description = crate::util::strip_html(&first.tag(&["description", "synopsis", "comment", "long_description"]));
    book.genres = first.tag(&["genre"]);
    book.publisher = first.tag(&["publisher", "copyright"]);
    book.release_date = first.tag(&["date", "year", "release_date"]);
    book.subtitle = first.tag(&["subtitle"]);

    // Cover: a picture file next to the audio wins, then the embedded one.
    let folder = if is_dir { path.to_path_buf() } else { path.parent().unwrap_or(path).to_path_buf() };
    let key = crate::util::stable_hash(&path.to_string_lossy());
    let cached = covers_dir.join(format!("local-{key:016x}.jpg"));
    if let Some(c) = find_cover_file(&folder).filter(|_| is_dir || alone) {
        book.cover_path = Some(c);
    } else if first.has_picture && probe::extract_cover(&files[0], &cached) {
        book.cover_path = Some(cached);
    }
    apply_colours(&mut book);
    Ok((book, chapters))
}

/// Scan `roots`, adding new books and dropping local books whose files are gone.
pub fn scan(db: &mut Db, roots: &[PathBuf], covers_dir: &Path) -> ScanReport {
    let mut report = ScanReport::default();
    let found = candidates(roots);
    let mut seen_paths = HashSet::new();
    // How many single-file books share each folder.
    let mut per_folder: std::collections::HashMap<PathBuf, usize> = std::collections::HashMap::new();
    for (path, is_dir, _) in &found {
        if !is_dir {
            *per_folder.entry(path.parent().unwrap_or(path).to_path_buf()).or_default() += 1;
        }
    }

    for (path, is_dir, files) in found {
        seen_paths.insert(path.clone());
        match db.book_by_path(&path) {
            Ok(Some(_)) => continue,
            Ok(None) => {}
            Err(e) => {
                report.errors.push(e.to_string());
                continue;
            }
        }
        let alone = per_folder.get(path.parent().unwrap_or(&path)).copied().unwrap_or(1) == 1;
        match read_book(&path, is_dir, alone, &files, covers_dir) {
            Ok((book, chapters)) => {
                let saved = db.save_book(&book).and_then(|id| db.set_chapters(id, &chapters));
                match saved {
                    Ok(()) => report.added += 1,
                    Err(e) => report.errors.push(format!("{}: {e}", path.display())),
                }
            }
            Err(e) => report.errors.push(format!("{}: {e}", path.display())),
        }
    }

    // Local books whose file disappeared from a folder we still scan.
    if let Ok(books) = db.books() {
        for b in books {
            if b.asin.is_some() {
                continue;
            }
            let Some(p) = &b.path else { continue };
            let under_root = roots.iter().any(|r| p.starts_with(r) && r.exists());
            if under_root && !p.exists() && !seen_paths.contains(p) && db.delete_book(b.id).is_ok() {
                report.removed += 1;
            }
        }
    }
    report
}

/// Number to sort books in a series by ("2", "Book 2.5").
pub fn series_sort_key(seq: &str) -> f64 {
    seq.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find(|s| !s.is_empty())
        .and_then(|s| s.parse().ok())
        .unwrap_or(f64::MAX)
}
