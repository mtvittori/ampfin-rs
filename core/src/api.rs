//! The Jellyfin client. The home server (v12) refuses `X-Emby-Authorization` and `api_key`:
//! every request carries `Authorization: MediaBrowser …, Token="…"`.

use crate::covers::CoverCandidate;
use crate::models::*;
use futures_util::StreamExt;
use serde::de::DeserializeOwned;
use std::collections::HashSet;
use std::fmt;
use std::path::Path;
use tokio::io::AsyncWriteExt;

#[derive(Debug)]
pub enum ApiError {
    Request(String),
    Status(u16),
    Decode(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::Request(e) => write!(f, "la richiesta al server è fallita: {e}"),
            ApiError::Status(401) => write!(f, "utente o password non validi (401)"),
            ApiError::Status(code) => write!(f, "il server ha risposto con un errore ({code})"),
            ApiError::Decode(e) => write!(f, "risposta del server non leggibile: {e}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<reqwest::Error> for ApiError {
    fn from(e: reqwest::Error) -> Self {
        ApiError::Request(e.to_string())
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

pub struct Login {
    pub token: String,
    pub user_id: String,
    pub user_name: String,
}

/// Settings read from the backup the iOS/Mac app keeps on the server.
#[derive(Debug, Clone, Default)]
pub struct AppBackup {
    pub favorite_albums: Vec<String>,
    pub favorite_tracks: Vec<String>,
    pub auto_merge_duplicates: Option<bool>,
    pub split_credits: Option<bool>,
    pub manual_merges: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    pub server: String,
    pub user_id: String,
    token: String,
    device_id: String,
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap_or_default()
}

pub fn normalize_server(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else {
        format!("http://{url}")
    }
}

fn auth_value(device_id: &str, token: Option<&str>) -> String {
    let device = crate::config::device_name().replace('"', "");
    let mut value = format!(
        "MediaBrowser Client=\"Ampfin\", Device=\"{device}\", DeviceId=\"{device_id}\", Version=\"0.1.0\""
    );
    if let Some(token) = token {
        value.push_str(&format!(", Token=\"{token}\""));
    }
    value
}

pub async fn login(server: &str, device_id: &str, username: &str, password: &str) -> ApiResult<Login> {
    let server = normalize_server(server);
    let response = client()
        .post(format!("{server}/Users/AuthenticateByName"))
        .header("Authorization", auth_value(device_id, None))
        .json(&serde_json::json!({ "Username": username, "Pw": password }))
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(ApiError::Status(response.status().as_u16()));
    }
    let json: serde_json::Value = response.json().await.map_err(|e| ApiError::Decode(e.to_string()))?;
    let token = json["AccessToken"].as_str().ok_or_else(|| ApiError::Decode("manca AccessToken".into()))?;
    let user_id = json["User"]["Id"].as_str().ok_or_else(|| ApiError::Decode("manca User.Id".into()))?;
    Ok(Login {
        token: token.to_string(),
        user_id: user_id.to_string(),
        user_name: json["User"]["Name"].as_str().unwrap_or(username).to_string(),
    })
}

const TRACK_FIELDS: &str = "AlbumArtists,Artists,AlbumId,Genres,DateCreated";

impl Api {
    pub fn new(server: &str, user_id: &str, token: &str, device_id: &str) -> Api {
        Api {
            http: client(),
            server: normalize_server(server),
            user_id: user_id.to_string(),
            token: token.to_string(),
            device_id: device_id.to_string(),
        }
    }

    /// The `Authorization` header, also for the player's own HTTP requests.
    pub fn auth_header(&self) -> String {
        auth_value(&self.device_id, Some(&self.token))
    }

    fn get_request(&self, url: &str) -> reqwest::RequestBuilder {
        self.http.get(url).header("Authorization", self.auth_header())
    }

    async fn get_json<T: DeserializeOwned>(&self, endpoint: &str) -> ApiResult<T> {
        let response = self.get_request(&format!("{}{}", self.server, endpoint)).send().await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        let bytes = response.bytes().await?;
        serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))
    }

    async fn items<T: DeserializeOwned>(&self, endpoint: &str) -> ApiResult<Vec<T>> {
        Ok(self.get_json::<Items<T>>(endpoint).await?.items)
    }

    // MARK: Library

    pub async fn music_libraries(&self) -> ApiResult<Vec<LibraryView>> {
        let views: Vec<LibraryView> = self.items(&format!("/Users/{}/Views", self.user_id)).await?;
        Ok(views.into_iter().filter(|v| v.collection_type.as_deref() == Some("music")).collect())
    }

    /// The libraries to read: all the music ones except those switched off. Never empty
    /// unless the server has none.
    pub async fn enabled_library_ids(&self, disabled: &[String]) -> ApiResult<(Vec<String>, usize)> {
        let all = self.music_libraries().await?;
        if all.is_empty() {
            return Err(ApiError::Status(404));
        }
        let on: Vec<String> = all.iter().filter(|l| !disabled.contains(&l.id)).map(|l| l.id.clone()).collect();
        let total = all.len();
        Ok((if on.is_empty() { all.into_iter().map(|l| l.id).collect() } else { on }, total))
    }

    pub async fn tracks(&self, library_ids: &[String]) -> ApiResult<Vec<AudioItem>> {
        let mut seen = HashSet::new();
        let mut all = Vec::new();
        for id in library_ids {
            let list: Vec<AudioItem> = self
                .items(&format!(
                    "/Users/{}/Items?ParentId={id}&IncludeItemTypes=Audio&Recursive=true&Fields={TRACK_FIELDS}&SortBy=SortName&EnableUserData=true&EnableImages=false",
                    self.user_id
                ))
                .await?;
            all.extend(list.into_iter().filter(|t| seen.insert(t.id.clone())));
        }
        if library_ids.len() > 1 {
            all.sort_by_cached_key(|t| t.name.to_lowercase());
        }
        Ok(all)
    }

    /// Newest first.
    pub async fn albums(&self, library_ids: &[String]) -> ApiResult<Vec<AlbumItem>> {
        let mut seen = HashSet::new();
        let mut all = Vec::new();
        for id in library_ids {
            let list: Vec<AlbumItem> = self
                .items(&format!(
                    "/Users/{}/Items?ParentId={id}&IncludeItemTypes=MusicAlbum&Recursive=true&Fields=ProductionYear,AlbumArtists,DateCreated,Genres&SortBy=DateCreated,SortName&SortOrder=Descending&EnableUserData=true",
                    self.user_id
                ))
                .await?;
            all.extend(list.into_iter().filter(|a| seen.insert(a.id.clone())));
        }
        if library_ids.len() > 1 {
            all.sort_by(|a, b| b.date_created.cmp(&a.date_created));
        }
        Ok(all)
    }

    pub async fn artists(&self, library_ids: &[String], total_libraries: usize) -> ApiResult<Vec<ArtistItem>> {
        let everyone: Vec<ArtistItem> = self
            .items(&format!(
                "/Users/{}/Items?IncludeItemTypes=MusicArtist&Recursive=true&SortBy=SortName&Fields=Genres&EnableUserData=false",
                self.user_id
            ))
            .await?;
        if library_ids.len() >= total_libraries {
            return Ok(everyone);
        }
        let mut keep = HashSet::new();
        for id in library_ids {
            let list: Vec<ArtistItem> =
                self.items(&format!("/Artists?userId={}&ParentId={id}&Fields=Genres&EnableUserData=false", self.user_id)).await?;
            keep.extend(list.into_iter().map(|a| a.id));
        }
        Ok(everyone.into_iter().filter(|a| keep.contains(&a.id)).collect())
    }

    /// The songs of an album, in disc and track order.
    pub async fn album_tracks(&self, album_id: &str) -> ApiResult<Vec<AudioItem>> {
        let mut tracks: Vec<AudioItem> = self
            .items(&format!(
                "/Users/{}/Items?ParentId={album_id}&IncludeItemTypes=Audio&Fields={TRACK_FIELDS},ProductionYear&SortBy=ParentIndexNumber,IndexNumber,SortName",
                self.user_id
            ))
            .await?;
        tracks.sort_by_key(|t| (t.parent_index_number.unwrap_or(1), t.index_number.unwrap_or(i32::MAX)));
        Ok(tracks)
    }

    pub async fn playlists(&self) -> ApiResult<Vec<PlaylistItem>> {
        self.items(&format!(
            "/Users/{}/Items?IncludeItemTypes=Playlist&Recursive=true&SortBy=SortName&Fields=ChildCount",
            self.user_id
        ))
        .await
    }

    pub async fn playlist_items(&self, playlist_id: &str) -> ApiResult<Vec<AudioItem>> {
        self.items(&format!(
            "/Playlists/{playlist_id}/Items?UserId={}&Fields={TRACK_FIELDS},ProductionYear",
            self.user_id
        ))
        .await
    }

    /// A playlist of this account (empty when `item_ids` is empty), returns its id.
    pub async fn create_playlist(&self, name: &str, item_ids: &[String]) -> ApiResult<String> {
        let response = self
            .http
            .post(format!("{}/Playlists", self.server))
            .header("Authorization", self.auth_header())
            .json(&serde_json::json!({
                "Name": name,
                "Ids": item_ids,
                "UserId": self.user_id,
                "MediaType": "Audio",
            }))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        let json: serde_json::Value = response.json().await.map_err(|e| ApiError::Decode(e.to_string()))?;
        Ok(json["Id"].as_str().unwrap_or_default().to_string())
    }

    /// Adds songs to the end of a playlist. Ids go in chunks: a long list would not fit in a URL.
    pub async fn add_to_playlist(&self, playlist_id: &str, item_ids: &[String]) -> ApiResult<()> {
        for chunk in item_ids.chunks(80) {
            if chunk.is_empty() {
                continue;
            }
            let ids = chunk.join(",");
            let path = format!("/Playlists/{playlist_id}/Items?ids={ids}&userId={}", self.user_id);
            self.send_plain(reqwest::Method::POST, &path).await?;
        }
        Ok(())
    }

    /// Takes entries out of a playlist: `entry_ids` are the `PlaylistItemId`s, not the song ids.
    pub async fn remove_from_playlist(&self, playlist_id: &str, entry_ids: &[String]) -> ApiResult<()> {
        for chunk in entry_ids.chunks(80) {
            if chunk.is_empty() {
                continue;
            }
            let ids = chunk.join(",");
            self.send_plain(reqwest::Method::DELETE, &format!("/Playlists/{playlist_id}/Items?entryIds={ids}")).await?;
        }
        Ok(())
    }

    pub async fn delete_playlist(&self, playlist_id: &str) -> ApiResult<()> {
        self.send_plain(reqwest::Method::DELETE, &format!("/Items/{playlist_id}")).await
    }

    /// The last songs played, most recent first.
    pub async fn recently_played(&self, library_ids: &[String], limit: usize) -> ApiResult<Vec<AudioItem>> {
        let mut seen = HashSet::new();
        let mut all: Vec<AudioItem> = Vec::new();
        for id in library_ids {
            let list: Vec<AudioItem> = self
                .items(&format!(
                    "/Users/{}/Items?ParentId={id}&IncludeItemTypes=Audio&Recursive=true&Filters=IsPlayed&SortBy=DatePlayed&SortOrder=Descending&Limit={limit}&EnableUserData=true&Fields={TRACK_FIELDS}",
                    self.user_id
                ))
                .await?;
            all.extend(list.into_iter().filter(|t| seen.insert(t.id.clone())));
        }
        if library_ids.len() > 1 {
            let played = |t: &AudioItem| t.user_data.as_ref().and_then(|d| d.last_played_date.clone());
            all.sort_by(|a, b| played(b).cmp(&played(a)));
        }
        all.truncate(limit);
        Ok(all)
    }

    /// Marks or unmarks a song as a favorite of this account: Jellyfin's own hearts, the ones
    /// the app can change (the ones of the iOS/Mac app live in its backup and are read-only).
    pub async fn set_favorite(&self, item_id: &str, on: bool) -> ApiResult<()> {
        let url = format!("{}/Users/{}/FavoriteItems/{}", self.server, self.user_id, item_id);
        let request = if on { self.http.post(url) } else { self.http.delete(url) };
        let response = request.header("Authorization", self.auth_header()).send().await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        Ok(())
    }

    pub async fn lyrics(&self, item_id: &str) -> ApiResult<Vec<LyricLine>> {
        let response = self.get_request(&format!("{}/Audio/{item_id}/Lyrics", self.server)).send().await?;
        if !response.status().is_success() {
            return Ok(Vec::new());
        }
        let json: serde_json::Value = response.json().await.map_err(|e| ApiError::Decode(e.to_string()))?;
        Ok(json["Lyrics"]
            .as_array()
            .map(|lines| {
                lines
                    .iter()
                    .map(|line| LyricLine {
                        text: line["Text"].as_str().unwrap_or("").to_string(),
                        start: line["Start"].as_f64().map(|ticks| ticks / 10_000_000.0),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    // MARK: Files

    pub fn stream_url(&self, item_id: &str) -> String {
        format!("{}/Audio/{item_id}/stream?static=true", self.server)
    }

    pub fn stream_url_for_quality(&self, item_id: &str, quality: crate::info::StreamQuality) -> String {
        format!("{}{}", self.server, quality.stream_path(item_id))
    }

    pub fn image_url(&self, item_id: &str, size: u32) -> String {
        format!("{}/Items/{item_id}/Images/Primary?maxHeight={size}&maxWidth={size}&quality=90&format=Jpg", self.server)
    }

    pub async fn image(&self, item_id: &str, size: u32) -> ApiResult<Vec<u8>> {
        let response = self.get_request(&self.image_url(item_id, size)).send().await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        Ok(response.bytes().await?.to_vec())
    }

    pub async fn user_image(&self, size: u32) -> ApiResult<Vec<u8>> {
        let url = format!(
            "{}/Users/{}/Images/Primary?maxWidth={size}&maxHeight={size}&quality=90&format=Jpg",
            self.server, self.user_id
        );
        let response = self.get_request(&url).send().await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        Ok(response.bytes().await?.to_vec())
    }

    /// Full raw JSON for a single track or album (`ItemInfoSheet`).
    pub async fn fetch_item_details(&self, item_id: &str) -> ApiResult<serde_json::Value> {
        self.get_json(&format!("/Users/{}/Items/{item_id}", self.user_id)).await
    }

    /// Jellyfin Instant Mix seeded by a track, album, or artist.
    pub async fn fetch_instant_mix(&self, item_id: &str, limit: usize) -> ApiResult<Vec<AudioItem>> {
        self.items(&format!(
            "/Items/{item_id}/InstantMix?userId={}&limit={limit}&Fields={TRACK_FIELDS}",
            self.user_id
        ))
        .await
    }

    /// Fetches arbitrary items by ID in 100-item chunks (used by Playback Reporting stats).
    pub async fn fetch_items(&self, ids: &[String]) -> ApiResult<Vec<AudioItem>> {
        let mut out = Vec::new();
        for chunk in ids.chunks(100) {
            if chunk.is_empty() {
                continue;
            }
            let joined = chunk.join(",");
            let list: Vec<AudioItem> = self
                .items(&format!(
                    "/Users/{}/Items?Ids={joined}&Fields={TRACK_FIELDS}&EnableUserData=true",
                    self.user_id
                ))
                .await?;
            out.extend(list);
        }
        Ok(out)
    }

    /// Queries the optional Jellyfin Playback Reporting plugin SQL endpoint.
    pub async fn playback_reporting_rows(&self, sql: &str) -> ApiResult<Vec<Vec<String>>> {
        let response = self
            .http
            .post(format!("{}/user_usage_stats/submit_custom_query", self.server))
            .header("Authorization", self.auth_header())
            .json(&serde_json::json!({
                "CustomQueryString": sql,
                "ReplaceUserId": false,
            }))
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        let json: serde_json::Value = response.json().await.map_err(|e| ApiError::Decode(e.to_string()))?;
        let Some(arr) = json["results"].as_array() else {
            return Err(ApiError::Decode("campo 'results' mancante".into()));
        };
        Ok(arr
            .iter()
            .filter_map(|row| {
                row.as_array().map(|cols| {
                    cols.iter()
                        .map(|c| match c {
                            serde_json::Value::String(s) => s.clone(),
                            serde_json::Value::Number(n) => n.to_string(),
                            serde_json::Value::Null => String::new(),
                            other => other.to_string(),
                        })
                        .collect()
                })
            })
            .collect())
    }

    // MARK: Covers

    /// Whether this account may change images on the server: Jellyfin allows administrators only.
    pub async fn is_administrator(&self) -> ApiResult<bool> {
        let json: serde_json::Value = self.get_json(&format!("/Users/{}", self.user_id)).await?;
        Ok(json["Policy"]["IsAdministrator"].as_bool().unwrap_or(false))
    }

    /// The covers the server's own providers suggest (MusicBrainz, TheAudioDB…). The server
    /// asks them while the request waits, so this gives up after a while instead of hanging.
    pub async fn remote_covers(&self, item_id: &str) -> ApiResult<Vec<CoverCandidate>> {
        let url = format!("{}/Items/{item_id}/RemoteImages?type=Primary&includeAllLanguages=true", self.server);
        let response = self
            .get_request(&url)
            .timeout(std::time::Duration::from_secs(25))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        let json: serde_json::Value = response.json().await.map_err(|e| ApiError::Decode(e.to_string()))?;
        Ok(json["Images"]
            .as_array()
            .map(|images| {
                images
                    .iter()
                    .filter_map(|image| {
                        let url = image["Url"].as_str()?.to_string();
                        Some(CoverCandidate {
                            thumbnail: url.clone(),
                            url,
                            width: image["Width"].as_i64(),
                            height: image["Height"].as_i64(),
                            source: image["ProviderName"].as_str().unwrap_or("Jellyfin").to_string(),
                            title: None,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Makes a JPEG the item's cover. Jellyfin 12 wants the picture in base64 in the body:
    /// raw bytes answer 500. Doing it from here works even when the server itself cannot
    /// reach the store the picture came from.
    pub async fn set_cover(&self, item_id: &str, jpeg: &[u8]) -> ApiResult<()> {
        use base64::Engine;
        let body = base64::engine::general_purpose::STANDARD.encode(jpeg);
        let response = self
            .http
            .post(format!("{}/Items/{item_id}/Images/Primary", self.server))
            .header("Authorization", self.auth_header())
            .header(reqwest::header::CONTENT_TYPE, "image/jpeg")
            .body(body)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        Ok(())
    }

    /// Downloads an authenticated URL directly into `destination`. Returns size and MIME type.
    pub async fn download_url(&self, url: &str, destination: &Path) -> ApiResult<(u64, Option<String>)> {
        let response = self.get_request(url).send().await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.split(';').next().unwrap_or(v).trim().to_lowercase());
        let io = |e: std::io::Error| ApiError::Request(e.to_string());
        let mut file = tokio::fs::File::create(destination).await.map_err(io)?;
        let mut stream = response.bytes_stream();
        let mut size = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            size += chunk.len() as u64;
            file.write_all(&chunk).await.map_err(io)?;
        }
        file.flush().await.map_err(io)?;
        Ok((size, mime))
    }

    /// The original file of a song into `destination`. Returns its size and MIME type.
    pub async fn download_original(&self, item_id: &str, destination: &Path) -> ApiResult<(u64, Option<String>)> {
        self.download_url(&self.stream_url(item_id), destination).await
    }

    // MARK: Playback reports

    /// POST or DELETE without a body, the answer only checked for errors (playlists).
    async fn send_plain(&self, method: reqwest::Method, path: &str) -> ApiResult<()> {
        let response = self
            .http
            .request(method, format!("{}{}", self.server, path))
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        Ok(())
    }

    async fn post_session(&self, path: &str, body: serde_json::Value) -> ApiResult<()> {
        let response = self
            .http
            .post(format!("{}{}", self.server, path))
            .header("Authorization", self.auth_header())
            .json(&body)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        Ok(())
    }

    pub async fn report_start(&self, item_id: &str, session: &str) -> ApiResult<()> {
        self.post_session(
            "/Sessions/Playing",
            serde_json::json!({ "ItemId": item_id, "PlaySessionId": session, "PositionTicks": 0, "PlayMethod": "DirectPlay", "CanSeek": true }),
        )
        .await
    }

    pub async fn report_progress(&self, item_id: &str, session: &str, position: f64, paused: bool) -> ApiResult<()> {
        self.post_session(
            "/Sessions/Playing/Progress",
            serde_json::json!({ "ItemId": item_id, "PlaySessionId": session, "PositionTicks": ticks(position), "IsPaused": paused, "PlayMethod": "DirectPlay", "CanSeek": true }),
        )
        .await
    }

    pub async fn report_stopped(&self, item_id: &str, session: &str, position: f64) -> ApiResult<()> {
        self.post_session(
            "/Sessions/Playing/Stopped",
            serde_json::json!({ "ItemId": item_id, "PlaySessionId": session, "PositionTicks": ticks(position) }),
        )
        .await
    }

    // MARK: Backup of the iOS/Mac app (read only)

    /// Favorites and artist merges as the iOS/Mac app last saved them. `None` when there is
    /// no backup. Nothing is ever written back: this app doesn't know every key in it.
    pub async fn app_backup(&self) -> ApiResult<Option<AppBackup>> {
        use base64::Engine;
        let prefs: serde_json::Value = self
            .get_json(&format!("/DisplayPreferences/amplifin-backup?userId={}&client=amplifin", self.user_id))
            .await?;
        let Some(encoded) = prefs["CustomPrefs"]["amplifinBackup"].as_str() else {
            return Ok(None);
        };
        let data = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|e| ApiError::Decode(e.to_string()))?;
        let value = plist::Value::from_reader(std::io::Cursor::new(data)).map_err(|e| ApiError::Decode(e.to_string()))?;
        let Some(dict) = value.as_dictionary() else {
            return Ok(None);
        };
        let strings = |key: &str| -> Vec<String> {
            dict.get(key)
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_string().map(str::to_string)).collect())
                .unwrap_or_default()
        };
        Ok(Some(AppBackup {
            favorite_albums: strings("jellyfin_favorite_albums"),
            favorite_tracks: strings("jellyfin_favorite_tracks"),
            auto_merge_duplicates: dict.get("artistMerge_duplicates").and_then(|v| v.as_boolean()),
            split_credits: dict.get("artistMerge_splitCredits").and_then(|v| v.as_boolean()),
            manual_merges: dict
                .get("artistMerge_manual")
                .and_then(|v| v.as_dictionary())
                .map(|d| d.iter().filter_map(|(k, v)| Some((k.clone(), v.as_string()?.to_string()))).collect())
                .unwrap_or_default(),
        }))
    }

    // MARK: DR Sync (`DisplayPreferences/amplifin-dr`)

    /// Reads Base64 binary DR chunks and timestamp from `DisplayPreferences/amplifin-dr`.
    pub async fn load_dr_chunks(&self) -> ApiResult<Option<(Vec<String>, f64)>> {
        let prefs: serde_json::Value = self
            .get_json(&format!("/DisplayPreferences/amplifin-dr?userId={}&client=amplifin", self.user_id))
            .await?;
        let Some(custom) = prefs["CustomPrefs"].as_object() else {
            return Ok(None);
        };
        let count: usize = custom
            .get("drCount")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if count == 0 {
            return Ok(None);
        }
        let mut chunks = Vec::with_capacity(count);
        for i in 0..count {
            if let Some(s) = custom.get(&format!("dr{i}")).and_then(|v| v.as_str()) {
                chunks.push(s.to_string());
            }
        }
        let date: f64 = custom
            .get("drDate")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0);
        Ok(Some((chunks, date)))
    }

    /// Saves Base64 binary DR chunks to `DisplayPreferences/amplifin-dr`, preserving unrelated keys.
    pub async fn save_dr_chunks(&self, chunks: &[String], date: f64) -> ApiResult<()> {
        let endpoint = format!("/DisplayPreferences/amplifin-dr?userId={}&client=amplifin", self.user_id);
        let mut prefs: serde_json::Value = self.get_json(&endpoint).await.unwrap_or_else(|_| {
            serde_json::json!({
                "Id": "amplifin-dr",
                "Client": "amplifin",
                "CustomPrefs": {}
            })
        });
        let custom = prefs
            .as_object_mut()
            .ok_or_else(|| ApiError::Decode("DisplayPreferences non valido".into()))?
            .entry("CustomPrefs")
            .or_insert_with(|| serde_json::json!({}));
        if let Some(map) = custom.as_object_mut() {
            // Remove stale dr<digits> keys
            let stale: Vec<String> = map
                .keys()
                .filter(|k| k.starts_with("dr") && k.len() > 2 && k[2..].bytes().all(|b| b.is_ascii_digit()))
                .cloned()
                .collect();
            for k in stale {
                map.remove(&k);
            }
            for (i, chunk) in chunks.iter().enumerate() {
                map.insert(format!("dr{i}"), serde_json::Value::String(chunk.clone()));
            }
            map.insert("drCount".into(), serde_json::Value::String(chunks.len().to_string()));
            map.insert("drDate".into(), serde_json::Value::String(format!("{date:.0}")));
        }
        let response = self
            .http
            .post(format!("{}{}", self.server, endpoint))
            .header("Authorization", self.auth_header())
            .json(&prefs)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ApiError::Status(response.status().as_u16()));
        }
        Ok(())
    }
}

/// Every Jellyfin account the app is logged into: the main user first, then the others.
#[derive(Clone, Default)]
pub struct Accounts {
    list: Vec<(String, Api)>,
}

impl Accounts {
    pub fn new(list: Vec<(String, Api)>) -> Accounts {
        Accounts { list }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn main(&self) -> Option<&Api> {
        self.list.first().map(|(_, api)| api)
    }

    pub fn main_name(&self) -> &str {
        self.list.first().map(|(name, _)| name.as_str()).unwrap_or("")
    }

    pub fn names(&self) -> Vec<&str> {
        self.list.iter().map(|(name, _)| name.as_str()).collect()
    }

    /// The client of the account a playlist (or another per-user thing) belongs to; the main
    /// one when the owner is unknown, so older selections keep working.
    pub fn get(&self, owner: Option<&str>) -> Option<&Api> {
        owner
            .and_then(|owner| self.list.iter().find(|(name, _)| name == owner).map(|(_, api)| api))
            .or_else(|| self.main())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Api)> {
        self.list.iter().map(|(name, api)| (name.as_str(), api))
    }
}

impl crate::config::Config {
    /// A client for every account whose token is in the keyring, the main one first.
    pub fn clients(&self) -> Accounts {
        let mut list = Vec::new();
        for account in self.all_accounts() {
            if let Some(token) = self.token_for(&account.username) {
                list.push((account.username.clone(), Api::new(&self.server_url, &account.user_id, &token, &self.device_id)));
            }
        }
        Accounts::new(list)
    }
}

fn ticks(seconds: f64) -> i64 {
    (seconds.max(0.0) * 10_000_000.0) as i64
}
