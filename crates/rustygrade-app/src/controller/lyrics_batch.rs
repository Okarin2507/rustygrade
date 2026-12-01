use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rustygrade_core::{LyricsLoader, Scanner, TagEdit, TagWriter};
use rustygrade_linux::lyrics_lookup::{
    FetchLyricsError, LyricProviders, LyricQuery, OnlineLyricsResolver,
};
use tokio::sync::mpsc;

use super::Coordinator;
use super::types::{ControllerEvent, NoticeKind};
use crate::lyrics_fetch::{
    BatchItemOutcome, BatchLogEntry, LyricSaveMode, LyricsBatchProgress, LyricsBatchSummary,
};

const BATCH_WORKERS: usize = 6;

pub(super) struct LyricsBatchDone {
    pub summary: LyricsBatchSummary,
    pub embedded_paths: Vec<PathBuf>,
    pub touched_paths: HashSet<PathBuf>,
}

#[derive(Default)]
struct BatchStats {
    processed: usize,
    found_synced: usize,
    found_plain: usize,
    skipped: usize,
    not_found: usize,
    failed: usize,
    cancelled: bool,
    embedded_paths: Vec<PathBuf>,
    touched_paths: HashSet<PathBuf>,
}

fn format_track_label(title: &str, artist: &str) -> String {
    if artist.trim().is_empty() {
        title.to_owned()
    } else {
        format!("{artist} - {title}")
    }
}

