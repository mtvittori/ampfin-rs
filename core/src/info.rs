//! Streaming quality choices, track sorting + Italian month grouping (`TrackSort.swift`),
//! and detailed track/album metadata inspector (`ItemInfoSheet.swift`).

use crate::library::Library;
use crate::models::AudioItem;
use crate::timeutil;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

// MARK: - Streaming Quality

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamQuality {
    #[default]
    Original,
    Flac48,
    Aac320,
    Aac256,
    Aac192,
    Aac128,
}

impl StreamQuality {
    pub const ALL: [StreamQuality; 6] = [
        StreamQuality::Original,
        StreamQuality::Flac48,
        StreamQuality::Aac320,
        StreamQuality::Aac256,
        StreamQuality::Aac192,
        StreamQuality::Aac128,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StreamQuality::Original => "Originale (Direct Play)",
            StreamQuality::Flac48 => "FLAC 48 kHz (downsampled)",
            StreamQuality::Aac320 => "AAC 320 kbps",
            StreamQuality::Aac256 => "AAC 256 kbps",
            StreamQuality::Aac192 => "AAC 192 kbps",
            StreamQuality::Aac128 => "AAC 128 kbps",
        }
    }

    pub fn stream_path(self, item_id: &str) -> String {
        match self {
            StreamQuality::Original => format!("/Audio/{item_id}/stream?static=true"),
            StreamQuality::Flac48 => format!(
                "/Audio/{item_id}/stream.flac?static=false&audioCodec=flac&container=flac&audioSampleRate=48000&maxAudioSampleRate=48000&maxAudioBitDepth=24&audioChannels=2"
            ),
            StreamQuality::Aac320 => format!("/Audio/{item_id}/stream?audioBitRate=320000&audioCodec=aac&static=false"),
            StreamQuality::Aac256 => format!("/Audio/{item_id}/stream?audioBitRate=256000&audioCodec=aac&static=false"),
            StreamQuality::Aac192 => format!("/Audio/{item_id}/stream?audioBitRate=192000&audioCodec=aac&static=false"),
            StreamQuality::Aac128 => format!("/Audio/{item_id}/stream?audioBitRate=128000&audioCodec=aac&static=false"),
        }
    }

    pub fn ext_hint(self, original: Option<&str>) -> String {
        match self {
            StreamQuality::Original => original.unwrap_or("audio").to_string(),
            StreamQuality::Flac48 => "flac".into(),
            StreamQuality::Aac320 | StreamQuality::Aac256 | StreamQuality::Aac192 | StreamQuality::Aac128 => "m4a".into(),
        }
    }
}

impl std::fmt::Display for StreamQuality {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

// MARK: - TrackSort (`TrackSort.swift`)

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrackSort {
    #[default]
    Name,
    Artist,
    Added,
}

impl TrackSort {
    pub const ALL: [TrackSort; 3] = [TrackSort::Name, TrackSort::Artist, TrackSort::Added];

    pub fn label(self) -> &'static str {
        match self {
            TrackSort::Name => "Nome",
            TrackSort::Artist => "Artista",
            TrackSort::Added => "Aggiunti di recente",
        }
    }

    pub fn sort_tracks(self, library: &Library, tracks: &mut [AudioItem]) {
        match self {
            TrackSort::Name => {
                tracks.sort_by_cached_key(|t| t.name.to_lowercase());
            }
            TrackSort::Artist => {
                let keyed: Vec<(String, String, usize)> = tracks
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        (
                            library.artist_name(t).unwrap_or("").to_lowercase(),
                            t.album.as_deref().unwrap_or("").to_lowercase(),
                            i,
                        )
                    })
                    .collect();
                let mut order: Vec<usize> = (0..tracks.len()).collect();
                order.sort_by(|&a, &b| keyed[a].cmp(&keyed[b]));
                let sorted: Vec<AudioItem> = order.into_iter().map(|i| tracks[i].clone()).collect();
                tracks.clone_from_slice(&sorted);
            }
            TrackSort::Added => {
                tracks.sort_by(|a, b| {
                    let da = a.date_created.as_deref().and_then(timeutil::parse_iso8601);
                    let db = b.date_created.as_deref().and_then(timeutil::parse_iso8601);
                    match (db, da) {
                        (Some(x), Some(y)) => x.total_cmp(&y),
                        (Some(_), None) => std::cmp::Ordering::Less,
                        (None, Some(_)) => std::cmp::Ordering::Greater,
                        (None, None) => std::cmp::Ordering::Equal,
                    }
                });
            }
        }
    }

    /// Groups `.Added`-sorted tracks into Italian month sections (`"Ottobre 2026"`, `"Senza data"`).
    pub fn month_sections(tracks: &[AudioItem]) -> Vec<(String, Vec<usize>)> {
        let mut sections: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, t) in tracks.iter().enumerate() {
            let label = t
                .date_created
                .as_deref()
                .and_then(timeutil::parse_iso8601)
                .map(|ts| timeutil::italian_month_year(ts as i64))
                .unwrap_or_else(|| "Senza data".into());
            if sections.last().is_some_and(|(l, _)| l == &label) {
                sections.last_mut().unwrap().1.push(i);
            } else {
                sections.push((label, vec![i]));
            }
        }
        sections
    }
}

