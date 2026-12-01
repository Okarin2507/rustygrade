//! Semantic color tokens. Views read the active set through [`super::t`] instead of fixed constants,
//! so the whole UI can switch between theme variants at runtime.

use std::cell::Cell;

use iced::Color;

/// Corner radii, smallest to largest. Lonetrail keeps hard edges everywhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Radii {
    pub none: f32,
    /// The small rounding a few icon buttons and toggles use.
    pub xs: f32,
}

/// Every color the UI draws with, by role. The Lonetrail names in the comments are the constants
/// these replaced.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    // Surfaces, darkest first.
    /// Window background (VOID).
    pub background: Color,
    /// Deep panels: player bar, fullscreen chrome (PANEL_DEEP).
    pub surface_deep: Color,
    /// Panels, menus, side sheets (PANEL).
    pub surface: Color,
    /// Cards and rows at rest (CARD).
    pub card: Color,
    /// Raised cards, modals, hovered cards (RAISED).
    pub raised: Color,
    /// Hovered or pressed surfaces (HOVER).
    pub hover: Color,
    /// Mini player disc background.
    pub mini_surface: Color,

    // Lines.
    /// Default border (LINE).
    pub line: Color,
    /// Faint divider (LINE_SOFT).
    pub line_soft: Color,
    /// Emphasised border (BORDER_STRONG).
    pub line_strong: Color,

    // Text, brightest first.
    /// Highest-emphasis text and icons on chrome (`Color::WHITE`).
    pub text_strong: Color,
    /// Body text (TEXT).
    pub text: Color,
    /// Slightly softened body text (TEXT_SOFT).
    pub text_soft: Color,
    /// Light secondary text (TEXT_MUTED_LIGHT).
    pub text_muted_light: Color,
    /// Secondary text (TEXT_DIM).
    pub text_dim: Color,
    /// Hints and placeholders (TEXT_HINT).
    pub text_hint: Color,
    /// Subtle captions (TEXT_SUBTLE).
    pub text_subtle: Color,
    /// Muted labels and disabled text (TEXT_MUTE).
    pub text_mute: Color,
    /// Text on a `text_strong` fill (`Color::BLACK`).
    pub on_strong: Color,
    /// Text and numbers on a saturated role fill (`active`, `warm`, PEQ nodes) (`Color::BLACK`).
    pub on_fill: Color,
    /// Pressed state of a `text`-filled primary button.
    pub text_pressed: Color,

    // Roles.
    /// Selection, focus and "on" outlines (GOLD).
    pub active: Color,
    /// Healthy status, toggles, meters (TEAL).
    pub positive: Color,
    /// Warm brand highlight and the default accent (ORANGE).
    pub warm: Color,
    /// Cool highlight used by the starfield and lyrics (STARLIGHT).
    pub starlight: Color,
    /// Destructive actions and errors (DANGER).
    pub danger: Color,

    // Overlays: used with an alpha via [`super::with_alpha`].
    /// Base of hover/press washes and faint decorative strokes on chrome (white over dark surfaces).
    pub state_layer: Color,
    /// Drop shadows.
    pub shadow: Color,
    /// Modal scrims and dimming layers.
    pub scrim: Color,

    // Content drawn over cover art (full-screen player, page headers). These stay light-on-dark in
    // every theme because the backdrop is the artwork, not a theme surface.
    /// Text and icons over artwork.
    pub on_media: Color,
    /// Softer text and icons over artwork (TEXT).
    pub on_media_soft: Color,
    /// Secondary icons over artwork (TEXT_DIM).
    pub on_media_dim: Color,
    /// Dividers and rails over artwork (LINE_SOFT).
    pub media_line: Color,
    /// Opaque base under the full-screen player before the artwork fades in (VOID).
    pub media_surface: Color,
    /// Dark base the full-screen backdrop is tinted from.
    pub media_base: Color,

    pub radius: Radii,
}

const fn rgb8(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb8(r, g, b)
}