impl Coordinator {
    pub(super) fn start_lyrics_batch(
        &mut self,
        job_id: u64,
        targets: Vec<PathBuf>,
        save_mode: LyricSaveMode,
        skip_existing: bool,
        providers: LyricProviders,
    ) {
        if let Some(prev) = self.lyrics_batch_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        if targets.is_empty() || !providers.any_enabled() {
            let _ = self.ui_tx.send(ControllerEvent::LyricsBatchFinished(
                LyricsBatchSummary {
                    job_id,
                    total: 0,
                    found_synced: 0,
                    found_plain: 0,
                    skipped: 0,
                    not_found: 0,
                    failed: 0,
                    cancelled: false,
                },
            ));
            return;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        self.lyrics_batch_cancel = Some(Arc::clone(&cancel));

        let (done_tx, done_rx) = mpsc::unbounded_channel();
        self.lyrics_batch_done_rx = Some(done_rx);

        let mut meta_map: HashMap<PathBuf, (String, String, String, Option<f64>)> = HashMap::new();
        for album in self.albums.iter() {
            for t in &album.tracks {
                let dur = (t.duration.is_finite() && t.duration > 0.0)
                    .then_some(t.duration);
                meta_map.insert(
                    PathBuf::from(&t.file_path),
                    (t.title.clone(), t.artist.clone(), t.album.clone(), dur),
                );
            }
        }

        let needs_embed = matches!(save_mode, LyricSaveMode::EmbedTag | LyricSaveMode::Both);
        let playing_path = (needs_embed && self.is_playing)
            .then(|| self.queue.current().map(|t| PathBuf::from(&t.file_path)))
            .flatten();
        let spare_path = needs_embed
            .then(|| self.crossfade.active_target_path().map(PathBuf::from))
            .flatten();

        let ui_tx = self.ui_tx.clone();
        tokio::task::spawn_blocking(move || {
            let _ = ui_tx.send(ControllerEvent::LyricsBatchProgress(LyricsBatchProgress {
                job_id,
                phase: "discovering",
                discovered_total: 0,
                processed: 0,
                current_track: "DISCOVERING AUDIO FILES...".to_owned(),
                latest: None,
            }));

            let raw_files = Scanner::discover(&targets);
            let mut seen = HashSet::new();
            let files: Vec<PathBuf> = raw_files
                .into_iter()
                .filter(|p| seen.insert(p.clone()))
                .collect();
            let discovered_total = files.len();

            let _ = ui_tx.send(ControllerEvent::LyricsBatchProgress(LyricsBatchProgress {
                job_id,
                phase: "fetching",
                discovered_total,
                processed: 0,
                current_track: String::new(),
                latest: None,
            }));

            let resolver = OnlineLyricsResolver::shared_resolver();
            let next_idx = AtomicUsize::new(0);
            let stats = Mutex::new(BatchStats::default());

            if !files.is_empty() {
                let workers = discovered_total.clamp(1, BATCH_WORKERS);
                std::thread::scope(|scope| {
                    for _ in 0..workers {
                        scope.spawn(|| {
                            loop {
                                if cancel.load(Ordering::Relaxed) {
                                    let mut g = stats.lock().unwrap_or_else(|p| p.into_inner());
                                    g.cancelled = true;
                                    break;
                                }
                                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                                let Some(path) = files.get(idx) else {
                                    break;
                                };

                                let (track_label, outcome, did_embed, did_touch) =
                                    if skip_existing && LyricsLoader::has_lyrics(path) {
                                        let label = meta_map
                                            .get(path)
                                            .map(|(title, artist, _, _)| {
                                                format_track_label(title, artist)
                                            })
                                            .unwrap_or_else(|| {
                                                path.file_stem()
                                                    .and_then(|s| s.to_str())
                                                    .map(|s| s.trim().to_owned())
                                                    .unwrap_or_default()
                                            });
                                        (label, BatchItemOutcome::Skipped, false, false)
                                    } else {
                                        let (title, artist, album, duration_s) = meta_map
                                            .get(path)
                                            .cloned()
                                            .unwrap_or_else(|| {
                                                LyricsLoader::probe_track_metadata(path)
                                            });
                                        let track_label = format_track_label(&title, &artist);

                                        let query = LyricQuery::normalized(
                                            &title, &artist, &album, duration_s,
                                        );
                                        match resolver.fetch_best(&query, providers, &cancel) {
                                            Ok(cand) => match cand.best_text() {
                                                Some(text) => match save_batch_lyrics(
                                                    path,
                                                    text,
                                                    save_mode,
                                                    playing_path.as_deref(),
                                                    spare_path.as_deref(),
                                                ) {
                                                    Ok(did_embed) => {
                                                        let outcome = if cand.is_synced() {
                                                            BatchItemOutcome::Synced(cand.source)
                                                        } else {
                                                            BatchItemOutcome::Plain(cand.source)
                                                        };
                                                        (track_label, outcome, did_embed, true)
                                                    }
                                                    Err(err) => (
                                                        track_label,
                                                        BatchItemOutcome::Failed(err),
                                                        false,
                                                        false,
                                                    ),
                                                },
                                                None => (
                                                    track_label,
                                                    BatchItemOutcome::NotFound,
                                                    false,
                                                    false,
                                                ),
                                            },
                                            Err(FetchLyricsError::Cancelled) => {
                                                let mut g =
                                                    stats.lock().unwrap_or_else(|p| p.into_inner());
                                                g.cancelled = true;
                                                break;
                                            }
                                            Err(
                                                FetchLyricsError::NotFound
                                                | FetchLyricsError::InvalidQuery,
                                            ) => (
                                                track_label,
                                                BatchItemOutcome::NotFound,
                                                false,
                                                false,
                                            ),
                                            Err(err) => (
                                                track_label,
                                                BatchItemOutcome::Failed(err.to_string()),
                                                false,
                                                false,
                                            ),
                                        }
                                    };

                                let mut g = stats.lock().unwrap_or_else(|p| p.into_inner());
                                g.processed += 1;
                                match &outcome {
                                    BatchItemOutcome::Synced(_) => g.found_synced += 1,
                                    BatchItemOutcome::Plain(_) => g.found_plain += 1,
                                    BatchItemOutcome::Skipped => g.skipped += 1,
                                    BatchItemOutcome::NotFound => g.not_found += 1,
                                    BatchItemOutcome::Failed(_) => g.failed += 1,
                                }
                                if did_embed {
                                    g.embedded_paths.push(path.clone());
                                }
                                if did_touch {
                                    g.touched_paths.insert(path.clone());
                                }
                                let _ = ui_tx.send(ControllerEvent::LyricsBatchProgress(
                                    LyricsBatchProgress {
                                        job_id,
                                        phase: "fetching",
                                        discovered_total,
                                        processed: g.processed,
                                        current_track: track_label.clone(),
                                        latest: Some(BatchLogEntry {
                                            track_label,
                                            outcome,
                                        }),
                                    },
                                ));
                            }
                        });
                    }
                });
            }

            let stats = stats.into_inner().unwrap_or_else(|p| p.into_inner());
            let cancelled = stats.cancelled || cancel.load(Ordering::Relaxed);

            let _ = done_tx.send(LyricsBatchDone {
                summary: LyricsBatchSummary {
                    job_id,
                    total: discovered_total,
                    found_synced: stats.found_synced,
                    found_plain: stats.found_plain,
                    skipped: stats.skipped,
                    not_found: stats.not_found,
                    failed: stats.failed,
                    cancelled,
                },
                embedded_paths: stats.embedded_paths,
                touched_paths: stats.touched_paths,
            });
        });
    }

    pub(super) fn cancel_lyrics_batch(&mut self) {
        if let Some(cancel) = &self.lyrics_batch_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn handle_lyrics_batch_done(&mut self, done: Option<LyricsBatchDone>) {
        self.lyrics_batch_cancel = None;
        self.lyrics_batch_done_rx = None;
        let Some(done) = done else {
            return;
        };

        let now = Instant::now();
        for p in done.embedded_paths {
            self.suppress_watch_paths.insert(p, now);
        }

        if let Some(cur) = self.queue.current().cloned()
            && done.touched_paths.contains(Path::new(&cur.file_path))
        {
            self.load_lyrics_async(&cur);
        }

        let s = &done.summary;
        let _ = self
            .ui_tx
            .send(ControllerEvent::LyricsBatchFinished(s.clone()));

        let found_total = s.found_synced + s.found_plain;
        let (kind, msg) = if s.cancelled {
            (
                NoticeKind::Info,
                format!(
                    "LYRICS_CANCELLED // {} SYNCED, {} PLAIN",
                    s.found_synced, s.found_plain
                ),
            )
        } else if found_total > 0 {
            (
                NoticeKind::Success,
                format!(
                    "LYRICS_DONE // {} SYNCED, {} PLAIN, {} SKIPPED",
                    s.found_synced, s.found_plain, s.skipped
                ),
            )
        } else if s.failed > 0 {
            (
                NoticeKind::Error,
                format!("LYRICS_FAILED // {} ERRORS", s.failed),
            )
        } else {
            (
                NoticeKind::Info,
                format!(
                    "LYRICS_DONE // {} SKIPPED, {} NOT FOUND",
                    s.skipped, s.not_found
                ),
            )
        };
        self.notice(kind, msg);
    }
}

fn save_batch_lyrics(
    path: &Path,
    text: &str,
    mode: LyricSaveMode,
    playing_path: Option<&Path>,
    spare_path: Option<&Path>,
) -> Result<bool, String> {
    let mut did_embed = false;
    if matches!(mode, LyricSaveMode::EmbedTag | LyricSaveMode::Both) {
        if playing_path.is_some_and(|p| p == path) || spare_path.is_some_and(|p| p == path) {
            return Err("Track currently playing (pause to embed)".to_owned());
        }
        TagWriter::write(
            path,
            &TagEdit {
                lyrics: Some(text.to_owned()),
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
        did_embed = true;
    }
    if matches!(mode, LyricSaveMode::SidecarLrc | LyricSaveMode::Both) {
        LyricsLoader::write_lrc(path, text).map_err(|e| e.to_string())?;
    }
    Ok(did_embed)
}