impl std::fmt::Display for TrackSort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

// MARK: - ItemInfo (`ItemInfoSheet.swift`)

#[derive(Debug, Clone)]
pub struct InfoSection {
    pub title: String,
    pub rows: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct ItemInfo {
    pub title: String,
    pub sections: Vec<InfoSection>,
    /// Short badge text for the player (e.g. `"FLAC · 24 bit / 96 kHz"`).
    pub audio_badge: Option<String>,
}

fn non_empty(s: Option<&str>) -> Option<String> {
    let t = s?.trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

fn format_sample_rate(hz: i64) -> String {
    if hz >= 1000 {
        let khz = hz as f64 / 1000.0;
        if (khz - khz.round()).abs() < 0.05 {
            format!("{} kHz", khz.round() as i64)
        } else {
            format!("{khz:.1} kHz")
        }
    } else {
        format!("{hz} Hz")
    }
}

fn format_bytes(b: i64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut val = b.max(0) as f64;
    let mut u = 0;
    while val >= 1024.0 && u + 1 < UNITS.len() {
        val /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{b} B")
    } else {
        format!("{val:.1} {}", UNITS[u])
    }
}

fn format_duration_ticks(ticks: i64) -> String {
    let s = (ticks.max(0) / 10_000_000) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn provider_label(k: &str) -> &str {
    match k {
        "MusicBrainzTrack" => "MusicBrainz Track",
        "MusicBrainzRecording" => "MusicBrainz Recording",
        "MusicBrainzAlbum" => "MusicBrainz Album",
        "MusicBrainzReleaseGroup" => "MusicBrainz Release Group",
        "MusicBrainzAlbumArtist" => "MusicBrainz Album Artist",
        "MusicBrainzArtist" => "MusicBrainz Artist",
        other => other,
    }
}

fn build_ids_section(json: &serde_json::Value) -> Option<InfoSection> {
    let mut rows = Vec::new();
    if let Some(obj) = json["ProviderIds"].as_object() {
        let mut keys: Vec<&String> = obj.keys().collect();
        keys.sort();
        for k in keys {
            if let Some(v) = obj.get(k).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                rows.push((provider_label(k).to_string(), v.to_string()));
            }
        }
    }
    if let Some(id) = non_empty(json["Id"].as_str()) {
        rows.push(("Jellyfin".into(), id));
    }
    if rows.is_empty() { None } else { Some(InfoSection { title: "Identificativi".into(), rows }) }
}

/// Parses Jellyfin `/Users/{uid}/Items/{id}` JSON into the exact sections of `ItemInfoSheet.swift`.
pub fn parse_track_info(json: &serde_json::Value, dr_value: Option<f64>) -> ItemInfo {
    let title = non_empty(json["Name"].as_str()).unwrap_or_else(|| "Brano".into());
    let mut sections = Vec::new();

    // 1. Brano
    let mut brano = Vec::new();
    if let Some(v) = non_empty(json["Name"].as_str()) {
        brano.push(("Titolo".into(), v));
    }
    if let Some(arr) = json["Artists"].as_array() {
        let list: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).filter(|s| !s.is_empty()).collect();
        if !list.is_empty() {
            brano.push(("Artisti".into(), list.join(", ")));
        }
    }
    if let Some(v) = non_empty(json["AlbumArtist"].as_str()) {
        brano.push(("Artista album".into(), v));
    }
    if let Some(v) = non_empty(json["Album"].as_str()) {
        brano.push(("Album".into(), v));
    }
    if let Some(n) = json["IndexNumber"].as_i64() {
        brano.push(("Traccia".into(), n.to_string()));
    }
    if let Some(n) = json["ParentIndexNumber"].as_i64() {
        brano.push(("Disco".into(), n.to_string()));
    }
    if let Some(y) = json["ProductionYear"].as_i64() {
        brano.push(("Anno".into(), y.to_string()));
    }
    if let Some(arr) = json["Genres"].as_array() {
        let list: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).filter(|s| !s.is_empty()).collect();
        if !list.is_empty() {
            brano.push(("Generi".into(), list.join(", ")));
        }
    }
    if let Some(people) = json["People"].as_array() {
        let composers: Vec<&str> = people
            .iter()
            .filter(|p| p["Type"].as_str() == Some("Composer"))
            .filter_map(|p| p["Name"].as_str())
            .collect();
        if !composers.is_empty() {
            brano.push(("Compositori".into(), composers.join(", ")));
        }
    }
    if let Some(ticks) = json["RunTimeTicks"].as_i64() {
        brano.push(("Durata".into(), format_duration_ticks(ticks)));
    }
    if let Some(hl) = json["HasLyrics"].as_bool() {
        brano.push(("Testo".into(), if hl { "Sì".into() } else { "No".into() }));
    }
    if let Some(dr) = dr_value {
        brano.push(("Dynamic Range".into(), format!("DR{} ({dr:.2})", dr.round() as i32)));
    }
    if !brano.is_empty() {
        sections.push(InfoSection { title: "Brano".into(), rows: brano });
    }

