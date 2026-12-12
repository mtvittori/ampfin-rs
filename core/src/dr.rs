//! TT Dynamic Range meter (exact port of FFmpeg `af_drmeter.c` / foobar2000 `foo_dr_meter`
//! and Ampfin iOS/Mac `DRMeter.swift`), disk store, JSON/CSV import/export, binary Jellyfin
//! sync (`DisplayPreferences/amplifin-dr`), rankings and album comparisons.

use crate::api::{Api, ApiResult};
use crate::config;
use crate::library::Library;
use crate::timeutil;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

// MARK: - TT DR Meter

const BINS: usize = 32768;
const BLOCK_SECONDS: f64 = 3.0;

#[derive(Debug, Clone)]
pub enum DrError {
    TooShort,
    Silent,
    Decode(String),
}

impl std::fmt::Display for DrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DrError::TooShort => write!(f, "brano troppo breve per la misura DR"),
            DrError::Silent => write!(f, "brano silenzioso"),
            DrError::Decode(e) => write!(f, "decodifica fallita: {e}"),
        }
    }
}

struct ChannelMeter {
    block_length: usize,
    sum: f64,
    peak: f32,
    samples_in_block: usize,
    block_count: usize,
    peaks: Vec<u32>,
    rms: Vec<u32>,
}

impl ChannelMeter {
    fn new(block_length: usize) -> Self {
        Self {
            block_length: block_length.max(1),
            sum: 0.0,
            peak: 0.0,
            samples_in_block: 0,
            block_count: 0,
            peaks: vec![0; BINS + 1],
            rms: vec![0; BINS + 1],
        }
    }

    #[inline]
    fn bin(v: f32) -> usize {
        if !v.is_finite() {
            return BINS;
        }
        (v.round_ties_even() as i64).clamp(0, BINS as i64) as usize
    }

    fn push_sample(&mut self, sample: f32) {
        let a = sample.abs();
        if a > self.peak {
            self.peak = a;
        }
        let s = sample as f64;
        self.sum += s * s;
        self.samples_in_block += 1;
        if self.samples_in_block >= self.block_length {
            self.finish_block();
        }
    }

    fn finish_block(&mut self) {
        if self.samples_in_block == 0 {
            return;
        }
        let level = (2.0 * self.sum / self.samples_in_block as f64).sqrt() as f32;
        self.rms[Self::bin(level * BINS as f32)] += 1;
        self.peaks[Self::bin(self.peak * BINS as f32)] += 1;
        self.peak = 0.0;
        self.sum = 0.0;
        self.samples_in_block = 0;
        self.block_count += 1;
    }

    fn dynamic_range(&mut self) -> Option<f64> {
        let last = ((0.2 * self.block_count as f32).round_ties_even() as usize).max(1);
        if self.samples_in_block > 0 {
            self.finish_block();
        }
        if self.block_count == 0 {
            return None;
        }
        let mut second_peak_bin = BINS;
        let mut seen_first = false;
        for i in (0..=BINS).rev() {
            let c = self.peaks[i];
            if c == 0 {
                continue;
            }
            if c > 1 || seen_first {
                second_peak_bin = i;
                break;
            }
            seen_first = true;
        }
        let second_peak = second_peak_bin as f32 / BINS as f32;

        let mut rms_sum = 0.0f32;
        let mut counted = 0usize;
        for i in (0..=BINS).rev() {
            if counted >= last {
                break;
            }
            let c = self.rms[i];
            if c > 0 {
                let level = i as f32 / BINS as f32;
                rms_sum += level * level * c as f32;
                counted += c as usize;
            }
        }
        if second_peak <= 0.0 || rms_sum <= 0.0 {
            return None;
        }
        let denom = (rms_sum / last as f32).sqrt();
        if denom <= 0.0 {
            return None;
        }
        Some((20.0 * (second_peak / denom).log10()) as f64)
    }
}

pub struct DrMeter {
    channels: Vec<ChannelMeter>,
}

