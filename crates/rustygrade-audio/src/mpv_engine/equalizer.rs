use super::MpvEngine;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeqFilterKind {
    Pk,
    Lsq,
    Hsq,
    Lp,
    Hp,
}

impl PeqFilterKind {
    pub fn lavfi_name(self) -> &'static str {
        match self {
            Self::Pk => "equalizer",
            Self::Lsq => "lowshelf",
            Self::Hsq => "highshelf",
            Self::Lp => "lowpass",
            Self::Hp => "highpass",
        }
    }

    pub fn uses_gain(self) -> bool {
        !matches!(self, Self::Lp | Self::Hp)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PeqFilterSpec {
    pub enabled: bool,
    pub kind: PeqFilterKind,
    pub freq: f64,
    pub gain: f64,
    pub q: f64,
}

pub struct EqualizerConfig;

impl EqualizerConfig {
    pub const MIN_FREQ: f64 = 20.0;
    pub const MAX_FREQ: f64 = 20_000.0;
    pub const MAX_GAIN: f64 = 24.0;
    pub const MIN_Q: f64 = 0.1;
    pub const MAX_Q: f64 = 20.0;
    pub const MIN_PREAMP: f64 = -24.0;
    pub const MAX_PREAMP: f64 = 12.0;

    /// Filters to the active, acoustically meaningful bands below the track's Nyquist ceiling.
    /// Zero-gain peaking/shelf bands are omitted (avoiding wasted filters and Nyquist rejections
    /// on low-sample-rate files with the FLAT default).
    fn effective_bands(
        bands: &[PeqFilterSpec],
        sample_rate_hz: Option<i32>,
    ) -> Vec<PeqFilterSpec> {
        let nyquist_cap = sample_rate_hz
            .filter(|&sr| sr > 0)
            .map(|sr| (f64::from(sr) * 0.49).min(Self::MAX_FREQ))
            .unwrap_or(Self::MAX_FREQ);
        bands
            .iter()
            .copied()
            .filter(|b| {
                if !b.enabled {
                    return false;
                }
                let f = clamp_freq(b.freq);
                if f > nyquist_cap {
                    return false;
                }
                if b.kind.uses_gain() && clamp_gain(b.gain).abs() < 0.05 {
                    return false;
                }
                true
            })
            .collect()
    }

    /// Builds a libmpv `af` lavfi filter chain for a parametric EQ profile.
    /// Returns an empty string when EQ is disabled, bit-perfect mode is active, or the chain is a no-op.
    pub fn build_peq_filters(
        enabled: bool,
        bit_perfect: bool,
        preamp_db: f64,
        bands: &[PeqFilterSpec],
        sample_rate_hz: Option<i32>,
    ) -> String {
        if !enabled || bit_perfect {
            return String::new();
        }
        let preamp = clamp_preamp(preamp_db);
        let active = Self::effective_bands(bands, sample_rate_hz);
        if active.is_empty() && preamp.abs() < 0.05 {
            return String::new();
        }

        let mut parts = Vec::with_capacity(active.len() + 1);
        parts.push(format!("@peqpre:lavfi=[volume={}dB]", fmt_num_1(preamp)));
        for (i, b) in active.iter().enumerate() {
            let f = clamp_freq(b.freq);
            let q = clamp_q(b.q);
            let name = b.kind.lavfi_name();
            if b.kind.uses_gain() {
                let g = clamp_gain(b.gain);
                parts.push(format!(
                    "@peq{i}:lavfi=[{name}=f={}:t=q:w={}:g={}]",
                    fmt_freq(f),
                    fmt_num_2(q),
                    fmt_num_1(g),
                ));
            } else {
                parts.push(format!(
                    "@peq{i}:lavfi=[{name}=f={}:t=q:w={}:p=2]",
                    fmt_freq(f),
                    fmt_num_2(q),
                ));
            }
        }
        parts.join(",")
    }
}

fn clamp_preamp(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(EqualizerConfig::MIN_PREAMP, EqualizerConfig::MAX_PREAMP)
    } else {
        0.0
    }
}

fn clamp_freq(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(EqualizerConfig::MIN_FREQ, EqualizerConfig::MAX_FREQ)
    } else {
        1000.0
    }
}

fn clamp_gain(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(-EqualizerConfig::MAX_GAIN, EqualizerConfig::MAX_GAIN)
    } else {
        0.0
    }
}

fn clamp_q(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(EqualizerConfig::MIN_Q, EqualizerConfig::MAX_Q)
    } else {
        1.41
    }
}

