//! Small shared text formatters: plural counts and audio rate labels.
//!
//! The UI strings are uppercase labels, so a count and its unit are composed here instead of
//! every view spelling `format!("{n} TRACKS")` (which produced "1 TRACKS").

use crate::theme;

/// `1 TRACK` / `2 TRACKS`; `n` is the number shown.
pub(crate) fn plural(n: usize, singular: &str, plural: &str) -> String {
    theme::hud(format!("{n} {}", if n == 1 { singular } else { plural })).into_owned()
}

/// `1 TRACK` / `2 TRACKS`.
pub(crate) fn tracks(n: usize) -> String {
    plural(n, "TRACK", "TRACKS")
}

/// `1 ALBUM` / `2 ALBUMS`.
pub(crate) fn albums(n: usize) -> String {
    plural(n, "ALBUM", "ALBUMS")
}

/// `44.1 KHZ` / `96 KHZ`, the label used by the settings audio panel and the full-screen badges.
pub(crate) fn fmt_audio_rate(rate: i32) -> String {
    let label = if rate % 1000 == 0 {
        format!("{} KHZ", rate / 1000)
    } else {
        format!("{:.1} KHZ", rate as f64 / 1000.0)
    };
    theme::hud(label).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plural_handles_zero_one_and_many() {
        assert_eq!(plural(0, "TRACK", "TRACKS"), "0 TRACKS");
        assert_eq!(plural(1, "TRACK", "TRACKS"), "1 TRACK");
        assert_eq!(plural(2, "TRACK", "TRACKS"), "2 TRACKS");
        assert_eq!(tracks(1), "1 TRACK");
        assert_eq!(albums(1), "1 ALBUM");
        assert_eq!(albums(11), "11 ALBUMS");
    }

    #[test]
    fn audio_rate_keeps_one_decimal_only_when_needed() {
        assert_eq!(fmt_audio_rate(44_100), "44.1 KHZ");
        assert_eq!(fmt_audio_rate(48_000), "48 KHZ");
        assert_eq!(fmt_audio_rate(96_000), "96 KHZ");
    }
}
