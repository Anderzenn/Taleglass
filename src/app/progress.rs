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

impl App {
    /// A title Audible sells in several parts, joined into one book here.
    fn is_joined(&self, asin: &str) -> bool {
        self.db.parts(asin).map(|p| p.len() > 1).unwrap_or(false)
    }

    fn progress_api(&self) -> Option<Api> {
        if !self.settings.sync_progress {
            return None;
        }
        self.audible.clone().map(Api::new)
    }

    /// Send the current book's position to Audible: always when `force`, otherwise at most
    /// once a minute.
    pub(super) fn push_position(&mut self, force: bool) {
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

    /// Ask Audible where the current book was last heard. If another device got further more
    /// recently, jump there, as long as nothing has been listened to here since loading it.
    pub(super) fn pull_position_for_current(&mut self) {
        let Some(id) = self.now.as_ref().map(|n| n.book_id) else { return };
        let Some(b) = self.book(id).cloned() else { return };
        let Some(asin) = b.asin.clone() else { return };
        if self.is_joined(&asin) {
            return;
        }
        let Some(api) = self.progress_api() else { return };
        let local_updated = self.prev_played;
        let loaded_at = self.loaded_at;
        thread::spawn(move || {
            let Ok(found) = api.last_positions(std::slice::from_ref(&asin)) else { return };
            let Some(remote) = found.get(&asin).cloned() else { return };
            post(move |a| {
                if a.now.as_ref().map(|n| n.book_id) != Some(id) || a.loaded_at != loaded_at {
                    return;
                }
                let here = a.player.position_ms();
                let listened_since_load = a.player.is_playing() && loaded_at.elapsed() > Duration::from_secs(20);
                if listened_since_load
                    || remote.updated <= local_updated
                    || (remote.position_ms - here).abs() < SAME_PLACE_MS
                {
                    return;
                }
                a.seek_to(remote.position_ms);
                a.pushed.insert(asin.clone(), remote.position_ms);
                a.save_progress();
                a.toast(&format!("Picked up where you left off on another device ({}).", clock(remote.position_ms)));
            });
        });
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