fn fmt_num_1(v: f64) -> String {
    let rounded = (v * 10.0).round() / 10.0;
    if rounded == 0.0 {
        return "0".to_owned();
    }
    let s = format!("{rounded:.1}");
    s.strip_suffix(".0").unwrap_or(&s).to_owned()
}

fn fmt_num_2(v: f64) -> String {
    let rounded = (v * 100.0).round() / 100.0;
    if rounded == 0.0 {
        return "0".to_owned();
    }
    let s = format!("{rounded:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn fmt_freq(v: f64) -> String {
    let rounded = (v * 10.0).round() / 10.0;
    if (rounded - rounded.round()).abs() < 0.05 {
        format!("{}", rounded.round() as i64)
    } else {
        format!("{rounded:.1}")
    }
}

impl MpvEngine {
    fn filter_command(&self, label: &str, target: &str, command: &str, argument: &str) {
        if let Some(lib) = &self.lib {
            lib.command(0, &["af-command", label, command, argument, target]);
        }
    }

    /// Sets parametric EQ filters via the `af` property and records the active topology/state
    /// for diffed live `af-command` updates.
    pub fn set_peq_filters(
        &mut self,
        enabled: bool,
        bit_perfect: bool,
        preamp_db: f64,
        bands: &[PeqFilterSpec],
        sample_rate_hz: Option<i32>,
    ) {
        let next_filters =
            EqualizerConfig::build_peq_filters(enabled, bit_perfect, preamp_db, bands, sample_rate_hz);
        self.set_audio_filters(&next_filters);
        if next_filters.is_empty() {
            self.peq_layout.clear();
            self.peq_live_state = None;
        } else {
            let active = EqualizerConfig::effective_bands(bands, sample_rate_hz);
            self.peq_layout = active.iter().map(|b| b.kind).collect();
            self.peq_live_state = Some((clamp_preamp(preamp_db), active));
        }
    }

    /// Updates parametric EQ live via `af-command` when the active filter graph topology is
    /// unchanged (same active band count and filter types), sending only the parameters that
    /// actually changed. Otherwise rebuilds `af` immediately.
    ///
    /// Returns `true` when `af-command` was used (so mpv's `af` property lags behind the live
    /// filters and should be synced once edits settle or before the next track/format change).
    pub fn update_peq_live(
        &mut self,
        preamp_db: f64,
        bands: &[PeqFilterSpec],
        sample_rate_hz: Option<i32>,
    ) -> bool {
        let next_filters =
            EqualizerConfig::build_peq_filters(true, false, preamp_db, bands, sample_rate_hz);
        let active = EqualizerConfig::effective_bands(bands, sample_rate_hz);
        let next_layout: Vec<PeqFilterKind> = active.iter().map(|b| b.kind).collect();
        let preamp = clamp_preamp(preamp_db);

        if self.audio_filters.is_empty()
            || next_filters.is_empty()
            || self.peq_layout != next_layout
        {
            self.set_peq_filters(true, false, preamp, bands, sample_rate_hz);
            return false;
        }

        let prev = self.peq_live_state.as_ref();
        let preamp_changed = prev.is_none_or(|(p, _)| (p - preamp).abs() >= 0.05);
        if preamp_changed {
            self.filter_command(
                "peqpre",
                "volume",
                "volume",
                &format!("{}dB", fmt_num_1(preamp)),
            );
        }

        for (i, b) in active.iter().enumerate() {
            let prev_b = prev.and_then(|(_, bs)| bs.get(i));
            let f = clamp_freq(b.freq);
            let q = clamp_q(b.q);
            let g = clamp_gain(b.gain);
            let label = format!("peq{i}");
            if prev_b.is_none_or(|pb| (clamp_freq(pb.freq) - f).abs() >= 0.05) {
                self.filter_command(&label, "all", "f", &fmt_freq(f));
            }
            if prev_b.is_none_or(|pb| (clamp_q(pb.q) - q).abs() >= 0.005) {
                self.filter_command(&label, "all", "w", &fmt_num_2(q));
            }
            if b.kind.uses_gain()
                && prev_b.is_none_or(|pb| (clamp_gain(pb.gain) - g).abs() >= 0.05)
            {
                self.filter_command(&label, "all", "g", &fmt_num_1(g));
            }
        }
        // Keep `self.audio_filters` equal to mpv's actual `af` property so a subsequent
        // `set_peq_filters` persists the edited values for future tracks / format changes.
        self.peq_live_state = Some((preamp, active));
        next_filters != self.audio_filters
    }
}
