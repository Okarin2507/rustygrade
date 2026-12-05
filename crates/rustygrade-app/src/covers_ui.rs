use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use iced::widget::{container, image, text};
use iced::{Alignment, Background, Color, ContentFit, Element, Length};
use rustygrade_core::{Album, CollectionsData, CoverPaths, PlaylistCovers};

use crate::theme;

/// Maximum full-resolution handles retained for paths outside the album snapshot (tag previews,
/// ad-hoc player covers). Album covers use lazy path slots and iced's texture cache instead.
pub const MAX_FULL_COVERS: usize = 8;

/// Content-addressed `c_<hex>.<ext>` files are written with their true extension by
/// `rustygrade-core`; a resync cannot change their bytes (the hash is the name).
pub fn is_content_addressed(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        n.starts_with("c_")
            && n[2..]
                .split('.')
                .next()
                .is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}

/// Covers are sometimes PNG/WebP data saved under a `.jpg` name; iced's path loader picks its
/// decoder from the extension and then fails. Return the file bytes only for that mismatch.
pub(crate) fn sniff_mismatched_bytes(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    if is_content_addressed(path) {
        return None;
    }
    let mut head = [0u8; 12];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .ok()?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_png = head.starts_with(&[0x89, b'P', b'N', b'G']);
    let is_jpeg = head.starts_with(&[0xFF, 0xD8]);
    let is_webp = &head[..4] == b"RIFF" && &head[8..12] == b"WEBP";
    let mismatch = (is_png && ext != "png")
        || (is_jpeg && !matches!(ext.as_str(), "jpg" | "jpeg"))
        || (is_webp && ext != "webp");
    if mismatch {
        std::fs::read(path).ok()
    } else {
        None
    }
}

fn sniff_mismatched_handle(path: &Path) -> Option<image::Handle> {
    sniff_mismatched_bytes(path).map(image::Handle::from_bytes)
}

/// Album cover paths for one library snapshot, with one lazily initialized handle slot per path.
///
/// Building this is a path clone and a hash per cover, so it runs in the library snapshot's
/// `spawn_blocking`. `c_*` paths are never read: they are written with the right extension and
/// only materialize `Handle::from_path` when a visible card asks. Legacy paths are header-sniffed
/// in the same blocking task; only a format/extension mismatch is read as bytes (iced picks a
/// path decoder by extension). iced owns the real image worker and trims textures that the
/// current frame no longer references.
#[derive(Debug, Default)]
pub struct AlbumCovers {
    /// Preferred thumb (or full when there is no thumb) per album, materialized on first draw.
    slots: HashMap<PathBuf, OnceLock<image::Handle>>,
    /// Distinct non-`c_*` `cover_full_path`s whose image header disagrees with their extension.
    mismatched_fulls: HashMap<PathBuf, image::Handle>,
    /// Every thumb/full path referenced by the snapshot, including legacy full paths that are not
    /// in `slots`; retention/invalidation still need to know they are live.
    live: HashSet<PathBuf>,
}

impl AlbumCovers {
    pub fn build(albums: &[Album]) -> Self {
        let mut slots: HashMap<PathBuf, OnceLock<image::Handle>> =
            HashMap::with_capacity(albums.len());
        let mut mismatched_fulls: HashMap<PathBuf, image::Handle> = HashMap::new();
        let mut live = HashSet::with_capacity(albums.len() * 2);
        let mut sniffed: HashSet<&Path> = HashSet::with_capacity(albums.len());
        for album in albums {
            for path in [
                album.cover_thumb_path.as_ref(),
                album.cover_full_path.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                live.insert(path.clone());
            }
            // Only the preferred path is preloaded; the other one falls back through `get_first`
            // exactly like the old `sync_albums` behaviour. A legacy header is sniffed once per
            // snapshot path even when thumb == full or albums share a cover.
            let Some(preferred) = album
                .cover_thumb_path
                .as_ref()
                .or(album.cover_full_path.as_ref())
            else {
                continue;
            };
            let slot = slots.entry(preferred.clone()).or_default();
            if slot.get().is_none()
                && sniffed.insert(preferred.as_path())
                && let Some(handle) = sniff_mismatched_handle(preferred)
            {
                let _ = slot.set(handle);
            }
            if let Some(full) = album.cover_full_path.as_ref()
                && full != preferred
                && !is_content_addressed(full)
                && sniffed.insert(full.as_path())
                && let Some(handle) = sniff_mismatched_handle(full)
            {
                mismatched_fulls.insert(full.clone(), handle);
            }
        }
        Self {
            slots,
            mismatched_fulls,
            live,
        }
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.live.contains(path)
    }

    fn has_slot(&self, path: &Path) -> bool {
        self.slots.contains_key(path)
    }

