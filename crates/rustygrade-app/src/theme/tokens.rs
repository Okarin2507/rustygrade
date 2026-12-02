//! Semantic color tokens. Views read the active set through [`super::t`] instead of fixed constants,
//! so the whole UI can switch between theme variants at runtime.

use std::cell::Cell;

use iced::Color;
use rustygrade_core::{CoverPalette, MaterialScheme, material_scheme};

use super::{color_from_rgb8, with_alpha};
use crate::motion::lerp_color;

/// Which component shapes and ornaments are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decor {
    /// HUD labels, hard edges, hexagonal play button, accent stripes.
    Lonetrail,
    /// Material 3 components.
    Material,
}

/// Corner radii by component. Lonetrail keeps hard edges everywhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Radii {
    pub none: f32,
    /// Icon buttons and switches.
    pub icon: f32,
    /// Text fields and drop-downs.
    pub field: f32,
    /// Push buttons and segmented chips.
    pub control: f32,
    /// Small tags, badges and tooltips.
    pub tag: f32,
    /// List rows and menu entries (hover and selection fills).
    pub row: f32,
    /// Cover art.
    pub cover: f32,
    /// Cards, tiles and sections.
    pub card: f32,
    /// Menus and flyouts.
    pub menu: f32,
    /// Side panels and large surfaces.
    pub panel: f32,
    /// Modal dialogs.
    pub dialog: f32,
}

impl Radii {
    pub const LONETRAIL: Radii = Radii {
        none: 0.0,
        icon: 2.0,
        field: 0.0,
        control: 0.0,
        tag: 0.0,
        row: 0.0,
        cover: 0.0,
        card: 0.0,
        menu: 0.0,
        panel: 0.0,
        dialog: 0.0,
    };

    /// `control` and `icon` are larger than any control, so the renderer clamps them to a pill.
    pub const MATERIAL: Radii = Radii {
        none: 0.0,
        icon: 999.0,
        field: 8.0,
        control: 999.0,
        tag: 8.0,
        row: 8.0,
        cover: 8.0,
        card: 12.0,
        menu: 12.0,
        panel: 16.0,
        dialog: 28.0,
    };
}

