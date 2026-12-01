use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use lofty::config::ParseOptions;
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::ItemKey;
use rayon::prelude::*;
use thiserror::Error;

use crate::library::LibraryStore;
use crate::models::{Album, UNKNOWN_ALBUM};
use crate::scanner::file_stamp;

/// File extensions supported by `rsgain custom` (excludes raw `.aac` and `.alac`, which `rsgain` rejects).
pub const RSGAIN_EXTENSIONS: &[&str] = &[
    "flac", "mp3", "wav", "ogg", "oga", "spx", "m4a", "mp4", "wma", "aiff", "aif", "snd", "opus",
    "mp2", "wv", "ape", "dsf", "tak", "mpc", "mka",
];

const MAX_BATCH_ARG_BYTES: usize = 1_000_000;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);

#[derive(Debug, Error)]
pub enum ReplayGainError {
    #[error("rsgain binary not found in PATH")]
    NotInstalled,
    #[error("I/O error running rsgain: {0}")]
    Io(#[from] std::io::Error),
}

/// Returns whether `path` has an audio extension accepted by `rsgain`.
pub fn is_rsgain_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| RSGAIN_EXTENSIONS.iter().any(|s| s.eq_ignore_ascii_case(ext)))
}

/// Strips ANSI CSI escape sequences so CLI errors/versions display cleanly in UI toasts and tooltips.
pub(crate) fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for esc in chars.by_ref() {
                if ('@'..='~').contains(&esc) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Normalizes `rsgain --version` output into a short HUD label such as `"RSGAIN 3.8"`.
pub fn parse_rsgain_version(raw: &str) -> String {
    let cleaned = strip_ansi(raw);
    let Some(line) = cleaned.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return "RSGAIN".to_owned();
    };
    let mut parts = line.split_whitespace();
    let Some(name) = parts.next() else {
        return "RSGAIN".to_owned();
    };
    if name.eq_ignore_ascii_case("rsgain")
        && let Some(ver) = parts.next()
        && ver.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        return format!("RSGAIN {ver}");
    }
    "RSGAIN".to_owned()
}

/// Probes whether `rsgain` is installed on `PATH`, returning a short version label when available.
pub fn probe_rsgain() -> Option<String> {
    probe_rsgain_cmd("rsgain")
}

/// Probes a specific `rsgain`-compatible binary name/path, returning its version label if runnable.
pub fn probe_rsgain_cmd(bin: &str) -> Option<String> {
    let out = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let raw = if stdout.trim().is_empty() {
        String::from_utf8_lossy(&out.stderr)
    } else {
        stdout
    };
    Some(parse_rsgain_version(&raw))
}

/// Fast conservative check for existing ReplayGain tags using `lofty`.
///
/// Returns `true` only when a non-empty track gain tag (and album gain tag if `require_album`) is
/// verified; unreadable or unrecognized files return `false` so `rsgain -S` makes the final call.
pub fn has_replaygain_tags(path: &Path, require_album: bool) -> bool {
    let Ok(probe) = Probe::open(path) else {
        return false;
    };
    let Ok(tagged) = probe
        .options(ParseOptions::new().read_properties(false).read_cover_art(false))
        .read()
    else {
        return false;
    };

    let mut has_track = false;
    let mut has_album = false;
    for tag in tagged.tags() {
        for item in tag.items() {
            if !item.value().text().is_some_and(|v| !v.trim().is_empty()) {
                continue;
            }
            match item.key() {
                ItemKey::ReplayGainTrackGain | ItemKey::R128TrackGain => has_track = true,
                ItemKey::ReplayGainAlbumGain | ItemKey::R128AlbumGain => has_album = true,
                _ => {}
            }
        }
    }

    has_track && (!require_album || has_album)
}

/// ReplayGain values read from a file's tags (dB / linear peak). `None` = tag absent or unparsable.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ReplayGainTags {
    pub track_gain_db: Option<f64>,
    pub track_peak: Option<f64>,
    pub album_gain_db: Option<f64>,
    pub album_peak: Option<f64>,
}

/// Parses a gain string such as `"-6.54 dB"`, `"+1.20 dB"`, `"-6.54"` or `" -3,5 dB"`.
fn parse_gain_db(s: &str) -> Option<f64> {
    let t = s.trim();
    let t = match t.len().checked_sub(2).and_then(|i| t.get(i..)) {
        Some(suffix) if suffix.eq_ignore_ascii_case("db") => t[..t.len() - 2].trim_end(),
        _ => t,
    };
    let v: f64 = t.replace(',', ".").parse().ok()?;
    v.is_finite().then_some(v)
}

/// Parses a linear peak string such as `"0.988525"`; must be finite and non-negative.
fn parse_peak(s: &str) -> Option<f64> {
    let v: f64 = s.trim().replace(',', ".").parse().ok()?;
    (v.is_finite() && v >= 0.0).then_some(v)
}