    fn has_mismatched_full(&self, path: &Path) -> bool {
        self.mismatched_fulls.contains_key(path)
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Lazily creates the path handle. `Handle::from_path` only hashes the path; iced's worker
    /// does the file read and decode off the UI thread.
    fn handle(&self, path: &Path) -> Option<&image::Handle> {
        if let Some(handle) = self.mismatched_fulls.get(path) {
            return Some(handle);
        }
        self.slots
            .get(path)
            .map(|slot| slot.get_or_init(|| image::Handle::from_path(path)))
    }

    /// Whether a frame already materialized a handle for this path.
    fn is_initialized(&self, path: &Path) -> bool {
        self.mismatched_fulls.contains_key(path)
            || self
                .slots
                .get(path)
                .is_some_and(|slot| slot.get().is_some())
    }
}

#[derive(Default)]
pub struct CoverCache {
    /// Album cover slots from the latest library snapshot, rebuilt off the UI thread.
    album_covers: Option<Arc<AlbumCovers>>,
    /// Handles for paths outside the album snapshot (playlist covers, ...).
    thumbs: HashMap<PathBuf, OnceLock<image::Handle>>,
    fulls: HashMap<PathBuf, image::Handle>,
    full_lru: VecDeque<PathBuf>,
    playlist_live: HashSet<PathBuf>,
    /// Legacy (non-`c_*`) paths whose handle has been materialized; kept across snapshot swaps
    /// so an in-flight reload or invalidation right after `LibraryLoaded` still knows iced may
    /// hold a path-hashed texture for the file.
    loaded_legacy: RefCell<HashSet<PathBuf>>,
    /// A legacy cover that vanished while its re-read was in flight; hide its stale path handle.
    hidden: HashSet<PathBuf>,
    /// A legacy cover re-read as bytes after its path stayed the same but its content changed,
    /// or an external playlist cover whose bytes disagreed with its file extension.
    /// `Handle::from_path` ids are hashed paths, so iced would keep the old texture; the bytes
    /// handle gets a unique id instead.
    overrides: HashMap<PathBuf, image::Handle>,
    /// Monotonic generation for legacy cover reloads, tracked per path so overlapping reloads
    /// drop stale completions without dropping disjoint concurrent reloads.
    reload_gen: u64,
    pending_reloads: HashMap<PathBuf, u64>,
    /// Dedicated single slot for the open tag editor preview; excluded from `retain_live`.
    preview: Option<(PathBuf, image::Handle)>,
    /// Playlist cover full path -> thumbnail path, computed once in `sync_collections` so the
    /// sidebar/search/page views do no `thumb_for`/`exists` work per frame.
    full_to_thumb: HashMap<PathBuf, PathBuf>,
}

/// A legacy cover path whose bytes must be re-read off the UI thread after a cover change.
/// Content-addressed `c_*` covers are never part of this: their path changes with their content.
#[derive(Debug, Clone)]
pub struct ReloadTarget {
    pub path: PathBuf,
}

impl CoverCache {
    fn record_legacy(&self, path: &Path) {
        if is_content_addressed(path) {
            return;
        }
        let already = self.loaded_legacy.borrow().contains(path);
        if !already {
            self.loaded_legacy.borrow_mut().insert(path.to_path_buf());
        }
    }

    fn insert_thumb_lazy(&mut self, path: PathBuf) {
        if self
            .album_covers
            .as_ref()
            .is_some_and(|covers| covers.has_slot(&path))
            || self.thumbs.contains_key(&path)
        {
            return;
        }
        // Content-addressed covers reuse a single file for both thumb and full views; keep an
        // already-loaded full handle instead of creating a second slot for it.
        if let Some(handle) = self.fulls.remove(&path) {
            self.full_lru.retain(|p| p != &path);
            self.thumbs.insert(path, OnceLock::from(handle));
            return;
        }
        self.thumbs.entry(path).or_default();
    }

    fn retain_live(&mut self) {
        let album_covers = self.album_covers.as_deref();
        let playlist_live = &self.playlist_live;
        let live = |path: &PathBuf| {
            album_covers.is_some_and(|covers| covers.contains(path)) || playlist_live.contains(path)
        };
        self.thumbs.retain(|path, _| {
            playlist_live.contains(path)
                || (live(path) && !album_covers.is_some_and(|covers| covers.has_slot(path)))
        });
        self.fulls.retain(|path, _| live(path));
        self.full_lru.retain(|path| live(path));
        self.overrides.retain(|path, _| live(path));
        self.hidden.retain(|path| live(path));
        self.loaded_legacy.get_mut().retain(|path| live(path));
        self.pending_reloads.retain(|path, _| live(path));
    }

    /// Installs the cover slots built with a library snapshot. The snapshot path clones happened
    /// off the UI thread; this is an `Arc` swap plus retention of the small non-album maps. The
    /// previous map is returned so the caller can free it on a blocking thread.
    pub fn install_album_covers(&mut self, covers: Arc<AlbumCovers>) -> Option<Arc<AlbumCovers>> {
        let _span = tracing::debug_span!("covers_install_albums", covers = covers.len()).entered();
        let old = self.album_covers.replace(covers);
        self.retain_live();
        old
    }

    /// Test helper: installs a synchronously built snapshot.
    #[cfg(test)]
    pub fn sync_albums(&mut self, albums: &[Album]) {
        let _ = self.install_album_covers(Arc::new(AlbumCovers::build(albums)));
    }

