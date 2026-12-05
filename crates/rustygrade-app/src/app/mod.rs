mod controller_events;
mod detail_cache;
mod library_snapshot;
mod liked;
pub mod message;
pub(crate) mod search;
mod shortcuts;
pub mod types;
mod update_collections;
mod update_playback;
mod update_settings;
mod update_tags;
mod window;

pub use message::Message;
pub use types::*;
pub(crate) use detail_cache::DetailRows;
pub(crate) use detail_cache::SmartRows;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use iced::futures::{SinkExt, Stream};
use iced::widget::{Id, operation};
use iced::{Element, Size, Subscription, Task, Theme, event};
use rustygrade_audio::{AudioPath, BitPerfectKind};
use rustygrade_core::{
    Album, AppSettings, ArtistSummary, CollectionsData, ColorSchemePref, CoverPalette, CoverPaths,
    LyricsDoc, PlayStats, Track, UiTheme,
};
use rustygrade_linux::{
    DiscordRpcStatus, GraphicsPolicyReport, PowerProfile, RenderTier, SingleInstance,
    SingleInstanceOutcome, apply_startup_graphics_policy,
};
use tokio::sync::mpsc;

use crate::context_menu;
use crate::controller::{
    ControllerCommand, ControllerEvent, DeviceOption, PlaybackTickMode, StartupContext,
    run_coordinator,
};
use crate::cover_fetch;
use crate::covers_ui::CoverCache;
use crate::devshot;
use crate::dialogs;
use crate::fullscreen;
use crate::library_view::LibrarySort;
use crate::lyrics_fetch;
use crate::motion;
use crate::pages;
use crate::playback::RepeatMode;
use crate::theme::{self, ThemeAnimator};
use crate::toasts;
use crate::views;

use window::{normalize_open_arg, open_main_window};

pub(super) struct BootstrapHandoff {
    pub cmd_rx: mpsc::UnboundedReceiver<ControllerCommand>,
    pub startup: StartupContext,
}

static BOOTSTRAP_HANDOFF: OnceLock<Mutex<Option<BootstrapHandoff>>> = OnceLock::new();
/// Incremented on every presented frame of the main window (`window::Event::RedrawRequested`),
/// used to detect when a Wayland compositor suspends frame callbacks on another workspace.
static PRESENT_SEQ: AtomicU64 = AtomicU64::new(0);
/// Armed only while `App` has paused ticks due to compositor suspension, so the very next
/// main-window `RedrawRequested` wakes `App` once.
static WAKE_ON_PRESENT: AtomicBool = AtomicBool::new(false);
static MAIN_WINDOW_ID: Mutex<Option<iced::window::Id>> = Mutex::new(None);
/// Spacing of the fallback tick that runs beside the frame-paced animation tick.
const ANIM_TICK_FALLBACK: Duration = Duration::from_millis(100);
static INITIAL_CONFIG: OnceLock<Mutex<Option<InitialAppConfig>>> = OnceLock::new();

pub(super) fn set_main_window_id(id: Option<iced::window::Id>) {
    if let Ok(mut slot) = MAIN_WINDOW_ID.lock() {
        *slot = id;
    }
}

pub(super) fn batch_tasks<T: 'static>(mut tasks: Vec<Task<T>>) -> Task<T> {
    match tasks.len() {
        0 => Task::none(),
        1 => tasks.pop().unwrap_or_else(Task::none),
        _ => Task::batch(tasks),
    }
}

/// Starts the Iced desktop daemon and coordinator background loop.
pub fn run() -> iced::Result {
    // Before any thread exists, so every thread shares the capped arenas.
    let arenas_capped = rustygrade_linux::limit_malloc_arenas();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    tracing::debug!(arenas_capped, "malloc arena limit");

    // A panic is written to native-error.log (as the original's fatal errors), then reported as usual.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        rustygrade_core::error_log::write("fatal", &info.to_string());
        default_hook(info);
    }));

    let args: Vec<String> = std::env::args().collect();
    let skip_single_instance = args.iter().any(|a| a == "--no-single-instance");
    let open_args: Vec<String> = args
        .iter()
        .skip(1)
        .filter(|a| !a.starts_with("--") && !a.trim().is_empty())
        .map(|a| normalize_open_arg(a))
        .collect();

    let settings = AppSettings::load();
    // SAFETY: called on the main thread at startup before SingleInstance, Tokio, or Iced threads spawn.
    let graphics_report = unsafe { apply_startup_graphics_policy(&settings) };

    let _single_guard;
    let single_instance_rx = if !skip_single_instance {
        match SingleInstance::acquire(&CoverPaths::app_dir(), &open_args) {
            Ok(SingleInstanceOutcome::SecondaryNotified) => {
                return Ok(());
            }
            Ok(SingleInstanceOutcome::Primary(guard, rx)) => {
                _single_guard = Some(guard);
                Some(rx)
            }
            Err(_) => {
                _single_guard = None;
                None
            }
        }
    } else {
        _single_guard = None;
        None
    };

    // Only the primary instance owns the temp files of cover fetches.
    if _single_guard.is_some() {
        std::thread::spawn(cover_fetch::sweep);
    }

    let initial_vol = settings.volume.clamp(0.0, 1.0);
    let initial_device = settings.audio_device.clone();
    let initial_tier = RenderTier::resolve(PowerProfile::Unknown);

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let handoff = BootstrapHandoff {
        cmd_rx,
        startup: StartupContext {
            settings: settings.clone(),
            single_instance_rx,
            open_uris: open_args,
        },
    };
    let _ = BOOTSTRAP_HANDOFF.set(Mutex::new(Some(handoff)));

    // Read before the first frame, so a light desktop does not flash dark at startup.
    let system_dark = if settings.ui_theme == UiTheme::Material
        && settings.color_scheme == ColorSchemePref::System
    {
        rustygrade_linux::portal::prefers_dark_blocking(Duration::from_millis(250)).unwrap_or(true)
    } else {
        true
    };

    let app_init = InitialAppConfig {
        system_dark,
        cmd_tx,
        settings,
        graphics_report,
        initial_vol,
        initial_device,
        initial_tier,
    };
    let _ = INITIAL_CONFIG.set(Mutex::new(Some(app_init)));

    // Avoid allocating a full-window 4x MSAA render target in i915 shmem; quads/borders, text,
    // SVGs, and album covers do not go through the MSAA triangle blit.
    let result = iced::daemon(App::boot, App::update, App::view)
        .title(App::title)
        .subscription(App::subscription)
        .theme(App::theme)
        .antialiasing(false)
        .executor::<CappedRuntime>()
        .run();
    // There is no CPU renderer to fall back to: say why the window could not open.
    if let Err(iced::Error::GraphicsCreationFailed(err)) = &result {
        let msg = format!(
            "No usable GPU to draw on ({err}). Rustygrade renders with wgpu (Vulkan or OpenGL) only: \
             check the graphics driver, or try WGPU_BACKEND=gl."
        );
        tracing::error!("{msg}");
        rustygrade_core::error_log::write("fatal", &msg);
    }
    result
}

