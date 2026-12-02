use std::path::PathBuf;

#[cfg(feature = "portal")]
fn filter_with_globs(label: &str, exts: &[&str]) -> ashpd::desktop::file_chooser::FileFilter {
    let mut filter = ashpd::desktop::file_chooser::FileFilter::new(label);
    for ext in exts {
        filter = filter
            .glob(&format!("*.{}", ext.to_ascii_lowercase()))
            .glob(&format!("*.{}", ext.to_ascii_uppercase()));
    }
    filter
}

/// Opens a native Linux folder chooser via XDG Desktop Portal (`ashpd`) when enabled,
/// keeping Wayland dialogs sandbox-compatible without GTK or X11 dependencies.
#[cfg(feature = "portal")]
pub async fn pick_music_folders() -> Result<Vec<PathBuf>, String> {
    use ashpd::desktop::ResponseError;
    use ashpd::desktop::file_chooser::SelectedFiles;

    let req = SelectedFiles::open_file()
        .title("Add Music Folders")
        .directory(true)
        .multiple(true)
        .send()
        .await
        .map_err(|e| format!("XDG Portal file chooser request failed: {e}"))?;

    match req.response() {
        Ok(response) => Ok(uris_to_local_paths(response.uris())),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(Vec::new()),
        Err(e) => Err(format!("Folder selection failed: {e}")),
    }
}

/// Opens a native Linux file chooser for audio tracks via XDG Desktop Portal.
#[cfg(feature = "portal")]
pub async fn pick_music_files() -> Result<Vec<PathBuf>, String> {
    use ashpd::desktop::ResponseError;
    use ashpd::desktop::file_chooser::SelectedFiles;

    const EXTS: &[&str] = &[
        "flac", "mp3", "wav", "ogg", "opus", "m4a", "aac", "wma", "aiff", "alac", "wv", "ape",
        "dsf", "dff",
    ];
    let filter = filter_with_globs("Audio Files", EXTS);

    let req = SelectedFiles::open_file()
        .title("Add Music Files")
        .multiple(true)
        .filter(filter)
        .send()
        .await
        .map_err(|e| format!("XDG Portal file chooser request failed: {e}"))?;

    match req.response() {
        Ok(response) => Ok(uris_to_local_paths(response.uris())),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(Vec::new()),
        Err(e) => Err(format!("Audio file selection failed: {e}")),
    }
}

/// Opens a native Linux file chooser for a single cover image via XDG Desktop Portal.
#[cfg(feature = "portal")]
pub async fn pick_cover_image() -> Result<Option<PathBuf>, String> {
    use ashpd::desktop::ResponseError;
    use ashpd::desktop::file_chooser::SelectedFiles;

    let filter = filter_with_globs("Images", &["jpg", "jpeg", "png", "webp"]);

    let req = SelectedFiles::open_file()
        .title("Choose Cover Image")
        .multiple(false)
        .filter(filter)
        .send()
        .await
        .map_err(|e| format!("XDG Portal file chooser request failed: {e}"))?;

    match req.response() {
        Ok(response) => Ok(uris_to_local_paths(response.uris()).into_iter().next()),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
        Err(e) => Err(format!("Image selection failed: {e}")),
    }
}

/// Opens a native Linux file chooser for importing `.m3u8`, `.m3u`, or `.zip` playlist/backup files.
#[cfg(feature = "portal")]
pub async fn pick_playlist_import_file() -> Result<Option<PathBuf>, String> {
    use ashpd::desktop::ResponseError;
    use ashpd::desktop::file_chooser::SelectedFiles;

    let all_supported = filter_with_globs("Playlists & Backups", &["m3u8", "m3u", "zip"]);
    let m3u_only = filter_with_globs("M3U Playlists", &["m3u8", "m3u"]);
    let zip_only = filter_with_globs("Rustygrade Backups", &["zip"]);

    let req = SelectedFiles::open_file()
        .title("Import Playlist or Backup")
        .multiple(false)
        .filter(all_supported)
        .filter(m3u_only)
        .filter(zip_only)
        .send()
        .await
        .map_err(|e| format!("XDG Portal file chooser request failed: {e}"))?;

    match req.response() {
        Ok(response) => Ok(uris_to_local_paths(response.uris()).into_iter().next()),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
        Err(e) => Err(format!("Playlist import selection failed: {e}")),
    }
}

