//! Keeping listening positions in step with Audible, so the phone app and Taleglass carry on
//! from the same place.

use std::thread;
use std::time::{Duration, Instant};

use super::{post, App};
use crate::audible::api::Api;
use crate::util::clock;

/// How often a position is sent while a book plays. Pausing, switching books and quitting
/// always send it.
const PUSH_EVERY: Duration = Duration::from_secs(60);
/// Positions closer than this are treated as the same place.
const SAME_PLACE_MS: i64 = 10_000;
/// How often to ask for the current book's position while it's paused, so a copy left open
/// follows what's being listened to on another device.
const PULL_EVERY: Duration = Duration::from_secs(120);

impl App {
    /// A title Audible sells in several parts, joined into one book here.
    fn is_joined(&self, asin: &str) -> bool {
        self.db.parts(asin).map(|p| p.len() > 1).unwrap_or(false)
    }

    fn progress_api(&self) -> Option<Api> {
        if !self.settings.sync_progress || !self.settings.audible_enabled {
            return None;
        }
        self.audible.clone().map(Api::new)
    }

    /// Send the current book's position to Audible: always when `force`, otherwise at most
    /// once a minute.
    pub(super) fn push_position(&mut self, force: bool) {
        if !self.heard {
            return;
        }
        let Some(id) = self.now.as_ref().map(|n| n.book_id) else { return };
        let Some(asin) = self.book(id).and_then(|b| b.asin.clone()) else { return };
        if self.is_joined(&asin) {
            return;
        }
        if !force && self.last_push.is_some_and(|t| t.elapsed() < PUSH_EVERY) {
            return;
        }
        let Some(api) = self.progress_api() else { return };
        let pos = self.player.position_ms();
        if self.pushed.get(&asin) == Some(&pos) {
            return;
        }
        self.last_push = Some(Instant::now());
        self.pushed.insert(asin.clone(), pos);
        let acr = self.db.acr(&asin).ok().flatten();
        thread::spawn(move || {
            let result = send_position(&api, &asin, acr, pos);
            post(move |a| match result {
                Ok(Some(acr)) => {
                    let _ = a.db.set_acr(&asin, &acr);
                }
                Ok(None) => {}
                Err(e) => {
                    log::info!("couldn't save the position to Audible: {e:#}");
                    a.pushed.remove(&asin);
                }
            });
        });
    }

    /// Called while quitting: send the last position before the program ends.
    pub(super) fn push_position_now(&mut self) {
        if !self.heard {
            return;
        }
        let Some(id) = self.now.as_ref().map(|n| n.book_id) else { return };
        let Some(asin) = self.book(id).and_then(|b| b.asin.clone()) else { return };
        if self.is_joined(&asin) {
            return;
        }
        let Some(api) = self.progress_api() else { return };
        let pos = self.player.position_ms();
        if self.pushed.get(&asin) == Some(&pos) {
            return;
        }
        let acr = self.db.acr(&asin).ok().flatten();
        if let Err(e) = send_position(&api, &asin, acr, pos) {
            log::info!("couldn't save the position to Audible: {e:#}");
        }
    }

    /// Called from `tick`: while the current book is paused, look every couple of minutes.
    pub(super) fn tick_pull(&mut self) {
        if self.now.is_none() || self.player.is_playing() {
            return;
        }
        // Moved while paused: send the new place once it has settled for a moment.
        if self.heard
            && self.moved_at.elapsed() > Duration::from_secs(3)
            && self.last_push.map_or(true, |t| t.elapsed() > Duration::from_secs(10))
        {
            self.push_position(true);
        }
        if self.last_pull.is_some_and(|t| t.elapsed() < PULL_EVERY) {
            return;
        }
        self.pull_position_for_current();
    }

