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
//! 3. Up to [`WORKERS`] background streams take artists off the queue, ask the services enabled
//!    in Settings > Artist pictures in turn (`OnlineArtworkResolver::fetch_artist_picture`:
//!    NetEase, TheAudioDB, fanart.tv, Discogs, Deezer), save the picture, and report each
//!    result, so cards switch from their generic artist placeholder to the picture one by one.
//!
//! An artist without a picture is written to `misses.json` (retried after 30 days). Network
//! errors are not: the artist waits in `retry` until the Artists chip is clicked again or a
//! service is turned back on (a library change alone doesn't retry, so an offline machine isn't
//! asked again on every rescan). Three errors in a row (offline, rate limited) stop the queue the
//! same way. Turning a service on or entering a key forgets the misses, so artists the earlier
//! services had nothing for are asked again. With every service off, nothing is fetched and
//! saved pictures still show.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use iced::Task;
use iced::futures::SinkExt;
use iced::widget::image::Handle;
use rustygrade_core::artist_images::{
    ArtistImageMisses, clear_artist_images, resolve_artist_image_path, save_artist_image,
};
use rustygrade_linux::artwork_lookup::{
    ArtistPicture, ArtistSources, is_generic_artist, now_unix_u64, shared_resolver,
};

use crate::library_view::artist_key;
use crate::pages::{GridArea, visible_card_range};
use crate::{App, LibraryMode, Message, Tab};

/// Background fetch streams running at once. Each service keeps its own request gap, so a
/// second stream mostly overlaps one service's wait with another's download.
const WORKERS: usize = 2;
/// Consecutive network errors after which the queue is dropped until the tab opens again.
const MAX_ERRORS_IN_A_ROW: usize = 3;

/// One artist to look up: its key (the file name hash, the map key) and its name as shown.
type Job = (String, String);

/// A service in Settings > Artist pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtistSource {
    Deezer,
    Netease,
    TheAudioDb,
    Fanart,
    Discogs,
}

/// A key field in Settings > Artist pictures (the Discogs token is shared with album artwork).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtistKey {
    TheAudioDb,
    Fanart,
}

#[derive(Debug, Clone)]
pub enum ArtistArtEvent {
    /// A disk check finished: pictures found `(key, path, is_custom)`, artists still without one,
    /// and `misses.json` when it was read with this batch.
    Checked {
        found: Vec<(String, PathBuf, bool)>,
        missing: Vec<Job>,
        misses: Option<ArtistImageMisses>,
        epoch: u64,
    },
    /// Cached artist pictures and `misses.json` were deleted on disk.
    Cleared(u64),
    /// One artist's result, with the [`ArtistArt::epoch`] its lookup started in.
    Fetched(String, Fetched, u64),
    /// A worker found the queue empty, or gave up after repeated errors in `epoch`.
    WorkerDone { gave_up: bool, epoch: u64 },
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
    /// Every service was turned off: the worker stops at once.
    Off,
}

#[derive(Default)]
pub struct ArtistArt {
    handles: HashMap<String, Handle>,
    paths: HashMap<String, PathBuf>,
    /// Keys whose picture was explicitly chosen by the user (`c_*.jpg`). Never overwritten by
    /// auto-fetching or cleared by normal artist-picture refreshes.
    custom: HashSet<String>,
    /// Keys checked or queued this session.
    seen: HashSet<String>,
    /// Keys in `seen` whose lookup failed or was skipped (all services off), for
    /// [`Self::retry_failed`].
    retry: HashSet<String>,
    /// The whole grid was handed to `ensure_artist_art` since the last library change.
    grid_done: bool,
    misses: Option<ArtistImageMisses>,
    misses_dirty: bool,
    /// A `misses.json` write is in flight; the next one waits for it.
    saving: bool,
    queue: Arc<Mutex<VecDeque<Job>>>,
    workers: usize,
    /// The services last applied, to tell when one is added.
    sources: ArtistSources,
    /// Bumped when a service is added or the cache is cleared: a miss from a lookup started before
    /// that is not recorded (the artist is asked again).
    epoch: Arc<AtomicU64>,
    /// Epoch of the latest full cache clear: even `Fetched::Saved` / `Checked` from before this
    /// epoch are discarded so stale pictures cannot reappear after a refresh.
    clear_epoch: u64,
    /// A disk clear is in flight; hold off queuing new disk checks until it completes.
    clearing: bool,
}