/// Opens a native Linux save-file dialog for exporting `.m3u8` or `.zip` playlists/backups.
#[cfg(feature = "portal")]
pub async fn pick_playlist_export_file(
    suggested_name: String,
    is_zip: bool,
) -> Result<Option<PathBuf>, String> {
    use ashpd::desktop::ResponseError;
    use ashpd::desktop::file_chooser::SelectedFiles;

    let make_filter = || {
        if is_zip {
            filter_with_globs("Rustygrade Backup Archive (*.zip)", &["zip"])
        } else {
            filter_with_globs("Extended M3U8 Playlist (*.m3u8)", &["m3u8"])
        }
    };

    let title = if is_zip {
        "Export Rustygrade Archive"
    } else {
        "Export M3U8 Playlist"
    };

    let req = SelectedFiles::save_file()
        .title(title)
        .current_name(suggested_name.as_str())
        .filter(make_filter())
        .current_filter(make_filter())
        .send()
        .await
        .map_err(|e| format!("XDG Portal save dialog request failed: {e}"))?;

    match req.response() {
        Ok(response) => Ok(uris_to_local_paths(response.uris())
            .into_iter()
            .next()
            .map(|p| {
                let (path, appended) = ensure_export_extension(p, is_zip);
                if appended {
                    avoid_overwrite(path)
                } else {
                    path
                }
            })),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
        Err(e) => Err(format!("Export destination selection failed: {e}")),
    }
}

/// Opens a native Linux file chooser for importing Parametric EQ files (`.txt` Equalizer APO / Squig.link, `.json`).
#[cfg(feature = "portal")]
pub async fn pick_peq_import_file() -> Result<Option<PathBuf>, String> {
    use ashpd::desktop::ResponseError;
    use ashpd::desktop::file_chooser::SelectedFiles;

    let all_supported = filter_with_globs("Parametric EQ Files", &["txt", "json"]);
    let apo_only = filter_with_globs("Equalizer APO / Squig.link (*.txt)", &["txt"]);
    let json_only = filter_with_globs("PEQ JSON (*.json)", &["json"]);

    let req = SelectedFiles::open_file()
        .title("Import Parametric EQ")
        .multiple(false)
        .filter(all_supported)
        .filter(apo_only)
        .filter(json_only)
        .send()
        .await
        .map_err(|e| format!("XDG Portal file chooser request failed: {e}"))?;

    match req.response() {
        Ok(response) => Ok(uris_to_local_paths(response.uris()).into_iter().next()),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
        Err(e) => Err(format!("PEQ import selection failed: {e}")),
    }
}

/// Opens a native Linux save-file dialog for exporting Parametric EQ in Equalizer APO / Squig.link `.txt` format.
#[cfg(feature = "portal")]
pub async fn pick_peq_export_file(suggested_name: String) -> Result<Option<PathBuf>, String> {
    use ashpd::desktop::ResponseError;
    use ashpd::desktop::file_chooser::SelectedFiles;

    let make_filter = || filter_with_globs("Equalizer APO / Squig.link (*.txt)", &["txt"]);

    let req = SelectedFiles::save_file()
        .title("Export Parametric EQ")
        .current_name(suggested_name.as_str())
        .filter(make_filter())
        .current_filter(make_filter())
        .send()
        .await
        .map_err(|e| format!("XDG Portal save dialog request failed: {e}"))?;

    match req.response() {
        Ok(response) => Ok(uris_to_local_paths(response.uris())
            .into_iter()
            .next()
            .map(|p| {
                let (path, appended) = ensure_txt_extension(p);
                if appended {
                    avoid_overwrite(path)
                } else {
                    path
                }
            })),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
        Err(e) => Err(format!("PEQ export destination selection failed: {e}")),
    }
}

/// Whether the desktop prefers a dark UI. "No preference" reads as dark, the app's own default.
#[cfg(feature = "portal")]
fn prefers_dark(scheme: ashpd::desktop::settings::ColorScheme) -> bool {
    !matches!(
        scheme,
        ashpd::desktop::settings::ColorScheme::PreferLight
    )
}

