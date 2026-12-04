//! Artist pictures for the Artists tab, fetched online and kept on disk.
//!
//! Showing the artist grid (by any route: the Artists chip, the Library tab, Back from a page)
//! once per library change, or opening an artist page, runs [`App::ensure_artist_art`]:
//!
//! 1. Artists not looked at yet this session are checked on disk off the UI thread
//!    ([`rustygrade_core::artist_images`]: `~/.rustygrade/artists/a_<hash>.jpg`). That is
//!    also when `misses.json` is first read.
//! 2. Those without a picture, and without a recent miss, go into a shared queue in card order,
//!    with an opened artist page first and the cards on screen moved ahead as the grid scrolls.
//! 3. Up to [`WORKERS`] background streams take artists off the queue, ask Deezer
//!    ([`OnlineArtworkResolver::fetch_artist_picture`]), save the picture, and report each
//!    result, so cards switch from their album cover to the picture one by one.
//!
//! An artist without a picture is written to `misses.json` (retried after 30 days). Network
//! errors are not: the artist waits in `retry` until the Artists chip is clicked again or Deezer
//! is turned back on (a library change alone doesn't retry, so an offline machine isn't asked
//! again on every rescan). Three errors in a row (offline, rate limited) stop the queue the same
//! way. With Deezer turned off in settings, nothing is fetched and saved pictures still show.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use iced::Task;
use iced::futures::SinkExt;
use iced::widget::image::Handle;
use rustygrade_core::artist_images::{
    ArtistImageMisses, artist_image_path, save_artist_image,
};
use rustygrade_linux::artwork_lookup::{
    ArtistPicture, is_generic_artist, now_unix_u64, shared_resolver,
};

use crate::library_view::artist_key;
use crate::pages::{GridArea, visible_card_range};
use crate::{App, LibraryMode, Message, Tab};

/// Background fetch streams running at once (Deezer allows 50 requests per 5 s).
const WORKERS: usize = 2;
/// Consecutive network errors after which the queue is dropped until the tab opens again.
const MAX_ERRORS_IN_A_ROW: usize = 3;

/// One artist to look up: its key (the file name hash, the map key) and its name as shown.
type Job = (String, String);

#[derive(Debug, Clone)]
pub enum ArtistArtEvent {
    /// A disk check finished: pictures found, artists still without one, and `misses.json`
    /// when it was read with this batch.
    Checked {
        found: Vec<(String, PathBuf)>,
        missing: Vec<Job>,
        misses: Option<ArtistImageMisses>,
    },
    Fetched(String, Fetched),
    /// A worker found the queue empty, or gave up after repeated errors.
    WorkerDone { gave_up: bool },
    /// A background step with nothing to report (`misses.json` written, a panicked check).
    /// Not `Message::Noop`, which counts as a click and closes open menus.
    Idle,
    /// The `misses.json` write finished (or failed); a newer one may start.
    MissesSaved,
}

#[derive(Debug, Clone)]
pub enum Fetched {
    Saved(PathBuf),
    /// No picture, or one that could not be decoded: recorded in `misses.json`.
    Missed,
    /// A network or disk error: asked again on the next retry.
    Failed,
    /// Deezer was turned off: the worker stops at once.
    Off,
}

#[derive(Default)]
pub struct ArtistArt {
    handles: HashMap<String, Handle>,
    paths: HashMap<String, PathBuf>,
    /// Keys checked or queued this session.
    seen: HashSet<String>,
    /// Keys in `seen` whose lookup failed or was skipped (Deezer off), for [`Self::retry_failed`].
    retry: HashSet<String>,
    /// The whole grid was handed to `ensure_artist_art` since the last library change.
    grid_done: bool,
    misses: Option<ArtistImageMisses>,
    misses_dirty: bool,
    /// A `misses.json` write is in flight; the next one waits for it.
    saving: bool,
    queue: Arc<Mutex<VecDeque<Job>>>,
    workers: usize,
}

impl ArtistArt {
    /// The saved picture of the artist with this key, if any.
    pub fn handle(&self, key: &str) -> Option<&Handle> {
        self.handles.get(key)
    }

