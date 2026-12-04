use std::time::{Duration, Instant};

use std::path::{Path, PathBuf};

use rustygrade_audio::{
    AlsaDirect, AlsaMixer, AudioDevice, BRIDGE_NODE_NAME, BitPerfectKind, BitPerfectStatus,
    BridgeEvent, DirectDevice, HwGain, HwVolume, MpvEngine, PeqFilterKind, PeqFilterSpec,
    PipeWireBridge, cubic_db, cubic_level, evaluate_bit_perfect, restore_default_sink,
    sink_volume_for_card,
};
use rustygrade_core::{
    CoverPaths, DirectVolumeBridge, PeqFilterType, PeqProfile, ReplayGainTags, read_replaygain_tags,
};
use rustygrade_linux::{DeviceReservation, ReservationError};
use tracing::{info, warn};

use super::Coordinator;
use super::types::{ControllerEvent, DeviceOption, NoticeKind};

const CARD_FREE_POLL: Duration = Duration::from_millis(50);
const CARD_FREE_POLLS: u32 = 50;
const CARD_FREE_STABLE: u32 = 3;
const LEAVE_DIRECT_SETTLE: Duration = Duration::from_millis(1000);
pub(super) const OUTPUT_RETRIES: u32 = 3;
pub(super) const OUTPUT_RETRY_BASE: Duration = Duration::from_millis(150);

const RG_TAG_CACHE_CAP: usize = 64;
/// System stage assumed when the DAC's level cannot be read at all (about -18 dB): never full.
const UNKNOWN_SINK_STAGE: f64 = 0.5;
const SINK_QUERY_TIMEOUT: Duration = Duration::from_millis(400);
/// After leaving direct, how long to wait for PipeWire's sink for the DAC to come back.
const SINK_RETURN_WAIT: Duration = Duration::from_millis(2000);
/// Ignore system-stage changes smaller than this (slider units) when mirroring external edits.
const SINK_STAGE_EPSILON: f64 = 0.005;

/// Crash-recovery record of the user's default sink while the bridge holds the default.
/// Empty content means the key was unset before Rustygrade pinned it.
fn pinned_default_file() -> PathBuf {
    CoverPaths::app_dir().join("direct-default-sink.json")
}

fn read_pinned_default(path: &Path) -> Option<Option<String>> {
    let raw = std::fs::read_to_string(path).ok()?;
    let raw = raw.trim();
    Some((!raw.is_empty()).then(|| raw.to_owned()))
}

/// Hardware gain for direct mode: system stage (what PipeWire's sink applied before direct, now
/// the bridge sink's volume) × app volume, both on the cubic curve, plus the track's ReplayGain.
fn direct_gain(sink_vol: f64, app_vol: f64, rg_db: f64) -> HwGain {
    HwGain::new(sink_vol * app_vol, cubic_db(sink_vol) + cubic_db(app_vol) + rg_db)
}

/// New system stage after someone else (alsamixer, the DAC's own buttons) moved the control from
/// `base` to `now`: the same dB step is applied to the system stage, so steps, clamping and
/// rounding in what Rustygrade wrote never feed back.
///
/// When the previous reading sat at the control's floor or ceiling, what Rustygrade asked for
/// (`target_db`) was clamped, so the step is measured from that unclamped target instead.
fn sink_stage_after_external_change(
    sink_vol: f64,
    target_db: f64,
    base: HwVolume,
    now: HwVolume,
) -> Option<f64> {
    let v = match (base, now) {
        (HwVolume::Db { cur: b, min, max }, HwVolume::Db { cur: n, .. }) => {
            if !b.is_finite() || !n.is_finite() || (n - b).abs() < 0.01 || sink_vol <= 0.0 {
                return None;
            }
            let clamped = (b - min).abs() < 0.01 || (b - max).abs() < 0.01;
            let from = if clamped && target_db.is_finite() {
                target_db
            } else {
                b
            };
            cubic_level(cubic_db(sink_vol) + (n - from))
        }
        (HwVolume::Raw(b), HwVolume::Raw(n)) => {
            if b <= 0.0 || (n - b).abs() < 1e-6 {
                return None;
            }
            sink_vol * n / b
        }
        _ => return None,
    };
    Some(v.clamp(0.0, 1.0))
}

/// The system stage to start direct mode with: the lower of PipeWire's own sink volume for the
/// DAC (covers software volume) and what the DAC's control reads.
fn initial_sink_stage(pipewire: Option<f64>, hardware: Option<f64>) -> f64 {
    match (pipewire, hardware) {
        (Some(p), Some(h)) => p.min(h),
        (Some(v), None) | (None, Some(v)) => v,
        (None, None) => UNKNOWN_SINK_STAGE,
    }
    .clamp(0.0, 1.0)
}

/// App volume to use after leaving direct so the DAC is not louder than it was in direct.
/// PipeWire restores its own sink volume (`restored`); only ever lowers the app volume, since
/// the new output may not be the same DAC.
fn app_volume_after_direct(app_vol: f64, sink_in_direct: f64, restored: Option<f64>) -> f64 {
    match restored {
        Some(r) if r > 0.0 && sink_in_direct + SINK_STAGE_EPSILON < r => {
            (app_vol * sink_in_direct / r).clamp(0.0, 1.0)
        }
        _ => app_vol,
    }
}

pub(super) fn saved_device_replacement(saved: &str) -> Option<String> {
    let bridge = saved.split_once('/').is_some_and(|(backend, node)| {
        matches!(backend, "pipewire" | "pulse")
            && (node == BRIDGE_NODE_NAME || node == "retrograde-direct-bridge")
    });
    if bridge {
        return Some("auto".to_owned());
    }
    if AlsaDirect::is_direct(saved)
        && let Some(card) = AlsaDirect::card_of(saved)
        && !AlsaDirect::is_usb_card(card)
    {
        return Some("auto".to_owned());
    }
    None
}

pub(super) fn direct_failure_message(holders: &[String]) -> String {
    if holders.is_empty() {
        "DIRECT_OUTPUT // THE CARD COULD NOT BE OPENED. PRESS PLAY TO RETRY".to_owned()
    } else {
        format!(
            "DIRECT_OUTPUT // CARD BUSY: IN USE BY {}. PRESS PLAY TO RETRY",
            holders.join(", ").to_uppercase()
        )
    }
}

