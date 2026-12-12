//! The whole music library in memory: songs, albums and the merged artists, with the
//! lookups the screens and the iPod sync need. Kept on disk for a start without network.

use crate::api::{Accounts, ApiError, ApiResult, AppBackup};
use crate::merge::{self, ArtistIndex, MergeRules};
use crate::models::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

#[derive(Serialize, Deserialize)]
struct Cached {
    tracks: Vec<AudioItem>,
    albums: Vec<AlbumItem>,
    artists: Vec<ArtistItem>,
}

/// Favorites of the iOS/Mac app (kept in its backup on the server, not as Jellyfin favorites).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Favorites {
    pub albums: HashSet<String>,
    pub tracks: HashSet<String>,
}

impl Favorites {
    fn path() -> std::path::PathBuf {
        crate::config::config_dir().join("favorites.json")
    }

    pub fn load() -> Favorites {
        std::fs::read(Self::path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = crate::config::write_atomic(&Self::path(), &serde_json::to_vec(self).unwrap_or_default());
    }

    /// Hearts of another user, added to the ones already here (the iPod shows them together).
    pub fn merge_backup(&mut self, backup: &AppBackup) {
        self.albums.extend(backup.favorite_albums.iter().cloned());
        self.tracks.extend(backup.favorite_tracks.iter().cloned());
    }
}

/// A playlist on the server and the account it was read from: its songs are asked for with
/// that account's token, which is what makes playlists of other users work.
#[derive(Debug, Clone)]
pub struct PlaylistEntry {
    pub playlist: PlaylistItem,
    pub owner: String,
    /// Seen by more than one account: Jellyfin's playlists are usually global, so there is no
    /// single owner to show.
    pub shared: bool,
}

/// A genre with how many albums, artists and songs carry it.
#[derive(Debug, Clone)]
pub struct GenreCount {
    pub name: String,
    pub albums: usize,
    pub artists: usize,
    pub tracks: usize,
}

pub struct Library {
    pub tracks: Vec<AudioItem>,
    /// Playlists of every account, read from the server (not cached on disk).
    pub playlists: Vec<PlaylistEntry>,
    /// Newest first.
    pub albums: Vec<AlbumItem>,
    pub raw_artists: Vec<ArtistItem>,
    pub index: ArtistIndex,
    pub rules: MergeRules,
    /// Hearts of the iOS/Mac app, from its backup: read-only here.
    pub favorites: Favorites,
    /// Hearts of this app (Jellyfin's own favorites), which can be changed from the player.
    native_tracks: Mutex<HashSet<String>>,
    track_by_id: HashMap<String, usize>,
    album_by_id: HashMap<String, usize>,
    /// Album id → its songs (indexes into `tracks`), in disc and track order.
    by_album: HashMap<String, Vec<usize>>,
    credit_keys: Mutex<HashMap<String, Arc<HashSet<String>>>>,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Library({} tracks, {} albums)", self.tracks.len(), self.albums.len())
    }
}

