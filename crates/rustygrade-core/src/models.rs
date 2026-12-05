use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

/// Fallback identities used across the scanner/library; the exact strings are stored data and
/// must not change (smart rules and old libraries compare them).
pub const UNKNOWN_ARTIST: &str = "Unknown Artist";
pub const UNKNOWN_ALBUM: &str = "Unknown Album";
pub const VARIOUS_ARTISTS: &str = "Various Artists";

#[derive(Debug, Clone)]
pub struct Track {
    /// Track identity is the absolute file path (shared with Electron & C# builds).
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    pub file_path: String,
    pub track_number: i32,
    pub disc_number: i32,
    pub codec: String,
    pub sample_rate: i32,
    pub bits_per_sample: i32,
    pub channels: i32,
    /// Average bitrate of the file (kbps), from its size and duration; 0 when unknown.
    pub bitrate_kbps: i32,
    pub cover_thumb_path: Option<PathBuf>,
    pub cover_full_path: Option<PathBuf>,
}

/// Canonical short codec label (`FLAC`, `ALAC`, `AAC`, `MP3`, `OGG`, `OPUS`, `WAV`, `AIFF`,
/// `WMA`, or fallback extension/uppercased prefix) shared by track display and smart playlists.
pub fn normalize_codec(codec: &str, file_path: &str) -> String {
    normalize_codec_label(codec, file_path).into_owned()
}

/// Case-insensitive ASCII containment without uppercasing the whole codec for every track.
fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let haystack = haystack.as_bytes();
    let needle = needle.as_bytes();
    !needle.is_empty()
        && haystack.len() >= needle.len()
        && haystack
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}

/// Borrowed form of [`normalize_codec`]: known codecs and already-uppercase extensions need no
/// allocation, which matters when the detail page label checks 100 000 tracks.
fn normalize_codec_label<'a>(codec: &'a str, file_path: &'a str) -> Cow<'a, str> {
    let trimmed = codec.trim();
    if !trimmed.is_empty() {
        if contains_ascii_ci(trimmed, "FLAC") {
            return Cow::Borrowed("FLAC");
        }
        if contains_ascii_ci(trimmed, "ALAC") || contains_ascii_ci(trimmed, "APPLE LOSSLESS") {
            return Cow::Borrowed("ALAC");
        }
        if contains_ascii_ci(trimmed, "AAC") || trimmed.eq_ignore_ascii_case("M4A") {
            return Cow::Borrowed("AAC");
        }
        if contains_ascii_ci(trimmed, "OPUS") {
            return Cow::Borrowed("OPUS");
        }
        if contains_ascii_ci(trimmed, "VORBIS") || trimmed.eq_ignore_ascii_case("OGG") {
            return Cow::Borrowed("OGG");
        }
        if contains_ascii_ci(trimmed, "MP3") || contains_ascii_ci(trimmed, "MPEG") {
            return Cow::Borrowed("MP3");
        }
        if contains_ascii_ci(trimmed, "AIFF") {
            return Cow::Borrowed("AIFF");
        }
        if contains_ascii_ci(trimmed, "WAV") || contains_ascii_ci(trimmed, "PCM") {
            return Cow::Borrowed("WAV");
        }
        if contains_ascii_ci(trimmed, "WINDOWS MEDIA") || trimmed.eq_ignore_ascii_case("WMA") {
            return Cow::Borrowed("WMA");
        }
        let ext = Path::new(file_path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if !ext.is_empty() {
            return extension_label(ext);
        }
        return Cow::Owned(
            trimmed
                .to_ascii_uppercase()
                .chars()
                .take(8)
                .collect::<String>()
                .trim()
                .to_owned(),
        );
    }

    let ext = Path::new(file_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    if ext.is_empty() {
        Cow::Borrowed("")
    } else if ext.eq_ignore_ascii_case("m4a") {
        Cow::Borrowed("AAC")
    } else {
        extension_label(ext)
    }
}

fn extension_label(ext: &str) -> Cow<'_, str> {
    if ext.bytes().any(|b| b.is_ascii_lowercase()) {
        Cow::Owned(ext.to_ascii_uppercase())
    } else {
        Cow::Borrowed(ext)
    }
}

impl Track {
    pub fn short_codec(&self) -> String {
        normalize_codec(&self.codec, &self.file_path)
    }

    /// The album's quality line ("FLAC / 16BIT / 44.1KHZ", "MIXED" when codecs differ). Takes an
    /// iterator because the UI may hold indices, not a slice.
    pub fn album_quality_label_iter<'a>(
        tracks: impl IntoIterator<Item = &'a Track>,
    ) -> Option<String> {
        let mut tracks = tracks.into_iter();
        let first = tracks.next()?;
        let first_codec = first.short_codec();
        let mixed = tracks.any(|t| {
            normalize_codec_label(&t.codec, &t.file_path).as_ref() != first_codec.as_str()
        });
        let mut parts = vec![if mixed {
            "MIXED".to_owned()
        } else {
            first_codec
        }];
        if first.bits_per_sample > 0 {
            parts.push(format!("{}BIT", first.bits_per_sample));
        }
        if first.sample_rate > 0 {
            if first.sample_rate >= 1000 {
                let sr = first.sample_rate;
                parts.push(if sr % 1000 == 0 {
                    format!("{}KHZ", sr / 1000)
                } else {
                    format!("{:.1}KHZ", sr as f64 / 1000.0)
                });
            } else {
                parts.push(format!("{}HZ", first.sample_rate));
            }
        }
        Some(parts.join(" / "))
    }
}

