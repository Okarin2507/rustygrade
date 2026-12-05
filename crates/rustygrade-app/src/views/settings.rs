use iced::widget::{
    column, container, pick_list, row, scrollable, space, text, text_input, toggler,
    tooltip,
};
use iced::{Alignment, Color, Element, Length, Padding};
use rustygrade_core::{
    ColorSchemePref, DirectVolumeBridge, DisplayBackend, GpuPreference, UiTheme,
};
use rustygrade_linux::DiscordRpcStatus;

use super::bold;
use super::widgets::{orbit_section, orbit_tooltip, orbit_tooltip_verbatim};
use crate::motion::button;
use crate::smooth_scroll::smooth;
use crate::artist_art::{ArtistKey, ArtistSource};
use crate::{App, BridgeOption, DisplayOption, GpuOption, Message, theme};

/// Id of the settings page's scrollable (the `settingsmid` screenshot step scrolls it).
pub const SETTINGS_SCROLL: &str = "settings-page";

const GPU_OPTS: [GpuOption; 2] = [GpuOption(GpuPreference::Igpu), GpuOption(GpuPreference::Dgpu)];

const DISP_OPTS: [DisplayOption; 3] = [
    DisplayOption(DisplayBackend::Auto),
    DisplayOption(DisplayBackend::Wayland),
    DisplayOption(DisplayBackend::X11),
];

const BRIDGE_OPTS: [BridgeOption; 2] = [
    BridgeOption(DirectVolumeBridge::VirtualSink),
    BridgeOption(DirectVolumeBridge::HardwareOnly),
];

fn fmt_audio_spec(f: &rustygrade_audio::AudioFormat) -> String {
    format!(
        "{} · {} · {}CH",
        crate::views::fmt_audio_rate(f.rate),
        f.format.to_ascii_uppercase(),
        f.channels
    )
}

fn telemetry_tile<'a>(
    label: &'static str,
    value: String,
    value_color: Color,
    accent: Color,
    tip: String,
) -> Element<'a, Message> {
    let mut body = row![].spacing(10).align_y(Alignment::Center);
    if !theme::t().is_material() {
        body = body.push(
            container(space::horizontal())
                .width(2)
                .height(26)
                .style(theme::fill_style(accent)),
        );
    }
    let body = body.push(
        column![
            text(theme::hud(label))
                .size(theme::t().pick(9.0, 11.0))
                .font(bold())
                .color(theme::t().text_mute),
            text(theme::hud(value))
                .size(theme::t().pick(11.0, 12.0))
                .font(bold())
                .color(value_color),
        ]
        .spacing(2),
    );
    let tile = container(body)
        .padding([6, 12])
        .style(|_t| container::Style {
            background: Some(iced::Background::Color(theme::t().surface_deep)),
            border: theme::surface_border(theme::t().line, theme::t().radius.card),
            ..Default::default()
        });
    orbit_tooltip_verbatim(tile, tip, accent, tooltip::Position::Bottom)
}

fn power_telemetry_value(profile: rustygrade_linux::PowerProfile, anim_on: bool) -> String {
    let base = profile.label().to_ascii_uppercase();
    if anim_on {
        base
    } else {
        format!("{base} · ANIM OFF")
    }
}

fn audio_telemetry_value(
    kind: rustygrade_audio::BitPerfectKind,
    direct_active: bool,
    out_rate: Option<&str>,
) -> (String, Color, Color) {
    let with_rate = |tag: &str| out_rate.map_or_else(|| tag.to_owned(), |r| format!("{tag} · {r}"));
    if kind == rustygrade_audio::BitPerfectKind::Perfect {
        (with_rate("BIT-PERFECT"), theme::t().positive, theme::t().positive)
    } else if direct_active && kind == rustygrade_audio::BitPerfectKind::NotPerfect {
        (with_rate("NOT BIT-PERFECT"), theme::t().caution, theme::t().caution)
    } else if direct_active {
        (with_rate("DIRECT OUTPUT"), theme::t().active, theme::t().active)
    } else {
        (with_rate("SHARED OUTPUT"), theme::t().text, theme::t().warm)
    }
}