/// Follows the desktop's light/dark preference (`org.freedesktop.appearance color-scheme`): sends
/// `true` for dark, first the current value and then every change. Sends nothing when the portal is
/// missing. Returns at once; the portal is asked in the background.
#[cfg(feature = "portal")]
pub fn watch_color_scheme() -> tokio::sync::mpsc::UnboundedReceiver<bool> {
    use futures_util::StreamExt;

    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let settings = match ashpd::desktop::settings::Settings::new().await {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!(error = %e, "Settings portal unavailable");
                return;
            }
        };
        // Subscribe before the first read so no change in between is missed.
        let changes = settings.receive_color_scheme_changed().await;
        if let Ok(scheme) = settings.color_scheme().await
            && tx.send(prefers_dark(scheme)).is_err()
        {
            return;
        }
        let Ok(changes) = changes else {
            return;
        };
        let mut changes = std::pin::pin!(changes);
        loop {
            tokio::select! {
                _ = tx.closed() => break,
                next = changes.next() => match next {
                    Some(scheme) => {
                        if tx.send(prefers_dark(scheme)).is_err() {
                            break;
                        }
                    }
                    None => break,
                },
            }
        }
    });
    rx
}

/// Reads the desktop's light/dark preference before the UI starts, so the first frame already has
/// the right colors. Uses its own D-Bus connection and gives up after `timeout`.
#[cfg(feature = "portal")]
pub fn prefers_dark_blocking(timeout: std::time::Duration) -> Option<bool> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let dark = rt.block_on(async {
        tokio::time::timeout(timeout, async {
            let conn = zbus::Connection::session().await.ok()?;
            let settings = ashpd::desktop::settings::Settings::with_connection(conn)
                .await
                .ok()?;
            settings.color_scheme().await.ok().map(prefers_dark)
        })
        .await
        .ok()
        .flatten()
    });
    rt.shutdown_background();
    dark
}

#[cfg(not(feature = "portal"))]
pub fn watch_color_scheme() -> tokio::sync::mpsc::UnboundedReceiver<bool> {
    tokio::sync::mpsc::unbounded_channel().1
}

#[cfg(not(feature = "portal"))]
pub fn prefers_dark_blocking(_timeout: std::time::Duration) -> Option<bool> {
    None
}

#[cfg(any(feature = "portal", test))]
fn ensure_txt_extension(path: PathBuf) -> (PathBuf, bool) {
    if is_document_portal_path(&path) {
        return (path, false);
    }
    let has_txt = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
    if has_txt {
        return (path, false);
    }
    let mut os = path.into_os_string();
    os.push(".txt");
    (PathBuf::from(os), true)
}

#[cfg(any(feature = "portal", test))]
fn is_document_portal_path(path: &std::path::Path) -> bool {
    use std::path::Component;
    let mut comps = path.components();
    matches!(
        (comps.next(), comps.next(), comps.next(), comps.next(), comps.next()),
        (
            Some(Component::RootDir),
            Some(Component::Normal(run)),
            Some(Component::Normal(user)),
            Some(Component::Normal(_uid)),
            Some(Component::Normal(doc)),
        ) if run == "run" && user == "user" && doc == "doc"
    )
}

/// Ensures an export path ends with a supported extension unless it came from the document portal,
/// returning `(path, appended)` so callers only avoid overwrites when we synthesized a new filename.
#[cfg(any(feature = "portal", test))]
fn ensure_export_extension(path: PathBuf, is_zip: bool) -> (PathBuf, bool) {
    if is_document_portal_path(&path) {
        return (path, false);
    }
    let ext = path.extension().and_then(|e| e.to_str());
    let has_valid = if is_zip {
        ext.is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    } else {
        ext.is_some_and(|e| e.eq_ignore_ascii_case("m3u8") || e.eq_ignore_ascii_case("m3u"))
    };
    if has_valid {
        return (path, false);
    }
    let mut os = path.into_os_string();
    os.push(if is_zip { ".zip" } else { ".m3u8" });
    (PathBuf::from(os), true)
}