/// Builds deduplicated OUTPUT menu entries: System Default (`auto`), shared sinks, then direct DACs.
pub(crate) fn build_device_options(
    mpv_devs: &[AudioDevice],
    direct_devs: &[DirectDevice],
    selected: &str,
) -> Vec<DeviceOption> {
    let mut opts = vec![DeviceOption {
        id: "auto".to_owned(),
        label: "System Default".to_owned(),
        is_direct: false,
    }];
    let mut shared: Vec<(String, u8, DeviceOption)> = Vec::new();
    for d in mpv_devs {
        let Some((backend, node)) = d.name.split_once('/') else {
            continue;
        };
        if !matches!(backend, "pipewire" | "pulse")
            || node.is_empty()
            || node == BRIDGE_NODE_NAME
            || node == "retrograde-direct-bridge"
        {
            continue;
        }
        let rank = if d.name == selected {
            0
        } else if backend == "pipewire" {
            1
        } else {
            2
        };
        let opt = DeviceOption {
            id: d.name.clone(),
            label: d.description.clone(),
            is_direct: false,
        };
        match shared.iter_mut().find(|(n, _, _)| n == node) {
            Some(entry) if rank < entry.1 => *entry = (node.to_owned(), rank, opt),
            Some(_) => {}
            None => shared.push((node.to_owned(), rank, opt)),
        }
    }
    for (_, _, opt) in shared {
        let prefix = format!("{} #", opt.label);
        let same = opts
            .iter()
            .filter(|o| o.label == opt.label || o.label.starts_with(&prefix))
            .count();
        let label = if same > 0 {
            format!("{} #{}", opt.label, same + 1)
        } else {
            opt.label
        };
        opts.push(DeviceOption { label, ..opt });
    }
    for d in direct_devs {
        if !opts.iter().any(|o| o.id == d.name) {
            opts.push(DeviceOption::direct(d.clone()));
        }
    }
    opts
}

pub(super) fn peq_filter_specs(profile: &PeqProfile) -> (f64, Vec<PeqFilterSpec>) {
    let preamp = profile.effective_preamp_db();
    let specs = profile
        .bands
        .iter()
        .map(|b| PeqFilterSpec {
            enabled: b.enabled,
            kind: match b.filter_type {
                PeqFilterType::Pk => PeqFilterKind::Pk,
                PeqFilterType::Lsq => PeqFilterKind::Lsq,
                PeqFilterType::Hsq => PeqFilterKind::Hsq,
                PeqFilterType::Lp => PeqFilterKind::Lp,
                PeqFilterType::Hp => PeqFilterKind::Hp,
            },
            freq: b.freq,
            gain: b.gain,
            q: b.q,
        })
        .collect();
    (preamp, specs)
}

impl Coordinator {
    pub(super) async fn initialize_audio_output(&mut self) {
        let saved = self.settings.audio_device.clone();
        let replacement = tokio::task::spawn_blocking(move || saved_device_replacement(&saved))
            .await
            .ok()
            .flatten();
        if let Some(next) = replacement {
            info!(
                next,
                "Saved output is not offered any more; using system default"
            );
            self.settings.audio_device = next;
            self.save_settings_async();
            let _ = self
                .ui_tx
                .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
        }
        self.recover_pinned_default_sink().await;
        let target = self.settings.audio_device.clone();
        if AlsaDirect::is_direct(&target) && !self.enter_direct_mode(&target, false, false).await {
            self.output_override = Some("auto".to_owned());
        }
        self.start_mpv_engine();
    }

    pub(super) fn ensure_mpv_running(&mut self) -> bool {
        if self.mpv.is_running() {
            return true;
        }
        info!("libmpv is not running; starting it again");
        self.start_mpv_engine()
    }

    pub(super) fn mpv_device(&self) -> String {
        self.output_override
            .clone()
            .unwrap_or_else(|| self.settings.audio_device.clone())
    }

    fn start_mpv_engine(&mut self) -> bool {
        let target = self.mpv_device();
        let rg = if self.is_direct_output() {
            "no".to_owned()
        } else {
            self.settings.replay_gain.clone()
        };
        if let Err(err) = self.mpv.start(Some(&target), Some(&rg)) {
            warn!(error = %err, "Failed to start libmpv");
            self.notice(NoticeKind::Error, format!("AUDIO_ENGINE_FAILED // {err}"));
            return false;
        }
        self.apply_mpv_filters_and_gain();
        if self.direct_card.is_some() {
            self.mpv.set_volume(1.0);
            self.mpv
                .set_mute(self.direct_control.is_none() && self.current_muted);
        } else {
            self.mpv.set_volume(self.current_vol);
            self.mpv.set_mute(self.current_muted);
        }
        self.emit_volume();
        self.emit_direct_status();
        true
    }

    pub(super) fn is_direct_output(&self) -> bool {
        self.direct_card.is_some()
            || (self.output_override.is_none()
                && AlsaDirect::is_direct(&self.settings.audio_device))
    }

    pub(super) fn current_sample_rate_hz(&self) -> Option<i32> {
        self.last_audio_path
            .input
            .as_ref()
            .map(|a| a.rate)
            .filter(|&r| r > 0)
            .or_else(|| {
                self.queue
                    .current()
                    .map(|t| t.sample_rate)
                    .filter(|&r| r > 0)
            })
    }

    pub(super) fn apply_mpv_filters_and_gain(&mut self) {
        let direct = self.is_direct_output();
        let (preamp, specs) = peq_filter_specs(&self.settings.peq_profile);
        let sr = self.current_sample_rate_hz();
        self.mpv
            .set_peq_filters(self.settings.eq_enabled, direct, preamp, &specs, sr);
        self.peq_af_dirty_since = None;
        self.mpv.set_replay_gain(if direct {
            "no"
        } else {
            &self.settings.replay_gain
        });
        let spare_device = if direct {
            "auto".to_owned()
        } else {
            self.mpv_device()
        };
        self.crossfade.sync_config(
            &spare_device,
            &self.settings.replay_gain,
            self.settings.eq_enabled,
            preamp,
            &specs,
            sr,
        );
    }

    pub(super) async fn wait_for_card_free(device: &str) -> Result<(), Vec<String>> {
        let probe = |dev: String| async move {
            tokio::task::spawn_blocking(move || AlsaDirect::pcm_is_open(&dev))
                .await
                .ok()
                .flatten()
        };
        let holders = |dev: String| async move {
            tokio::task::spawn_blocking(move || AlsaDirect::pcm_holders(&dev))
                .await
                .unwrap_or_default()
        };
        let mut closed_for = 0;
        for _ in 0..CARD_FREE_POLLS {
            match probe(device.to_owned()).await {
                Some(true) => closed_for = 0,
                _ => {
                    closed_for += 1;
                    if closed_for >= CARD_FREE_STABLE {
                        return Ok(());
                    }
                }
            }
            tokio::time::sleep(CARD_FREE_POLL).await;
        }
        let still = holders(device.to_owned()).await;
        if still.is_empty() { Ok(()) } else { Err(still) }
    }

    /// Acquires `device` exclusively (preserving any previously active direct card if the new
    /// reservation is refused) and moves mpv onto it when `switch_live_mpv` is set.
    ///
    /// Order matters for what other programs hear: the bridge sink is created and pinned as the
    /// system default BEFORE the card is taken from PipeWire, so notifications never fall back to
    /// the DAC (or another sink) while the switch is in progress.
    async fn enter_direct_mode(
        &mut self,
        device: &str,
        switch_live_mpv: bool,
        persist_setting: bool,
    ) -> bool {
        let Some(card) = AlsaDirect::card_of(device) else {
            warn!(
                device,
                "Could not resolve ALSA card index for direct device"
            );
            self.notice(NoticeKind::Warn, "DIRECT_OUTPUT // DEVICE NOT FOUND");
            self.emit_direct_status();
            return false;
        };
        if self.direct_card == Some(card) {
            if switch_live_mpv {
                self.mpv.set_audio_device(device);
            }
            if persist_setting && self.settings.audio_device != device {
                self.settings.audio_device = device.to_owned();
                self.save_settings_async();
                let _ = self
                    .ui_tx
                    .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
            }
            self.emit_direct_status();
            return true;
        }

        let desc = tokio::task::spawn_blocking({
            let dev = device.to_owned();
            move || {
                AlsaDirect::list_devices()
                    .into_iter()
                    .find(|d| d.name == dev)
                    .map(|d| d.description)
            }
        })
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| format!("ALSA Card {card}"));