impl DrMeter {
    pub fn new(sample_rate: u32, channel_count: usize) -> Self {
        let block_length = (sample_rate as f64 * BLOCK_SECONDS) as usize;
        let channels = (0..channel_count.max(1)).map(|_| ChannelMeter::new(block_length)).collect();
        Self { channels }
    }

    /// Feeds interleaved `f32` samples across all channels.
    pub fn feed_interleaved(&mut self, samples: &[f32]) {
        let n = self.channels.len();
        if n == 1 {
            let ch = &mut self.channels[0];
            for &s in samples {
                ch.push_sample(s);
            }
            return;
        }
        for frame in samples.chunks_exact(n) {
            for (ch, &s) in self.channels.iter_mut().zip(frame.iter()) {
                ch.push_sample(s);
            }
        }
    }

    pub fn finish(mut self) -> Result<f64, DrError> {
        let mut total = 0.0;
        let mut measured = 0usize;
        for ch in &mut self.channels {
            if let Some(dr) = ch.dynamic_range() {
                total += dr;
                measured += 1;
            }
        }
        if measured == 0 {
            let all_empty = self.channels.iter().all(|c| c.block_count == 0);
            return Err(if all_empty { DrError::TooShort } else { DrError::Silent });
        }
        Ok(total / measured as f64)
    }
}

/// Probes sample rate and channels with `ffprobe`, then decodes `path` to f32 PCM via `ffmpeg`
/// and computes its TT Dynamic Range.
pub async fn measure_file(path: &Path) -> Result<f64, DrError> {
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=sample_rate,channels", "-of", "json"])
        .arg(path)
        .output()
        .await
        .map_err(|e| DrError::Decode(e.to_string()))?;
    if !probe.status.success() {
        return Err(DrError::Decode("ffprobe non riuscito".into()));
    }
    let json: serde_json::Value = serde_json::from_slice(&probe.stdout).map_err(|e| DrError::Decode(e.to_string()))?;
    let stream = json["streams"].get(0).ok_or_else(|| DrError::Decode("nessuna traccia audio".into()))?;
    let sample_rate: u32 = stream["sample_rate"].as_str().and_then(|s| s.parse().ok()).unwrap_or(44100);
    let channels: usize = stream["channels"].as_u64().map(|n| n as usize).unwrap_or(2).max(1);

    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-vn", "-sn", "-dn", "-f", "f32le", "-acodec", "pcm_f32le", "pipe:1"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| DrError::Decode(e.to_string()))?;

    let mut stdout = child.stdout.take().ok_or_else(|| DrError::Decode("stdout mancante".into()))?;
    let mut meter = DrMeter::new(sample_rate, channels);
    let mut buf = vec![0u8; 65536];
    let mut carry = [0u8; 4];
    let mut carry_len = 0usize;
    let mut floats = Vec::with_capacity(16384);

    loop {
        let n = stdout.read(&mut buf).await.map_err(|e| DrError::Decode(e.to_string()))?;
        if n == 0 {
            break;
        }
        floats.clear();
        let mut slice = &buf[..n];
        if carry_len > 0 {
            let need = 4 - carry_len;
            if slice.len() < need {
                carry[carry_len..carry_len + slice.len()].copy_from_slice(slice);
                carry_len += slice.len();
                continue;
            }
            carry[carry_len..4].copy_from_slice(&slice[..need]);
            floats.push(f32::from_le_bytes(carry));
            carry_len = 0;
            slice = &slice[need..];
        }
        let full = slice.len() / 4;
        for chunk in slice[..full * 4].chunks_exact(4) {
            floats.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        let rem = slice.len() - full * 4;
        if rem > 0 {
            carry[..rem].copy_from_slice(&slice[full * 4..]);
            carry_len = rem;
        }
        meter.feed_interleaved(&floats);
    }
    let _ = child.wait().await;
    meter.finish()
}

// MARK: - Store & Models

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DrBadgeStyle {
    #[default]
    Colorata,
    Bianca,
    Nera,
}

impl DrBadgeStyle {
    pub const ALL: [DrBadgeStyle; 3] = [DrBadgeStyle::Colorata, DrBadgeStyle::Bianca, DrBadgeStyle::Nera];

    pub fn label(self) -> &'static str {
        match self {
            DrBadgeStyle::Colorata => "Colorata",
            DrBadgeStyle::Bianca => "Bianca",
            DrBadgeStyle::Nera => "Nera",
        }
    }
}