    /// Ask Audible where the current book was last heard. If another device saved a position
    /// after this copy last did, go there, unless the person has started listening or moved
    /// the position here in the meantime.
    pub(super) fn pull_position_for_current(&mut self) {
        let Some(id) = self.now.as_ref().map(|n| n.book_id) else { return };
        let Some(b) = self.book(id).cloned() else { return };
        let Some(asin) = b.asin.clone() else { return };
        if self.is_joined(&asin) {
            return;
        }
        let Some(api) = self.progress_api() else { return };
        let asked_at = Instant::now();
        self.last_pull = Some(asked_at);
        // When this copy last saved a position for the book (or took one from another device).
        let local_updated = b.last_played;
        let loaded_at = self.loaded_at;
        thread::spawn(move || {
            let found = match api.last_positions(std::slice::from_ref(&asin)) {
                Ok(f) => f,
                Err(e) => {
                    log::info!("couldn't ask Audible for the position: {e:#}");
                    return;
                }
            };
            let Some(remote) = found.get(&asin).cloned() else { return };
            post(move |a| {
                if a.now.as_ref().map(|n| n.book_id) != Some(id) || a.loaded_at != loaded_at {
                    return;
                }
                // Moved here since asking, or listening for a while already: keep this copy's place.
                if a.moved_at > asked_at || (a.player.is_playing() && asked_at.elapsed() > Duration::from_secs(20)) {
                    return;
                }
                let here = a.player.position_ms();
                if remote.updated <= local_updated || (remote.position_ms - here).abs() < SAME_PLACE_MS {
                    return;
                }
                a.take_remote_position(id, &asin, remote.position_ms, remote.updated);
            });
        });
    }

    /// After a library sync brought in newer positions: if the loaded book hasn't been played
    /// here since, move it to the one that came in.
    pub(super) fn follow_saved_position(&mut self) {
        if self.heard || self.player.is_playing() {
            return;
        }
        let Some(id) = self.now.as_ref().map(|n| n.book_id) else { return };
        let Some(b) = self.book(id) else { return };
        let pos = b.position_ms;
        // Already there, or just before it from an earlier rewind after syncing.
        let here = self.player.position_ms();
        if b.finished || (here > self.before_synced(pos) - SAME_PLACE_MS && here < pos + SAME_PLACE_MS) {
            return;
        }
        self.player.seek(self.before_synced(pos));
        self.tick_position();
        self.toast(&format!("Picked up where you left off on another device ({}).", clock(pos)));
    }

    /// Where to start for a position that came from another device.
    fn before_synced(&self, pos: i64) -> i64 {
        (pos - self.settings.rewind_after_sync_secs as i64 * 1000).max(0)
    }

    /// Move the loaded book to a position saved on another device.
    fn take_remote_position(&mut self, id: i64, asin: &str, pos: i64, updated: i64) {
        let playing = self.player.is_playing();
        self.player.seek(self.before_synced(pos));
        if let Err(e) = self.db.save_progress_at(id, pos, updated) {
            log::warn!("saving progress: {e:#}");
        }
        if let Some(b) = self.book_mut(id) {
            b.position_ms = pos;
            b.last_played = updated;
        }
        self.pushed.insert(asin.to_string(), pos);
        // Paused: nothing has been heard here since. Playing: listening carries on from there.
        self.heard = playing;
        self.tick_position();
        self.refresh_library_lists();
        self.toast(&format!("Picked up where you left off on another device ({}).", clock(pos)));
    }
}

/// Send one position, fetching the content reference first if it isn't known yet.
/// Returns the reference when it was fetched, so it can be saved.
fn send_position(api: &Api, asin: &str, acr: Option<String>, pos: i64) -> anyhow::Result<Option<String>> {
    let (acr, fetched) = match acr {
        Some(a) => (a, false),
        None => (api.content_reference(asin)?, true),
    };
    api.set_last_position(asin, &acr, pos)?;
    Ok(fetched.then_some(acr))
}

/// Bring positions from Audible into the library, for books where Audible's is newer.
/// Runs during a library sync, on its own database connection.
pub(super) fn pull_positions(api: &Api, db: &crate::library::db::Db) -> anyhow::Result<usize> {
    // Titles joined from several parts have no single position on Audible.
    let books: Vec<_> = db
        .books()?
        .into_iter()
        .filter(|b| b.asin.as_ref().is_some_and(|a| db.parts(a).map(|p| p.len() < 2).unwrap_or(true)))
        .collect();
    let asins: Vec<String> = books.iter().filter_map(|b| b.asin.clone()).collect();
    let remote = api.last_positions(&asins)?;
    let mut moved = 0;
    for b in books {
        let Some(r) = b.asin.as_ref().and_then(|a| remote.get(a)) else { continue };
        let newer = r.updated > b.last_played;
        let elsewhere = (r.position_ms - b.position_ms).abs() >= SAME_PLACE_MS;
        if newer && elsewhere && !b.finished {
            db.save_progress_at(b.id, r.position_ms, r.updated)?;
            moved += 1;
        }
    }
    Ok(moved)
}