/// Width of the outline around surfaces (cards, panels, menus, dialogs). Material separates them by
/// tone instead. Outlined controls and fields always keep their own 1 px border.
const LONETRAIL_STROKE: f32 = 1.0;
const MATERIAL_STROKE: f32 = 0.0;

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

    // Accent of the playing cover.
    /// Progress, highlights and links. The cover accent, or Material's primary.
    pub accent: Color,
    /// The cover's ambient glow, over artwork.
    pub glow: Color,

    // Main action (filled button, play button).
    pub primary: Color,
    pub primary_hover: Color,
    pub primary_pressed: Color,
    pub on_primary: Color,

    // Selected chips, toggled buttons and current navigation entries.
    pub active_container: Color,
    pub on_active_container: Color,
    pub active_border: Color,
    /// Selected entry of a drop-down menu.
    pub menu_selected: Color,
    pub on_menu_selected: Color,

    /// Text field and drop-down background.
    pub field: Color,
    /// Header band of a settings section.
    pub section_head: Color,

    // On/off switch.
    pub switch_on: Color,
    pub switch_on_border: Color,
    pub switch_on_handle: Color,
    pub switch_off: Color,
    pub switch_off_border: Color,
    pub switch_off_handle: Color,

    // Roles.
    /// Selection, focus and "on" outlines (GOLD).
    pub active: Color,
    /// Healthy status, toggles, meters (TEAL).
    pub positive: Color,
    /// Warm brand highlight and the default accent (ORANGE).
    pub warm: Color,
    /// Attention without an error: degraded or pending status (GOLD).
    pub caution: Color,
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
    /// [`Self::accent`] over artwork.
    pub media_accent: Color,
    /// Glyphs on a [`Self::media_accent`] fill.
    pub on_media_accent: Color,
    /// [`Self::active`] over artwork.
    pub media_active: Color,
    /// [`Self::caution`] over artwork.
    pub media_caution: Color,
    /// [`Self::positive`] over artwork.
    pub media_positive: Color,

    pub radius: Radii,
    /// Outline width of surfaces.
    pub stroke: f32,
    pub decor: Decor,
    /// Whether background surfaces are dark (the iced base theme follows it).
    pub dark: bool,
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

        accent: rgb8(0xFF, 0x6B, 0x35),
        glow: rgb8(0xD9, 0x56, 0x26),

        primary: Color::from_rgb(236.0 / 255.0, 233.0 / 255.0, 225.0 / 255.0),
        primary_hover: Color::WHITE,
        primary_pressed: rgb8(0xD8, 0xD5, 0xCD),
        on_primary: Color::from_rgb(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0),

        active_container: Color::from_rgba(232.0 / 255.0, 192.0 / 255.0, 96.0 / 255.0, 0.10),
        on_active_container: Color::from_rgb(232.0 / 255.0, 192.0 / 255.0, 96.0 / 255.0),
        active_border: Color::from_rgb(232.0 / 255.0, 192.0 / 255.0, 96.0 / 255.0),
        menu_selected: Color::from_rgb(232.0 / 255.0, 192.0 / 255.0, 96.0 / 255.0),
        on_menu_selected: Color::from_rgb(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0),

        field: Color::from_rgb(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0),
        section_head: Color::from_rgb(34.0 / 255.0, 34.0 / 255.0, 37.0 / 255.0),

        switch_on: Color::from_rgba(79.0 / 255.0, 214.0 / 255.0, 190.0 / 255.0, 0.25),
        switch_on_border: Color::from_rgb(79.0 / 255.0, 214.0 / 255.0, 190.0 / 255.0),
        switch_on_handle: Color::from_rgb(79.0 / 255.0, 214.0 / 255.0, 190.0 / 255.0),
        switch_off: Color::from_rgb(8.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0),
        switch_off_border: Color::from_rgb(46.0 / 255.0, 46.0 / 255.0, 51.0 / 255.0),
        switch_off_handle: Color::from_rgb(86.0 / 255.0, 85.0 / 255.0, 79.0 / 255.0),

        active: Color::from_rgb(232.0 / 255.0, 192.0 / 255.0, 96.0 / 255.0),
        positive: Color::from_rgb(79.0 / 255.0, 214.0 / 255.0, 190.0 / 255.0),
        warm: Color::from_rgb(1.0, 107.0 / 255.0, 53.0 / 255.0),
        caution: Color::from_rgb(232.0 / 255.0, 192.0 / 255.0, 96.0 / 255.0),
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
        media_accent: rgb8(0xFF, 0x6B, 0x35),
        on_media_accent: Color::BLACK,
        media_active: Color::from_rgb(232.0 / 255.0, 192.0 / 255.0, 96.0 / 255.0),
        media_caution: Color::from_rgb(232.0 / 255.0, 192.0 / 255.0, 96.0 / 255.0),
        media_positive: Color::from_rgb(79.0 / 255.0, 214.0 / 255.0, 190.0 / 255.0),

        radius: Radii::LONETRAIL,
        stroke: LONETRAIL_STROKE,
        decor: Decor::Lonetrail,
        dark: true,
    };

    /// Lonetrail with the accent and glow of the playing cover.
    pub fn lonetrail(palette: CoverPalette) -> Tokens {
        let accent = color_from_rgb8(palette.accent);
        Tokens {
            accent,
            media_accent: accent,
            glow: color_from_rgb8(palette.glow),
            ..Tokens::LONETRAIL
        }
    }

    /// Material 3, generated from the cover's accent. Text over artwork keeps light-on-dark colors
    /// and takes its accents from the dark scheme, whichever one the surfaces use.
    pub fn material(palette: CoverPalette, dark: bool) -> Tokens {
        let s = material_scheme(palette.accent, palette.vivid, dark);
        let media = if dark {
            s
        } else {
            material_scheme(palette.accent, palette.vivid, true)
        };
        Self::from_schemes(&s, &media, color_from_rgb8(palette.glow))
    }

    fn from_schemes(s: &MaterialScheme, media: &MaterialScheme, glow: Color) -> Tokens {
        let c = color_from_rgb8;
        let surface = c(s.surface);
        let on_surface = c(s.on_surface);
        let variant = c(s.on_surface_variant);
        let primary = c(s.primary);
        let on_primary = c(s.on_primary);
        // Opaque blends, so text stays the same over any surface it is drawn on.
        let muted = |t: f32| lerp_color(variant, surface, t);
        Tokens {
            background: surface,
            surface_deep: c(s.surface_container_low),
            surface: c(s.surface_container),
            card: c(s.surface_container_low),
            raised: c(s.surface_container_high),
            hover: c(s.surface_container_highest),
            mini_surface: c(s.surface_container_high),

            line: c(s.outline_variant),
            line_soft: lerp_color(c(s.outline_variant), surface, 0.45),
            line_strong: c(s.outline),

            text_strong: on_surface,
            text: on_surface,
            text_soft: on_surface,
            text_muted_light: variant,
            text_dim: variant,
            text_hint: muted(0.08),
            text_subtle: muted(0.12),
            text_mute: muted(0.16),
            on_strong: c(s.inverse_on_surface),
            on_fill: on_primary,

            accent: primary,
            glow,

            primary,
            primary_hover: lerp_color(primary, on_primary, 0.08),
            primary_pressed: lerp_color(primary, on_primary, 0.12),
            on_primary,

            active_container: c(s.secondary_container),
            on_active_container: c(s.on_secondary_container),
            active_border: Color::TRANSPARENT,
            menu_selected: c(s.secondary_container),
            on_menu_selected: c(s.on_secondary_container),

            field: c(s.surface_container_highest),
            section_head: Color::TRANSPARENT,

            switch_on: primary,
            switch_on_border: primary,
            switch_on_handle: on_primary,
            switch_off: c(s.surface_container_highest),
            switch_off_border: c(s.outline),
            switch_off_handle: c(s.outline),

            active: primary,
            positive: primary,
            warm: c(s.tertiary),
            caution: c(s.tertiary),
            starlight: c(s.secondary),
            danger: c(s.error),

            state_layer: on_surface,
            // The shadow alphas are tuned for dark surfaces; a gray one keeps them soft on light.
            shadow: if s.dark { Color::BLACK } else { c(s.outline) },
            scrim: Color::BLACK,

            on_media: Color::WHITE,
            on_media_soft: c(media.on_surface),
            on_media_dim: c(media.on_surface_variant),
            media_line: with_alpha(Color::WHITE, 0.16),
            media_surface: c(media.surface_container_lowest),
            media_base: Tokens::LONETRAIL.media_base,
            media_accent: c(media.primary),
            on_media_accent: c(media.on_primary),
            media_active: c(media.primary),
            media_caution: c(media.tertiary),
            media_positive: c(media.primary),

            radius: Radii::MATERIAL,
            stroke: MATERIAL_STROKE,
            decor: Decor::Material,
            dark: s.dark,
        }
    }

    pub fn is_material(&self) -> bool {
        self.decor == Decor::Material
    }

    /// `material` or `lonetrail`, by the active decoration.
    pub fn pick<T>(&self, lonetrail: T, material: T) -> T {
        match self.decor {
            Decor::Lonetrail => lonetrail,
            Decor::Material => material,
        }
    }
}