impl ArtistArt {
    /// The saved picture of the artist with this key, if any.
    pub fn handle(&self, key: &str) -> Option<&Handle> {
        self.handles.get(key)
    }

    pub fn path(&self, key: &str) -> Option<&PathBuf> {
        self.paths.get(key)
    }

    pub fn is_custom(&self, key: &str) -> bool {
        self.custom.contains(key)
    }

    fn install(&mut self, key: String, path: PathBuf, is_custom: bool) {
        self.handles.insert(key.clone(), Handle::from_path(&path));
        self.paths.insert(key.clone(), path);
        if is_custom {
            self.custom.insert(key);
        } else {
            self.custom.remove(&key);
        }
    }

    fn install_custom_bytes(&mut self, key: String, path: PathBuf, bytes: Vec<u8>) {
        self.handles.insert(key.clone(), Handle::from_bytes(bytes));
        self.paths.insert(key.clone(), path);
        self.custom.insert(key.clone());
        self.seen.insert(key.clone());
        self.retry.remove(&key);
    }

    /// Failed or skipped artists are looked up again the next time the grid is shown.
    pub fn retry_failed(&mut self) {
        for key in self.retry.drain() {
            self.seen.remove(&key);
        }
        self.grid_done = false;
    }

    pub fn starting_with(sources: ArtistSources) -> Self {
        Self {
            sources,
            ..Self::default()
        }
    }