        // The level PipeWire's sink currently puts on this DAC is the "system stage" of the
        // volume. Read it while PipeWire still owns the card (the mixer does not need the PCM),
        // so direct mode starts exactly as loud as shared mode was.
        let (control, has_db, sink_vol, sink_muted) = tokio::task::spawn_blocking(move || {
            let control = AlsaMixer::find_control(card);
            let (hw, hw_muted) = match control.as_deref() {
                Some(ctrl) => (
                    AlsaMixer::read_volume(card, ctrl),
                    AlsaMixer::read_muted(card, ctrl),
                ),
                None => (None, None),
            };
            let has_db = matches!(hw, Some(HwVolume::Db { .. }));
            let pw = sink_volume_for_card(card, SINK_QUERY_TIMEOUT);
            let vol = initial_sink_stage(pw.map(|p| p.volume), hw.map(|h| h.as_level()));
            let muted = pw.is_some_and(|p| p.muted) || hw_muted.unwrap_or(false);
            (control, has_db, vol, muted)
        })
        .await
        .unwrap_or((None, false, UNKNOWN_SINK_STAGE, false));

        self.crossfade
            .cancel(&self.mpv, self.shared_vol, self.shared_muted);
        self.crossfade.shutdown_async().await;
        let was_playing = switch_live_mpv && self.is_playing;
        if switch_live_mpv {
            if was_playing {
                self.mpv.set_paused(true);
            }
            // Detach mpv from the shared sink (or previous direct card) before disabling
            // ReplayGain/EQ and raising mpv's internal volume to 100%.
            self.mpv.set_audio_device("null");
        }

        let switching_dac = self.direct_card.is_some();
        let want_bridge = self.settings.direct_volume_bridge == DirectVolumeBridge::VirtualSink;
        // Switching DAC to DAC keeps the old bridge (same node name) until the old card is gone.
        let mut new_bridge = if want_bridge && !switching_dac {
            self.connect_pw_bridge(&desc, sink_vol, sink_muted).await
        } else {
            None
        };

        let new_reservation = match DeviceReservation::acquire(card, &desc).await {
            Ok(res) => Some(res),
            Err(ReservationError::NoBus(err)) => {
                warn!(card, error = %err, "No session bus for ReserveDevice1; trying the card anyway");
                None
            }
            Err(err) => {
                warn!(card, error = %err, "Could not reserve the card");
                if let Some((bridge, _rx)) = new_bridge.take() {
                    self.pw_early_events.clear();
                    self.shutdown_pw_bridge(bridge).await;
                }
                if switch_live_mpv {
                    let back = self.mpv_device();
                    self.mpv.set_audio_device(&back);
                    if was_playing {
                        self.mpv.set_paused(false);
                    }
                }
                let who = match &err {
                    ReservationError::Refused { holder: Some(h) } => h.to_uppercase(),
                    _ => "ANOTHER PROGRAM".to_owned(),
                };
                self.notice(
                    NoticeKind::Warn,
                    format!("DIRECT_OUTPUT // CARD IN USE BY {who}"),
                );
                self.emit_direct_status();
                return false;
            }
        };

        if switching_dac {
            self.teardown_direct_resources().await;
        }
        self.reservation = new_reservation;

        if let Err(holders) = Self::wait_for_card_free(device).await {
            warn!(
                card,
                ?holders,
                "Card still open by another program after the reservation"
            );
        }

        self.direct_card = Some(card);
        self.direct_control = control.clone();
        self.direct_control_has_db = has_db;
        self.direct_sink_vol = sink_vol;
        self.direct_sink_muted = sink_muted;
        self.direct_hw_baseline = None;
        self.output_override = None;
        self.last_hw_params = None;
        self.output_retries = 0;

        if persist_setting {
            self.settings.audio_device = device.to_owned();
            self.save_settings_async();
            let _ = self
                .ui_tx
                .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
        }

        // The app volume keeps its meaning (same cubic curve as mpv in shared mode); ReplayGain
        // moves from mpv onto the DAC's own control, so the samples stay untouched.
        self.current_vol = self.shared_vol;
        self.current_muted = self.shared_muted;
        self.direct_rg_db = self.direct_rg_for_current().await;
        self.push_direct_gain();
        self.push_direct_mute();
        self.hw_writer.flush().await;

        self.apply_mpv_filters_and_gain();
        self.mpv.set_volume(1.0);
        self.mpv.set_mute(control.is_none() && self.current_muted);
        if switch_live_mpv {
            self.mpv.set_audio_device(device);
            if was_playing {
                self.mpv.set_paused(false);
            }
        }

        if switching_dac && want_bridge {
            new_bridge = self.connect_pw_bridge(&desc, sink_vol, sink_muted).await;
        }
        self.install_pw_bridge(new_bridge);
        self.replay_early_bridge_events().await;