macro_rules! color_roles {
    ($($f:ident),+ $(,)?) => {
        impl Tokens {
            /// Colors between `a` and `b`; shapes and decoration are already `b`'s.
            pub fn lerp(a: &Tokens, b: &Tokens, t: f32) -> Tokens {
                Tokens {
                    $($f: lerp_color(a.$f, b.$f, t),)+
                    radius: b.radius,
                    stroke: b.stroke,
                    decor: b.decor,
                    dark: b.dark,
                }
            }
        }
    };
}

color_roles!(
    background, surface_deep, surface, card, raised, hover, mini_surface, line, line_soft,
    line_strong, text_strong, text, text_soft, text_muted_light, text_dim, text_hint, text_subtle,
    text_mute, on_strong, on_fill, accent, glow, primary, primary_hover, primary_pressed,
    on_primary, active_container, on_active_container, active_border, menu_selected,
    on_menu_selected, field, section_head, switch_on, switch_on_border, switch_on_handle,
    switch_off, switch_off_border, switch_off_handle, active, positive, warm, caution, starlight,
    danger, state_layer, shadow, scrim, on_media, on_media_soft, on_media_dim, media_line,
    media_surface, media_base, media_accent, on_media_accent, media_active, media_caution, media_positive,
);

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
    fn lonetrail_takes_only_the_cover_colors_from_the_palette() {
        let pal = CoverPalette {
            accent: [1, 2, 3],
            glow: [4, 5, 6],
            vivid: true,
        };
        let t = Tokens::lonetrail(pal);
        assert_eq!(rgb8_of(t.accent), [1, 2, 3]);
        assert_eq!(rgb8_of(t.glow), [4, 5, 6]);
        assert_eq!(
            Tokens {
                accent: Tokens::LONETRAIL.accent,
                media_accent: Tokens::LONETRAIL.media_accent,
                glow: Tokens::LONETRAIL.glow,
                ..t
            },
            Tokens::LONETRAIL
        );
        assert_eq!(
            Tokens::lonetrail(CoverPalette::ORBIT_DEFAULT),
            Tokens::LONETRAIL
        );
    }

    #[test]
    fn material_text_reads_on_every_surface_it_is_drawn_on() {
        let lum = |c: Color| {
            let l = |v: f32| {
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * l(c.r) + 0.7152 * l(c.g) + 0.0722 * l(c.b)
        };
        let contrast = |a: Color, b: Color| {
            let (a, b) = (lum(a), lum(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for accent in [[0xFF, 0x6B, 0x35], [0x3F, 0x8C, 0xFF], [0x2E, 0xD0, 0x70], [0xE0, 0x40, 0xA0]] {
            for dark in [true, false] {
                let t = Tokens::material(CoverPalette { accent, glow: accent, vivid: true }, dark);
                for bg in [t.background, t.surface_deep, t.surface, t.card, t.raised, t.hover] {
                    for fg in [t.text, t.text_dim, t.text_hint, t.text_subtle, t.text_mute] {
                        let c = contrast(fg, bg);
                        assert!(c >= 4.0, "{accent:?} dark={dark}: {c:.2}");
                    }
                    for fg in [t.accent, t.active, t.positive, t.warm, t.danger, t.starlight] {
                        let c = contrast(fg, bg);
                        assert!(c >= 3.0, "{accent:?} dark={dark}: role {c:.2}");
                    }
                }
                assert!(contrast(t.on_primary, t.primary_pressed) >= 4.5);
                assert!(contrast(t.on_active_container, t.active_container) >= 4.5);
                for fg in [t.accent, t.active, t.positive] {
                    let c = contrast(fg, t.active_container);
                    assert!(c >= 3.0, "{accent:?} dark={dark}: role on container {c:.2}");
                }
                assert!(contrast(t.on_media, t.media_surface) >= 4.5);
            }
        }
    }

    #[test]
    fn lerp_ends_on_both_sides_and_snaps_shapes() {
        let a = Tokens::LONETRAIL;
        let b = Tokens::material(CoverPalette::ORBIT_DEFAULT, false);
        let end = Tokens::lerp(&a, &b, 1.0);
        for (x, y) in [(end.background, b.background), (end.media_positive, b.media_positive)] {
            assert_eq!(rgb8_of(x), rgb8_of(y));
        }
        let start = Tokens::lerp(&a, &b, 0.0);
        assert_eq!(start.background, a.background);
        assert_eq!(start.media_positive, a.media_positive);
        assert_eq!(start.radius, b.radius);
        assert_eq!(start.decor, Decor::Material);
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
