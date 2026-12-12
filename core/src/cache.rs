//! Offline manual downloads (`DownloadManager.swift`) and smart replay song cache
//! (`AudioStreamCache.swift` with exact djb2 keying and 2-pass eviction policy).

use crate::api::{Api, ApiResult};
use crate::config;
use crate::models::AudioItem;
use crate::timeutil;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

// MARK: - Offline Downloads

fn data_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into()));
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
    base.join("ampfin")
}

pub fn downloads_dir() -> PathBuf {
    data_dir().join("downloads")
}

#[derive(Debug, Clone, Default)]
pub struct DownloadStore {
    /// `item_id -> path on disk`
    pub files: HashMap<String, PathBuf>,
}

impl DownloadStore {
    pub fn scan() -> Self {
        let mut files = HashMap::new();
        let dir = downloads_dir();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                        if ext == "part" || ext == "tmp" {
                            continue;
                        }
                    }
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        files.insert(stem.to_string(), path);
                    }
                }
            }
        }
        Self { files }
    }

    pub fn is_downloaded(&self, item_id: &str) -> bool {
        self.files.get(item_id).is_some_and(|p| p.exists())
    }

    pub fn local_path(&self, item_id: &str) -> Option<&Path> {
        self.files.get(item_id).map(PathBuf::as_path).filter(|p| p.exists())
    }

    pub fn total_bytes(&self) -> u64 {
        self.files
            .values()
            .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
            .sum()
    }

    pub fn remove(&mut self, item_id: &str) {
        if let Some(path) = self.files.remove(item_id) {
            let _ = std::fs::remove_file(path);
        }
    }

    pub fn clear_all(&mut self) {
        for path in self.files.values() {
            let _ = std::fs::remove_file(path);
        }
        self.files.clear();
    }
}

/// Downloads a single track into `downloads_dir()` atomically and returns its final path.
pub async fn download_track(api: &Api, track: &AudioItem) -> ApiResult<PathBuf> {
    let dir = downloads_dir();
    let _ = tokio::fs::create_dir_all(&dir).await;
    let ext = track.container_name().unwrap_or_else(|| "audio".into());
    let dest = dir.join(format!("{}.{ext}", track.id));
    let part = dir.join(format!("{}.{ext}.part", track.id));
    let result = api.download_original(&track.id, &part).await;
    match result {
        Ok(_) => {
            tokio::fs::rename(&part, &dest)
                .await
                .map_err(|e| crate::api::ApiError::Request(e.to_string()))?;
            Ok(dest)
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            Err(e)
        }
    }
}

// MARK: - Smart Replay Song Cache (`AudioStreamCache.swift`)

pub const PLAY_HISTORY_DAYS: f64 = 90.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SongCacheConfig {
    /// Maximum cache size in GiB (default 2, choices: 1, 2, 5, 10, 20).
    #[serde(default = "default_limit_gb")]
    pub limit_gb: u64,
    /// Expiry window in days (default 30; 0 = never expire by age; choices: 7, 30, 90, 0).
    #[serde(default = "default_window_days")]
    pub window_days: u32,
    /// Minimum plays within window to survive age expiry (default 2, >= 1).
    #[serde(default = "default_min_plays")]
    pub min_plays: usize,
}

fn default_limit_gb() -> u64 {
    2
}
fn default_window_days() -> u32 {
    30
}
fn default_min_plays() -> usize {
    2
}

impl Default for SongCacheConfig {
    fn default() -> Self {
        Self { limit_gb: default_limit_gb(), window_days: default_window_days(), min_plays: default_min_plays() }
    }
}

impl SongCacheConfig {
    pub fn limit_bytes(&self) -> u64 {
        self.limit_gb.max(1) * 1024 * 1024 * 1024
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntry {
    pub added: f64,
    pub plays: Vec<f64>,
}

pub fn stream_cache_dir() -> PathBuf {
    config::cache_dir().join("stream-cache")
}

/// djb2 32-bit hash matching `AudioStreamCache.swift`.
pub fn djb2(s: &str) -> u32 {
    let mut hash: u32 = 5381;
    for &b in s.as_bytes() {
        hash = hash.wrapping_shl(5).wrapping_add(hash).wrapping_add(b as u32);
    }
    hash
}

pub fn cache_key(item_id: &str, url: &str, ext: Option<&str>) -> String {
    let query = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    let hash = djb2(query);
    let ext = ext.filter(|e| !e.is_empty()).unwrap_or("audio").to_lowercase();
    format!("{item_id}-{hash:08x}.{ext}")
}

#[derive(Debug, Clone, Default)]
pub struct SongCache {
    pub index: HashMap<String, CacheEntry>,
}

impl SongCache {
    fn index_path() -> PathBuf {
        stream_cache_dir().join("index.json")
    }

    pub fn load() -> Self {
        let index = std::fs::read(Self::index_path())
            .ok()
            .and_then(|d| serde_json::from_slice::<HashMap<String, CacheEntry>>(&d).ok())
            .unwrap_or_default();
        Self { index }
    }

    pub fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec(&self.index) {
            let _ = config::write_atomic(&Self::index_path(), &bytes);
        }
    }

    pub fn file_path(key: &str) -> PathBuf {
        stream_cache_dir().join(key)
    }

    pub fn cached_file(&self, key: &str) -> Option<PathBuf> {
        let p = Self::file_path(key);
        if p.exists() { Some(p) } else { None }
    }

    pub fn record_play(&mut self, key: &str) {
        let now = timeutil::now_unix();
        self.index
            .entry(key.to_string())
            .and_modify(|e| e.plays.push(now))
            .or_insert_with(|| CacheEntry { added: now, plays: vec![now] });
        self.save();
    }

    pub fn total_bytes(&self) -> (usize, u64) {
        let dir = stream_cache_dir();
        let mut count = 0usize;
        let mut bytes = 0u64;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_file() && p.file_name().and_then(|n| n.to_str()) != Some("index.json") {
                    if let Ok(m) = std::fs::metadata(&p) {
                        count += 1;
                        bytes += m.len();
                    }
                }
            }
        }
        (count, bytes)
    }

    pub fn clear_all(&mut self) {
        let dir = stream_cache_dir();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let _ = std::fs::remove_file(e.path());
            }
        }
        self.index.clear();
        self.save();
    }

    /// Runs the exact 2-pass eviction policy from `SongCacheEviction.keysToRemove`.
    pub fn trim(&mut self, cfg: &SongCacheConfig, protected: &HashSet<String>) -> usize {
        let now = timeutil::now_unix();
        let history_cutoff = now - PLAY_HISTORY_DAYS * 86_400.0;
        let dir = stream_cache_dir();

        // Scan actual files on disk
        let mut sizes: HashMap<String, u64> = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let p = e.path();
                if !p.is_file() {
                    continue;
                }
                let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
                if name == "index.json" || name.ends_with(".part") || name.ends_with(".tmp") {
                    continue;
                }
                if let Ok(m) = std::fs::metadata(&p) {
                    sizes.insert(name.to_string(), m.len());
                }
            }
        }

        // Remove stale index entries not on disk and prune >90d plays
        self.index.retain(|k, _| sizes.contains_key(k));
        for entry in self.index.values_mut() {
            entry.plays.retain(|&t| t >= history_cutoff);
        }
        for key in sizes.keys() {
            self.index.entry(key.clone()).or_insert_with(|| CacheEntry { added: now, plays: Vec::new() });
        }

        let to_remove = keys_to_remove(&self.index, &sizes, cfg, protected, now);
        let removed = to_remove.len();
        for key in to_remove {
            let _ = std::fs::remove_file(Self::file_path(&key));
            self.index.remove(&key);
        }
        self.save();
        removed
    }
}

