mod app;
mod artist_art;
mod context_menu;
mod controller;
mod cover_fetch;
mod covers_ui;
mod crossfade;
mod devshot;
mod dialogs;
mod fullscreen;
mod icon_paths;
mod icon_paths_material;
mod icons;
mod library_view;
mod lyrics_fetch;
mod motion;
mod pages;
mod peq_ui;
mod playback;
mod popups;
mod reorder;
mod smooth_scroll;
mod theme;
mod toasts;
mod views;

pub use app::*;

fn main() -> iced::Result {
    app::run()
}