    pub fn path(&self, key: &str) -> Option<&PathBuf> {
        self.paths.get(key)
    }

    fn install(&mut self, key: String, path: PathBuf) {
        self.handles.insert(key.clone(), Handle::from_path(&path));
        self.paths.insert(key, path);
    }

    /// Failed or skipped artists are looked up again the next time the grid is shown.
    pub fn retry_failed(&mut self) {
        for key in self.retry.drain() {
            self.seen.remove(&key);
        }
        self.grid_done = false;
    }

    /// The library changed: its new artists are checked the next time the grid is shown.
    pub fn library_changed(&mut self) {
        self.grid_done = false;
    }

    fn defer(&mut self, key: String) {
        self.retry.insert(key);
    }

    fn lock_queue(&self) -> std::sync::MutexGuard<'_, VecDeque<Job>> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Moves the queued artists among `keys` to the front, keeping their order.
    fn prioritize(&self, keys: &[String]) {
        if keys.is_empty() {
            return;
        }
        let mut queue = self.lock_queue();
        if queue.is_empty() {
            return;
        }
        let wanted: HashSet<&str> = keys.iter().map(String::as_str).collect();
        let (mut front, back): (VecDeque<Job>, VecDeque<Job>) =
            queue.drain(..).partition(|(k, _)| wanted.contains(k.as_str()));
        front.extend(back);
        *queue = front;
    }
}

impl App {
    /// Whether the artist grid is what the library page shows.
    fn artist_grid_shown(&self) -> bool {
        self.active_tab == Tab::Library
            && self.library_mode == LibraryMode::Artists
            && !self.artist_detail_open
    }

    /// Indices into `library_artists` of the cards the grid builds (on screen plus overscan).
    fn visible_artist_range(&self) -> std::ops::Range<usize> {
        let (columns, _, card_h) = self.grid_layout(GridArea::Library);
        visible_card_range(
            self.lib_scroll_y,
            self.window_size.height,
            columns,
            card_h,
            self.library_artists.len(),
        )
    }