    /// A service was added (turned on, or given a key): every artist without a picture is
    /// asked again, the recorded misses included. Saved pictures stay.
    fn sources_changed(&mut self) {
        self.epoch.fetch_add(1, Ordering::Relaxed);
        self.misses = Some(ArtistImageMisses::default());
        self.misses_dirty = true;
        self.lock_queue().clear();
        let paths = &self.paths;
        self.seen.retain(|k| paths.contains_key(k));
        self.retry.clear();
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
    /// Hands the artist services in settings to the resolver; when one was added, the artists
    /// without a picture are asked again (see [`ArtistArt::sources_changed`]).
    pub(crate) fn apply_artist_sources(&mut self) -> Task<Message> {
        let next = ArtistSources::from_settings(&self.settings);
        shared_resolver().set_artist_sources(next.clone());
        let widened = next.widens(&self.artist_art.sources);
        self.artist_art.sources = next;
        if !widened {
            return Task::none();
        }
        self.artist_art.sources_changed();
        self.save_artist_misses()
    }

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

    /// Clears auto-fetched artist pictures and misses (in memory and on disk) so artists are
    /// re-fetched with the current settings and lookup rules. User-customized pictures (`c_*.jpg`)
    /// are preserved.
    pub(crate) fn refresh_artist_pictures(&mut self) -> Task<Message> {
        let next_epoch = self.artist_art.epoch.fetch_add(1, Ordering::Relaxed) + 1;
        self.artist_art.clear_epoch = next_epoch;
        self.artist_art.clearing = true;
        let custom = &self.artist_art.custom;
        self.artist_art.handles.retain(|k, _| custom.contains(k));
        self.artist_art.paths.retain(|k, _| custom.contains(k));
        self.artist_art.seen.retain(|k| custom.contains(k));
        self.artist_art.retry.clear();
        self.artist_art.misses = Some(ArtistImageMisses::default());
        self.artist_art.misses_dirty = false;
        self.artist_art.grid_done = false;
        self.artist_art.lock_queue().clear();
        Task::perform(
            async move {
                let _ = tokio::task::spawn_blocking(clear_artist_images).await;
                next_epoch
            },
            |epoch| Message::ArtistArt(ArtistArtEvent::Cleared(epoch)),
        )
    }

    /// Installs a user-customized artist picture immediately in memory and updates the detail tint
    /// if that artist's page is open.
    pub(crate) fn apply_custom_artist_image(
        &mut self,
        key: String,
        path: PathBuf,
        bytes: Vec<u8>,
    ) -> Task<Message> {
        self.artist_art.install_custom_bytes(key.clone(), path.clone(), bytes);
        if let Some(misses) = &mut self.artist_art.misses
            && misses.misses.remove(&key).is_some()
        {
            self.artist_art.misses_dirty = true;
        }
        self.invalidate_tint_prefix(&format!("artist:{key}\u{1}"));
        let tint = if self.artist_detail_open && self.selected_artist.as_deref() == Some(&key) {
            self.request_tint(format!("artist:{key}"), Some(path))
        } else {
            Task::none()
        };
        Task::batch([tint, self.save_artist_misses()])
    }

    /// Resets a user-customized artist picture back to the auto-fetched image (or queues a fresh
    /// automatic lookup when no auto-fetched image exists on disk).
    pub(crate) fn apply_reset_artist_image(
        &mut self,
        key: String,
        fallback: Option<PathBuf>,
    ) -> Task<Message> {
        self.artist_art.custom.remove(&key);
        self.invalidate_tint_prefix(&format!("artist:{key}\u{1}"));
        if let Some(path) = fallback {
            self.artist_art.install(key.clone(), path.clone(), false);
            if self.artist_detail_open && self.selected_artist.as_deref() == Some(&key) {
                return self.request_tint(format!("artist:{key}"), Some(path));
            }
            return Task::none();
        }
        self.artist_art.handles.remove(&key);
        self.artist_art.paths.remove(&key);
        self.artist_art.seen.remove(&key);
        self.artist_art.retry.remove(&key);
        if let Some(misses) = &mut self.artist_art.misses
            && misses.misses.remove(&key).is_some()
        {
            self.artist_art.misses_dirty = true;
        }
        if self.artist_detail_open && self.selected_artist.as_deref() == Some(&key) {
            self.detail_tint = None;
        }
        Task::batch([
            self.ensure_artist_art(Some(&key), false),
            self.save_artist_misses(),
        ])
    }

    /// Checks and queues the artists this session hasn't looked at: `first` (an artist key),
    /// then, with `whole_grid`, every artist, the cards on screen before the rest.
    pub(crate) fn ensure_artist_art(&mut self, first: Option<&str>, whole_grid: bool) -> Task<Message> {
        if self.artist_art.clearing {
            return Task::none();
        }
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
        let epoch = self.artist_art.epoch.load(Ordering::Relaxed);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || check_on_disk(jobs, read_misses, epoch))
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
            ArtistArtEvent::Cleared(epoch) => {
                if epoch == self.artist_art.clear_epoch {
                    self.artist_art.clearing = false;
                    self.artist_art.grid_done = false;
                    if self.artist_detail_open
                        && let Some(key) = self.selected_artist.clone()
                    {
                        return self.ensure_artist_art(Some(&key), false);
                    }
                    return self.ensure_artist_grid_art();
                }
                Task::none()
            }
            ArtistArtEvent::Checked {
                found,
                missing,
                misses,
                epoch,
            } => {
                if epoch < self.artist_art.clear_epoch {
                    return Task::none();
                }
                // A later batch may carry a second read of the file; the first one, with the
                // misses recorded since, wins.
                if let Some(m) = misses
                    && self.artist_art.misses.is_none()
                {
                    self.artist_art.misses = Some(m);
                }
                let mut tint = Task::none();
                for (key, path, is_custom) in found {
                    if self.artist_art.custom.contains(&key) && !is_custom {
                        continue;
                    }
                    if self.artist_detail_open && self.selected_artist.as_deref() == Some(&key) {
                        tint = self.request_tint(format!("artist:{key}"), Some(path.clone()));
                    }
                    self.artist_art.install(key, path, is_custom);
                }
                if !self.artist_art.sources.any_ready() {
                    // Looked up again once a service is turned back on.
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
            ArtistArtEvent::Fetched(key, result, epoch) => {
                if epoch < self.artist_art.clear_epoch {
                    return Task::none();
                }
                if !matches!(result, Fetched::Saved(_))
                    && epoch != self.artist_art.epoch.load(Ordering::Relaxed)
                {
                    // Asked before a service was added; the re-check queues it again.
                    return Task::none();
                }
                match result {
                    Fetched::Saved(path) => {
                        // Never overwrite an artist picture customized by the user.
                        if self.artist_art.custom.contains(&key) {
                            return Task::none();
                        }
                        // The open artist page takes its tint from the new picture.
                        let tint = (self.artist_detail_open
                            && self.selected_artist.as_deref() == Some(key.as_str()))
                        .then(|| self.request_tint(format!("artist:{key}"), Some(path.clone())));
                        self.artist_art.install(key, path, false);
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
            ArtistArtEvent::WorkerDone { gave_up, epoch } => {
                self.artist_art.workers = self.artist_art.workers.saturating_sub(1);
                if gave_up && epoch == self.artist_art.epoch.load(Ordering::Relaxed) {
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
                fetch_worker(
                    Arc::clone(&self.artist_art.queue),
                    Arc::clone(&self.artist_art.epoch),
                ),
                Message::ArtistArt,
            ));
        }
        Task::batch(tasks)
    }
}

/// Splits `jobs` into artists with a picture on disk (custom or auto) and those without one. Blocking.
fn check_on_disk(jobs: Vec<Job>, read_misses: bool, epoch: u64) -> ArtistArtEvent {
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for (key, name) in jobs {
        if let Some((path, is_custom)) = resolve_artist_image_path(&key) {
            found.push((key, path, is_custom));
        } else {
            missing.push((key, name));
        }
    }
    ArtistArtEvent::Checked {
        found,
        missing,
        misses: read_misses.then(ArtistImageMisses::load),
        epoch,
    }
}

/// Fetches and saves one picture unless `epoch` advanced past `started` meanwhile (e.g. cache
/// cleared). Blocking.
fn fetch_one(key: &str, name: &str, started: u64, epoch: &AtomicU64) -> Fetched {
    static NEVER: AtomicBool = AtomicBool::new(false);
    match shared_resolver().fetch_artist_picture(name, &NEVER) {
        ArtistPicture::Found(bytes) => {
            if epoch.load(Ordering::Relaxed) != started {
                return Fetched::Failed;
            }
            match save_artist_image(key, &bytes) {
                Ok(path) => Fetched::Saved(path),
                Err(rustygrade_core::covers::CoverError::Io(e)) => {
                    tracing::warn!(error = %e, "artist picture not saved");
                    Fetched::Failed
                }
                Err(_) => Fetched::Missed,
            }
        }
        ArtistPicture::NotFound => Fetched::Missed,
        ArtistPicture::Unavailable => Fetched::Off,
        ArtistPicture::Transient => Fetched::Failed,
    }
}

/// Takes artists off `queue` one at a time until it is empty, reporting each one.
fn fetch_worker(
    queue: Arc<Mutex<VecDeque<Job>>>,
    epoch: Arc<AtomicU64>,
) -> impl iced::futures::Stream<Item = ArtistArtEvent> {
    iced::stream::channel(
        4,
        move |mut out: iced::futures::channel::mpsc::Sender<ArtistArtEvent>| async move {
            let mut errors = 0;
            let mut last_epoch = epoch.load(Ordering::Relaxed);
            loop {
                let next = queue.lock().unwrap_or_else(|p| p.into_inner()).pop_front();
                let Some((key, name)) = next else {
                    let _ = out
                        .send(ArtistArtEvent::WorkerDone {
                            gave_up: false,
                            epoch: last_epoch,
                        })
                        .await;
                    return;
                };
                let started = epoch.load(Ordering::Relaxed);
                if started != last_epoch {
                    errors = 0;
                    last_epoch = started;
                }
                let job_key = key.clone();
                let job_epoch = Arc::clone(&epoch);
                let result = tokio::task::spawn_blocking(move || {
                    fetch_one(&job_key, &name, started, &job_epoch)
                })
                .await
                .unwrap_or(Fetched::Failed);
                let current = epoch.load(Ordering::Relaxed);
                if current != started {
                    // Sources widened mid-fetch: don't let a stale failure or Off abort the new epoch.
                    errors = 0;
                    last_epoch = current;
                } else {
                    errors = match result {
                        Fetched::Failed => errors + 1,
                        Fetched::Off => MAX_ERRORS_IN_A_ROW,
                        Fetched::Saved(_) | Fetched::Missed => 0,
                    };
                }
                if out.send(ArtistArtEvent::Fetched(key, result, started)).await.is_err() {
                    return;
                }
                if errors >= MAX_ERRORS_IN_A_ROW {
                    let _ = out
                        .send(ArtistArtEvent::WorkerDone {
                            gave_up: true,
                            epoch: started,
                        })
                        .await;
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