impl std::fmt::Display for DrBadgeStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrResult {
    pub value: f64,
    /// Unix epoch seconds.
    pub measured: f64,
}

impl DrResult {
    pub fn dr(&self) -> i32 {
        self.value.round() as i32
    }
}

/// Normalizes a Jellyfin item id to 32 lowercase hex characters.
pub fn normalize_id(raw: &str) -> Option<String> {
    let clean: String = raw.trim().chars().filter(|&c| c != '-').map(|c| c.to_ascii_lowercase()).collect();
    if clean.len() == 32 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(clean)
    } else {
        None
    }
}

/// RGB stops matching `DRScale` in Ampfin Swift (0..20 scale: red <=7, amber 8-13, green >=14).
pub fn dr_color_rgb(value: f64) -> (f32, f32, f32) {
    const STOPS: [(f64, (f32, f32, f32)); 5] = [
        (0.0, (0.85, 0.16, 0.14)),
        (7.0, (0.90, 0.30, 0.12)),
        (10.0, (0.93, 0.62, 0.08)),
        (13.0, (0.88, 0.72, 0.10)),
        (14.0, (0.20, 0.72, 0.32)),
    ];
    let v = value.clamp(0.0, 20.0);
    for w in STOPS.windows(2) {
        let (x0, c0) = w[0];
        let (x1, c1) = w[1];
        if v <= x1 {
            let t = ((v - x0) / (x1 - x0)).clamp(0.0, 1.0) as f32;
            return (c0.0 + (c1.0 - c0.0) * t, c0.1 + (c1.1 - c0.1) * t, c0.2 + (c1.2 - c0.2) * t);
        }
    }
    STOPS.last().unwrap().1
}

#[derive(Debug, Clone, Default)]
pub struct DrStore {
    pub results: HashMap<String, DrResult>,
}

impl DrStore {
    fn path() -> std::path::PathBuf {
        config::config_dir().join("dr-results.json")
    }

    pub fn load() -> DrStore {
        let results = std::fs::read(Self::path())
            .ok()
            .and_then(|d| serde_json::from_slice::<HashMap<String, DrResult>>(&d).ok())
            .unwrap_or_default();
        DrStore { results }
    }