/// iced's tokio executor with a few worker threads instead of one per CPU: the controller and
/// the UI streams need little, and blocking work goes to `spawn_blocking` (pool left as is).
/// Bounded shutdown ensures a wedged C-library blocking call (ALSA/PipeWire/libmpv) can never
/// keep the process alive after the UI exits.
struct CappedRuntime(Option<tokio::runtime::Runtime>);

impl CappedRuntime {
    fn rt(&self) -> &tokio::runtime::Runtime {
        self.0
            .as_ref()
            .expect("CappedRuntime accessed after drop")
    }
}

impl Drop for CappedRuntime {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

impl iced::Executor for CappedRuntime {
    fn new() -> Result<Self, iced::futures::io::Error> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .thread_name("rustygrade-rt")
            .enable_all()
            .build()
            .map(|rt| Self(Some(rt)))
    }

    #[allow(clippy::let_underscore_future)]
    fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) {
        let _ = self.rt().spawn(future);
    }

    fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.rt().enter();
        f()
    }

    fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
        self.rt().block_on(future)
    }
}

struct InitialAppConfig {
    cmd_tx: mpsc::UnboundedSender<ControllerCommand>,
    settings: AppSettings,
    graphics_report: GraphicsPolicyReport,
    initial_vol: f64,
    initial_device: String,
    initial_tier: RenderTier,
    system_dark: bool,
}

pub struct App {
    pub cmd_tx: mpsc::UnboundedSender<ControllerCommand>,
    pub main_window: Option<iced::window::Id>,
    pub mini_window: Option<iced::window::Id>,
    pub main_window_focused: bool,
    pub main_window_minimized: bool,
    pub window_visible: bool,
    pub(crate) playback_tick_mode: PlaybackTickMode,
    pub(crate) watchdog: PresentWatchdog,
    pub shutting_down: bool,
    pub active_tab: Tab,
    pub previous_tab: Tab,
    pub library_mode: LibraryMode,
    pub album_detail_open: bool,
    pub search_query: String,
    pub search_input_id: Id,
    pub library_sort: LibrarySort,
    pub graphics_report: GraphicsPolicyReport,
    pub settings: AppSettings,
    pub power_profile: PowerProfile,
    pub render_tier: RenderTier,
    pub covers: CoverCache,
    /// The tokens the UI is drawn with; [`theme::t`] mirrors `theme_anim.current` while drawing.
    pub theme_anim: ThemeAnimator,
    pub iced_theme: Theme,
    /// Palette of the playing cover (Orbit's when there is none).
    pub cover_palette: CoverPalette,
    /// The desktop's light/dark preference; dark until the portal says otherwise.
    pub system_dark: bool,
    /// `RETRO_THEME`: forces a theme for screenshots, over the settings.
    pub theme_override: Option<(UiTheme, bool)>,
    /// Monotonic animation phase; speed is integrated per frame so play/pause never jumps.
    pub anim_phase: f64,
    /// Mini-player was moved since the last `push_settings()`.
    pub mini_pos_dirty: bool,
    pub last_frame_at: Option<Instant>,
    pub hovered_files: usize,
    pub artist_detail_open: bool,
    pub playlist_detail_open: bool,
    pub search_tab: SearchTab,
    /// Indices `(album_idx, track_idx)` into `self.albums` for matching search tracks.
    pub(crate) search_tracks: Vec<(usize, usize)>,
    pub search_playlists: Vec<(PlaylistView, String, usize)>,
    pub create_playlist_open: bool,
    /// Player-bar popups: quick-add to playlist, the queue, and the sound popup.
    pub playlist_add_open: bool,
    pub queue_open: bool,
    pub audio_open: bool,
    /// Which page of Settings shows.
    pub settings_section: SettingsSection,
    /// Full-screen player reveal state and decoded backdrop/cover textures.
    pub fs_anim: Option<fullscreen::FsAnim>,
    pub fs_cover: Option<(String, iced::widget::image::Handle)>,
    pub fs_blur: Option<(String, iced::widget::image::Handle)>,
    pub fs_lyrics_tab: bool,
    pub(crate) fs_last_lyric: Option<usize>,
    pub(crate) fs_lyric_prev: Option<usize>,
    pub(crate) fs_lyric_step_at: Option<Instant>,
    pub lyrics_scroll_id: Id,
    pub(crate) detail_tint: Option<iced::Color>,
    pub(crate) detail_tint_at: Option<Instant>,
    pub(crate) tint_cache: HashMap<String, iced::Color>,
    pub(crate) fs_blur_prev: Option<iced::widget::image::Handle>,
    pub(crate) fs_blur_at: Option<Instant>,
    pub(crate) lyrics_vp: Option<(f32, f32, f32)>,
    pub(crate) lyric_anim: Option<(f32, f32, Instant)>,
    /// Developer screenshot run (`RETRO_SHOT`), see `devshot.rs`.
    pub(crate) shot: Option<devshot::Plan>,
    pub(crate) shot_started: bool,
    pub(crate) dropped_files: Vec<PathBuf>,
    pub show_shortcuts_modal: bool,
    pub albums: Arc<[Album]>,
    pub artists: Arc<[ArtistSummary]>,
    /// Bumped by every mirror refresh; detail/search caches compare their snapshot against these.
    pub(crate) library_version: u64,
    /// Latest background library-view snapshot; older results are dropped.
    pub(crate) library_view_gen: u64,
    /// The albums changed but the snapshot with the derived mirrors has not landed yet.
    pub(crate) library_view_swap: bool,
    /// Latest background smart-count job; older results are dropped.
    pub(crate) smart_counts_gen: u64,
    pub(crate) collections_version: u64,
    /// `(collections_version, track id, in some playlist)` for the player bar's add-to-playlist
    /// icon, so `view` doesn't walk every playlist on each rebuild.
    pub(crate) in_playlist_memo: std::cell::RefCell<Option<(u64, String, bool)>>,
    /// Artist pictures fetched online for the Artists tab (`artist_art.rs`).
    pub(crate) artist_art: crate::artist_art::ArtistArt,
    pub(crate) stats_version: u64,
    /// O(1) album/artist lookups (first match wins, like the old linear `find_*`).
    pub(crate) album_index: HashMap<AlbumKey, usize>,
    pub(crate) artist_index: HashMap<String, usize>,
    /// Track list of the detail page on screen, resolved once per library/collections/stats change.
    pub(crate) detail_cache: Option<DetailCache>,
    /// Whether any smart playlist rule reads play stats / likes (rebuilt with the collections).
    pub(crate) smart_uses_stats: bool,
    pub(crate) smart_uses_liked: bool,
    /// A smart refresh caused by `StatsUpdated` is waiting for the debounce message.
    pub(crate) stats_debounce: Option<Instant>,
    /// Folded search index, built off-thread while the Search tab is shown (dropped on leave).
    pub(crate) search_index: Option<Arc<search::SearchIndex>>,
    pub(crate) search_index_building: Option<u64>,
    pub(crate) search_index_failed: Option<u64>,
    /// The library browse order (every album / track / artist, never filtered by search).
    pub library_albums: Vec<usize>,
    pub library_tracks: Vec<(u32, u32)>,
    pub library_artists: Vec<usize>,
    pub deleting_albums: bool,
    pub context_menu: Option<context_menu::ContextMenu>,
    pub add_music_menu_open: bool,
    pub smart_counts: HashMap<i64, usize>,
    pub(crate) last_titlebar_press: Option<Instant>,
    pub mini_hovered: bool,
    pub mini_marquee_phase: f32,
    pub lib_scroll_y: f32,
    /// Unquantized grid offset and the grid scrollable's id, to put the grid back after a detail page.
    pub lib_scroll_raw: f32,
    pub lib_scroll_id: Id,
    pub detail_scroll_id: Id,
    /// The row being dragged on a detail page: its page, index, and the page's track ids when lifted.
    pub reorder_lift: Option<(pages::DetailCtx, usize, Vec<String>)>,
    /// Offset to put the grid back to; scroll reports are ignored until then.
    pub lib_restore: Option<f32>,
    pub detail_scroll_y: f32,
    /// SEARCH results.
    pub search_albums: Vec<usize>,
    pub search_artists: Vec<usize>,
    pub(crate) search_gen: u64,
    /// Play stats reached the library order once (they may arrive after the library).
    pub(crate) stats_seen: bool,
    /// A smart-count build was skipped because the startup `StatsUpdated` had not arrived yet;
    /// one request is issued when it does.
    pub(crate) smart_counts_deferred: bool,
    pub toasts: toasts::Toasts,
    pub scan: Option<toasts::ScanState>,
    pub confirm: Option<dialogs::ConfirmDialog>,
    pub bg_prompt: bool,
    pub bg_remember: bool,
    pub sort_menu_open: bool,
    pub backup_import_replace: bool,
    /// Main window size, for the grid columns and the queue popup height.
    pub window_size: Size,
    /// The page whose cover color was last asked for, and the track whose backdrop was last blurred.
    pub(crate) tint_for: Option<String>,
    pub(crate) fs_blur_tried: Option<String>,
    pub(crate) fs_blur_gen: u64,
    /// Detail pages opened from a detail page, for BACK (at most 30), and where the first one opened from.
    pub(crate) page_stack: Vec<pages::Page>,
    pub(crate) view_before_detail: Tab,
    pub create_input_id: Id,
    pub queue_hand_len: usize,
    pub track_map: HashMap<String, (usize, usize)>,
    pub liked_set: Arc<HashSet<String>>,
    pub(crate) smart_rows: SmartRows,
    pub collections: CollectionsData,
    pub stats: Arc<PlayStats>,
    pub selected_album: Option<AlbumKey>,
    pub selected_artist: Option<String>,
    pub queue_tracks: Arc<Vec<Track>>,
    pub queue_index: Option<usize>,
    pub shuffle: bool,
    pub repeat_mode: RepeatMode,
    pub current_track: Option<Track>,
    pub lyrics: Option<LyricsDoc>,
    pub is_playing: bool,
    pub position_s: f64,
    pub duration_s: f64,
    pub seeking_pos: Option<f64>,
    pub volume: f64,
    pub dragging_volume: Option<f64>,
    pub last_volume_emit: Option<Instant>,
    pub muted: bool,
    pub tray_available: bool,
    pub rsgain_version: Option<String>,
    pub devices: Vec<DeviceOption>,
    pub audio_device: String,
    pub bit_perfect_status: String,
    pub bit_perfect_kind: BitPerfectKind,
    /// Direct (bit-perfect) output is playing to the card: EQ, ReplayGain, crossfade bypassed.
    pub direct_active: bool,
    pub direct_volume_hint: String,
    pub audio_path: AudioPath,
    pub pw_bridge_node_id: Option<u32>,
    pub direct_mixer_control: Option<String>,
    pub peq_ui: PeqUiState,
    pub playlist_view: PlaylistView,
    pub new_playlist_name: String,
    pub rename_playlist_buf: String,
    pub renaming_playlist: Option<i64>,
    pub rename_playlist_input_id: iced::widget::Id,
    pub smart_draft: Option<SmartDraft>,
    pub remote_import: Option<types::RemoteImportModal>,
    pub remote_import_seq: u64,
    pub tag_draft: Option<TagDraft>,
    pub tag_status: Option<Result<String, String>>,
    /// Request number of the latest cover lookup and the flag that cancels it.
    pub cover_fetch_seq: u64,
    pub cover_fetch_cancel: Option<Arc<AtomicBool>>,
    /// Latest tag-editor preview read; older blocking reads are dropped.
    pub(crate) cover_preview_gen: u64,
    /// Latest external playlist-cover sniff job; older completions are dropped.
    pub(crate) playlist_cover_sniff_gen: u64,
    /// Cover files fetched for the open editor, deleted when it closes or saves.
    pub fetched_covers: Vec<PathBuf>,
    /// FETCH ONLINE's picker, over the tag editor.
    pub cover_picker: Option<cover_fetch::Picker>,
    pub lyric_fetch_seq: u64,
    pub lyric_fetch_cancel: Option<Arc<AtomicBool>>,
    /// FETCH LYRICS picker over the single-track tag editor.
    pub lyric_picker: Option<lyrics_fetch::LyricPicker>,
    /// Batch lyrics fetcher modal opened from LIBRARY_SOURCES.
    pub lyrics_batch: Option<lyrics_fetch::LyricsBatchState>,
    pub lyrics_batch_seq: u64,
    pub artwork_keys_visible: bool,
    pub(crate) artwork_keys_dirty: bool,
    artwork_keys_gen: u64,
    pub discord_rpc_status: DiscordRpcStatus,
}

