//! Sync of a chosen part of the library onto an iPod running Rockbox. Port of the Mac
//! app's sync: same folders, same file names and the same manifest
//! (`/Musica/.ampfin-ipod.json`), so the iPod can be synced from either machine.

pub mod check;
pub mod convert;
pub mod paths;
pub mod sync;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

// MARK: - Format

/// What lossless files become on the iPod. Lossy files (mp3, m4a, aac, ogg, opus) are copied
/// as they are in every case: converting them again would only lose quality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Aac256,
    Aac192,
    #[default]
    Original,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Original, Format::Aac256, Format::Aac192];

    /// The name in the manifest, the same the Mac app writes.
    pub fn raw(self) -> &'static str {
        match self {
            Format::Aac256 => "aac256",
            Format::Aac192 => "aac192",
            Format::Original => "original",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Aac256 => "AAC 256 kbps",
            Format::Aac192 => "AAC 192 kbps",
            Format::Original => "Originale (nessuna conversione)",
        }
    }

    /// Bits per second of the AAC encoder; None when nothing is converted.
    pub fn bitrate(self) -> Option<u32> {
        match self {
            Format::Aac256 => Some(256_000),
            Format::Aac192 => Some(192_000),
            Format::Original => None,
        }
    }
}

impl std::fmt::Display for Format {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

// MARK: - Songs

/// A song with everything the sync needs.
#[derive(Debug, Clone)]
pub struct Track {
    pub id: String,
    pub title: String,
    /// The performer(s), for the tags.
    pub artist: String,
    /// Names the folder: the merged album artist.
    pub album_artist: String,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub track_number: Option<i32>,
    pub track_total: Option<i32>,
    pub disc: Option<i32>,
    pub disc_count: i32,
    /// Lowercase container of the original ("flac", "mp3", "m4a").
    pub container: Option<String>,
    pub duration: f64,
    pub date_created: Option<String>,
}

const CONVERTIBLE_LOSSLESS: [&str; 6] = ["flac", "alac", "wav", "wave", "aif", "aiff"];

impl Track {
    pub fn is_convertible_lossless(&self) -> bool {
        self.container.as_deref().is_some_and(|c| CONVERTIBLE_LOSSLESS.contains(&c))
    }

    /// An .m4a is AAC or ALAC; only the file says which.
    pub fn is_ambiguous_m4a(&self) -> bool {
        matches!(self.container.as_deref(), Some("m4a") | Some("mp4"))
    }

    /// File extension of the original, from the container Jellyfin reports.
    pub fn original_extension(&self) -> Option<String> {
        let container = self.container.as_deref()?;
        Some(
            match container {
                "m4a" | "mp4" | "m4b" | "alac" => "m4a",
                "ogg" | "oga" => "ogg",
                "wave" => "wav",
                "aif" => "aiff",
                other => other,
            }
            .to_string(),
        )
    }

    /// The extension the file will most likely get under `format`.
    pub fn expected_extension(&self, format: Format) -> String {
        if format.bitrate().is_some() && self.is_convertible_lossless() {
            return "m4a".into();
        }
        self.original_extension().unwrap_or_else(|| "m4a".into())
    }

    /// Bytes on the iPod, a rough guess: songs are not downloaded to measure them.
    pub fn estimated_bytes(&self, format: Format) -> i64 {
        estimate(self.container.as_deref(), self.duration, format)
    }
}

pub fn estimate(container: Option<&str>, duration: f64, format: Format) -> i64 {
    let seconds = duration.max(0.0);
    if container.is_some_and(|c| CONVERTIBLE_LOSSLESS.contains(&c)) {
        // FLAC of CD audio runs around 850 kbps.
        let bits = format.bitrate().unwrap_or(850_000) as f64;
        return (seconds * bits / 8.0) as i64;
    }
    (seconds * 256_000.0 / 8.0) as i64
}

// MARK: - Selection

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Artist,
    Album,
    Playlist,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Artist => "Artista",
            Kind::Album => "Album",
            Kind::Playlist => "Playlist",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Entry {
    pub kind: Kind,
    /// Jellyfin id. For an artist it is the id of the merged entry, which can change when the
    /// merge rules do: the sync looks the artist up by `name` when the id is gone.
    pub item_id: String,
    pub name: String,
    /// The account a playlist was read from: its songs are asked for with that token. Empty
    /// for albums and artists, and for selections written before accounts existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

impl Entry {
    pub fn key(&self) -> String {
        format!("{:?}:{}", self.kind, self.item_id).to_lowercase()
    }
}

/// Sources that are worked out again at every sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Favorites,
    RecentAlbums,
    RecentPlayed,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::Favorites, Source::RecentAlbums, Source::RecentPlayed];

