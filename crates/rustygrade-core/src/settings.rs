use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::json_store::{LoadStatus, load_with_backup, save_atomic_locked};
use crate::paths::CoverPaths;
use crate::peq::PeqProfile;

static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Settings the app no longer has: dropped on load so they don't ride along in `extra` forever.
/// `PerformanceMode`: the app always follows the system power profile now.
const RETIRED_KEYS: &[&str] = &["PerformanceMode"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GpuPreference {
    /// Lock to integrated GPU on hybrid laptops (keeps discrete GPU suspended, saves ~150 MB RAM).
    /// Settings that still say `auto` or `software` (both retired) load as this.
    #[default]
    Igpu,
    /// Prefer discrete/high-performance GPU when available.
    Dgpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DisplayBackend {
    #[default]
    Auto,
    Wayland,
    X11,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DirectVolumeBridge {
    /// Expose a temporary PipeWire null-audio-sink while direct ALSA holds the DAC so system
    /// volume sliders (Noctalia, Waybar, GNOME/KDE, media keys) control the DAC's hardware mixer 2-way.
    #[default]
    VirtualSink,
    /// Only adjust ALSA hardware mixer via Rustygrade's own knob, MPRIS, and DAC buttons.
    HardwareOnly,
}

/// The look of the whole UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UiTheme {
    /// The Orbit Terminal look: always dark, hard edges.
    #[default]
    Lonetrail,
    /// Material 3, colored from the cover accent.
    Material,
}

/// Dark or light, for themes that have both (Lonetrail ignores it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ColorSchemePref {
    /// Follow the desktop's preference; dark when it has none.
    #[default]
    System,
    Dark,
    Light,
}

/// Persistent settings stored in `~/.rustygrade/native-settings.json` (PascalCase for C# parity).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AppSettings {
    pub volume: f64,
    pub audio_device: String,
    pub library_sort: String,
    pub replay_gain: String,
    pub library_folders: Vec<String>,
    pub minimize_to_tray: Option<bool>,
    pub sidebar_visible: bool,
    pub show_titlebar: bool,
    pub crossfade_seconds: i32,
    pub eq_enabled: bool,
    pub eq_preset: String,
    pub eq_gains: Vec<f64>,
    pub peq_profile: PeqProfile,
    pub peq_profiles: Vec<PeqProfile>,
    pub watch_folders: bool,
    /// Full library scan on startup; manual RESCAN and the folder watcher stay available.
    pub scan_on_startup: bool,
    /// Automatically apply ReplayGain 2.0 tags via `rsgain` when tracks are added or updated.
    pub auto_replay_gain: bool,
    pub accent_from_cover: bool,
    pub ui_theme: UiTheme,
    pub color_scheme: ColorSchemePref,
    pub mini_x: Option<i32>,
    pub mini_y: Option<i32>,
    pub library_view: String,

    // Cross-distro / Linux integration options (with safe defaults for all distros)
    pub gpu_preference: GpuPreference,
    pub display_backend: DisplayBackend,
    pub enable_animations: bool,
    pub direct_volume_bridge: DirectVolumeBridge,
    pub enable_tray: bool,
    pub enable_mpris: bool,
    pub enable_discord_rpc: bool,
    pub discord_client_id: String,
    pub discord_fetch_artwork: bool,
    pub artwork_itunes: bool,
    pub artwork_deezer: bool,
    pub artwork_musicbrainz: bool,
    pub artwork_discogs: bool,
    pub discogs_token: String,
    /// Artist pictures (Artists tab): which services are asked, and the free keys some need.
    pub artist_deezer: bool,
    pub artist_netease: bool,
    pub artist_theaudiodb: bool,
    /// The user's own TheAudioDB key; empty uses the free shared one.
    pub theaudiodb_key: String,
    /// fanart.tv: on by default; works with the build's project key, or the user's own.
    pub artist_fanart: bool,
    /// The user's personal fanart.tv key (optional when the build has a project key).
    pub fanart_key: String,
    /// Uses `discogs_token`.
    pub artist_discogs: bool,
    /// Online lyrics lookup providers (tag editor & batch fetcher).
    pub lyrics_lrclib: bool,
    pub lyrics_netease: bool,
    pub lyrics_kugou: bool,
    pub lyrics_ovh: bool,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            volume: 0.5,
            audio_device: "auto".to_owned(),
            library_sort: "added_desc".to_owned(),
            replay_gain: "no".to_owned(),
            library_folders: Vec::new(),
            minimize_to_tray: None,
            sidebar_visible: true,
            show_titlebar: true,
            crossfade_seconds: 0,
            eq_enabled: false,
            eq_preset: "FLAT".to_owned(),
            eq_gains: Vec::new(),
            peq_profile: PeqProfile::flat(),
            peq_profiles: Vec::new(),
            watch_folders: true,
            scan_on_startup: false,
            auto_replay_gain: false,
            accent_from_cover: true,
            ui_theme: UiTheme::Lonetrail,
            color_scheme: ColorSchemePref::System,
            mini_x: None,
            mini_y: None,
            library_view: "albums".to_owned(),
            gpu_preference: GpuPreference::Igpu,
            display_backend: DisplayBackend::Auto,
            enable_animations: true,
            direct_volume_bridge: DirectVolumeBridge::VirtualSink,
            enable_tray: true,
            enable_mpris: true,
            enable_discord_rpc: false,
            discord_client_id: String::new(),
            discord_fetch_artwork: true,
            artwork_itunes: true,
            artwork_deezer: true,
            artwork_musicbrainz: true,
            artwork_discogs: false,
            discogs_token: String::new(),
            artist_deezer: true,
            artist_netease: true,
            artist_theaudiodb: true,
            theaudiodb_key: String::new(),
            artist_fanart: true,
            fanart_key: String::new(),
            artist_discogs: false,
            lyrics_lrclib: true,
            lyrics_netease: true,
            lyrics_kugou: true,
            lyrics_ovh: true,
            extra: Map::new(),
        }
    }
}

