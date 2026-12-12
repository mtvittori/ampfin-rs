//! The sync itself: the selection turned into songs, the plan against what the manifest says
//! is on the iPod, then removing, renaming, copying (two songs at a time), covers, lyrics
//! and playlists.

use super::convert::{self, Tags};
use super::paths::{self, on_volume};
use super::{estimate, looks_like_rockbox, space, Format, Kind, Manifest, ManifestItem, Selection, Source, Track};
use crate::api::{Accounts, Api};
use crate::library::Library;
use crate::models::AudioItem;
use futures_util::StreamExt;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Free space kept out of the way of the copy, for the file system's own bookkeeping.
const SPACE_MARGIN: i64 = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct PlaylistJob {
    pub name: String,
    pub track_ids: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Job {
    pub tracks: Vec<Track>,
    pub playlists: Vec<PlaylistJob>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Phase {
    #[default]
    Preparing,
    Removing,
    Copying,
    Playlists,
}

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub phase: Phase,
    pub done: usize,
    pub total: usize,
    pub current_title: Option<String>,
    pub bytes: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub added: usize,
    pub removed: usize,
    pub renamed: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
    /// Set when the sync stopped before the end: not enough space, iPod unplugged, cancelled.
    pub stop_reason: Option<String>,
}

// MARK: - Selection → songs

/// The songs of an artist or album entry, from the library.
pub fn entry_items<'a>(library: &'a Library, kind: Kind, item_id: &str, name: &str) -> Vec<&'a AudioItem> {
    match kind {
        Kind::Album => library.album_tracks(item_id),
        Kind::Artist => {
            // The id of a merged artist is the one of its best photo and can change with the
            // merge rules: the name finds it again.
            let artist = library.artists().iter().find(|a| a.id == item_id).or_else(|| library.artist_named(name));
            artist.map(|a| library.tracks_by_artist(a)).unwrap_or_default()
        }
        Kind::Playlist => Vec::new(),
    }
}

/// The newest albums' songs.
pub fn recent_album_items(library: &Library, count: usize) -> Vec<&AudioItem> {
    let mut albums: Vec<_> = library.albums.iter().collect();
    albums.sort_by(|a, b| b.date_created.cmp(&a.date_created));
    albums.into_iter().take(count).flat_map(|a| library.album_tracks(&a.id)).collect()
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    pub tracks: usize,
    pub bytes: i64,
}

