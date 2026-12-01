use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use rustygrade_core::{
    ReplayGainError, ReplayGainOptions, ReplayGainPlan, ReplayGainProgress, ReplayGainResult,
    is_rsgain_supported, plan_replaygain_batches, probe_rsgain, run_replaygain_scan,
};
use tokio::sync::mpsc;

use super::Coordinator;
use super::types::{ControllerEvent, NoticeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReplayGainKind {
    Manual,
    Auto,
}

pub(super) struct ReplayGainOutcome {
    pub(super) kind: ReplayGainKind,
    pub(super) result: Result<ReplayGainResult, ReplayGainError>,
    pub(super) deferred_count: usize,
    pub(super) unsupported_tracks: usize,
    pub(super) total_planned: usize,
    pub(super) tool_version: Option<String>,
}

pub(super) fn format_replaygain_notice(
    outcome: &ReplayGainOutcome,
    missing_warned: bool,
) -> Option<(NoticeKind, String)> {
    match &outcome.result {
        Err(ReplayGainError::NotInstalled) => match outcome.kind {
            ReplayGainKind::Manual => Some((
                NoticeKind::Error,
                "REPLAYGAIN_FAILED // RSGAIN NOT FOUND IN PATH".to_owned(),
            )),
            ReplayGainKind::Auto => (!missing_warned).then(|| {
                (
                    NoticeKind::Warn,
                    "AUTO_REPLAYGAIN // RSGAIN NOT FOUND IN PATH".to_owned(),
                )
            }),
        },
        Err(ReplayGainError::Io(err)) => Some((
            NoticeKind::Error,
            format!("REPLAYGAIN_FAILED // {err}"),
        )),
        Ok(res) if res.cancelled => None,
        Ok(res) => match outcome.kind {
            ReplayGainKind::Manual => {
                if res.tagged_tracks > 0 {
                    let mut parts = vec![format!("{} TAGGED", res.tagged_tracks)];
                    if res.skipped_tracks > 0 {
                        parts.push(format!("{} SKIPPED", res.skipped_tracks));
                    }
                    if outcome.deferred_count > 0 {
                        parts.push(format!("{} DEFERRED", outcome.deferred_count));
                    }
                    if res.failed_tracks > 0 {
                        parts.push(format!("{} FAILED", res.failed_tracks));
                    }
                    let kind = if res.failed_tracks > 0 {
                        NoticeKind::Warn
                    } else {
                        NoticeKind::Success
                    };
                    Some((kind, format!("REPLAYGAIN_COMPLETE // {}", parts.join(", "))))
                } else if res.failed_tracks > 0 {
                    let detail = res
                        .errors
                        .first()
                        .map(String::as_str)
                        .unwrap_or("CHECK LOGS");
                    Some((NoticeKind::Error, format!("REPLAYGAIN_FAILED // {detail}")))
                } else if outcome.deferred_count > 0 {
                    Some((
                        NoticeKind::Info,
                        "REPLAYGAIN // PLAYING ALBUM DEFERRED UNTIL TRACK CHANGES".to_owned(),
                    ))
                } else if outcome.unsupported_tracks > 0 && outcome.total_planned == 0 {
                    Some((
                        NoticeKind::Info,
                        "REPLAYGAIN_COMPLETE // NO SUPPORTED TRACKS".to_owned(),
                    ))
                } else {
                    Some((
                        NoticeKind::Info,
                        "REPLAYGAIN_COMPLETE // ALL TRACKS ALREADY TAGGED".to_owned(),
                    ))
                }
            }
            ReplayGainKind::Auto => {
                if res.tagged_tracks > 0 {
                    let mut parts = vec![format!("{} TAGGED", res.tagged_tracks)];
                    if res.skipped_tracks > 0 {
                        parts.push(format!("{} SKIPPED", res.skipped_tracks));
                    }
                    if outcome.deferred_count > 0 {
                        parts.push(format!("{} DEFERRED", outcome.deferred_count));
                    }
                    if res.failed_tracks > 0 {
                        parts.push(format!("{} FAILED", res.failed_tracks));
                    }
                    let kind = if res.failed_tracks > 0 {
                        NoticeKind::Warn
                    } else {
                        NoticeKind::Success
                    };
                    Some((kind, format!("REPLAYGAIN_APPLIED // {}", parts.join(", "))))
                } else if res.failed_tracks > 0 {
                    let detail = res
                        .errors
                        .first()
                        .map(String::as_str)
                        .unwrap_or("CHECK LOGS");
                    Some((NoticeKind::Error, format!("REPLAYGAIN_FAILED // {detail}")))
                } else {
                    None
                }
            }
        },
    }
}

impl Coordinator {
    pub(super) fn is_scan_or_rg_busy(&self) -> bool {
        self.scan_cancel.is_some() || self.rg_cancel.is_some()
    }

    pub(super) fn cancel_replay_gain(&mut self) {
        self.pending_rg_full = false;
        self.pending_rg_paths.clear();
        if let Some(cancel) = &self.rg_cancel {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub(super) fn active_playback_paths(&self) -> HashSet<PathBuf> {
        let mut active = HashSet::new();
        if self.is_playing
            && let Some(cur) = self.queue.current()
        {
            active.insert(PathBuf::from(&cur.file_path));
        }
        if let Some(ap) = self.crossfade.active_target_path() {
            active.insert(PathBuf::from(ap));
        }
        for p in &self.pending_open_play {
            active.insert(p.clone());
        }
        active
    }

    pub(super) fn spawn_rsgain_probe(&mut self, warn_if_missing: bool) {
        self.rg_warn_if_missing_on_probe = warn_if_missing;
        let (tx, rx) = mpsc::unbounded_channel();
        self.rg_probe_rx = Some(rx);
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(probe_rsgain());
        });
    }

    pub(super) fn handle_rsgain_probe_done(&mut self, ver: Option<String>) {
        self.rg_probe_rx = None;
        self.rsgain_version = ver.clone();
        let _ = self
            .ui_tx
            .send(ControllerEvent::ReplayGainToolStatus(ver.clone()));
        if ver.is_some() {
            self.rsgain_missing_warned = false;
            self.rg_warn_if_missing_on_probe = false;
        } else if std::mem::take(&mut self.rg_warn_if_missing_on_probe)
            && self.settings.auto_replay_gain
            && !self.rsgain_missing_warned
        {
            self.rsgain_missing_warned = true;
            self.notice(
                NoticeKind::Warn,
                "AUTO_REPLAYGAIN // RSGAIN NOT FOUND IN PATH",
            );
        }
    }

    pub(super) fn scan_replay_gain_library(&mut self) {
        if self.albums.is_empty() {
            self.notice(NoticeKind::Info, "REPLAYGAIN // LIBRARY IS EMPTY");
            return;
        }
        if self.rg_cancel.is_some() {
            self.notice(NoticeKind::Info, "REPLAYGAIN_IN_PROGRESS");
            return;
        }
        if self.scan_cancel.is_some() || self.tag_save_in_flight {
            self.pending_rg_full = true;
            self.notice(
                NoticeKind::Info,
                "SCAN_IN_PROGRESS // REPLAYGAIN QUEUED",
            );
            return;
        }
        self.start_replay_gain(ReplayGainKind::Manual, None);
    }

    pub(super) fn queue_auto_replay_gain(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            if is_rsgain_supported(&p) && !self.pending_rg_paths.contains(&p) {
                self.pending_rg_paths.push(p);
            }
        }
    }

    pub(super) fn try_drain_deferred_replay_gain(&mut self) {
        if self.shutting_down
            || self.deferred_rg_paths.is_empty()
            || self.is_scan_or_rg_busy()
            || self.tag_save_in_flight
        {
            return;
        }
        let active = self.active_playback_paths();
        let targets: HashSet<PathBuf> = self.deferred_rg_paths.iter().cloned().collect();
        let plan = plan_replaygain_batches(&self.albums, Some(&targets), &active);
        if plan.batches.is_empty() {
            self.deferred_rg_paths = plan.deferred_paths;
            return;
        }
        self.deferred_rg_paths.clear();
        self.start_replay_gain_with_plan(ReplayGainKind::Auto, plan);
    }

    pub(super) fn start_replay_gain(
        &mut self,
        kind: ReplayGainKind,
        target_paths: Option<HashSet<PathBuf>>,
    ) {
        if self.shutting_down || self.is_scan_or_rg_busy() || self.tag_save_in_flight {
            return;
        }
        let plan = plan_replaygain_batches(
            &self.albums,
            target_paths.as_ref(),
            &self.active_playback_paths(),
        );
        self.start_replay_gain_with_plan(kind, plan);
    }

    fn start_replay_gain_with_plan(&mut self, kind: ReplayGainKind, plan: ReplayGainPlan) {
        for p in &plan.deferred_paths {
            if !self.deferred_rg_paths.contains(p) {
                self.deferred_rg_paths.push(p.clone());
            }
        }
        let total_planned = plan.total_tracks();
        let deferred_count = plan.deferred_paths.len();
        let unsupported_tracks = plan.unsupported_tracks;

        if plan.batches.is_empty() {
            if kind == ReplayGainKind::Manual {
                if deferred_count > 0 {
                    self.notice(
                        NoticeKind::Info,
                        "REPLAYGAIN // PLAYING ALBUM DEFERRED UNTIL TRACK CHANGES",
                    );
                } else if unsupported_tracks > 0 {
                    self.notice(
                        NoticeKind::Info,
                        "REPLAYGAIN_COMPLETE // NO SUPPORTED TRACKS",
                    );
                } else {
                    self.notice(NoticeKind::Info, "REPLAYGAIN // LIBRARY IS EMPTY");
                }
            }
            return;
        }

        self.rg_active_paths = plan.all_batch_paths();
        let report_skips = kind == ReplayGainKind::Manual;
        if report_skips {
            self.notice(NoticeKind::Info, "REPLAYGAIN_STARTED");
            let _ = self.ui_tx.send(ControllerEvent::ScanProgress {
                phase: "replaygain",
                scanned: 0,
                total: total_planned,
            });
        }

        let threads = self.render_tier.scan_threads;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let (done_tx, done_rx) = mpsc::unbounded_channel();
        self.rg_cancel = Some(cancel);
        self.rg_done_rx = Some(done_rx);

        let ui_tx = self.ui_tx.clone();
        tokio::task::spawn_blocking(move || {
            let tool_version = probe_rsgain();
            let mut cb = |p: ReplayGainProgress| {
                if report_skips || p.tagging_started {
                    let _ = ui_tx.send(ControllerEvent::ScanProgress {
                        phase: "replaygain",
                        scanned: p.completed,
                        total: p.total,
                    });
                }
            };
            let result = run_replaygain_scan(
                &plan.batches,
                &ReplayGainOptions {
                    max_threads: Some(threads),
                    skip_existing: true,
                    binary: None,
                    report_skips_as_progress: report_skips,
                },
                Some(&cancel_worker),
                Some(&mut cb),
            );
            let _ = done_tx.send(ReplayGainOutcome {
                kind,
                result,
                deferred_count,
                unsupported_tracks,
                total_planned,
                tool_version,
            });
        });
    }

    pub(super) fn handle_replay_gain_done(&mut self, done: Option<ReplayGainOutcome>) {
        self.rg_cancel = None;
        self.rg_done_rx = None;
        self.rg_active_paths.clear();
        let _ = self.ui_tx.send(ControllerEvent::ScanFinished);

        if let Some(outcome) = done {
            self.rsgain_version = outcome.tool_version.clone();
            let _ = self.ui_tx.send(ControllerEvent::ReplayGainToolStatus(
                outcome.tool_version.clone(),
            ));
            if outcome.tool_version.is_some() {
                self.rsgain_missing_warned = false;
            }
            if let Ok(res) = &outcome.result {
                let now = Instant::now();
                for p in &res.modified_paths {
                    self.suppress_watch_paths.insert(p.clone(), now);
                }
                self.forget_rg_tags(&res.modified_paths);
            }
            if let Some((kind, text)) = format_replaygain_notice(&outcome, self.rsgain_missing_warned)
            {
                if matches!(outcome.result, Err(ReplayGainError::NotInstalled))
                    && outcome.kind == ReplayGainKind::Auto
                {
                    self.rsgain_missing_warned = true;
                }
                self.notice(kind, text);
            }
        }
        self.drain_pending_work();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(
        kind: ReplayGainKind,
        result: Result<ReplayGainResult, ReplayGainError>,
        deferred_count: usize,
        unsupported_tracks: usize,
        total_planned: usize,
    ) -> ReplayGainOutcome {
        ReplayGainOutcome {
            kind,
            result,
            deferred_count,
            unsupported_tracks,
            total_planned,
            tool_version: Some("RSGAIN 3.8".to_owned()),
        }
    }

    #[test]
    fn format_notices_cover_manual_and_auto_outcomes() {
        assert_eq!(
            format_replaygain_notice(
                &outcome(ReplayGainKind::Manual, Err(ReplayGainError::NotInstalled), 0, 0, 1),
                false
            ),
            Some((
                NoticeKind::Error,
                "REPLAYGAIN_FAILED // RSGAIN NOT FOUND IN PATH".to_owned()
            ))
        );
        assert_eq!(
            format_replaygain_notice(
                &outcome(ReplayGainKind::Auto, Err(ReplayGainError::NotInstalled), 0, 0, 1),
                false
            ),
            Some((
                NoticeKind::Warn,
                "AUTO_REPLAYGAIN // RSGAIN NOT FOUND IN PATH".to_owned()
            ))
        );
        assert_eq!(
            format_replaygain_notice(
                &outcome(ReplayGainKind::Auto, Err(ReplayGainError::NotInstalled), 0, 0, 1),
                true
            ),
            None
        );

        let partial = ReplayGainResult {
            tagged_tracks: 4,
            skipped_tracks: 2,
            failed_tracks: 1,
            errors: vec!["bad file".to_owned()],
            ..Default::default()
        };
        assert_eq!(
            format_replaygain_notice(&outcome(ReplayGainKind::Manual, Ok(partial.clone()), 1, 0, 7), false),
            Some((
                NoticeKind::Warn,
                "REPLAYGAIN_COMPLETE // 4 TAGGED, 2 SKIPPED, 1 DEFERRED, 1 FAILED".to_owned()
            ))
        );
        assert_eq!(
            format_replaygain_notice(&outcome(ReplayGainKind::Auto, Ok(partial), 0, 0, 7), false),
            Some((
                NoticeKind::Warn,
                "REPLAYGAIN_APPLIED // 4 TAGGED, 2 SKIPPED, 1 FAILED".to_owned()
            ))
        );

        let all_skipped = ReplayGainResult {
            skipped_tracks: 5,
            ..Default::default()
        };
        assert_eq!(
            format_replaygain_notice(&outcome(ReplayGainKind::Manual, Ok(all_skipped.clone()), 0, 0, 5), false),
            Some((
                NoticeKind::Info,
                "REPLAYGAIN_COMPLETE // ALL TRACKS ALREADY TAGGED".to_owned()
            ))
        );
        assert_eq!(
            format_replaygain_notice(&outcome(ReplayGainKind::Auto, Ok(all_skipped), 0, 0, 5), false),
            None
        );

        let deferred_only = ReplayGainResult::default();
        assert_eq!(
            format_replaygain_notice(&outcome(ReplayGainKind::Manual, Ok(deferred_only), 2, 0, 0), false),
            Some((
                NoticeKind::Info,
                "REPLAYGAIN // PLAYING ALBUM DEFERRED UNTIL TRACK CHANGES".to_owned()
            ))
        );

        let cancelled = ReplayGainResult {
            cancelled: true,
            ..Default::default()
        };
        assert_eq!(
            format_replaygain_notice(&outcome(ReplayGainKind::Manual, Ok(cancelled), 0, 0, 3), false),
            None
        );
    }
}