    pub fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.results) {
            let _ = config::write_atomic(&Self::path(), &bytes);
        }
    }

    pub fn get(&self, item_id: &str) -> Option<&DrResult> {
        self.results.get(item_id).or_else(|| normalize_id(item_id).and_then(|k| self.results.get(&k)))
    }

    pub fn song_dr(&self, item_id: &str) -> Option<i32> {
        self.get(item_id).map(DrResult::dr)
    }

    pub fn record(&mut self, item_id: &str, value: f64) {
        let id = normalize_id(item_id).unwrap_or_else(|| item_id.to_string());
        self.results.insert(id, DrResult { value, measured: timeutil::now_unix() });
    }

    pub fn album_stats(&self, library: &Library, album_id: &str) -> Option<DrAlbumStats> {
        let tracks = library.album_tracks(album_id);
        let total = tracks.len();
        let mut values = Vec::new();
        for t in &tracks {
            if let Some(r) = self.get(&t.id) {
                values.push(r.value);
            }
        }
        if values.is_empty() {
            return None;
        }
        let measured = values.len();
        let mean = values.iter().sum::<f64>() / measured as f64;
        let dr = mean.round() as i32;
        let min_dr = values.iter().map(|v| v.round() as i32).min().unwrap_or(0);
        let max_dr = values.iter().map(|v| v.round() as i32).max().unwrap_or(0);
        let coverage = if total == 0 { 0.0 } else { measured as f64 / total as f64 };
        Some(DrAlbumStats {
            album_id: album_id.to_string(),
            mean,
            dr,
            min_dr,
            max_dr,
            spread: max_dr - min_dr,
            measured,
            total,
            coverage,
        })
    }

    pub fn album_dr(&self, library: &Library, album_id: &str) -> Option<i32> {
        self.album_stats(library, album_id).map(|s| s.dr)
    }

    /// Exports in Ampfin iOS/Mac JSON format (`{ id: { measured: ISO8601, value } }`, sorted keys).
    pub fn export_json(&self) -> Vec<u8> {
        let mut map = std::collections::BTreeMap::new();
        for (id, r) in &self.results {
            map.insert(
                id.clone(),
                serde_json::json!({
                    "measured": timeutil::format_iso8601_utc(r.measured),
                    "value": r.value,
                }),
            );
        }
        serde_json::to_vec_pretty(&map).unwrap_or_default()
    }

    /// Imports JSON (flat or nested) or CSV into the store, matching `DRImport.swift`.
    pub fn import_bytes(&mut self, raw: &[u8], known_ids: &HashSet<String>) -> Result<DrImportSummary, String> {
        let parsed = parse_import(raw)?;
        let now = timeutil::now_unix();
        let known_norm: HashSet<String> = known_ids.iter().filter_map(|id| normalize_id(id)).collect();
        let mut summary = DrImportSummary { invalid: parsed.invalid, ..Default::default() };
        for (id, row) in parsed.rows {
            if !known_norm.is_empty() && !known_norm.contains(&id) {
                summary.skipped += 1;
                continue;
            }
            if let Some(old) = self.results.get(&id) {
                if (old.value * 100.0).round() == (row.value * 100.0).round() {
                    summary.unchanged += 1;
                    continue;
                }
            }
            self.results.insert(id, DrResult { value: row.value, measured: row.measured.unwrap_or(now) });
            summary.imported += 1;
        }
        if summary.imported > 0 {
            self.save();
        }
        Ok(summary)
    }
}

#[derive(Debug, Clone)]
pub struct DrAlbumStats {
    pub album_id: String,
    pub mean: f64,
    pub dr: i32,
    pub min_dr: i32,
    pub max_dr: i32,
    pub spread: i32,
    pub measured: usize,
    pub total: usize,
    pub coverage: f64,
}

#[derive(Debug, Clone)]
pub struct DrSongRow {
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_id: Option<String>,
    pub value: Option<f64>,
    pub dr: i32, // -1 if unmeasured
}

#[derive(Debug, Clone)]
pub struct DrAlbumRow {
    pub album_id: String,
    pub name: String,
    pub artist: String,
    pub year: Option<i32>,
    pub stats: Option<DrAlbumStats>,
    pub dr: i32, // -1 if unmeasured
}

impl DrStore {
    pub fn song_ranking(&self, library: &Library) -> Vec<DrSongRow> {
        let mut rows: Vec<(usize, DrSongRow)> = library
            .tracks
            .iter()
            .enumerate()
            .map(|(idx, t)| {
                let value = self.get(&t.id).map(|r| r.value);
                let dr = value.map(|v| v.round() as i32).unwrap_or(-1);
                let artist = library.artist_name(t).unwrap_or("").to_string();
                let album = t.album.clone().unwrap_or_default();
                (
                    idx,
                    DrSongRow {
                        track_id: t.id.clone(),
                        title: t.name.clone(),
                        artist,
                        album,
                        album_id: t.album_id.clone(),
                        value,
                        dr,
                    },
                )
            })
            .collect();
        rows.sort_by(|(i1, a), (i2, b)| {
            b.dr.cmp(&a.dr)
                .then_with(|| {
                    let k1 = format!("{}\0{}\0{}", a.artist.to_lowercase(), a.album.to_lowercase(), a.title.to_lowercase());
                    let k2 = format!("{}\0{}\0{}", b.artist.to_lowercase(), b.album.to_lowercase(), b.title.to_lowercase());
                    k1.cmp(&k2)
                })
                .then_with(|| i1.cmp(i2))
        });
        rows.into_iter().map(|(_, r)| r).collect()
    }