    pub fn title(self) -> &'static str {
        match self {
            Source::Favorites => "Preferiti",
            Source::RecentAlbums => "Aggiunti di recente",
            Source::RecentPlayed => "Ascoltati di recente",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Source::Favorites => "Brani e album con il cuore (dall'app iOS/Mac)",
            Source::RecentAlbums => "Gli ultimi album entrati in libreria",
            Source::RecentPlayed => "Gli ultimi brani che hai ascoltato",
        }
    }

    /// Choices for "how many", empty when the source has no number.
    pub fn count_choices(self) -> &'static [usize] {
        match self {
            Source::Favorites => &[],
            Source::RecentAlbums => &[10, 25, 50],
            Source::RecentPlayed => &[50, 100, 200],
        }
    }

    pub fn stats_key(self) -> String {
        format!("auto:{self:?}").to_lowercase()
    }

    /// Playlist written to /Playlists for the source.
    pub fn playlist_name(self) -> String {
        format!("Ampfin - {}", self.title())
    }
}

/// What the user marked to put on the iPod, and how.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Selection {
    #[serde(default)]
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub favorites_on: bool,
    #[serde(default)]
    pub recent_albums_on: bool,
    #[serde(default)]
    pub recent_played_on: bool,
    #[serde(default = "default_recent_albums")]
    pub recent_albums_count: usize,
    #[serde(default = "default_recent_played")]
    pub recent_played_count: usize,
    #[serde(default)]
    pub format: Format,
    /// Songs this app put on the iPod and that are no longer selected are deleted. Off until
    /// the user turns it on: the iPod may have been filled from another machine, whose
    /// selection this one doesn't know.
    #[serde(default)]
    pub remove_unselected: bool,
}

fn default_recent_albums() -> usize {
    25
}

fn default_recent_played() -> usize {
    100
}

impl Default for Selection {
    fn default() -> Self {
        Selection {
            entries: Vec::new(),
            favorites_on: false,
            recent_albums_on: false,
            recent_played_on: false,
            recent_albums_count: default_recent_albums(),
            recent_played_count: default_recent_played(),
            format: Format::default(),
            remove_unselected: false,
        }
    }
}

impl Selection {
    fn path() -> PathBuf {
        crate::config::config_dir().join("ipod.json")
    }

    pub fn load() -> Selection {
        std::fs::read(Self::path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = crate::config::write_atomic(&Self::path(), &serde_json::to_vec_pretty(self).unwrap_or_default());
    }

    pub fn contains(&self, kind: Kind, id: &str) -> bool {
        self.entries.iter().any(|e| e.kind == kind && e.item_id == id)
    }

    pub fn toggle(&mut self, kind: Kind, id: &str, name: &str, owner: Option<&str>) {
        if self.contains(kind, id) {
            self.entries.retain(|e| !(e.kind == kind && e.item_id == id));
        } else {
            self.entries.push(Entry {
                kind,
                item_id: id.to_string(),
                name: name.to_string(),
                owner: owner.map(str::to_string),
            });
        }
        self.save();
    }

    pub fn is_on(&self, source: Source) -> bool {
        match source {
            Source::Favorites => self.favorites_on,
            Source::RecentAlbums => self.recent_albums_on,
            Source::RecentPlayed => self.recent_played_on,
        }
    }

    pub fn set_on(&mut self, source: Source, on: bool) {
        match source {
            Source::Favorites => self.favorites_on = on,
            Source::RecentAlbums => self.recent_albums_on = on,
            Source::RecentPlayed => self.recent_played_on = on,
        }
        self.save();
    }

    pub fn count(&self, source: Source) -> usize {
        match source {
            Source::Favorites => 0,
            Source::RecentAlbums => self.recent_albums_count,
            Source::RecentPlayed => self.recent_played_count,
        }
    }

    pub fn set_count(&mut self, source: Source, count: usize) {
        match source {
            Source::Favorites => {}
            Source::RecentAlbums => self.recent_albums_count = count,
            Source::RecentPlayed => self.recent_played_count = count,
        }
        self.save();
    }

    pub fn enabled_sources(&self) -> Vec<Source> {
        Source::ALL.into_iter().filter(|s| self.is_on(*s)).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.enabled_sources().is_empty()
    }
}

// MARK: - Manifest

/// Every file this app (or the Mac one) put on the iPod. Only those are ever deleted, so the
/// user's own music in /Musica is never touched.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default = "one")]
    pub version: i32,
    #[serde(default)]
    pub items: HashMap<String, ManifestItem>,
    /// Folders where the app wrote `cover.jpg`.
    #[serde(default)]
    pub covers: Vec<String>,
    #[serde(default)]
    pub playlists: Vec<String>,
}

