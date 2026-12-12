//! Daily generated mixes (`MixEngine.swift` & `MixStore.swift`):
//! deterministic FNV-1a + SplitMix64 daily seed, 30-day recency taste scores,
//! Efraimidis-Spirakis weighted sampling, artist spacing, and all 7 mix kinds.

use crate::api::{Api, ApiResult};
use crate::config;
use crate::library::Library;
use crate::models::AudioItem;
use crate::timeutil;
use std::collections::{HashMap, HashSet};

pub const MIX_SIZE: usize = 25;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixKind {
    Daily,
    Top,
    Rediscover,
    Fresh,
    Discover,
    Gym,
    Genre,
}

#[derive(Debug, Clone)]
pub struct Mix {
    pub id: String,
    pub kind: MixKind,
    pub title: String,
    pub subtitle: String,
    pub tracks: Vec<AudioItem>,
    pub cover_album_ids: Vec<String>,
}

/// Deterministic daily PRNG: FNV-1a 64-bit seed + SplitMix64 generator (exact port of `MixRandom`).
struct MixRandom {
    state: u64,
}

impl MixRandom {
    fn from_parts(parts: &[&str]) -> Self {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                h ^= b'|' as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            for &b in part.as_bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        Self { state: h }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }

    fn shuffle<T>(&mut self, slice: &mut [T]) {
        for i in (1..slice.len()).rev() {
            let j = (self.next_u64() as usize) % (i + 1);
            slice.swap(i, j);
        }
    }
}

struct Scores {
    track: HashMap<String, f64>,
    artist: HashMap<String, f64>,
    genre: HashMap<String, f64>,
    played: HashSet<String>,
}

impl Scores {
    fn compute(library: &Library, now: f64) -> Self {
        let mut track: HashMap<String, f64> = HashMap::new();
        let mut artist: HashMap<String, f64> = HashMap::new();
        let mut genre: HashMap<String, f64> = HashMap::new();
        let mut played: HashSet<String> = HashSet::new();

        for item in &library.tracks {
            let pc = item.user_data.as_ref().and_then(|d| d.play_count).unwrap_or(0);
            let lp = item
                .user_data
                .as_ref()
                .and_then(|d| d.last_played_date.as_deref())
                .and_then(timeutil::parse_iso8601);
            if pc > 0 || lp.is_some() {
                let plays = (pc.max(1)) as f64;
                let days = lp.map(|t| (now - t) / 86_400.0).unwrap_or(365.0);
                let score = plays * (0.3 + (-days.max(0.0) / 30.0).exp());
                track.insert(item.id.clone(), score);
                played.insert(item.id.clone());
                if let Some(a) = library.artist_name(item) {
                    *artist.entry(a.to_string()).or_default() += score;
                }
                for g in item.genres.iter().flatten() {
                    *genre.entry(g.clone()).or_default() += score;
                }
            }
            if library.is_favorite_track(&item.id) {
                if let Some(a) = library.artist_name(item) {
                    *artist.entry(a.to_string()).or_default() += 2.0;
                }
            }
        }
        Self { track, artist, genre, played }
    }

    fn top_artists(&self, n: usize) -> Vec<String> {
        let mut list: Vec<(&String, &f64)> = self.artist.iter().collect();
        list.sort_by(|a, b| b.1.total_cmp(a.1).then_with(|| a.0.cmp(b.0)));
        list.into_iter().take(n).map(|(k, _)| k.clone()).collect()
    }

    fn top_genres(&self, n: usize) -> Vec<String> {
        let mut list: Vec<(&String, &f64)> = self.genre.iter().collect();
        list.sort_by(|a, b| b.1.total_cmp(a.1).then_with(|| a.0.cmp(b.0)));
        list.into_iter().take(n).map(|(k, _)| k.clone()).collect()
    }
}

fn weighted_sample<T: Clone>(items: &[T], count: usize, rng: &mut MixRandom, weight: impl Fn(&T) -> f64) -> Vec<T> {
    let mut keyed: Vec<(f64, T)> = items
        .iter()
        .map(|item| {
            let w = weight(item).max(0.0001);
            let u = rng.next_f64().clamp(0.000001, 0.9999999);
            (u.powf(1.0 / w), item.clone())
        })
        .collect();
    keyed.sort_by(|a, b| b.0.total_cmp(&a.0));
    keyed.into_iter().take(count).map(|(_, x)| x).collect()
}