/// Track count and estimated size of every entry and source (by `Entry::key` and
/// `Source::stats_key`), and of the whole selection with a song in two places counted once.
/// Playlists and the recently played songs come from what the caller already fetched.
pub fn stats<'a>(
    library: &'a Library,
    selection: &Selection,
    playlist_items: &'a HashMap<String, Vec<AudioItem>>,
    recent_played: &'a [AudioItem],
) -> (HashMap<String, Stats>, Stats) {
    let format = selection.format;
    let size = |t: &AudioItem| estimate(t.container_name().as_deref(), t.duration(), format);
    let mut result = HashMap::new();
    let mut union: HashMap<&'a str, i64> = HashMap::new();
    let mut groups: Vec<(String, Vec<&'a AudioItem>, bool)> = Vec::new();
    for entry in &selection.entries {
        let items: Vec<&AudioItem> = match entry.kind {
            Kind::Playlist => playlist_items.get(&entry.item_id).map(|l| l.iter().collect()).unwrap_or_default(),
            kind => entry_items(library, kind, &entry.item_id, &entry.name),
        };
        groups.push((entry.key(), items, true));
    }
    for source in Source::ALL {
        let items: Vec<&AudioItem> = match source {
            Source::Favorites => library.favorite_tracks(),
            Source::RecentAlbums => recent_album_items(library, selection.recent_albums_count),
            Source::RecentPlayed => recent_played.iter().take(selection.recent_played_count).collect(),
        };
        // Switched-off sources show their count too, so the user sees what turning one on adds.
        groups.push((source.stats_key(), items, selection.is_on(source)));
    }
    for (key, items, counted) in groups {
        result.insert(key, Stats { tracks: items.len(), bytes: items.iter().map(|t| size(t)).sum() });
        if counted {
            for item in items {
                union.insert(item.id.as_str(), size(item));
            }
        }
    }
    let total = Stats { tracks: union.len(), bytes: union.values().sum() };
    (result, total)
}

fn make_track(library: &Library, item: &AudioItem, album_songs: &HashMap<&str, i32>, album_discs: &HashMap<&str, i32>) -> Track {
    let album = item.album_id.as_deref().and_then(|id| library.album(id));
    let raw_album_artist = album
        .and_then(|a| a.album_artist.clone())
        .or_else(|| item.album_artists.as_ref().and_then(|l| l.first()).map(|a| a.name.clone()))
        .or_else(|| library.artist_name(item).map(str::to_string))
        .unwrap_or_else(|| "Artista sconosciuto".into());
    // The merged name, so "Florence + The Machine" and "Florence + the Machine" share a folder.
    let album_artist = library.artist_named(&raw_album_artist).map(|a| a.name.clone()).unwrap_or(raw_album_artist);
    let artist = item.artists.as_ref().filter(|a| !a.is_empty()).map(|a| a.join(", ")).unwrap_or_else(|| album_artist.clone());
    let album_id = item.album_id.as_deref();
    Track {
        id: item.id.clone(),
        title: item.name.clone(),
        artist,
        album_artist,
        album: album.map(|a| a.name.clone()).or_else(|| item.album.clone()),
        album_id: item.album_id.clone(),
        genre: item.genres.as_ref().and_then(|g| g.first().cloned()),
        year: album.and_then(|a| a.production_year).or(item.production_year),
        track_number: item.index_number,
        track_total: album_id.and_then(|id| album_songs.get(id).copied()),
        disc: item.parent_index_number,
        disc_count: album_id.and_then(|id| album_discs.get(id).copied()).unwrap_or(1),
        container: item.container_name(),
        duration: item.duration(),
        date_created: item.date_created.clone(),
    }
}

/// Songs of every entry and source, in selection order. `Err` names what couldn't be read:
/// the sync must not go on then, or the songs of those entries would look unselected.
/// `library` should be fresh from the server.
pub async fn resolve(
    accounts: &Accounts,
    library: &Library,
    selection: &Selection,
    disabled_libraries: &[String],
) -> Result<Job, Vec<String>> {
    if library.is_empty() && !selection.is_empty() {
        return Err(vec!["libreria non ancora caricata".into()]);
    }
    let mut failed: Vec<String> = Vec::new();
    let mut items: Vec<AudioItem> = Vec::new();
    let mut playlists: Vec<PlaylistJob> = Vec::new();

    for entry in &selection.entries {
        match entry.kind {
            // The playlist is read with the account it came from: another user's playlists
            // are not always visible to the main one.
            Kind::Playlist => match accounts.get(entry.owner.as_deref()) {
                Some(api) => match api.playlist_items(&entry.item_id).await {
                    Ok(songs) => {
                        playlists.push(PlaylistJob { name: entry.name.clone(), track_ids: songs.iter().map(|s| s.id.clone()).collect() });
                        items.extend(songs);
                    }
                    Err(_) => failed.push(entry.name.clone()),
                },
                None => failed.push(entry.name.clone()),
            },
            kind => {
                let songs = entry_items(library, kind, &entry.item_id, &entry.name);
                if songs.is_empty() {
                    failed.push(entry.name.clone());
                }
                items.extend(songs.into_iter().cloned());
            }
        }
    }
    for source in selection.enabled_sources() {
        let songs: Option<Vec<AudioItem>> = match source {
            Source::Favorites => Some(library.favorite_tracks().into_iter().cloned().collect()),
            Source::RecentAlbums => {
                let songs = recent_album_items(library, selection.recent_albums_count);
                (!library.albums.is_empty()).then(|| songs.into_iter().cloned().collect())
            }
            Source::RecentPlayed => {
                let played = Library::recently_played(accounts, disabled_libraries, selection.recent_played_count).await;
                (!accounts.is_empty()).then_some(played)
            }
        };
        match songs {
            Some(songs) => {
                if !songs.is_empty() {
                    playlists.push(PlaylistJob { name: source.playlist_name(), track_ids: songs.iter().map(|s| s.id.clone()).collect() });
                }
                items.extend(songs);
            }
            None => failed.push(source.title().to_string()),
        }
    }
    if !failed.is_empty() {
        return Err(failed);
    }

    // How many songs and discs each album has in the library, for "3/12" and "disc 1/2".
    let mut album_songs: HashMap<&str, i32> = HashMap::new();
    let mut album_discs: HashMap<&str, i32> = HashMap::new();
    for item in &library.tracks {
        if let Some(album_id) = item.album_id.as_deref() {
            *album_songs.entry(album_id).or_insert(0) += 1;
            let discs = album_discs.entry(album_id).or_insert(1);
            *discs = (*discs).max(item.parent_index_number.unwrap_or(1));
        }
    }
    let mut seen = HashSet::new();
    let tracks = items
        .iter()
        .filter(|item| seen.insert(item.id.clone()))
        .map(|item| make_track(library, item, &album_songs, &album_discs))
        .collect();
    Ok(Job { tracks, playlists })
}

/// A selection that covers what the manifest says is on the iPod: one album entry per album
/// with at least one song there. For an iPod filled from another machine.
pub fn selection_from_manifest(library: &Library, manifest: &Manifest) -> (Vec<super::Entry>, usize) {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    let mut unknown = 0;
    let mut ids: Vec<&String> = manifest.items.keys().collect();
    ids.sort();
    for id in ids {
        let Some(album) = library.track(id).and_then(|t| t.album_id.as_deref()).and_then(|a| library.album(a)) else {
            unknown += 1;
            continue;
        };
        if seen.insert(album.id.clone()) {
            entries.push(super::Entry { kind: Kind::Album, item_id: album.id.clone(), name: album.name.clone(), owner: None });
        }
    }
    entries.sort_by_key(|e| e.name.to_lowercase());
    (entries, unknown)
}

// MARK: - Plan

/// What a sync would do, worked out without touching the iPod.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub additions: Vec<(Track, String)>,
    pub moves: Vec<(Track, String, ManifestItem)>,
    pub removals: Vec<(String, ManifestItem)>,
    pub unchanged: usize,
    /// On the iPod, no longer selected, and left there because removing is off.
    pub kept: usize,
    /// Estimated bytes of the additions.
    pub needed: i64,
    /// Bytes freed by what leaves or is replaced.
    pub reclaimed: i64,
}

