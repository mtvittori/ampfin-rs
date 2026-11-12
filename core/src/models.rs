//! What Jellyfin sends, with the field names of its JSON.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ArtistInfo {
    pub name: String,
    pub id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserItemData {
    #[serde(default)]
    pub play_count: Option<i64>,
    #[serde(default)]
    pub last_played_date: Option<String>,
    #[serde(default)]
    pub is_favorite: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AudioItem {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub artists: Option<Vec<String>>,
    #[serde(default)]
    pub album_artists: Option<Vec<ArtistInfo>>,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub run_time_ticks: Option<i64>,
    #[serde(default)]
    pub album_id: Option<String>,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    /// File container ("flac", "mp3"), sent for every item.
    #[serde(default)]
    pub container: Option<String>,
    #[serde(default)]
    pub user_data: Option<UserItemData>,
    #[serde(default)]
    pub date_created: Option<String>,
    #[serde(default)]
    pub index_number: Option<i32>,
    #[serde(default)]
    pub parent_index_number: Option<i32>,
    #[serde(default)]
    pub production_year: Option<i32>,
    /// Only inside a playlist: the entry to take out (not the song's own id).
    #[serde(default)]
    pub playlist_item_id: Option<String>,
}

impl AudioItem {
    pub fn main_artist_name(&self) -> Option<&str> {
        self.album_artists
            .as_ref()
            .and_then(|a| a.first())
            .map(|a| a.name.as_str())
            .or_else(|| self.artists.as_ref().and_then(|a| a.first()).map(String::as_str))
    }

    /// Seconds.
    pub fn duration(&self) -> f64 {
        self.run_time_ticks.map(|t| t as f64 / 10_000_000.0).unwrap_or(0.0)
    }

    /// Lowercase container of the file, None when unknown.
    pub fn container_name(&self) -> Option<String> {
        let raw = self.container.as_deref().filter(|c| !c.is_empty())?.to_lowercase();
        // ffprobe names MP4 files "mov,mp4,m4a,3gp,3g2,mj2": the one that fits an audio file.
        if raw.contains(',') {
            let names: Vec<&str> = raw.split(',').collect();
            return Some(if names.contains(&"m4a") { "m4a".into() } else { names[0].to_string() });
        }
        Some(raw)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AlbumItem {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub album_artist: Option<String>,
    #[serde(default)]
    pub production_year: Option<i32>,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    #[serde(default)]
    pub date_created: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ArtistItem {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub genres: Option<Vec<String>>,
    #[serde(default)]
    pub image_tags: Option<HashMap<String, String>>,
    #[serde(default)]
    pub backdrop_image_tags: Option<Vec<String>>,
    /// Every server name folded into this entry (set by the merge, not by Jellyfin).
    #[serde(default, rename = "mergedNames", skip_serializing_if = "Option::is_none")]
    pub merged_names: Option<Vec<String>>,
}

impl ArtistItem {
    pub fn names(&self) -> Vec<&str> {
        match &self.merged_names {
            Some(names) => names.iter().map(String::as_str).collect(),
            None => vec![self.name.as_str()],
        }
    }

    pub fn has_photo(&self) -> bool {
        self.image_tags.as_ref().is_some_and(|t| t.contains_key("Primary"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PlaylistItem {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub child_count: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LibraryView {
    pub name: String,
    pub id: String,
    #[serde(default)]
    pub collection_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Items<T> {
    #[serde(default = "Vec::new")]
    pub items: Vec<T>,
}

#[derive(Debug, Clone)]
pub struct LyricLine {
    pub text: String,
    /// Seconds from the start; None for lyrics without timing.
    pub start: Option<f64>,
}