/// The portal only confirmed the name the user typed; if we appended an extension and that
/// file already exists, pick a free `name (n).ext` rather than silently overwriting it.
#[cfg(any(feature = "portal", test))]
fn avoid_overwrite(path: PathBuf) -> PathBuf {
    if is_document_portal_path(&path) || !path.exists() {
        return path;
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("export")
        .to_owned();
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_owned();
    for n in 1..1000 {
        let name = if ext.is_empty() {
            format!("{stem} ({n})")
        } else {
            format!("{stem} ({n}).{ext}")
        };
        let cand = path.with_file_name(name);
        if !cand.exists() {
            return cand;
        }
    }
    path
}

#[cfg(feature = "portal")]
fn uris_to_local_paths(uris: &[ashpd::Uri]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for uri in uris {
        if let Some(path) = rustygrade_core::CoverPaths::to_local_path(Some(uri.as_str())) {
            paths.push(path);
        }
    }
    paths
}

#[cfg(not(feature = "portal"))]
pub async fn pick_music_folders() -> Result<Vec<PathBuf>, String> {
    Err("XDG Desktop Portal support was disabled at compile time".to_owned())
}

#[cfg(not(feature = "portal"))]
pub async fn pick_music_files() -> Result<Vec<PathBuf>, String> {
    Err("XDG Desktop Portal support was disabled at compile time".to_owned())
}

#[cfg(not(feature = "portal"))]
pub async fn pick_cover_image() -> Result<Option<PathBuf>, String> {
    Err("XDG Desktop Portal support was disabled at compile time".to_owned())
}

#[cfg(not(feature = "portal"))]
pub async fn pick_playlist_import_file() -> Result<Option<PathBuf>, String> {
    Err("XDG Desktop Portal support was disabled at compile time".to_owned())
}

#[cfg(not(feature = "portal"))]
pub async fn pick_playlist_export_file(
    _suggested_name: String,
    _is_zip: bool,
) -> Result<Option<PathBuf>, String> {
    Err("XDG Desktop Portal support was disabled at compile time".to_owned())
}

#[cfg(not(feature = "portal"))]
pub async fn pick_peq_import_file() -> Result<Option<PathBuf>, String> {
    Err("XDG Desktop Portal support was disabled at compile time".to_owned())
}

#[cfg(not(feature = "portal"))]
pub async fn pick_peq_export_file(_suggested_name: String) -> Result<Option<PathBuf>, String> {
    Err("XDG Desktop Portal support was disabled at compile time".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_extension_and_overwrite_handling() {
        let dir = std::env::temp_dir().join(format!("rg-ovw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("mix.m3u8");
        assert_eq!(avoid_overwrite(p.clone()), p);
        std::fs::write(&p, b"x").unwrap();
        assert_eq!(avoid_overwrite(p.clone()), dir.join("mix (1).m3u8"));
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(
            ensure_export_extension(PathBuf::from("/home/okarin/Music/mix"), false),
            (PathBuf::from("/home/okarin/Music/mix.m3u8"), true)
        );
        assert_eq!(
            ensure_export_extension(PathBuf::from("/home/okarin/Music/my.mix"), true),
            (PathBuf::from("/home/okarin/Music/my.mix.zip"), true)
        );
        assert_eq!(
            ensure_export_extension(PathBuf::from("/home/okarin/Music/MIX.M3U"), false),
            (PathBuf::from("/home/okarin/Music/MIX.M3U"), false)
        );
        assert_eq!(
            ensure_export_extension(PathBuf::from("/home/okarin/Music/backup.ZIP"), true),
            (PathBuf::from("/home/okarin/Music/backup.ZIP"), false)
        );
        assert_eq!(
            ensure_export_extension(PathBuf::from("/run/user/1000/doc/deadbeef/mix"), false),
            (PathBuf::from("/run/user/1000/doc/deadbeef/mix"), false)
        );
        assert_eq!(
            ensure_txt_extension(PathBuf::from("/home/okarin/Music/harman")),
            (PathBuf::from("/home/okarin/Music/harman.txt"), true)
        );
        assert_eq!(
            ensure_txt_extension(PathBuf::from("/home/okarin/Music/harman.TXT")),
            (PathBuf::from("/home/okarin/Music/harman.TXT"), false)
        );
        assert_eq!(
            ensure_txt_extension(PathBuf::from("/run/user/1000/doc/deadbeef/harman")),
            (PathBuf::from("/run/user/1000/doc/deadbeef/harman"), false)
        );
    }
}
