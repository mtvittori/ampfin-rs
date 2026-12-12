//! iPod Library Check (`IPodLibraryCheck.swift`): scans non-Ampfin user audio files in
//! `/Musica`, matches them against Jellyfin & the Ampfin manifest to detect healable
//! Ampfin+User duplicates, user-only duplicates, already-owned selected songs, pending copy
//! groups, and album suggestions with 30-day snooze.

use crate::config;
use crate::ipod::{paths, Format, Manifest, Selection, Volume};
use crate::library::Library;
use crate::merge;
use crate::models::{AlbumItem, AudioItem};
use crate::timeutil;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tokio::process::Command;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

const AUDIO_EXTS: &[&str] = &["mp3", "m4a", "flac", "ogg", "opus", "wav", "aiff", "aif"];
const DURATION_TOLERANCE: f64 = 3.0;
const SUGGESTION_LIMIT: usize = 8;
const SNOOZE_DAYS: f64 = 30.0;

#[derive(Debug, Clone)]
pub struct UserAudioFile {
    /// Relative path on the iPod (e.g. `"/Musica/Artist/Album/01 Song.flac"`).
    pub rel_path: String,
    pub size: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub duration: f64,
    pub sig: SongSig,
}

#[derive(Debug, Clone)]
pub struct SongSig {
    pub title_key: String,
    pub album_key: String,
    pub artist_keys: HashSet<String>,
    pub duration: f64,
}

#[derive(Debug, Clone)]
pub struct IpodDuplicate {
    pub title: String,
    pub artist: String,
    pub paths: Vec<String>,
    /// `Some(size)` if one copy is Ampfin's (healable by sync); `None` if user-only.
    pub ampfin_size: Option<i64>,
    pub track_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PendingAlbumGroup {
    pub album_id: String,
    pub album_name: String,
    pub artist_name: String,
    pub count: usize,
    pub bytes: i64,
}

#[derive(Debug, Clone)]
pub struct AlbumSuggestion {
    pub album_id: String,
    pub name: String,
    pub artist: String,
    pub reason: String,
    pub track_count: usize,
}

#[derive(Debug, Clone, Default)]
pub struct IpodLibraryReport {
    pub ampfin_songs: usize,
    pub ampfin_bytes: i64,
    pub user_songs: usize,
    pub user_bytes: i64,
    pub user_in_jellyfin: usize,
    pub duplicates: Vec<IpodDuplicate>,
    pub owned_selected: usize,
    pub to_copy: Vec<PendingAlbumGroup>,
    pub to_copy_tracks: usize,
    pub to_copy_bytes: i64,
    pub same_artist: Vec<AlbumSuggestion>,
    pub favorites: Vec<AlbumSuggestion>,
    pub most_played: Vec<AlbumSuggestion>,
    /// `jellyfin_track_id -> user file rel_path` (used for skip-duplicates / heal-duplicates).
    pub user_matches: HashMap<String, String>,
}

impl IpodLibraryReport {
    pub fn healable_count(&self) -> usize {
        self.duplicates.iter().filter(|d| d.ampfin_size.is_some()).count()
    }

    pub fn healable_bytes(&self) -> i64 {
        self.duplicates.iter().filter_map(|d| d.ampfin_size).sum()
    }
}

// MARK: - Snooze persistence (`ipod-snooze.json`)

#[derive(Debug, Clone, Default)]
pub struct SnoozeStore {
    pub map: HashMap<String, f64>,
}

impl SnoozeStore {
    fn path() -> PathBuf {
        config::config_dir().join("ipod-snooze.json")
    }

    pub fn load() -> Self {
        let now = timeutil::now_unix();
        let cutoff = now - SNOOZE_DAYS * 86_400.0;
        let mut map: HashMap<String, f64> = std::fs::read(Self::path())
            .ok()
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default();
        map.retain(|_, &mut ts| ts >= cutoff);
        Self { map }
    }

    pub fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.map) {
            let _ = config::write_atomic(&Self::path(), &bytes);
        }
    }

    pub fn snooze(&mut self, album_id: &str) {
        self.map.insert(album_id.to_string(), timeutil::now_unix());
        self.save();
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.save();
    }

    pub fn is_snoozed(&self, album_id: &str) -> bool {
        self.map.contains_key(album_id)
    }
}

// MARK: - Normalization & Matching (`IPodMatch`)