fn spaced(library: &Library, items: Vec<AudioItem>) -> Vec<AudioItem> {
    let mut seen = HashSet::new();
    let mut rem: Vec<AudioItem> = items.into_iter().filter(|t| seen.insert(t.id.clone())).collect();
    let mut out: Vec<AudioItem> = Vec::with_capacity(rem.len());
    while !rem.is_empty() {
        let last_artist = out.last().and_then(|t| library.artist_name(t));
        let pick = rem
            .iter()
            .position(|t| library.artist_name(t) != last_artist)
            .unwrap_or(0);
        out.push(rem.remove(pick));
    }
    out
}

fn cover_ids(tracks: &[AudioItem]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for t in tracks {
        if let Some(aid) = &t.album_id {
            if seen.insert(aid.clone()) {
                out.push(aid.clone());
                if out.len() >= 4 {
                    break;
                }
            }
        }
    }
    out
}

fn subtitle_artists(library: &Library, tracks: &[AudioItem]) -> String {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for t in tracks {
        if let Some(a) = library.artist_name(t) {
            if !a.is_empty() && seen.insert(a.to_string()) {
                names.push(a.to_string());
                if names.len() >= 3 {
                    break;
                }
            }
        }
    }
    if names.is_empty() {
        format!("{} brani", tracks.len())
    } else if names.len() == 3 {
        format!("{}, {}, {} e altri", names[0], names[1], names[2])
    } else {
        names.join(", ")
    }
}

const NOT_GYM_GENRES: &[&str] = &[
    "ambient", "classical", "piano", "acoustic", "folk", "singer-songwriter", "singer/songwriter",
    "jazz", "blues", "soul", "lo-fi", "lofi", "chill", "downtempo", "soundtrack", "new age",
    "ballad", "bossa", "lullaby", "sleep", "meditation", "post-rock", "post rock", "shoegaze",
    "dream pop", "slowcore", "indie pop", "indie folk", "classique", "klassik", "clásica", "classica",
];
const NOT_GYM_WORDS: &[&str] = &["score", "ost"];
const GYM_GENRES: &[&str] = &[
    "rock", "punk", "post-hardcore", "hardcore", "metal", "djent", "grunge", "garage",
    "hip hop", "hip-hop", "hiphop", "trap", "drill", "grime", "electronic", "edm", "dance",
    "house", "techno", "drum and bass", "drum & bass", "dubstep", "trance", "big beat",
    "industrial", "phonk", "reggaeton", "anime",
];
const GYM_WORDS: &[&str] = &["rap", "emo", "dnb"];

fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|w| w == word)
}

fn is_gym_genre(genres: &[String]) -> bool {
    if genres.is_empty() {
        return false;
    }
    let lowered: Vec<String> = genres.iter().map(|g| g.to_lowercase()).collect();
    for g in &lowered {
        if NOT_GYM_GENRES.iter().any(|bad| g.contains(bad)) || NOT_GYM_WORDS.iter().any(|w| has_word(g, w)) {
            return false;
        }
    }
    lowered
        .iter()
        .any(|g| GYM_GENRES.iter().any(|ok| g.contains(ok)) || GYM_WORDS.iter().any(|w| has_word(g, w)))
}