    pub fn album_ranking(&self, library: &Library) -> Vec<DrAlbumRow> {
        let mut rows: Vec<(usize, DrAlbumRow)> = library
            .albums
            .iter()
            .enumerate()
            .map(|(idx, a)| {
                let stats = self.album_stats(library, &a.id);
                let dr = stats.as_ref().map(|s| s.dr).unwrap_or(-1);
                (
                    idx,
                    DrAlbumRow {
                        album_id: a.id.clone(),
                        name: a.name.clone(),
                        artist: a.album_artist.clone().unwrap_or_default(),
                        year: a.production_year,
                        stats,
                        dr,
                    },
                )
            })
            .collect();
        rows.sort_by(|(i1, a), (i2, b)| {
            b.dr.cmp(&a.dr)
                .then_with(|| {
                    let k1 = format!("{}\0{}", a.artist.to_lowercase(), a.name.to_lowercase());
                    let k2 = format!("{}\0{}", b.artist.to_lowercase(), b.name.to_lowercase());
                    k1.cmp(&k2)
                })
                .then_with(|| i1.cmp(i2))
        });
        rows.into_iter().map(|(_, r)| r).collect()
    }
}

// MARK: - Import Parser (Flat JSON, Nested JSON, CSV)

#[derive(Debug, Clone, Default)]
pub struct DrImportSummary {
    pub imported: usize,
    pub unchanged: usize,
    pub skipped: usize,
    pub invalid: usize,
}

struct ParsedRow {
    value: f64,
    measured: Option<f64>,
}

struct ParsedImport {
    rows: HashMap<String, ParsedRow>,
    invalid: usize,
}

fn parse_decimal(raw: &str) -> Option<f64> {
    let clean = raw.trim().replace(',', ".");
    let v: f64 = clean.parse().ok()?;
    if v.is_finite() && v.abs() < 1000.0 { Some(v) } else { None }
}

fn parse_json_value(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => {
            let f = n.as_f64()?;
            if f.is_finite() && f.abs() < 1000.0 { Some(f) } else { None }
        }
        serde_json::Value::String(s) => parse_decimal(s),
        _ => None,
    }
}

fn parse_measured(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::String(s) => timeutil::parse_iso8601(s),
        serde_json::Value::Number(n) => {
            let x = n.as_f64()?;
            if !x.is_finite() {
                return None;
            }
            // Swift `timeIntervalSinceReferenceDate` (2001) vs Unix epoch: values < 1.3e9 are Apple epoch.
            if x < 1_300_000_000.0 { Some(x + timeutil::APPLE_EPOCH_OFFSET) } else { Some(x) }
        }
        _ => None,
    }
}

fn parse_import(raw: &[u8]) -> Result<ParsedImport, String> {
    let bytes = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let first = bytes.iter().copied().find(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r'));
    if first == Some(b'{') {
        parse_json_import(bytes)
    } else {
        parse_csv_import(bytes)
    }
}

fn parse_json_import(bytes: &[u8]) -> Result<ParsedImport, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "file non UTF-8".to_string())?;
    let val: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => {
            // Sanitize Python non-standard tokens -Infinity, Infinity, NaN -> null.
            let sanitized = text
                .replace("-Infinity", "null")
                .replace("Infinity", "null")
                .replace("NaN", "null");
            serde_json::from_str(&sanitized).map_err(|e| format!("JSON non valido: {e}"))?
        }
    };
    let obj = val.as_object().ok_or_else(|| "atteso un oggetto JSON".to_string())?;
    let mut rows = HashMap::new();
    let mut invalid = 0usize;
    for (k, v) in obj {
        let Some(id) = normalize_id(k) else {
            invalid += 1;
            continue;
        };
        if let Some(inner) = v.as_object() {
            let Some(val) = inner.get("value").and_then(parse_json_value) else {
                invalid += 1;
                continue;
            };
            let measured = inner.get("measured").and_then(parse_measured);
            rows.insert(id, ParsedRow { value: val, measured });
        } else if let Some(val) = parse_json_value(v) {
            rows.insert(id, ParsedRow { value: val, measured: None });
        } else {
            invalid += 1;
        }
    }
    Ok(ParsedImport { rows, invalid })
}