    /// Registers custom playlist covers (thumbnails) from `collections`, returning any non-`c_*`
    /// paths not already overridden so the caller can header-sniff them off the UI thread.
    pub fn sync_collections(&mut self, collections: &CollectionsData) -> Vec<PathBuf> {
        let _span = tracing::debug_span!("covers_sync_collections").entered();
        self.playlist_live.clear();
        self.full_to_thumb.clear();
        let mut to_sniff = Vec::new();
        let mut seen = HashSet::new();
        for p in &collections.playlists {
            let Some(full) = CoverPaths::to_local_path(p.cover_art.as_deref()) else {
                continue;
            };
            let thumb = PlaylistCovers::thumb_for(&full);
            self.playlist_live.insert(full.clone());
            self.playlist_live.insert(thumb.clone());
            self.insert_thumb_lazy(thumb.clone());
            if !is_content_addressed(&full)
                && !self.overrides.contains_key(&full)
                && seen.insert(full.clone())
            {
                to_sniff.push(full.clone());
            }
            if thumb != full
                && !is_content_addressed(&thumb)
                && !self.overrides.contains_key(&thumb)
                && seen.insert(thumb.clone())
            {
                to_sniff.push(thumb.clone());
            }
            self.full_to_thumb.insert(full, thumb);
        }
        self.retain_live();
        to_sniff
    }

    /// Installs bytes handles for external playlist covers whose format disagrees with their file
    /// extension, skipping paths that are no longer live or already have a reload in flight.
    pub fn apply_playlist_sniffed(&mut self, items: Vec<(PathBuf, Vec<u8>)>) {
        for (path, bytes) in items {
            if !self.playlist_live.contains(&path) || self.pending_reloads.contains_key(&path) {
                continue;
            }
            self.hidden.remove(&path);
            if self.fulls.remove(&path).is_some() {
                self.full_lru.retain(|p| p != &path);
            }
            self.overrides
                .insert(path.clone(), image::Handle::from_bytes(bytes));
            if !is_content_addressed(&path) {
                self.loaded_legacy.get_mut().insert(path);
            }
        }
    }

    /// Cached handle for a playlist cover: thumbnail first unless `prefer_full` (large headers).
    /// Unlike `PlaylistCovers::thumb_for` this never touches the filesystem.
    pub fn get_playlist_cover(&self, full: &Path, prefer_full: bool) -> Option<&image::Handle> {
        let thumb = self
            .full_to_thumb
            .get(full)
            .map(PathBuf::as_path)
            .unwrap_or(full);
        if prefer_full {
            self.get_first(&[Some(full), Some(thumb)])
        } else {
            self.get_first(&[Some(thumb), Some(full)])
        }
    }

    /// Warms the cover path a card will ask for. A path already in the album snapshot is a no-op;
    /// a newly added/migrated album gets a lazy slot without doing disk I/O.
    pub fn ensure_album(&mut self, album: &Album) {
        if let Some(path) = album
            .cover_thumb_path
            .as_deref()
            .or(album.cover_full_path.as_deref())
        {
            self.ensure_thumb(path);
        }
    }

    pub fn ensure_thumb(&mut self, path: &Path) {
        self.hidden.remove(path);
        if self
            .album_covers
            .as_ref()
            .is_some_and(|covers| covers.has_slot(path))
            || self.thumbs.contains_key(path)
            || self.overrides.contains_key(path)
        {
            return;
        }
        // Content-addressed covers reuse a single file for both thumb and full views;
        // promote an already-loaded full handle instead of creating a second slot for it.
        if let Some(handle) = self.fulls.remove(path) {
            self.full_lru.retain(|p| p != path);
            self.thumbs
                .insert(path.to_path_buf(), OnceLock::from(handle));
            return;
        }
        if !is_content_addressed(path) {
            self.loaded_legacy.get_mut().insert(path.to_path_buf());
        }
        self.thumbs.insert(
            path.to_path_buf(),
            OnceLock::from(image::Handle::from_path(path)),
        );
    }

    pub fn ensure_full(&mut self, path: &Path) {
        self.hidden.remove(path);
        if self
            .album_covers
            .as_ref()
            .is_some_and(|covers| covers.has_slot(path) || covers.has_mismatched_full(path))
            || self.thumbs.contains_key(path)
            || self.overrides.contains_key(path)
        {
            return;
        }
        if !is_content_addressed(path) {
            self.loaded_legacy.get_mut().insert(path.to_path_buf());
        }
        if self.fulls.contains_key(path) {
            self.touch_full(path);
            return;
        }
        self.insert_full_handle(path.to_path_buf(), image::Handle::from_path(path));
    }

    fn touch_full(&mut self, path: &Path) {
        if let Some(pos) = self.full_lru.iter().position(|p| p == path)
            && let Some(key) = self.full_lru.remove(pos)
        {
            self.full_lru.push_back(key);
        }
    }

    fn insert_full_handle(&mut self, path: PathBuf, handle: image::Handle) {
        if !self.fulls.contains_key(&path)
            && self.full_lru.len() >= MAX_FULL_COVERS
            && let Some(evict) = self.full_lru.pop_front()
        {
            self.fulls.remove(&evict);
        }
        self.fulls.insert(path.clone(), handle);
        self.full_lru.retain(|p| p != &path);
        self.full_lru.push_back(path);
    }

