use std::f64::consts::PI;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const PEQ_MAX_BANDS: usize = 32;
pub const PEQ_MIN_FREQ: f64 = 20.0;
pub const PEQ_MAX_FREQ: f64 = 20_000.0;
pub const PEQ_MIN_GAIN: f64 = -24.0;
pub const PEQ_MAX_GAIN: f64 = 24.0;
pub const PEQ_MIN_Q: f64 = 0.1;
pub const PEQ_MAX_Q: f64 = 20.0;
pub const PEQ_MIN_PREAMP: f64 = -24.0;
pub const PEQ_MAX_PREAMP: f64 = 12.0;
pub const PEQ_MAX_IMPORT_BYTES: usize = 256 * 1024;
pub const PEQ_RESPONSE_SAMPLE_RATE: f64 = 48_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum PeqFilterType {
    #[default]
    Pk,
    Lsq,
    Hsq,
    Lp,
    Hp,
}

impl PeqFilterType {
    pub const ALL: [Self; 5] = [Self::Pk, Self::Lsq, Self::Hsq, Self::Lp, Self::Hp];

    pub fn code(self) -> &'static str {
        match self {
            Self::Pk => "PK",
            Self::Lsq => "LSQ",
            Self::Hsq => "HSQ",
            Self::Lp => "LP",
            Self::Hp => "HP",
        }
    }

    /// Filter type token used in Equalizer APO / Squig.link `.txt` exports.
    /// Uses `LSC`/`HSC` (with Q) for widest Equalizer APO, Peace, AutoEQ, and Squig.link compatibility.
    pub fn apo_code(self) -> &'static str {
        match self {
            Self::Pk => "PK",
            Self::Lsq => "LSC",
            Self::Hsq => "HSC",
            Self::Lp => "LPQ",
            Self::Hp => "HPQ",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pk => "Peaking",
            Self::Lsq => "Low Shelf",
            Self::Hsq => "High Shelf",
            Self::Lp => "Low Pass",
            Self::Hp => "High Pass",
        }
    }

    pub fn uses_gain(self) -> bool {
        !matches!(self, Self::Lp | Self::Hp)
    }

    pub fn next(self) -> Self {
        match self {
            Self::Pk => Self::Lsq,
            Self::Lsq => Self::Hsq,
            Self::Hsq => Self::Lp,
            Self::Lp => Self::Hp,
            Self::Hp => Self::Pk,
        }
    }

    pub fn parse_apo(token: &str) -> Option<Self> {
        match token.trim().to_ascii_uppercase().as_str() {
            "PK" | "PEQ" | "PKQ" | "PEAKING" => Some(Self::Pk),
            "LS" | "LSC" | "LSQ" | "LOWSHELF" => Some(Self::Lsq),
            "HS" | "HSC" | "HSQ" | "HIGHSHELF" => Some(Self::Hsq),
            "LP" | "LPQ" | "LOWPASS" => Some(Self::Lp),
            "HP" | "HPQ" | "HIGHPASS" => Some(Self::Hp),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PeqBand {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub filter_type: PeqFilterType,
    #[serde(default = "default_freq")]
    pub freq: f64,
    #[serde(default)]
    pub gain: f64,
    #[serde(default = "default_q")]
    pub q: f64,
}

fn default_true() -> bool {
    true
}

fn default_freq() -> f64 {
    1000.0
}

fn default_q() -> f64 {
    1.41
}

impl Default for PeqBand {
    fn default() -> Self {
        Self {
            enabled: true,
            filter_type: PeqFilterType::Pk,
            freq: 1000.0,
            gain: 0.0,
            q: 1.41,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct BiquadCoeffs {
    b0: f64,
    b1: f64,
    b2: f64,
    a0: f64,
    a1: f64,
    a2: f64,
}

impl PeqBand {
    pub fn new(filter_type: PeqFilterType, freq: f64, gain: f64, q: f64) -> Self {
        Self {
            enabled: true,
            filter_type,
            freq,
            gain,
            q,
        }
        .sanitized()
    }

    pub fn sanitized(&self) -> Self {
        let freq = if self.freq.is_finite() {
            self.freq.clamp(PEQ_MIN_FREQ, PEQ_MAX_FREQ)
        } else {
            1000.0
        };
        let gain = if self.filter_type.uses_gain() && self.gain.is_finite() {
            self.gain.clamp(PEQ_MIN_GAIN, PEQ_MAX_GAIN)
        } else {
            0.0
        };
        let q = if self.q.is_finite() {
            self.q.clamp(PEQ_MIN_Q, PEQ_MAX_Q)
        } else {
            default_q()
        };
        Self {
            enabled: self.enabled,
            filter_type: self.filter_type,
            freq,
            gain,
            q,
        }
    }

    /// Standard RBJ Audio EQ Cookbook digital biquad coefficients (matches Squig.link and FFmpeg).
    fn biquad_coeffs(&self, sample_rate: f64) -> Option<BiquadCoeffs> {
        if !self.enabled || !sample_rate.is_finite() || sample_rate <= 0.0 {
            return None;
        }
        let b = self.sanitized();
        let nyquist = sample_rate * 0.5;
        let f0 = b.freq.min(nyquist * 0.98).max(1.0);
        let w0 = 2.0 * PI * f0 / sample_rate;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let q = b.q.max(PEQ_MIN_Q);
        let alpha = sin_w0 / (2.0 * q);

        match b.filter_type {
            PeqFilterType::Pk => {
                if b.gain.abs() < 1e-6 {
                    return None;
                }
                let a = 10f64.powf(b.gain / 40.0);
                Some(BiquadCoeffs {
                    b0: 1.0 + alpha * a,
                    b1: -2.0 * cos_w0,
                    b2: 1.0 - alpha * a,
                    a0: 1.0 + alpha / a,
                    a1: -2.0 * cos_w0,
                    a2: 1.0 - alpha / a,
                })
            }
            PeqFilterType::Lsq => {
                if b.gain.abs() < 1e-6 {
                    return None;
                }
                let a = 10f64.powf(b.gain / 40.0);
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                Some(BiquadCoeffs {
                    b0: a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    b1: 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                    b2: a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    a0: (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    a1: -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                    a2: (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                })
            }
            PeqFilterType::Hsq => {
                if b.gain.abs() < 1e-6 {
                    return None;
                }
                let a = 10f64.powf(b.gain / 40.0);
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                Some(BiquadCoeffs {
                    b0: a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                    b1: -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                    b2: a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                    a0: (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                    a1: 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                    a2: (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
                })
            }
            PeqFilterType::Lp => Some(BiquadCoeffs {
                b0: (1.0 - cos_w0) * 0.5,
                b1: 1.0 - cos_w0,
                b2: (1.0 - cos_w0) * 0.5,
                a0: 1.0 + alpha,
                a1: -2.0 * cos_w0,
                a2: 1.0 - alpha,
            }),
            PeqFilterType::Hp => Some(BiquadCoeffs {
                b0: (1.0 + cos_w0) * 0.5,
                b1: -(1.0 + cos_w0),
                b2: (1.0 + cos_w0) * 0.5,
                a0: 1.0 + alpha,
                a1: -2.0 * cos_w0,
                a2: 1.0 - alpha,
            }),
        }
    }

    /// Frequency response magnitude of this single band in dB at `freq_hz`.
    pub fn magnitude_db(&self, freq_hz: f64, sample_rate: f64) -> f64 {
        let Some(c) = self.biquad_coeffs(sample_rate) else {
            return 0.0;
        };
        if !freq_hz.is_finite() || freq_hz <= 0.0 {
            return 0.0;
        }
        let w = 2.0 * PI * freq_hz / sample_rate;
        let phi = (w * 0.5).sin().powi(2);
        let b0 = c.b0 / c.a0;
        let b1 = c.b1 / c.a0;
        let b2 = c.b2 / c.a0;
        let a1 = c.a1 / c.a0;
        let a2 = c.a2 / c.a0;

        let num = (b0 + b1 + b2).powi(2) - 4.0 * (b0 * b1 + 4.0 * b0 * b2 + b1 * b2) * phi
            + 16.0 * b0 * b2 * phi * phi;
        let den = (1.0 + a1 + a2).powi(2) - 4.0 * (a1 + 4.0 * a2 + a1 * a2) * phi
            + 16.0 * a2 * phi * phi;
        if num <= 0.0 || den <= 0.0 {
            return -60.0;
        }
        (10.0 * (num / den).log10()).clamp(-60.0, 60.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PeqProfile {
    #[serde(default = "default_profile_name")]
    pub name: String,
    #[serde(default)]
    pub preamp: f64,
    #[serde(default = "default_true")]
    pub auto_preamp: bool,
    #[serde(default)]
    pub bands: Vec<PeqBand>,
}

fn default_profile_name() -> String {
    "FLAT".to_owned()
}

impl Default for PeqProfile {
    fn default() -> Self {
        Self::flat()
    }
}

impl PeqProfile {
    pub fn flat() -> Self {
        Self {
            name: "FLAT".to_owned(),
            preamp: 0.0,
            auto_preamp: true,
            bands: Self::default_flat_bands(),
        }
    }

    /// Five evenly spaced starter filters (like Squig.link's starter EQ rack) ready to tweak.
    pub fn default_flat_bands() -> Vec<PeqBand> {
        vec![
            PeqBand::new(PeqFilterType::Lsq, 105.0, 0.0, 0.71),
            PeqBand::new(PeqFilterType::Pk, 250.0, 0.0, 1.41),
            PeqBand::new(PeqFilterType::Pk, 1000.0, 0.0, 1.41),
            PeqBand::new(PeqFilterType::Pk, 4000.0, 0.0, 1.41),
            PeqBand::new(PeqFilterType::Hsq, 10000.0, 0.0, 0.71),
        ]
    }

    /// Built-in Parametric EQ presets.
    pub fn builtin_presets() -> Vec<Self> {
        vec![
            Self::flat(),
            Self {
                name: "HARMAN".to_owned(),
                preamp: -5.5,
                auto_preamp: true,
                bands: vec![
                    PeqBand::new(PeqFilterType::Lsq, 105.0, 5.5, 0.71),
                    PeqBand::new(PeqFilterType::Pk, 200.0, -1.5, 0.9),
                    PeqBand::new(PeqFilterType::Pk, 3000.0, 2.5, 1.2),
                    PeqBand::new(PeqFilterType::Hsq, 10000.0, -1.0, 0.71),
                ],
            },
            Self {
                name: "BASS".to_owned(),
                preamp: -5.0,
                auto_preamp: true,
                bands: vec![
                    PeqBand::new(PeqFilterType::Lsq, 90.0, 5.0, 0.71),
                    PeqBand::new(PeqFilterType::Pk, 180.0, 1.5, 1.0),
                    PeqBand::new(PeqFilterType::Pk, 1000.0, 0.0, 1.41),
                    PeqBand::new(PeqFilterType::Hsq, 10000.0, 0.0, 0.71),
                ],
            },
            Self {
                name: "VOCAL".to_owned(),
                preamp: -3.5,
                auto_preamp: true,
                bands: vec![
                    PeqBand::new(PeqFilterType::Lsq, 120.0, -2.0, 0.71),
                    PeqBand::new(PeqFilterType::Pk, 1200.0, 3.0, 1.1),
                    PeqBand::new(PeqFilterType::Pk, 3200.0, 2.5, 1.5),
                    PeqBand::new(PeqFilterType::Hsq, 9000.0, -1.0, 0.71),
                ],
            },
            Self {
                name: "V-SHAPE".to_owned(),
                preamp: -4.5,
                auto_preamp: true,
                bands: vec![
                    PeqBand::new(PeqFilterType::Lsq, 100.0, 4.5, 0.71),
                    PeqBand::new(PeqFilterType::Pk, 800.0, -2.5, 0.8),
                    PeqBand::new(PeqFilterType::Hsq, 6500.0, 4.0, 0.71),
                ],
            },
            Self {
                name: "WARM".to_owned(),
                preamp: -3.0,
                auto_preamp: true,
                bands: vec![
                    PeqBand::new(PeqFilterType::Lsq, 140.0, 3.0, 0.65),
                    PeqBand::new(PeqFilterType::Pk, 400.0, 1.0, 1.0),
                    PeqBand::new(PeqFilterType::Hsq, 5500.0, -2.5, 0.71),
                ],
            },
        ]
    }

    pub fn find_builtin(name: &str) -> Option<Self> {
        Self::builtin_presets()
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn is_builtin_name(name: &str) -> bool {
        Self::builtin_presets()
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Converts legacy 10-band graphic EQ gains into an equivalent 10-band peaking PEQ profile.
    pub fn from_legacy_graphic(preset: &str, gains: &[f64]) -> Self {
        const BAND_HZ: [f64; 10] = [
            32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
        ];
        if gains.iter().all(|g| !g.is_finite() || g.abs() < 1e-4) {
            return Self::find_builtin(preset).unwrap_or_else(Self::flat);
        }
        let bands = BAND_HZ
            .iter()
            .enumerate()
            .map(|(i, &hz)| {
                let g = gains.get(i).copied().unwrap_or(0.0);
                PeqBand::new(PeqFilterType::Pk, hz, g, 1.41)
            })
            .collect();
        let mut p = Self {
            name: if preset.trim().is_empty() {
                "CUSTOM".to_owned()
            } else {
                preset.trim().to_owned()
            },
            preamp: 0.0,
            auto_preamp: true,
            bands,
        };
        p.preamp = p.auto_preamp_db();
        p
    }

    pub fn sanitized(&self) -> Self {
        let name = self.name.trim();
        let name = if name.is_empty() {
            "CUSTOM".to_owned()
        } else {
            name.chars().take(64).collect()
        };
        let bands: Vec<PeqBand> = self
            .bands
            .iter()
            .take(PEQ_MAX_BANDS)
            .map(PeqBand::sanitized)
            .collect();
        let preamp = if self.preamp.is_finite() {
            self.preamp.clamp(PEQ_MIN_PREAMP, PEQ_MAX_PREAMP)
        } else {
            0.0
        };
        Self {
            name,
            preamp,
            auto_preamp: self.auto_preamp,
            bands,
        }
    }

    /// Combined filter magnitude response (excluding preamp) in dB at `freq_hz`.
    pub fn response_db(&self, freq_hz: f64) -> f64 {
        self.bands
            .iter()
            .filter(|b| b.enabled)
            .map(|b| b.magnitude_db(freq_hz, PEQ_RESPONSE_SAMPLE_RATE))
            .sum()
    }

    /// Headroom preamp (<= 0 dB) computed from the highest peak across 20 Hz..20 kHz so the
    /// combined PEQ curve never exceeds 0 dBFS.
    pub fn auto_preamp_db(&self) -> f64 {
        const SAMPLES: usize = 400;
        let lo = PEQ_MIN_FREQ.ln();
        let hi = PEQ_MAX_FREQ.ln();
        let mut peak = 0.0_f64;
        for i in 0..=SAMPLES {
            let t = i as f64 / SAMPLES as f64;
            let f = (lo + (hi - lo) * t).exp();
            peak = peak.max(self.response_db(f));
        }
        for b in &self.bands {
            if b.enabled {
                let f = b.sanitized().freq;
                for mult in [0.85, 1.0, 1.18] {
                    let probe = (f * mult).clamp(PEQ_MIN_FREQ, PEQ_MAX_FREQ);
                    peak = peak.max(self.response_db(probe));
                }
            }
        }
        if peak <= 0.05 {
            return 0.0;
        }
        let db = -(peak * 10.0).ceil() / 10.0;
        db.clamp(PEQ_MIN_PREAMP, 0.0)
    }

    pub fn effective_preamp_db(&self) -> f64 {
        if self.auto_preamp {
            self.auto_preamp_db()
        } else if self.preamp.is_finite() {
            self.preamp.clamp(PEQ_MIN_PREAMP, PEQ_MAX_PREAMP)
        } else {
            0.0
        }
    }

    /// Serializes the profile in Equalizer APO / Squig.link `.txt` format.
    pub fn to_apo_text(&self) -> String {
        let p = self.sanitized();
        let preamp = p.effective_preamp_db();
        let mut out = String::new();
        out.push_str(&format!("Preamp: {} dB\n", fmt_db_1(preamp)));
        for (i, b) in p.bands.iter().enumerate() {
            let idx = i + 1;
            let state = if b.enabled { "ON" } else { "OFF" };
            let code = b.filter_type.apo_code();
            let freq = fmt_freq(b.freq);
            let q = fmt_q(b.q);
            if b.filter_type.uses_gain() {
                out.push_str(&format!(
                    "Filter {idx}: {state} {code} Fc {freq} Hz Gain {} dB Q {q}\n",
                    fmt_db_1(b.gain)
                ));
            } else {
                out.push_str(&format!(
                    "Filter {idx}: {state} {code} Fc {freq} Hz Q {q}\n"
                ));
            }
        }
        out
    }

    /// Parses Equalizer APO / Squig.link / AutoEQ `.txt` text into a [`PeqProfile`].
    pub fn parse_apo_text(text: &str, fallback_name: &str) -> Result<Self, String> {
        Self::parse_apo_text_detailed(text, fallback_name).map(|(p, _)| p)
    }

    /// Parses Equalizer APO / Squig.link / AutoEQ `.txt` text, returning `(profile, skipped_unsupported_filters)`.
    pub fn parse_apo_text_detailed(
        text: &str,
        fallback_name: &str,
    ) -> Result<(Self, usize), String> {
        let mut preamp: Option<f64> = None;
        let mut bands = Vec::new();
        let mut saw_filter_line = false;
        let mut skipped_unsupported = 0usize;

        for raw_line in text.lines() {
            let line = raw_line.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
                continue;
            }
            if let Some(rest) = strip_ascii_prefix_ci(line, "preamp:") {
                let num_tok = rest.split_whitespace().next().unwrap_or("");
                let num_tok = num_tok.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                if let Ok(v) = parse_f64_token(num_tok) {
                    preamp = Some(v.clamp(PEQ_MIN_PREAMP, PEQ_MAX_PREAMP));
                }
                continue;
            }
            if strip_ascii_prefix_ci(line, "filter").is_some() {
                saw_filter_line = true;
                match parse_apo_filter_line(line) {
                    ApoLineResult::Band(band) => {
                        if bands.len() < PEQ_MAX_BANDS {
                            bands.push(band);
                        } else {
                            skipped_unsupported += 1;
                        }
                    }
                    ApoLineResult::Unsupported => {
                        skipped_unsupported += 1;
                    }
                    ApoLineResult::Ignored => {}
                }
                continue;
            }
            if strip_ascii_prefix_ci(line, "graphiceq:").is_some() {
                return Err(
                    "GraphicEQ convolution format is not supported; export Parametric EQ (Equalizer APO) from Squig.link".to_owned(),
                );
            }
        }

        if bands.is_empty() && preamp.is_none() {
            if saw_filter_line {
                return Err("No active parametric filters found in file".to_owned());
            }
            return Err(
                "Unrecognized EQ file format (expected Equalizer APO / Squig.link text or JSON)"
                    .to_owned(),
            );
        }

        let name = clean_profile_name(fallback_name);
        let auto_preamp = preamp.is_none();
        let mut profile = Self {
            name,
            preamp: preamp.unwrap_or(0.0),
            auto_preamp,
            bands,
        }
        .sanitized();
        if profile.auto_preamp {
            profile.preamp = profile.auto_preamp_db();
        }
        Ok((profile, skipped_unsupported))
    }

    /// Parses either Equalizer APO / Squig.link `.txt` or Rustygrade PEQ `.json`.
    pub fn parse_import_bytes(bytes: &[u8], fallback_name: &str) -> Result<Self, String> {
        Self::parse_import_bytes_detailed(bytes, fallback_name).map(|(p, _)| p)
    }

    /// Parses `.txt` or `.json`, returning `(profile, skipped_unsupported_filters)`.
    pub fn parse_import_bytes_detailed(
        bytes: &[u8],
        fallback_name: &str,
    ) -> Result<(Self, usize), String> {
        if bytes.len() > PEQ_MAX_IMPORT_BYTES {
            return Err(format!(
                "EQ file exceeds maximum size ({} KB)",
                PEQ_MAX_IMPORT_BYTES / 1024
            ));
        }
        let text =
            std::str::from_utf8(bytes).map_err(|_| "EQ file must be UTF-8 text".to_owned())?;
        let trimmed = text.trim().trim_start_matches('\u{feff}');
        if trimmed.starts_with('{')
            && let Ok(mut parsed) = serde_json::from_str::<PeqProfile>(trimmed)
        {
            if parsed.name.trim().is_empty() {
                parsed.name = clean_profile_name(fallback_name);
            }
            return Ok((parsed.sanitized(), 0));
        }
        Self::parse_apo_text_detailed(trimmed, fallback_name)
    }

    pub fn import_file(path: &Path) -> Result<Self, String> {
        Self::import_file_detailed(path).map(|(p, _)| p)
    }

    /// Bounded read of a PEQ file (safe even for FIFOs/special files), returning `(profile, skipped)`.
    pub fn import_file_detailed(path: &Path) -> Result<(Self, usize), String> {
        let file = File::open(path).map_err(|e| format!("Cannot read file: {e}"))?;
        let mut bytes = Vec::new();
        file.take(PEQ_MAX_IMPORT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("Cannot read file: {e}"))?;
        if bytes.len() > PEQ_MAX_IMPORT_BYTES {
            return Err(format!(
                "EQ file exceeds maximum size ({} KB)",
                PEQ_MAX_IMPORT_BYTES / 1024
            ));
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("IMPORTED EQ");
        Self::parse_import_bytes_detailed(&bytes, stem)
    }

    pub fn export_apo_file(&self, dest: &Path) -> Result<(), String> {
        let text = self.to_apo_text();
        fs::write(dest, text.as_bytes()).map_err(|e| format!("Could not write EQ file: {e}"))
    }

    pub fn suggest_export_filename(name: &str) -> String {
        let mut clean = String::new();
        for ch in name.trim().chars() {
            if ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '-' | '_') {
                clean.push(ch);
            } else {
                clean.push('_');
            }
        }
        let clean = clean.trim().trim_matches('_');
        let base = if clean.is_empty() { "parametric-eq" } else { clean };
        format!("{base}.txt")
    }
}

fn clean_profile_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "CUSTOM".to_owned()
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn parse_f64_token(tok: &str) -> Result<f64, ()> {
    let cleaned = tok.trim().replace(',', ".");
    cleaned
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or(())
}

fn strip_ascii_prefix_ci<'a>(s: &'a str, ascii_prefix: &str) -> Option<&'a str> {
    let head = s.get(..ascii_prefix.len())?;
    head.eq_ignore_ascii_case(ascii_prefix)
        .then(|| &s[ascii_prefix.len()..])
}

enum ApoLineResult {
    Band(PeqBand),
    Unsupported,
    Ignored,
}

/// Converts bandwidth in octaves (`BW Oct N`) to equivalent Q factor.
fn bw_oct_to_q(bw_oct: f64) -> Option<f64> {
    if !bw_oct.is_finite() || bw_oct <= 0.0 {
        return None;
    }
    let two_bw = 2f64.powf(bw_oct);
    let denom = two_bw - 1.0;
    if denom <= 1e-9 {
        return None;
    }
    Some((two_bw.sqrt() / denom).clamp(PEQ_MIN_Q, PEQ_MAX_Q))
}

/// Parses one Equalizer APO line such as:
/// `Filter 1: ON PK Fc 32 Hz Gain 8.6 dB Q 0.5`
/// `Filter 2: ON LSC Fc 105 Hz Gain 3.0 dB Q 0.71`
/// `Filter 3: ON PK Fc 500 Hz Gain -2.0 dB BW Oct 0.5`
/// `Filter 4: OFF NONE`
fn parse_apo_filter_line(line: &str) -> ApoLineResult {
    let Some((_, rhs)) = line.split_once(':') else {
        return ApoLineResult::Ignored;
    };
    let tokens: Vec<&str> = rhs.split_whitespace().collect();
    if tokens.len() < 2 {
        return ApoLineResult::Ignored;
    }
    let enabled = match tokens[0].to_ascii_uppercase().as_str() {
        "ON" => true,
        "OFF" => false,
        _ => return ApoLineResult::Ignored,
    };
    let type_tok = tokens[1].to_ascii_uppercase();
    if matches!(type_tok.as_str(), "NONE" | "NO") {
        return ApoLineResult::Ignored;
    }
    let Some(filter_type) = PeqFilterType::parse_apo(&type_tok) else {
        return ApoLineResult::Unsupported;
    };

    let mut freq: Option<f64> = None;
    let mut gain: f64 = 0.0;
    let mut q: Option<f64> = None;

    let mut i = 2;
    while i < tokens.len() {
        let key = tokens[i].to_ascii_uppercase();
        if key == "FC" && i + 1 < tokens.len() {
            let v_tok = tokens[i + 1].trim_end_matches(|c: char| c.is_ascii_alphabetic());
            if let Ok(v) = parse_f64_token(v_tok) {
                freq = Some(v);
            }
            i += 2;
            continue;
        }
        if key == "GAIN" && i + 1 < tokens.len() {
            let v_tok = tokens[i + 1].trim_end_matches(|c: char| c.is_ascii_alphabetic());
            if let Ok(v) = parse_f64_token(v_tok) {
                gain = v;
            }
            i += 2;
            continue;
        }
        if key == "Q" && i + 1 < tokens.len() {
            if let Ok(v) = parse_f64_token(tokens[i + 1]) {
                q = Some(v);
            }
            i += 2;
            continue;
        }
        if key == "BW"
            && i + 2 < tokens.len()
            && tokens[i + 1].eq_ignore_ascii_case("OCT")
        {
            if let Ok(bw) = parse_f64_token(tokens[i + 2])
                && let Some(converted) = bw_oct_to_q(bw)
            {
                q = Some(converted);
            }
            i += 3;
            continue;
        }
        i += 1;
    }

    let Some(freq) = freq else {
        return ApoLineResult::Unsupported;
    };
    let default_q_for_type = match filter_type {
        PeqFilterType::Lsq | PeqFilterType::Hsq | PeqFilterType::Lp | PeqFilterType::Hp => 0.707,
        PeqFilterType::Pk => 1.41,
    };
    ApoLineResult::Band(
        PeqBand {
            enabled,
            filter_type,
            freq,
            gain,
            q: q.unwrap_or(default_q_for_type),
        }
        .sanitized(),
    )
}

fn fmt_db_1(v: f64) -> String {
    let r = (v * 10.0).round() / 10.0;
    if r.abs() < 0.05 {
        "0.0".to_owned()
    } else {
        format!("{r:.1}")
    }
}

fn fmt_freq(f: f64) -> String {
    let r = (f * 10.0).round() / 10.0;
    if (r - r.round()).abs() < 0.05 {
        format!("{}", r.round() as i64)
    } else {
        format!("{r:.1}")
    }
}

fn fmt_q(q: f64) -> String {
    let r = (q * 100.0).round() / 100.0;
    format!("{r:.2}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_squig_link_apo_text_and_roundtrips() {
        let squig = "\
# Exported from squig.link
Preamp: -5.4 dB
Filter 1: ON PK Fc 32 Hz Gain 8.6 dB Q 0.50
Filter 2: ON LSQ Fc 105 Hz Gain 3.0 dB Q 0.71
Filter 3: OFF PK Fc 500 Hz Gain -2.5 dB Q 1.80
Filter 4: ON HSQ Fc 10000 Hz Gain -2.0 dB Q 0.71
Filter 5: ON LPQ Fc 18000 Hz Q 0.71
Filter 6: ON NONE
";
        let profile = PeqProfile::parse_apo_text(squig, "Moondrop Blessing 3").unwrap();
        assert_eq!(profile.name, "Moondrop Blessing 3");
        assert!(!profile.auto_preamp);
        assert!((profile.preamp + 5.4).abs() < 1e-6);
        assert_eq!(profile.bands.len(), 5);
        assert_eq!(profile.bands[0].filter_type, PeqFilterType::Pk);
        assert!(profile.bands[0].enabled);
        assert_eq!(profile.bands[1].filter_type, PeqFilterType::Lsq);
        assert!(!profile.bands[2].enabled);
        assert_eq!(profile.bands[3].filter_type, PeqFilterType::Hsq);
        assert_eq!(profile.bands[4].filter_type, PeqFilterType::Lp);

        let exported = profile.to_apo_text();
        let reparsed = PeqProfile::parse_apo_text(&exported, "Again").unwrap();
        assert_eq!(reparsed.bands.len(), profile.bands.len());
        assert!((reparsed.preamp - profile.preamp).abs() < 0.05);
        for (a, b) in profile.bands.iter().zip(&reparsed.bands) {
            assert_eq!(a.enabled, b.enabled);
            assert_eq!(a.filter_type, b.filter_type);
            assert!((a.freq - b.freq).abs() < 0.2);
            assert!((a.gain - b.gain).abs() < 0.1);
            assert!((a.q - b.q).abs() < 0.02);
        }
    }

    #[test]
    fn biquad_response_and_auto_preamp_match_physics() {
        let mut p = PeqProfile::flat();
        assert_eq!(p.auto_preamp_db(), 0.0);
        assert!(p.response_db(1000.0).abs() < 1e-6);

        p.bands = vec![PeqBand::new(PeqFilterType::Pk, 1000.0, 6.0, 1.41)];
        // At center frequency, peaking filter gain equals its nominal gain.
        assert!((p.response_db(1000.0) - 6.0).abs() < 0.05);
        // Far away from center frequency, response approaches 0 dB.
        assert!(p.response_db(40.0).abs() < 0.2);
        // Auto preamp negates the +6 dB peak.
        assert!((p.auto_preamp_db() + 6.0).abs() <= 0.15);

        // Low shelf boosts low frequencies and leaves high frequencies flat.
        p.bands = vec![PeqBand::new(PeqFilterType::Lsq, 120.0, 4.0, 0.71)];
        assert!((p.response_db(20.0) - 4.0).abs() < 0.3);
        assert!(p.response_db(10_000.0).abs() < 0.1);

        // High shelf cuts high frequencies and leaves low frequencies flat.
        p.bands = vec![PeqBand::new(PeqFilterType::Hsq, 6000.0, -4.0, 0.71)];
        assert!(p.response_db(100.0).abs() < 0.1);
        assert!(p.response_db(16_000.0) < -3.0);
    }

    #[test]
    fn migrates_legacy_graphic_eq_gains() {
        let p = PeqProfile::from_legacy_graphic("CUSTOM", &[6.0, 0.0, -3.0]);
        assert_eq!(p.bands.len(), 10);
        assert_eq!(p.bands[0].freq, 32.0);
        assert_eq!(p.bands[0].gain, 6.0);
        assert_eq!(p.bands[2].freq, 125.0);
        assert_eq!(p.bands[2].gain, -3.0);
        assert!(p.auto_preamp_db() <= -5.9);
    }

    #[test]
    fn rejects_invalid_or_graphic_eq_imports_and_handles_multibyte_and_bw_oct() {
        assert!(PeqProfile::parse_apo_text("GraphicEQ: 25 0; 50 3", "x").is_err());
        assert!(PeqProfile::parse_apo_text("hello world", "x").is_err());
        // Multi-byte UTF-8 on lines near byte offsets 6/7/10 must never panic.
        let txt = "ab日本語: comment\nPreamp: -2.0 dB\nFilter 1: ON PK Fc 500 Hz Gain 2.0 dB BW Oct 1.0\nFilter 2: ON BP Fc 1000 Hz Q 1.0\n";
        let (p, skipped) = PeqProfile::parse_apo_text_detailed(txt, "UTF8").unwrap();
        assert_eq!(p.bands.len(), 1);
        assert!((p.bands[0].q - 1.414).abs() < 0.01);
        assert_eq!(skipped, 1);
    }

    #[test]
    fn json_import_works_too() {
        let orig = PeqProfile::find_builtin("HARMAN").unwrap();
        let bytes = serde_json::to_vec(&orig).unwrap();
        let parsed = PeqProfile::parse_import_bytes(&bytes, "fallback").unwrap();
        assert_eq!(parsed.name, "HARMAN");
        assert_eq!(parsed.bands.len(), orig.bands.len());
    }
}