    // 2. File
    let mut file = Vec::new();
    let mut badge_parts = Vec::new();
    let source = json["MediaSources"].as_array().and_then(|a| a.first());
    let audio_stream = source
        .and_then(|s| s["MediaStreams"].as_array())
        .and_then(|arr| arr.iter().find(|s| s["Type"].as_str() == Some("Audio")));

    if let Some(fmt) = source.and_then(|s| non_empty(s["Container"].as_str())).or_else(|| non_empty(json["Container"].as_str())) {
        let up = fmt.to_uppercase();
        badge_parts.push(up.clone());
        file.push(("Formato".into(), up));
    }
    if let Some(codec) = audio_stream.and_then(|s| non_empty(s["Codec"].as_str())) {
        file.push(("Codec".into(), codec.to_uppercase()));
    }
    if let Some(br) = audio_stream.and_then(|s| s["BitRate"].as_i64()).or_else(|| source.and_then(|s| s["Bitrate"].as_i64())) {
        if br > 0 {
            file.push(("Bitrate".into(), format!("{} kbps", br / 1000)));
        }
    }
    let bit_depth = audio_stream.and_then(|s| s["BitDepth"].as_i64()).filter(|&d| d > 0);
    let sample_rate = audio_stream.and_then(|s| s["SampleRate"].as_i64()).filter(|&r| r > 0);
    if let Some(r) = sample_rate {
        file.push(("Frequenza".into(), format_sample_rate(r)));
    }
    if let Some(d) = bit_depth {
        file.push(("Profondità".into(), format!("{d} bit")));
    }
    match (bit_depth, sample_rate) {
        (Some(d), Some(r)) => badge_parts.push(format!("{d} bit / {}", format_sample_rate(r))),
        (None, Some(r)) => badge_parts.push(format_sample_rate(r)),
        _ => {}
    }
    if let Some(ch) = audio_stream.and_then(|s| s["Channels"].as_i64()).filter(|&c| c > 0) {
        let label = match ch {
            1 => "Mono".into(),
            2 => "Stereo".into(),
            n => format!("{n} canali"),
        };
        file.push(("Canali".into(), label));
    }
    if let Some(sz) = source.and_then(|s| s["Size"].as_i64()).filter(|&s| s > 0) {
        file.push(("Dimensione".into(), format_bytes(sz)));
    }
    if let Some(path) = source.and_then(|s| non_empty(s["Path"].as_str())).or_else(|| non_empty(json["Path"].as_str())) {
        file.push(("Percorso".into(), path));
    }
    if let Some(created) = json["DateCreated"].as_str().and_then(timeutil::parse_iso8601) {
        file.push(("Aggiunto il".into(), timeutil::italian_date_long(created as i64)));
    }
    if !file.is_empty() {
        sections.push(InfoSection { title: "File".into(), rows: file });
    }