impl App {
    fn boot() -> (Self, Task<Message>) {
        let cfg = INITIAL_CONFIG
            .get()
            .and_then(|m| m.lock().ok())
            .and_then(|mut g| g.take())
            .expect("initial app config missing");

        let (main_id, open_task) = open_main_window();
        set_main_window_id(Some(main_id));
        let sort = LibrarySort::from_key(&cfg.settings.library_sort);
        let lib_mode = match cfg.settings.library_view.as_str() {
            "tracks" => LibraryMode::Tracks,
            "artists" => LibraryMode::Artists,
            _ => LibraryMode::Albums,
        };

        let cover_palette = CoverPalette::ORBIT_DEFAULT;
        let theme_override = theme::env_override();
        let tokens = theme::resolve(&cfg.settings, theme_override, cfg.system_dark, cover_palette);
        theme::sync_family(tokens.decor);
        let theme_anim = ThemeAnimator::new(tokens);
        let iced_theme = theme::iced_theme(&tokens);

        let mut state = Self {
            cmd_tx: cfg.cmd_tx,
            main_window: Some(main_id),
            mini_window: None,
            main_window_focused: true,
            main_window_minimized: false,
            window_visible: true,
            playback_tick_mode: PlaybackTickMode::Active,
            watchdog: PresentWatchdog::default(),
            shutting_down: false,
            active_tab: Tab::Library,
            previous_tab: Tab::Library,
            library_mode: lib_mode,
            album_detail_open: false,
            search_query: String::new(),
            search_input_id: Id::new("library-search"),
            library_sort: sort,
            graphics_report: cfg.graphics_report,
            settings: cfg.settings,
            power_profile: PowerProfile::Unknown,
            render_tier: cfg.initial_tier,
            covers: CoverCache::default(),
            theme_anim,
            iced_theme,
            cover_palette,
            system_dark: cfg.system_dark,
            theme_override,
            anim_phase: 0.0,
            mini_pos_dirty: false,
            last_frame_at: None,
            hovered_files: 0,
            artist_detail_open: false,
            playlist_detail_open: false,
            search_tab: SearchTab::All,
            search_tracks: Vec::new(),
            search_playlists: Vec::new(),
            create_playlist_open: false,
            playlist_add_open: false,
            queue_open: false,
            audio_open: false,
            settings_section: SettingsSection::General,
            fs_anim: None,
            fs_cover: None,
            fs_blur: None,
            fs_lyrics_tab: false,
            fs_last_lyric: None,
            fs_lyric_prev: None,
            fs_lyric_step_at: None,
            lyrics_scroll_id: Id::unique(),
            detail_tint: None,
            detail_tint_at: None,
            tint_cache: HashMap::new(),
            fs_blur_prev: None,
            fs_blur_at: None,
            lyrics_vp: None,
            lyric_anim: None,
            shot: devshot::Plan::from_env(),
            shot_started: false,
            dropped_files: Vec::new(),
            show_shortcuts_modal: false,
            albums: Arc::from(Vec::new()),
            artists: Arc::default(),
            library_version: 0,
            library_view_gen: 0,
            library_view_swap: false,
            smart_counts_gen: 0,
            collections_version: 0,
            in_playlist_memo: std::cell::RefCell::new(None),
            artist_art: Default::default(),
            stats_version: 0,
            album_index: HashMap::new(),
            artist_index: HashMap::new(),
            detail_cache: None,
            smart_uses_stats: false,
            smart_uses_liked: false,
            stats_debounce: None,
            search_index: None,
            search_index_building: None,
            search_index_failed: None,
            library_albums: Vec::new(),
            library_tracks: Vec::new(),
            library_artists: Vec::new(),
            deleting_albums: false,
            context_menu: None,
            add_music_menu_open: false,
            smart_counts: HashMap::new(),
            last_titlebar_press: None,
            mini_hovered: false,
            mini_marquee_phase: 0.0,
            lib_scroll_y: 0.0,
            lib_scroll_raw: 0.0,
            lib_scroll_id: Id::unique(),
            detail_scroll_id: Id::unique(),
            reorder_lift: None,
            lib_restore: None,
            detail_scroll_y: 0.0,
            search_albums: Vec::new(),
            search_artists: Vec::new(),
            search_gen: 0,
            stats_seen: false,
            smart_counts_deferred: false,
            toasts: toasts::Toasts::default(),
            scan: None,
            confirm: None,
            bg_prompt: false,
            bg_remember: false,
            sort_menu_open: false,
            backup_import_replace: false,
            window_size: Size::new(1200.0, 800.0),
            tint_for: None,
            fs_blur_tried: None,
            fs_blur_gen: 0,
            page_stack: Vec::new(),
            view_before_detail: Tab::Library,
            create_input_id: Id::new("create-playlist-name"),
            queue_hand_len: 0,
            track_map: HashMap::new(),
            liked_set: Arc::default(),
            smart_rows: SmartRows::default(),
            collections: CollectionsData::default(),
            stats: Arc::default(),
            selected_album: None,
            selected_artist: None,
            queue_tracks: Arc::default(),
            queue_index: None,
            shuffle: false,
            repeat_mode: RepeatMode::Off,
            current_track: None,
            lyrics: None,
            is_playing: false,
            position_s: 0.0,
            duration_s: 0.0,
            seeking_pos: None,
            volume: cfg.initial_vol,
            dragging_volume: None,
            last_volume_emit: None,
            muted: false,
            tray_available: false,
            rsgain_version: None,
            devices: vec![DeviceOption {
                id: cfg.initial_device.clone(),
                label: cfg.initial_device.clone(),
                is_direct: false,
            }],
            audio_device: cfg.initial_device,
            bit_perfect_status: String::new(),
            bit_perfect_kind: BitPerfectKind::Unknown,
            direct_active: false,
            direct_volume_hint: String::new(),
            audio_path: AudioPath {
                input: None,
                output: None,
            },
            pw_bridge_node_id: None,
            direct_mixer_control: None,
            peq_ui: PeqUiState::default(),
            playlist_view: PlaylistView::Liked,
            new_playlist_name: String::new(),
            rename_playlist_buf: String::new(),
            renaming_playlist: None,
            rename_playlist_input_id: iced::widget::Id::unique(),
            smart_draft: None,
            remote_import: None,
            remote_import_seq: 0,
            tag_draft: None,
            tag_status: None,
            cover_fetch_seq: 0,
            cover_fetch_cancel: None,
            cover_preview_gen: 0,
            playlist_cover_sniff_gen: 0,
            fetched_covers: Vec::new(),
            cover_picker: None,
            lyric_fetch_seq: 0,
            lyric_fetch_cancel: None,
            lyric_picker: None,
            lyrics_batch: None,
            lyrics_batch_seq: 0,
            artwork_keys_visible: false,
            artwork_keys_dirty: false,
            artwork_keys_gen: 0,
            discord_rpc_status: DiscordRpcStatus::Disabled,
        };

        state.peq_ui.sync_from_profile(&state.settings.peq_profile);
        state.artist_art = crate::artist_art::ArtistArt::starting_with(
            rustygrade_linux::artwork_lookup::ArtistSources::from_settings(&state.settings),
        );
        state.sync_artwork_providers();
        motion::set_enabled(state.animations_enabled());
        (state, open_task.map(Message::WindowOpened))
    }