fn one() -> i32 {
    1
}

impl Default for Manifest {
    fn default() -> Self {
        Manifest { version: 1, items: HashMap::new(), covers: Vec::new(), playlists: Vec::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestItem {
    /// From the volume root, e.g. "/Musica/Arctic Monkeys/2013 - AM/01 Do I Wanna Know.m4a".
    pub path: String,
    /// "copy" for a file put there as it is, otherwise the format it was converted to.
    pub format: String,
    pub size: i64,
    pub source_size: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_date: Option<String>,
}

impl Manifest {
    /// `Ok(None)` when the iPod has no manifest yet; an unreadable one is an error, so it is
    /// never overwritten.
    pub fn read(volume: &Path) -> Result<Option<Manifest>, String> {
        let path = paths::on_volume(volume, paths::MANIFEST);
        if !path.exists() {
            return Ok(None);
        }
        let data = std::fs::read(&path).map_err(|e| e.to_string())?;
        serde_json::from_slice(&data).map(Some).map_err(|e| e.to_string())
    }

    pub fn total_bytes(&self) -> i64 {
        self.items.values().map(|i| i.size).sum()
    }
}

// MARK: - Volume

/// A mounted iPod: a volume with `.rockbox` at its root.
#[derive(Debug, Clone, PartialEq)]
pub struct Volume {
    pub root: PathBuf,
    pub device: String,
    pub name: String,
    pub free: u64,
    pub total: u64,
}

fn unescape_mount(field: &str) -> String {
    // /proc/mounts writes a space as \040, a tab as \011…
    let mut out = Vec::new();
    let bytes = field.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() {
            if let Ok(code) = u8::from_str_radix(&field[i + 1..i + 4], 8) {
                out.push(code);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn looks_like_rockbox(root: &Path) -> bool {
    root.join(".rockbox").is_dir()
}

/// Free and total bytes of the file system holding `path`.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    Some((stat.f_bavail as u64 * stat.f_frsize as u64, stat.f_blocks as u64 * stat.f_frsize as u64))
}

/// The first mounted volume that looks like a Rockbox player.
pub fn find_volume() -> Option<Volume> {
    let mounts = std::fs::read_to_string("/proc/mounts").ok()?;
    for line in mounts.lines() {
        let mut fields = line.split(' ');
        let (Some(device), Some(mount)) = (fields.next(), fields.next()) else { continue };
        if !device.starts_with("/dev/") {
            continue;
        }
        let root = PathBuf::from(unescape_mount(mount));
        if !["/run/media/", "/media/", "/mnt/"].iter().any(|p| root.starts_with(p)) || !looks_like_rockbox(&root) {
            continue;
        }
        let (free, total) = space(&root).unwrap_or((0, 0));
        let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "iPod".into());
        return Some(Volume { root, device: device.to_string(), name, free, total });
    }
    None
}

/// Flushes and unmounts the iPod, so the cable can be pulled.
pub fn eject(volume: &Volume) -> Result<(), String> {
    let out = std::process::Command::new("udisksctl")
        .args(["unmount", "-b", &volume.device])
        .output()
        .map_err(|e| format!("udisksctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn size_text(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9).replace('.', ",")
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", b / 1e3)
    }
}