    fn collect_reload_targets(&mut self, paths: &[PathBuf]) -> (u64, Vec<ReloadTarget>) {
        let mut reload = Vec::new();
        let mut seen = HashSet::with_capacity(paths.len());
        for p in paths {
            // A content-addressed cover's path changes with its bytes; an invalidation for the
            // current `c_*` path (e.g. the startup migration announcing its new paths) must not
            // drop the handle, or the grid stays on monograms until the next library reload.
            if is_content_addressed(p) || !seen.insert(p.as_path()) {
                continue;
            }
            if self.handle_loaded(p) {
                reload.push(ReloadTarget { path: p.clone() });
            }
        }
        if reload.is_empty() {
            return (self.reload_gen, reload);
        }
        self.reload_gen = self.reload_gen.wrapping_add(1);
        let generation = self.reload_gen;
        for target in &reload {
            self.pending_reloads.insert(target.path.clone(), generation);
        }
        (generation, reload)
    }

    /// Drops stale cached handles for `paths` and returns the legacy paths that were loaded and
    /// must be re-read (from bytes, for fresh texture IDs) off the UI thread. Content-addressed
    /// covers are skipped: a changed cover has a new `c_*` path, so the old handle simply drops.
    pub fn invalidate_paths(&mut self, paths: &[PathBuf]) -> (u64, Vec<ReloadTarget>) {
        let _span = tracing::debug_span!("covers_invalidate_paths", n = paths.len()).entered();
        // Keep the old handle until the re-read arrives so a legacy cover never flashes its
        // monogram; `apply_reloaded` replaces it (or removes it when the file is gone).
        self.collect_reload_targets(paths)
    }

    /// After a cover resync: schedules a re-read of only the legacy images already held for
    /// `paths`; drops handles whose files are gone. Content-addressed covers are a no-op.
    /// Nothing is read here: [`Self::apply_reloaded`] installs the bytes from a blocking task.
    pub fn refresh_loaded(&mut self, paths: &[PathBuf]) -> (u64, Vec<ReloadTarget>) {
        let _span = tracing::debug_span!("covers_refresh_loaded", n = paths.len()).entered();
        self.collect_reload_targets(paths)
    }

    /// Whether a handle for this path has already been built and may be holding a texture.
    fn handle_loaded(&self, path: &Path) -> bool {
        self.loaded_legacy.borrow().contains(path)
            || self.hidden.contains(path)
            || self.overrides.contains_key(path)
            || self.fulls.contains_key(path)
            || self
                .thumbs
                .get(path)
                .is_some_and(|slot| slot.get().is_some())
            || self
                .album_covers
                .as_ref()
                .is_some_and(|covers| covers.is_initialized(path))
    }

    fn is_path_live(&self, path: &Path) -> bool {
        self.album_covers
            .as_ref()
            .is_some_and(|covers| covers.contains(path))
            || self.playlist_live.contains(path)
            || self.thumbs.contains_key(path)
            || self.fulls.contains_key(path)
            || self.overrides.contains_key(path)
    }

    /// Installs the handles read for `targets`; `None` bytes mean the file vanished meanwhile.
    pub fn apply_reloaded(
        &mut self,
        generation: u64,
        reloaded: Vec<(ReloadTarget, Option<Vec<u8>>)>,
    ) {
        for (target, bytes) in reloaded {
            if self.pending_reloads.get(&target.path).copied() != Some(generation) {
                continue;
            }
            self.pending_reloads.remove(&target.path);
            match bytes {
                // Only replace a handle that is still live. A library reload or LRU eviction may
                // have dropped it while the blocking read was in flight; putting it back would
                // resurrect an unreferenced path or push a live cover out of the full LRU.
                Some(bytes) => {
                    if !self.is_path_live(&target.path) {
                        continue;
                    }
                    // A bytes handle gets a unique id, so iced cannot reuse a texture cached
                    // under this legacy path before its content changed.
                    self.hidden.remove(&target.path);
                    self.overrides
                        .insert(target.path.clone(), image::Handle::from_bytes(bytes));
                    if !is_content_addressed(&target.path) {
                        self.loaded_legacy.get_mut().insert(target.path.clone());
                    }
                    if self.fulls.remove(&target.path).is_some() {
                        self.full_lru.retain(|p| p != &target.path);
                    }
                }
                None => {
                    self.thumbs.remove(&target.path);
                    if self.fulls.remove(&target.path).is_some() {
                        self.full_lru.retain(|x| x != &target.path);
                    }
                    self.overrides.remove(&target.path);
                    self.loaded_legacy.get_mut().remove(&target.path);
                    let still_live = self
                        .album_covers
                        .as_ref()
                        .is_some_and(|covers| covers.contains(&target.path))
                        || self.playlist_live.contains(&target.path);
                    if still_live {
                        self.hidden.insert(target.path);
                    }
                }
            }
        }
    }