/// Generates all eligible daily mixes for `user_key` matching `MixEngine.swift`.
pub fn generate(library: &Library, user_key: &str) -> Vec<Mix> {
    let now = timeutil::now_unix();
    let day = timeutil::local_iso_day(now as i64);
    let scores = Scores::compute(library, now);
    let mut mixes = Vec::new();

    // Index tracks by artist name for fast lookups
    let mut by_artist: HashMap<String, Vec<&AudioItem>> = HashMap::new();
    for t in &library.tracks {
        if let Some(a) = library.artist_name(t) {
            by_artist.entry(a.to_string()).or_default().push(t);
        }
    }
    let album_genres: HashMap<&str, &[String]> = library
        .albums
        .iter()
        .filter_map(|a| a.genres.as_deref().map(|g| (a.id.as_str(), g)))
        .collect();

    // 1. Daily
    {
        let mut rng = MixRandom::from_parts(&[user_key, &day, "daily"]);
        let top12 = scores.top_artists(12);
        let mut pool: Vec<AudioItem> = Vec::new();
        if top12.is_empty() {
            let mut favs: Vec<AudioItem> = library.favorite_tracks().into_iter().cloned().collect();
            rng.shuffle(&mut favs);
            pool = favs;
        } else {
            let picked_artists = weighted_sample(&top12, 7, &mut rng, |a| scores.artist.get(a).copied().unwrap_or(1.0));
            for a in picked_artists {
                let Some(songs) = by_artist.get(&a) else { continue };
                let mut played_songs: Vec<&AudioItem> = songs.iter().copied().filter(|t| scores.played.contains(&t.id)).collect();
                played_songs.sort_by(|x, y| {
                    scores
                        .track
                        .get(&y.id)
                        .copied()
                        .unwrap_or(0.0)
                        .total_cmp(&scores.track.get(&x.id).copied().unwrap_or(0.0))
                });
                let mut top6: Vec<AudioItem> = played_songs.into_iter().take(6).cloned().collect();
                rng.shuffle(&mut top6);
                pool.extend(top6.into_iter().take(2));

                let mut unplayed: Vec<AudioItem> = songs.iter().copied().filter(|t| !scores.played.contains(&t.id)).cloned().collect();
                rng.shuffle(&mut unplayed);
                pool.extend(unplayed.into_iter().take(2));
            }
            let mut favs: Vec<AudioItem> = library.favorite_tracks().into_iter().cloned().collect();
            rng.shuffle(&mut favs);
            pool.extend(favs.into_iter().take(4));
        }
        rng.shuffle(&mut pool);
        let mut tracks = spaced(library, pool);
        tracks.truncate(MIX_SIZE);
        if tracks.len() >= 8 {
            mixes.push(Mix {
                id: "daily".into(),
                kind: MixKind::Daily,
                title: "Mix del giorno".into(),
                subtitle: subtitle_artists(library, &tracks),
                cover_album_ids: cover_ids(&tracks),
                tracks,
            });
        }
    }

    // 2. Top ("I più ascoltati")
    {
        let mut hist: Vec<&AudioItem> = library
            .tracks
            .iter()
            .filter(|t| scores.played.contains(&t.id))
            .collect();
        hist.sort_by(|a, b| {
            let pa = a.user_data.as_ref().and_then(|d| d.play_count).unwrap_or(0);
            let pb = b.user_data.as_ref().and_then(|d| d.play_count).unwrap_or(0);
            pb.cmp(&pa).then_with(|| {
                scores
                    .track
                    .get(&b.id)
                    .copied()
                    .unwrap_or(0.0)
                    .total_cmp(&scores.track.get(&a.id).copied().unwrap_or(0.0))
            })
        });
        let tracks: Vec<AudioItem> = hist.into_iter().take(MIX_SIZE).cloned().collect();
        if tracks.len() >= 8 {
            mixes.push(Mix {
                id: "top".into(),
                kind: MixKind::Top,
                title: "I più ascoltati".into(),
                subtitle: subtitle_artists(library, &tracks),
                cover_album_ids: cover_ids(&tracks),
                tracks,
            });
        }
    }

    // 3. Rediscover ("Da riscoprire")
    {
        let mut rng = MixRandom::from_parts(&[user_key, &day, "rediscover"]);
        let cutoff = now - 45.0 * 86_400.0;
        let mut old: Vec<&AudioItem> = library
            .tracks
            .iter()
            .filter(|t| {
                let pc = t.user_data.as_ref().and_then(|d| d.play_count).unwrap_or(0);
                let lp = t
                    .user_data
                    .as_ref()
                    .and_then(|d| d.last_played_date.as_deref())
                    .and_then(timeutil::parse_iso8601)
                    .unwrap_or(0.0);
                pc >= 2 && lp < cutoff
            })
            .collect();
        old.sort_by(|a, b| {
            let pa = a.user_data.as_ref().and_then(|d| d.play_count).unwrap_or(0);
            let pb = b.user_data.as_ref().and_then(|d| d.play_count).unwrap_or(0);
            pb.cmp(&pa)
        });
        let mut top80: Vec<AudioItem> = old.into_iter().take(80).cloned().collect();
        rng.shuffle(&mut top80);
        let mut tracks = spaced(library, top80);
        tracks.truncate(MIX_SIZE);
        if tracks.len() >= 8 {
            mixes.push(Mix {
                id: "rediscover".into(),
                kind: MixKind::Rediscover,
                title: "Da riscoprire".into(),
                subtitle: subtitle_artists(library, &tracks),
                cover_album_ids: cover_ids(&tracks),
                tracks,
            });
        }
    }

    // 4. Fresh ("Novità per te")
    {
        let recent_album_rank: HashMap<&str, usize> = library
            .albums
            .iter()
            .take(60)
            .enumerate()
            .map(|(i, a)| (a.id.as_str(), i))
            .collect();
        let mut cand: Vec<(bool, usize, &AudioItem)> = library
            .tracks
            .iter()
            .filter(|t| !scores.played.contains(&t.id))
            .filter_map(|t| {
                let rank = *recent_album_rank.get(t.album_id.as_deref()?)?;
                let known = library.artist_name(t).is_some_and(|a| scores.artist.get(a).copied().unwrap_or(0.0) > 0.0);
                Some((known, rank, t))
            })
            .collect();
        cand.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut per_album: HashMap<String, usize> = HashMap::new();
        let mut tracks = Vec::new();
        for (_, _, t) in cand {
            let aid = t.album_id.clone().unwrap_or_default();
            let c = per_album.entry(aid).or_default();
            if *c < 3 {
                *c += 1;
                tracks.push(t.clone());
                if tracks.len() >= MIX_SIZE {
                    break;
                }
            }
        }
        if tracks.len() >= 6 {
            mixes.push(Mix {
                id: "fresh".into(),
                kind: MixKind::Fresh,
                title: "Novità per te".into(),
                subtitle: subtitle_artists(library, &tracks),
                cover_album_ids: cover_ids(&tracks),
                tracks,
            });
        }
    }

    // 5. Discover ("Da scoprire")
    {
        let top4: HashSet<String> = scores.top_genres(4).into_iter().collect();
        if !top4.is_empty() {
            let mut rng = MixRandom::from_parts(&[user_key, &day, "discover"]);
            let pool: Vec<AudioItem> = library
                .tracks
                .iter()
                .filter(|t| {
                    !scores.played.contains(&t.id)
                        && t.genres.as_ref().is_some_and(|gs| gs.iter().any(|g| top4.contains(g)))
                })
                .cloned()
                .collect();
            let sampled = weighted_sample(&pool, MIX_SIZE * 2, &mut rng, |t| {
                let a = library.artist_name(t).unwrap_or("");
                1.0 + scores.artist.get(a).copied().unwrap_or(0.0).min(10.0)
            });
            let mut tracks = spaced(library, sampled);
            tracks.truncate(MIX_SIZE);
            if tracks.len() >= 8 {
                mixes.push(Mix {
                    id: "discover".into(),
                    kind: MixKind::Discover,
                    title: "Da scoprire".into(),
                    subtitle: subtitle_artists(library, &tracks),
                    cover_album_ids: cover_ids(&tracks),
                    tracks,
                });
            }
        }
    }

    // 6. Gym ("Palestra")
    {
        let eligible: Vec<&AudioItem> = library
            .tracks
            .iter()
            .filter(|t| {
                let d = t.duration();
                if !(90.0..=480.0).contains(&d) {
                    return false;
                }
                let gs: Vec<String> = t
                    .genres
                    .clone()
                    .filter(|g| !g.is_empty())
                    .or_else(|| t.album_id.as_deref().and_then(|id| album_genres.get(id).map(|g| g.to_vec())))
                    .unwrap_or_default();
                is_gym_genre(&gs)
            })
            .collect();
        if eligible.len() >= 15 {
            let mut rng = MixRandom::from_parts(&[user_key, &day, "gym"]);
            let mut liked: HashMap<String, f64> = HashMap::new();
            for &t in &eligible {
                if let Some(a) = library.artist_name(t) {
                    let s = scores.track.get(&t.id).copied().unwrap_or(0.0)
                        + if library.is_favorite_track(&t.id) { 2.0 } else { 0.0 };
                    *liked.entry(a.to_string()).or_default() += s;
                }
            }
            let discovery_pool: Vec<AudioItem> = eligible
                .iter()
                .filter(|t| {
                    let pc = t.user_data.as_ref().and_then(|d| d.play_count).unwrap_or(0);
                    let a = library.artist_name(t).unwrap_or("");
                    pc <= 1 && !library.is_favorite_track(&t.id) && liked.get(a).copied().unwrap_or(0.0) > 0.0
                })
                .map(|&t| t.clone())
                .collect();
            let main_pool: Vec<AudioItem> = eligible.iter().map(|&t| t.clone()).collect();

            let mut disc_ordered = weighted_sample(&discovery_pool, discovery_pool.len(), &mut rng, |t| {
                let a = library.artist_name(t).unwrap_or("");
                1.0 + liked.get(a).copied().unwrap_or(0.0).min(10.0)
            });
            let mut main_ordered = weighted_sample(&main_pool, main_pool.len(), &mut rng, |t| {
                let base = if scores.played.contains(&t.id) {
                    1.0 + scores.track.get(&t.id).copied().unwrap_or(0.0).min(25.0)
                } else {
                    0.3
                };
                base * if library.is_favorite_track(&t.id) { 2.0 } else { 1.0 }
            });

            let target = 3600.0 + rng.next_f64() * 600.0;
            let mut total_dur = 0.0;
            let mut chosen: Vec<AudioItem> = Vec::new();
            let mut used_ids: HashSet<String> = HashSet::new();
            let mut per_artist: HashMap<String, usize> = HashMap::new();

            while total_dur < target && (!main_ordered.is_empty() || !disc_ordered.is_empty()) {
                let use_disc = !disc_ordered.is_empty() && rng.next_f64() < 0.2;
                let source = if use_disc { &mut disc_ordered } else if !main_ordered.is_empty() { &mut main_ordered } else { &mut disc_ordered };
                let Some(next) = source.first().cloned() else { break };
                source.remove(0);
                if used_ids.contains(&next.id) {
                    continue;
                }
                let artist = library.artist_name(&next).unwrap_or("").to_string();
                let c = per_artist.entry(artist).or_default();
                if *c >= 2 {
                    continue;
                }
                *c += 1;
                used_ids.insert(next.id.clone());
                total_dur += next.duration();
                chosen.push(next);
            }

            if chosen.len() >= 10 {
                rng.shuffle(&mut chosen);
                let tracks = spaced(library, chosen);
                let mins = (total_dur / 60.0).round() as u64;
                mixes.push(Mix {
                    id: "gym".into(),
                    kind: MixKind::Gym,
                    title: "Palestra".into(),
                    subtitle: format!("{} · {mins} min", subtitle_artists(library, &tracks)),
                    cover_album_ids: cover_ids(&tracks),
                    tracks,
                });
            }
        }
    }

    // 7. Top 2 Genres ("Mix <Genre>")
    for genre in scores.top_genres(2) {
        let mut rng = MixRandom::from_parts(&[user_key, &day, &format!("genre-{genre}")]);
        let pool: Vec<AudioItem> = library
            .tracks
            .iter()
            .filter(|t| t.genres.as_ref().is_some_and(|gs| gs.iter().any(|g| g == &genre)))
            .cloned()
            .collect();
        let sampled = weighted_sample(&pool, MIX_SIZE * 2, &mut rng, |t| {
            let base = if scores.played.contains(&t.id) { 3.0 } else { 1.0 };
            let a = library.artist_name(t).unwrap_or("");
            base + scores.artist.get(a).copied().unwrap_or(0.0).min(6.0)
        });
        let mut tracks = spaced(library, sampled);
        tracks.truncate(MIX_SIZE);
        if tracks.len() >= 8 {
            mixes.push(Mix {
                id: format!("genre-{genre}"),
                kind: MixKind::Genre,
                title: format!("Mix {genre}"),
                subtitle: subtitle_artists(library, &tracks),
                cover_album_ids: cover_ids(&tracks),
                tracks,
            });
        }
    }

    mixes
}