fn diagnostics_row(app: &App) -> Element<'_, Message> {
    let gpu_short = match app.settings.gpu_preference {
        GpuPreference::Igpu => "iGPU",
        GpuPreference::Dgpu => "dGPU",
    };
    let disp_short = app
        .graphics_report
        .effective_display
        .split(' ')
        .next()
        .unwrap_or("AUTO")
        .to_ascii_uppercase();
    let render_val = format!("{gpu_short} · {disp_short}");
    let render_tip = format!(
        "{}\nGPU and Display Backend changes apply after restart.",
        app.graphics_report.summary
    );

    let anim_on = app.animations_enabled();
    let power_val = power_telemetry_value(app.power_profile, anim_on);
    let power_color = if anim_on { theme::t().positive } else { theme::t().caution };
    let power_tip = format!(
        "System power profile: {} · Animations: {}.",
        app.power_profile.label(),
        if anim_on {
            "on"
        } else if !app.render_tier.enable_animations {
            "off (power saver)"
        } else {
            "off (Settings)"
        },
    );

    let out_rate = app
        .audio_path
        .output
        .as_ref()
        .map(|f| crate::views::fmt_audio_rate(f.rate));
    let (audio_val, audio_color, audio_accent) = audio_telemetry_value(
        app.bit_perfect_kind,
        app.direct_active,
        out_rate.as_deref(),
    );
    let bridge_label = match app.pw_bridge_node_id {
        Some(id) => format!("PipeWire Bridge #{id}"),
        None if app.direct_mixer_control.is_some() => "ALSA HW Mixer".to_owned(),
        None => "Shared Output".to_owned(),
    };
    let status_line = if app.bit_perfect_status.is_empty() {
        "SHARED OUTPUT (SYSTEM MIXER)".to_owned()
    } else {
        app.bit_perfect_status.clone()
    };
    let path_line = match (&app.audio_path.input, &app.audio_path.output) {
        (Some(i), Some(o)) => format!("{} -> {}", fmt_audio_spec(i), fmt_audio_spec(o)),
        _ => "idle".to_owned(),
    };
    let audio_tip = format!("Bridge: {bridge_label}\nStatus: {status_line}\nSignal: {path_line}");

    row![
        telemetry_tile("RENDER", render_val, theme::t().text, theme::t().positive, render_tip),
        telemetry_tile(
            "POWER",
            power_val,
            power_color,
            theme::t().pick(theme::t().active, power_color),
            power_tip,
        ),
        telemetry_tile("AUDIO", audio_val, audio_color, audio_accent, audio_tip),
    ]
    .spacing(10)
    .wrap()
    .vertical_spacing(8)
    .into()
}

fn setting_row<'a>(
    label: &'a str,
    description: &'a str,
    accent: Color,
    control: Element<'a, Message>,
) -> Element<'a, Message> {
    let tip_label = orbit_tooltip(
        container(
            text(theme::hud(label))
                .size(theme::t().pick(13.0, 14.0))
                .color(theme::t().pick(theme::t().text_dim, theme::t().text)),
        )
        .width(Length::Fixed(240.0)),
        description.to_owned(),
        accent,
        tooltip::Position::Top,
    );
    row![tip_label, control]
        .spacing(12)
        .align_y(Alignment::Center)
        .into()
}

/// A secret typed into settings, with a SHOW/HIDE button (shared by every key field).
fn key_row<'a>(
    app: &'a App,
    label: &'a str,
    description: &'a str,
    placeholder: &str,
    value: &'a str,
    on_input: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    let shown = app.artwork_keys_visible;
    setting_row(
        label,
        description,
        theme::t().positive,
        row![
            text_input(&theme::hud(placeholder), value)
                .secure(!shown)
                .size(12)
                .padding([6, 10])
                .width(Length::Fixed(280.0))
                .style(theme::input_style)
                .on_input(on_input)
                .on_submit(Message::ArtworkKeysCommit(0)),
            button(
                text(theme::hud(if shown { "HIDE" } else { "SHOW" }))
                    .size(theme::t().pick(10.0, 12.0))
                    .font(bold()),
            )
            .padding(Padding {
                top: 7.0,
                right: 10.0,
                bottom: 6.0,
                left: 10.0,
            })
            .style(theme::ghost_button_style(shown))
            .on_press(Message::ToggleArtworkKeysVisible),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into(),
    )
}

fn discogs_token_row(app: &App) -> Element<'_, Message> {
    key_row(
        app,
        "DISCOGS TOKEN",
        "Personal Access Token from Discogs Settings > Developers. Stored in native-settings.json and sent only to api.discogs.com.",
        "PERSONAL ACCESS TOKEN...",
        &app.settings.discogs_token,
        Message::DiscogsTokenChanged,
    )
}

