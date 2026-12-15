//! SQLite storage for books, chapters, bookmarks and collections.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};

use crate::util::now_unix;

#[derive(Clone, Debug, Default)]
pub struct Book {
    pub id: i64,
    pub asin: Option<String>,
    /// File or folder on disk. `None` for Audible books that are not downloaded.
    pub path: Option<PathBuf>,
    pub is_dir: bool,
    pub title: String,
    pub subtitle: String,
    pub authors: String,
    pub narrators: String,
    pub series: String,
    pub series_seq: String,
    pub description: String,
    pub genres: String,
    pub publisher: String,
    pub release_date: String,
    pub duration_ms: i64,
    pub size_bytes: i64,
    pub format: String,
    pub cover_path: Option<PathBuf>,
    pub cover_url: String,
    pub ambient: String,
    pub added_at: i64,
    pub last_played: i64,
    pub position_ms: i64,
    pub speed: f32,
    pub finished: bool,
    pub source: String,
}

impl Book {
    pub fn on_disk(&self) -> bool {
        self.path.as_ref().map(|p| p.exists()).unwrap_or(false)
    }
    pub fn is_audible(&self) -> bool {
        self.asin.is_some()
    }
    pub fn first_author(&self) -> &str {
        self.authors.split(", ").next().unwrap_or("")
    }
    pub fn first_narrator(&self) -> &str {
        self.narrators.split(", ").next().unwrap_or("")
    }
    pub fn progress(&self) -> f32 {
        if self.finished {
            1.0
        } else if self.duration_ms > 0 {
            (self.position_ms as f32 / self.duration_ms as f32).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Chapter {
    pub title: String,
    pub start_ms: i64,
    pub length_ms: i64,
    /// For books made of several files: the file this chapter plays from.
    pub file: Option<PathBuf>,
}

impl Chapter {
    pub fn end_ms(&self) -> i64 {
        self.start_ms + self.length_ms
    }
}

#[derive(Clone, Debug)]
pub struct Bookmark {
    pub id: i64,
    pub book_id: i64,
    pub position_ms: i64,
    pub note: String,
    pub created_at: i64,
}

#[derive(Clone, Debug)]
pub struct Collection {
    pub id: i64,
    pub name: String,
    pub colour: String,
    pub books: Vec<i64>,
}

pub struct Db {
    conn: Connection,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS books (
    id INTEGER PRIMARY KEY,
    asin TEXT UNIQUE,
    path TEXT UNIQUE,
    is_dir INTEGER NOT NULL DEFAULT 0,
    title TEXT NOT NULL,
    subtitle TEXT NOT NULL DEFAULT '',
    authors TEXT NOT NULL DEFAULT '',
    narrators TEXT NOT NULL DEFAULT '',
    series TEXT NOT NULL DEFAULT '',
    series_seq TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    genres TEXT NOT NULL DEFAULT '',
    publisher TEXT NOT NULL DEFAULT '',
    release_date TEXT NOT NULL DEFAULT '',
    duration_ms INTEGER NOT NULL DEFAULT 0,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    format TEXT NOT NULL DEFAULT '',
    cover_path TEXT,
    cover_url TEXT NOT NULL DEFAULT '',
    ambient TEXT NOT NULL DEFAULT '',
    added_at INTEGER NOT NULL DEFAULT 0,
    last_played INTEGER NOT NULL DEFAULT 0,
    position_ms INTEGER NOT NULL DEFAULT 0,
    speed REAL NOT NULL DEFAULT 1.0,
    finished INTEGER NOT NULL DEFAULT 0,
    source TEXT NOT NULL DEFAULT 'local'
);
CREATE TABLE IF NOT EXISTS chapters (
    book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    title TEXT NOT NULL,
    start_ms INTEGER NOT NULL,
    length_ms INTEGER NOT NULL,
    file TEXT,
    PRIMARY KEY (book_id, idx)
);
CREATE TABLE IF NOT EXISTS bookmarks (
    id INTEGER PRIMARY KEY,
    book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    position_ms INTEGER NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS collections (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    colour TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS audible_parts (
    asin TEXT NOT NULL,
    idx INTEGER NOT NULL,
    part_asin TEXT NOT NULL,
    PRIMARY KEY (asin, idx)
);
CREATE TABLE IF NOT EXISTS audible_refs (
    asin TEXT PRIMARY KEY,
    acr TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS collection_books (
    collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    PRIMARY KEY (collection_id, book_id)
);
"#;

const BOOK_COLS: &str = "id, asin, path, is_dir, title, subtitle, authors, narrators, series, series_seq, \
    description, genres, publisher, release_date, duration_ms, size_bytes, format, cover_path, cover_url, \
    ambient, added_at, last_played, position_ms, speed, finished, source";

fn book_from_row(r: &Row) -> rusqlite::Result<Book> {
    Ok(Book {
        id: r.get(0)?,
        asin: r.get(1)?,
        path: r.get::<_, Option<String>>(2)?.map(PathBuf::from),
        is_dir: r.get::<_, i64>(3)? != 0,
        title: r.get(4)?,
        subtitle: r.get(5)?,
        authors: r.get(6)?,
        narrators: r.get(7)?,
        series: r.get(8)?,
        series_seq: r.get(9)?,
        description: r.get(10)?,
        genres: r.get(11)?,
        publisher: r.get(12)?,
        release_date: r.get(13)?,
        duration_ms: r.get(14)?,
        size_bytes: r.get(15)?,
        format: r.get(16)?,
        cover_path: r.get::<_, Option<String>>(17)?.map(PathBuf::from),
        cover_url: r.get(18)?,
        ambient: r.get(19)?,
        added_at: r.get(20)?,
        last_played: r.get(21)?,
        position_ms: r.get(22)?,
        speed: r.get::<_, f64>(23)? as f32,
        finished: r.get::<_, i64>(24)? != 0,
        source: r.get(25)?,
    })
}

fn path_str(p: &Option<PathBuf>) -> Option<String> {
    p.as_ref().map(|p| p.to_string_lossy().to_string())
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        Ok(Db { conn })
    }

    pub fn books(&self) -> Result<Vec<Book>> {
        let mut st = self.conn.prepare(&format!("SELECT {BOOK_COLS} FROM books"))?;
        let rows = st.query_map([], book_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    #[cfg(test)]
    pub fn book(&self, id: i64) -> Result<Option<Book>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {BOOK_COLS} FROM books WHERE id = ?1"), [id], book_from_row)
            .optional()?)
    }

    pub fn book_by_path(&self, path: &Path) -> Result<Option<Book>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {BOOK_COLS} FROM books WHERE path = ?1"),
                [path.to_string_lossy()],
                book_from_row,
            )
            .optional()?)
    }

    pub fn book_by_asin(&self, asin: &str) -> Result<Option<Book>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {BOOK_COLS} FROM books WHERE asin = ?1"), [asin], book_from_row)
            .optional()?)
    }

    /// Insert a new book, or update the one with the same id. Returns the id.
    pub fn save_book(&self, b: &Book) -> Result<i64> {
        let added = if b.added_at > 0 { b.added_at } else { now_unix() };
        let speed = if b.speed > 0.0 { b.speed } else { 1.0 };
        let values = params![
            b.asin,
            path_str(&b.path),
            b.is_dir as i64,
            b.title,
            b.subtitle,
            b.authors,
            b.narrators,
            b.series,
            b.series_seq,
            b.description,
            b.genres,
            b.publisher,
            b.release_date,
            b.duration_ms,
            b.size_bytes,
            b.format,
            path_str(&b.cover_path),
            b.cover_url,
            b.ambient,
            added,
            b.last_played,
            b.position_ms,
            speed as f64,
            b.finished as i64,
            b.source,
        ];
        if b.id > 0 {
            self.conn.execute(
                "UPDATE books SET asin=?1, path=?2, is_dir=?3, title=?4, subtitle=?5, authors=?6, narrators=?7, \
                 series=?8, series_seq=?9, description=?10, genres=?11, publisher=?12, release_date=?13, \
                 duration_ms=?14, size_bytes=?15, format=?16, cover_path=?17, cover_url=?18, ambient=?19, \
                 added_at=?20, last_played=?21, position_ms=?22, speed=?23, finished=?24, source=?25 WHERE id=?26",
                rusqlite::params_from_iter(
                    values.iter().copied().chain(std::iter::once(&b.id as &dyn rusqlite::ToSql)),
                ),
            )?;
            Ok(b.id)
        } else {
            self.conn.execute(
                "INSERT INTO books (asin, path, is_dir, title, subtitle, authors, narrators, series, series_seq, \
                 description, genres, publisher, release_date, duration_ms, size_bytes, format, cover_path, \
                 cover_url, ambient, added_at, last_played, position_ms, speed, finished, source) \
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25)",
                values,
            )?;
            Ok(self.conn.last_insert_rowid())
        }
    }

    pub fn delete_book(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM books WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn save_progress(&self, id: i64, position_ms: i64, speed: f32, finished: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE books SET position_ms=?1, speed=?2, finished=?3, last_played=?4 WHERE id=?5",
            params![position_ms, speed as f64, finished as i64, now_unix(), id],
        )?;
        Ok(())
    }

    /// The content reference saved for an Audible book (see `Api::set_last_position`).
    pub fn acr(&self, asin: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT acr FROM audible_refs WHERE asin = ?1", [asin], |r| r.get(0)).optional()?)
    }

    /// The parts of a title Audible sells in several parts, in order. Empty for other books.
    pub fn parts(&self, asin: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT part_asin FROM audible_parts WHERE asin = ?1 ORDER BY idx")?;
        let rows = stmt.query_map([asin], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn set_parts(&self, asin: &str, parts: &[String]) -> Result<()> {
        self.conn.execute("DELETE FROM audible_parts WHERE asin = ?1", [asin])?;
        for (i, p) in parts.iter().enumerate() {
            self.conn.execute(
                "INSERT INTO audible_parts (asin, idx, part_asin) VALUES (?1, ?2, ?3)",
                params![asin, i as i64, p],
            )?;
        }
        Ok(())
    }

    pub fn set_acr(&self, asin: &str, acr: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO audible_refs (asin, acr) VALUES (?1, ?2) ON CONFLICT(asin) DO UPDATE SET acr = excluded.acr",
            params![asin, acr],
        )?;
        Ok(())
    }

    /// Set a position that was saved elsewhere at `updated` (Unix time).
    pub fn save_progress_at(&self, id: i64, position_ms: i64, updated: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE books SET position_ms=?1, last_played=?2 WHERE id=?3",
            params![position_ms, updated, id],
        )?;
        Ok(())
    }

    pub fn chapters(&self, book_id: i64) -> Result<Vec<Chapter>> {
        let mut st =
            self.conn.prepare("SELECT title, start_ms, length_ms, file FROM chapters WHERE book_id=?1 ORDER BY idx")?;
        let rows = st.query_map([book_id], |r| {
            Ok(Chapter {
                title: r.get(0)?,
                start_ms: r.get(1)?,
                length_ms: r.get(2)?,
                file: r.get::<_, Option<String>>(3)?.map(PathBuf::from),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_chapters(&mut self, book_id: i64, chapters: &[Chapter]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM chapters WHERE book_id=?1", [book_id])?;
        {
            let mut st = tx.prepare(
                "INSERT INTO chapters (book_id, idx, title, start_ms, length_ms, file) VALUES (?1,?2,?3,?4,?5,?6)",
            )?;
            for (i, c) in chapters.iter().enumerate() {
                st.execute(params![book_id, i as i64, c.title, c.start_ms, c.length_ms, path_str(&c.file)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn chapter_counts(&self) -> Result<std::collections::HashMap<i64, usize>> {
        let mut st = self.conn.prepare("SELECT book_id, COUNT(*) FROM chapters GROUP BY book_id")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as usize)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn bookmarks(&self, book_id: i64) -> Result<Vec<Bookmark>> {
        let mut st = self.conn.prepare(
            "SELECT id, book_id, position_ms, note, created_at FROM bookmarks WHERE book_id=?1 ORDER BY position_ms",
        )?;
        let rows = st.query_map([book_id], |r| {
            Ok(Bookmark {
                id: r.get(0)?,
                book_id: r.get(1)?,
                position_ms: r.get(2)?,
                note: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn add_bookmark(&self, book_id: i64, position_ms: i64) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO bookmarks (book_id, position_ms, created_at) VALUES (?1, ?2, ?3)",
            params![book_id, position_ms, now_unix()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn bookmark(&self, id: i64) -> Result<Option<Bookmark>> {
        Ok(self
            .conn
            .query_row("SELECT id, book_id, position_ms, note, created_at FROM bookmarks WHERE id=?1", [id], |r| {
                Ok(Bookmark {
                    id: r.get(0)?,
                    book_id: r.get(1)?,
                    position_ms: r.get(2)?,
                    note: r.get(3)?,
                    created_at: r.get(4)?,
                })
            })
            .optional()?)
    }

    pub fn set_bookmark_note(&self, id: i64, note: &str) -> Result<()> {
        self.conn.execute("UPDATE bookmarks SET note=?1 WHERE id=?2", params![note, id])?;
        Ok(())
    }

    pub fn delete_bookmark(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM bookmarks WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn collections(&self) -> Result<Vec<Collection>> {
        let mut st = self.conn.prepare("SELECT id, name, colour FROM collections ORDER BY created_at, id")?;
        let mut list = st
            .query_map([], |r| Ok(Collection { id: r.get(0)?, name: r.get(1)?, colour: r.get(2)?, books: Vec::new() }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut st = self.conn.prepare("SELECT collection_id, book_id FROM collection_books")?;
        let pairs = st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (c, b) in pairs {
            if let Some(col) = list.iter_mut().find(|x| x.id == c) {
                col.books.push(b);
            }
        }
        Ok(list)
    }

    pub fn add_collection(&self, name: &str, colour: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO collections (name, colour, created_at) VALUES (?1, ?2, ?3)",
            params![name, colour, now_unix()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn delete_collection(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM collections WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn toggle_in_collection(&self, collection: i64, book: i64) -> Result<bool> {
        let n = self
            .conn
            .execute("DELETE FROM collection_books WHERE collection_id=?1 AND book_id=?2", params![collection, book])?;
        if n == 0 {
            self.conn.execute(
                "INSERT INTO collection_books (collection_id, book_id) VALUES (?1, ?2)",
                params![collection, book],
            )?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_books_and_chapters() {
        let dir = std::env::temp_dir().join(format!("taleglass-db-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = Db::open(&dir.join("t.sqlite")).unwrap();
        let mut b = Book { title: "A Book".into(), authors: "Someone".into(), duration_ms: 1000, ..Default::default() };
        b.id = db.save_book(&b).unwrap();
        b.series = "Saga".into();
        db.save_book(&b).unwrap();
        let back = db.book(b.id).unwrap().unwrap();
        assert_eq!(back.series, "Saga");
        assert_eq!(back.speed, 1.0);

        let ch = vec![
            Chapter { title: "One".into(), start_ms: 0, length_ms: 500, file: None },
            Chapter { title: "Two".into(), start_ms: 500, length_ms: 500, file: None },
        ];
        db.set_chapters(b.id, &ch).unwrap();
        assert_eq!(db.chapters(b.id).unwrap().len(), 2);

        let c = db.add_collection("Commute", "#FFB46B").unwrap();
        assert!(db.toggle_in_collection(c, b.id).unwrap());
        assert_eq!(db.collections().unwrap()[0].books, vec![b.id]);
        assert!(!db.toggle_in_collection(c, b.id).unwrap());

        db.delete_book(b.id).unwrap();
        assert!(db.chapters(b.id).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