/// Converts an R128 gain (Q7.8 integer relative to -23 LUFS) into ReplayGain dB (-18 LUFS reference).
fn parse_r128_gain_db(s: &str) -> Option<f64> {
    let q: f64 = s.trim().parse().ok()?;
    let v = q / 256.0 + 5.0;
    v.is_finite().then_some(v)
}

/// Reads ReplayGain tags with `lofty`. Unreadable files yield `ReplayGainTags::default()`.
pub fn read_replaygain_tags(path: &Path) -> ReplayGainTags {
    let Ok(probe) = Probe::open(path) else {
        return ReplayGainTags::default();
    };
    let Ok(tagged) = probe
        .options(ParseOptions::new().read_properties(false).read_cover_art(false))
        .read()
    else {
        return ReplayGainTags::default();
    };

    let first = |key: ItemKey| -> Option<String> {
        tagged
            .tags()
            .iter()
            .flat_map(|t| t.get_strings(key))
            .map(str::trim)
            .find(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let rg = |key: ItemKey| first(key).and_then(|v| parse_gain_db(&v));
    let r128 = |key: ItemKey| first(key).and_then(|v| parse_r128_gain_db(&v));
    let peak = |key: ItemKey| first(key).and_then(|v| parse_peak(&v));

    // Like mpv, never mix sources: a REPLAYGAIN_TRACK_GAIN tag selects the RG tags exclusively;
    // R128 is only used when no RG track gain exists.
    if let Some(track_gain_db) = rg(ItemKey::ReplayGainTrackGain) {
        return ReplayGainTags {
            track_gain_db: Some(track_gain_db),
            track_peak: peak(ItemKey::ReplayGainTrackPeak),
            album_gain_db: rg(ItemKey::ReplayGainAlbumGain),
            album_peak: peak(ItemKey::ReplayGainAlbumPeak),
        };
    }
    if let Some(track_gain_db) = r128(ItemKey::R128TrackGain) {
        return ReplayGainTags {
            track_gain_db: Some(track_gain_db),
            track_peak: None,
            album_gain_db: r128(ItemKey::R128AlbumGain),
            album_peak: None,
        };
    }
    ReplayGainTags::default()
}

impl ReplayGainTags {
    /// Gain in dB mpv would apply for `mode` (`"track"` or `"album"`) with `replaygain-clip=yes`,
    /// preamp 0 and fallback 0 (mirrors mpv's `decode_rgain`).
    ///
    /// A track gain is required: without it there is no ReplayGain (0 dB) in either mode. Album mode
    /// uses album gain + peak when album gain exists, else the track values. A missing peak counts as
    /// 1.0, so positive gain is capped at 0 dB. Unknown modes yield `0.0`. The result is clamped to
    /// `[-60, 30]` dB.
    pub fn gain_db(&self, mode: &str) -> f64 {
        let Some(track_gain) = self.track_gain_db.filter(|g| g.is_finite()) else {
            return 0.0;
        };
        let (gain, peak) = match mode {
            "track" => (track_gain, self.track_peak),
            "album" => match self.album_gain_db.filter(|g| g.is_finite()) {
                Some(g) => (g, self.album_peak),
                None => (track_gain, self.track_peak),
            },
            _ => return 0.0,
        };
        let peak = peak.filter(|p| p.is_finite() && *p >= 0.0).unwrap_or(1.0);
        let mut g = gain;
        if peak > 0.0 {
            g = g.min(-20.0 * peak.log10());
        }
        if g.is_finite() { g.clamp(-60.0, 30.0) } else { 0.0 }
    }
}

/// One invocation unit for `rsgain custom` (either a full album or a single loose track).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayGainBatch {
    pub files: Vec<PathBuf>,
    pub album_mode: bool,
}

/// Planned ReplayGain work split into immediately runnable batches, deferred active tracks, and skipped counts.
#[derive(Debug, Clone, Default)]
pub struct ReplayGainPlan {
    pub batches: Vec<ReplayGainBatch>,
    pub deferred_paths: Vec<PathBuf>,
    pub unsupported_tracks: usize,
}

impl ReplayGainPlan {
    /// Total number of tracks scheduled across all runnable batches.
    pub fn total_tracks(&self) -> usize {
        self.batches.iter().map(|b| b.files.len()).sum()
    }

    /// Set of all file paths included in runnable batches (used for watcher suppression).
    pub fn all_batch_paths(&self) -> HashSet<PathBuf> {
        let mut set = HashSet::with_capacity(self.total_tracks());
        for batch in &self.batches {
            set.extend(batch.files.iter().cloned());
        }
        set
    }
}

/// Groups library albums into `rsgain custom` batches.
///
/// Real albums are always processed together with album gain (`album_mode = true`), even when
/// `target_paths` names only newly added tracks in that album, so album loudness stays consistent.
/// Tracks under `Unknown Album` are scanned individually with track gain only (`album_mode = false`).
/// Any album/loose track colliding with `active_playback_paths` is placed in `deferred_paths`.
pub fn plan_replaygain_batches(
    albums: &[Album],
    target_paths: Option<&HashSet<PathBuf>>,
    active_playback_paths: &HashSet<PathBuf>,
) -> ReplayGainPlan {
    let mut plan = ReplayGainPlan::default();
    let mut deferred_seen = HashSet::new();

    for album in albums {
        let is_unknown = album.name == UNKNOWN_ALBUM;
        if let Some(targets) = target_paths
            && !is_unknown
            && !album
                .tracks
                .iter()
                .any(|t| targets.contains(Path::new(&t.file_path)))
        {
            continue;
        }

        let mut seen = HashSet::with_capacity(album.tracks.len());
        let mut supported = Vec::with_capacity(album.tracks.len());
        for track in &album.tracks {
            let p = PathBuf::from(&track.file_path);
            if is_unknown
                && let Some(targets) = target_paths
                && !targets.contains(&p)
            {
                continue;
            }
            if !seen.insert(p.clone()) {
                continue;
            }
            if is_rsgain_supported(&p) {
                supported.push(p);
            } else {
                plan.unsupported_tracks += 1;
            }
        }

        if supported.is_empty() {
            continue;
        }

        if is_unknown {
            for p in supported {
                if active_playback_paths.contains(&p) {
                    if deferred_seen.insert(p.clone()) {
                        plan.deferred_paths.push(p);
                    }
                } else {
                    plan.batches.push(ReplayGainBatch {
                        files: vec![p],
                        album_mode: false,
                    });
                }
            }
        } else if supported.iter().any(|p| active_playback_paths.contains(p)) {
            for p in supported {
                if deferred_seen.insert(p.clone()) {
                    plan.deferred_paths.push(p);
                }
            }
        } else {
            let mut chunk = Vec::new();
            let mut bytes = 0usize;
            for p in supported {
                let path_bytes = p.as_os_str().len() + 1;
                if !chunk.is_empty() && bytes + path_bytes > MAX_BATCH_ARG_BYTES {
                    plan.batches.push(ReplayGainBatch {
                        files: std::mem::take(&mut chunk),
                        album_mode: true,
                    });
                    bytes = 0;
                }
                bytes += path_bytes;
                chunk.push(p);
            }
            if !chunk.is_empty() {
                plan.batches.push(ReplayGainBatch {
                    files: chunk,
                    album_mode: true,
                });
            }
        }
    }

    plan
}

/// Builds `rsgain custom` arguments matching `rsgain easy`'s default preset (`-18 LUFS`, `-c p`, `-s i`).
pub(crate) fn build_rsgain_args(batch: &ReplayGainBatch, skip_existing: bool) -> Vec<OsString> {
    let mut args = Vec::with_capacity(batch.files.len() + 8);
    args.push(OsString::from("custom"));
    if batch.album_mode {
        args.push(OsString::from("-a"));
    }
    args.push(OsString::from("-s"));
    args.push(OsString::from("i"));
    args.push(OsString::from("-c"));
    args.push(OsString::from("p"));
    if skip_existing {
        args.push(OsString::from("-S"));
    }
    args.push(OsString::from("--"));
    for file in &batch.files {
        args.push(file.as_os_str().to_os_string());
    }
    args
}

#[derive(Debug, Clone, Default)]
pub struct ReplayGainOptions {
    pub max_threads: Option<usize>,
    pub skip_existing: bool,
    pub binary: Option<String>,
    pub report_skips_as_progress: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ReplayGainProgress {
    pub completed: usize,
    pub total: usize,
    pub tagging_started: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ReplayGainResult {
    pub tagged_tracks: usize,
    pub skipped_tracks: usize,
    pub failed_tracks: usize,
    pub modified_paths: Vec<PathBuf>,
    pub errors: Vec<String>,
    pub cancelled: bool,
}

#[derive(Default)]
struct BatchOutcome {
    tagged: usize,
    skipped: usize,
    failed: usize,
    modified_paths: Vec<PathBuf>,
    errors: Vec<String>,
}

fn first_error_line(out: &std::process::Output) -> String {
    let stderr = strip_ansi(&String::from_utf8_lossy(&out.stderr));
    let stdout = strip_ansi(&String::from_utf8_lossy(&out.stdout));
    let line = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("rsgain exited with {}", out.status));
    let mut trimmed: String = line.chars().take(140).collect();
    if line.chars().count() > 140 {
        trimmed.push_str("...");
    }
    trimmed
}

fn execute_batch(
    bin: &str,
    batch: &ReplayGainBatch,
    skip_existing: bool,
    on_invoke: &dyn Fn(),
) -> BatchOutcome {
    let existing: Vec<PathBuf> = batch.files.iter().filter(|p| p.is_file()).cloned().collect();
    if existing.is_empty() {
        return BatchOutcome::default();
    }

    if skip_existing
        && existing
            .iter()
            .all(|p| has_replaygain_tags(p, batch.album_mode))
    {
        return BatchOutcome {
            skipped: existing.len(),
            ..Default::default()
        };
    }

    on_invoke();

    let pre_stamps: Vec<Option<(i64, i64)>> = existing.iter().map(|p| file_stamp(p)).collect();
    let exec_batch = ReplayGainBatch {
        files: existing,
        album_mode: batch.album_mode,
    };
    let args = build_rsgain_args(&exec_batch, skip_existing);
    match Command::new(bin).args(&args).stdin(Stdio::null()).output() {
        Ok(out) => {
            let mut modified_paths = Vec::new();
            for (path, pre) in exec_batch.files.iter().zip(pre_stamps.iter()) {
                if file_stamp(path) != *pre {
                    modified_paths.push(path.clone());
                }
            }
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if !modified_paths.is_empty() || stdout.contains("Gain:") {
                    BatchOutcome {
                        tagged: exec_batch.files.len(),
                        modified_paths,
                        ..Default::default()
                    }
                } else {
                    BatchOutcome {
                        skipped: exec_batch.files.len(),
                        modified_paths,
                        ..Default::default()
                    }
                }
            } else {
                BatchOutcome {
                    failed: exec_batch.files.len(),
                    modified_paths,
                    errors: vec![first_error_line(&out)],
                    ..Default::default()
                }
            }
        }
        Err(err) => BatchOutcome {
            failed: exec_batch.files.len(),
            errors: vec![err.to_string()],
            ..Default::default()
        },
    }
}

/// Runs `rsgain` across `batches` in a bounded worker pool and syncs modified `(mtime, size)` stamps
/// back into `library.json`.
pub fn run_replaygain_scan(
    batches: &[ReplayGainBatch],
    options: &ReplayGainOptions,
    cancel: Option<&AtomicBool>,
    progress: Option<&mut (dyn FnMut(ReplayGainProgress) + Send)>,
) -> Result<ReplayGainResult, ReplayGainError> {
    let bin = options.binary.as_deref().unwrap_or("rsgain");
    if probe_rsgain_cmd(bin).is_none() {
        return Err(ReplayGainError::NotInstalled);
    }

    let total: usize = batches.iter().map(|b| b.files.len()).sum();
    if total == 0 {
        return Ok(ReplayGainResult::default());
    }

    let threads = options
        .max_threads
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .min(4)
        })
        .max(1);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .map_err(std::io::Error::other)?;

    let done = AtomicUsize::new(0);
    let tagging_started = AtomicBool::new(false);
    let cancelled = AtomicBool::new(false);
    let last_emit = Mutex::new(Instant::now() - PROGRESS_INTERVAL);
    let cb_lock = progress.map(Mutex::new);

    let emit_progress = |force: bool, started_now: bool| {
        let Some(ref lock) = cb_lock else {
            return;
        };
        if !force
            && let Ok(t) = last_emit.try_lock()
            && t.elapsed() < PROGRESS_INTERVAL
        {
            return;
        }
        if let Ok(mut t) = last_emit.lock() {
            *t = Instant::now();
        }
        if let Ok(mut cb) = lock.lock() {
            cb(ReplayGainProgress {
                completed: done.load(Ordering::Acquire).min(total),
                total,
                tagging_started: started_now,
            });
        }
    };

    let outcomes: Vec<BatchOutcome> = pool.install(|| {
        batches
            .par_iter()
            .map(|batch| {
                if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                    cancelled.store(true, Ordering::Release);
                    return BatchOutcome::default();
                }

                let outcome = execute_batch(bin, batch, options.skip_existing, &|| {
                    let first_start = !tagging_started.swap(true, Ordering::AcqRel);
                    emit_progress(first_start, true);
                });

                let completed = done.fetch_add(batch.files.len(), Ordering::AcqRel) + batch.files.len();
                let started_now = tagging_started.load(Ordering::Acquire);
                if options.report_skips_as_progress || started_now {
                    emit_progress(completed >= total, started_now);
                }
                outcome
            })
            .collect()
    });

    let mut result = ReplayGainResult {
        cancelled: cancelled.load(Ordering::Acquire)
            || cancel.is_some_and(|c| c.load(Ordering::Acquire)),
        ..Default::default()
    };
    let mut mod_seen = HashSet::new();
    for o in outcomes {
        result.tagged_tracks += o.tagged;
        result.skipped_tracks += o.skipped;
        result.failed_tracks += o.failed;
        for p in o.modified_paths {
            if mod_seen.insert(p.clone()) {
                result.modified_paths.push(p);
            }
        }
        result.errors.extend(o.errors);
    }

    if !result.modified_paths.is_empty()
        && let Err(err) = LibraryStore::refresh_file_stamps(&result.modified_paths)
    {
        tracing::warn!(error = %err, "Refreshing library stamps after ReplayGain failed");
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{AlbumDto, TrackDto};
    use crate::models::{Track, UNKNOWN_ARTIST};
    use crate::scanner::{PrunePolicy, ScanOptions, Scanner};
    use crate::tag_writer::{TagEdit, TagWriter};
    use crate::test_util::{TempDir, minimal_flac_bytes};
    use lofty::file::AudioFile;
    use lofty::tag::{ItemValue, Tag, TagItem};

    fn make_track(path: &str, album: &str) -> Track {
        Track {
            id: path.to_owned(),
            title: "T".to_owned(),
            artist: "Artist".to_owned(),
            album: album.to_owned(),
            duration: 1.0,
            file_path: path.to_owned(),
            track_number: 1,
            disc_number: 1,
            codec: "FLAC".to_owned(),
            sample_rate: 44_100,
            bits_per_sample: 16,
            channels: 2,
            bitrate_kbps: 0,
            cover_thumb_path: None,
            cover_full_path: None,
        }
    }

    fn make_album(name: &str, paths: &[&str]) -> Album {
        Album {
            name: name.to_owned(),
            artist: UNKNOWN_ARTIST.to_owned(),
            cover_thumb_path: None,
            cover_full_path: None,
            year: 2024,
            added_at: 1,
            tracks: paths.iter().map(|p| make_track(p, name)).collect(),
        }
    }

    #[test]
    fn supported_extensions_cover_rsgain_formats_and_reject_aac_alac() {
        for ok in [
            "/music/a.flac",
            "/music/b.MP3",
            "/music/c.opus",
            "/music/d.m4a",
            "/music/e.ogg",
            "/music/f.wav",
            "/music/g.wv",
        ] {
            assert!(is_rsgain_supported(Path::new(ok)), "{ok}");
        }
        for bad in [
            "/music/a.aac",
            "/music/b.alac",
            "/music/c.jpg",
            "/music/noext",
        ] {
            assert!(!is_rsgain_supported(Path::new(bad)), "{bad}");
        }
    }

    #[test]
    fn version_parser_strips_ansi_and_extracts_version() {
        assert_eq!(parse_rsgain_version("rsgain 3.8 - using:\n  libebur128"), "RSGAIN 3.8");
        assert_eq!(
            parse_rsgain_version("\x1b[1;32mrsgain\x1b[0m 3.8 - using:"),
            "RSGAIN 3.8"
        );
        assert_eq!(parse_rsgain_version(""), "RSGAIN");
        assert_eq!(parse_rsgain_version("unexpected banner"), "RSGAIN");
    }

    #[test]
    fn arg_builder_emits_expected_custom_flags() {
        let album_batch = ReplayGainBatch {
            files: vec![PathBuf::from("/music/-odd.flac"), PathBuf::from("/music/02.flac")],
            album_mode: true,
        };
        assert_eq!(
            build_rsgain_args(&album_batch, true),
            vec![
                OsString::from("custom"),
                OsString::from("-a"),
                OsString::from("-s"),
                OsString::from("i"),
                OsString::from("-c"),
                OsString::from("p"),
                OsString::from("-S"),
                OsString::from("--"),
                OsString::from("/music/-odd.flac"),
                OsString::from("/music/02.flac"),
            ]
        );

        let track_batch = ReplayGainBatch {
            files: vec![PathBuf::from("/music/loose.mp3")],
            album_mode: false,
        };
        assert_eq!(
            build_rsgain_args(&track_batch, false),
            vec![
                OsString::from("custom"),
                OsString::from("-s"),
                OsString::from("i"),
                OsString::from("-c"),
                OsString::from("p"),
                OsString::from("--"),
                OsString::from("/music/loose.mp3"),
            ]
        );
    }

    #[test]
    fn planner_groups_albums_isolates_unknown_and_defers_active_playback() {
        let albums = vec![
            make_album("Real Album", &["/m/a/01.flac", "/m/a/02.flac"]),
            make_album("Playing Album", &["/m/p/01.flac", "/m/p/02.flac"]),
            make_album(UNKNOWN_ALBUM, &["/m/u/01.mp3", "/m/u/02.flac", "/m/u/03.aac"]),
        ];
        let active = HashSet::from([PathBuf::from("/m/p/02.flac"), PathBuf::from("/m/u/01.mp3")]);

        // Full library plan
        let full = plan_replaygain_batches(&albums, None, &active);
        assert_eq!(full.unsupported_tracks, 1);
        assert_eq!(
            full.deferred_paths,
            vec![
                PathBuf::from("/m/p/01.flac"),
                PathBuf::from("/m/p/02.flac"),
                PathBuf::from("/m/u/01.mp3"),
            ]
        );
        assert_eq!(
            full.batches,
            vec![
                ReplayGainBatch {
                    files: vec![PathBuf::from("/m/a/01.flac"), PathBuf::from("/m/a/02.flac")],
                    album_mode: true,
                },
                ReplayGainBatch {
                    files: vec![PathBuf::from("/m/u/02.flac")],
                    album_mode: false,
                },
            ]
        );

        // Incremental target targeting just track 01 of Real Album expands to full album;
        // targeting unknown track 02 runs only track 02.
        let targets = HashSet::from([PathBuf::from("/m/a/01.flac"), PathBuf::from("/m/u/02.flac")]);
        let inc = plan_replaygain_batches(&albums, Some(&targets), &HashSet::new());
        assert_eq!(inc.unsupported_tracks, 0);
        assert!(inc.deferred_paths.is_empty());
        assert_eq!(
            inc.batches,
            vec![
                ReplayGainBatch {
                    files: vec![PathBuf::from("/m/a/01.flac"), PathBuf::from("/m/a/02.flac")],
                    album_mode: true,
                },
                ReplayGainBatch {
                    files: vec![PathBuf::from("/m/u/02.flac")],
                    album_mode: false,
                },
            ]
        );
    }

    #[test]
    fn has_replaygain_tags_checks_track_and_album_requirements() {
        let dir = TempDir::new("rg-tags");
        let path = dir.join("01.flac");
        std::fs::write(&path, minimal_flac_bytes()).unwrap();
        assert!(!has_replaygain_tags(&path, false));
        assert!(!has_replaygain_tags(&path, true));

        let mut tagged = Probe::open(&path).unwrap().read().unwrap();
        let tt = tagged.primary_tag_type();
        if tagged.primary_tag().is_none() {
            tagged.insert_tag(Tag::new(tt));
        }
        let tag = tagged.primary_tag_mut().unwrap();
        tag.insert(TagItem::new(
            ItemKey::ReplayGainTrackGain,
            ItemValue::Text("-6.50 dB".to_owned()),
        ));
        tagged
            .save_to_path(&path, lofty::config::WriteOptions::default())
            .unwrap();

        assert!(has_replaygain_tags(&path, false));
        assert!(!has_replaygain_tags(&path, true));

        let mut tagged = Probe::open(&path).unwrap().read().unwrap();
        tagged.primary_tag_mut().unwrap().insert(TagItem::new(
            ItemKey::ReplayGainAlbumGain,
            ItemValue::Text("-7.10 dB".to_owned()),
        ));
        tagged
            .save_to_path(&path, lofty::config::WriteOptions::default())
            .unwrap();

        assert!(has_replaygain_tags(&path, false));
        assert!(has_replaygain_tags(&path, true));
    }

    #[test]
    fn gain_and_peak_parsers() {
        assert_eq!(parse_gain_db("-6.54 dB"), Some(-6.54));
        assert_eq!(parse_gain_db("+1.20 dB"), Some(1.2));
        assert_eq!(parse_gain_db("-6.54"), Some(-6.54));
        assert_eq!(parse_gain_db(" -3,5 dB"), Some(-3.5));
        assert_eq!(parse_gain_db("2.0 db"), Some(2.0));
        assert_eq!(parse_gain_db("abc"), None);
        assert_eq!(parse_gain_db(""), None);
        assert_eq!(parse_gain_db("dB"), None);
        assert_eq!(parse_gain_db("NaN dB"), None);
        assert_eq!(parse_gain_db("inf"), None);
        assert_eq!(parse_peak("0.988525"), Some(0.988525));
        assert_eq!(parse_peak("-0.1"), None);
        assert_eq!(parse_peak("nan"), None);
        assert_eq!(parse_peak("x"), None);
        assert_eq!(parse_r128_gain_db("-1280"), Some(0.0));
        assert_eq!(parse_r128_gain_db("0"), Some(5.0));
        assert_eq!(parse_r128_gain_db("x"), None);
    }

    #[test]
    fn gain_db_modes_fallback_and_clip() {
        let t = ReplayGainTags {
            track_gain_db: Some(-5.0),
            track_peak: Some(0.5),
            album_gain_db: Some(-7.0),
            album_peak: Some(0.8),
        };
        assert_eq!(t.gain_db("track"), -5.0);
        assert_eq!(t.gain_db("album"), -7.0);
        assert_eq!(t.gain_db("off"), 0.0);
        assert_eq!(t.gain_db(""), 0.0);

        let only_track = ReplayGainTags {
            track_gain_db: Some(-4.0),
            ..Default::default()
        };
        assert_eq!(only_track.gain_db("track"), -4.0);
        assert_eq!(only_track.gain_db("album"), -4.0);
        // Album-only tags: no track gain means no ReplayGain at all, in both modes.
        let only_album = ReplayGainTags {
            album_gain_db: Some(-4.0),
            album_peak: Some(0.5),
            ..Default::default()
        };
        assert_eq!(only_album.gain_db("track"), 0.0);
        assert_eq!(only_album.gain_db("album"), 0.0);
        assert_eq!(ReplayGainTags::default().gain_db("album"), 0.0);

        // Album mode falls back to track gain AND track peak (album gain absent).
        let fallback = ReplayGainTags {
            track_gain_db: Some(6.0),
            track_peak: Some(0.5),
            album_peak: Some(0.1),
            ..Default::default()
        };
        assert!((fallback.gain_db("album") - 6.0).abs() < 0.001);

        // Missing peak counts as 1.0: positive gain is capped at 0 dB.
        let no_peak = ReplayGainTags {
            track_gain_db: Some(6.0),
            album_gain_db: Some(3.0),
            ..Default::default()
        };
        assert_eq!(no_peak.gain_db("track"), 0.0);
        assert_eq!(no_peak.gain_db("album"), 0.0);
        let neg_no_peak = ReplayGainTags {
            track_gain_db: Some(-6.0),
            ..Default::default()
        };
        assert_eq!(neg_no_peak.gain_db("track"), -6.0);

        let clip = ReplayGainTags {
            track_gain_db: Some(6.0),
            track_peak: Some(0.9),
            ..Default::default()
        };
        assert!((clip.gain_db("track") - 0.915).abs() < 0.001);

        // Clamp to [-60, 30]; peak below 1 lets large gain through up to the clamp.
        let extreme = ReplayGainTags {
            track_gain_db: Some(100.0),
            track_peak: Some(0.001),
            ..Default::default()
        };
        assert_eq!(extreme.gain_db("track"), 30.0);
        let very_quiet = ReplayGainTags {
            track_gain_db: Some(-100.0),
            ..Default::default()
        };
        assert_eq!(very_quiet.gain_db("track"), -60.0);
    }

    #[test]
    fn read_replaygain_tags_reads_rg_and_r128() {
        let dir = TempDir::new("rg-read");
        let path = dir.join("01.flac");
        std::fs::write(&path, minimal_flac_bytes()).unwrap();
        assert_eq!(read_replaygain_tags(&path), ReplayGainTags::default());
        assert_eq!(
            read_replaygain_tags(&dir.join("missing.flac")),
            ReplayGainTags::default()
        );

        let mut tagged = Probe::open(&path).unwrap().read().unwrap();
        let tt = tagged.primary_tag_type();
        if tagged.primary_tag().is_none() {
            tagged.insert_tag(Tag::new(tt));
        }
        let tag = tagged.primary_tag_mut().unwrap();
        for (k, v) in [
            (ItemKey::ReplayGainTrackGain, "-6.54 dB"),
            (ItemKey::ReplayGainTrackPeak, "0.988525"),
            (ItemKey::R128AlbumGain, "-1280"),
        ] {
            tag.insert(TagItem::new(k, ItemValue::Text(v.to_owned())));
        }
        tagged
            .save_to_path(&path, lofty::config::WriteOptions::default())
            .unwrap();

        let r = read_replaygain_tags(&path);
        assert_eq!(r.track_gain_db, Some(-6.54));
        assert_eq!(r.track_peak, Some(0.988525));
        // RG track gain present: R128 album gain must not be mixed in.
        assert_eq!(r.album_gain_db, None);
        assert_eq!(r.album_peak, None);

        // R128-only file: track + album from R128, no peaks.
        let path2 = dir.join("02.flac");
        std::fs::write(&path2, minimal_flac_bytes()).unwrap();
        let mut tagged = Probe::open(&path2).unwrap().read().unwrap();
        let tt = tagged.primary_tag_type();
        if tagged.primary_tag().is_none() {
            tagged.insert_tag(Tag::new(tt));
        }
        let tag = tagged.primary_tag_mut().unwrap();
        for (k, v) in [
            (ItemKey::R128TrackGain, "-512"),
            (ItemKey::R128AlbumGain, "-1280"),
        ] {
            tag.insert(TagItem::new(k, ItemValue::Text(v.to_owned())));
        }
        tagged
            .save_to_path(&path2, lofty::config::WriteOptions::default())
            .unwrap();
        let r = read_replaygain_tags(&path2);
        assert_eq!(r.track_gain_db, Some(3.0));
        assert_eq!(r.album_gain_db, Some(0.0));
        assert_eq!(r.track_peak, None);
        assert_eq!(r.album_peak, None);
    }

    #[cfg(unix)]
    fn write_exec_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        let mut perms = std::fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).unwrap();
    }

    #[test]
    fn missing_binary_returns_not_installed() {
        let batches = vec![ReplayGainBatch {
            files: vec![PathBuf::from("/nonexistent.flac")],
            album_mode: false,
        }];
        let err = run_replaygain_scan(
            &batches,
            &ReplayGainOptions {
                binary: Some("definitely-missing-rsgain-binary-xyz".to_owned()),
                ..Default::default()
            },
            None,
            None,
        )
        .unwrap_err();
        assert!(matches!(err, ReplayGainError::NotInstalled));
    }

    #[cfg(unix)]
    #[test]
    fn mock_rsgain_run_refreshes_stamps_prevents_rescan_reparse_and_handles_skip_error_cancel() {
        let dir = TempDir::new("rg-runner");
        let app_dir = dir.join("app");
        let music_dir = dir.join("music");
        std::fs::create_dir_all(&music_dir).unwrap();

        let t1 = music_dir.join("01.flac");
        let t2 = music_dir.join("02.flac");
        for (p, title) in [(&t1, "One"), (&t2, "Two")] {
            std::fs::write(p, minimal_flac_bytes()).unwrap();
            TagWriter::write(
                p,
                &TagEdit {
                    title: Some(title.into()),
                    artist: Some("Artist".into()),
                    album: Some("Mock Album".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        }

        // Mock rsgain that echoes version, appends a byte to target files (bumping size & mtime),
        // and records invocations.
        let calls_log = dir.join("calls.log");
        let mock_bin = dir.join("mock-rsgain");
        write_exec_script(
            &mock_bin,
            &format!(
                r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    echo "rsgain 3.8 - using:"
    exit 0
fi
echo "$@" >> "{}"
seen_sep=0
for arg in "$@"; do
    if [ "$seen_sep" = "1" ]; then
        printf '\0' >> "$arg"
    elif [ "$arg" = "--" ]; then
        seen_sep=1
    fi
done
echo "  Gain:     -5.00 dB"
exit 0
"#,
                calls_log.display()
            ),
        );

        crate::paths::with_test_app_dir(&app_dir, || {
            let scan_res = Scanner::scan(
                std::slice::from_ref(&music_dir),
                ScanOptions {
                    prune: PrunePolicy::Safe,
                    max_threads: Some(1),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
            assert_eq!(scan_res.added_paths.len(), 2);

            let batches = vec![ReplayGainBatch {
                files: vec![t1.clone(), t2.clone()],
                album_mode: true,
            }];
            let mut progress_events = Vec::new();
            let mut cb = |p: ReplayGainProgress| progress_events.push(p);
            let res = run_replaygain_scan(
                &batches,
                &ReplayGainOptions {
                    max_threads: Some(1),
                    skip_existing: true,
                    binary: Some(mock_bin.to_string_lossy().into_owned()),
                    report_skips_as_progress: true,
                },
                None,
                Some(&mut cb),
            )
            .unwrap();

            assert_eq!(res.tagged_tracks, 2);
            assert_eq!(res.failed_tracks, 0);
            assert_eq!(res.modified_paths.len(), 2);
            assert!(!progress_events.is_empty());
            assert_eq!(progress_events.last().unwrap().completed, 2);

            // Fast stamp sync must keep subsequent scans from re-parsing these files.
            let rescan = Scanner::scan(
                std::slice::from_ref(&music_dir),
                ScanOptions {
                    prune: PrunePolicy::Safe,
                    max_threads: Some(1),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
            assert_eq!(rescan.updated_tracks, 0);
            assert!(rescan.updated_paths.is_empty());

            // Pre-check skips already-tagged files without invoking the binary.
            let _ = std::fs::remove_file(&calls_log);
            for p in [&t1, &t2] {
                let mut tf = Probe::open(p).unwrap().read().unwrap();
                let tag = tf.primary_tag_mut().unwrap();
                tag.insert(TagItem::new(
                    ItemKey::ReplayGainTrackGain,
                    ItemValue::Text("-5.00 dB".to_owned()),
                ));
                tag.insert(TagItem::new(
                    ItemKey::ReplayGainAlbumGain,
                    ItemValue::Text("-5.00 dB".to_owned()),
                ));
                tf.save_to_path(p, lofty::config::WriteOptions::default())
                    .unwrap();
            }
            let skipped = run_replaygain_scan(
                &batches,
                &ReplayGainOptions {
                    max_threads: Some(1),
                    skip_existing: true,
                    binary: Some(mock_bin.to_string_lossy().into_owned()),
                    report_skips_as_progress: false,
                },
                None,
                None,
            )
            .unwrap();
            assert_eq!(skipped.skipped_tracks, 2);
            assert_eq!(skipped.tagged_tracks, 0);
            assert!(!calls_log.exists());

            // Cancellation stops batches before spawning.
            let cancel = AtomicBool::new(true);
            let cancelled_res = run_replaygain_scan(
                &batches,
                &ReplayGainOptions {
                    max_threads: Some(1),
                    skip_existing: false,
                    binary: Some(mock_bin.to_string_lossy().into_owned()),
                    report_skips_as_progress: true,
                },
                Some(&cancel),
                None,
            )
            .unwrap();
            assert!(cancelled_res.cancelled);
            assert_eq!(cancelled_res.tagged_tracks, 0);
        });

        // Failing binary reports error cleanly.
        let fail_bin = dir.join("fail-rsgain");
        write_exec_script(
            &fail_bin,
            r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    echo "rsgain 3.8"
    exit 0
fi
echo "[✘] Simulated tag error" >&2
exit 2
"#,
        );
        let fail_res = run_replaygain_scan(
            &[ReplayGainBatch {
                files: vec![t1],
                album_mode: false,
            }],
            &ReplayGainOptions {
                max_threads: Some(1),
                skip_existing: false,
                binary: Some(fail_bin.to_string_lossy().into_owned()),
                report_skips_as_progress: true,
            },
            None,
            None,
        )
        .unwrap();
        assert_eq!(fail_res.failed_tracks, 1);
        assert_eq!(fail_res.errors, vec!["[✘] Simulated tag error".to_owned()]);
        let _ = (AlbumDto::default(), TrackDto::default());
    }
}