fn re_brackets() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[[^\]]*\]").unwrap())
}
fn re_paren_feat() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\((?:feat\.?|ft\.?|featuring|with)\b[^)]*\)").unwrap())
}
fn re_paren_remaster() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\([^)]*remaster[^)]*\)").unwrap())
}
fn re_dash_remaster() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\s*-\s*[^-]*remaster[^-]*$").unwrap())
}
fn re_tail_feat() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring)\b.*$").unwrap())
}
fn re_leading_track() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{1,3}(?:[-.]\d{1,3})?[\s._-]+").unwrap())
}
fn re_leading_year() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{4}\s*-\s*").unwrap())
}

fn squash(raw: &str) -> String {
    let folded: String = raw
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase();
    let mut out = String::with_capacity(folded.len());
    let mut last_space = true;
    for c in folded.chars() {
        if matches!(c, '\'' | '\u{2019}' | '\u{2018}' | '\u{02bc}' | '`') {
            continue;
        }
        if c == '&' {
            if !last_space {
                out.push(' ');
            }
            out.push_str("and ");
            last_space = true;
            continue;
        }
        if c.is_alphanumeric() {
            out.push(c);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

fn title_or_album_key(raw: &str) -> String {
    let s = re_brackets().replace_all(raw, "");
    let s = re_paren_feat().replace_all(&s, "");
    let s = re_paren_remaster().replace_all(&s, "");
    let s = re_dash_remaster().replace(&s, "");
    let s = re_tail_feat().replace(&s, "");
    let k = squash(&s);
    if k.is_empty() { squash(raw) } else { k }
}

fn artist_keys_from(names: &[&str]) -> HashSet<String> {
    let mut out = HashSet::new();
    for &raw in names {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = vec![trimmed.to_string()];
        if !trimmed.to_lowercase().ends_with(", the") {
            let split = merge::credit_parts(trimmed, &|_| true);
            if !split.is_empty() {
                parts.extend(split);
            }
        }
        for part in parts {
            let mut k = merge::key(&part);
            if let Some(rest) = k.strip_prefix("the ") {
                if rest.len() > 0 && k.len() > 4 {
                    k = rest.to_string();
                }
            }
            let k = squash(&k);
            if matches!(k.as_str(), "" | "unknown" | "unknown artist" | "artista sconosciuto" | "sconosciuto") {
                continue;
            }
            out.insert(k);
        }
    }
    out
}

pub fn sig_for_item(library: &Library, item: &AudioItem) -> SongSig {
    let mut artists: Vec<&str> = Vec::new();
    if let Some(a) = library.artist_name(item) {
        artists.push(a);
    }
    if let Some(list) = &item.artists {
        for a in list {
            artists.push(a.as_str());
        }
    }
    if let Some(list) = &item.album_artists {
        for a in list {
            artists.push(a.name.as_str());
        }
    }
    SongSig {
        title_key: title_or_album_key(&item.name),
        album_key: title_or_album_key(item.album.as_deref().unwrap_or("")),
        artist_keys: artist_keys_from(&artists),
        duration: item.duration(),
    }
}

pub fn sig_matches(a: &SongSig, b: &SongSig) -> bool {
    if a.title_key.is_empty() || a.title_key != b.title_key {
        return false;
    }
    if a.artist_keys.is_disjoint(&b.artist_keys) {
        return false;
    }
    let both_dur = a.duration > 0.0 && b.duration > 0.0;
    let same_len = both_dur && (a.duration - b.duration).abs() <= DURATION_TOLERANCE;
    if both_dur && !same_len {
        return false;
    }
    if !a.album_key.is_empty() && !b.album_key.is_empty() {
        let prefix = a.album_key.starts_with(&b.album_key) || b.album_key.starts_with(&a.album_key);
        if !prefix && !same_len {
            return false;
        }
    }
    true
}

// MARK: - Disk scan & ffprobe

fn collect_audio_files(root: &Path, dir: &Path, manifest_lower: &HashSet<String>, out: &mut Vec<(PathBuf, String, i64)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_audio_files(root, &path, manifest_lower, out);
        } else if path.is_file() {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
            if !AUDIO_EXTS.contains(&ext.as_str()) {
                continue;
            }
            let Ok(rel) = path.strip_prefix(root) else { continue };
            let rel_str = format!("/{}", rel.to_string_lossy().replace('\\', "/"));
            if manifest_lower.contains(&rel_str.to_lowercase()) {
                continue;
            }
            let size = std::fs::metadata(&path).map(|m| m.len() as i64).unwrap_or(0);
            out.push((path, rel_str, size));
        }
    }
}

fn fallback_from_path(rel: &str) -> (String, String, String) {
    let parts: Vec<&str> = rel.trim_start_matches('/').split('/').collect();
    let stem = Path::new(parts.last().copied().unwrap_or(""))
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let cleaned_stem = re_leading_track().replace(stem, "").trim().to_string();
    let (mut artist, mut title) = if let Some((a, t)) = cleaned_stem.split_once(" - ") {
        (a.trim().to_string(), t.trim().to_string())
    } else {
        (String::new(), cleaned_stem)
    };
    let mut album = String::new();
    // /Musica/<Artist>/<Album>/<File> or /Musica/<Artist>/<File>
    if parts.len() >= 4 {
        if artist.is_empty() {
            artist = parts[1].to_string();
        }
        album = re_leading_year().replace(parts[2], "").trim().to_string();
    } else if parts.len() == 3 && artist.is_empty() {
        artist = parts[1].to_string();
    }
    if title.is_empty() {
        title = stem.to_string();
    }
    (title, artist, album)
}

async fn probe_user_file(abs: PathBuf, rel: String, size: i64) -> UserAudioFile {
    let (fb_title, fb_artist, fb_album) = fallback_from_path(&rel);
    let mut title = String::new();
    let mut artist = String::new();
    let mut album = String::new();
    let mut album_artist = String::new();
    let mut duration = 0.0;

    if let Ok(out) = Command::new("ffprobe")
        .args(["-v", "quiet", "-show_entries", "format=duration:format_tags:stream_tags", "-of", "json"])
        .arg(&abs)
        .output()
        .await
    {
        if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
            duration = json["format"]["duration"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0.0);
            let mut tags: HashMap<String, String> = HashMap::new();
            if let Some(obj) = json["format"]["tags"].as_object() {
                for (k, v) in obj {
                    if let Some(s) = v.as_str() {
                        tags.insert(k.to_lowercase(), s.trim().to_string());
                    }
                }
            }
            if let Some(streams) = json["streams"].as_array() {
                for st in streams {
                    if let Some(obj) = st["tags"].as_object() {
                        for (k, v) in obj {
                            if let Some(s) = v.as_str() {
                                tags.entry(k.to_lowercase()).or_insert_with(|| s.trim().to_string());
                            }
                        }
                    }
                }
            }
            title = tags.get("title").cloned().unwrap_or_default();
            artist = tags.get("artist").cloned().unwrap_or_default();
            album = tags.get("album").cloned().unwrap_or_default();
            album_artist = tags.get("album_artist").or_else(|| tags.get("albumartist")).cloned().unwrap_or_default();
        }
    }

    if title.is_empty() {
        title = fb_title;
    }
    if artist.is_empty() {
        artist = if !album_artist.is_empty() { album_artist.clone() } else { fb_artist };
    }
    if album.is_empty() {
        album = fb_album;
    }

    let sig = SongSig {
        title_key: title_or_album_key(&title),
        album_key: title_or_album_key(&album),
        artist_keys: artist_keys_from(&[&artist, &album_artist]),
        duration,
    };
    UserAudioFile { rel_path: rel, size, title, artist, album, album_artist, duration, sig }
}

