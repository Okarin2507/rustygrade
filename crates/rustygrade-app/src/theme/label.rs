//! UI wording per theme. The source strings are Lonetrail's HUD labels (`LIBRARY_SOURCES`); Material
//! shows them in sentence case.

use std::borrow::Cow;

use super::t;

/// Words that keep their spelling in a sentence-case label.
const FIXED: &[&str] = &[
    "AAC", "AIFF", "ALAC", "ALSA", "APE", "API", "APIs", "BPM", "CD", "CPU", "DAC", "dB", "DSD", "EQ", "F5", "FLAC", "FPS", "GPU",
    "Hz", "ID", "iGPU", "dGPU", "iTunes", "JSON", "kbps", "kHz", "KuGou", "LRC", "LRCLIB", "LUFS", "M3U",
    "M3U8", "MP3", "MPRIS", "MusicBrainz", "NetEase", "OGG", "OST", "PCM", "PEQ", "PipeWire", "Q",
    "ReplayGain", "RPC", "rsgain", "Spotify", "StatusNotifier", "URL", "VSync", "WAV", "Wayland", "WMA", "X11", "YouTube", "YT", "ZIP", "Deezer",
    "Discogs", "Discord", "Rustygrade", "Lonetrail", "Material", "TheAudioDB", "fanart", "tv",
];

/// An all-caps HUD label as the active theme words it. Text with any lowercase letter is returned
/// unchanged, so it is safe on mixed content; never pass user metadata.
pub fn hud<'a>(s: impl Into<Cow<'a, str>>) -> Cow<'a, str> {
    let s = s.into();
    if !t().is_material() {
        return s;
    }
    if is_hud(&s) {
        return Cow::Owned(sentence(&s));
    }
    // `PLAYBACK_FAILED // file not found`: only the label part is ours to reword.
    match s.split_once(" // ") {
        Some((label, rest)) if is_hud(label) => Cow::Owned(format!("{} · {rest}", sentence(label))),
        // Composed status lines: parts that are already worded stay, the rest is ours.
        _ if s.contains(" · ") => Cow::Owned(
            s.split(" · ")
                .map(|part| if is_hud(part) { sentence(part) } else { part.to_owned() })
                .collect::<Vec<_>>()
                .join(" · "),
        ),
        _ => s,
    }
}

/// Track titles and headings Lonetrail shows in capitals.
pub fn caps(s: &str) -> String {
    if t().is_material() {
        s.to_owned()
    } else {
        s.to_uppercase()
    }
}

/// A section heading: hair-spaced in Lonetrail (iced has no letter spacing), plain in Material.
/// Apply only to short static UI headers, never user metadata.
pub fn tracked(s: &str) -> String {
    if t().is_material() {
        return hud(s).into_owned();
    }
    spaced(s)
}

/// Inserts U+200A hair spaces between characters.
fn spaced(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 4);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 {
            out.push('\u{200A}');
        }
        out.push(ch);
    }
    out
}

fn is_hud(s: &str) -> bool {
    s.chars().any(char::is_alphabetic) && !s.chars().any(char::is_lowercase)
}

/// `"GRAPHICS_&_DISPLAY"` to `"Graphics & display"`, `"SCAN_COMPLETE // 3 NEW"` to
/// `"Scan complete · 3 new"`.
fn sentence(s: &str) -> String {
    let s = s.replace('_', " ").replace(" // ", " · ");
    let mut out = String::with_capacity(s.len());
    let mut word = String::new();
    let mut start = true;
    for ch in s.chars().chain(std::iter::once('\0')) {
        if ch.is_alphanumeric() {
            word.push(ch);
            continue;
        }
        if !word.is_empty() {
            push_word(&mut out, &word, &mut start);
            word.clear();
        }
        if ch == '\0' {
            break;
        }
        if matches!(ch, '.' | '!' | '?' | '·' | '/' | '(') {
            start = matches!(ch, '.' | '!' | '?');
        }
        out.push(ch);
    }
    out
}

fn push_word(out: &mut String, word: &str, start: &mut bool) {
    if let Some(fixed) = FIXED.iter().find(|f| f.eq_ignore_ascii_case(word)) {
        out.push_str(fixed);
    } else if *start {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(&chars.as_str().to_lowercase());
        }
    } else {
        out.push_str(&word.to_lowercase());
    }
    *start = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaced_inserts_hair_space_between_characters() {
        assert_eq!(spaced(""), "");
        assert_eq!(spaced("A"), "A");
        assert_eq!(spaced("AB"), "A\u{200A}B");
        assert_eq!(
            spaced("SYSTEM"),
            "S\u{200A}Y\u{200A}S\u{200A}T\u{200A}E\u{200A}M"
        );
    }

    #[test]
    fn hud_labels_become_sentences() {
        assert_eq!(sentence("GRAPHICS_&_DISPLAY"), "Graphics & display");
        assert_eq!(sentence("ONLINE_ARTWORK_APIS"), "Online artwork APIs");
        assert_eq!(sentence("SCAN_COMPLETE // 3 NEW"), "Scan complete · 3 new");
        assert_eq!(sentence("+ ADD FOLDERS"), "+ Add folders");
        assert_eq!(sentence("SHARED OUTPUT · 44.1 KHZ"), "Shared output · 44.1 kHz");
        assert_eq!(sentence("EXPORT COLLECTIONS (.ZIP)"), "Export collections (.ZIP)");
        assert_eq!(sentence("SEARCH..."), "Search...");
    }

    #[test]
    fn only_all_caps_text_is_reworded() {
        assert!(is_hud("ADD MUSIC"));
        assert!(!is_hud("Add music"));
        assert!(!is_hud("12:30"));
        crate::theme::install(crate::theme::Tokens::material(Default::default(), true));
        assert_eq!(hud("NOT BIT-PERFECT · 96 kHz"), "Not bit-perfect · 96 kHz");
        assert_eq!(hud("iGPU · WAYLAND"), "iGPU · Wayland");
        assert_eq!(hud("PLAYBACK_FAILED // file not found"), "Playback failed · file not found");
        assert_eq!(caps("Ado"), "Ado");
        crate::theme::install(crate::theme::Tokens::LONETRAIL);
        // Lonetrail leaves labels alone.
        assert_eq!(hud("ADD_MUSIC"), "ADD_MUSIC");
    }
}