    fn title(&self, window_id: iced::window::Id) -> String {
        if self.mini_window == Some(window_id) {
            return match &self.current_track {
                Some(t) => format!("{} — {} | Rustygrade Mini", t.title, t.artist),
                None => "Rustygrade Mini".to_owned(),
            };
        }
        if let Some(track) = &self.current_track {
            format!("{} — {} | Rustygrade", track.title, track.artist)
        } else {
            "Rustygrade".to_owned()
        }
    }

    fn theme(&self, _window: iced::window::Id) -> Theme {
        theme::install(self.theme_anim.current);
        self.iced_theme.clone()
    }

    /// Retargets the token fade after the theme, light/dark or the playing cover changed.
    pub(super) fn refresh_theme(&mut self) {
        let target = theme::resolve(
            &self.settings,
            self.theme_override,
            self.system_dark,
            self.cover_palette,
        );
        if *self.theme_anim.target() == target {
            return;
        }
        theme::sync_family(target.decor);
        let animate = self.animations_enabled()
            && self.window_visible
            && self.main_window.is_some()
            && !self.main_window_minimized
            && !self.watchdog.is_suspended();
        self.theme_anim.set_target(target, animate);
        self.iced_theme = theme::iced_theme(&self.theme_anim.current);
    }

    /// Ends a running fade at once: nothing ticks it while the main window is not drawn, and the mini
    /// player would keep a half-blended palette.
    pub(super) fn settle_theme(&mut self) {
        if self.theme_anim.is_animating() {
            self.theme_anim.finish();
            self.iced_theme = theme::iced_theme(&self.theme_anim.current);
        }
    }