fn split_csv_line(line: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.is_empty() {
            in_quotes = true;
        } else if c == delim {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

fn parse_csv_import(bytes: &[u8]) -> Result<ParsedImport, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "file CSV non UTF-8".to_string())?;
    let mut lines = text.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.trim().is_empty());
    let header_line = lines.next().ok_or_else(|| "CSV vuoto".to_string())?;
    let delim = if header_line.contains(';') && !header_line.contains(',') { ';' } else { ',' };
    let headers: Vec<String> = split_csv_line(header_line, delim)
        .into_iter()
        .map(|h| h.trim().to_lowercase())
        .collect();
    let id_col = headers.iter().position(|h| h == "id").ok_or_else(|| "colonna 'id' mancante nel CSV".to_string())?;
    let exact_col = headers.iter().position(|h| h == "dr esatto");
    let dr_col = headers.iter().position(|h| h == "dr");
    if exact_col.is_none() && dr_col.is_none() {
        return Err("colonna 'dr' o 'dr esatto' mancante nel CSV".into());
    }
    let mut rows = HashMap::new();
    let mut invalid = 0usize;
    for line in lines {
        let cols = split_csv_line(line, delim);
        let Some(raw_id) = cols.get(id_col) else {
            invalid += 1;
            continue;
        };
        let Some(id) = normalize_id(raw_id) else {
            invalid += 1;
            continue;
        };
        let val = exact_col
            .and_then(|i| cols.get(i))
            .and_then(|s| parse_decimal(s))
            .or_else(|| dr_col.and_then(|i| cols.get(i)).and_then(|s| parse_decimal(s)));
        match val {
            Some(v) => {
                rows.insert(id, ParsedRow { value: v, measured: None });
            }
            None => invalid += 1,
        }
    }
    Ok(ParsedImport { rows, invalid })
}

// MARK: - Binary Sync (`DisplayPreferences/amplifin-dr`)

const ENTRIES_PER_CHUNK: usize = 1250;
const ENTRY_BYTES: usize = 18;

