//! Listening statistics (`ScrobbleStats.swift`) and rolling playback log (`PlaybackLog.swift`).

use crate::api::Api;
use crate::config;
use crate::library::Library;
use crate::models::AudioItem;
use crate::timeutil;
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

// MARK: - Playback Log

const MAX_LOG_BYTES: u64 = 512 * 1024;

pub fn playback_log_path() -> PathBuf {
    config::cache_dir().join("playback.log")
}

/// Appends a timestamped line to `playback.log`, trimming to the tail half if > 512 KiB.
pub fn log_playback(message: &str) {
    let path = playback_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > MAX_LOG_BYTES {
            if let Ok(mut f) = OpenOptions::new().read(true).write(true).open(&path) {
                let half = meta.len() / 2;
                if f.seek(SeekFrom::Start(half)).is_ok() {
                    let mut tail = Vec::new();
                    if f.read_to_end(&mut tail).is_ok() {
                        let start = tail.iter().position(|&b| b == b'\n').map(|i| i + 1).unwrap_or(0);
                        let _ = f.set_len(0);
                        let _ = f.seek(SeekFrom::Start(0));
                        let _ = f.write_all(&tail[start..]);
                    }
                }
            }
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let ts = timeutil::local_log_timestamp(timeutil::now_unix());
        let _ = writeln!(f, "{ts} {message}");
    }
}

// MARK: - Scrobble Stats

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrobblePeriod {
    Week,
    #[default]
    Month,
    Year,
    All,
}

impl ScrobblePeriod {
    pub const ALL: [ScrobblePeriod; 4] = [
        ScrobblePeriod::Week,
        ScrobblePeriod::Month,
        ScrobblePeriod::Year,
        ScrobblePeriod::All,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ScrobblePeriod::Week => "7 giorni",
            ScrobblePeriod::Month => "30 giorni",
            ScrobblePeriod::Year => "12 mesi",
            ScrobblePeriod::All => "Sempre",
        }
    }

    pub fn days_count(self) -> Option<f64> {
        match self {
            ScrobblePeriod::Week => Some(7.0),
            ScrobblePeriod::Month => Some(30.0),
            ScrobblePeriod::Year => Some(365.0),
            ScrobblePeriod::All => None,
        }
    }

    fn window_bounds(self, now: i64) -> (i64, Option<(i64, i64)>) {
        match self {
            ScrobblePeriod::Week => {
                let start = timeutil::add_local_days(now, -6);
                let prev_start = timeutil::add_local_days(start, -7);
                (start, Some((prev_start, start)))
            }
            ScrobblePeriod::Month => {
                let start = timeutil::add_local_days(now, -29);
                let prev_start = timeutil::add_local_days(start, -30);
                (start, Some((prev_start, start)))
            }
            ScrobblePeriod::Year => {
                let start = timeutil::add_local_days(now, -364);
                let prev_start = timeutil::add_local_days(start, -365);
                (start, Some((prev_start, start)))
            }
            ScrobblePeriod::All => {
                let start = timeutil::add_local_months_start(now, -11);
                (start, None)
            }
        }
    }
}

impl std::fmt::Display for ScrobblePeriod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone)]
pub struct Scrobble {
    pub item_id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub date: i64,
}

#[derive(Debug, Clone)]
pub struct ScrobbleCount {
    pub id: String,
    pub name: String,
    pub subtitle: Option<String>,
    pub image_item_id: Option<String>,
    pub count: usize,
    pub rank_change: Option<i32>,
    pub is_new: bool,
}

#[derive(Debug, Clone)]
pub struct DayBucket {
    pub label: String,
    pub day_unix: i64,
    pub count: usize,
}