#[derive(Debug, Clone)]
pub struct Album {
    pub name: String,
    pub artist: String,
    pub cover_thumb_path: Option<PathBuf>,
    pub cover_full_path: Option<PathBuf>,
    pub year: i32,
    pub added_at: i64,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone)]
pub struct ArtistSummary {
    pub name: String,
    pub album_indices: Vec<usize>,
    pub track_count: usize,
    pub newest_added_at: i64,
}

/// Well-known single-artist names containing `/`, `,`, or `&` that must not be split.
const PRESERVED_ARTIST_EXCEPTIONS: &[&str] = &[
    // Slash-bearing artists
    "ac/dc",
    "22/7",
    "n/a",
    "+/-",
    "love/hate",
    "s/mileage",
    "au/ra",
    "a/n",
    "d/a",
    "r/n",
    // Comma-bearing artists
    "tyler, the creator",
    "earth, wind & fire",
    "crosby, stills, nash & young",
    "crosby, stills & nash",
    "blood, sweat & tears",
    "emerson, lake & palmer",
    "peter, paul & mary",
    "peter, paul and mary",
    "black country, new road",
    "me, myself & i",
    "now, now",
    // Ampersand-bearing duos/groups (bands of the form "X & The Y" are also kept automatically)
    "simon & garfunkel",
    "above & beyond",
    "mumford & sons",
    "hall & oates",
    "daryl hall & john oates",
    "tegan & sara",
    "chase & status",
    "brooks & dunn",
    "belle & sebastian",
    "coheed & cambria",
    "ike & tina turner",
    "sonny & cher",
    "sam & dave",
    "gloria estefan & miami sound machine",
];

static FEAT_BRACKET_RX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\(\s*(?:feat\.?|ft\.?|featuring)\s+([^()]+)\)|\[\s*(?:feat\.?|ft\.?|featuring)\s+([^\[\]]+)\])")
        .unwrap()
});

static PRIMARY_ARTIST_SEP_RX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\x00|[;；、]|\s+[/／×]\s+|\s+(?:feat\.?|ft\.?|featuring)\s+").unwrap()
});

static AMP_ARTIST_SEP_RX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+&\s+|＆").unwrap());

fn is_preserved_artist(s: &str) -> bool {
    PRESERVED_ARTIST_EXCEPTIONS
        .iter()
        .any(|ex| s.eq_ignore_ascii_case(ex))
}

fn starts_with_the_word(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 4 && bytes[..3].eq_ignore_ascii_case(b"the") && bytes[3].is_ascii_whitespace()
}

