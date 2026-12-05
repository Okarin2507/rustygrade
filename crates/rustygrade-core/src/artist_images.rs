//! Artist pictures fetched online for the Artists tab, kept in `~/.rustygrade/artists`.
//!
//! - One `a_<sha256 prefix of the artist key>.jpg` per artist, cropped square (cards and the
//!   page header are square) and re-encoded to at most [`ARTIST_IMAGE_EDGE`] px. The artist key is the folded name the Artists tab opens a page
//!   with, so an artist keeps its picture across rescans and renames of its albums.
//! - `misses.json` (camelCase) remembers artists no service had a picture for, so the tab does
//!   not ask again every time it opens; they are retried after [`MISS_RETRY_SECS`].
//!
//! The folder is separate from `covers/`, whose sweep deletes every file no album or playlist
//! references. Nothing here touches the network; `rustygrade-linux` downloads and the app saves.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::covers::{CoverError, ImageLimits, encode_capped_jpeg, sha256_hex_prefix};
use crate::json_store::save_atomic_bytes;
use crate::paths::CoverPaths;

/// Longest edge of a stored artist picture: the artist page header at 2× scale.
pub const ARTIST_IMAGE_EDGE: u32 = 600;
/// How long an artist without a picture is left alone before it is looked up again.
pub const MISS_RETRY_SECS: u64 = 30 * 24 * 60 * 60;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn artist_image_dir() -> PathBuf {
    CoverPaths::app_dir().join("artists")
}

/// Where the picture of the artist with this key lives (whether or not it exists).
pub fn artist_image_path(key: &str) -> PathBuf {
    artist_image_dir().join(format!("a_{}.jpg", sha256_hex_prefix(key.as_bytes())))
}

/// The largest square of an image: centred across, and a quarter of the way down a portrait
/// photo rather than halfway, where the face usually is.
fn square(img: image::DynamicImage) -> image::DynamicImage {
    let (w, h) = (img.width(), img.height());
    let side = w.min(h);
    if w == h || side == 0 {
        return img;
    }
    let x = (w - side) / 2;
    let y = (h - side) / 4;
    img.crop_imm(x, y, side, side)
}

/// Decodes `bytes`, crops them square, fits them within [`ARTIST_IMAGE_EDGE`], and atomically
/// writes the JPEG to [`artist_image_path`]. Blocking.
pub fn save_artist_image(key: &str, bytes: &[u8]) -> Result<PathBuf, CoverError> {
    if !ImageLimits::is_sane_bytes(bytes) {
        return Err(CoverError::InsaneImage);
    }
    let img = image::load_from_memory(bytes).map_err(|e| CoverError::Image(e.to_string()))?;
    let jpeg = encode_capped_jpeg(&square(img), ARTIST_IMAGE_EDGE, 90)?;
    let dest = artist_image_path(key);
    let dir = artist_image_dir();
    fs::create_dir_all(&dir)?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".a_tmp.{}.{seq}", std::process::id()));
    if let Err(e) = fs::write(&tmp, &jpeg).and_then(|()| fs::rename(&tmp, &dest)) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(dest)
}

