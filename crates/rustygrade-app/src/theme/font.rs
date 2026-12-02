//! Typeface per theme. The default family is process-wide in iced, so a theme switch re-points the
//! generic sans-serif family instead of naming a font on every text widget.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use iced::Font;
use iced::advanced::graphics::text::{cosmic_text::fontdb, font_system};
use iced::font::{Family, Weight};

use super::{Decor, t};

const ROBOTO: [&[u8]; 3] = [
    include_bytes!("../../../../assets/fonts/Roboto-Regular.ttf"),
    include_bytes!("../../../../assets/fonts/Roboto-Medium.ttf"),
    include_bytes!("../../../../assets/fonts/Roboto-Bold.ttf"),
];

thread_local! {
    /// The system's own sans-serif family, saved when Material first replaces it.
    static SYSTEM_FAMILY: RefCell<Option<String>> = const { RefCell::new(None) };
    static APPLIED: Cell<Decor> = const { Cell::new(Decor::Lonetrail) };
}

/// Emphasised text: Material's medium weight, or bold.
pub fn bold() -> Font {
    Font {
        weight: t().pick(Weight::Bold, Weight::Medium),
        ..Font::DEFAULT
    }
}

/// The theme's typeface by name, for canvas text: iced caches that by font and would keep showing the
/// glyphs of the family sans-serif meant when they were first drawn.
pub fn canvas_font(weight: Weight) -> Font {
    Font {
        family: t().pick(Family::SansSerif, Family::Name("Roboto")),
        weight,
        ..Font::DEFAULT
    }
}

/// Points the sans-serif family at the theme's typeface (Roboto for Material, the system's for
/// Lonetrail) and has every laid-out text shaped again.
pub fn sync_family(decor: Decor) {
    if APPLIED.replace(decor) == decor {
        return;
    }
    SYSTEM_FAMILY.with_borrow_mut(|saved| {
        let Ok(mut fonts) = font_system().write() else {
            return;
        };
        let db = fonts.raw().db_mut();
        let family = match decor {
            Decor::Material => {
                if saved.is_none() {
                    *saved = Some(db.family_name(&fontdb::Family::SansSerif).to_owned());
                    for bytes in ROBOTO {
                        db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(bytes)));
                    }
                }
                "Roboto".to_owned()
            }
            Decor::Lonetrail => saved.clone().unwrap_or_default(),
        };
        db.set_sans_serif_family(family);
        // Loading a font bumps the font system's version, which is how paragraphs learn that they have
        // to be shaped again. The duplicate face it adds is dropped at once.
        let known: HashSet<fontdb::ID> = fonts.raw().db().faces().map(|f| f.id).collect();
        fonts.load_font(Cow::Owned(ROBOTO[0].to_vec()));
        let db = fonts.raw().db_mut();
        let added: Vec<fontdb::ID> = db
            .faces()
            .map(|f| f.id)
            .filter(|id| !known.contains(id))
            .collect();
        for id in added {
            db.remove_face(id);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_uses_the_bundled_typeface_and_lonetrail_restores_the_system_one() {
        let family = || {
            let mut f = font_system().write().unwrap();
            let db = f.raw().db_mut();
            let name = db.family_name(&fontdb::Family::SansSerif).to_owned();
            let faces = db
                .faces()
                .filter(|face| face.families.iter().any(|(n, _)| n == "Roboto"))
                .count();
            (name, faces, f.version())
        };
        let (system, _, v0) = family();
        sync_family(Decor::Lonetrail);
        assert_eq!(family().2, v0);

        sync_family(Decor::Material);
        let (name, faces, v1) = family();
        assert_eq!(name, "Roboto");
        assert!(faces >= 3);
        assert_ne!(v1, v0);

        // A cover change re-applies the same theme: no font work.
        sync_family(Decor::Material);
        assert_eq!(family().2, v1);

        sync_family(Decor::Lonetrail);
        assert_eq!(family().0, system);
        sync_family(Decor::Material);
        assert_eq!(family().1, faces, "switching must not pile up faces");
        sync_family(Decor::Lonetrail);
    }
}