    /// Installs tag-editor preview bytes into a dedicated single slot. The bytes handle gets a
    /// unique id, so a file re-picked at the same path does not reuse the old texture.
    pub fn install_preview(&mut self, path: &Path, bytes: Vec<u8>) {
        self.preview = Some((path.to_path_buf(), image::Handle::from_bytes(bytes)));
    }

    pub fn clear_preview(&mut self) {
        self.preview = None;
    }

    /// Returns the first cached handle among `paths`, in preference order
    /// (e.g. `[thumb, full]` for slots of 300px or less, or `[full, thumb]` for large headers).
    pub fn get_first(&self, paths: &[Option<&Path>]) -> Option<&image::Handle> {
        paths.iter().flatten().find_map(|p| self.get_one(p))
    }

    fn get_one(&self, path: &Path) -> Option<&image::Handle> {
        if let Some((preview_path, handle)) = &self.preview
            && preview_path == path
        {
            return Some(handle);
        }
        if self.hidden.contains(path) {
            return None;
        }
        if let Some(handle) = self.overrides.get(path) {
            self.record_legacy(path);
            return Some(handle);
        }
        if let Some(handle) = self
            .album_covers
            .as_ref()
            .and_then(|covers| covers.handle(path))
        {
            self.record_legacy(path);
            return Some(handle);
        }
        if let Some(slot) = self.thumbs.get(path) {
            self.record_legacy(path);
            return Some(slot.get_or_init(|| image::Handle::from_path(path)));
        }
        if let Some(handle) = self.fulls.get(path) {
            self.record_legacy(path);
            return Some(handle);
        }
        None
    }
}

pub fn render_cover<'a, M: 'a>(
    handle: Option<&image::Handle>,
    size: f32,
    radius: f32,
    accent: Color,
    monogram: &str,
) -> Element<'a, M> {
    if let Some(h) = handle {
        image(h.clone())
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .content_fit(ContentFit::Cover)
            .border_radius(radius)
            .into()
    } else {
        let ch: String = monogram
            .trim()
            .chars()
            .next()
            .unwrap_or('♪')
            .to_uppercase()
            .collect();
        let font_size = (size * 0.36).clamp(11.0, 46.0);
        container(
            text(ch)
                .size(font_size)
                .color(theme::with_alpha(accent, 0.72)),
        )
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_theme| container::Style {
            background: Some(Background::Color(theme::t().raised)),
            border: theme::surface_border(theme::t().line, radius),
            ..Default::default()
        })
        .into()
    }
}