    pub fn animations_enabled(&self) -> bool {
        window::animations_active(self.settings.enable_animations, self.render_tier)
    }

    fn needs_anim_tick(&self) -> bool {
        if !self.animations_enabled() {
            return false;
        }
        let main_active = self.main_window_drawing();
        let mini_no_cover = self.current_track.as_ref().is_none_or(|t| {
            self.covers
                .get_first(&[t.cover_thumb_path.as_deref(), t.cover_full_path.as_deref()])
                .is_none()
        });
        let mini_active =
            self.mini_window.is_some() && (self.mini_hovered || (self.is_playing && mini_no_cover));
        (main_active
            && (self.motion_running()
                || self.theme_anim.is_animating()
                || self.toasts.animating()
                || self.scan.is_some()
                || self
                    .lyrics_batch
                    .as_ref()
                    .is_some_and(|b| b.running && b.minimized)
                || self.deleting_albums))
            || mini_active
    }

    /// The main window is shown and the compositor is drawing it.
    fn main_window_drawing(&self) -> bool {
        self.window_visible
            && self.main_window.is_some()
            && !self.main_window_minimized
            && !self.watchdog.is_suspended()
    }

    /// Ticks on every drawn frame for active UI motion (full-screen reveal, accent fade, toasts,
    /// hovered mini marquee, widget motion); 30 FPS for long-running passive spinners (scan
    /// progress, album deletion, coverless playing mini disc).
    fn needs_fast_anim_tick(&self) -> bool {
        self.fs_anim.is_some()
            || self.theme_anim.is_animating()
            || self.toasts.animating()
            || self.mini_hovered
            || self.motion_running()
    }

    /// The window whose frames pace the fast animation tick: the main window while it draws
    /// one of its own animations, else the hovered mini player. `None` means the slow tick.
    fn anim_frame_window(&self) -> Option<iced::window::Id> {
        if !self.needs_fast_anim_tick() {
            return None;
        }
        let main_moving = self.fs_anim.is_some()
            || self.theme_anim.is_animating()
            || self.toasts.animating()
            || self.motion_running();
        if main_moving && self.main_window_drawing() {
            self.main_window
        } else if self.mini_hovered {
            self.mini_window
        } else {
            None
        }
    }

    pub(super) fn sync_animations(&mut self) -> Task<Message> {
        let on = self.animations_enabled();
        motion::set_enabled(on);
        if on {
            return Task::none();
        }
        self.last_frame_at = None;
        self.fs_anim = None;
        self.detail_tint_at = None;
        self.fs_blur_at = None;
        self.fs_blur_prev = None;
        self.mini_marquee_phase = 0.0;
        self.settle_theme();
        self.toasts.finish_exiting();
        self.fs_lyric_prev = None;
        self.fs_lyric_step_at = None;
        if let Some((_, to, _)) = self.lyric_anim.take() {
            return operation::scroll_to(
                self.lyrics_scroll_id.clone(),
                iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: to },
            );
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let controller_sub = Subscription::run(controller_event_stream).map(Message::Controller);
        let close_req_sub = iced::window::close_requests().map(Message::WindowCloseRequested);
        let close_evt_sub = iced::window::close_events().map(Message::WindowClosed);
        let events_sub = event::listen_with(shortcuts::map_runtime_event);
        let present_sub = event::listen_raw(window::map_present_event);

        let mut subs = vec![
            controller_sub,
            close_req_sub,
            close_evt_sub,
            events_sub,
            present_sub,
        ];
        if self.needs_anim_tick() {
            match self.anim_frame_window() {
                Some(paced_by) => {
                    // One tick per frame the window draws, so app-level motion runs at the
                    // monitor's refresh rate instead of beating a 60 FPS timer against it. Each
                    // tick rebuilds the view, which asks every window for its next frame.
                    subs.push(
                        event::listen_raw(window::map_frame_event)
                            .with(paced_by)
                            .filter_map(|(paced_by, (id, at))| {
                                (id == paced_by).then_some(Message::AnimTick(at))
                            }),
                    );
                    // A slow fallback, so the motion still ends (and the tick stops) if the
                    // window stops drawing without the app noticing it.
                    subs.push(iced::time::every(ANIM_TICK_FALLBACK).map(Message::AnimTick));
                }
                None => {
                    subs.push(iced::time::every(motion::FRAME_PASSIVE).map(Message::AnimTick));
                }
            }
        }
        Subscription::batch(subs)
    }

    fn update(&mut self, msg: Message) -> Task<Message> {
        let _span =
            tracing::debug_span!("app_update", msg = ?std::mem::discriminant(&msg)).entered();
        let fs_was_open = self.active_tab == Tab::NowPlaying;
        let is_open_menu = matches!(
            msg,
            Message::OpenTrackMenu { .. }
                | Message::OpenAlbumMenu(..)
                | Message::OpenPlaylistMenu(..)
                | Message::OpenDetailMenu(..)
        );
        // Flyouts and context menus close on whatever the user does next (excluding background events).
        let background = matches!(
            msg,
            Message::ToggleSortMenu
                | Message::ToggleAddMusicMenu
                | Message::AnimTick(_)
                | Message::ArtistArt(_)
                | Message::Controller(_)
                | Message::ToastExpire(_)
                | Message::ToastRemove(_)
                | Message::WindowResized(..)
                | Message::WindowFocused(..)
                | Message::WindowMoved(..)
                | Message::MainWindowMinimized(..)
                | Message::WindowPresented(..)
                | Message::SearchDebounced(_)
                | Message::StatsSmartRefresh
                | Message::CoversReloaded(..)
                | Message::PlaylistCoversSniffed(..)
                | Message::CoverPreviewLoaded(..)
                | Message::SearchIndexReady(..)
                | Message::LibraryViewReady(..)
                | Message::SmartCountsReady(..)
                | Message::SmartTracksReady(..)
                | Message::ArtworkKeysCommit(_)
                | Message::DetailTintReady(..)
                | Message::FsBlurReady(..)
                | Message::FsAnimDone(_)
                | Message::CoverPickerResults(..)
                | Message::TagCoverFetched(..)
                | Message::LyricPickerResults(..)
                | Message::TagLyricsLrcSaved(..)
                | Message::ShotGo(_)
                | Message::ShotStep(_)
                | Message::ShotWheel(_)
                | Message::ShotDrag(_)
                | Message::LyricsScrolled(..)
                | Message::ShotHover(_)
                | Message::ShotTaken(..)
                | Message::MiniHover(_)
                | Message::LibScrolled(_)
                | Message::RestoreLibScroll
                | Message::DetailScrolled(_)
                | Message::KeyShortcut { .. }
                | Message::FocusCheckedShortcut { .. }
        );
        if !background {
            self.sort_menu_open = false;
            self.add_music_menu_open = false;
            if !is_open_menu {
                self.context_menu = None;
            }
        }
        let task = self.update_inner(msg);
        self.fs_sync(fs_was_open);
        let backdrop = self.fs_refresh_backdrop();
        self.sync_playback_tick_mode();
        let lyrics_scroll = self.fs_lyric_scroll();
        let detail = self.ensure_detail_cache();
        let search = self.ensure_search_index();
        let artist_art = self.ensure_artist_grid_art();
        batch_tasks(vec![task, backdrop, lyrics_scroll, detail, search, artist_art])
    }