/// Every `LibrarySort` key the C# build writes (`MainViewModel.cs`), plus ascending played/plays
/// variants used by the sub-bar order toggle. `library_sort` stays an opaque string so any of
/// these round-trips unchanged.
pub const LIBRARY_SORT_KEYS: [&str; 12] = [
    "added_desc",
    "added_asc",
    "name_asc",
    "name_desc",
    "artist_asc",
    "artist_desc",
    "year_desc",
    "year_asc",
    "played_desc",
    "played_asc",
    "plays_desc",
    "plays_asc",
];

/// Maps a stored sort key to one of [`LIBRARY_SORT_KEYS`]: the old Rust `title_asc` reads as
/// `name_asc`, anything unknown as the default `added_desc`.
pub fn canonical_library_sort(key: &str) -> &'static str {
    if key == "title_asc" {
        return "name_asc";
    }
    LIBRARY_SORT_KEYS
        .iter()
        .copied()
        .find(|k| *k == key)
        .unwrap_or("added_desc")
}

impl AppSettings {
    /// Parses settings JSON. A field whose value does not fit (an unknown enum value written by
    /// another version, a wrong type) falls back to its default instead of failing the whole file.
    /// Returns `None` only when the text is not a JSON object.
    pub fn parse_lenient(text: &str) -> Option<Self> {
        let mut valid_peq_key = false;
        let mut parsed = if let Ok(p) = serde_json::from_str::<Self>(text) {
            valid_peq_key = serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|v| v.as_object().map(|m| m.contains_key("PeqProfile")))
                .unwrap_or(false);
            p
        } else {
            let Ok(Value::Object(input)) = serde_json::from_str::<Value>(text) else {
                return None;
            };
            let Ok(Value::Object(mut merged)) = serde_json::to_value(Self::default()) else {
                return None;
            };
            for (key, val) in input {
                // Test each key against a single-entry object in O(1) instead of cloning `merged` O(K^2).
                let mut probe = Map::with_capacity(1);
                probe.insert(key.clone(), val.clone());
                if serde_json::from_value::<Self>(Value::Object(probe)).is_ok() {
                    if key == "PeqProfile" {
                        valid_peq_key = true;
                    }
                    merged.insert(key, val);
                }
            }
            serde_json::from_value::<Self>(Value::Object(merged)).ok()?
        };
        if !valid_peq_key && !parsed.eq_gains.is_empty() {
            parsed.peq_profile =
                PeqProfile::from_legacy_graphic(&parsed.eq_preset, &parsed.eq_gains);
        } else {
            parsed.peq_profile = parsed.peq_profile.sanitized();
        }
        parsed.peq_profiles = parsed
            .peq_profiles
            .into_iter()
            .map(|p| p.sanitized())
            .collect();
        for key in RETIRED_KEYS {
            parsed.extra.remove(*key);
        }
        Some(parsed)
    }

    pub fn file_path() -> PathBuf {
        CoverPaths::app_dir().join("native-settings.json")
    }

    pub fn backup_path() -> PathBuf {
        CoverPaths::app_dir().join("native-settings.json.bak")
    }

    pub fn corrupt_path() -> PathBuf {
        CoverPaths::app_dir().join("native-settings.json.corrupt")
    }

    pub fn load() -> Self {
        match load_with_backup(
            &Self::file_path(),
            &Self::backup_path(),
            &Self::corrupt_path(),
            |bytes| {
                std::str::from_utf8(bytes)
                    .ok()
                    .and_then(Self::parse_lenient)
            },
        ) {
            LoadStatus::Ok(parsed) => parsed,
            LoadStatus::Missing | LoadStatus::Corrupt => Self {
                minimize_to_tray: electron_minimize_to_tray(),
                ..Self::default()
            },
        }
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = save_atomic_locked(
                &WRITE_LOCK,
                &Self::file_path(),
                Some(&Self::backup_path()),
                &json,
            );
        }
    }
}