        self.sync_mpv_next();
        self.emit_volume();
        self.emit_direct_status();
        self.sync_mpris().await;
        true
    }

    async fn connect_pw_bridge(
        &mut self,
        desc: &str,
        sink_vol: f64,
        sink_muted: bool,
    ) -> Option<(PipeWireBridge, tokio::sync::mpsc::UnboundedReceiver<BridgeEvent>)> {
        let label = format!("{desc} (Direct)");
        let res = tokio::task::spawn_blocking(move || {
            PipeWireBridge::connect(label, sink_vol, sink_muted, true)
        })
        .await
        .unwrap_or_else(|e| Err(format!("PipeWire connect task failed: {e}")));
        match res {
            Ok((bridge, mut rx)) => {
                // Handle what the bridge already reported (notably `DefaultSinkPinned`) now, so
                // the recovery file exists before the card is taken.
                let mut early = Vec::new();
                while let Ok(evt) = rx.try_recv() {
                    early.push(evt);
                }
                for evt in early {
                    match evt {
                        BridgeEvent::Ready { node_id, .. } => self.pw_bridge_node_id = Some(node_id),
                        BridgeEvent::DefaultSinkPinned { previous } => {
                            self.record_pinned_default(previous).await;
                        }
                        // Applied once the bridge is installed and the direct state is set.
                        other => self.pw_early_events.push(other),
                    }
                }
                Some((bridge, rx))
            }
            Err(err) => {
                warn!(error = %err, "PipeWire bridge unavailable; staying hardware-only");
                None
            }
        }
    }

    async fn record_pinned_default(&mut self, previous: Option<String>) {
        self.default_sink_pinned = true;
        let _ = tokio::task::spawn_blocking(move || {
            let path = pinned_default_file();
            if let Err(err) = std::fs::write(&path, previous.unwrap_or_default()) {
                warn!(error = %err, "Could not save the default-sink recovery file");
            }
        })
        .await;
    }

    fn install_pw_bridge(
        &mut self,
        bridge: Option<(PipeWireBridge, tokio::sync::mpsc::UnboundedReceiver<BridgeEvent>)>,
    ) {
        match bridge {
            Some((bridge, rx)) => {
                self.pw_bridge = Some(bridge);
                self.pw_rx = Some(rx);
            }
            None => {
                self.pw_bridge = None;
                self.pw_rx = None;
                self.pw_bridge_node_id = None;
                self.pw_early_events.clear();
            }
        }
    }

    /// Replays bridge events that arrived while `connect_pw_bridge` was still settling.
    async fn replay_early_bridge_events(&mut self) {
        for evt in std::mem::take(&mut self.pw_early_events) {
            Box::pin(self.handle_pw_bridge_event(evt)).await;
        }
    }

    /// Starts the bridge for an already active direct card (setting switched to VirtualSink).
    pub(super) async fn start_pw_bridge(&mut self, desc: &str) {
        let bridge = self
            .connect_pw_bridge(desc, self.direct_sink_vol, self.direct_sink_muted)
            .await;
        self.install_pw_bridge(bridge);
        self.replay_early_bridge_events().await;
    }

    /// Shuts a bridge down (it restores the user's default sink first) and drops the recovery file
    /// only when the bridge thread exited cleanly (so a timed-out restore can still recover next start).
    async fn shutdown_pw_bridge(&mut self, mut bridge: PipeWireBridge) {
        let joined = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::task::spawn_blocking(move || bridge.shutdown()),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(false);
        if self.default_sink_pinned {
            self.default_sink_pinned = false;
            if joined {
                let _ = tokio::time::timeout(
                    Duration::from_millis(500),
                    tokio::task::spawn_blocking(|| std::fs::remove_file(pinned_default_file())),
                )
                .await;
            } else {
                warn!("Keeping default-sink recovery file because PipeWire bridge shutdown did not finish cleanly");
            }
        }
    }

    pub(super) async fn stop_pw_bridge(&mut self) {
        self.pw_rx = None;
        self.pw_bridge_node_id = None;
        if let Some(bridge) = self.pw_bridge.take() {
            self.shutdown_pw_bridge(bridge).await;
        }
    }

    /// Restores a default sink left pinned to the bridge by a session that crashed.
    pub(super) async fn recover_pinned_default_sink(&mut self) {
        let _ = tokio::task::spawn_blocking(|| {
            let path = pinned_default_file();
            let previous = read_pinned_default(&path)?;
            match restore_default_sink(previous) {
                Ok(restored) => {
                    info!(restored, "Recovered the default sink pinned by an earlier session");
                    let _ = std::fs::remove_file(&path);
                }
                Err(err) => warn!(error = %err, "Could not recover the pinned default sink"),
            }
            Some(())
        })
        .await;
    }

    /// Hands the DAC back to PipeWire: the hardware control goes back to the system stage alone
    /// (what PipeWire's sink expects) and the reservation is released. The bridge stays up.
    async fn release_direct_card(&mut self) {
        if let (Some(card), Some(ctrl)) = (self.direct_card, self.direct_control.clone()) {
            let gain = HwGain::new(self.direct_sink_vol, cubic_db(self.direct_sink_vol));
            self.hw_writer.push_gain(card, ctrl.clone(), gain);
            self.hw_writer
                .push_mute(card, ctrl, self.direct_sink_muted, gain);
            self.hw_writer.flush_timeout(Duration::from_secs(1)).await;
        }
        if let Some(res) = self.reservation.take() {
            let _ = tokio::time::timeout(Duration::from_secs(1), res.release()).await;
        }
        self.direct_card = None;
        self.direct_control = None;
        self.direct_rg_db = 0.0;
        self.direct_hw_baseline = None;
        self.last_hw_params = None;
        self.volume_lock_told = false;
    }

    pub(super) async fn teardown_direct_resources(&mut self) {
        self.release_direct_card().await;
        self.stop_pw_bridge().await;
    }

    pub(super) async fn switch_output_device(&mut self, device: String) {
        if AlsaDirect::is_direct(&device) {
            let usb = tokio::task::spawn_blocking({
                let dev = device.clone();
                move || AlsaDirect::card_of(&dev).is_some_and(AlsaDirect::is_usb_card)
            })
            .await
            .unwrap_or(false);
            if !usb {
                self.notice(
                    NoticeKind::Warn,
                    "DIRECT_OUTPUT // ONLY USB DACS CAN BE OPENED DIRECTLY",
                );
                self.emit_direct_status();
                return;
            }
            if !self.enter_direct_mode(&device, true, true).await {
                let _ = self
                    .ui_tx
                    .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
                self.emit_direct_status();
                return;
            }
            self.last_sample_alteration = self.mpv.get_sample_alteration().await;
            self.emit_direct_status();
            return;
        }

        let was_direct = self.direct_card.is_some() || self.reservation.is_some();
        self.settings.audio_device = device.clone();
        self.save_settings_async();
        let _ = self
            .ui_tx
            .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
        self.output_override = None;
        self.output_retries = 0;
        self.current_vol = self.shared_vol;
        self.current_muted = self.shared_muted;
        self.last_sample_alteration = None;

        if was_direct {
            let was_playing = self.is_playing;
            if was_playing {
                self.mpv.set_paused(true);
            }
            // Drop the `hw:` handle and release reservation so PipeWire can reclaim the card.
            // The bridge keeps the system default while PipeWire brings the DAC's sink back, so
            // nothing plays on the DAC before its own volume is in place.
            self.mpv.set_audio_device("null");
            let card = self.direct_card;
            let ctrl = self.direct_control.clone();
            let sink_in_direct = self.direct_sink_vol;
            let sink_muted_in_direct = self.direct_sink_muted;
            self.release_direct_card().await;
            self.apply_mpv_filters_and_gain();
            self.emit_direct_status();
            tokio::time::sleep(LEAVE_DIRECT_SETTLE).await;

            // PipeWire's own volume for the DAC's sink once it is back; the hardware reading is
            // only a fallback because PipeWire may not have re-applied it yet.
            let restored = match card {
                Some(card) => tokio::task::spawn_blocking(move || {
                    // The sink may first report the level just left on the hardware before
                    // WirePlumber restores its saved route volume: wait for two readings to agree.
                    let started = Instant::now();
                    let mut last: Option<f64> = None;
                    loop {
                        if let Some(v) = sink_volume_for_card(card, SINK_QUERY_TIMEOUT) {
                            if last.is_some_and(|l| (l - v.volume).abs() < 0.002) {
                                return Some(v.volume);
                            }
                            last = Some(v.volume);
                        }
                        if started.elapsed() >= SINK_RETURN_WAIT {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    if last.is_some() {
                        return last;
                    }
                    ctrl.as_deref()
                        .and_then(|c| AlsaMixer::read_volume(card, c))
                        .map(|hw| hw.as_level())
                })
                .await
                .ok()
                .flatten(),
                None => None,
            };
            let app = app_volume_after_direct(self.shared_vol, sink_in_direct, restored);
            if (app - self.shared_vol).abs() > f64::EPSILON {
                info!(
                    from = self.shared_vol,
                    to = app,
                    "Lowering the app volume: the system volume was lower in direct mode"
                );
                self.shared_vol = app;
                self.current_vol = app;
                self.settings.volume = app;
                self.settings_dirty_since = Some(Instant::now());
            }
            if sink_muted_in_direct {
                // PipeWire restores its own (unmuted) state; keep the music muted.
                self.shared_muted = true;
                self.current_muted = true;
            }
            self.stop_pw_bridge().await;

            self.mpv.set_volume(self.shared_vol);
            self.mpv.set_mute(self.shared_muted);
            self.mpv.set_audio_device(&device);
            self.mpv.reload_audio();
            if was_playing {
                self.mpv.set_paused(false);
            }
        } else {
            self.mpv.set_audio_device(&device);
            self.mpv.set_volume(self.shared_vol);
            self.mpv.set_mute(self.shared_muted);
            self.apply_mpv_filters_and_gain();
        }
        self.sync_mpv_next();
        self.emit_volume();
        self.sync_mpris().await;
        self.emit_direct_status();
    }

    pub(super) async fn refresh_devices(&mut self) {
        let mpv_devs: Vec<AudioDevice> = self.mpv.get_audio_devices().await;
        let direct_devs = tokio::task::spawn_blocking(AlsaDirect::list_devices)
            .await
            .unwrap_or_default();
        let opts = build_device_options(&mpv_devs, &direct_devs, &self.settings.audio_device);
        let _ = self.ui_tx.send(ControllerEvent::DevicesUpdated(opts));
    }

    pub(super) async fn apply_volume(&mut self, vol: f64, echo_pw: bool) {
        let v = vol.clamp(0.0, 1.0);
        if self.direct_card.is_some() && self.direct_control.is_none() {
            // Mixerless direct output: the samples stay at 100 %, the shown volume is left as is.
            self.tell_volume_is_locked();
            if !echo_pw && let Some(pw) = &self.pw_bridge {
                pw.set_volume(self.current_vol);
            }
            self.emit_volume();
            return;
        }
        self.current_vol = v;
        if self.direct_card.is_some() && self.direct_control.is_some() {
            // The app volume is its own stage on top of the system (bridge) volume, exactly as in
            // shared mode, so it is not mirrored to the bridge sink.
            let _ = echo_pw;
            self.shared_vol = v;
            self.push_direct_gain();
            self.settings.volume = v;
            self.settings_dirty_since = Some(Instant::now());
        } else {
            self.shared_vol = v;
            self.settings.volume = v;
            self.settings_dirty_since = Some(Instant::now());
            if !self.crossfade.is_active() {
                self.mpv.set_volume(v);
            }
        }
        self.emit_volume();
        self.sync_mpris().await;
    }

    pub(super) fn apply_mute(&mut self, muted: bool, echo_pw: bool) {
        self.current_muted = muted;
        if self.direct_card.is_some() {
            if self.direct_control.is_some() {
                self.shared_muted = muted;
                self.push_direct_mute();
            } else {
                // Mixerless direct DAC mutes safely inside mpv without touching shared_muted.
                self.mpv.set_mute(muted);
                if echo_pw && let Some(pw) = &self.pw_bridge {
                    pw.set_mute(muted);
                }
            }
        } else {
            self.shared_muted = muted;
            self.mpv.set_mute(muted);
            self.crossfade.set_mute(muted);
        }
        self.emit_volume();
    }

    fn direct_hw_gain(&self) -> HwGain {
        direct_gain(self.direct_sink_vol, self.current_vol, self.direct_rg_db)
    }

    fn push_direct_gain(&self) {
        if let (Some(card), Some(ctrl)) = (self.direct_card, self.direct_control.as_deref()) {
            // While muted the level is not written at all: controls without a mute switch mute
            // by level, so a gain write would let sound through. Unmuting writes it first.
            if !self.direct_muted() {
                self.hw_writer.push_gain(card, ctrl, self.direct_hw_gain());
            }
        }
    }

    fn direct_muted(&self) -> bool {
        self.current_muted || self.direct_sink_muted
    }

    fn push_direct_mute(&self) {
        if let (Some(card), Some(ctrl)) = (self.direct_card, self.direct_control.as_deref()) {
            let gain = self.direct_hw_gain();
            let muted = self.direct_muted();
            if !muted {
                // The level may be stale from while muted; set it before the switch opens.
                self.hw_writer.push_gain(card, ctrl, gain);
            }
            self.hw_writer.push_mute(card, ctrl, muted, gain);
        }
    }

    /// ReplayGain (dB) the DAC's hardware control applies for the current track in direct mode,
    /// following mpv's rules. Reads tags off the async runtime and caches them by path.
    async fn direct_rg_for_current(&mut self) -> f64 {
        let mode = MpvEngine::normalize_replay_gain(&self.settings.replay_gain);
        if mode == "no" || self.direct_control.is_none() || !self.direct_control_has_db {
            return 0.0;
        }
        let mut paths: Vec<String> = Vec::with_capacity(2);
        if let Some(cur) = self.queue.current() {
            paths.push(cur.file_path.clone());
        }
        if let Some(next) = self
            .queue
            .auto_next_index()
            .and_then(|i| self.queue.tracks().get(i))
        {
            paths.push(next.file_path.clone());
        }
        let Some(current) = paths.first().cloned() else {
            return 0.0;
        };
        let missing: Vec<String> = paths
            .into_iter()
            .filter(|p| !self.rg_tag_cache.contains_key(p))
            .collect();
        if !missing.is_empty() {
            let read = tokio::task::spawn_blocking(move || {
                missing
                    .into_iter()
                    .map(|p| {
                        let tags = read_replaygain_tags(Path::new(&p));
                        (p, tags)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            if self.rg_tag_cache.len() + read.len() > RG_TAG_CACHE_CAP {
                self.rg_tag_cache.clear();
            }
            self.rg_tag_cache.extend(read);
        }
        self.rg_tag_cache
            .get(&current)
            .copied()
            .unwrap_or(ReplayGainTags::default())
            .gain_db(mode)
    }

    /// Re-applies the hardware ReplayGain after a track change or a mode change in direct mode.
    pub(super) async fn refresh_direct_rg(&mut self) {
        if self.direct_card.is_none() || self.direct_control.is_none() {
            return;
        }
        let rg = self.direct_rg_for_current().await;
        if (rg - self.direct_rg_db).abs() > 0.005 {
            self.direct_rg_db = rg;
            self.push_direct_gain();
        }
        self.emit_direct_status();
    }

    /// Drops cached tags for files whose ReplayGain was just (re)written.
    pub(super) fn forget_rg_tags(&mut self, paths: &[PathBuf]) {
        for p in paths {
            self.rg_tag_cache.remove(&p.to_string_lossy().into_owned());
        }
    }

    fn tell_volume_is_locked(&mut self) {
        if self.volume_lock_told {
            return;
        }
        self.volume_lock_told = true;
        self.notice(
            NoticeKind::Info,
            "DIRECT_OUTPUT // THIS CARD HAS NO VOLUME CONTROL: VOLUME STAYS AT 100%, USE THE DAC'S OWN VOLUME",
        );
    }

    pub(super) async fn set_eq_enabled(&mut self, enabled: bool) {
        if self.direct_card.is_some() {
            let _ = self
                .ui_tx
                .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
            return;
        }
        self.settings.eq_enabled = enabled;
        self.finish_dsp_update().await;
    }

    pub(super) async fn apply_peq_profile(
        &mut self,
        profile: PeqProfile,
        enable_if_off: bool,
        emit_settings: bool,
    ) {
        if self.direct_card.is_some() {
            let _ = self
                .ui_tx
                .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
            return;
        }
        let clean = profile.sanitized();
        self.settings.eq_preset = clean.name.clone();
        self.settings.peq_profile = clean;
        if enable_if_off && !self.settings.eq_enabled {
            self.settings.eq_enabled = true;
            self.finish_dsp_update().await;
            return;
        }
        if self.settings.eq_enabled && !self.is_direct_output() {
            let (preamp, specs) = peq_filter_specs(&self.settings.peq_profile);
            let sr = self.current_sample_rate_hz();
            let used_af_cmd = self.mpv.update_peq_live(preamp, &specs, sr);
            self.crossfade.update_peq_live(preamp, &specs, sr);
            self.peq_af_dirty_since = used_af_cmd.then(Instant::now);
        }
        self.settings_dirty_since = Some(Instant::now());
        if emit_settings {
            let _ = self
                .ui_tx
                .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
        }
    }

    pub(super) async fn save_peq_profile(&mut self, profile: PeqProfile) {
        let clean = profile.sanitized();
        if let Some(existing) = self
            .settings
            .peq_profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&clean.name))
        {
            *existing = clean.clone();
        } else {
            self.settings.peq_profiles.push(clean.clone());
        }
        self.settings.eq_preset = clean.name.clone();
        self.settings.peq_profile = clean.clone();
        if self.settings.eq_enabled && !self.is_direct_output() {
            let (preamp, specs) = peq_filter_specs(&self.settings.peq_profile);
            let sr = self.current_sample_rate_hz();
            let used_af_cmd = self.mpv.update_peq_live(preamp, &specs, sr);
            self.crossfade.update_peq_live(preamp, &specs, sr);
            self.peq_af_dirty_since = used_af_cmd.then(Instant::now);
        }
        self.save_settings_async();
        let _ = self
            .ui_tx
            .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
        self.notice(
            NoticeKind::Success,
            format!("PEQ_SAVED // {}", clean.name.to_uppercase()),
        );
    }

    pub(super) fn delete_peq_profile(&mut self, name: String) {
        let before = self.settings.peq_profiles.len();
        self.settings
            .peq_profiles
            .retain(|p| !p.name.eq_ignore_ascii_case(&name));
        if self.settings.peq_profiles.len() < before {
            if self.settings.peq_profile.name.eq_ignore_ascii_case(&name) {
                self.settings.peq_profile.name = "CUSTOM".to_owned();
                self.settings.eq_preset = "CUSTOM".to_owned();
            }
            self.save_settings_async();
            let _ = self
                .ui_tx
                .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
            self.notice(
                NoticeKind::Info,
                format!("PEQ_DELETED // {}", name.to_uppercase()),
            );
        }
    }

    pub(super) async fn import_peq_file(&mut self, path: PathBuf) {
        let res = tokio::task::spawn_blocking(move || PeqProfile::import_file_detailed(&path))
            .await
            .unwrap_or_else(|e| Err(format!("PEQ import task failed: {e}")));
        match res {
            Ok((profile, skipped)) => {
                let name = profile.name.clone();
                let band_count = profile.bands.len();
                if let Some(existing) = self
                    .settings
                    .peq_profiles
                    .iter_mut()
                    .find(|p| p.name.eq_ignore_ascii_case(&name))
                {
                    *existing = profile.clone();
                } else {
                    self.settings.peq_profiles.push(profile.clone());
                }
                self.settings.eq_preset = name.clone();
                self.settings.peq_profile = profile;
                if self.direct_card.is_none() {
                    self.settings.eq_enabled = true;
                    self.apply_mpv_filters_and_gain();
                }
                self.save_settings_async();
                let _ = self
                    .ui_tx
                    .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
                let skipped_note = if skipped > 0 {
                    format!(", {skipped} UNSUPPORTED SKIPPED")
                } else {
                    String::new()
                };
                self.notice(
                    if skipped > 0 {
                        NoticeKind::Warn
                    } else {
                        NoticeKind::Success
                    },
                    format!(
                        "PEQ_IMPORTED // {} ({band_count} BAND{}{skipped_note})",
                        name.to_uppercase(),
                        if band_count == 1 { "" } else { "S" }
                    ),
                );
            }
            Err(err) => {
                self.notice(NoticeKind::Error, format!("PEQ_IMPORT_FAILED // {err}"));
            }
        }
    }

    pub(super) async fn export_peq_file(&mut self, profile: PeqProfile, dest: PathBuf) {
        let name = profile.name.clone();
        let res = tokio::task::spawn_blocking(move || profile.export_apo_file(&dest))
            .await
            .unwrap_or_else(|e| Err(format!("PEQ export task failed: {e}")));
        match res {
            Ok(()) => {
                self.notice(
                    NoticeKind::Success,
                    format!("PEQ_EXPORTED // {}", name.to_uppercase()),
                );
            }
            Err(err) => {
                self.notice(NoticeKind::Error, format!("PEQ_EXPORT_FAILED // {err}"));
            }
        }
    }

    pub(super) async fn set_replay_gain(&mut self, mode: String) {
        if self.direct_card.is_some() && self.direct_control.is_none() {
            // Mixerless DAC: there is no hardware control to apply ReplayGain on.
            let _ = self
                .ui_tx
                .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
            return;
        }
        self.settings.replay_gain = MpvEngine::normalize_replay_gain(&mode).to_owned();
        // In direct mode mpv keeps `replaygain=no`; the gain goes onto the DAC's control.
        self.finish_dsp_update().await;
        self.refresh_direct_rg().await;
    }

    async fn finish_dsp_update(&mut self) {
        self.apply_mpv_filters_and_gain();
        if self.direct_card.is_some() {
            self.last_sample_alteration = self.mpv.get_sample_alteration().await;
        }
        self.emit_direct_status();
        self.settings_dirty_since = Some(Instant::now());
        let _ = self
            .ui_tx
            .send(ControllerEvent::SettingsSaved(Box::new(self.settings.clone())));
    }

    pub(super) async fn handle_pw_bridge_event(&mut self, evt: BridgeEvent) {
        match evt {
            BridgeEvent::Ready { node_id, .. } => {
                self.pw_bridge_node_id = Some(node_id);
                self.emit_direct_status();
            }
            // The bridge sink is the system volume stage (desktop slider, media keys).
            BridgeEvent::VolumeChanged(v) => {
                if self.direct_card.is_some() && self.direct_control.is_some() {
                    self.direct_sink_vol = v.clamp(0.0, 1.0);
                    self.push_direct_gain();
                } else {
                    self.apply_volume(v, false).await;
                }
            }
            BridgeEvent::MuteChanged(muted) => {
                if self.direct_card.is_some() && self.direct_control.is_some() {
                    self.direct_sink_muted = muted;
                    self.push_direct_mute();
                } else {
                    self.apply_mute(muted, false);
                }
            }
            BridgeEvent::DefaultSinkPinned { previous } => {
                self.record_pinned_default(previous).await;
            }
            BridgeEvent::Disconnected(_) => {
                self.pw_rx = None;
                self.pw_bridge_node_id = None;
                if let Some(mut bridge) = self.pw_bridge.take() {
                    // Shutdown joins the (already exiting) bridge thread: keep it off the runtime.
                    let _ = tokio::task::spawn_blocking(move || bridge.shutdown()).await;
                }
                if self.default_sink_pinned {
                    // The bridge vanished without restoring (PipeWire restarted): try once now.
                    self.default_sink_pinned = false;
                    self.recover_pinned_default_sink().await;
                }
                self.emit_direct_status();
            }
        }
    }

    pub(super) async fn poll_external_mixer_and_save(&mut self) {
        if let Some(card) = self.direct_card {
            let poll_mixer = !self.hw_writer.recently_wrote(Duration::from_millis(500))
                && self.direct_control.is_some();
            let ctrl = self.direct_control.clone();
            let dev = self.settings.audio_device.clone();

            let gen_before = self.hw_writer.write_generation();
            let (hw_vol, hw_mute, hw_params) = tokio::task::spawn_blocking(move || {
                let hw_params = AlsaDirect::read_hw_params(&dev);
                if poll_mixer && let Some(ctrl_name) = ctrl.as_deref() {
                    (
                        AlsaMixer::read_volume(card, ctrl_name),
                        AlsaMixer::read_muted(card, ctrl_name),
                        hw_params,
                    )
                } else {
                    (None, None, hw_params)
                }
            })
            .await
            .unwrap_or((None, None, None));
            let gen_after = self.hw_writer.write_generation();

            let params_changed = self.last_hw_params != hw_params;
            self.last_hw_params = hw_params;

            // Compare against the previous reading, not against what Rustygrade meant to write:
            // a change between two polls with no write of ours in between came from someone else
            // (alsamixer, the DAC's own buttons). It is applied to the system stage and mirrored
            // to the bridge sink; the app volume is left alone.
            if poll_mixer && gen_before == gen_after && (hw_vol.is_some() || hw_mute.is_some()) {
                if let Some((base_gen, base_vol, base_mute)) = self.direct_hw_baseline
                    && base_gen == gen_after
                {
                    if let (Some(base), Some(now)) = (base_vol, hw_vol)
                        && !self.direct_muted()
                        && let Some(sink) =
                            sink_stage_after_external_change(
                                self.direct_sink_vol,
                                self.direct_hw_gain().db,
                                base,
                                now,
                            )
                        && (sink - self.direct_sink_vol).abs() >= SINK_STAGE_EPSILON
                    {
                        self.direct_sink_vol = sink;
                        if let Some(pw) = &self.pw_bridge {
                            pw.set_volume(sink);
                        }
                    }
                    if let (Some(base), Some(muted)) = (base_mute, hw_mute)
                        && base != muted
                    {
                        self.direct_sink_muted = muted;
                        if !muted && self.current_muted {
                            self.current_muted = false;
                            self.shared_muted = false;
                            self.emit_volume();
                            self.sync_mpris().await;
                        }
                        if let Some(pw) = &self.pw_bridge {
                            pw.set_mute(muted);
                        }
                    }
                }
                self.direct_hw_baseline = Some((gen_after, hw_vol, hw_mute));
            }
            if params_changed {
                self.emit_direct_status();
            }
        }

        if let Some(since) = self.peq_af_dirty_since
            && since.elapsed() >= Duration::from_millis(600)
        {
            // Persist live `af-command` parameter edits into mpv's `af` property once dragging settles
            // so future tracks and format changes retain the edited curve.
            self.apply_mpv_filters_and_gain();
        }

        if let Some(since) = self.settings_dirty_since
            && since.elapsed() >= Duration::from_millis(800)
        {
            self.settings_dirty_since = None;
            self.save_settings_async();
        }

        // Playback position is saved every 15 s while playing, and on pause/seek/track change
        // through the explicit `save_session_state_async` calls; a 2 s interval wrote the whole
        // queue and state file dozens of times a minute for no extra crash safety.
        if self.is_playing
            && self.session_last_saved.elapsed() >= Duration::from_secs(15)
        {
            self.save_session_state_async();
        }
    }

    pub(super) fn emit_direct_status(&self) {
        let active = self.direct_card.is_some();
        let status = if active {
            let bits = self.queue.current().map(|t| t.bits_per_sample).unwrap_or(0);
            evaluate_bit_perfect(
                self.last_audio_path.input.as_ref(),
                self.last_audio_path.output.is_some(),
                self.last_hw_params.as_ref(),
                bits,
                self.last_sample_alteration.as_deref(),
            )
        } else if AlsaDirect::is_direct(&self.settings.audio_device) {
            BitPerfectStatus::new(
                BitPerfectKind::Inactive,
                "NOT ACTIVE. PLAYING THROUGH PIPEWIRE.".to_owned(),
            )
        } else {
            BitPerfectStatus::new(BitPerfectKind::Unknown, String::new())
        };
        let direct_volume_hint = match (&self.direct_control, active) {
            (_, false) => String::new(),
            (Some(control), true) => {
                let system = if self.pw_bridge.is_some() {
                    "THE SYSTEM VOLUME AND MEDIA KEYS REACH IT THROUGH THE (DIRECT) BRIDGE SINK, WHICH IS ALSO THE SYSTEM DEFAULT: OTHER SOUNDS ARE SILENCED."
                } else {
                    "THE SYSTEM VOLUME DOES NOT REACH THIS CARD."
                };
                let rg_mode = MpvEngine::normalize_replay_gain(&self.settings.replay_gain);
                let rg = if rg_mode == "no" {
                    String::new()
                } else if !self.direct_control_has_db {
                    " THIS CONTROL HAS NO DB SCALE, SO REPLAYGAIN CANNOT BE APPLIED ON IT.".to_owned()
                } else {
                    format!(
                        " REPLAYGAIN ({}) {:+.1} DB IS APPLIED ON THAT CONTROL TOO.",
                        rg_mode.to_uppercase(),
                        self.direct_rg_db
                    )
                };
                format!(
                    "VOLUME SETS THE CARD'S OWN {} CONTROL, THE FILE'S SAMPLES ARE NOT TOUCHED.{rg} {system}",
                    control.to_uppercase()
                )
            }
            (None, true) => "THIS CARD HAS NO VOLUME CONTROL OF ITS OWN: THE VOLUME STAYS AT 100%. USE THE DAC'S OWN VOLUME.".to_owned(),
        };
        let _ = self.ui_tx.send(ControllerEvent::DirectStatus {
            audio_device: self.settings.audio_device.clone(),
            bit_perfect_status: status.text,
            bit_perfect_kind: status.kind,
            direct_active: active,
            direct_volume_hint,
            audio_path: self.last_audio_path.clone(),
            pw_bridge_node_id: self.pw_bridge_node_id,
            direct_mixer_control: self.direct_control.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, desc: &str) -> AudioDevice {
        AudioDevice {
            name: name.to_owned(),
            description: desc.to_owned(),
        }
    }

    #[test]
    fn device_list_deduplicates_sinks_filters_bridge_and_keeps_saved_selection() {
        let mpv = vec![
            dev("auto", "Autoselect device"),
            dev("pipewire", "Default (pipewire)"),
            dev(
                "pipewire/alsa_output.pci-0000_00_1f.3.analog-stereo",
                "Built-in Audio Analog Stereo",
            ),
            dev(
                "pipewire/rustygrade-direct-bridge",
                "TP35 Pro, USB Audio (Direct)",
            ),
            dev(
                "pulse/alsa_output.pci-0000_00_1f.3.analog-stereo",
                "Built-in Audio Analog Stereo",
            ),
            dev(
                "pulse/rustygrade-direct-bridge",
                "TP35 Pro, USB Audio (Direct)",
            ),
        ];
        let direct = vec![DirectDevice {
            name: "alsa/hw:CARD=Pro,DEV=0".to_owned(),
            description: "TP35 Pro, USB Audio".to_owned(),
            card: 0,
        }];
        let opts = build_device_options(&mpv, &direct, "alsa/hw:CARD=Pro,DEV=0");
        let labels: Vec<(&str, bool)> = opts
            .iter()
            .map(|o| (o.label.as_str(), o.is_direct))
            .collect();
        assert_eq!(
            labels,
            vec![
                ("System Default", false),
                ("Built-in Audio Analog Stereo", false),
                ("TP35 Pro, USB Audio", true)
            ]
        );
        assert_eq!(
            opts[1].id,
            "pipewire/alsa_output.pci-0000_00_1f.3.analog-stereo"
        );

        let opts = build_device_options(
            &mpv,
            &[],
            "pulse/alsa_output.pci-0000_00_1f.3.analog-stereo",
        );
        assert_eq!(opts.len(), 2);
        assert_eq!(
            opts[1].id,
            "pulse/alsa_output.pci-0000_00_1f.3.analog-stereo"
        );

        let twins = vec![
            dev("pipewire/a", "DAC"),
            dev("pipewire/b", "DAC"),
            dev("pulse/b", "DAC"),
        ];
        let labels: Vec<String> = build_device_options(&twins, &[], "auto")
            .into_iter()
            .map(|o| o.label)
            .collect();
        assert_eq!(labels, vec!["System Default", "DAC", "DAC #2"]);
    }

    #[test]
    fn saved_bridge_output_falls_back_to_auto() {
        assert_eq!(
            saved_device_replacement("pipewire/rustygrade-direct-bridge").as_deref(),
            Some("auto")
        );
        assert_eq!(
            saved_device_replacement("pulse/rustygrade-direct-bridge").as_deref(),
            Some("auto")
        );
        assert_eq!(
            saved_device_replacement("pipewire/retrograde-direct-bridge").as_deref(),
            Some("auto")
        );
        assert_eq!(saved_device_replacement("auto"), None);
        assert_eq!(
            saved_device_replacement("alsa/hw:CARD=NoSuchCard,DEV=0"),
            None
        );
    }

    #[test]
    fn direct_gain_keeps_shared_loudness_and_adds_replaygain() {
        // Shared: sink 40 % on the DAC (-23.9 dB) + mpv 47 % (-19.7 dB) + RG -8 dB.
        let g = direct_gain(0.40, 0.47, -8.0);
        assert!((g.db - (cubic_db(0.40) + cubic_db(0.47) - 8.0)).abs() < 1e-9);
        assert!((g.db + 51.55).abs() < 0.05);
        assert!((g.level - 0.188).abs() < 1e-9);
        assert_eq!(direct_gain(0.40, 0.0, 0.0).db, f64::NEG_INFINITY);
    }

    #[test]
    fn external_mixer_change_moves_the_system_stage_by_the_same_step() {
        let db = |cur| HwVolume::Db {
            cur,
            min: -60.0,
            max: 0.0,
        };
        // Target was clamped at the floor (-73 dB wanted, -60 written); one step up is +0.5 dB.
        // Unclamped: the same dB step moves the system stage.
        let sink = sink_stage_after_external_change(0.40, -30.0, db(-30.0), db(-29.5)).unwrap();
        assert!((cubic_db(sink) - (cubic_db(0.40) + 0.5)).abs() < 1e-9);
        // Clamped at the floor (-73 dB asked, -60 written): the knob now sets -59.5 dB total.
        let sink = sink_stage_after_external_change(0.40, -73.0, db(-60.0), db(-59.5)).unwrap();
        assert!((cubic_db(sink) - (cubic_db(0.40) + 13.5)).abs() < 1e-9);
        // Clamped at the top (+3 dB asked, 0 written): turning down to -0.5 dB sticks.
        let sink = sink_stage_after_external_change(1.0, 3.0, db(0.0), db(-0.5)).unwrap();
        assert!((cubic_db(sink) + 3.5).abs() < 1e-9);
        // No change, mute position, or silent stage: nothing to infer.
        assert_eq!(sink_stage_after_external_change(0.40, -30.0, db(-30.0), db(-30.0)), None);
        assert_eq!(
            sink_stage_after_external_change(0.40, -30.0, db(-30.0), db(f64::NEG_INFINITY)),
            None
        );
        assert_eq!(sink_stage_after_external_change(0.0, -30.0, db(-30.0), db(-20.0)), None);
        let raw =
            sink_stage_after_external_change(0.5, -12.0, HwVolume::Raw(0.4), HwVolume::Raw(0.2));
        assert!((raw.unwrap() - 0.25).abs() < 1e-9);
    }

    #[test]
    fn initial_system_stage_prefers_the_quieter_source_and_never_defaults_to_full() {
        assert_eq!(initial_sink_stage(Some(0.40), Some(1.0)), 0.40);
        assert_eq!(initial_sink_stage(Some(0.60), Some(0.40)), 0.40);
        assert_eq!(initial_sink_stage(None, Some(0.3)), 0.3);
        assert_eq!(initial_sink_stage(Some(0.3), None), 0.3);
        assert_eq!(initial_sink_stage(None, None), UNKNOWN_SINK_STAGE);
    }

    #[test]
    fn leaving_direct_only_ever_lowers_the_app_volume() {
        // System volume lowered from 40 % to 20 % in direct; PipeWire restores 40 %.
        let v = app_volume_after_direct(0.5, 0.20, Some(0.40));
        assert!((v - 0.25).abs() < 1e-9);
        // Raised in direct, or unknown restore: leave the app volume alone.
        assert_eq!(app_volume_after_direct(0.5, 0.60, Some(0.40)), 0.5);
        assert_eq!(app_volume_after_direct(0.5, 0.40, Some(0.40)), 0.5);
        assert_eq!(app_volume_after_direct(0.5, 0.20, None), 0.5);
    }

    #[test]
    fn pinned_default_file_round_trips_an_absent_key() {
        let dir = std::env::temp_dir().join(format!("rg_pinned_default_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("direct-default-sink.json");
        assert_eq!(read_pinned_default(&path), None);
        std::fs::write(&path, "").unwrap();
        assert_eq!(read_pinned_default(&path), Some(None));
        std::fs::write(&path, "{\"name\":\"bluez_output.x\"}\n").unwrap();
        assert_eq!(
            read_pinned_default(&path),
            Some(Some("{\"name\":\"bluez_output.x\"}".to_owned()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
