//! Developer screenshots without input devices: with `RETRO_SHOT=<dir>` and `RETRO_SHOT_STEPS=lib,detail,...`
//! the app walks through the named views a few seconds after the window opens, saves the window's own picture
//! (not the screen) as `<dir>/<n>-<step>.png` for each, and exits. Used to compare the UI against the
//! original app view by view. Run it against a copy of the data folder (`RETRO_APPDIR`).

use std::path::PathBuf;
use std::time::Duration;

use iced::{Task, window};
use rustygrade_core::{ColorSchemePref, UiTheme};

use crate::controller::{ControllerEvent, NoticeKind};
use crate::{App, Message, PlaylistView, Tab};

#[derive(Debug, Clone)]
pub struct Plan {
    dir: PathBuf,
    steps: Vec<String>,
}

impl Plan {
    pub fn from_env() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("RETRO_SHOT")?);
        let steps = std::env::var("RETRO_SHOT_STEPS")
            .unwrap_or_else(|_| "lib,detail,queue,eq,settings,fs".to_owned())
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        let _ = std::fs::create_dir_all(&dir);
        Some(Self { dir, steps })
    }
}

fn after(ms: u64, msg: Message) -> Task<Message> {
    Task::perform(tokio::time::sleep(Duration::from_millis(ms)), move |_| msg)
}

impl App {
    /// Called when the main window has opened.
    pub fn shot_begin(&self) -> Task<Message> {
        if self.shot.is_some() {
            after(6000, Message::ShotStep(0))
        } else {
            Task::none()
        }
    }