/// Removes every cached artist picture (`a_*.jpg`) and `misses.json` from `~/.rustygrade/artists`
/// so artists are looked up again on the next visit. Blocking.
pub fn clear_artist_images() -> std::io::Result<usize> {
    let dir = artist_image_dir();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let is_managed = (name.starts_with("a_") && name.ends_with(".jpg"))
            || name.starts_with(".a_tmp.")
            || name == "misses.json"
            || name == "misses.json.bak";
        if is_managed && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Artists no service had a picture for, by key, with the Unix time of the lookup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistImageMisses {
    #[serde(default)]
    pub misses: BTreeMap<String, u64>,
}

impl ArtistImageMisses {
    fn path() -> PathBuf {
        artist_image_dir().join("misses.json")
    }

    /// Reads `misses.json`; a missing or unreadable file is an empty list (it is only a cache).
    pub fn load() -> Self {
        fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        save_atomic_bytes(&Self::path(), None, &bytes)
    }

    /// Whether `key` missed recently enough that it should not be looked up yet.
    pub fn is_fresh(&self, key: &str, now: u64) -> bool {
        self.misses
            .get(key)
            .is_some_and(|&at| now.saturating_sub(at) < MISS_RETRY_SECS)
    }

    /// Drops misses old enough to be retried, so the file doesn't grow forever.
    pub fn prune(&mut self, now: u64) {
        self.misses
            .retain(|_, at| now.saturating_sub(*at) < MISS_RETRY_SECS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::with_test_app_dir;
    use crate::test_util::{TempDir, solid_png};

    #[test]
    fn pictures_are_saved_capped_under_a_stable_name() {
        let dir = TempDir::new("artist-images");
        with_test_app_dir(dir.path(), || {
            let path = save_artist_image("daft punk", &solid_png(1000, 800, [10, 20, 30])).unwrap();
            assert_eq!(path, artist_image_path("daft punk"));
            assert!(path.starts_with(dir.path().join("artists")));
            assert_ne!(path, artist_image_path("daft punk "));
            let img = image::open(&path).unwrap();
            assert_eq!((img.width(), img.height()), (600, 600));
            // No temp file is left behind.
            let names: Vec<_> = fs::read_dir(artist_image_dir()).unwrap().collect();
            assert_eq!(names.len(), 1);
            assert!(save_artist_image("x", b"not an image").is_err());
        });
    }

    #[test]
    fn portraits_keep_their_upper_part() {
        let mut img = image::RgbImage::from_pixel(100, 300, image::Rgb([0, 0, 0]));
        // A white band where the face is (rows 75..175 of a 100×300 portrait).
        for y in 75..175 {
            for x in 0..100 {
                img.put_pixel(x, y, image::Rgb([255, 255, 255]));
            }
        }
        let sq = square(image::DynamicImage::ImageRgb8(img));
        assert_eq!((sq.width(), sq.height()), (100, 100));
        assert_eq!(sq.to_rgb8().get_pixel(50, 50).0, [255, 255, 255]);
        let wide = square(image::DynamicImage::new_rgb8(300, 100));
        assert_eq!((wide.width(), wide.height()), (100, 100));
    }

    #[test]
    fn misses_round_trip_and_expire() {
        let dir = TempDir::new("artist-misses");
        with_test_app_dir(dir.path(), || {
            assert_eq!(ArtistImageMisses::load(), ArtistImageMisses::default());
            let mut m = ArtistImageMisses::default();
            m.misses.insert("nobody".to_owned(), 1_000);
            m.misses.insert("old".to_owned(), 1);
            m.save().unwrap();
            let mut back = ArtistImageMisses::load();
            assert_eq!(back, m);
            let now = 1 + MISS_RETRY_SECS;
            assert!(back.is_fresh("nobody", now));
            assert!(!back.is_fresh("old", now));
            assert!(!back.is_fresh("someone", now));
            back.prune(now);
            assert_eq!(back.misses.keys().collect::<Vec<_>>(), ["nobody"]);
        });
    }

    #[test]
    fn clear_artist_images_removes_pictures_and_misses_but_keeps_unrelated_files() {
        let dir = TempDir::new("artist-clear");
        with_test_app_dir(dir.path(), || {
            let pic = save_artist_image("daft punk", &solid_png(100, 100, [1, 2, 3])).unwrap();
            let mut m = ArtistImageMisses::default();
            m.misses.insert("nobody".to_owned(), 100);
            m.save().unwrap();
            let keep = artist_image_dir().join("notes.txt");
            fs::write(&keep, b"keep").unwrap();

            let removed = clear_artist_images().unwrap();
            assert!(removed >= 2);
            assert!(!pic.exists());
            assert_eq!(ArtistImageMisses::load(), ArtistImageMisses::default());
            assert!(keep.exists());
        });
    }
}