    fn update_inner(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::Noop => Task::none(),
            Message::WindowOpened(_)
            | Message::MiniWindowOpened(_)
            | Message::WindowCloseRequested(_)
            | Message::WindowClosed(_)
            | Message::WindowFocused(..)
            | Message::WindowMoved(..)
            | Message::WindowResized(..)
            | Message::MainWindowMinimized(..)
            | Message::WindowPresented(_)
            | Message::FileHovered
            | Message::FilesHoveredLeft
            | Message::FileDropped(_)
            | Message::FlushDrops
            | Message::ToggleMiniPlayer
            | Message::DragMiniWindow
            | Message::CloseMiniPlayerToMain
            | Message::MiniHover(_)
            | Message::DragMainWindow
            | Message::MinimizeMainWindow
            | Message::ToggleMaximizeMainWindow
            | Message::RequestCloseMainWindow
            | Message::ResizeMainWindow(_)
            | Message::BackgroundRemember(_)
            | Message::BackgroundChoice(_)
            | Message::ForceExit => self.handle_window_message(msg),

            Message::KeyShortcut { .. } | Message::FocusCheckedShortcut { .. } => {
                self.handle_shortcut_message(msg)
            }
            Message::ArtistArt(ev) => self.handle_artist_art(ev),

            Message::GoHome
            | Message::OpenArtist(_)
            | Message::OpenCurrentArtist
            | Message::OpenPlaylistPage(_)
            | Message::OpenPlaylistsOverview
            | Message::OpenFavorites
            | Message::SelectTab(_)
            | Message::OpenLibraryMode(_)
            | Message::SelectSortField(_)
            | Message::ToggleSortOrder
            | Message::PlayAllLibrary
            | Message::ShufflePlayLibrary
            | Message::PlayLibraryTrack(_)
            | Message::SelectAlbum(_)
            | Message::Back
            | Message::SearchChanged(_)
            | Message::SearchDebounced(_)
            | Message::FocusSearch
            | Message::ClearSearch
            | Message::SetSearchTab(_)
            | Message::LibScrolled(_)
            | Message::DetailScrolled(_)
            | Message::RestoreLibScroll
            | Message::PlayDetail(..)
            | Message::ShuffleDetail(_)
            | Message::QueueDetail(_)
            | Message::PlaySearchTrack(_)
            | Message::PlayAlbum(_)
            | Message::PlayTrackFromList(..)
            | Message::PlayNextTracks(_)
            | Message::EnqueueTracks(_)
            | Message::JumpToQueueIndex(_)
            | Message::RemoveQueueIndex(_)
            | Message::ClearQueue
            | Message::TogglePlayPause
            | Message::Previous
            | Message::Next
            | Message::ToggleShuffle
            | Message::CycleRepeat
            | Message::SeekChanged(_)
            | Message::SeekDragging(_)
            | Message::SeekCommit
            | Message::VolumeDragging(_)
            | Message::VolumeCommit
            | Message::ToggleMute
            | Message::SelectDevice(_)
            | Message::TogglePlaylistAddPanel
            | Message::ToggleQueuePanel
            | Message::ToggleAudioPanel
            | Message::OpenEqualizer
            | Message::SetSettingsSection(_)
            | Message::SetFsLyricsTab(_)
            | Message::LyricsScrolled(..)
            | Message::DetailTintReady(..)
            | Message::FsBlurReady(..)
            | Message::FsAnimDone(_)
            | Message::AnimTick(_) => self.handle_playback_nav_message(msg),

            Message::ToggleCreatePlaylist(_)
            | Message::NewPlaylistNameChanged(_)
            | Message::CreatePlaylist
            | Message::DeletePlaylist(_)
            | Message::StartRenamePlaylist(_)
            | Message::CancelRenamePlaylist
            | Message::RenamePlaylistInput(_)
            | Message::RenamePlaylistSubmit(_)
            | Message::ToggleLike(_)
            | Message::ToggleLikeTracks(_)
            | Message::ToggleLikeDetail(_)
            | Message::TogglePlaylistTracks { .. }
            | Message::RemoveTrackFromPlaylist { .. }
            | Message::RemovePlaylistCover(_)
            | Message::NewSmartPlaylist
            | Message::EditSmartPlaylist(_)
            | Message::SmartDraftNameChanged(_)
            | Message::SmartRuleFieldChanged(..)
            | Message::SmartRuleOpChanged(..)
            | Message::SmartRuleValueChanged(..)
            | Message::AddSmartRule
            | Message::RemoveSmartRule(_)
            | Message::SmartDraftSortChanged(_)
            | Message::SmartDraftLimitChanged(_)
            | Message::SmartDraftMatchAllChanged(_)
            | Message::SaveSmartPlaylist
            | Message::CancelSmartPlaylist
            | Message::DeleteSmartPlaylist(_)
            | Message::DeleteAlbum(..)
            | Message::ReorderLift(..)
            | Message::ReorderDrop(_)
            | Message::ReorderEdge(_)
            | Message::PickPlaylistCover(_)
            | Message::PlaylistCoverPicked(..)
            | Message::PickArtistCover(_)
            | Message::ArtistCoverPicked(..)
            | Message::ArtistCoverSaved(..)
            | Message::ResetArtistCover(_)
            | Message::ArtistCoverReset(..)
            | Message::ImportPlaylistPick
            | Message::ImportBackupFromSettingsPick
            | Message::OpenRemotePlaylistImport
            | Message::CloseRemotePlaylistImport
            | Message::RemotePlaylistUrlChanged(_)
            | Message::RemotePlaylistNameChanged(_)
            | Message::FetchRemotePlaylist
            | Message::RemotePlaylistFetched(..)
            | Message::CommitRemotePlaylistImport
            | Message::PlaylistImportPicked(..)
            | Message::ZipReplaceInspected(..)
            | Message::SetBackupImportReplace(_)
            | Message::ExportCollectionsZipPick
            | Message::CollectionsZipExportPicked(_)
            | Message::ExportPlaylistM3u8(_)
            | Message::PlaylistM3u8ExportPicked(..)
            | Message::ExportPlaylistZip(_)
            | Message::PlaylistZipExportPicked(..)
            | Message::ConfirmAccept
            | Message::ConfirmCancel => self.handle_collection_message(msg),

            Message::OpenTagEditor(..)
            | Message::OpenAlbumTagEditor(_)
            | Message::CloseTagEditor
            | Message::SetTagField(..)
            | Message::TagPickCover
            | Message::TagFetchCover
            | Message::CoverPickerArtist(_)
            | Message::CoverPickerAlbum(_)
            | Message::CoverPickerSearch
            | Message::CoverPickerResults(..)
            | Message::CoverPickerSelect(_)
            | Message::CoverPickerUse
            | Message::CoverPickerClose
            | Message::TagCoverFetched(..)
            | Message::TagCoverPicked(_)
            | Message::TagRemoveCover
            | Message::TagFetchLyrics
            | Message::TagClearStagedLyrics
            | Message::LyricPickerTitle(_)
            | Message::LyricPickerArtist(_)
            | Message::LyricPickerAlbum(_)
            | Message::LyricPickerSearch
            | Message::LyricPickerResults(..)
            | Message::LyricPickerSelect(_)
            | Message::LyricPickerSaveLrc
            | Message::TagLyricsLrcSaved(..)
            | Message::LyricPickerStageEmbed
            | Message::LyricPickerClose
            | Message::SaveTrackTags => self.handle_tag_message(msg),

            Message::Controller(evt) => self.handle_controller_event(evt),

            Message::StatsSmartRefresh => self.refresh_smart_after_stats(),

            Message::CoversReloaded(generation, items) => {
                self.covers.apply_reloaded(generation, items);
                Task::none()
            }

            Message::PlaylistCoversSniffed(generation, items) => {
                if generation == self.playlist_cover_sniff_gen {
                    self.covers.apply_playlist_sniffed(items);
                }
                Task::none()
            }

            Message::CoverPreviewLoaded(generation, item) => {
                if generation == self.cover_preview_gen
                    && self.tag_draft.is_some()
                    && let Some((path, bytes)) = item
                {
                    self.covers.install_preview(&path, bytes);
                }
                Task::none()
            }

            Message::SearchIndexReady(library_version, index) => {
                self.apply_search_index_ready(library_version, index)
            }

            Message::LibraryViewReady(generation, view) => {
                self.apply_library_view(generation, view)
            }

            Message::SmartCountsReady(generation, counts) => {
                self.apply_smart_counts(generation, counts)
            }

            Message::SmartTracksReady(generation, id, key, rows) => {
                self.apply_smart_tracks(generation, id, key, rows)
            }

            Message::SetEqEnabled(_)
            | Message::SelectPeqProfile(_)
            | Message::TogglePeqSaveBar(_)
            | Message::PeqSaveNameChanged(_)
            | Message::SavePeqProfileSubmit
            | Message::DeletePeqProfile(_)
            | Message::ResetPeqFlat
            | Message::PeqToggleAutoPreamp
            | Message::PeqPreampInput(_)
            | Message::PeqPreampCommit
            | Message::PeqPreampStep(_)
            | Message::PeqSelectBand(_)
            | Message::PeqAddBand
            | Message::PeqRemoveBand(_)
            | Message::PeqToggleBand(_)
            | Message::PeqSetBandType(..)
            | Message::PeqDragBand { .. }
            | Message::PeqScrollBandQ { .. }
            | Message::PeqBandFreqInput(..)
            | Message::PeqBandGainInput(..)
            | Message::PeqBandQInput(..)
            | Message::PeqBandInputCommit(_)
            | Message::ImportPeqPick
            | Message::PeqImportPicked(_)
            | Message::ExportPeqPick
            | Message::PeqExportPicked(_)
            | Message::SelectReplayGain(_)
            | Message::SetCrossfadeSeconds(_)
            | Message::PickFiles
            | Message::FilesPicked(_)
            | Message::PickFolders
            | Message::FoldersPicked(_)
            | Message::RemoveLibraryFolder(_)
            | Message::RescanLibrary
            | Message::ResyncCovers
            | Message::ScanReplayGain
            | Message::CancelReplayGain
            | Message::OpenLyricsBatchModal
            | Message::CloseLyricsBatchModal
            | Message::MinimizeLyricsBatchModal
            | Message::RestoreLyricsBatchModal
            | Message::LyricsBatchPickFolders
            | Message::LyricsBatchFoldersPicked(_)
            | Message::LyricsBatchPickFiles
            | Message::LyricsBatchFilesPicked(_)
            | Message::LyricsBatchAddLibraryFolder(_)
            | Message::LyricsBatchAddAllLibraryFolders
            | Message::LyricsBatchRemoveTarget(_)
            | Message::LyricsBatchClearTargets
            | Message::LyricsBatchSetSaveMode(_)
            | Message::LyricsBatchToggleSkipExisting(_)
            | Message::LyricsBatchToggleLrclib(_)
            | Message::LyricsBatchToggleNetease(_)
            | Message::LyricsBatchToggleKugou(_)
            | Message::LyricsBatchToggleLyricsOvh(_)
            | Message::LyricsBatchStart
            | Message::LyricsBatchCancel
            | Message::SetGpuPreference(_)
            | Message::SetDisplayBackend(_)
            | Message::SetUiTheme(_)
            | Message::SetColorScheme(_)
            | Message::ToggleAnimations(_)
            | Message::SetDirectBridge(_)
            | Message::ToggleTray(_)
            | Message::ToggleMpris(_)
            | Message::ToggleDiscordRpc(_)
            | Message::ToggleDiscordArtwork(_)
            | Message::ToggleArtworkItunes(_)
            | Message::ToggleArtworkDeezer(_)
            | Message::ToggleArtworkMusicbrainz(_)
            | Message::ToggleArtworkDiscogs(_)
            | Message::DiscogsTokenChanged(_)
            | Message::ArtworkKeysCommit(_)
            | Message::ToggleArtworkKeysVisible
            | Message::ToggleArtistSource(..)
            | Message::ArtistKeyChanged(..)
            | Message::RefreshArtistPictures
            | Message::ToggleLyricsLrclib(_)
            | Message::ToggleLyricsNetease(_)
            | Message::ToggleLyricsKugou(_)
            | Message::ToggleLyricsOvh(_)
            | Message::ToggleWatchFolders(_)
            | Message::ToggleStartupScan(_)
            | Message::ToggleAutoReplayGain(_)
            | Message::ToggleAccentFromCover(_)
            | Message::ToggleShowTitlebar(_)
            | Message::ToggleMinimizeToTray(_)
            | Message::ToastExpire(_)
            | Message::ToastRemove(_)
            | Message::ToggleSortMenu
            | Message::ToggleAddMusicMenu
            | Message::ToggleShortcutsModal
            | Message::OpenTrackMenu { .. }
            | Message::OpenAlbumMenu(..)
            | Message::OpenPlaylistMenu(..)
            | Message::OpenDetailMenu(..)
            | Message::CloseContextMenu
            | Message::ShotStep(_)
            | Message::ShotGo(_)
            | Message::ShotHover(_)
            | Message::ShotWheel(_)
            | Message::ShotDrag(_)
            | Message::ShotTaken(..) => self.handle_settings_and_ui_message(msg),
        }
    }

    /// Resolves display title/artist/etc. lookup by track ID.
    pub fn lookup_track(&self, track_id: &str) -> Option<&Track> {
        let &(aidx, tidx) = self.track_map.get(track_id)?;
        let track = self.albums.get(aidx)?.tracks.get(tidx)?;
        // The track map can lag the album list for one background snapshot; do not resolve an
        // id to a different track in that window.
        (track.id == track_id).then_some(track)
    }

    pub fn find_album(&self, key: &AlbumKey) -> Option<&Album> {
        let album = self.albums.get(*self.album_index.get(key)?)?;
        (album.name == key.name && album.artist == key.artist).then_some(album)
    }

    pub fn find_artist(&self, key: &str) -> Option<&ArtistSummary> {
        let artist = self.artists.get(*self.artist_index.get(key)?)?;
        (crate::library_view::artist_key(&artist.name) == key).then_some(artist)
    }

    /// Clears the tag-editor cover preview and invalidates any preview read in flight.
    pub(crate) fn clear_cover_preview(&mut self) {
        self.cover_preview_gen = self.cover_preview_gen.wrapping_add(1);
        self.covers.clear_preview();
    }

    /// Cancels any cover lookup in flight and deletes temporary cover files for the editor.
    pub(crate) fn end_cover_fetches(&mut self) {
        self.clear_cover_preview();
        self.cover_picker = None;
        if let Some(cancel) = self.cover_fetch_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        for p in self.fetched_covers.drain(..) {
            cover_fetch::discard(&p);
        }
    }

    pub(crate) fn end_lyric_fetches(&mut self) {
        self.lyric_picker = None;
        if let Some(cancel) = self.lyric_fetch_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn clear_tint_for_paths(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let path_strs: Vec<String> = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let matches_path = |key: &str| {
            key.split_once('\u{1}')
                .is_some_and(|(_, tail)| !tail.is_empty() && path_strs.iter().any(|p| tail == p))
        };
        self.tint_cache.retain(|k, _| !matches_path(k));
        if self.tint_for.as_deref().is_some_and(matches_path) {
            self.tint_for = None;
            self.detail_tint = None;
            self.detail_tint_at = None;
        }
    }

    /// The fullscreen backdrop is a blur of the playing track's cover: clear so it rebuilds once.
    pub(super) fn refresh_backdrop_if_current_cover(&mut self, paths: &[PathBuf]) {
        if self.current_track.as_ref().is_some_and(|t| {
            t.cover_thumb_path
                .as_ref()
                .is_some_and(|p| paths.contains(p))
                || t.cover_full_path
                    .as_ref()
                    .is_some_and(|p| paths.contains(p))
        }) {
            self.fs_blur_gen = self.fs_blur_gen.wrapping_add(1);
            self.fs_blur_tried = None;
            self.fs_cover = None;
            self.fs_blur = None;
        }
    }

    /// Header color fade-in progress (0..1): immediate when cached or none, 250 ms linear otherwise.
    pub fn detail_tint_alpha(&self) -> f32 {
        match (self.detail_tint, self.detail_tint_at) {
            (None, _) => 0.0,
            (Some(_), None) => 1.0,
            (Some(_), Some(at)) => motion::progress(
                at,
                Instant::now(),
                Duration::from_millis(250),
                motion::Ease::Linear,
            ),
        }
    }

    /// Full-screen backdrop cross-fade progress (0..1 over 500 ms).
    pub fn fs_blur_fade(&self) -> f32 {
        self.fs_blur_at.map_or(1.0, |at| {
            motion::progress(
                at,
                Instant::now(),
                Duration::from_millis(500),
                motion::Ease::Linear,
            )
        })
    }

    /// Cross-fades the full-screen backdrop while open, otherwise swaps immediately.
    pub fn set_fs_blur(&mut self, next: Option<(String, iced::widget::image::Handle)>) {
        let old = std::mem::replace(&mut self.fs_blur, next).map(|(_, h)| h);
        if self.active_tab == Tab::NowPlaying
            && self.animations_enabled()
            && (old.is_some() || self.fs_blur.is_some())
        {
            self.fs_blur_prev = old;
            self.fs_blur_at = Some(Instant::now());
        } else {
            self.fs_blur_prev = None;
            self.fs_blur_at = None;
        }
    }

    pub(super) fn motion_running(&self) -> bool {
        self.animations_enabled()
            && (self.detail_tint_at.is_some()
                || self.fs_blur_at.is_some()
                || self.fs_lyric_step_at.is_some()
                || self.lyric_anim.is_some())
    }

    pub(super) fn motion_tick(&mut self, now: Instant) -> Task<Message> {
        if self
            .detail_tint_at
            .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_millis(250))
        {
            self.detail_tint_at = None;
        }
        if self
            .fs_blur_at
            .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_millis(500))
        {
            self.fs_blur_at = None;
            self.fs_blur_prev = None;
        }
        if self
            .fs_lyric_step_at
            .is_some_and(|at| now.saturating_duration_since(at) >= crate::fullscreen::LYRIC_STEP_DUR)
        {
            self.fs_lyric_step_at = None;
            self.fs_lyric_prev = None;
        }
        let Some((from, to, start)) = self.lyric_anim else {
            return Task::none();
        };
        let t = motion::progress(
            start,
            now,
            Duration::from_millis(350),
            motion::Ease::CubicOut,
        );
        if t >= 1.0 {
            self.lyric_anim = None;
        }
        operation::scroll_to(
            self.lyrics_scroll_id.clone(),
            iced::widget::scrollable::AbsoluteOffset {
                x: 0.0,
                y: motion::lerp(from, to, t),
            },
        )
    }

    fn view(&self, window_id: iced::window::Id) -> Element<'_, Message> {
        let _span = tracing::trace_span!("app_view").entered();
        theme::install(self.theme_anim.current);
        if self.mini_window == Some(window_id) {
            views::render_mini_player(self)
        } else {
            views::render_app(self)
        }
    }
}