/// A service toggle whose tooltip tells whether it is ready (`None`: no key needed).
fn source_toggle<'a>(
    label: &'a str,
    description: &'a str,
    on: bool,
    source: ArtistSource,
    status: Option<(&str, Color)>,
) -> Element<'a, Message> {
    let toggle = toggler(on)
        .style(theme::toggler_style)
        .on_toggle(move |v| Message::ToggleArtistSource(source, v));
    let control: Element<'a, Message> = match status {
        Some((state, color)) => orbit_tooltip(
            toggle,
            format!("{label} // {state}"),
            color,
            tooltip::Position::Top,
        ),
        None => toggle.into(),
    };
    setting_row(label, description, theme::t().positive, control)
}

/// Settings > Artist pictures: the services the Artists tab asks, in the order it asks them.
fn artist_pictures_section(app: &App) -> Element<'_, Message> {
    let s = &app.settings;
    let off = ("OFF", theme::t().text_mute);
    let needs = |on: bool, has: bool, what: &'static str| {
        if !on {
            off
        } else if has {
            ("READY", theme::t().positive)
        } else {
            (what, theme::t().caution)
        }
    };
    let sources = rustygrade_linux::artwork_lookup::ArtistSources::from_settings(s);
    let audiodb = if !s.artist_theaudiodb {
        off
    } else if sources.theaudiodb_own_key() {
        ("OWN KEY", theme::t().positive)
    } else {
        ("FREE SHARED KEY", theme::t().positive)
    };
    let built_in = rustygrade_linux::artwork_lookup::fanart_builtin_key();
    let personal = sources.fanart_has_personal_key();
    let fanart = if s.artist_fanart && built_in {
        let state = if personal { "BUILT-IN + PERSONAL KEY" } else { "BUILT-IN KEY" };
        (state, theme::t().positive)
    } else {
        needs(s.artist_fanart, sources.fanart_ready(), "KEY REQUIRED")
    };
    let discogs = needs(s.artist_discogs, sources.discogs_ready(), "TOKEN REQUIRED");
    let mut rows = column![
        source_toggle(
            "NETEASE",
            "Asked first. Strong on CJK, anime/game OSTs, seiyuu, and niche/indie composers, with a real empty placeholder when no photo exists (no API key required).",
            s.artist_netease,
            ArtistSource::Netease,
            None,
        ),
        source_toggle(
            "THEAUDIODB",
            "Community-curated artist photos and logos, with MusicBrainz ids that fanart.tv uses. Works with the free shared key (30 lookups a minute); a key of your own is optional.",
            s.artist_theaudiodb,
            ArtistSource::TheAudioDb,
            Some(audiodb),
        ),
    ]
    .spacing(12);
    if s.artist_theaudiodb {
        rows = rows.push(key_row(
            app,
            "THEAUDIODB KEY",
            "Optional key from theaudiodb.com (supporters). Empty uses the free shared key. Sent only to theaudiodb.com.",
            "OPTIONAL — EMPTY USES THE FREE KEY",
            &s.theaudiodb_key,
            |v| Message::ArtistKeyChanged(ArtistKey::TheAudioDb, v),
        ));
    }
    rows = rows.push(source_toggle(
        "FANART.TV",
        "Curated HD artist thumbs and logos, the best for well-known artists. Official builds carry Rustygrade's project key; a free personal key (fanart.tv > Profile > API Key) is optional there, and needed in builds without one.",
        s.artist_fanart,
        ArtistSource::Fanart,
        Some(fanart),
    ));
    if s.artist_fanart {
        rows = rows.push(key_row(
            app,
            "FANART.TV PERSONAL KEY",
            "Your own API key from fanart.tv: with it, new images show up sooner. Stored in native-settings.json and sent only to webservice.fanart.tv.",
            if built_in { "OPTIONAL — PERSONAL API KEY" } else { "PERSONAL API KEY..." },
            &s.fanart_key,
            |v| Message::ArtistKeyChanged(ArtistKey::Fanart, v),
        ));
    }
    rows = rows.push(source_toggle(
        "DISCOGS",
        "Community artist photos from Discogs, strong on OST composers and indie labels. Uses the Discogs token of the album artwork settings.",
        s.artist_discogs,
        ArtistSource::Discogs,
        Some(discogs),
    ));
    if s.artist_discogs && !s.artwork_discogs {
        rows = rows.push(discogs_token_row(app));
    }
    rows = rows.push(source_toggle(
        "DEEZER",
        "Fallback source when earlier services have no picture. May return an album cover for soundtrack labels or artists without a profile photo (no API key required).",
        s.artist_deezer,
        ArtistSource::Deezer,
        None,
    ));
    rows = rows.push(
        row![
            orbit_tooltip(
                button(text(theme::hud("REFRESH ARTIST PICTURES")).size(11).font(bold()))
                    .padding([8, 12])
                    .style(theme::ghost_button_style(false))
                    .on_press(Message::RefreshArtistPictures),
                "Clears cached artist pictures and misses, then fetches them again the next time you open Artists."
                    .to_owned(),
                theme::t().positive,
                iced::widget::tooltip::Position::Top,
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );
    orbit_section("ARTIST_PICTURES", theme::t().positive, rows.into())
}

pub(super) fn view_settings(app: &App) -> Element<'_, Message> {
    let mut folders_col = column![].spacing(6);
    if app.settings.library_folders.is_empty() {
        folders_col = folders_col.push(
            text(theme::hud("NO_FOLDERS_CONFIGURED"))
                .size(11)
                .color(theme::t().text_mute),
        );
    } else {
        for f in &app.settings.library_folders {
            folders_col = folders_col.push(
                container(
                    row![
                        text(f.clone())
                            .size(12)
                            .color(theme::t().text_dim)
                            .width(Length::Fill),
                        button(text(theme::hud("REMOVE")).size(10).font(bold()))
                            .padding([4, 10])
                            .style(theme::ghost_button_style(false))
                            .on_press(Message::RemoveLibraryFolder(f.clone())),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([8, 12])
                .style(|_t| container::Style {
                    background: Some(iced::Background::Color(theme::t().surface_deep)),
                    border: theme::surface_border(theme::t().line_soft, theme::t().radius.card),
                    ..Default::default()
                }),
            );
        }
    }

    let telemetry = orbit_section("RUNTIME_TELEMETRY", theme::t().positive, diagnostics_row(app));

    let anim_status = if app.animations_enabled() {
        "ON"
    } else if !app.render_tier.enable_animations {
        "OFF (POWER SAVER)"
    } else {
        "OFF"
    };
    let (titlebar_status, titlebar_tip_col) = if app.settings.show_titlebar {
        ("VISIBLE", theme::t().active)
    } else {
        ("HIDDEN (DRAG TOP BAR TO MOVE)", theme::t().positive)
    };
    let theme_chip = |label: &'static str, on: bool, msg: Message| {
        button(
            container(text(theme::hud(label)).size(11).font(bold()))
                .width(Length::Fill)
                .align_x(Alignment::Center),
        )
        .width(Length::Fixed(112.0))
        .padding([7, 12])
        .style(theme::chip_style(on))
        .on_press(msg)
    };
    let ui_theme = app.settings.ui_theme;
    let scheme = app.settings.color_scheme;
    let mut appearance_rows = column![setting_row(
        "THEME",
        "Lonetrail is the dark Orbit Terminal look. Material follows Material 3, colored from the current album cover.",
        theme::t().warm,
        row![
            theme_chip(
                "LONETRAIL",
                ui_theme == UiTheme::Lonetrail,
                Message::SetUiTheme(UiTheme::Lonetrail),
            ),
            theme_chip(
                "MATERIAL",
                ui_theme == UiTheme::Material,
                Message::SetUiTheme(UiTheme::Material),
            ),
        ]
        .spacing(8)
        .into(),
    )]
    .spacing(12);
    if ui_theme == UiTheme::Material {
        appearance_rows = appearance_rows.push(setting_row(
            "LIGHT / DARK",
            "System follows the desktop's color scheme preference, live.",
            theme::t().warm,
            row![
                theme_chip(
                    "SYSTEM",
                    scheme == ColorSchemePref::System,
                    Message::SetColorScheme(ColorSchemePref::System),
                ),
                theme_chip(
                    "LIGHT",
                    scheme == ColorSchemePref::Light,
                    Message::SetColorScheme(ColorSchemePref::Light),
                ),
                theme_chip(
                    "DARK",
                    scheme == ColorSchemePref::Dark,
                    Message::SetColorScheme(ColorSchemePref::Dark),
                ),
            ]
            .spacing(8)
            .into(),
        ));
    }
    let appearance = orbit_section("APPEARANCE", theme::t().warm, appearance_rows.into());

    let graphics = orbit_section(
        "GRAPHICS_&_DISPLAY",
        theme::t().active,
        column![
            setting_row(
                "WINDOW CONTROL BAR",
                "Shows or hides the top window control bar (- □ ×) to free vertical space. When hidden, drag the empty middle of the top bar to move the window.",
                theme::t().active,
                orbit_tooltip(
                    toggler(app.settings.show_titlebar)
                        .style(theme::toggler_style)
                        .on_toggle(Message::ToggleShowTitlebar),
                    format!("WINDOW CONTROL BAR // {titlebar_status}"),
                    titlebar_tip_col,
                    tooltip::Position::Top,
                ),
            ),
            setting_row(
                "GPU PREFERENCE",
                "Renders on the integrated GPU (low power, keeps a hybrid laptop's discrete GPU asleep) or the discrete one (applies on restart).",
                theme::t().active,
                pick_list(
                    &GPU_OPTS[..],
                    Some(GpuOption(app.settings.gpu_preference)),
                    Message::SetGpuPreference,
                )
                .text_size(12)
                .style(theme::pick_style)
                .menu_style(theme::pick_menu_style)
                .into(),
            ),
            setting_row(
                "DISPLAY BACKEND",
                "Chooses Wayland or X11 window backend (applies on restart).",
                theme::t().active,
                pick_list(
                    &DISP_OPTS[..],
                    Some(DisplayOption(app.settings.display_backend)),
                    Message::SetDisplayBackend,
                )
                .text_size(12)
                .style(theme::pick_style)
                .menu_style(theme::pick_menu_style)
                .into(),
            ),
            setting_row(
                "ANIMATIONS",
                "Runs UI animations and scroll glides at the display's refresh rate, or turns all animations off. They also pause on their own while the system is in Power Saver.",
                theme::t().active,
                orbit_tooltip(
                    toggler(app.settings.enable_animations)
                        .style(theme::toggler_style)
                        .on_toggle(Message::ToggleAnimations),
                    format!("ANIMATIONS // {anim_status}"),
                    if app.animations_enabled() {
                        theme::t().positive
                    } else {
                        theme::t().caution
                    },
                    tooltip::Position::Top,
                ),
            ),
            setting_row(
                "DYNAMIC ACCENT FROM COVER",
                "Adapts interface highlights and player accents to the current track's album cover.",
                theme::t().active,
                toggler(app.settings.accent_from_cover)
                    .style(theme::toggler_style)
                    .on_toggle(Message::ToggleAccentFromCover)
                    .into(),
            ),
        ]
        .spacing(12)
        .into(),
    );

    let (tray_label, tray_color) = if !app.settings.enable_tray {
        ("OFF", theme::t().text_mute)
    } else if app.tray_available {
        ("CONNECTED", theme::t().positive)
    } else {
        ("UNAVAILABLE", theme::t().text_mute)
    };
    let (rpc_label, rpc_color) = match app.discord_rpc_status {
        DiscordRpcStatus::Connected => ("CONNECTED", theme::t().positive),
        DiscordRpcStatus::WaitingForDiscord => ("WAITING FOR DISCORD", theme::t().caution),
        DiscordRpcStatus::Rejected => ("INVALID APP ID", theme::t().warm),
        DiscordRpcStatus::Disabled => ("OFF", theme::t().text_mute),
    };
    let mut audio_rows = column![
        setting_row(
            "DIRECT ALSA VOLUME SYNC",
            "Mirrors hardware DAC mixer volume via a temporary PipeWire virtual sink or uses hardware control only.",
            theme::t().warm,
            pick_list(
                &BRIDGE_OPTS[..],
                Some(BridgeOption(app.settings.direct_volume_bridge)),
                Message::SetDirectBridge,
            )
            .text_size(12)
            .style(theme::pick_style)
            .menu_style(theme::pick_menu_style)
            .into(),
        ),
        setting_row(
            "STATUSNOTIFIER TRAY",
            "Shows a StatusNotifierItem system tray icon with quick playback controls (applies live).",
            theme::t().warm,
            orbit_tooltip(
                toggler(app.settings.enable_tray)
                    .style(theme::toggler_style)
                    .on_toggle(Message::ToggleTray),
                format!("STATUSNOTIFIER TRAY // {tray_label}"),
                tray_color,
                tooltip::Position::Top,
            ),
        ),
        setting_row(
            "MINIMIZE TO TRAY ON CLOSE",
            "Keeps music playing in the background when the main window is closed.",
            theme::t().warm,
            toggler(app.settings.minimize_to_tray == Some(true))
                .style(theme::toggler_style)
                .on_toggle(Message::ToggleMinimizeToTray)
                .into(),
        ),
        setting_row(
            "MPRIS MEDIA CONTROLS",
            "Exposes playback metadata and transport controls on D-Bus MPRIS (applies live).",
            theme::t().warm,
            toggler(app.settings.enable_mpris)
                .style(theme::toggler_style)
                .on_toggle(Message::ToggleMpris)
                .into(),
        ),
        setting_row(
            "DISCORD RICH PRESENCE",
            "Publishes the currently playing track and timestamps to Discord (applies live).",
            theme::t().warm,
            orbit_tooltip(
                toggler(app.settings.enable_discord_rpc)
                    .style(theme::toggler_style)
                    .on_toggle(Message::ToggleDiscordRpc),
                format!("DISCORD RICH PRESENCE // {rpc_label}"),
                rpc_color,
                tooltip::Position::Top,
            ),
        ),
    ]
    .spacing(12);
    if app.settings.enable_discord_rpc {
        audio_rows = audio_rows.push(setting_row(
            "DISCORD ALBUM ARTWORK",
            "Fetches public album cover URLs from enabled Online Artwork APIs for Discord Rich Presence.",
            theme::t().warm,
            toggler(app.settings.discord_fetch_artwork)
                .style(theme::toggler_style)
                .on_toggle(Message::ToggleDiscordArtwork)
                .into(),
        ));
    }
    audio_rows = audio_rows.push(setting_row(
        "AUTO-WATCH MUSIC FOLDERS",
        "Watches configured music folders for added, changed, or removed audio files.",
        theme::t().warm,
        toggler(app.settings.watch_folders)
            .style(theme::toggler_style)
            .on_toggle(Message::ToggleWatchFolders)
            .into(),
    ));
    audio_rows = audio_rows.push(setting_row(
        "SCAN ON STARTUP",
        "Full library scan when the app opens. Off by default for large libraries; RESCAN and the folder watcher still work.",
        theme::t().warm,
        toggler(app.settings.scan_on_startup)
            .style(theme::toggler_style)
            .on_toggle(Message::ToggleStartupScan)
            .into(),
    ));
    let (rg_status_label, rg_status_color) = if !app.settings.auto_replay_gain {
        ("OFF".to_owned(), theme::t().text_mute)
    } else if let Some(ver) = app.rsgain_version.as_deref() {
        (format!("READY // {ver}"), theme::t().positive)
    } else {
        ("RSGAIN NOT FOUND".to_owned(), theme::t().warm)
    };
    audio_rows = audio_rows.push(setting_row(
        "AUTO-SCAN REPLAYGAIN",
        "Automatically applies ReplayGain 2.0 tags with rsgain to newly added or auto-scanned tracks and quickly syncs library file stamps.",
        theme::t().warm,
        orbit_tooltip(
            toggler(app.settings.auto_replay_gain)
                .style(theme::toggler_style)
                .on_toggle(Message::ToggleAutoReplayGain),
            format!("AUTO-SCAN REPLAYGAIN // {rg_status_label}"),
            rg_status_color,
            tooltip::Position::Top,
        ),
    ));
    let audio_sys = orbit_section("AUDIO_&_SYSTEM", theme::t().warm, audio_rows.into());

    let discogs_has_token =
        rustygrade_linux::artwork_lookup::ArtworkProviders::from_settings(&app.settings)
            .discogs_ready();
    let (discogs_label, discogs_color) = if !app.settings.artwork_discogs {
        ("OFF", theme::t().text_mute)
    } else if discogs_has_token {
        ("READY", theme::t().positive)
    } else {
        ("TOKEN REQUIRED", theme::t().caution)
    };
    let mut artwork_rows = column![
        setting_row(
            "ITUNES",
            "Queries Apple iTunes Search API for album and track artwork (no API key required).",
            theme::t().positive,
            toggler(app.settings.artwork_itunes)
                .style(theme::toggler_style)
                .on_toggle(Message::ToggleArtworkItunes)
                .into(),
        ),
        setting_row(
            "DEEZER",
            "Queries Deezer Public API for album and track artwork (no API key required).",
            theme::t().positive,
            toggler(app.settings.artwork_deezer)
                .style(theme::toggler_style)
                .on_toggle(Message::ToggleArtworkDeezer)
                .into(),
        ),
        setting_row(
            "MUSICBRAINZ",
            "Queries MusicBrainz and Cover Art Archive for album release group artwork (album tags required).",
            theme::t().positive,
            toggler(app.settings.artwork_musicbrainz)
                .style(theme::toggler_style)
                .on_toggle(Message::ToggleArtworkMusicbrainz)
                .into(),
        ),
        setting_row(
            "DISCOGS",
            "Queries Discogs Database Search for CD, vinyl, and OST releases (requires a free Personal Access Token).",
            theme::t().positive,
            orbit_tooltip(
                toggler(app.settings.artwork_discogs)
                    .style(theme::toggler_style)
                    .on_toggle(Message::ToggleArtworkDiscogs),
                format!("DISCOGS // {discogs_label}"),
                discogs_color,
                tooltip::Position::Top,
            ),
        ),
    ]
    .spacing(12);
    if app.settings.artwork_discogs {
        artwork_rows = artwork_rows.push(discogs_token_row(app));
    }
    let artwork_apis = orbit_section("ONLINE_ARTWORK_APIS", theme::t().positive, artwork_rows.into());
    let artist_pictures = artist_pictures_section(app);

    let rg_scanning = app.scan.as_ref().is_some_and(|s| s.phase == "replaygain");
    let rg_btn_label = if rg_scanning {
        "SCANNING REPLAYGAIN..."
    } else {
        "SCAN REPLAYGAIN"
    };
    let (rg_tip, rg_tip_accent) = match app.rsgain_version.as_deref() {
        Some(ver) => (
            format!(
                "Scans the current library with {ver} (-18 LUFS, album gain, skip existing) and syncs file stamps."
            ),
            theme::t().active,
        ),
        None => (
            "Scans the current library with rsgain (install `rsgain` and make sure it is in PATH)."
                .to_owned(),
            theme::t().warm,
        ),
    };
    let rg_button = orbit_tooltip(
        button(text(theme::hud(rg_btn_label)).size(11).font(bold()))
            .padding([7, 14])
            .style(theme::ghost_button_style(rg_scanning))
            .on_press(Message::ScanReplayGain),
        rg_tip,
        rg_tip_accent,
        tooltip::Position::Top,
    );

    let library = orbit_section(
        "LIBRARY_SOURCES",
        theme::t().active,
        column![
            row![
                button(text(theme::hud("+ ADD FOLDERS")).size(11).font(bold()))
                    .padding([7, 14])
                    .style(theme::accent_button_style())
                    .on_press(Message::PickFolders),
                button(text(theme::hud("+ ADD FILES")).size(11).font(bold()))
                    .padding([7, 14])
                    .style(theme::ghost_button_style(false))
                    .on_press(Message::PickFiles),
                button(text(theme::hud("RESCAN ALL")).size(11).font(bold()))
                    .padding([7, 14])
                    .style(theme::ghost_button_style(false))
                    .on_press(Message::RescanLibrary),
                button(text(theme::hud("RESYNC COVERS")).size(11).font(bold()))
                    .padding([7, 14])
                    .style(theme::ghost_button_style(false))
                    .on_press(Message::ResyncCovers),
                rg_button,
                orbit_tooltip(
                    button(
                        text(theme::hud(
                            if app.lyrics_batch.as_ref().is_some_and(|b| b.running) {
                                "FETCHING LYRICS..."
                            } else {
                                "FETCH LYRICS"
                            },
                        ))
                        .size(11)
                        .font(bold()),
                    )
                    .padding([7, 14])
                    .style(theme::ghost_button_style(app.lyrics_batch.is_some()))
                    .on_press(Message::OpenLyricsBatchModal),
                    "Opens batch lyrics fetcher for multiple folders or audio files (LRCLIB, NetEase, KuGou & Lyrics.ovh)."
                        .to_owned(),
                    theme::t().positive,
                    tooltip::Position::Top,
                ),
            ]
            .spacing(8)
            .wrap()
            .vertical_spacing(8),
            folders_col,
        ]
        .spacing(12)
        .into(),
    );

    let mode_chip = |label: &'static str, on: bool, msg: Message| {
        button(
            container(text(theme::hud(label)).size(11).font(bold()))
                .width(Length::Fill)
                .align_x(Alignment::Center),
        )
        .width(Length::Fixed(104.0))
        .padding([7, 12])
        .style(theme::chip_style(on))
        .on_press(msg)
    };
    let merge_chip = orbit_tooltip(
        mode_chip(
            "MERGE",
            !app.backup_import_replace,
            Message::SetBackupImportReplace(false),
        ),
        "Merges imported playlists, favorites & smart rules into existing collections without overwriting local IDs."
            .to_owned(),
        theme::t().positive,
        tooltip::Position::Top,
    );
    let replace_chip = orbit_tooltip(
        mode_chip(
            "REPLACE",
            app.backup_import_replace,
            Message::SetBackupImportReplace(true),
        ),
        "Replaces all local playlists, favorites & smart rules with the backup (confirms first)."
            .to_owned(),
        theme::t().warm,
        tooltip::Position::Top,
    );
    let playlists_backup = orbit_section(
        "PLAYLISTS_&_BACKUP",
        theme::t().positive,
        column![
            setting_row(
                "ZIP IMPORT MODE",
                "Controls whether importing a .zip backup merges with local playlists and favorites or replaces them after confirmation.",
                theme::t().positive,
                row![merge_chip, replace_chip]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into(),
            ),
            row![
                orbit_tooltip(
                    button(
                        container(text(theme::hud("EXPORT COLLECTIONS (.ZIP)")).size(11).font(bold()))
                            .width(Length::Fill)
                            .align_x(Alignment::Center),
                    )
                    .width(Length::Fixed(240.0))
                    .padding([7, 12])
                    .style(theme::accent_button_style())
                    .on_press(Message::ExportCollectionsZipPick),
                    "Exports all playlists, favorites, smart playlists, and playlist covers into a portable .zip backup."
                        .to_owned(),
                    theme::t().positive,
                    tooltip::Position::Top,
                ),
                orbit_tooltip(
                    button(
                        container(text(theme::hud("IMPORT PLAYLIST / BACKUP")).size(11).font(bold()))
                            .width(Length::Fill)
                            .align_x(Alignment::Center),
                    )
                    .width(Length::Fixed(216.0))
                    .padding([7, 12])
                    .style(theme::ghost_button_style(false))
                    .on_press(Message::ImportBackupFromSettingsPick),
                    "Imports a .zip collections backup (using the selected ZIP Import Mode) or an .m3u / .m3u8 playlist."
                        .to_owned(),
                    theme::t().positive,
                    tooltip::Position::Top,
                ),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ]
        .spacing(12)
        .into(),
    );

    smooth(
        scrollable(
            column![
                telemetry,
                appearance,
                graphics,
                audio_sys,
                artwork_apis,
                artist_pictures,
                library,
                playlists_backup,
            ]
            .spacing(16)
            .padding(Padding::ZERO.right(10.0)),
        )
        .id(iced::widget::Id::new(SETTINGS_SCROLL))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::scroll_style),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustygrade_audio::BitPerfectKind;
    use rustygrade_linux::PowerProfile;

    #[test]
    fn power_telemetry_omits_fps_and_marks_anim_off() {
        let on = power_telemetry_value(PowerProfile::Performance, true);
        assert_eq!(on, "PERFORMANCE");
        assert!(!on.contains("FPS"));

        let off = power_telemetry_value(PowerProfile::PowerSaver, false);
        assert_eq!(off, "POWER-SAVER · ANIM OFF");
        assert!(!off.contains("FPS"));
    }

    #[test]
    fn audio_telemetry_uses_explicit_shared_and_direct_output_labels() {
        let (shared, _, _) = audio_telemetry_value(BitPerfectKind::Unknown, false, Some("44.1 KHZ"));
        assert_eq!(shared, "SHARED OUTPUT · 44.1 KHZ");

        let (shared_idle, _, _) = audio_telemetry_value(BitPerfectKind::Inactive, false, None);
        assert_eq!(shared_idle, "SHARED OUTPUT");

        let (direct, _, _) = audio_telemetry_value(BitPerfectKind::Direct, true, Some("96 KHZ"));
        assert_eq!(direct, "DIRECT OUTPUT · 96 KHZ");

        let (perfect, _, _) = audio_telemetry_value(BitPerfectKind::Perfect, true, Some("96 KHZ"));
        assert_eq!(perfect, "BIT-PERFECT · 96 KHZ");
    }
}