fn electron_minimize_to_tray() -> Option<bool> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    let path = base.join("retrograde").join("retrograde-config.json");
    let text = fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&text).ok()?;
    val.get("minimizeToTray").and_then(|v| v.as_bool())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_legacy_csharp_settings_with_new_defaults() {
        let json = r#"{
            "Volume": 0.6,
            "AudioDevice": "alsa/hw:CARD=Pro,DEV=0",
            "LibrarySort": "added_desc",
            "MinimizeToTray": false,
            "EqGains": [0, 0, 0, 0, 0, -3, 0, 0, 0, 0]
        }"#;
        let s: AppSettings = serde_json::from_str(json).unwrap();
        let def = AppSettings::default();
        assert_eq!(s.volume, 0.6);
        assert_eq!(s.audio_device, "alsa/hw:CARD=Pro,DEV=0");
        assert_eq!(s.minimize_to_tray, Some(false));
        assert!(s.show_titlebar);
        assert_eq!(s.gpu_preference, def.gpu_preference);
        assert_eq!(s.direct_volume_bridge, def.direct_volume_bridge);
        assert_eq!(s.enable_animations, def.enable_animations);
        assert_eq!(s.enable_discord_rpc, def.enable_discord_rpc);
        assert!(!s.scan_on_startup);
        assert!(!s.auto_replay_gain);
    }

    #[test]
    fn theme_settings_round_trip_and_default_when_missing_or_unknown() {
        let old = AppSettings::parse_lenient(r#"{"Volume":0.4}"#).unwrap();
        assert_eq!(old.ui_theme, UiTheme::Lonetrail);
        assert_eq!(old.color_scheme, ColorSchemePref::System);

        let set = AppSettings {
            ui_theme: UiTheme::Material,
            color_scheme: ColorSchemePref::Light,
            ..AppSettings::default()
        };
        let json = serde_json::to_string(&set).unwrap();
        assert!(json.contains(r#""UiTheme":"material""#));
        assert!(json.contains(r#""ColorScheme":"light""#));
        let back = AppSettings::parse_lenient(&json).unwrap();
        assert_eq!(back.ui_theme, UiTheme::Material);
        assert_eq!(back.color_scheme, ColorSchemePref::Light);

        let odd =
            AppSettings::parse_lenient(r#"{"UiTheme":"neon","ColorScheme":"sepia","Volume":0.4}"#)
                .unwrap();
        assert_eq!(odd.ui_theme, UiTheme::Lonetrail);
        assert_eq!(odd.color_scheme, ColorSchemePref::System);
        assert_eq!(odd.volume, 0.4);
    }

    #[test]
    fn retired_gpu_and_performance_settings_load_cleanly() {
        for gpu in ["auto", "software"] {
            let s = AppSettings::parse_lenient(&format!(
                r#"{{"GpuPreference":"{gpu}","PerformanceMode":"power-saver","Volume":0.7}}"#
            ))
            .unwrap();
            assert_eq!(s.gpu_preference, GpuPreference::Igpu);
            assert_eq!(s.volume, 0.7);
            assert!(!s.extra.contains_key("PerformanceMode"));
            let saved = serde_json::to_string(&s).unwrap();
            assert!(!saved.contains("PerformanceMode"));
        }
        let dgpu = AppSettings::parse_lenient(r#"{"GpuPreference":"dgpu"}"#).unwrap();
        assert_eq!(dgpu.gpu_preference, GpuPreference::Dgpu);
    }

    #[test]
    fn one_bad_field_falls_back_without_resetting_the_rest() {
        let json = r#"{
            "Volume": 0.3,
            "GpuPreference": "quantum",
            "EnableAnimations": "nope",
            "ArtworkDeezer": "yes",
            "CrossfadeSeconds": "six",
            "LibraryFolders": ["/music"],
            "LibrarySort": "played_desc",
            "SomethingNew": {"a": 1}
        }"#;
        let s = AppSettings::parse_lenient(json).expect("lenient parse");
        assert_eq!(s.volume, 0.3);
        assert_eq!(s.gpu_preference, GpuPreference::Igpu);
        assert!(s.enable_animations);
        assert!(s.artwork_deezer);
        assert_eq!(s.crossfade_seconds, 0);
        assert_eq!(s.library_folders, vec!["/music".to_owned()]);
        assert_eq!(s.library_sort, "played_desc");
        assert!(s.extra.contains_key("SomethingNew"));
        assert!(AppSettings::parse_lenient("not json").is_none());
        assert!(AppSettings::parse_lenient("[1, 2]").is_none());
    }

    #[test]
    fn csharp_sort_keys_roundtrip_unchanged() {
        for key in LIBRARY_SORT_KEYS.iter().copied().chain(["title_asc"]) {
            let s = AppSettings::parse_lenient(&format!(r#"{{"LibrarySort":"{key}"}}"#)).unwrap();
            assert_eq!(s.library_sort, key);
            let back = AppSettings::parse_lenient(&serde_json::to_string(&s).unwrap()).unwrap();
            assert_eq!(back.library_sort, key);
            let expected = if key == "title_asc" { "name_asc" } else { key };
            assert_eq!(canonical_library_sort(key), expected);
        }
        assert_eq!(canonical_library_sort("bogus"), "added_desc");
    }

    #[test]
    fn roundtrips_custom_linux_options() {
        let s = AppSettings {
            show_titlebar: false,
            auto_replay_gain: true,
            gpu_preference: GpuPreference::Dgpu,
            display_backend: DisplayBackend::Wayland,
            enable_animations: false,
            direct_volume_bridge: DirectVolumeBridge::HardwareOnly,
            enable_tray: false,
            enable_discord_rpc: true,
            discord_client_id: "123456789012345678".to_owned(),
            discord_fetch_artwork: false,
            artwork_itunes: false,
            artwork_deezer: true,
            artwork_musicbrainz: false,
            artwork_discogs: true,
            discogs_token: "pat_test_123".to_owned(),
            artist_netease: false,
            fanart_key: "abc".to_owned(),
            artist_discogs: true,
            lyrics_lrclib: true,
            lyrics_netease: false,
            lyrics_kugou: false,
            lyrics_ovh: true,
            ..Default::default()
        };

        let raw = serde_json::to_string_pretty(&s).unwrap();
        let back: AppSettings = serde_json::from_str(&raw).unwrap();
        assert!(!back.show_titlebar);
        assert!(back.auto_replay_gain);
        assert_eq!(back.gpu_preference, GpuPreference::Dgpu);
        assert_eq!(back.display_backend, DisplayBackend::Wayland);
        assert!(!back.enable_animations);
        assert_eq!(back.direct_volume_bridge, DirectVolumeBridge::HardwareOnly);
        assert!(!back.enable_tray);
        assert!(back.enable_discord_rpc);
        assert_eq!(back.discord_client_id, "123456789012345678");
        assert!(!back.discord_fetch_artwork);
        assert!(!back.artwork_itunes);
        assert!(back.artwork_deezer);
        assert!(!back.artwork_musicbrainz);
        assert!(back.artwork_discogs);
        assert_eq!(back.discogs_token, "pat_test_123");
        assert!(back.artist_deezer && !back.artist_netease && back.artist_discogs);
        assert_eq!(back.fanart_key, "abc");
        assert!(back.lyrics_lrclib && !back.lyrics_netease && !back.lyrics_kugou && back.lyrics_ovh);
        assert!(raw.contains("\"ArtistNetease\": false") && raw.contains("\"FanartKey\""));
        assert!(raw.contains("\"LyricsNetease\": false") && raw.contains("\"LyricsKugou\": false"));
    }
}