#[derive(Debug, Clone)]
pub struct ScrobbleSummary {
    pub period: ScrobblePeriod,
    pub total_scrobbles: usize,
    pub listening_time: f64,
    pub unique_artists: usize,
    pub unique_tracks: usize,
    pub top_artists: Vec<ScrobbleCount>,
    pub top_albums: Vec<ScrobbleCount>,
    pub top_tracks: Vec<ScrobbleCount>,
    pub by_hour: [usize; 24],
    pub by_day: Vec<DayBucket>,
    pub is_approximate: bool,
    pub previous_total: Option<usize>,
    pub previous_listening_time: Option<f64>,
    pub top_hour: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct ScrobbleReport {
    pub summaries: HashMap<u8, ScrobbleSummary>,
    pub recent: Vec<Scrobble>,
    pub streak_days: usize,
    pub today_count: usize,
    pub is_approximate: bool,
}

impl ScrobbleReport {
    pub fn summary(&self, period: ScrobblePeriod) -> Option<&ScrobbleSummary> {
        self.summaries.get(&(period as u8))
    }
}

#[derive(Clone)]
struct ScrobbleTrack {
    id: String,
    key: String,
    title: String,
    artist: String,
    album: Option<String>,
    album_id: Option<String>,
    duration: f64,
    play_count: usize,
    last_played: Option<i64>,
}

struct Listen {
    track_key: String,
    date: i64,
    seconds: f64,
}

fn norm_id(id: &str) -> String {
    id.chars().filter(|&c| c != '-').map(|c| c.to_ascii_lowercase()).collect()
}

fn counts_as_listen(duration: f64, seconds: f64) -> bool {
    if duration > 0.0 {
        seconds >= (duration / 2.0).min(240.0)
    } else {
        seconds >= 30.0
    }
}

/// Fetches listening history + optional Playback Reporting SQL rows from Jellyfin and builds
/// summaries for all 4 periods.
pub async fn fetch_report(api: &Api, library: &Library) -> ScrobbleReport {
    let now = timeutil::now_unix_secs();
    let uid = norm_id(&api.user_id);
    // Query covers up to 24 months so even 12-month previous-period deltas work.
    let since = timeutil::add_local_days(now, -730);
    let since_sql = timeutil::local_sql_datetime(since);
    let sql = format!(
        "SELECT DateCreated, ItemId, PlayDuration FROM PlaybackActivity \
         WHERE UserId = '{uid}' AND ItemType = 'Audio' AND DateCreated >= '{since_sql}' \
         ORDER BY DateCreated DESC"
    );

    let (rows, approximate) = match api.playback_reporting_rows(&sql).await {
        Ok(rows) => (rows, false),
        Err(_) => (Vec::new(), true),
    };

    let mut tracks_by_key: HashMap<String, ScrobbleTrack> = HashMap::new();
    let insert_item = |map: &mut HashMap<String, ScrobbleTrack>, item: &AudioItem| {
        let key = norm_id(&item.id);
        let play_count = item.user_data.as_ref().and_then(|d| d.play_count).unwrap_or(0).max(0) as usize;
        let last_played = item
            .user_data
            .as_ref()
            .and_then(|d| d.last_played_date.as_deref())
            .and_then(timeutil::parse_iso8601)
            .map(|t| t as i64);
        let artist = library.artist_name(item).unwrap_or("Artista sconosciuto").to_string();
        map.entry(key.clone())
            .and_modify(|existing| {
                existing.play_count = existing.play_count.max(play_count);
                if last_played > existing.last_played {
                    existing.last_played = last_played;
                }
            })
            .or_insert(ScrobbleTrack {
                id: item.id.clone(),
                key,
                title: item.name.clone(),
                artist,
                album: item.album.clone(),
                album_id: item.album_id.clone(),
                duration: item.duration(),
                play_count,
                last_played,
            });
    };

    for t in &library.tracks {
        insert_item(&mut tracks_by_key, t);
    }

    // Also pull recent played from API for fresher play counts / last played.
    if let Ok((ids, _)) = api.enabled_library_ids(&[]).await {
        if let Ok(recent_api) = api.recently_played(&ids, 200).await {
            for t in &recent_api {
                insert_item(&mut tracks_by_key, t);
            }
        }
    }

    // Fetch unknown item IDs that appear in SQL rows.
    if !rows.is_empty() {
        let missing: Vec<String> = rows
            .iter()
            .filter_map(|r| r.get(1))
            .filter(|id| !id.is_empty() && !tracks_by_key.contains_key(&norm_id(id)))
            .cloned()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if !missing.is_empty() {
            if let Ok(fetched) = api.fetch_items(&missing).await {
                for t in &fetched {
                    insert_item(&mut tracks_by_key, t);
                }
            }
        }
    }

    build_report(now, &tracks_by_key, &rows, approximate)
}

fn build_report(now: i64, tracks: &HashMap<String, ScrobbleTrack>, rows: &[Vec<String>], approximate: bool) -> ScrobbleReport {
    let mut listens: Vec<Listen> = Vec::new();
    let mut extras: HashMap<String, usize> = HashMap::new();

    if approximate {
        for t in tracks.values() {
            if t.play_count == 0 {
                continue;
            }
            if let Some(last) = t.last_played {
                listens.push(Listen { track_key: t.key.clone(), date: last, seconds: t.duration });
                if t.play_count > 1 {
                    *extras.entry(t.key.clone()).or_default() += t.play_count - 1;
                }
            } else {
                *extras.entry(t.key.clone()).or_default() += t.play_count;
            }
        }
    } else {
        let mut plays_seen: HashMap<String, usize> = HashMap::new();
        let mut play_dates: HashMap<String, Vec<i64>> = HashMap::new();
        for row in rows {
            if row.len() < 3 {
                continue;
            }
            let Some(date) = timeutil::parse_local_sql(&row[0]) else { continue };
            let key = norm_id(&row[1]);
            let Some(track) = tracks.get(&key) else { continue };
            let secs: f64 = row[2].trim().parse().unwrap_or(0.0);
            *plays_seen.entry(key.clone()).or_default() += 1;
            play_dates.entry(key.clone()).or_default().push(date);
            if counts_as_listen(track.duration, secs) {
                listens.push(Listen { track_key: key, date, seconds: secs });
            }
        }
        // Backfill older/pre-plugin plays from Jellyfin PlayCount.
        for t in tracks.values() {
            let seen = plays_seen.get(&t.key).copied().unwrap_or(0);
            if t.play_count > seen {
                let mut undated = t.play_count - seen;
                if let Some(last) = t.last_played {
                    let near = play_dates
                        .get(&t.key)
                        .is_some_and(|dates| dates.iter().any(|&d| (d - last).abs() < 120));
                    if !near {
                        listens.push(Listen { track_key: t.key.clone(), date: last, seconds: t.duration });
                        undated = undated.saturating_sub(1);
                    }
                }
                if undated > 0 {
                    *extras.entry(t.key.clone()).or_default() += undated;
                }
            }
        }
    }

    listens.sort_by(|a, b| b.date.cmp(&a.date));

    // Recent list (capped at 50)
    let recent: Vec<Scrobble> = listens
        .iter()
        .take(50)
        .filter_map(|l| {
            let t = tracks.get(&l.track_key)?;
            Some(Scrobble {
                item_id: t.id.clone(),
                title: t.title.clone(),
                artist: t.artist.clone(),
                album: t.album.clone(),
                album_id: t.album_id.clone(),
                date: l.date,
            })
        })
        .collect();

    // Today count & streak
    let today_start = timeutil::start_of_local_day(now);
    let today_count = listens.iter().filter(|l| l.date >= today_start).count();
    let day_set: HashSet<i64> = listens.iter().map(|l| timeutil::local_day_index(l.date)).collect();
    let today_idx = timeutil::local_day_index(now);
    let mut cursor = if day_set.contains(&today_idx) { today_idx } else { today_idx - 1 };
    let mut streak_days = 0usize;
    while day_set.contains(&cursor) {
        streak_days += 1;
        cursor -= 1;
    }

    let mut summaries = HashMap::new();
    for period in ScrobblePeriod::ALL {
        let s = build_period(now, period, tracks, &listens, &extras, approximate);
        summaries.insert(period as u8, s);
    }

    ScrobbleReport { summaries, recent, streak_days, today_count, is_approximate: approximate }
}

struct Tally {
    total: usize,
    time: f64,
    track_counts: HashMap<String, usize>,
    by_hour: [usize; 24],
    day_counts: HashMap<i64, usize>,
    month_counts: HashMap<(i32, u32), usize>,
}

fn tally_range(
    tracks: &HashMap<String, ScrobbleTrack>,
    listens: &[Listen],
    extras: &HashMap<String, usize>,
    from: Option<i64>,
    to: Option<i64>,
    include_extras: bool,
) -> Tally {
    let mut total = 0usize;
    let mut time = 0.0f64;
    let mut track_counts: HashMap<String, usize> = HashMap::new();
    let mut by_hour = [0usize; 24];
    let mut day_counts: HashMap<i64, usize> = HashMap::new();
    let mut month_counts: HashMap<(i32, u32), usize> = HashMap::new();

    for l in listens {
        if let Some(f) = from {
            if l.date < f {
                continue;
            }
        }
        if let Some(t) = to {
            if l.date >= t {
                continue;
            }
        }
        total += 1;
        time += l.seconds.max(0.0);
        *track_counts.entry(l.track_key.clone()).or_default() += 1;
        let parts = timeutil::local_parts(l.date);
        by_hour[parts.hour as usize] += 1;
        *day_counts.entry(timeutil::local_day_index(l.date)).or_default() += 1;
        *month_counts.entry((parts.year, parts.month)).or_default() += 1;
    }

    if include_extras {
        for (key, &count) in extras {
            let Some(t) = tracks.get(key) else { continue };
            total += count;
            time += count as f64 * t.duration;
            *track_counts.entry(key.clone()).or_default() += count;
        }
    }

    Tally { total, time, track_counts, by_hour, day_counts, month_counts }
}

fn rank_tracks(tracks: &HashMap<String, ScrobbleTrack>, counts: &HashMap<String, usize>) -> Vec<ScrobbleCount> {
    let mut items: Vec<ScrobbleCount> = counts
        .iter()
        .filter_map(|(k, &count)| {
            let t = tracks.get(k)?;
            Some(ScrobbleCount {
                id: t.id.clone(),
                name: t.title.clone(),
                subtitle: Some(t.artist.clone()),
                image_item_id: t.album_id.clone().or_else(|| Some(t.id.clone())),
                count,
                rank_change: None,
                is_new: false,
            })
        })
        .collect();
    items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    items.truncate(50);
    items
}

fn rank_artists(tracks: &HashMap<String, ScrobbleTrack>, counts: &HashMap<String, usize>) -> Vec<ScrobbleCount> {
    let mut by_artist: HashMap<String, (usize, usize, Option<String>)> = HashMap::new();
    for (k, &count) in counts {
        let Some(t) = tracks.get(k) else { continue };
        let img = t.album_id.clone().or_else(|| Some(t.id.clone()));
        by_artist
            .entry(t.artist.clone())
            .and_modify(|(tot, best_track_c, best_img)| {
                *tot += count;
                if count > *best_track_c {
                    *best_track_c = count;
                    *best_img = img.clone();
                }
            })
            .or_insert((count, count, img));
    }
    let mut items: Vec<ScrobbleCount> = by_artist
        .into_iter()
        .map(|(name, (count, _, img))| ScrobbleCount {
            id: name.clone(),
            name,
            subtitle: None,
            image_item_id: img,
            count,
            rank_change: None,
            is_new: false,
        })
        .collect();
    items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    items.truncate(50);
    items
}

fn rank_albums(tracks: &HashMap<String, ScrobbleTrack>, counts: &HashMap<String, usize>) -> Vec<ScrobbleCount> {
    let mut by_album: HashMap<String, (String, String, Option<String>, usize)> = HashMap::new();
    for (k, &count) in counts {
        let Some(t) = tracks.get(k) else { continue };
        let Some(album_name) = t.album.as_deref().filter(|a| !a.is_empty()) else { continue };
        let aid = t.album_id.clone().unwrap_or_else(|| format!("{}::{}", t.artist, album_name));
        by_album
            .entry(aid)
            .and_modify(|e| e.3 += count)
            .or_insert((album_name.to_string(), t.artist.clone(), t.album_id.clone(), count));
    }
    let mut items: Vec<ScrobbleCount> = by_album
        .into_iter()
        .map(|(id, (name, artist, img, count))| ScrobbleCount {
            id,
            name,
            subtitle: Some(artist),
            image_item_id: img,
            count,
            rank_change: None,
            is_new: false,
        })
        .collect();
    items.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    items.truncate(50);
    items
}

fn apply_rank_deltas(current: &mut [ScrobbleCount], previous: &[ScrobbleCount]) {
    let prev_rank: HashMap<&str, usize> = previous.iter().enumerate().map(|(i, x)| (x.id.as_str(), i + 1)).collect();
    for (idx, item) in current.iter_mut().enumerate() {
        let cur = idx + 1;
        match prev_rank.get(item.id.as_str()) {
            Some(&old) => item.rank_change = Some(old as i32 - cur as i32),
            None => item.is_new = true,
        }
    }
}

fn build_period(
    now: i64,
    period: ScrobblePeriod,
    tracks: &HashMap<String, ScrobbleTrack>,
    listens: &[Listen],
    extras: &HashMap<String, usize>,
    approximate: bool,
) -> ScrobbleSummary {
    let (start, prev_bounds) = period.window_bounds(now);
    let include_extras = period == ScrobblePeriod::All;
    let cur = tally_range(
        tracks,
        listens,
        extras,
        if include_extras { None } else { Some(start) },
        None,
        include_extras,
    );

    let mut top_tracks = rank_tracks(tracks, &cur.track_counts);
    let mut top_artists = rank_artists(tracks, &cur.track_counts);
    let mut top_albums = rank_albums(tracks, &cur.track_counts);

    let (previous_total, previous_listening_time) = if let Some((ps, pe)) = prev_bounds {
        let prev = tally_range(tracks, listens, extras, Some(ps), Some(pe), false);
        let prev_tracks = rank_tracks(tracks, &prev.track_counts);
        let prev_artists = rank_artists(tracks, &prev.track_counts);
        let prev_albums = rank_albums(tracks, &prev.track_counts);
        apply_rank_deltas(&mut top_tracks, &prev_tracks);
        apply_rank_deltas(&mut top_artists, &prev_artists);
        apply_rank_deltas(&mut top_albums, &prev_albums);
        (Some(prev.total), Some(prev.time))
    } else {
        (None, None)
    };

    let unique_tracks = cur.track_counts.len();
    let unique_artists = cur
        .track_counts
        .keys()
        .filter_map(|k| tracks.get(k).map(|t| t.artist.as_str()))
        .collect::<HashSet<_>>()
        .len();

    let by_day = match period {
        ScrobblePeriod::All => {
            let mut out = Vec::with_capacity(12);
            for offset in (-11..=0).rev().rev() {
                let m_unix = timeutil::add_local_months_start(now, offset);
                let p = timeutil::local_parts(m_unix);
                let count = cur.month_counts.get(&(p.year, p.month)).copied().unwrap_or(0);
                out.push(DayBucket {
                    label: timeutil::italian_month_name(p.month).chars().take(3).collect(),
                    day_unix: m_unix,
                    count,
                });
            }
            out
        }
        _ => {
            let days = period.days_count().unwrap_or(30.0) as i64;
            let today_idx = timeutil::local_day_index(now);
            let mut out = Vec::with_capacity(days as usize);
            for i in (0..days).rev() {
                let idx = today_idx - i;
                let day_unix = timeutil::add_local_days(now, -i);
                let p = timeutil::local_parts(day_unix);
                out.push(DayBucket {
                    label: format!("{:02}/{:02}", p.day, p.month),
                    day_unix,
                    count: cur.day_counts.get(&idx).copied().unwrap_or(0),
                });
            }
            out
        }
    };

    let top_hour = if cur.total == 0 {
        None
    } else {
        cur.by_hour
            .iter()
            .enumerate()
            .fold(None, |best: Option<(usize, usize)>, (h, &c)| match best {
                None => Some((h, c)),
                Some((bh, bc)) => Some(if c > bc { (h, c) } else { (bh, bc) }),
            })
            .filter(|&(_, c)| c > 0)
            .map(|(h, _)| h)
    };

    ScrobbleSummary {
        period,
        total_scrobbles: cur.total,
        listening_time: cur.time,
        unique_artists,
        unique_tracks,
        top_artists,
        top_albums,
        top_tracks,
        by_hour: cur.by_hour,
        by_day,
        is_approximate: approximate,
        previous_total,
        previous_listening_time,
        top_hour,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listen_rule() {
        assert!(counts_as_listen(200.0, 100.0));
        assert!(!counts_as_listen(200.0, 99.0));
        assert!(counts_as_listen(600.0, 240.0));
        assert!(counts_as_listen(0.0, 30.0));
        assert!(!counts_as_listen(0.0, 29.0));
    }
}