/// Scans `/Musica` on `volume` for non-Ampfin user files and produces the full `IpodLibraryReport`.
pub async fn check_ipod_library(
    volume: &Volume,
    library: &Library,
    selection: &Selection,
    skip_duplicates: bool,
) -> Result<IpodLibraryReport, String> {
    let manifest = Manifest::read(&volume.root)?.unwrap_or_default();
    let manifest_lower: HashSet<String> = manifest.items.values().map(|e| e.path.to_lowercase()).collect();

    let music_dir = paths::on_volume(&volume.root, paths::MUSIC);
    let mut raw_files = Vec::new();
    if music_dir.exists() {
        collect_audio_files(&volume.root, &music_dir, &manifest_lower, &mut raw_files);
    }

    // Probe tags with bounded concurrency (6)
    let mut user_files = Vec::with_capacity(raw_files.len());
    for chunk in raw_files.chunks(6) {
        let futs = chunk
            .iter()
            .map(|(abs, rel, sz)| probe_user_file(abs.clone(), rel.clone(), *sz));
        let batch = futures_util::future::join_all(futs).await;
        user_files.extend(batch);
    }

    Ok(analyze(&manifest, &user_files, library, selection, skip_duplicates))
}

pub fn analyze(
    manifest: &Manifest,
    user_files: &[UserAudioFile],
    library: &Library,
    selection: &Selection,
    skip_duplicates: bool,
) -> IpodLibraryReport {
    let ampfin_songs = manifest.items.len();
    let ampfin_bytes: i64 = manifest.items.values().map(|e| e.size).sum();
    let user_songs = user_files.len();
    let user_bytes: i64 = user_files.iter().map(|f| f.size).sum();

    // Index user files by title_key
    let mut user_by_title: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, f) in user_files.iter().enumerate() {
        if !f.sig.title_key.is_empty() {
            user_by_title.entry(f.sig.title_key.as_str()).or_default().push(i);
        }
    }

    // Match Jellyfin tracks against user files
    let mut user_matches: HashMap<String, String> = HashMap::new();
    let mut matched_user_idx: HashSet<usize> = HashSet::new();
    let mut duplicates: Vec<IpodDuplicate> = Vec::new();
    let mut on_ipod_track_ids: HashSet<String> = manifest.items.keys().cloned().collect();

    for track in &library.tracks {
        let sig = sig_for_item(library, track);
        let Some(cands) = user_by_title.get(sig.title_key.as_str()) else { continue };
        if let Some(&ui) = cands.iter().find(|&&i| sig_matches(&sig, &user_files[i].sig)) {
            let uf = &user_files[ui];
            user_matches.insert(track.id.clone(), uf.rel_path.clone());
            matched_user_idx.insert(ui);
            on_ipod_track_ids.insert(track.id.clone());
            // Healable duplicate: present BOTH in manifest AND as user file
            if let Some(entry) = manifest.items.get(&track.id) {
                duplicates.push(IpodDuplicate {
                    title: track.name.clone(),
                    artist: library.artist_name(track).unwrap_or("").to_string(),
                    paths: vec![entry.path.clone(), uf.rel_path.clone()],
                    ampfin_size: Some(entry.size),
                    track_id: Some(track.id.clone()),
                });
            }
        }
    }

    // User-only duplicates: greedy clusters within each title_key bucket
    for indices in user_by_title.values() {
        if indices.len() < 2 {
            continue;
        }
        let mut used = vec![false; indices.len()];
        for a in 0..indices.len() {
            if used[a] {
                continue;
            }
            used[a] = true;
            let mut cluster = vec![indices[a]];
            for b in (a + 1)..indices.len() {
                if !used[b] && sig_matches(&user_files[indices[a]].sig, &user_files[indices[b]].sig) {
                    used[b] = true;
                    cluster.push(indices[b]);
                }
            }
            if cluster.len() > 1 {
                let first = &user_files[cluster[0]];
                duplicates.push(IpodDuplicate {
                    title: first.title.clone(),
                    artist: first.artist.clone(),
                    paths: cluster.iter().map(|&i| user_files[i].rel_path.clone()).collect(),
                    ampfin_size: None,
                    track_id: None,
                });
            }
        }
    }
    duplicates.sort_by(|a, b| a.artist.to_lowercase().cmp(&b.artist.to_lowercase()).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())));

    // Selected items (lightweight resolution using library)
    let mut selected_ids: HashSet<String> = HashSet::new();
    for entry in &selection.entries {
        match entry.kind {
            crate::ipod::Kind::Album => {
                for t in library.album_tracks(&entry.item_id) {
                    selected_ids.insert(t.id.clone());
                }
            }
            crate::ipod::Kind::Artist => {
                if let Some(a) = library.artists().iter().find(|a| a.id == entry.item_id).or_else(|| library.artist_named(&entry.name)) {
                    for t in library.tracks_by_artist(a) {
                        selected_ids.insert(t.id.clone());
                    }
                }
            }
            crate::ipod::Kind::Playlist => {}
        }
    }
    if selection.favorites_on {
        for t in library.favorite_tracks() {
            selected_ids.insert(t.id.clone());
        }
    }

    let mut owned_selected = 0usize;
    let mut pending_by_album: HashMap<String, (String, String, usize, i64)> = HashMap::new();
    let mut to_copy_tracks = 0usize;
    let mut to_copy_bytes = 0i64;
    let fmt: Format = selection.format;

    for tid in &selected_ids {
        if manifest.items.contains_key(tid) {
            continue;
        }
        let Some(item) = library.track(tid) else { continue };
        if user_matches.contains_key(tid) {
            owned_selected += 1;
            if skip_duplicates {
                continue;
            }
        }
        let est = crate::ipod::estimate(item.container_name().as_deref(), item.duration(), fmt);
        let aid = item.album_id.clone().unwrap_or_else(|| "none".into());
        let aname = item.album.clone().unwrap_or_else(|| "Senza album".into());
        let artist = library.artist_name(item).unwrap_or("").to_string();
        pending_by_album
            .entry(aid)
            .and_modify(|e| {
                e.2 += 1;
                e.3 += est;
            })
            .or_insert((aname, artist, 1, est));
        to_copy_tracks += 1;
        to_copy_bytes += est;
    }

    let mut to_copy: Vec<PendingAlbumGroup> = pending_by_album
        .into_iter()
        .map(|(album_id, (album_name, artist_name, count, bytes))| PendingAlbumGroup {
            album_id,
            album_name,
            artist_name,
            count,
            bytes,
        })
        .collect();
    to_copy.sort_by(|a, b| b.bytes.cmp(&a.bytes));

    // Suggestions
    let snooze = SnoozeStore::load();
    let mut artist_on_ipod: HashMap<String, usize> = HashMap::new();
    for tid in &on_ipod_track_ids {
        if let Some(t) = library.track(tid) {
            if let Some(a) = library.artist_name(t) {
                let k = merge::key(a);
                if !matches!(k.as_str(), "various artists" | "artisti vari" | "va" | "") {
                    *artist_on_ipod.entry(k).or_default() += 1;
                }
            }
        }
    }

    let mut same_artist_cands: Vec<(usize, usize, &AlbumItem)> = Vec::new();
    let mut fav_cands: Vec<(i64, &AlbumItem, usize)> = Vec::new();
    let mut played_cands: Vec<(i64, &AlbumItem, usize)> = Vec::new();

    for album in &library.albums {
        if snooze.is_snoozed(&album.id) {
            continue;
        }
        let tracks = library.album_tracks(&album.id);
        let tc = tracks.len();
        if tc == 0 {
            continue;
        }
        let on_cnt = tracks.iter().filter(|t| on_ipod_track_ids.contains(&t.id)).count();
        let sel_cnt = tracks.iter().filter(|t| selected_ids.contains(&t.id)).count();
        if on_cnt * 2 > tc || sel_cnt * 2 > tc {
            continue;
        }
        let plays: i64 = tracks
            .iter()
            .map(|t| t.user_data.as_ref().and_then(|d| d.play_count).unwrap_or(0))
            .sum();
        if let Some(artist) = album.album_artist.as_deref() {
            let k = merge::key(artist);
            if let Some(&cnt) = artist_on_ipod.get(&k) {
                same_artist_cands.push((cnt, tc, album));
            }
        }
        if library.is_favorite_album(&album.id) {
            fav_cands.push((plays, album, tc));
        }
        if plays > 0 {
            played_cands.push((plays, album, tc));
        }
    }

    same_artist_cands.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    fav_cands.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    played_cands.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));

    let same_artist = same_artist_cands
        .into_iter()
        .take(SUGGESTION_LIMIT)
        .map(|(cnt, tc, a)| AlbumSuggestion {
            album_id: a.id.clone(),
            name: a.name.clone(),
            artist: a.album_artist.clone().unwrap_or_default(),
            reason: format!("{cnt} brani già sull'iPod"),
            track_count: tc,
        })
        .collect();

    let favorites = fav_cands
        .into_iter()
        .take(SUGGESTION_LIMIT)
        .map(|(plays, a, tc)| AlbumSuggestion {
            album_id: a.id.clone(),
            name: a.name.clone(),
            artist: a.album_artist.clone().unwrap_or_default(),
            reason: if plays > 0 { format!("Preferito · {plays} ascolti") } else { "Preferito".into() },
            track_count: tc,
        })
        .collect();

    let most_played = played_cands
        .into_iter()
        .take(SUGGESTION_LIMIT)
        .map(|(plays, a, tc)| AlbumSuggestion {
            album_id: a.id.clone(),
            name: a.name.clone(),
            artist: a.album_artist.clone().unwrap_or_default(),
            reason: format!("{plays} ascolti"),
            track_count: tc,
        })
        .collect();

    IpodLibraryReport {
        ampfin_songs,
        ampfin_bytes,
        user_songs,
        user_bytes,
        user_in_jellyfin: matched_user_idx.len(),
        duplicates,
        owned_selected,
        to_copy,
        to_copy_tracks,
        to_copy_bytes,
        same_artist,
        favorites,
        most_played,
        user_matches,
    }
}