impl Tokens {
    /// The Orbit Terminal "Lonetrail" look: the exact values of the former constants.
    pub const LONETRAIL: Tokens = Tokens {
        background: Color::from_rgb(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0),
        surface_deep: Color::from_rgb(13.0 / 255.0, 13.0 / 255.0, 15.0 / 255.0),
        surface: Color::from_rgb(18.0 / 255.0, 18.0 / 255.0, 18.0 / 255.0),
        card: Color::from_rgb(22.0 / 255.0, 22.0 / 255.0, 24.0 / 255.0),
        raised: Color::from_rgb(26.0 / 255.0, 26.0 / 255.0, 28.0 / 255.0),
        hover: Color::from_rgb(38.0 / 255.0, 38.0 / 255.0, 42.0 / 255.0),
        mini_surface: rgb8(0x14, 0x14, 0x18),

        line: Color::from_rgb(46.0 / 255.0, 46.0 / 255.0, 51.0 / 255.0),
        line_soft: Color::from_rgb(34.0 / 255.0, 34.0 / 255.0, 37.0 / 255.0),
        line_strong: rgb8(0x46, 0x46, 0x4C),

        text_strong: Color::WHITE,
        text: Color::from_rgb(236.0 / 255.0, 233.0 / 255.0, 225.0 / 255.0),
        text_soft: rgb8(0xCF, 0xCC, 0xC4),
        text_muted_light: rgb8(0xA3, 0xA0, 0x99),
        text_dim: Color::from_rgb(142.0 / 255.0, 140.0 / 255.0, 134.0 / 255.0),
        text_hint: rgb8(0x7A, 0x78, 0x72),
        text_subtle: rgb8(0x6B, 0x69, 0x63),
        text_mute: Color::from_rgb(86.0 / 255.0, 85.0 / 255.0, 79.0 / 255.0),
        on_strong: Color::BLACK,
        on_fill: Color::BLACK,
        text_pressed: rgb8(0xD8, 0xD5, 0xCD),

        active: Color::from_rgb(232.0 / 255.0, 192.0 / 255.0, 96.0 / 255.0),
        positive: Color::from_rgb(79.0 / 255.0, 214.0 / 255.0, 190.0 / 255.0),
        warm: Color::from_rgb(1.0, 107.0 / 255.0, 53.0 / 255.0),
        starlight: Color::from_rgb(220.0 / 255.0, 214.0 / 255.0, 242.0 / 255.0),
        danger: Color::from_rgb(224.0 / 255.0, 82.0 / 255.0, 82.0 / 255.0),

        state_layer: Color::WHITE,
        shadow: Color::BLACK,
        scrim: Color::BLACK,

        on_media: Color::WHITE,
        on_media_soft: Color::from_rgb(236.0 / 255.0, 233.0 / 255.0, 225.0 / 255.0),
        on_media_dim: Color::from_rgb(142.0 / 255.0, 140.0 / 255.0, 134.0 / 255.0),
        media_line: Color::from_rgb(34.0 / 255.0, 34.0 / 255.0, 37.0 / 255.0),
        media_surface: Color::from_rgb(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0),
        media_base: Color::from_rgb(0.06, 0.06, 0.08),

        radius: Radii { none: 0.0, xs: 2.0 },
    };
}

thread_local! {
    static CURRENT: Cell<Tokens> = const { Cell::new(Tokens::LONETRAIL) };
}

/// The tokens the UI is currently drawn with.
///
/// `view` and the style closures run on the UI thread, which is the only thread that installs
/// tokens; other threads always see Lonetrail.
pub fn t() -> Tokens {
    CURRENT.with(Cell::get)
}

/// Makes `tokens` the set [`t`] returns on this thread. `App` owns the source of truth and installs
/// it before every `view`/`theme` pass.
pub fn install(tokens: Tokens) {
    CURRENT.with(|c| c.set(tokens));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb8_of(c: Color) -> [u8; 3] {
        let [r, g, b, _] = c.into_rgba8();
        [r, g, b]
    }

    #[test]
    fn lonetrail_keeps_the_orbit_palette() {
        let t = Tokens::LONETRAIL;
        assert_eq!(rgb8_of(t.background), [8, 8, 10]);
        assert_eq!(rgb8_of(t.surface), [18, 18, 18]);
        assert_eq!(rgb8_of(t.active), [232, 192, 96]);
        assert_eq!(rgb8_of(t.positive), [79, 214, 190]);
        assert_eq!(rgb8_of(t.warm), [255, 107, 53]);
        assert_eq!(rgb8_of(t.text), [236, 233, 225]);
        assert_eq!(rgb8_of(t.line_strong), [0x46, 0x46, 0x4C]);
        assert_eq!(t.radius.none, 0.0);
    }

    #[test]
    fn install_replaces_the_current_set_on_this_thread() {
        let mut custom = Tokens::LONETRAIL;
        custom.active = Color::from_rgb(0.0, 0.0, 1.0);
        install(custom);
        assert_eq!(t().active, custom.active);
        install(Tokens::LONETRAIL);
        assert_eq!(t(), Tokens::LONETRAIL);
    }
}