impl Library {
    pub fn new(
        tracks: Vec<AudioItem>,
        albums: Vec<AlbumItem>,
        raw_artists: Vec<ArtistItem>,
        rules: MergeRules,
        favorites: Favorites,
    ) -> Library {
        let index = ArtistIndex::new(&raw_artists, &rules);
        let native_tracks = tracks
            .iter()
            .filter(|t| t.user_data.as_ref().and_then(|d| d.is_favorite).unwrap_or(false))
            .map(|t| t.id.clone())
            .collect();
        let track_by_id = tracks.iter().enumerate().map(|(i, t)| (t.id.clone(), i)).collect();
        let album_by_id = albums.iter().enumerate().map(|(i, a)| (a.id.clone(), i)).collect();
        let mut by_album: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, track) in tracks.iter().enumerate() {
            if let Some(album_id) = &track.album_id {
                by_album.entry(album_id.clone()).or_default().push(i);
            }
        }
        for list in by_album.values_mut() {
            list.sort_by_key(|&i| {
                let t = &tracks[i];
                (t.parent_index_number.unwrap_or(1), t.index_number.unwrap_or(i32::MAX), t.name.to_lowercase())
            });
        }
        Library {
            tracks,
            playlists: Vec::new(),
            albums,
            raw_artists,
            index,
            rules,
            favorites,
            native_tracks: Mutex::new(native_tracks),
            track_by_id,
            album_by_id,
            by_album,
            credit_keys: Mutex::new(HashMap::new()),
        }
    }

    pub fn empty() -> Library {
        Library::new(Vec::new(), Vec::new(), Vec::new(), MergeRules::load(), Favorites::load())
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    // MARK: Disk and server

    fn cache_path() -> std::path::PathBuf {
        crate::config::cache_dir().join("library.json")
    }

    pub fn load_cached() -> Option<Library> {
        let data = std::fs::read(Self::cache_path()).ok()?;
        let cached: Cached = serde_json::from_slice(&data).ok()?;
        Some(Library::new(cached.tracks, cached.albums, cached.artists, MergeRules::load(), Favorites::load()))
    }

    pub fn save_cache(&self) {
        let cached = Cached { tracks: self.tracks.clone(), albums: self.albums.clone(), artists: self.raw_artists.clone() };
        if let Ok(data) = serde_json::to_vec(&cached) {
            let _ = crate::config::write_atomic(&Self::cache_path(), &data);
        }
    }

    pub fn forget_cache() {
        let _ = std::fs::remove_file(Self::cache_path());
    }

    /// Reads everything from the server, with the merge rules and favorites of the iOS/Mac
    /// app's backup when there is one. With more than one account: the merge rules come from
    /// the main one, the hearts from all of them, and the playlists of every account are
    /// kept (each with its owner, so the songs are read with the right token).
    pub async fn fetch(accounts: &Accounts, disabled_libraries: &[String]) -> ApiResult<Library> {
        let main = accounts.main().ok_or_else(|| ApiError::Request("nessun account collegato".into()))?;
        let (ids, total) = main.enabled_library_ids(disabled_libraries).await?;
        let (tracks, albums, artists) =
            tokio::try_join!(main.tracks(&ids), main.albums(&ids), main.artists(&ids, total))?;
        let mut rules = MergeRules::load();
        let mut favorites = Favorites::load();
        let mut playlists: Vec<PlaylistEntry> = Vec::new();
        for (name, api) in accounts.iter() {
            if let Ok(Some(backup)) = api.app_backup().await {
                if name == accounts.main_name() {
                    // The main account's backup is the one that decides the artist merge.
                    apply_backup(&backup, &mut rules, &mut favorites);
                } else {
                    favorites.merge_backup(&backup);
                }
            }
            for playlist in api.playlists().await.unwrap_or_default() {
                match playlists.iter_mut().find(|known| known.playlist.id == playlist.id) {
                    Some(known) if known.owner != name => known.shared = true,
                    Some(_) => {}
                    None => playlists.push(PlaylistEntry { playlist, owner: name.to_string(), shared: false }),
                }
            }
        }
        playlists.sort_by_cached_key(|entry| entry.playlist.name.to_lowercase());
        rules.save();
        favorites.save();
        let mut library = Library::new(tracks, albums, artists, rules, favorites);
        library.playlists = playlists;
        library.save_cache();
        Ok(library)
    }

    pub fn playlist(&self, id: &str) -> Option<&PlaylistEntry> {
        self.playlists.iter().find(|entry| entry.playlist.id == id)
    }

    /// The account a playlist belongs to, to read its songs with the right token.
    pub fn playlist_owner(&self, id: &str) -> Option<&str> {
        self.playlist(id).map(|entry| entry.owner.as_str())
    }

    // MARK: Lookups

    pub fn artists(&self) -> &[ArtistItem] {
        &self.index.artists
    }

    /// Every genre in the library with what carries it, alphabetical. Names that differ only
    /// in case ("Rock" and "rock") are one genre, shown the way it was met first.
    pub fn genres(&self) -> Vec<GenreCount> {
        struct Tally {
            name: String,
            albums: HashSet<String>,
            artists: HashSet<String>,
            tracks: HashSet<String>,
        }
        let mut all: HashMap<String, Tally> = HashMap::new();
        let tally = |all: &mut HashMap<String, Tally>, genres: &Option<Vec<String>>| -> Vec<String> {
            let mut keys = Vec::new();
            for genre in genres.iter().flatten() {
                let clean = genre.split_whitespace().collect::<Vec<_>>().join(" ");
                let key = clean.to_lowercase();
                if key.is_empty() || keys.contains(&key) {
                    continue;
                }
                all.entry(key.clone()).or_insert_with(|| Tally {
                    name: clean,
                    albums: HashSet::new(),
                    artists: HashSet::new(),
                    tracks: HashSet::new(),
                });
                keys.push(key);
            }
            keys
        };
        for album in &self.albums {
            for key in tally(&mut all, &album.genres) {
                all.get_mut(&key).expect("tallied").albums.insert(album.id.clone());
            }
        }
        for artist in self.artists() {
            for key in tally(&mut all, &artist.genres) {
                all.get_mut(&key).expect("tallied").artists.insert(artist.id.clone());
            }
        }
        for track in &self.tracks {
            for key in tally(&mut all, &track.genres) {
                all.get_mut(&key).expect("tallied").tracks.insert(track.id.clone());
            }
        }
        let mut list: Vec<GenreCount> = all
            .into_values()
            .map(|t| GenreCount { name: t.name, albums: t.albums.len(), artists: t.artists.len(), tracks: t.tracks.len() })
            .collect();
        list.sort_by_cached_key(|g| g.name.to_lowercase());
        list
    }

    pub fn track(&self, id: &str) -> Option<&AudioItem> {
        self.track_by_id.get(id).map(|&i| &self.tracks[i])
    }

    pub fn album(&self, id: &str) -> Option<&AlbumItem> {
        self.album_by_id.get(id).map(|&i| &self.albums[i])
    }

    pub fn album_tracks(&self, album_id: &str) -> Vec<&AudioItem> {
        self.by_album.get(album_id).map(|list| list.iter().map(|&i| &self.tracks[i]).collect()).unwrap_or_default()
    }

    /// Artist to show for a song, using the album's artist for untagged files.
    pub fn artist_name<'a>(&'a self, item: &'a AudioItem) -> Option<&'a str> {
        if let Some(name) = item.main_artist_name() {
            return Some(name);
        }
        self.album(item.album_id.as_deref()?)?.album_artist.as_deref()
    }

    /// The artists a credit names: itself, plus its parts when combined credits are split.
    fn credits(&self, name: &str) -> Vec<String> {
        let mut all = vec![name.to_string()];
        if self.rules.split_credits {
            all.extend(merge::credit_parts(name, &|n| self.index.named(n).is_some()));
        }
        all
    }

    pub fn artist_named(&self, name: &str) -> Option<&ArtistItem> {
        if name.is_empty() {
            return None;
        }
        if let Some(artist) = self.index.named(name) {
            return Some(artist);
        }
        // A combined credit ("A feat. B") belongs to its first artist.
        self.credits(name).iter().skip(1).find_map(|n| self.index.named(n))
    }

    fn credit_keys(&self, name: &str) -> Arc<HashSet<String>> {
        if let Some(cached) = self.credit_keys.lock().unwrap().get(name) {
            return cached.clone();
        }
        let keys: Arc<HashSet<String>> = Arc::new(self.credits(name).iter().map(|n| merge::key(n)).collect());
        self.credit_keys.lock().unwrap().insert(name.to_string(), keys.clone());
        keys
    }

    fn member_keys(artist: &ArtistItem) -> HashSet<String> {
        artist.names().into_iter().map(merge::key).collect()
    }

    /// Albums credited to the artist, under any of its merged names or inside a combined credit.
    pub fn albums_by_artist(&self, artist: &ArtistItem) -> Vec<&AlbumItem> {
        let keys = Self::member_keys(artist);
        self.albums
            .iter()
            .filter(|a| a.album_artist.as_deref().is_some_and(|n| !n.is_empty() && !self.credit_keys(n).is_disjoint(&keys)))
            .collect()
    }

    /// Songs where the artist is the album artist or one of the performers. Some files carry
    /// no artist tags at all, so the songs of the artist's albums count too.
    pub fn tracks_by_artist(&self, artist: &ArtistItem) -> Vec<&AudioItem> {
        let keys = Self::member_keys(artist);
        let album_ids: HashSet<&str> = self.albums_by_artist(artist).into_iter().map(|a| a.id.as_str()).collect();
        let matches = |name: &str| !name.is_empty() && !self.credit_keys(name).is_disjoint(&keys);
        self.tracks
            .iter()
            .filter(|item| {
                item.album_artists.as_ref().is_some_and(|l| l.iter().any(|a| matches(&a.name)))
                    || item.artists.as_ref().is_some_and(|l| l.iter().any(|n| matches(n)))
                    || item.album_id.as_deref().is_some_and(|id| album_ids.contains(id))
            })
            .collect()
    }

    /// The last songs played on any account, most recent first.
    pub async fn recently_played(accounts: &Accounts, disabled_libraries: &[String], limit: usize) -> Vec<AudioItem> {
        let mut all: Vec<AudioItem> = Vec::new();
        let mut seen = HashSet::new();
        for (_, api) in accounts.iter() {
            let Ok((ids, _)) = api.enabled_library_ids(disabled_libraries).await else { continue };
            for item in api.recently_played(&ids, limit).await.unwrap_or_default() {
                if seen.insert(item.id.clone()) {
                    all.push(item);
                }
            }
        }
        all.sort_by(|a, b| {
            let date = |item: &AudioItem| item.user_data.as_ref().and_then(|d| d.last_played_date.clone()).unwrap_or_default();
            date(b).cmp(&date(a))
        });
        all.truncate(limit);
        all
    }

    /// Whether a song has a heart: from this app or from the iOS/Mac one.
    pub fn is_favorite_track(&self, id: &str) -> bool {
        self.favorites.tracks.contains(id) || self.native_tracks.lock().map(|set| set.contains(id)).unwrap_or(false)
    }

    /// The heart set by this app, the only one that can be taken back from here.
    pub fn is_native_favorite(&self, id: &str) -> bool {
        self.native_tracks.lock().map(|set| set.contains(id)).unwrap_or(false)
    }

    pub fn set_native_favorite(&self, id: &str, on: bool) {
        if let Ok(mut set) = self.native_tracks.lock() {
            if on {
                set.insert(id.to_string());
            } else {
                set.remove(id);
            }
        }
    }

    pub fn is_favorite_album(&self, id: &str) -> bool {
        self.favorites.albums.contains(id)
    }

    /// The songs with a heart (from this app or from the iOS/Mac one), and every song of the
    /// albums with one.
    pub fn favorite_tracks(&self) -> Vec<&AudioItem> {
        let mut seen = HashSet::new();
        self.tracks
            .iter()
            .filter(|t| self.is_favorite_track(&t.id))
            .chain(self.tracks.iter().filter(|t| t.album_id.as_ref().is_some_and(|id| self.favorites.albums.contains(id))))
            .filter(|t| seen.insert(t.id.as_str()))
            .collect()
    }

    pub fn favorite_albums(&self) -> Vec<&AlbumItem> {
        self.albums.iter().filter(|a| self.favorites.albums.contains(&a.id)).collect()
    }

    /// Rebuilds the artist index in-place with updated merge rules, keeping tracks, albums,
    /// playlists and favorites intact.
    pub fn with_rules(&self, rules: MergeRules) -> Library {
        rules.save();
        let mut rebuilt = Library::new(
            self.tracks.clone(),
            self.albums.clone(),
            self.raw_artists.clone(),
            rules,
            self.favorites.clone(),
        );
        rebuilt.playlists = self.playlists.clone();
        if let Ok(native) = self.native_tracks.lock() {
            if let Ok(mut dst) = rebuilt.native_tracks.lock() {
                *dst = native.clone();
            }
        }
        rebuilt
    }
}

fn apply_backup(backup: &AppBackup, rules: &mut MergeRules, favorites: &mut Favorites) {
    rules.apply_server_backup(backup.auto_merge_duplicates, backup.split_credits, &backup.manual_merges);
    favorites.albums = backup.favorite_albums.iter().cloned().collect();
    favorites.tracks = backup.favorite_tracks.iter().cloned().collect();
}