    /// Checks and queues the artists this session hasn't looked at: `first` (an artist key),
    /// then, with `whole_grid`, every artist, the cards on screen before the rest.
    pub(crate) fn ensure_artist_art(&mut self, first: Option<&str>, whole_grid: bool) -> Task<Message> {
        if whole_grid {
            self.artist_art.grid_done = true;
        }
        let visible = self.visible_artist_range();
        let grid: &[usize] = if whole_grid { &self.library_artists } else { &[] };
        let visible = visible.start.min(grid.len())..visible.end.min(grid.len());
        let order = grid[visible.clone()]
            .iter()
            .chain(&grid[..visible.start])
            .chain(&grid[visible.end..]);
        let mut jobs: Vec<Job> = Vec::new();
        let mut push = |art: &mut ArtistArt, name: &str| {
            if is_generic_artist(name) {
                return;
            }
            let key = artist_key(name);
            if art.seen.insert(key.clone()) {
                jobs.push((key, name.to_owned()));
            }
        };
        if let Some(first) = first
            && let Some(ar) = self.find_artist(first)
        {
            let name = ar.name.clone();
            push(&mut self.artist_art, &name);
        }
        for &idx in order {
            if let Some(ar) = self.artists.get(idx) {
                push(&mut self.artist_art, &ar.name);
            }
        }
        if let Some(first) = first {
            self.artist_art.prioritize(&[first.to_owned()]);
        }
        if jobs.is_empty() {
            return Task::none();
        }
        let read_misses = self.artist_art.misses.is_none();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || check_on_disk(jobs, read_misses))
                    .await
                    .ok()
            },
            |ev| Message::ArtistArt(ev.unwrap_or(ArtistArtEvent::Idle)),
        )
    }

    /// The queued artists the user is looking at go first: the open artist page, else the
    /// cards on screen (called after a grid scroll and when new jobs are queued).
    pub(crate) fn prioritize_visible_artists(&mut self) {
        if self.artist_art.lock_queue().is_empty() {
            return;
        }
        if self.artist_detail_open {
            if let Some(key) = self.selected_artist.clone() {
                self.artist_art.prioritize(&[key]);
            }
            return;
        }
        if !self.artist_grid_shown() {
            return;
        }
        let keys: Vec<String> = self
            .library_artists
            .get(self.visible_artist_range())
            .unwrap_or_default()
            .iter()
            .filter_map(|&i| self.artists.get(i))
            .map(|ar| artist_key(&ar.name))
            .collect();
        self.artist_art.prioritize(&keys);
    }

    /// Runs after every message: the first time the grid is shown since the library changed (or
    /// a retry), its artists are checked. Cheap otherwise: two flag reads.
    pub(crate) fn ensure_artist_grid_art(&mut self) -> Task<Message> {
        if self.artist_art.grid_done || !self.artist_grid_shown() {
            return Task::none();
        }
        self.ensure_artist_art(None, true)
    }

    pub(crate) fn handle_artist_art(&mut self, ev: ArtistArtEvent) -> Task<Message> {
        match ev {
            ArtistArtEvent::Idle => Task::none(),
            ArtistArtEvent::Checked {
                found,
                missing,
                misses,
            } => {
                // A later batch may carry a second read of the file; the first one, with the
                // misses recorded since, wins.
                if let Some(m) = misses
                    && self.artist_art.misses.is_none()
                {
                    self.artist_art.misses = Some(m);
                }
                let mut tint = Task::none();
                for (key, path) in found {
                    if self.artist_detail_open && self.selected_artist.as_deref() == Some(&key) {
                        tint = self.request_tint(format!("artist:{key}"), Some(path.clone()));
                    }
                    self.artist_art.install(key, path);
                }
                if !self.settings.artwork_deezer {
                    // Looked up again once Deezer is turned back on.
                    for (key, _) in missing {
                        self.artist_art.defer(key);
                    }
                    return tint;
                }
                let now = now_unix_u64();
                let misses = self.artist_art.misses.as_ref();
                let fetch: Vec<Job> = missing
                    .into_iter()
                    .filter(|(key, _)| !misses.is_some_and(|m| m.is_fresh(key, now)))
                    .collect();
                if fetch.is_empty() {
                    return tint;
                }
                self.artist_art.lock_queue().extend(fetch);
                self.prioritize_visible_artists();
                Task::batch([tint, self.start_artist_workers()])
            }
            ArtistArtEvent::Fetched(key, result) => {
                match result {
                    Fetched::Saved(path) => {
                        // The open artist page takes its tint from the new picture.
                        let tint = (self.artist_detail_open
                            && self.selected_artist.as_deref() == Some(key.as_str()))
                        .then(|| self.request_tint(format!("artist:{key}"), Some(path.clone())));
                        self.artist_art.install(key, path);
                        return tint.unwrap_or_else(Task::none);
                    }
                    Fetched::Missed => {
                        let misses = self.artist_art.misses.get_or_insert_default();
                        misses.misses.insert(key, now_unix_u64());
                        self.artist_art.misses_dirty = true;
                    }
                    Fetched::Failed | Fetched::Off => self.artist_art.defer(key),
                }
                Task::none()
            }
            ArtistArtEvent::WorkerDone { gave_up } => {
                self.artist_art.workers = self.artist_art.workers.saturating_sub(1);
                if gave_up {
                    let dropped: Vec<Job> = self.artist_art.lock_queue().drain(..).collect();
                    for (key, _) in dropped {
                        self.artist_art.defer(key);
                    }
                }
                Task::batch([self.start_artist_workers(), self.save_artist_misses()])
            }
            ArtistArtEvent::MissesSaved => {
                self.artist_art.saving = false;
                self.save_artist_misses()
            }
        }
    }

    /// Writes `misses.json` once the workers are idle, one write at a time (a newer write
    /// waits for the one in flight, so an older snapshot never lands last).
    fn save_artist_misses(&mut self) -> Task<Message> {
        let art = &mut self.artist_art;
        if art.workers > 0 || art.saving || !art.misses_dirty {
            return Task::none();
        }
        let Some(mut misses) = art.misses.clone() else {
            return Task::none();
        };
        art.misses_dirty = false;
        art.saving = true;
        Task::perform(
            async move {
                let _ = tokio::task::spawn_blocking(move || {
                    misses.prune(now_unix_u64());
                    if let Err(e) = misses.save() {
                        tracing::warn!(error = %e, "artist misses not saved");
                    }
                })
                .await;
            },
            |()| Message::ArtistArt(ArtistArtEvent::MissesSaved),
        )
    }

    fn start_artist_workers(&mut self) -> Task<Message> {
        let queued = self.artist_art.lock_queue().len();
        let mut tasks = Vec::new();
        while self.artist_art.workers < WORKERS.min(queued) {
            self.artist_art.workers += 1;
            tasks.push(Task::run(
                fetch_worker(Arc::clone(&self.artist_art.queue)),
                Message::ArtistArt,
            ));
        }
        Task::batch(tasks)
    }
}

