//! SVG icons: Lucide, from the same path data as the original app (icon_paths.rs), or Material Symbols
//! (icon_paths_material.rs) under the same names in the Material theme.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::widget::svg;
use iced::{Color, Element, Length};

use crate::icon_paths::ICONS;
use crate::icon_paths_material::ICONS as MATERIAL_ICONS;
use crate::theme;

thread_local! {
    static CACHE: RefCell<HashMap<(&'static str, bool), svg::Handle>> = RefCell::new(HashMap::new());
    static HEX_CACHE: RefCell<[Option<svg::Handle>; 4]> = const { RefCell::new([None, None, None, None]) };
    static CARD_PLAY_CACHE: RefCell<[Option<svg::Handle>; 2]> = const { RefCell::new([None, None]) };
}

/// Icons the original draws as solid shapes rather than outlines.
fn is_filled(name: &str) -> bool {
    matches!(
        name,
        "play" | "pause" | "skipback" | "skipforward" | "note" | "heartfilled"
    )
}

pub(crate) fn handle(name: &str) -> svg::Handle {
    let material = theme::t().is_material();
    let set = if material { MATERIAL_ICONS } else { ICONS };
    let &(key, d) = set.iter().find(|(n, _)| *n == name).unwrap_or(&("", ""));
    let filled = is_filled(key);
    CACHE.with(|c| {
        c.borrow_mut()
            .entry((key, material))
            .or_insert_with(|| {
                if material {
                    let doc = format!(
                        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 -960 960 960\" fill=\"white\">\
                         <path d=\"{d}\"/></svg>"
                    );
                    return svg::Handle::from_memory(doc.into_bytes());
                }
                let fill = if filled { "white" } else { "none" };
                let doc = format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" fill=\"{fill}\" stroke=\"white\" \
                     stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"><path d=\"{d}\"/></svg>"
                );
                svg::Handle::from_memory(doc.into_bytes())
            })
            .clone()
    })
}

/// An icon of the given name (lowercase, without the `Ic` prefix), `size` px square, tinted `color`.
pub fn icon<'a, M: 'a>(name: &str, size: f32, color: Color) -> Element<'a, M> {
    svg(handle(name))
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_t, _s| svg::Style { color: Some(color) })
        .into()
}

/// The hexagon of the transport button (`ShapeHex` of the original) with a play or pause glyph:
/// off-white, or white while hovered.
pub(crate) fn hex_play_handle(playing: bool, hovered: bool) -> svg::Handle {
    let slot = usize::from(playing) * 2 + usize::from(hovered);
    HEX_CACHE.with(|c| {
        let mut arr = c.borrow_mut();
        arr[slot]
            .get_or_insert_with(|| {
                let hex = "M16,0 L48,0 L64,28 L48,56 L16,56 L0,28 Z";
                let glyph = if playing {
                    "M24,17 H30 V39 H24 Z M34,17 H40 V39 H34 Z"
                } else {
                    "M26,16 L44,28 L26,40 Z"
                };
                let fill = if hovered { "#FFFFFF" } else { "#ECE9E1" };
                let doc = format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 64 56\"><path d=\"{hex}\" fill=\"{fill}\"/>\
                     <path d=\"{glyph}\" fill=\"#08080A\" stroke=\"#08080A\" stroke-width=\"2\" stroke-linejoin=\"round\"/></svg>"
                );
                svg::Handle::from_memory(doc.into_bytes())
            })
            .clone()
    })
}

/// The hexagonal play/pause button of the transport bar: an off-white hexagon with a dark glyph
/// that turns white on hover (inside a [`crate::motion::hover_scope`]) without changing size.
pub fn hex_play<'a, M: Clone + 'a>(playing: bool, width: f32) -> Element<'a, M> {
    crate::motion::hex(playing, width, false)
}

/// [`hex_play`] over artwork (the full-screen player), colored to read on a dark backdrop.
pub fn hex_play_media<'a, M: Clone + 'a>(playing: bool, width: f32) -> Element<'a, M> {
    crate::motion::hex(playing, width, true)
}

/// The 40 px play button of an album card (`ShapeCardPlay` of the original: a square with two cut
/// corners), off-white or white while hovered, with a black play glyph.
pub(crate) fn card_play_handle(hovered: bool) -> svg::Handle {
    let slot = usize::from(hovered);
    CARD_PLAY_CACHE.with(|c| {
        let mut arr = c.borrow_mut();
        arr[slot]
            .get_or_insert_with(|| {
                let shape = "M8,0 L40,0 L40,32 L32,40 L0,40 L0,8 Z";
                let play = ICONS.iter().find(|(n, _)| *n == "play").map_or("", |(_, d)| *d);
                let fill = if hovered { "#FFFFFF" } else { "#ECE9E1" };
                let doc = format!(
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 40 40\"><path d=\"{shape}\" fill=\"{fill}\"/>\
                     <g transform=\"translate(12,10) scale(0.8333)\"><path d=\"{play}\" fill=\"#000000\" stroke=\"#000000\" \
                     stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/></g></svg>"
                );
                svg::Handle::from_memory(doc.into_bytes())
            })
            .clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_icon_sets_have_the_same_names() {
        let names = |set: &[(&'static str, &str)]| {
            let mut v: Vec<&str> = set.iter().map(|(n, _)| *n).collect();
            v.sort_unstable();
            v
        };
        assert_eq!(names(ICONS), names(MATERIAL_ICONS));
    }
}