fn hex_to_bytes16(id: &str) -> Option<[u8; 16]> {
    let norm = normalize_id(id)?;
    let b = norm.as_bytes();
    let mut out = [0u8; 16];
    for i in 0..16 {
        let hi = (b[i * 2] as char).to_digit(16)? as u8;
        let lo = (b[i * 2 + 1] as char).to_digit(16)? as u8;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn bytes16_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(32);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

pub fn dr_tenths(value: f64) -> i16 {
    (value * 10.0).round().clamp(i16::MIN as f64, i16::MAX as f64) as i16
}

/// Encodes DR results into Base64 binary chunks identical to `DRSyncCoding` in Ampfin Swift.
pub fn encode_sync_chunks(results: &HashMap<String, DrResult>) -> Vec<String> {
    let mut pairs: Vec<([u8; 16], i16)> = results
        .iter()
        .filter_map(|(k, v)| Some((hex_to_bytes16(k)?, dr_tenths(v.value))))
        .collect();
    pairs.sort_by_key(|(id, _)| *id);
    pairs
        .chunks(ENTRIES_PER_CHUNK)
        .map(|chunk| {
            let mut buf = Vec::with_capacity(chunk.len() * ENTRY_BYTES);
            for (id, tenths) in chunk {
                buf.extend_from_slice(id);
                buf.extend_from_slice(&tenths.to_be_bytes());
            }
            base64::engine::general_purpose::STANDARD.encode(buf)
        })
        .collect()
}

/// Decodes Base64 binary chunks from `DisplayPreferences/amplifin-dr` into `id -> tenths of dB`.
pub fn decode_sync_chunks(chunks: &[String]) -> HashMap<String, i16> {
    let mut out = HashMap::new();
    for chunk in chunks {
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(chunk.trim()) else {
            continue;
        };
        for entry in bytes.chunks_exact(ENTRY_BYTES) {
            let id = bytes16_to_hex(&entry[..16]);
            let tenths = i16::from_be_bytes([entry[16], entry[17]]);
            out.insert(id, tenths);
        }
    }
    out
}

#[derive(Debug, Clone, Default)]
pub struct DrSyncSummary {
    pub pulled: usize,
    pub pushed: usize,
}

/// Syncs `store` bidirectionally with Jellyfin `DisplayPreferences/amplifin-dr`.
pub async fn sync_with_server(api: &Api, store: &mut DrStore, force_upload: bool) -> ApiResult<DrSyncSummary> {
    let remote = api.load_dr_chunks().await?;
    let mut pulled = 0usize;
    let mut remote_map: HashMap<String, i16> = HashMap::new();
    if let Some((chunks, remote_date)) = remote {
        remote_map = decode_sync_chunks(&chunks);
        for (id, remote_tenths) in &remote_map {
            let accept = match store.results.get(id) {
                None => true,
                Some(local) => dr_tenths(local.value) != *remote_tenths && remote_date > local.measured,
            };
            if accept {
                store.results.insert(
                    id.clone(),
                    DrResult { value: *remote_tenths as f64 / 10.0, measured: remote_date },
                );
                pulled += 1;
            }
        }
    }
    if pulled > 0 {
        store.save();
    }

    let differs = force_upload
        || store.results.iter().any(|(id, local)| {
            normalize_id(id).is_some_and(|norm| remote_map.get(&norm) != Some(&dr_tenths(local.value)))
        });

    let mut pushed = 0usize;
    if differs && !store.results.is_empty() {
        let chunks = encode_sync_chunks(&store.results);
        let now = timeutil::now_unix();
        api.save_dr_chunks(&chunks, now).await?;
        pushed = store.results.len();
    }
    Ok(DrSyncSummary { pulled, pushed })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_known_signal_like_swift() {
        // Exact port of DRMeterTests.measuresKnownSignal:
        // 10 blocks of 3s mono 8 kHz: 2 loud sines (0.2), 8 quiet (0.05), 2 with 0.8 spike -> 20*log10(0.8/0.2) = 12.04 dB.
        let sr = 8000u32;
        let block = 3 * sr as usize;
        let mut meter = DrMeter::new(sr, 1);
        let mut samples = Vec::with_capacity(10 * block);
        for index in 0..10 {
            let amp: f32 = if index < 2 { 0.2 } else { 0.05 };
            for n in 0..block {
                samples.push(amp * (2.0 * std::f32::consts::PI * 440.0 * n as f32 / sr as f32).sin());
            }
            if index == 5 || index == 6 {
                samples[index * block + 1] = 0.8;
            }
        }
        meter.feed_interleaved(&samples);
        let dr = meter.finish().unwrap();
        assert!((dr - 12.04).abs() < 0.1, "expected ~12.04 dB, got {dr}");
    }

    #[test]
    fn sync_wire_roundtrip() {
        let mut map = HashMap::new();
        map.insert("0123456789abcdef0123456789abcdef".into(), DrResult { value: 12.34, measured: 100.0 });
        map.insert("fedcba9876543210fedcba9876543210".into(), DrResult { value: 6.76, measured: 100.0 });
        let chunks = encode_sync_chunks(&map);
        assert_eq!(chunks.len(), 1);
        let decoded = decode_sync_chunks(&chunks);
        assert_eq!(decoded.get("0123456789abcdef0123456789abcdef"), Some(&123));
        assert_eq!(decoded.get("fedcba9876543210fedcba9876543210"), Some(&68));
    }

    #[test]
    fn import_flat_nested_and_csv() {
        let mut store = DrStore::default();
        let known = HashSet::new();
        let flat = br#"{"01234567-89ab-cdef-0123-456789abcdef": 11.4, "bad": 5.0}"#;
        let s1 = store.import_bytes(flat, &known).unwrap();
        assert_eq!(s1.imported, 1);
        assert_eq!(s1.invalid, 1);
        assert_eq!(store.song_dr("0123456789abcdef0123456789abcdef"), Some(11));

        let csv = b"id;dr esatto;dr\nfedcba9876543210fedcba9876543210;14,2;14\n";
        let s2 = store.import_bytes(csv, &known).unwrap();
        assert_eq!(s2.imported, 1);
        assert_eq!(store.song_dr("fedcba9876543210fedcba9876543210"), Some(14));
    }
}