/// Splits `jobs` into artists with a picture on disk and those without one. Blocking.
fn check_on_disk(jobs: Vec<Job>, read_misses: bool) -> ArtistArtEvent {
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for (key, name) in jobs {
        let path = artist_image_path(&key);
        if path.is_file() {
            found.push((key, path));
        } else {
            missing.push((key, name));
        }
    }
    ArtistArtEvent::Checked {
        found,
        missing,
        misses: read_misses.then(ArtistImageMisses::load),
    }
}

/// Fetches and saves one picture. Blocking.
fn fetch_one(key: &str, name: &str) -> Fetched {
    static NEVER: AtomicBool = AtomicBool::new(false);
    match shared_resolver().fetch_artist_picture(name, &NEVER) {
        ArtistPicture::Found(bytes) => match save_artist_image(key, &bytes) {
            Ok(path) => Fetched::Saved(path),
            Err(rustygrade_core::covers::CoverError::Io(e)) => {
                tracing::warn!(error = %e, "artist picture not saved");
                Fetched::Failed
            }
            Err(_) => Fetched::Missed,
        },
        ArtistPicture::NotFound => Fetched::Missed,
        ArtistPicture::Unavailable => Fetched::Off,
        ArtistPicture::Transient => Fetched::Failed,
    }
}

/// Takes artists off `queue` one at a time until it is empty, reporting each one.
fn fetch_worker(
    queue: Arc<Mutex<VecDeque<Job>>>,
) -> impl iced::futures::Stream<Item = ArtistArtEvent> {
    iced::stream::channel(
        4,
        move |mut out: iced::futures::channel::mpsc::Sender<ArtistArtEvent>| async move {
            let mut errors = 0;
            loop {
                let next = queue.lock().unwrap_or_else(|p| p.into_inner()).pop_front();
                let Some((key, name)) = next else {
                    let _ = out.send(ArtistArtEvent::WorkerDone { gave_up: false }).await;
                    return;
                };
                let job_key = key.clone();
                let result = tokio::task::spawn_blocking(move || fetch_one(&job_key, &name))
                    .await
                    .unwrap_or(Fetched::Failed);
                errors = match result {
                    Fetched::Failed => errors + 1,
                    Fetched::Off => MAX_ERRORS_IN_A_ROW,
                    Fetched::Saved(_) | Fetched::Missed => 0,
                };
                if out.send(ArtistArtEvent::Fetched(key, result)).await.is_err() {
                    return;
                }
                if errors >= MAX_ERRORS_IN_A_ROW {
                    let _ = out.send(ArtistArtEvent::WorkerDone { gave_up: true }).await;
                    return;
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(k: &str) -> Job {
        (k.to_owned(), k.to_uppercase())
    }

    #[test]
    fn prioritize_moves_wanted_jobs_to_the_front_in_order() {
        let art = ArtistArt::default();
        art.lock_queue()
            .extend(["a", "b", "c", "d", "e"].map(job));
        art.prioritize(&["d".to_owned(), "b".to_owned(), "zz".to_owned()]);
        let keys: Vec<String> = art.lock_queue().iter().map(|(k, _)| k.clone()).collect();
        assert_eq!(keys, ["b", "d", "a", "c", "e"]);
    }
}