impl Plan {
    pub fn extra_bytes(&self) -> i64 {
        self.needed - self.reclaimed
    }

    pub fn is_noop(&self) -> bool {
        self.additions.is_empty() && self.moves.is_empty() && self.removals.is_empty()
    }
}

/// Whether a file already on the iPod was made in another format than the one wanted now.
fn needs_redo(format: Format, old_format: &str, track: &Track) -> bool {
    if format.bitrate().is_none() {
        return old_format != "copy";
    }
    if track.is_convertible_lossless() {
        return old_format != format.raw();
    }
    // An .m4a may have been converted (it was ALAC) or not (it was AAC): only the first kind
    // depends on the bitrate.
    if track.is_ambiguous_m4a() {
        return old_format != "copy" && old_format != format.raw();
    }
    old_format != "copy"
}

pub fn make_plan(volume: &Path, manifest: &Manifest, tracks: &[Track], format: Format, remove_unselected: bool) -> Plan {
    make_plan_with_matches(volume, manifest, tracks, format, remove_unselected, &HashMap::new(), false, false)
}

pub fn make_plan_with_matches(
    volume: &Path,
    manifest: &Manifest,
    tracks: &[Track],
    format: Format,
    remove_unselected: bool,
    user_matches: &HashMap<String, String>,
    skip_duplicates: bool,
    heal_duplicates: bool,
) -> Plan {
    let mut seen = HashSet::new();
    let unique: Vec<Track> = tracks
        .iter()
        .filter(|t| seen.insert(t.id.clone()))
        .filter(|t| !((skip_duplicates || heal_duplicates) && user_matches.contains_key(&t.id)))
        .cloned()
        .collect();
    let planned = paths::plan(&unique, format);
    let wanted: HashSet<&str> = planned.iter().map(|(t, _)| t.id.as_str()).collect();
    let mut plan = Plan::default();
    let mut unselected: Vec<(String, ManifestItem)> =
        manifest.items.iter().filter(|(id, _)| !wanted.contains(id.as_str())).map(|(id, item)| (id.clone(), item.clone())).collect();
    unselected.sort_by(|a, b| a.1.path.cmp(&b.1.path));
    if remove_unselected {
        plan.removals = unselected;
    } else if heal_duplicates {
        for (id, item) in unselected {
            if user_matches.contains_key(&id) {
                plan.removals.push((id, item));
            } else {
                plan.kept += 1;
            }
        }
    } else {
        plan.kept = unselected.len();
    }
    for (track, base) in planned {
        let old = manifest.items.get(&track.id).filter(|old| paths::is_ours(&old.path) && on_volume(volume, &old.path).exists());
        let Some(old) = old else {
            plan.additions.push((track, base));
            continue;
        };
        if needs_redo(format, &old.format, &track) {
            plan.additions.push((track, base));
            continue;
        }
        let wanted_path = format!("{base}.{}", paths::extension(&old.path));
        if wanted_path.to_lowercase() != old.path.to_lowercase() {
            plan.moves.push((track, base, old.clone()));
        } else {
            plan.unchanged += 1;
        }
    }
    plan.needed = plan.additions.iter().map(|(t, _)| t.estimated_bytes(format)).sum();
    plan.reclaimed = plan.removals.iter().map(|(_, item)| item.size).sum::<i64>()
        + plan.additions.iter().map(|(t, _)| manifest.items.get(&t.id).map(|i| i.size).unwrap_or(0)).sum::<i64>();
    plan
}