pub fn keys_to_remove(
    index: &HashMap<String, CacheEntry>,
    sizes: &HashMap<String, u64>,
    cfg: &SongCacheConfig,
    protected: &HashSet<String>,
    now: f64,
) -> Vec<String> {
    let eff_days = if cfg.window_days > 0 { cfg.window_days as f64 } else { PLAY_HISTORY_DAYS };
    let window = eff_days * 86_400.0;
    let since = now - window;
    let min_plays = cfg.min_plays.max(1);

    let plays_in_window = |e: &CacheEntry| e.plays.iter().filter(|&&t| t >= since).count();

    let mut removed = Vec::new();
    let mut kept: Vec<(&String, &CacheEntry, u64)> = Vec::new();
    let mut total: u64 = 0;

    for (key, &size) in sizes {
        if protected.contains(key) {
            total += size;
            continue;
        }
        let Some(entry) = index.get(key) else { continue };
        // Pass 1: age/inactivity expiry
        if cfg.window_days > 0 && (now - entry.added) >= window && plays_in_window(entry) < min_plays {
            removed.push(key.clone());
            continue;
        }
        total += size;
        kept.push((key, entry, size));
    }

    // Pass 2: size cap
    let limit = cfg.limit_bytes();
    if total > limit {
        kept.sort_by(|a, b| {
            let pa = plays_in_window(a.1);
            let pb = plays_in_window(b.1);
            let la = a.1.plays.iter().copied().fold(a.1.added, f64::max);
            let lb = b.1.plays.iter().copied().fold(b.1.added, f64::max);
            pa.cmp(&pb).then_with(|| la.total_cmp(&lb))
        });
        for (key, _, size) in kept {
            if total <= limit {
                break;
            }
            removed.push(key.clone());
            total = total.saturating_sub(size);
        }
    }
    removed
}

/// Caches a stream URL into `stream_cache_dir()` atomically.
pub async fn cache_stream(api: &Api, url: &str, key: &str) -> ApiResult<PathBuf> {
    let dir = stream_cache_dir();
    let _ = tokio::fs::create_dir_all(&dir).await;
    let dest = dir.join(key);
    if dest.exists() {
        return Ok(dest);
    }
    let part = dir.join(format!("{key}.part"));
    match api.download_url(url, &part).await {
        Ok(_) => {
            tokio::fs::rename(&part, &dest)
                .await
                .map_err(|e| crate::api::ApiError::Request(e.to_string()))?;
            Ok(dest)
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eviction_passes() {
        let now = 1_000_000_000.0;
        let day = 86_400.0;
        let mut idx = HashMap::new();
        let mut sizes = HashMap::new();
        // Old & underplayed -> Pass 1 removes
        idx.insert("old".into(), CacheEntry { added: now - 40.0 * day, plays: vec![now - 35.0 * day] });
        sizes.insert("old".into(), 100);
        // Young & 1 play -> Pass 1 keeps
        idx.insert("young".into(), CacheEntry { added: now - 5.0 * day, plays: vec![now - 4.0 * day] });
        sizes.insert("young".into(), 100);
        // Old & 3 recent plays -> Pass 1 keeps
        idx.insert("hot".into(), CacheEntry { added: now - 40.0 * day, plays: vec![now - 1.0 * day, now - 2.0 * day, now - 3.0 * day] });
        sizes.insert("hot".into(), 100);

        let cfg = SongCacheConfig { limit_gb: 1, window_days: 30, min_plays: 2 };
        let rm = keys_to_remove(&idx, &sizes, &cfg, &HashSet::new(), now);
        assert_eq!(rm, vec!["old".to_string()]);
    }
}