fn controller_event_stream() -> impl Stream<Item = ControllerEvent> {
    iced::stream::channel(
        64,
        |mut output: iced::futures::channel::mpsc::Sender<ControllerEvent>| async move {
            let handoff = BOOTSTRAP_HANDOFF
                .get()
                .and_then(|m| m.lock().ok())
                .and_then(|mut g| g.take());

            let Some(handoff) = handoff else {
                return;
            };

            let (ui_tx, mut ui_rx) = mpsc::unbounded_channel();
            tokio::spawn(run_coordinator(handoff.cmd_rx, ui_tx, handoff.startup));

            while let Some(evt) = ui_rx.recv().await {
                if output.send(evt).await.is_err() {
                    break;
                }
            }
        },
    )
}

/// Track time as `m:ss`, or `h:mm:ss` from one hour on.
pub fn format_mm_ss(seconds: f64) -> String {
    let total = if seconds.is_finite() {
        seconds.max(0.0).floor() as u64
    } else {
        0
    };
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{}:{s:02}", total / 60)
    }
}

#[cfg(test)]
mod tests {
    use super::format_mm_ss;

    #[test]
    fn track_time_is_m_ss_like_the_original() {
        assert_eq!(format_mm_ss(0.0), "0:00");
        assert_eq!(format_mm_ss(163.9), "2:43");
        assert_eq!(format_mm_ss(600.0), "10:00");
        assert_eq!(format_mm_ss(3723.0), "1:02:03");
        assert_eq!(format_mm_ss(-5.0), "0:00");
        assert_eq!(format_mm_ss(f64::NAN), "0:00");
    }
}