/// Splits on spaced `&` or full-width `＆`, except when the right-hand side begins with `"The "`
/// (preserving band names like `Tom Petty & The Heartbreakers` or `Kool & The Gang`).
fn split_ampersand(s: &str) -> Vec<&str> {
    if is_preserved_artist(s) {
        return vec![s];
    }
    let mut parts = Vec::new();
    let mut start = 0;
    for m in AMP_ARTIST_SEP_RX.find_iter(s) {
        let rest = s[m.end()..].trim_start();
        if starts_with_the_word(rest) {
            continue;
        }
        let head = s[start..m.start()].trim();
        if !head.is_empty() {
            parts.push(head);
        }
        start = m.end();
    }
    let tail = s[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

/// Splits a multi-artist credit into individual trimmed artist names, preserving order and
/// deduplicating case-insensitively.
///
/// Splits on `;`/`；`, `、`, `,`/`，`, `/`/`／`, spaced `&`/`＆`, `feat.`/`ft.`/`featuring`
/// (inline or parenthesized/bracketed), ` × `, and NUL bytes, while preserving whitelisted names
/// (such as `AC/DC`, `22/7`, `Tyler, The Creator`, `Earth, Wind & Fire`, `Simon & Garfunkel`) and
/// `"X & The Y"` band names.
pub fn split_artists(raw: &str) -> Vec<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // 1. Unwrap `(feat. ...)` / `[ft. ...]` groups into contiguous subslices of `trimmed`.
    let mut chunks: Vec<&str> = Vec::with_capacity(4);
    let mut cursor = 0;
    for cap in FEAT_BRACKET_RX.captures_iter(trimmed) {
        let whole = cap.get(0).unwrap();
        let before = trimmed[cursor..whole.start()].trim();
        if !before.is_empty() {
            chunks.push(before);
        }
        if let Some(inner) = cap.get(1).or_else(|| cap.get(2)) {
            let inner = inner.as_str().trim();
            if !inner.is_empty() {
                chunks.push(inner);
            }
        }
        cursor = whole.end();
    }
    let mut tail = trimmed[cursor..].trim();
    if cursor > 0 {
        tail = tail
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ',' | '&' | '+'))
            .trim();
    }
    if !tail.is_empty() {
        chunks.push(tail);
    }

    // 2. Split on unambiguous delimiters, then `,`/`，`, then bare `/`/`／`, then spaced `&`/`＆`,
    //    checking `PRESERVED_ARTIST_EXCEPTIONS` before each stage.
    let mut out: Vec<&str> = Vec::with_capacity(chunks.len());
    let mut seen: HashSet<String> = HashSet::new();

    for chunk in chunks {
        for piece in PRIMARY_ARTIST_SEP_RX.split(chunk) {
            let piece = piece.trim();
            if piece.is_empty() {
                continue;
            }
            if is_preserved_artist(piece) {
                if seen.insert(piece.to_lowercase()) {
                    out.push(piece);
                }
                continue;
            }
            let comma_parts: Vec<&str> = if piece.contains([',', '，']) {
                piece
                    .split([',', '，'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect()
            } else {
                vec![piece]
            };
            for cp in comma_parts {
                if is_preserved_artist(cp) {
                    if seen.insert(cp.to_lowercase()) {
                        out.push(cp);
                    }
                    continue;
                }
                let slash_parts: Vec<&str> = if cp.contains(['/', '／']) {
                    cp.split(['/', '／'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .collect()
                } else {
                    vec![cp]
                };
                for sp in slash_parts {
                    for ap in split_ampersand(sp) {
                        if !ap.is_empty() && seen.insert(ap.to_lowercase()) {
                            out.push(ap);
                        }
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Track, normalize_codec, split_artists};

    #[test]
    fn codec_labels_keep_the_legacy_mapping() {
        assert_eq!(normalize_codec("flac", "/m/a.flac"), "FLAC");
        assert_eq!(normalize_codec("Apple Lossless", "/m/a.m4a"), "ALAC");
        assert_eq!(normalize_codec("M4A", "/m/a.m4a"), "AAC");
        assert_eq!(normalize_codec("Ogg Vorbis", "/m/a.ogg"), "OGG");
        assert_eq!(normalize_codec("MPEG-1 Layer 3", "/m/a.mp3"), "MP3");
        assert_eq!(normalize_codec("", "/m/a.mp3"), "MP3");
        assert_eq!(normalize_codec("", "/m/a.m4a"), "AAC");
        assert_eq!(normalize_codec("weirdcodec", "/m/no-ext"), "WEIRDCOD");
        assert_eq!(normalize_codec("", "/m/no-ext"), "");
    }

    fn track(codec: &str, path: &str) -> Track {
        Track {
            id: path.to_owned(),
            title: "T".to_owned(),
            artist: "A".to_owned(),
            album: "B".to_owned(),
            duration: 1.0,
            file_path: path.to_owned(),
            track_number: 1,
            disc_number: 1,
            codec: codec.to_owned(),
            sample_rate: 44_100,
            bits_per_sample: 16,
            channels: 2,
            bitrate_kbps: 0,
            cover_thumb_path: None,
            cover_full_path: None,
        }
    }

    #[test]
    fn quality_label_stays_identical_and_detects_mixed_codecs() {
        let same = [track("FLAC", "/m/a.flac"), track("flac", "/m/b.flac")];
        assert_eq!(
            Track::album_quality_label_iter(&same).as_deref(),
            Some("FLAC / 16BIT / 44.1KHZ")
        );
        let mixed = [track("FLAC", "/m/a.flac"), track("MP3", "/m/b.mp3")];
        assert_eq!(
            Track::album_quality_label_iter(&mixed).as_deref(),
            Some("MIXED / 16BIT / 44.1KHZ")
        );
    }

    #[test]
    fn split_artists_handles_common_separators_and_exceptions() {
        assert_eq!(
            split_artists("アトラスサウンドチーム; ATLUS GAME MUSIC"),
            vec!["アトラスサウンドチーム", "ATLUS GAME MUSIC"]
        );
        assert_eq!(
            split_artists("战双帕弥什/GhostFinal"),
            vec!["战双帕弥什", "GhostFinal"]
        );
        assert_eq!(
            split_artists("战双帕弥什/Kinoko蘑菇/GhostFinal/Vanguard Sound"),
            vec!["战双帕弥什", "Kinoko蘑菇", "GhostFinal", "Vanguard Sound"]
        );
        assert_eq!(
            split_artists("梶浦由記、椎名豪；澤野弘之"),
            vec!["梶浦由記", "椎名豪", "澤野弘之"]
        );
        assert_eq!(
            split_artists("Robert del Naja feat. Someone"),
            vec!["Robert del Naja", "Someone"]
        );
        assert_eq!(
            split_artists("Ado (feat. B'z / C)"),
            vec!["Ado", "B'z", "C"]
        );
        assert_eq!(
            split_artists("Ado [ft. Someone]"),
            vec!["Ado", "Someone"]
        );
        assert_eq!(
            split_artists("Ado (feat. B'z) & C"),
            vec!["Ado", "B'z", "C"]
        );
        assert_eq!(
            split_artists("Ado (feat. B'z), C"),
            vec!["Ado", "B'z", "C"]
        );
        assert_eq!(
            split_artists("milet × Aimer × 幾田りら"),
            vec!["milet", "Aimer", "幾田りら"]
        );
        assert_eq!(
            split_artists("Wuthering Waves, Aurora Sky & Laura Shigihara"),
            vec!["Wuthering Waves", "Aurora Sky", "Laura Shigihara"]
        );
        assert_eq!(
            split_artists("HOYO-MiX，陈致逸"),
            vec!["HOYO-MiX", "陈致逸"]
        );
        assert_eq!(
            split_artists("Revo & 梶浦由記"),
            vec!["Revo", "梶浦由記"]
        );
        // Preserves whitelisted slash/comma/ampersand artists, "X & The Y" bands, and non-separator substrings.
        assert_eq!(split_artists("AC/DC"), vec!["AC/DC"]);
        assert_eq!(split_artists("AC/DC; Metallica"), vec!["AC/DC", "Metallica"]);
        assert_eq!(split_artists("AC/DC / Metallica"), vec!["AC/DC", "Metallica"]);
        assert_eq!(split_artists("22/7"), vec!["22/7"]);
        assert_eq!(split_artists("Simon & Garfunkel"), vec!["Simon & Garfunkel"]);
        assert_eq!(
            split_artists("Ado, Simon & Garfunkel"),
            vec!["Ado", "Simon & Garfunkel"]
        );
        assert_eq!(split_artists("Tyler, The Creator"), vec!["Tyler, The Creator"]);
        assert_eq!(split_artists("Earth, Wind & Fire"), vec!["Earth, Wind & Fire"]);
        assert_eq!(
            split_artists("Tom Petty & The Heartbreakers"),
            vec!["Tom Petty & The Heartbreakers"]
        );
        assert_eq!(split_artists("Kool & The Gang"), vec!["Kool & The Gang"]);
        assert_eq!(split_artists("R&B"), vec!["R&B"]);
        assert_eq!(split_artists("Daft Punk"), vec!["Daft Punk"]);
        assert_eq!(split_artists("Taylor Swift"), vec!["Taylor Swift"]);
        assert_eq!(split_artists("SPY×FAMILY"), vec!["SPY×FAMILY"]);
        // Deduplicates case-insensitively, handles NUL separators, and ignores empty segments.
        assert_eq!(split_artists("Ado\0B'z"), vec!["Ado", "B'z"]);
        assert_eq!(split_artists("Ado; ado / ADO"), vec!["Ado"]);
        assert!(split_artists("  / ; ").is_empty());
        assert!(split_artists("").is_empty());
    }
}