    /// Puts the app into the state the step names, then waits for it to be drawn before the picture is taken.
    pub fn shot_step(&mut self, i: usize) -> Task<Message> {
        let Some(plan) = self.shot.clone() else {
            return Task::none();
        };
        let Some(raw) = plan.steps.get(i) else {
            return iced::exit();
        };
        // "name@ms": take the picture ms after the change instead of waiting for it to settle
        let (step, delay) = match raw.split_once('@') {
            Some((n, ms)) => (n.to_owned(), ms.parse().unwrap_or(2200)),
            None => (raw.clone(), 2200),
        };
        let mut tasks: Vec<Task<Message>> = Vec::new();
        let mut go = |m: Message| tasks.push(Task::done(m));
        match step.as_str() {
            "close" => go(Message::SelectTab(self.previous_tab)),
            "lib" => {
                go(Message::GoHome);
                go(Message::OpenLibraryMode(crate::LibraryMode::Albums));
            }
            "tracks" => {
                go(Message::GoHome);
                go(Message::OpenLibraryMode(crate::LibraryMode::Tracks));
            }
            "detail" => {
                if let Some(a) = self.albums.first() {
                    go(Message::SelectAlbum(crate::AlbumKey::from_album(a)));
                }
            }
            "play" => go(Message::PlayAllLibrary),
            "queue" => go(Message::ToggleQueuePanel),
            "pladd" => go(Message::TogglePlaylistAddPanel),
            // The sound popup (output, equalizer quick controls, ReplayGain, crossfade)
            "eq" | "output" => go(Message::ToggleAudioPanel),
            "eqpage" => go(Message::OpenEqualizer),
            "eqband" => go(Message::PeqSelectBand(Some(0))),
            "eqpreset" => {
                go(Message::SetEqEnabled(true));
                go(Message::SelectPeqProfile("V-SHAPE".to_owned()));
            }
            "eqdown" => tasks.push(iced::widget::operation::snap_to(
                iced::widget::Id::new(crate::peq_ui::EQ_PAGE_SCROLL),
                iced::widget::scrollable::RelativeOffset { x: Some(0.0), y: Some(1.0) },
            )),
            "settingsmid" => tasks.push(iced::widget::operation::snap_to(
                iced::widget::Id::new(crate::views::SETTINGS_SCROLL),
                iced::widget::scrollable::RelativeOffset { x: Some(0.0), y: Some(0.8) },
            )),
            "general" => go(Message::SetSettingsSection(crate::SettingsSection::General)),
            "settings" => go(Message::SelectTab(Tab::Settings)),
            "favorites" => go(Message::OpenFavorites),
            "artists" => {
                go(Message::OpenLibraryMode(crate::LibraryMode::Artists));
            }
            "search" => {
                go(Message::FocusSearch);
                go(Message::SearchChanged("ado".to_owned()));
            }
            "artist" => go(Message::OpenArtist("ado".to_owned())),
            // Overlays set straight from here: no close request (it could quit the run) and nothing is confirmed
            "toast" => {
                go(Message::Controller(ControllerEvent::Notice { kind: NoticeKind::Success, text: "SCAN_COMPLETE // 3 NEW".to_owned() }));
                go(Message::Controller(ControllerEvent::Notice { kind: NoticeKind::Error, text: "PLAYBACK_FAILED // file not found".to_owned() }));
                go(Message::Controller(ControllerEvent::ScanProgress { phase: "scanning", scanned: 120, total: 363 }));
            }
            "toastclose" => go(Message::Controller(ControllerEvent::ScanFinished)),
            // Direct (bit-perfect) output shown as active, without taking a card: then `eq` / `output`
            "direct" => go(Message::Controller(ControllerEvent::DirectStatus {
                audio_device: self
                    .devices
                    .iter()
                    .find(|d| d.is_direct)
                    .map_or_else(|| "alsa/hw:CARD=Pro,DEV=0".to_owned(), |d| d.id.clone()),
                bit_perfect_status: "BIT-PERFECT // 44.1 KHZ // 16-BIT // S16_LE".to_owned(),
                bit_perfect_kind: rustygrade_audio::BitPerfectKind::Perfect,
                direct_active: true,
                direct_volume_hint: "VOLUME SETS THE CARD'S OWN PCM CONTROL, THE FILE'S SAMPLES ARE NOT TOUCHED. THE SYSTEM VOLUME REACHES IT THROUGH THE (DIRECT) BRIDGE SINK.".to_owned(),
                audio_path: rustygrade_audio::AudioPath {
                    input: Some(rustygrade_audio::AudioFormat {
                        format: "s16".to_owned(),
                        rate: 44_100,
                        channels: 2,
                    }),
                    output: Some(rustygrade_audio::AudioFormat {
                        format: "s16".to_owned(),
                        rate: 44_100,
                        channels: 2,
                    }),
                },
                pw_bridge_node_id: None,
                direct_mixer_control: Some("PCM".to_owned()),
            })),
            "confirm" => go(Message::Controller(ControllerEvent::MissingTracks { count: 12, roots: Vec::new() })),
            "bgprompt" => self.bg_prompt = true,
            "dismiss" => {
                self.confirm = None;
                self.bg_prompt = false;
                self.sort_menu_open = false;
                self.context_menu = None;
                self.add_music_menu_open = false;
                self.playlist_add_open = false;
                self.playlist_detail_open = false;
                self.smart_draft = None;
                self.tag_draft = None;
                self.tag_status = None;
                self.create_playlist_open = false;
                self.show_shortcuts_modal = false;
                self.end_cover_fetches();
                self.end_lyric_fetches();
                self.lyrics_batch = None;
            }
            "lyricsbatch" => {
                go(Message::SelectTab(Tab::Settings));
                go(Message::OpenLyricsBatchModal);
            }
            "tagalbum" => {
                if let Some(a) = self.albums.first() {
                    go(Message::OpenAlbumTagEditor(crate::AlbumKey::from_album(a)));
                }
            }
            "tagtrack" => {
                if let Some(a) = self.albums.first()
                    && let Some(t) = a.tracks.first()
                {
                    go(Message::OpenTagEditor(t.clone(), a.artist.clone(), a.year));
                }
            }
            "sortmenu" => {
                go(Message::GoHome);
                go(Message::ToggleSortMenu);
            }
            "addmenu" => {
                go(Message::GoHome);
                go(Message::ToggleAddMusicMenu);
            }
            "ctxalbum" => {
                if let Some(a) = self.albums.first() {
                    go(Message::OpenAlbumMenu(crate::AlbumKey::from_album(a), iced::Point::new(320.0, 200.0)));
                }
            }
            "ctxtrack" => {
                if let Some(a) = self.albums.first()
                    && let Some(t) = a.tracks.first()
                {
                    go(Message::OpenTrackMenu {
                        track: t.clone(),
                        album_artist: a.artist.clone(),
                        album_year: a.year,
                        removable_playlist: None,
                        pos: iced::Point::new(500.0, 420.0),
                    });
                }
            }
            "detailmenu" => {
                if let Some(a) = self.albums.first() {
                    go(Message::OpenDetailMenu(
                        crate::pages::DetailCtx::Album(crate::AlbumKey::from_album(a)),
                        iced::Point::new(420.0, 320.0),
                    ));
                }
            }
            "empty" => {
                go(Message::GoHome);
                self.library_albums.clear();
                self.library_tracks.clear();
            }
            // The mini player replaces the main window: put it last, the picture is then of the mini window
            "mini" => go(Message::ToggleMiniPlayer),
            "smart" => go(Message::NewSmartPlaylist),
            // The saved smart list (first one), for row-evaluation/perf shots. `smart` opens the editor.
            "smartpage" => {
                if let Some(sp) = self.collections.smart.as_deref().and_then(|s| s.first()) {
                    go(Message::OpenPlaylistPage(PlaylistView::Smart(sp.id)));
                }
            }
            // Toggles the first track's like, for liked-delta/perf shots.
            "like" => {
                if let Some(t) = self.albums.first().and_then(|a| a.tracks.first()) {
                    go(Message::ToggleLike(t.id.clone()));
                }
            }
            "create" => go(Message::ToggleCreatePlaylist(true)),
            "playlists" => {
                go(Message::OpenPlaylistsOverview);
                go(Message::ToggleCreatePlaylist(false));
            }
            // Smooth wheel scrolling over the main list: notches spaced like a hand on the wheel
            "wheel" | "wheelup" | "flick" => {
                let (count, gap, dir) = match step.as_str() {
                    "wheel" => (3, 40, -1.0),
                    "wheelup" => (3, 40, 1.0),
                    _ => (10, 25, -1.0),
                };
                for n in 0..count {
                    tasks.push(after(n * gap, Message::ShotWheel(dir)));
                }
            }
            "hold" => {}
            // Window widths: the narrowest allowed, and a wide one
            "narrow" | "wide" => {
                if let Some(id) = self.main_window {
                    let size = if step == "narrow" {
                        iced::Size::new(900.0, 700.0)
                    } else {
                        iced::Size::new(1440.0, 880.0)
                    };
                    tasks.push(window::resize(id, size));
                }
            }
            // Hold-and-drag on a playlist / unnumbered album: lift row 1 (after the hold time),
            // move it down two rows, drop it.
            "dragpress" => go(Message::ShotDrag(crate::reorder::dev::Act::Press(1))),
            "dragdown" => {
                for n in 0..6 {
                    tasks.push(after(n * 30, Message::ShotDrag(crate::reorder::dev::Act::Move(18.0))));
                }
            }
            "dragdrop" => go(Message::ShotDrag(crate::reorder::dev::Act::Release)),
            "fetchcover" => go(Message::TagFetchCover),
            "picksecond" => {
                if let Some(f) = self.cover_picker.as_ref().and_then(|p| p.items().nth(1)) {
                    go(Message::CoverPickerSelect(f.cand.thumb_url.clone()));
                }
            }
            "pickuse" => go(Message::CoverPickerUse),
            "pickquery" => {
                go(Message::CoverPickerArtist("Kenshi Yonezu".to_owned()));
                go(Message::CoverPickerAlbum("STRAY SHEEP".to_owned()));
                go(Message::CoverPickerSearch);
            }
            "playlist" => {
                if let Some(p) = self.collections.playlists.first() {
                    go(Message::OpenPlaylistPage(PlaylistView::Custom(p.id)));
                }
            }
            "unnumbered" => {
                let album = self.albums.iter().find(|a| {
                    a.tracks.len() > 2 && self.can_reorder(&crate::pages::DetailCtx::Album(crate::AlbumKey::from_album(a)))
                });
                if let Some(a) = album {
                    go(Message::SelectAlbum(crate::AlbumKey::from_album(a)));
                }
            }
            // A fake pointer for hover transitions: over the first library card's cover, the Back
            // button, the logo, or nowhere.
            "hovercard" => go(Message::ShotHover(Some(iced::Point::new(150.0, 252.0)))),
            "hoverplay" => go(Message::ShotHover(Some(iced::Point::new(300.0, 377.0)))),
            "hoverback" => go(Message::ShotHover(Some(iced::Point::new(60.0, 121.0)))),
            "hoverlogo" => go(Message::ShotHover(Some(iced::Point::new(80.0, 20.0)))),
            "unhover" => go(Message::ShotHover(None)),
            "fs" => go(Message::SelectTab(Tab::NowPlaying)),
            "lyrics" => go(Message::SetFsLyricsTab(true)),
            // Live theme switches (saved to the data copy; RETRO_THEME overrides them)
            "lonetrail" => go(Message::SetUiTheme(UiTheme::Lonetrail)),
            "material" => go(Message::SetUiTheme(UiTheme::Material)),
            "light" => go(Message::SetColorScheme(ColorSchemePref::Light)),
            "dark" => go(Message::SetColorScheme(ColorSchemePref::Dark)),
            "shortcuts" => go(Message::ToggleShortcutsModal),
            other => tracing::warn!(step = other, "unknown RETRO_SHOT step"),
        }
        tasks.push(after(delay, Message::ShotGo(i)));
        Task::batch(tasks)
    }

    pub fn shot_go(&self, i: usize) -> Task<Message> {
        match self.main_window.or(self.mini_window) {
            Some(id) => window::screenshot(id).map(move |s| Message::ShotTaken(i, s)),
            None => after(100, Message::ShotStep(i + 1)),
        }
    }

    pub fn shot_taken(&mut self, i: usize, shot: window::Screenshot) -> Task<Message> {
        if let Some(plan) = &self.shot {
            let name = plan
                .steps
                .get(i)
                .map_or("?", |s| s.split_once('@').map_or(s.as_str(), |(n, _)| n));
            if let Some(img) =
                image::RgbaImage::from_raw(shot.size.width, shot.size.height, shot.rgba.to_vec())
            {
                let _ = img.save(plan.dir.join(format!("{i}-{name}.png")));
            }
        }
        after(600, Message::ShotStep(i + 1))
    }
}
