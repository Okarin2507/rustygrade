//! Online lyrics search for the single-track tag editor (`LyricPicker`) and batch folder/file
//! lyrics fetching from `LIBRARY_SOURCES` (`LyricsBatchState`).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use rustygrade_linux::lyrics_lookup::{
    FetchLyricsError, LyricCandidate, LyricQuery, OnlineLyricsResolver,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Lrclib,
    Netease,
    Kugou,
    LyricsOvh,
}

impl Service {
    pub const ALL: [Self; 4] = [Self::Lrclib, Self::Netease, Self::Kugou, Self::LyricsOvh];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lrclib => "LRCLIB",
            Self::Netease => "NETEASE",
            Self::Kugou => "KUGOU",
            Self::LyricsOvh => "LYRICS.OVH",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceState {
    Searching,
    Done(usize),
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct LyricPicker {
    pub seq: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_s: Option<f64>,
    pub sources: Vec<(Service, SourceState)>,
    pub items: Vec<LyricCandidate>,
    pub selected_id: Option<String>,
    pub user_selected: bool,
    pub saving_lrc: bool,
    pub error: Option<String>,
}

impl LyricPicker {
    pub fn begin(
        seq: u64,
        title: String,
        artist: String,
        album: String,
        duration_s: Option<f64>,
    ) -> Self {
        Self::begin_with_services(seq, title, artist, album, duration_s, &Service::ALL)
    }

    pub fn begin_with_services(
        seq: u64,
        title: String,
        artist: String,
        album: String,
        duration_s: Option<f64>,
        services: &[Service],
    ) -> Self {
        Self {
            seq,
            title,
            artist,
            album,
            duration_s,
            sources: services
                .iter()
                .copied()
                .map(|s| (s, SourceState::Searching))
                .collect(),
            items: Vec::new(),
            selected_id: None,
            user_selected: false,
            saving_lrc: false,
            error: None,
        }
    }

    pub fn is_searching(&self) -> bool {
        self.sources
            .iter()
            .any(|(_, st)| matches!(st, SourceState::Searching))
    }

    pub fn source_state(&self, service: Service) -> Option<&SourceState> {
        self.sources
            .iter()
            .find(|(s, _)| *s == service)
            .map(|(_, st)| st)
    }

    pub fn selected(&self) -> Option<&LyricCandidate> {
        let id = self.selected_id.as_deref()?;
        self.items.iter().find(|c| c.id == id)
    }

    pub fn receive(
        &mut self,
        seq: u64,
        service: Service,
        res: Result<Vec<LyricCandidate>, String>,
    ) {
        if seq != self.seq {
            return;
        }
        let found = match res {
            Ok(v) => {
                self.set_source(service, SourceState::Done(v.len()));
                v
            }
            Err(e) => {
                self.set_source(service, SourceState::Failed(e.clone()));
                if e != "LOOKUP_CANCELLED" {
                    self.error = Some(format!("{}: {e}", service.label()));
                }
                Vec::new()
            }
        };

        for cand in found {
            if !self.items.iter().any(|existing| existing.id == cand.id) {
                self.items.push(cand);
            }
        }
        // Synced lyrics from any provider first, then best match, then LRCLIB -> NetEase -> KuGou -> Lyrics.ovh.
        self.items.sort_by_key(|c| {
            let synced_rank = usize::from(!c.is_synced());
            let best_rank = usize::from(!c.best);
            let provider_rank = match c.source {
                "LRCLIB" => 0,
                "NETEASE" => 1,
                "KUGOU" => 2,
                _ => 3,
            };
            (synced_rank, best_rank, provider_rank)
        });

        if !self.user_selected {
            self.selected_id = self
                .items
                .iter()
                .find(|c| c.best)
                .or_else(|| self.items.iter().find(|c| c.is_synced()))
                .or_else(|| self.items.first())
                .map(|c| c.id.clone());
        }
    }

    fn set_source(&mut self, service: Service, state: SourceState) {
        if let Some((_, slot)) = self.sources.iter_mut().find(|(s, _)| *s == service) {
            *slot = state;
        } else {
            self.sources.push((service, state));
        }
    }
}

fn error_message(e: &FetchLyricsError) -> String {
    match e {
        FetchLyricsError::InvalidQuery => "TITLE REQUIRED".to_owned(),
        FetchLyricsError::Disabled => "NO PROVIDERS ENABLED".to_owned(),
        FetchLyricsError::Cancelled => "LOOKUP_CANCELLED".to_owned(),
        FetchLyricsError::NotFound => "NOT FOUND".to_owned(),
        FetchLyricsError::RateLimited => "RATE LIMITED".to_owned(),
        FetchLyricsError::Network => "NETWORK ERROR".to_owned(),
    }
}

pub async fn search_service(
    service: Service,
    query: LyricQuery,
    cancel: Arc<AtomicBool>,
) -> Result<Vec<LyricCandidate>, String> {
    tokio::task::spawn_blocking(move || {
        if cancel.load(Ordering::Relaxed) {
            return Err("LOOKUP_CANCELLED".to_owned());
        }
        let resolver = OnlineLyricsResolver::shared_resolver();
        let res = match service {
            Service::Lrclib => resolver.search_lrclib(&query, &cancel),
            Service::Netease => resolver.search_netease(&query, &cancel),
            Service::Kugou => resolver.search_kugou(&query, &cancel),
            Service::LyricsOvh => resolver.search_lyrics_ovh(&query, &cancel),
        };
        res.map_err(|e| error_message(&e))
    })
    .await
    .map_err(|_| "LOOKUP_ABORTED".to_owned())?
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricSaveMode {
    SidecarLrc,
    EmbedTag,
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchItemOutcome {
    Synced(&'static str),
    Plain(&'static str),
    Skipped,
    NotFound,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchTarget {
    pub path: PathBuf,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchLogEntry {
    pub track_label: String,
    pub outcome: BatchItemOutcome,
}

#[derive(Debug, Clone)]
pub struct LyricsBatchProgress {
    pub job_id: u64,
    pub phase: &'static str,
    pub discovered_total: usize,
    pub processed: usize,
    pub current_track: String,
    pub latest: Option<BatchLogEntry>,
}

#[derive(Debug, Clone)]
pub struct LyricsBatchSummary {
    pub job_id: u64,
    pub total: usize,
    pub found_synced: usize,
    pub found_plain: usize,
    pub skipped: usize,
    pub not_found: usize,
    pub failed: usize,
    pub cancelled: bool,
}

const MAX_BATCH_LOG_ENTRIES: usize = 250;

#[derive(Debug, Clone)]
pub struct LyricsBatchState {
    pub targets: Vec<BatchTarget>,
    pub save_mode: LyricSaveMode,
    pub skip_existing: bool,
    pub use_lrclib: bool,
    pub use_netease: bool,
    pub use_kugou: bool,
    pub use_lyrics_ovh: bool,
    pub running: bool,
    pub minimized: bool,
    pub finished: bool,
    pub cancelled: bool,
    pub job_id: u64,
    pub started: Instant,
    pub phase: &'static str,
    pub discovered_total: usize,
    pub processed: usize,
    pub found_synced: usize,
    pub found_plain: usize,
    pub skipped: usize,
    pub not_found: usize,
    pub failed: usize,
    pub current_track: String,
    pub log: Vec<BatchLogEntry>,
}

impl Default for LyricsBatchState {
    fn default() -> Self {
        Self {
            targets: Vec::new(),
            save_mode: LyricSaveMode::SidecarLrc,
            skip_existing: true,
            use_lrclib: true,
            use_netease: true,
            use_kugou: true,
            use_lyrics_ovh: true,
            running: false,
            minimized: false,
            finished: false,
            cancelled: false,
            job_id: 0,
            started: Instant::now(),
            phase: "idle",
            discovered_total: 0,
            processed: 0,
            found_synced: 0,
            found_plain: 0,
            skipped: 0,
            not_found: 0,
            failed: 0,
            current_track: String::new(),
            log: Vec::new(),
        }
    }
}

impl LyricsBatchState {
    pub fn from_settings(settings: &rustygrade_core::AppSettings) -> Self {
        Self {
            use_lrclib: settings.lyrics_lrclib,
            use_netease: settings.lyrics_netease,
            use_kugou: settings.lyrics_kugou,
            use_lyrics_ovh: settings.lyrics_ovh,
            ..Self::default()
        }
    }

    pub fn any_provider(&self) -> bool {
        self.use_lrclib || self.use_netease || self.use_kugou || self.use_lyrics_ovh
    }

    pub fn add_targets(&mut self, paths: Vec<PathBuf>, is_dir: bool) {
        for p in paths {
            if !self.targets.iter().any(|t| t.path == p) {
                self.targets.push(BatchTarget { path: p, is_dir });
            }
        }
    }

    pub fn reset_progress(&mut self, job_id: u64) {
        self.job_id = job_id;
        self.running = true;
        self.minimized = false;
        self.finished = false;
        self.cancelled = false;
        self.started = Instant::now();
        self.phase = "discovering";
        self.discovered_total = 0;
        self.processed = 0;
        self.found_synced = 0;
        self.found_plain = 0;
        self.skipped = 0;
        self.not_found = 0;
        self.failed = 0;
        self.current_track.clear();
        self.log.clear();
    }

    pub fn apply_progress(&mut self, p: LyricsBatchProgress) {
        if p.job_id != self.job_id {
            return;
        }
        self.phase = p.phase;
        self.discovered_total = p.discovered_total;
        self.processed = self.processed.max(p.processed);
        self.current_track = p.current_track;
        if let Some(entry) = p.latest {
            match &entry.outcome {
                BatchItemOutcome::Synced(_) => self.found_synced += 1,
                BatchItemOutcome::Plain(_) => self.found_plain += 1,
                BatchItemOutcome::Skipped => self.skipped += 1,
                BatchItemOutcome::NotFound => self.not_found += 1,
                BatchItemOutcome::Failed(_) => self.failed += 1,
            }
            if self.log.len() >= MAX_BATCH_LOG_ENTRIES {
                self.log.remove(0);
            }
            self.log.push(entry);
        }
    }

    pub fn apply_finished(&mut self, s: LyricsBatchSummary) {
        if s.job_id != self.job_id {
            return;
        }
        self.running = false;
        self.finished = true;
        self.cancelled = s.cancelled;
        self.phase = if s.cancelled { "cancelled" } else { "done" };
        self.discovered_total = s.total;
        self.processed = s.found_synced + s.found_plain + s.skipped + s.not_found + s.failed;
        self.found_synced = s.found_synced;
        self.found_plain = s.found_plain;
        self.skipped = s.skipped;
        self.not_found = s.not_found;
        self.failed = s.failed;
        self.current_track.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(id: &str, synced: bool, source: &'static str, best: bool) -> LyricCandidate {
        LyricCandidate {
            id: id.to_owned(),
            title: "Song".to_owned(),
            artist: "Artist".to_owned(),
            album: "Album".to_owned(),
            duration_s: Some(180.0),
            synced_lyrics: synced.then(|| "[00:01.00] line".to_owned()),
            plain_lyrics: Some("line".to_owned()),
            instrumental: false,
            source,
            best,
        }
    }

    #[test]
    fn picker_prefers_synced_across_providers_and_ignores_stale() {
        let mut p = LyricPicker::begin(2, "Song".into(), "Artist".into(), "Album".into(), Some(180.0));
        p.receive(1, Service::Lrclib, Ok(vec![cand("stale", true, "LRCLIB", true)]));
        assert!(p.items.is_empty());

        p.receive(2, Service::LyricsOvh, Ok(vec![cand("ovh:1", false, "LYRICS.OVH", true)]));
        p.receive(2, Service::Netease, Ok(vec![cand("netease:1", true, "NETEASE", true)]));
        p.receive(
            2,
            Service::Lrclib,
            Ok(vec![cand("lrclib:1", false, "LRCLIB", false)]),
        );
        assert!(p.is_searching());
        p.receive(2, Service::Kugou, Ok(vec![cand("kugou:1", true, "KUGOU", false)]));

        let ids: Vec<&str> = p.items.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["netease:1", "kugou:1", "ovh:1", "lrclib:1"]);
        assert_eq!(p.selected_id.as_deref(), Some("netease:1"));
        assert!(!p.is_searching());
    }

    #[test]
    fn batch_state_tracks_targets_progress_and_summary() {
        let mut s = LyricsBatchState::default();
        s.add_targets(vec![PathBuf::from("/music"), PathBuf::from("/music")], true);
        assert_eq!(s.targets.len(), 1);
        s.reset_progress(7);
        s.apply_progress(LyricsBatchProgress {
            job_id: 7,
            phase: "fetching",
            discovered_total: 3,
            processed: 1,
            current_track: "Song".into(),
            latest: Some(BatchLogEntry {
                track_label: "Artist - Song".into(),
                outcome: BatchItemOutcome::Synced("LRCLIB"),
            }),
        });
        assert_eq!(s.found_synced, 1);
        assert_eq!(s.log.len(), 1);
        s.apply_finished(LyricsBatchSummary {
            job_id: 7,
            total: 3,
            found_synced: 2,
            found_plain: 0,
            skipped: 1,
            not_found: 0,
            failed: 0,
            cancelled: false,
        });
        assert!(!s.running && s.finished && s.processed == 3);
    }
}