// MARK: - Worker

enum Outcome {
    Added { bytes: i64, note: Option<String> },
    Skipped(String),
    Failed(String),
    Fatal(String),
    Cancelled,
}

struct Worker<'a> {
    volume: PathBuf,
    format: Format,
    api: &'a Api,
    manifest: tokio::sync::Mutex<Manifest>,
    /// Held while the manifest is written: two songs finishing together must not race on the
    /// temporary file (one would rename it away under the other's feet).
    saving: tokio::sync::Mutex<()>,
    claimed_covers: Mutex<HashSet<String>>,
    temp: PathBuf,
    counter: AtomicU64,
    cancel: Arc<AtomicBool>,
    state: Mutex<Progress>,
    on_progress: &'a (dyn Fn(Progress) + Send + Sync),
}

impl Worker<'_> {
    fn report(&self, change: impl FnOnce(&mut Progress)) {
        let snapshot = {
            let mut state = self.state.lock().unwrap();
            change(&mut state);
            state.clone()
        };
        (self.on_progress)(snapshot);
    }

    fn file(&self, path: &str) -> PathBuf {
        on_volume(&self.volume, path)
    }

    fn exists(&self, path: &str) -> bool {
        self.file(path).exists()
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn temp_file(&self, ext: &str) -> PathBuf {
        self.temp.join(format!("{}-{}.{ext}", std::process::id(), self.counter.fetch_add(1, Ordering::Relaxed)))
    }

    /// Written whole through a temporary file, so a cut cable leaves the old one intact.
    async fn save(&self) -> Result<(), String> {
        let _saving = self.saving.lock().await;
        let data = serde_json::to_vec(&*self.manifest.lock().await).map_err(|e| e.to_string())?;
        let path = self.file(paths::MANIFEST);
        let tmp = self.file("/Musica/.ampfin-ipod.json.tmp");
        tokio::fs::write(&tmp, data).await.map_err(|e| e.to_string())?;
        tokio::fs::rename(&tmp, &path).await.map_err(|e| e.to_string())
    }

    /// Deletes a song and its `.lrc`. Only called with paths from the manifest.
    fn remove(&self, path: &str) {
        if !paths::is_ours(path) {
            return;
        }
        for file in [path.to_string(), paths::lyrics_path(path)] {
            let _ = std::fs::remove_file(self.file(&file));
            let _ = std::fs::remove_file(self.file(&paths::apple_double(&file)));
        }
    }

    fn tags(track: &Track) -> Tags {
        Tags {
            title: track.title.clone(),
            artist: Some(track.artist.clone()),
            album: track.album.clone(),
            album_artist: Some(track.album_artist.clone()),
            genre: track.genre.clone(),
            year: track.year,
            track_number: track.track_number,
            track_total: track.track_total,
            disc: track.disc,
            disc_total: (track.disc_count > 1).then_some(track.disc_count),
        }
    }

    async fn add(&self, track: &Track, base: &str) -> Outcome {
        if self.cancelled() {
            return Outcome::Cancelled;
        }
        self.report(|p| p.current_title = Some(track.title.clone()));
        let mut cleanup: Vec<PathBuf> = Vec::new();
        let outcome = self.add_inner(track, base, &mut cleanup).await;
        for file in cleanup {
            let _ = tokio::fs::remove_file(file).await;
        }
        match outcome {
            Ok(outcome) => outcome,
            Err(_) if self.cancelled() => Outcome::Cancelled,
            Err(_) if !looks_like_rockbox(&self.volume) => Outcome::Fatal(
                "L'iPod è stato scollegato durante la copia. Ricollegalo e sincronizza di nuovo: riparte da dove era arrivato.".into(),
            ),
            Err(e) => Outcome::Failed(e),
        }
    }

    async fn add_inner(&self, track: &Track, base: &str, cleanup: &mut Vec<PathBuf>) -> Result<Outcome, String> {
        // The original, into the cache; it is deleted as soon as this song is done.
        let download = self.temp_file("download");
        cleanup.push(download.clone());
        let (source_size, mime) = self.api.download_original(&track.id, &download).await.map_err(|e| e.to_string())?;
        let mut ext = track.original_extension().or_else(|| extension_for(mime.as_deref())).unwrap_or_else(|| "audio".into());
        // Decoders look at the extension, which the temporary download doesn't have.
        let original = self.temp_file(&ext);
        tokio::fs::rename(&download, &original).await.map_err(|e| e.to_string())?;
        cleanup.push(original.clone());
        if self.cancelled() {
            return Ok(Outcome::Cancelled);
        }

        let mut file = original.clone();
        let mut effective = "copy".to_string();
        let mut note = None;
        if let Some(bitrate) = self.format.bitrate() {
            if (track.is_convertible_lossless() || track.is_ambiguous_m4a())
                && convert::is_lossless(&original, track.container.as_deref()).await
            {
                let converted = self.temp_file("m4a");
                cleanup.push(converted.clone());
                match convert::convert_to_aac(&original, &converted, bitrate, &Self::tags(track)).await {
                    Ok(()) => {
                        file = converted;
                        ext = "m4a".into();
                        effective = self.format.raw().to_string();
                    }
                    // Better the original than nothing; the next sync tries again.
                    Err(e) => note = Some(format!("copiato senza conversione ({e})")),
                }
            }
        }
        if self.cancelled() {
            return Ok(Outcome::Cancelled);
        }

        let path = format!("{base}.{ext}");
        if !paths::is_ours(&path) {
            return Ok(Outcome::Failed("nome non valido".into()));
        }
        let old = self.manifest.lock().await.items.get(&track.id).cloned();
        // A file that isn't in the manifest is the user's: left alone.
        if self.exists(&path) && old.as_ref().map(|o| o.path.to_lowercase()) != Some(path.to_lowercase()) {
            return Ok(Outcome::Skipped("c'è già un file con lo stesso nome sull'iPod, non lo tocco".into()));
        }

        let size = tokio::fs::metadata(&file).await.map(|m| m.len() as i64).unwrap_or(source_size as i64);
        if let Some((free, _)) = space(&self.volume) {
            if (free as i64) < size + SPACE_MARGIN {
                return Ok(Outcome::Fatal(
                    "Spazio esaurito sull'iPod: la sincronizzazione si è fermata. Togli qualcosa dalla selezione.".into(),
                ));
            }
        }

        // Written under a temporary name and renamed, so a cut cable never leaves half a song.
        let destination = self.file(&path);
        if let Some(folder) = destination.parent() {
            tokio::fs::create_dir_all(folder).await.map_err(|e| e.to_string())?;
        }
        let mut part = destination.as_os_str().to_owned();
        part.push(".ampfin-part");
        let part = PathBuf::from(part);
        let _ = tokio::fs::remove_file(&part).await;
        let copied = async {
            tokio::fs::copy(&file, &part).await?;
            tokio::fs::rename(&part, &destination).await
        }
        .await;
        if let Err(e) = copied {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(e.to_string());
        }
        // The old file of a format change, when it has another name.
        if let Some(old) = &old {
            if old.path.to_lowercase() != path.to_lowercase() {
                self.remove(&old.path);
            }
        }

        self.write_lyrics(track, &path).await;
        self.ensure_cover(track).await;

        self.manifest.lock().await.items.insert(
            track.id.clone(),
            ManifestItem { path, format: effective, size, source_size: source_size as i64, source_date: track.date_created.clone() },
        );
        self.save().await?;
        Ok(Outcome::Added { bytes: size, note })
    }

    /// A `.lrc` next to the song when the server has timed lyrics; nothing otherwise.
    async fn write_lyrics(&self, track: &Track, path: &str) {
        let Ok(lines) = self.api.lyrics(&track.id).await else { return };
        if !lines.iter().any(|l| l.start.is_some()) {
            return;
        }
        let mut text = String::new();
        for line in &lines {
            let Some(start) = line.start else { continue };
            let centis = (start.max(0.0) * 100.0).round() as i64;
            text.push_str(&format!("[{:02}:{:02}.{:02}]{}\n", centis / 6000, centis / 100 % 60, centis % 100, line.text));
        }
        let _ = tokio::fs::write(self.file(&paths::lyrics_path(path)), text).await;
    }

    /// `cover.jpg` in the album's folder: a small baseline JPEG, once per folder.
    async fn ensure_cover(&self, track: &Track) {
        let Some(album_id) = &track.album_id else { return };
        let folder = paths::album_folder(track);
        if !self.claimed_covers.lock().unwrap().insert(folder.clone()) {
            return;
        }
        let path = format!("{folder}/cover.jpg");
        // Already there: ours from before, or the user's own.
        if self.exists(&path) {
            return;
        }
        let Ok(data) = self.api.image(album_id, 400).await else { return };
        let Ok(Ok(jpeg)) = tokio::task::spawn_blocking(move || convert::cover_jpeg(&data, 200)).await else { return };
        let _ = tokio::fs::create_dir_all(self.file(&folder)).await;
        if tokio::fs::write(self.file(&path), jpeg).await.is_ok() {
            let mut manifest = self.manifest.lock().await;
            if !manifest.covers.contains(&folder) {
                manifest.covers.push(folder);
            }
        }
    }

    /// Removes folders that hold nothing but our `cover.jpg` (and Finder's leftovers), then
    /// their artist folder if that ended up empty too. Never goes above /Musica.
    async fn prune_folders(&self, folders: HashSet<String>) {
        let mut manifest = self.manifest.lock().await;
        let mut pending: Vec<String> = folders.into_iter().collect();
        let mut visited = HashSet::new();
        while let Some(folder) = pending.pop() {
            if !folder.starts_with("/Musica/") || !visited.insert(folder.clone()) {
                continue;
            }
            let dir = self.file(&folder);
            let Ok(read) = std::fs::read_dir(&dir) else { continue };
            let names: Vec<String> = read.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            let own_cover = manifest.covers.contains(&folder);
            let junk = |name: &String| (own_cover && name == "cover.jpg") || name == ".DS_Store" || name.starts_with("._");
            if !names.iter().all(junk) {
                continue;
            }
            for name in &names {
                let _ = std::fs::remove_file(dir.join(name));
            }
            let _ = std::fs::remove_dir(&dir);
            manifest.covers.retain(|c| c != &folder);
            pending.push(paths::parent(&folder).to_string());
        }
    }

    /// Deletes the `._` companions macOS left next to the files this app manages, and only
    /// those: a `._` whose file isn't ours stays.
    async fn remove_apple_doubles(&self) {
        let manifest = self.manifest.lock().await;
        let mut managed: HashMap<String, HashSet<String>> = HashMap::new();
        let mut manage = |path: &str| {
            if paths::is_ours(path) {
                managed.entry(paths::parent(path).to_string()).or_default().insert(paths::file_name(path).to_lowercase());
            }
        };
        manage(paths::MANIFEST);
        for item in manifest.items.values() {
            manage(&item.path);
            manage(&paths::lyrics_path(&item.path));
        }
        for folder in &manifest.covers {
            manage(&format!("{folder}/cover.jpg"));
        }
        for playlist in &manifest.playlists {
            manage(playlist);
        }
        for (folder, names) in managed {
            let dir = self.file(&folder);
            let Ok(read) = std::fs::read_dir(&dir) else { continue };
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.strip_prefix("._").is_some_and(|rest| names.contains(&rest.to_lowercase())) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }

    /// `/Playlists/<Name>.m3u8` for every playlist of the job. The ones written before and no
    /// longer wanted go, when `remove_old` is on.
    async fn write_playlists(&self, job: &Job, remove_old: bool, user_matches: &HashMap<String, String>, summary: &mut Summary) {
        let by_id: HashMap<&str, &Track> = job.tracks.iter().map(|t| (t.id.as_str(), t)).collect();
        let mut manifest = self.manifest.lock().await;
        let old: Vec<String> = manifest.playlists.clone();
        if let Err(e) = std::fs::create_dir_all(self.file(paths::PLAYLISTS)) {
            summary.errors.push(format!("Playlist: {e}"));
            return;
        }
        let mut written: Vec<String> = Vec::new();
        let mut used = HashSet::new();
        for playlist in &job.playlists {
            let clean = paths::sanitize(&playlist.name, 100);
            let mut name = clean.clone();
            let mut n = 2;
            while !used.insert(name.to_lowercase()) {
                name = format!("{clean} ({n})");
                n += 1;
            }
            let path = format!("{}/{name}.m3u8", paths::PLAYLISTS);
            // Someone else's playlist with this name stays as it is.
            if self.exists(&path) && !old.contains(&path) {
                summary.errors.push(format!("Playlist “{}”: esiste già una playlist con questo nome sull'iPod, non la tocco", playlist.name));
                continue;
            }
            let mut text = String::from("#EXTM3U\n");
            for id in &playlist.track_ids {
                let Some(track) = by_id.get(id.as_str()) else { continue };
                let Some(file_path) = manifest.items.get(id).map(|i| i.path.as_str()).or_else(|| user_matches.get(id).map(String::as_str)) else {
                    continue;
                };
                text.push_str(&format!("#EXTINF:{},{} - {}\n{}\n", track.duration.round() as i64, track.artist, track.title, file_path));
            }
            match std::fs::write(self.file(&path), text) {
                Ok(()) => written.push(path),
                Err(e) => summary.errors.push(format!("Playlist “{}”: {e}", playlist.name)),
            }
            self.report(|p| p.done += 1);
        }
        for path in old {
            if written.contains(&path) {
                continue;
            }
            if remove_old && paths::is_ours(&path) {
                let _ = std::fs::remove_file(self.file(&path));
                let _ = std::fs::remove_file(self.file(&paths::apple_double(&path)));
            } else if self.exists(&path) {
                written.push(path);
            }
        }
        manifest.playlists = written;
    }
}

fn extension_for(mime: Option<&str>) -> Option<String> {
    Some(
        match mime? {
            "audio/flac" | "audio/x-flac" => "flac",
            "audio/mpeg" | "audio/mp3" => "mp3",
            "audio/mp4" | "audio/x-m4a" | "audio/aac" => "m4a",
            "audio/ogg" | "application/ogg" => "ogg",
            "audio/opus" => "opus",
            "audio/wav" | "audio/x-wav" => "wav",
            "audio/aiff" | "audio/x-aiff" => "aiff",
            _ => return None,
        }
        .to_string(),
    )
}

/// Asks the kernel to write everything out to the iPod.
fn flush(volume: &Path) {
    use std::os::fd::AsRawFd;
    if let Ok(dir) = std::fs::File::open(volume) {
        unsafe { libc::syncfs(dir.as_raw_fd()) };
    }
}

/// Runs the sync. `cancel` stops it between two steps; a song being copied is finished or
/// dropped whole, never left in half.
pub async fn run(
    volume: &Path,
    api: &Api,
    job: &Job,
    format: Format,
    remove_unselected: bool,
    cancel: Arc<AtomicBool>,
    on_progress: &(dyn Fn(Progress) + Send + Sync),
) -> Summary {
    run_with_matches(volume, api, job, format, remove_unselected, &HashMap::new(), false, false, cancel, on_progress).await
}

/// Runs the sync with optional duplicate skipping and healing against pre-existing user files.
#[allow(clippy::too_many_arguments)]
pub async fn run_with_matches(
    volume: &Path,
    api: &Api,
    job: &Job,
    format: Format,
    remove_unselected: bool,
    user_matches: &HashMap<String, String>,
    skip_duplicates: bool,
    heal_duplicates: bool,
    cancel: Arc<AtomicBool>,
    on_progress: &(dyn Fn(Progress) + Send + Sync),
) -> Summary {
    let mut summary = Summary::default();
    if !looks_like_rockbox(volume) {
        summary.stop_reason = Some("L'iPod non è collegato.".into());
        return summary;
    }
    // The manifest: an unreadable one stops everything, rather than being overwritten.
    let loaded = match Manifest::read(volume) {
        Ok(manifest) => manifest.unwrap_or_default(),
        Err(_) => {
            summary.stop_reason = Some(format!("Non riesco a leggere {} sull'iPod: non lo sovrascrivo.", paths::MANIFEST));
            return summary;
        }
    };
    if let Err(e) = std::fs::create_dir_all(on_volume(volume, paths::MUSIC)) {
        summary.stop_reason = Some(format!("Non riesco a scrivere sull'iPod: {e}"));
        return summary;
    }
    // Leftovers of an interrupted run.
    let temp = crate::config::cache_dir().join("ipod-tmp");
    let _ = std::fs::remove_dir_all(&temp);
    if let Err(e) = std::fs::create_dir_all(&temp) {
        summary.stop_reason = Some(format!("Non riesco a creare {}: {e}", temp.display()));
        return summary;
    }

    let plan = make_plan_with_matches(volume, &loaded, &job.tracks, format, remove_unselected, user_matches, skip_duplicates, heal_duplicates);
    summary.skipped = plan.unchanged;

    // Does it fit? Space freed by what leaves counts.
    if let Some((free, _)) = space(volume) {
        if plan.extra_bytes() + SPACE_MARGIN > free as i64 {
            summary.stop_reason = Some(format!(
                "Non c'è abbastanza spazio sull'iPod: servono circa {} e ne restano {}. Togli qualcosa dalla selezione.",
                super::size_text(plan.extra_bytes()),
                super::size_text(free as i64)
            ));
            return summary;
        }
    }

    let worker = Worker {
        volume: volume.to_path_buf(),
        format,
        api,
        manifest: tokio::sync::Mutex::new(loaded),
        saving: tokio::sync::Mutex::new(()),
        claimed_covers: Mutex::new(HashSet::new()),
        temp: temp.clone(),
        counter: AtomicU64::new(0),
        cancel,
        state: Mutex::new(Progress::default()),
        on_progress,
    };

    // 1. Songs no longer selected.
    worker.report(|p| *p = Progress { phase: Phase::Removing, total: plan.removals.len(), ..Progress::default() });
    let mut touched: HashSet<String> = HashSet::new();
    for (index, (id, item)) in plan.removals.iter().enumerate() {
        if worker.cancelled() {
            break;
        }
        worker.remove(&item.path);
        touched.insert(paths::parent(&item.path).to_string());
        worker.manifest.lock().await.items.remove(id);
        summary.removed += 1;
        worker.report(|p| p.done = index + 1);
        if index % 25 == 24 {
            let _ = worker.save().await;
        }
    }
    // 2. Files whose name changed (the album was renamed, the artists merged…).
    for (track, base, old) in &plan.moves {
        if worker.cancelled() {
            break;
        }
        let new_path = format!("{base}.{}", paths::extension(&old.path));
        let moved = (|| -> std::io::Result<()> {
            if let Some(folder) = worker.file(&new_path).parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::rename(worker.file(&old.path), worker.file(&new_path))
        })();
        match moved {
            Ok(()) => {
                let _ = std::fs::remove_file(worker.file(&paths::apple_double(&old.path)));
                let old_lyrics = paths::lyrics_path(&old.path);
                if worker.exists(&old_lyrics) {
                    let _ = std::fs::rename(worker.file(&old_lyrics), worker.file(&paths::lyrics_path(&new_path)));
                }
                let mut item = old.clone();
                item.path = new_path;
                worker.manifest.lock().await.items.insert(track.id.clone(), item);
                touched.insert(paths::parent(&old.path).to_string());
                worker.ensure_cover(track).await;
                summary.renamed += 1;
            }
            Err(e) => summary.errors.push(format!("{}: non riesco a rinominarlo ({e})", track.title)),
        }
    }
    let _ = worker.save().await;
    worker.prune_folders(touched).await;

    // 3. Songs to add, two at a time.
    worker.report(|p| *p = Progress { phase: Phase::Copying, total: plan.additions.len(), ..Progress::default() });
    let mut stop: Option<String> = None;
    {
        let worker = &worker;
        let additions = &plan.additions;
        let mut outcomes = futures_util::stream::iter(0..additions.len())
            .map(|i| async move { (&additions[i].0, worker.add(&additions[i].0, &additions[i].1).await) })
            .buffer_unordered(2);
        while let Some((track, outcome)) = outcomes.next().await {
            match outcome {
                Outcome::Added { bytes, note } => {
                    summary.added += 1;
                    if let Some(note) = note {
                        summary.errors.push(format!("{}: {note}", track.title));
                    }
                    worker.report(|p| {
                        p.done += 1;
                        p.bytes += bytes;
                    });
                }
                Outcome::Skipped(reason) => {
                    summary.skipped += 1;
                    summary.errors.push(format!("{}: {reason}", track.title));
                    worker.report(|p| p.done += 1);
                }
                Outcome::Failed(reason) => {
                    summary.errors.push(format!("{}: {reason}", track.title));
                    worker.report(|p| p.done += 1);
                }
                Outcome::Fatal(reason) => {
                    stop.get_or_insert(reason);
                    // The songs still waiting return at once.
                    worker.cancel.store(true, Ordering::Relaxed);
                }
                Outcome::Cancelled => {}
            }
        }
    }
    let _ = worker.save().await;
    let _ = std::fs::remove_dir_all(&temp);
    if stop.is_none() && worker.cancelled() {
        stop = Some("Sincronizzazione annullata.".into());
    }
    if stop.is_some() {
        summary.stop_reason = stop;
        worker.remove_apple_doubles().await;
        flush(volume);
        return summary;
    }

    // 4. Playlists.
    worker.report(|p| *p = Progress { phase: Phase::Playlists, total: job.playlists.len(), ..Progress::default() });
    worker.write_playlists(job, remove_unselected, user_matches, &mut summary).await;
    if let Err(e) = worker.save().await {
        summary.errors.push(format!("Manifest: {e}"));
    }
    worker.remove_apple_doubles().await;
    flush(volume);
    summary
}