    // 3. Volume
    let mut vol = Vec::new();
    if let Some(g) = json["NormalizationGain"].as_f64() {
        vol.push(("Normalizzazione".into(), format!("{g:+.1} dB")));
    }
    if let Some(lufs) = json["LUFS"].as_f64() {
        vol.push(("Loudness".into(), format!("{lufs:.1} LUFS")));
    }
    if !vol.is_empty() {
        sections.push(InfoSection { title: "Volume".into(), rows: vol });
    }

    // 4. Identificativi
    if let Some(ids) = build_ids_section(json) {
        sections.push(ids);
    }

    let audio_badge = if badge_parts.is_empty() { None } else { Some(badge_parts.join(" · ")) };
    ItemInfo { title, sections, audio_badge }
}

pub fn parse_album_info(json: &serde_json::Value, album_tracks: &[&AudioItem], dr_summary: Option<String>) -> ItemInfo {
    let title = non_empty(json["Name"].as_str()).unwrap_or_else(|| "Album".into());
    let mut sections = Vec::new();

    // 1. Album
    let mut alb = Vec::new();
    if let Some(v) = non_empty(json["Name"].as_str()) {
        alb.push(("Titolo".into(), v));
    }
    if let Some(v) = non_empty(json["AlbumArtist"].as_str()) {
        alb.push(("Artista".into(), v));
    }
    if let Some(y) = json["ProductionYear"].as_i64() {
        alb.push(("Anno".into(), y.to_string()));
    }
    if let Some(p) = json["PremiereDate"].as_str().and_then(timeutil::parse_iso8601) {
        alb.push(("Uscita".into(), timeutil::italian_date_long(p as i64)));
    }
    if let Some(arr) = json["Genres"].as_array() {
        let list: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).filter(|s| !s.is_empty()).collect();
        if !list.is_empty() {
            alb.push(("Generi".into(), list.join(", ")));
        }
    }
    if let Some(arr) = json["Studios"].as_array() {
        let list: Vec<&str> = arr.iter().filter_map(|s| s["Name"].as_str()).filter(|s| !s.is_empty()).collect();
        if !list.is_empty() {
            alb.push(("Etichetta".into(), list.join(", ")));
        }
    }
    if let Some(n) = json["ChildCount"].as_i64() {
        alb.push(("Brani".into(), n.to_string()));
    } else if !album_tracks.is_empty() {
        alb.push(("Brani".into(), album_tracks.len().to_string()));
    }
    if let Some(ticks) = json["CumulativeRunTimeTicks"].as_i64().or_else(|| json["RunTimeTicks"].as_i64()) {
        alb.push(("Durata".into(), format_duration_ticks(ticks)));
    }
    if let Some(dr) = dr_summary {
        alb.push(("Dynamic Range".into(), dr));
    }
    if let Some(v) = non_empty(json["Overview"].as_str()) {
        alb.push(("Descrizione".into(), v));
    }
    if !alb.is_empty() {
        sections.push(InfoSection { title: "Album".into(), rows: alb });
    }

    // 2. File
    let mut file = Vec::new();
    let fmts: BTreeSet<String> = album_tracks.iter().filter_map(|t| t.container_name()).map(|c| c.to_uppercase()).collect();
    if !fmts.is_empty() {
        file.push(("Formati".into(), fmts.into_iter().collect::<Vec<_>>().join(", ")));
    }
    if let Some(p) = non_empty(json["Path"].as_str()) {
        file.push(("Percorso".into(), p));
    }
    if let Some(created) = json["DateCreated"].as_str().and_then(timeutil::parse_iso8601) {
        file.push(("Aggiunto il".into(), timeutil::italian_date_long(created as i64)));
    }
    if !file.is_empty() {
        sections.push(InfoSection { title: "File".into(), rows: file });
    }

    if let Some(ids) = build_ids_section(json) {
        sections.push(ids);
    }

    ItemInfo { title, sections, audio_badge: None }
}