// MARK: - MixStore (saving mixes as Jellyfin playlists)

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct SavedMixMap {
    /// `mix.id -> jellyfin playlist id`, scoped per user_id.
    #[serde(default)]
    pub by_user: HashMap<String, HashMap<String, String>>,
}

impl SavedMixMap {
    fn path() -> std::path::PathBuf {
        config::config_dir().join("mixes.json")
    }

    pub fn load() -> Self {
        std::fs::read(Self::path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec_pretty(self) {
            let _ = config::write_atomic(&Self::path(), &bytes);
        }
    }
}

/// Saves or updates a generated mix as a Jellyfin playlist (50-item chunks, add before remove).
pub async fn save_mix_to_jellyfin(api: &Api, mix: &Mix, existing_playlists: &[String]) -> ApiResult<String> {
    let mut store = SavedMixMap::load();
    let user_map = store.by_user.entry(api.user_id.clone()).or_default();
    let ids: Vec<String> = mix.tracks.iter().map(|t| t.id.clone()).collect();

    if let Some(pid) = user_map.get(&mix.id).cloned().filter(|id| existing_playlists.contains(id)) {
        let old_entries: Vec<String> = api
            .playlist_items(&pid)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| t.playlist_item_id)
            .collect();
        for chunk in ids.chunks(50) {
            api.add_to_playlist(&pid, chunk).await?;
        }
        for chunk in old_entries.chunks(50) {
            let _ = api.remove_from_playlist(&pid, chunk).await;
        }
        return Ok(pid);
    }

    let first = ids.chunks(50).next().unwrap_or(&[]);
    let pid = api.create_playlist(&mix.title, first).await?;
    for chunk in ids.chunks(50).skip(1) {
        api.add_to_playlist(&pid, chunk).await?;
    }
    user_map.insert(mix.id.clone(), pid.clone());
    store.save();
    Ok(pid)
}