/// Draws an artist picture, or a generic user-icon placeholder when no artist picture is available.
pub fn render_artist_cover<'a, M: 'a>(
    handle: Option<&image::Handle>,
    size: f32,
    radius: f32,
) -> Element<'a, M> {
    if let Some(h) = handle {
        image(h.clone())
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .content_fit(ContentFit::Cover)
            .border_radius(radius)
            .into()
    } else {
        let icon_size = (size * 0.38).clamp(24.0, 84.0);
        container(crate::icons::icon("user", icon_size, theme::t().text_mute))
            .width(Length::Fixed(size))
            .height(Length::Fixed(size))
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .style(move |_theme| container::Style {
                background: Some(Background::Color(theme::t().raised)),
                border: theme::surface_border(theme::t().line, radius),
                ..Default::default()
            })
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_cover_lru_caps_at_8_and_promotes_on_hit() {
        let mut cache = CoverCache::default();
        let paths: Vec<PathBuf> = (0..10)
            .map(|i| PathBuf::from(format!("/tmp/cover_{i}.jpg")))
            .collect();
        for p in &paths[..8] {
            cache.ensure_full(p);
        }
        assert_eq!(cache.fulls.len(), MAX_FULL_COVERS);
        assert!(cache.get_first(&[Some(paths[0].as_path())]).is_some());

        // Adding a 9th cover evicts the oldest unused one (`paths[1]`, since `ensure_full` promotes `paths[0]`).
        cache.ensure_full(&paths[0]);
        cache.ensure_full(&paths[8]);
        assert_eq!(cache.fulls.len(), MAX_FULL_COVERS);
        assert!(cache.get_first(&[Some(paths[0].as_path())]).is_some());
        assert!(cache.get_first(&[Some(paths[1].as_path())]).is_none());
        assert!(cache.get_first(&[Some(paths[8].as_path())]).is_some());
    }

    #[test]
    fn ensure_full_skips_path_already_cached_as_thumb() {
        let mut cache = CoverCache::default();
        let shared = PathBuf::from("/tmp/c_shared.jpg");
        cache.ensure_thumb(&shared);
        cache.ensure_full(&shared);
        assert!(cache.thumbs.contains_key(&shared));
        assert!(!cache.fulls.contains_key(&shared));
        assert!(cache.get_first(&[Some(shared.as_path())]).is_some());
    }

    #[test]
    fn sync_albums_preloads_thumbnails_and_keeps_them_on_an_identical_set() {
        use rustygrade_core::Album;

        let dir = std::env::temp_dir().join(format!("rg_sync_albums_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cover = dir.join("c_0123456789abcdef.jpg");
        std::fs::write(&cover, b"cover").unwrap();
        let album = Album {
            name: "A".to_owned(),
            artist: "B".to_owned(),
            cover_thumb_path: Some(cover.clone()),
            cover_full_path: Some(cover.clone()),
            year: 2020,
            added_at: 1,
            tracks: Vec::new(),
        };
        let mut cache = CoverCache::default();
        cache.sync_albums(std::slice::from_ref(&album));
        assert!(cache.get_first(&[Some(cover.as_path())]).is_some());
        // Same cover set: early return must not drop the handles.
        cache.sync_albums(std::slice::from_ref(&album));
        assert!(cache.get_first(&[Some(cover.as_path())]).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_albums_replaces_handles_when_the_cover_set_migrates() {
        use rustygrade_core::Album;

        let dir = std::env::temp_dir().join(format!("rg_sync_migrate_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let old = dir.join("old.jpg");
        let new = dir.join("c_0123456789abcdef.jpg");
        std::fs::write(&old, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        let album = |cover: &std::path::Path| Album {
            name: "A".to_owned(),
            artist: "B".to_owned(),
            cover_thumb_path: Some(cover.to_path_buf()),
            cover_full_path: Some(cover.to_path_buf()),
            year: 2020,
            added_at: 1,
            tracks: Vec::new(),
        };
        let mut cache = CoverCache::default();
        cache.sync_albums(&[album(&old)]);
        assert!(cache.get_first(&[Some(old.as_path())]).is_some());
        cache.sync_albums(&[album(&new)]);
        assert!(cache.get_first(&[Some(new.as_path())]).is_some());
        assert!(cache.get_first(&[Some(old.as_path())]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn playlist_cover_map_is_built_and_invalidated_without_touching_disk() {
        use rustygrade_core::PlaylistData;

        let dir = std::env::temp_dir().join(format!("rg_covermap_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let full = dir.join("pl_full.jpg");
        let thumb = dir.join("pl_thumb.jpg");
        std::fs::write(&full, b"not-an-image").unwrap();
        std::fs::write(&thumb, b"not-an-image").unwrap();

        let collections = CollectionsData {
            playlists: vec![PlaylistData {
                id: 1,
                name: "P".to_owned(),
                cover_art: Some(full.display().to_string()),
                ..PlaylistData::default()
            }],
            ..CollectionsData::default()
        };
        let mut cache = CoverCache::default();
        cache.sync_collections(&collections);
        assert_eq!(cache.full_to_thumb.get(&full), Some(&thumb));
        assert!(cache.get_playlist_cover(&full, false).is_some());

        let (generation, targets) = cache.invalidate_paths(std::slice::from_ref(&thumb));
        assert_eq!(cache.full_to_thumb.get(&full), Some(&thumb));
        assert_eq!(targets.len(), 1);
        // The stale handle stays until the blocking re-read lands, so no monogram flash.
        assert!(cache.get_playlist_cover(&full, false).is_some());
        cache.apply_reloaded(
            generation,
            vec![(targets[0].clone(), Some(vec![0xff, 0xd8, 0xff, 0xd9]))],
        );
        assert!(cache.get_playlist_cover(&full, false).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resync_skips_content_addressed_and_only_returns_legacy_targets() {
        let dir = std::env::temp_dir().join(format!("rg_resync_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let ca = dir.join("c_0123456789abcdef.jpg");
        let legacy = dir.join("legacy_thumb.jpg");
        std::fs::write(&ca, b"ca").unwrap();
        std::fs::write(&legacy, b"legacy").unwrap();

        let mut cache = CoverCache::default();
        cache.ensure_thumb(&ca);
        cache.ensure_thumb(&legacy);
        let (generation, targets) = cache.refresh_loaded(&[ca.clone(), legacy.clone()]);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].path, legacy);

        // A `c_*` invalidation is ignored entirely: its path changes with its content, so the
        // current handle is still the right image.
        let (_, targets) = cache.invalidate_paths(std::slice::from_ref(&ca));
        assert!(targets.is_empty());
        assert!(cache.get_first(&[Some(ca.as_path())]).is_some());

        cache.apply_reloaded(
            generation,
            vec![(
                ReloadTarget {
                    path: legacy.clone(),
                },
                Some(vec![0xff, 0xd8, 0xff, 0xd9]),
            )],
        );
        assert!(cache.get_first(&[Some(legacy.as_path())]).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_reloaded_does_not_resurrect_a_handle_dropped_while_reading() {
        use rustygrade_core::CollectionsData;

        let dir = std::env::temp_dir().join(format!("rg_reload_drop_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("legacy.jpg");
        std::fs::write(&path, b"cover").unwrap();
        let mut cache = CoverCache::default();
        cache.ensure_thumb(&path);
        let (generation, targets) = cache.invalidate_paths(std::slice::from_ref(&path));
        assert_eq!(targets.len(), 1);
        // A library/collection sync drops the unreferenced handle before the read completes.
        cache.sync_collections(&CollectionsData::default());
        assert!(cache.get_first(&[Some(path.as_path())]).is_none());
        cache.apply_reloaded(
            generation,
            vec![(targets[0].clone(), Some(vec![0xff, 0xd8, 0xff, 0xd9]))],
        );
        assert!(cache.get_first(&[Some(path.as_path())]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_thumb_promotes_existing_full_handle_without_duplicating() {
        let mut cache = CoverCache::default();
        let shared = PathBuf::from("/tmp/c_shared_promote.jpg");
        cache.ensure_full(&shared);
        assert!(cache.fulls.contains_key(&shared));
        assert_eq!(cache.full_lru.len(), 1);

        cache.ensure_thumb(&shared);
        assert!(cache.thumbs.contains_key(&shared));
        assert!(!cache.fulls.contains_key(&shared));
        assert!(cache.full_lru.is_empty());
        assert!(cache.get_first(&[Some(shared.as_path())]).is_some());
    }

    #[test]
    fn album_snapshot_keeps_handles_lazy_until_a_frame_asks_for_them() {
        use rustygrade_core::Album;

        let cover = PathBuf::from("/tmp/c_0123456789abcdef.jpg");
        let album = Album {
            name: "A".to_owned(),
            artist: "B".to_owned(),
            cover_thumb_path: Some(cover.clone()),
            cover_full_path: Some(cover.clone()),
            year: 2020,
            added_at: 1,
            tracks: Vec::new(),
        };
        let covers = AlbumCovers::build(std::slice::from_ref(&album));
        assert_eq!(
            covers.len(),
            1,
            "thumb and full share the content-addressed path"
        );
        assert!(!covers.is_initialized(&cover));

        let mut cache = CoverCache::default();
        let _ = cache.install_album_covers(Arc::new(covers));
        // The snapshot install itself must not materialize any handle.
        assert!(
            !cache
                .album_covers
                .as_deref()
                .is_some_and(|covers| covers.is_initialized(&cover))
        );
        assert!(cache.get_first(&[Some(cover.as_path())]).is_some());
        assert!(
            cache
                .album_covers
                .as_deref()
                .is_some_and(|covers| covers.is_initialized(&cover))
        );
    }

    #[test]
    fn album_snapshot_sniffs_only_mismatched_legacy_headers() {
        use rustygrade_core::Album;

        let dir = std::env::temp_dir().join(format!("rg_cover_sniff_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let legacy = dir.join("legacy.jpg");
        // PNG header under a .jpg name: iced's path loader would fail, so build reads bytes.
        std::fs::write(&legacy, b"\x89PNG\r\n\x1a\n1234").unwrap();
        let content = dir.join("c_0123456789abcdef.jpg");
        std::fs::write(&content, b"\x89PNG\r\n\x1a\n1234").unwrap();

        let album = Album {
            name: "A".to_owned(),
            artist: "B".to_owned(),
            cover_thumb_path: Some(legacy.clone()),
            cover_full_path: Some(content.clone()),
            year: 2020,
            added_at: 1,
            tracks: Vec::new(),
        };
        let covers = AlbumCovers::build(std::slice::from_ref(&album));
        assert!(
            covers.is_initialized(&legacy),
            "a mismatched legacy extension must be seeded with bytes"
        );
        assert!(
            !covers.is_initialized(&content),
            "c_* paths are never sniffed"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_reload_uses_a_new_texture_id() {
        let dir = std::env::temp_dir().join(format!("rg_legacy_id_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("legacy_cover.jpg");
        std::fs::write(&path, b"old").unwrap();

        let mut cache = CoverCache::default();
        cache.ensure_thumb(&path);
        let before = cache.get_first(&[Some(path.as_path())]).unwrap().id();

        let (generation, targets) = cache.invalidate_paths(std::slice::from_ref(&path));
        assert_eq!(targets.len(), 1);
        cache.apply_reloaded(
            generation,
            vec![(targets[0].clone(), Some(vec![0xff, 0xd8, 0xff, 0xd9]))],
        );
        let after = cache.get_first(&[Some(path.as_path())]).unwrap().id();
        assert_ne!(
            before, after,
            "a changed legacy file must not reuse the path-keyed texture"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_reload_survives_snapshot_swap_and_drops_stale_generations() {
        use rustygrade_core::Album;

        let dir = std::env::temp_dir().join(format!("rg_legacy_swap_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let a = dir.join("a_thumb.jpg");
        let b = dir.join("b_thumb.jpg");
        std::fs::write(&a, b"old-a").unwrap();
        std::fs::write(&b, b"old-b").unwrap();

        let make_album = |name: &str, path: &Path| Album {
            name: name.to_owned(),
            artist: "Art".to_owned(),
            cover_thumb_path: Some(path.to_path_buf()),
            cover_full_path: Some(path.to_path_buf()),
            year: 2020,
            added_at: 1,
            tracks: Vec::new(),
        };

        let mut cache = CoverCache::default();
        let albums = vec![make_album("A", &a), make_album("B", &b)];
        cache.sync_albums(&albums);

        // Materialize handle for A before a snapshot swap resets `OnceLock` slots.
        let before_a = cache.get_first(&[Some(a.as_path())]).unwrap().id();
        cache.sync_albums(&albums);

        // Even right after the swap (`OnceLock` uninitialized), `loaded_legacy` remembers A.
        let (gen1, targets1) = cache.invalidate_paths(std::slice::from_ref(&a));
        assert_eq!(targets1.len(), 1);
        assert_eq!(targets1[0].path, a);

        // Start a second overlapping reload for A; another swap happens while both are in flight.
        let (gen2, targets2) = cache.refresh_loaded(std::slice::from_ref(&a));
        assert_eq!(targets2.len(), 1);
        assert!(gen2 > gen1);
        cache.sync_albums(&albums);

        // Stale gen1 completion for A must be ignored.
        cache.apply_reloaded(gen1, vec![(targets1[0].clone(), Some(b"stale".to_vec()))]);
        assert!(!cache.overrides.contains_key(&a));

        // Latest gen2 completion installs even though `OnceLock` was reset by the swap.
        cache.apply_reloaded(
            gen2,
            vec![(targets2[0].clone(), Some(vec![0xff, 0xd8, 0xff, 0xd9]))],
        );
        let after_a = cache.get_first(&[Some(a.as_path())]).unwrap().id();
        assert_ne!(before_a, after_a);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn album_snapshot_sniffs_distinct_mismatched_legacy_full_cover() {
        use rustygrade_core::Album;

        let dir = std::env::temp_dir().join(format!("rg_full_sniff_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let thumb = dir.join("c_0123456789abcdef.jpg");
        let full = dir.join("legacy_full.jpg");
        std::fs::write(&thumb, b"\xff\xd8\xff\xd9").unwrap();
        std::fs::write(&full, b"\x89PNG\r\n\x1a\n1234").unwrap();

        let album = Album {
            name: "A".to_owned(),
            artist: "B".to_owned(),
            cover_thumb_path: Some(thumb),
            cover_full_path: Some(full.clone()),
            year: 2020,
            added_at: 1,
            tracks: Vec::new(),
        };
        let covers = AlbumCovers::build(std::slice::from_ref(&album));
        assert!(covers.has_mismatched_full(&full));
        assert!(covers.is_initialized(&full));

        let mut cache = CoverCache::default();
        let _ = cache.install_album_covers(Arc::new(covers));
        cache.ensure_full(&full);
        assert!(!cache.fulls.contains_key(&full));

        let expected = cache
            .album_covers
            .as_deref()
            .unwrap()
            .mismatched_fulls
            .get(&full)
            .unwrap()
            .id();
        let got = cache.get_first(&[Some(full.as_path())]).unwrap().id();
        assert_eq!(got, expected);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_collections_returns_external_covers_and_ignores_c_addressed() {
        use rustygrade_core::PlaylistData;

        let dir = std::env::temp_dir().join(format!("rg_pl_sniff_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let ext_cover = dir.join("external.jpg");
        let ca_cover = dir.join("c_0123456789abcdef.png");
        std::fs::write(&ext_cover, b"\x89PNG\r\n\x1a\n1234").unwrap();
        std::fs::write(&ca_cover, b"\x89PNG\r\n\x1a\n1234").unwrap();

        let cols = CollectionsData {
            playlists: vec![
                PlaylistData {
                    id: 1,
                    name: "CA".to_owned(),
                    cover_art: Some(ca_cover.display().to_string()),
                    ..PlaylistData::default()
                },
                PlaylistData {
                    id: 2,
                    name: "Ext".to_owned(),
                    cover_art: Some(ext_cover.display().to_string()),
                    ..PlaylistData::default()
                },
            ],
            ..CollectionsData::default()
        };
        let mut cache = CoverCache::default();
        let to_sniff = cache.sync_collections(&cols);
        assert_eq!(to_sniff, vec![ext_cover.clone()]);

        let before = cache.get_playlist_cover(&ext_cover, true).unwrap().id();
        let bytes = sniff_mismatched_bytes(&ext_cover).expect("PNG under .jpg must sniff");
        cache.apply_playlist_sniffed(vec![(ext_cover.clone(), bytes)]);
        let after = cache.get_playlist_cover(&ext_cover, true).unwrap().id();
        assert_ne!(before, after);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_uses_single_slot_survives_retain_and_clears() {
        let mut cache = CoverCache::default();
        let p1 = PathBuf::from("/tmp/preview1.jpg");
        let p2 = PathBuf::from("/tmp/preview2.jpg");

        cache.install_preview(&p1, vec![0xff, 0xd8, 0xff, 0xd9]);
        let id1 = cache.get_first(&[Some(p1.as_path())]).unwrap().id();
        cache.retain_live();
        assert_eq!(cache.get_first(&[Some(p1.as_path())]).unwrap().id(), id1);

        cache.install_preview(&p2, vec![0xff, 0xd8, 0xff, 0xd9]);
        assert!(cache.get_first(&[Some(p1.as_path())]).is_none());
        assert!(cache.get_first(&[Some(p2.as_path())]).is_some());
        assert!(cache.overrides.is_empty());

        cache.clear_preview();
        assert!(cache.get_first(&[Some(p2.as_path())]).is_none());
    }
}
