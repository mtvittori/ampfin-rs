//! Ampfin for Omarchy: a Jellyfin music player with full feature parity with Ampfin iOS/Mac:
//! DR meter & sync, 10-band EQ, manual artist merge, scrobble stats, daily mixes, offline
//! downloads & smart replay cache, detailed item info, streaming quality, and Rockbox iPod
//! sync + library check.

mod desktop;
mod mpris;
mod player;
mod style;
mod ui;
mod views;

use ampfin_core::api::{self, Accounts, Api};
use ampfin_core::cache::{self, DownloadStore, SongCache};
use ampfin_core::config::{self, Config};
use ampfin_core::covers::{self, CoverCandidate};
use ampfin_core::dr::{self, DrBadgeStyle, DrImportSummary, DrStore, DrSyncSummary};
use ampfin_core::eq::EqPreset;
use ampfin_core::info::{self, ItemInfo, StreamQuality, TrackSort};
use ampfin_core::ipod::check::{self as ipod_check, IpodLibraryReport, SnoozeStore};
use ampfin_core::ipod::{self, sync, Format, Kind, Manifest, Selection, Source, Volume};
use ampfin_core::library::{GenreCount, Library};
use ampfin_core::mix::{self, Mix, SavedMixMap};
use ampfin_core::models::*;
use ampfin_core::stats::{self, ScrobblePeriod, ScrobbleReport};
use iced::widget::{image, operation, scrollable};
use iced::{Size, Subscription, Task};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub const PAGE_SCROLL: &str = "page";
pub const LYRICS_SCROLL: &str = "lyrics";

#[derive(Debug, Clone, PartialEq)]
pub enum InfoTarget {
    Track(String),
    Album(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    Home,
    Mixes,
    Mix(String),
    Artists,
    Artist(String),
    Albums,
    Album(String),
    Genres,
    Genre(String),
    Tracks,
    Playlists,
    Playlist(String),
    Favorites,
    Search,
    NowPlaying,
    Info(InfoTarget),
    Dr,
    Equalizer,
    Stats,
    Downloads,
    ArtistMerge,
    /// "Cambia copertina" for an album.
    Cover(String),
    /// "Aggiungi a playlist" for a song.
    AddTo(String),
    Ipod,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AlbumSort {
    Recent,
    Name,
    Artist,
}

impl AlbumSort {
    pub fn label(self) -> &'static str {
        match self {
            AlbumSort::Recent => "Recenti",
            AlbumSort::Name => "A–Z",
            AlbumSort::Artist => "Artista",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DrTab {
    #[default]
    Albums,
    Songs,
    Compare,
}

#[derive(Debug, Clone)]
pub struct PlanInfo {
    pub selected: usize,
    pub add: usize,
    pub add_bytes: i64,
    pub rename: usize,
    pub remove: usize,
    pub unchanged: usize,
    pub kept: usize,
    pub extra_bytes: i64,
}

#[derive(Debug, Clone)]
pub enum SyncEvent {
    Library(Arc<Library>),
    Progress(sync::Progress),
    Done(sync::Summary),
}

#[derive(Debug, Clone)]
pub enum DrEvent {
    Progress { done: usize, total: usize, title: String },
    Measured { id: String, value: f64 },
    Error(String),
    Done { measured: usize, failed: usize, cancelled: bool },
}

#[derive(Debug, Clone)]
pub enum IpodMsg {
    Format(Format),
    RemoveUnselected(bool),
    SkipDuplicates(bool),
    SourceOn(Source, bool),
    SourceCount(Source, usize),
    Toggle(Kind, String, String, Option<String>),
    RemoveEntry(usize),
    Import,
    CheckLibrary,
    Checked(Result<IpodLibraryReport, String>),
    HealDuplicates,
    SnoozeSuggestion(String),
    AddSuggestion(String, String),
    Preview,
    Planned(Result<(PlanInfo, Arc<Library>), String>),
    Sync,
    Event(SyncEvent),
    Cancel,
    Eject,
    Ejected(Result<(), String>),
}

#[derive(Debug, Clone)]
pub enum Msg {
    LoginServer(String),
    LoginUser(String),
    LoginPassword(String),
    LoginSubmit,
    LoggedIn(Result<(String, String, String, String), String>),
    Logout,
    Refresh,
    LibraryLoaded(Result<Arc<Library>, String>),
    RecentPlayed(Vec<AudioItem>),
    PlaylistTracks(String, Vec<AudioItem>),
    Libraries(Vec<LibraryView>),
    AccountUser(String),
    AccountPassword(String),
    AccountSubmit,
    AccountDone(Result<(String, String, String), String>),
    AccountRemove(String),
    LibraryOn(String, bool),
    Go(Page),
    Back,
    Search(String),
    AlbumSort(AlbumSort),
    TrackSort(TrackSort),
    Scrolled(scrollable::Viewport),
    Resized(Size),
    NeedCover(String),
    CoverDone(String, bool),
    CoverColor(String, Option<(f32, f32, f32)>),
    /// Plays the songs of the current page from this one on.
    PlayAt(usize),
    PlayAll { shuffle: bool },
    PlayAlbum(String),
    PlayTrackList(Vec<AudioItem>, usize, bool),
    InstantMix(String),
    InstantMixLoaded(Result<Vec<AudioItem>, String>),
    QueueJump(usize),
    QueueAppend(String),
    QueueRemove(usize),
    QueueMove(usize, i32),
    QueueClear,
    ToggleFavorite(String),
    FavoriteDone(String, bool, Result<(), String>),
    Lyrics(String, Vec<LyricLine>),
    ItemDetailsLoaded(String, Result<ItemInfo, String>),
    // Covers
    CoverCanEdit(String, Result<bool, String>),
    CoverServer(String, Result<Vec<CoverCandidate>, String>),
    CoverQuery(String),
    CoverSearch,
    CoverSearchDone(Vec<CoverCandidate>),
    CoverThumb(String),
    CoverThumbDone(String, bool),
    CoverPick(CoverCandidate),
    CoverUnpick,
    CoverApply,
    CoverApplied(Result<String, String>),
    CoverFile(String),
    CoverBrowse,
    CoverBrowsed(Option<PathBuf>),
    CoverUpload,
    // Playlists
    PlaylistName(String),
    PlaylistCreate,
    PlaylistCreated(Result<String, String>),
    PlaylistAdd(String, String),
    PlaylistRemoveEntry(String, String),
    PlaylistDeleteAsk(String),
    PlaylistDelete(String),
    /// `Some(playlist)`: its songs are read again.
    PlaylistDone(Option<String>, Result<(), String>),
    PlaylistDeleted(String, Result<(), String>),
    // Playback
    PlayPause,
    Next,
    Previous,
    SeekDrag(f64),
    SeekCommit,
    SeekTo(f64),
    Volume(f64),
    ToggleShuffle,
    ToggleRepeat,
    // Quality & Settings
    SetQuality(StreamQuality),
    SetNotifications(bool),
    SetAlbumColorBg(bool),
    SetDrPlayerBadge(bool),
    SetDrBadgeStyle(DrBadgeStyle),
    // Equalizer
    EqEnabled(bool),
    EqPreset(EqPreset),
    EqBand(usize, f64),
    EqReset,
    // DR Meter
    DrTab(DrTab),
    DrSearch(String),
    DrMeasureTrack(String),
    DrMeasureAlbum(String),
    DrMeasureLibrary,
    DrCancel,
    DrEvent(DrEvent),
    DrSync,
    DrSynced(Result<(DrStore, DrSyncSummary), String>),
    DrImportBrowse,
    DrImportPicked(Option<PathBuf>),
    DrExportBrowse,
    DrExportPicked(Option<PathBuf>),
    DrCompareSetA(String),
    DrCompareSetB(String),
    // Stats
    StatsRefresh,
    StatsPeriod(ScrobblePeriod),
    StatsLoaded(ScrobbleReport),
    StatsAvatarLoaded(Option<Vec<u8>>),
    StatsToggleExpand(u8),
    // Mixes
    MixSave(String),
    MixSaved(String, Result<(String, String), String>),
    // Offline & Cache
    DownloadTrack(String),
    DownloadAlbum(String),
    DownloadDone(String, Result<PathBuf, String>),
    RemoveDownload(String),
    ClearDownloads,
    CacheStored(String, bool),
    CacheLimitGb(u64),
    CacheWindowDays(u32),
    CacheMinPlays(usize),
    ClearCache,
    // Artist Merge
    MergeAutoToggle(bool),
    MergeSplitToggle(bool),
    MergeSearch(String),
    MergeSetPrimary(String),
    MergeToggleSecondary(String),
    MergeApply,
    MergeSeparateGroup(String),
    MergeStartFromArtist(String),
    // System
    KeyPressed(iced::keyboard::Key, iced::keyboard::Modifiers, bool),
    Tick,
    Mpris(mpris::Command),
    Ipod(IpodMsg),
    DismissError,
    Noop,
}

#[derive(Default)]
pub struct LoginForm {
    pub server: String,
    pub user: String,
    pub password: String,
    pub busy: bool,
    pub error: Option<String>,
}

/// The "Cambia copertina" page: what the server suggests, what the stores offer, and a file.
#[derive(Default)]
pub struct CoverState {
    pub album: String,
    pub query: String,
    pub file: String,
    /// `None` while the server is asked whether this account may change images.
    pub can_edit: Option<bool>,
    pub server: Vec<CoverCandidate>,
    pub store: Vec<CoverCandidate>,
    pub thumbs: HashSet<String>,
    pub thumb_failed: HashSet<String>,
    thumb_requested: HashSet<String>,
    pub loading_server: bool,
    pub searching: bool,
    pub pending: Option<CoverCandidate>,
    pub busy: bool,
    pub message: Option<String>,
    pub error: Option<String>,
}

/// The name field and the messages of the playlist pages.
#[derive(Default)]
pub struct PlaylistForm {
    /// The song "Aggiungi a playlist" is for; nothing when the field is on the Playlist page.
    pub add_track: Option<String>,
    pub name: String,
    pub busy: bool,
    pub message: Option<String>,
    /// A playlist waiting for "Confermi?".
    pub confirm_delete: Option<String>,
}

pub struct DrState {
    pub store: DrStore,
    pub tab: DrTab,
    pub search: String,
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub current: Option<String>,
    pub cancel: Arc<AtomicBool>,
    pub syncing: bool,
    pub message: Option<String>,
    pub compare_a: Option<String>,
    pub compare_b: Option<String>,
}

impl Default for DrState {
    fn default() -> Self {
        Self {
            store: DrStore::load(),
            tab: DrTab::Albums,
            search: String::new(),
            running: false,
            done: 0,
            total: 0,
            current: None,
            cancel: Arc::new(AtomicBool::new(false)),
            syncing: false,
            message: None,
            compare_a: None,
            compare_b: None,
        }
    }
}

pub struct StatsState {
    pub loading: bool,
    pub report: Option<ScrobbleReport>,
    pub period: ScrobblePeriod,
    pub avatar: Option<image::Handle>,
    pub expanded_artists: bool,
    pub expanded_albums: bool,
    pub expanded_tracks: bool,
}

impl Default for StatsState {
    fn default() -> Self {
        Self {
            loading: false,
            report: None,
            period: ScrobblePeriod::Month,
            avatar: None,
            expanded_artists: false,
            expanded_albums: false,
            expanded_tracks: false,
        }
    }
}

pub struct MixState {
    pub list: Vec<Mix>,
    pub saved: SavedMixMap,
    pub saving_id: Option<String>,
    pub message: Option<String>,
}

impl Default for MixState {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            saved: SavedMixMap::load(),
            saving_id: None,
            message: None,
        }
    }
}

pub struct OfflineState {
    pub downloads: DownloadStore,
    pub cache: SongCache,
    pub downloading: HashSet<String>,
    pub caching: HashSet<String>,
    pub message: Option<String>,
}

impl Default for OfflineState {
    fn default() -> Self {
        Self {
            downloads: DownloadStore::scan(),
            cache: SongCache::load(),
            downloading: HashSet::new(),
            caching: HashSet::new(),
            message: None,
        }
    }
}

#[derive(Default)]
pub struct MergeUiState {
    pub primary_id: Option<String>,
    pub selected_ids: HashSet<String>,
    pub search: String,
    pub message: Option<String>,
}

#[derive(Default)]
pub struct IpodState {
    pub volume: Option<Volume>,
    /// Songs and bytes the manifest lists, read when the iPod shows up.
    pub on_device: Option<(usize, i64)>,
    pub selection: Selection,
    pub stats: HashMap<String, sync::Stats>,
    pub total: sync::Stats,
    pub plan: Option<PlanInfo>,
    pub checking: bool,
    pub report: Option<IpodLibraryReport>,
    pub snooze: SnoozeStore,
    pub busy: bool,
    pub running: bool,
    pub progress: Option<sync::Progress>,
    pub summary: Option<sync::Summary>,
    pub message: Option<String>,
    pub cancel: Arc<AtomicBool>,
}

pub struct App {
    pub config: Config,
    pub api: Option<Api>,
    /// Every account with a token, main first: albums and artists come from the main one,
    /// playlists and hearts from all of them.
    pub accounts: Option<Accounts>,
    pub library: Arc<Library>,
    pub loading: bool,
    pub error: Option<String>,
    pub login: LoginForm,

    pub page: Page,
    last_artist_name: Option<String>,
    history: Vec<(Page, f32)>,
    pub scroll_y: f32,
    pub window: Size,
    pub search: String,
    pub album_sort: AlbumSort,
    pub track_sort: TrackSort,
    /// What the current page lists, worked out when it opens.
    pub view_tracks: Vec<AudioItem>,
    pub view_albums: Vec<AlbumItem>,
    pub view_artists: Vec<ArtistItem>,
    /// Worked out when the Genres page opens: the whole library, once.
    pub genres: Vec<GenreCount>,

    pub recent_played: Vec<AudioItem>,
    pub playlist_tracks: HashMap<String, Vec<AudioItem>>,
    pub libraries: Vec<LibraryView>,
    /// The form for adding another Jellyfin user.
    pub account_user: String,
    pub account_password: String,
    pub account_busy: bool,
    pub account_error: Option<String>,
    pub account_message: Option<String>,

    /// Ids whose image is on disk, asked for, or known to be missing.
    pub covers: HashSet<String>,
    cover_requested: HashSet<String>,
    pub cover_missing: HashSet<String>,
    /// Covers changed in this session: the file changed under the same name, so the picture
    /// is kept in memory with a fresh identity for iced's cache.
    pub cover_fresh: HashMap<String, image::Handle>,
    cover_changed: HashSet<String>,
    pub cover_colors: HashMap<String, (f32, f32, f32)>,
    cover_color_requested: HashSet<String>,
    pub cover: CoverState,
    pub playlist_form: PlaylistForm,

    /// Detailed metadata fetched on demand for `Page::Info` and Now Playing format badge.
    pub item_details: HashMap<String, ItemInfo>,
    pub info_loading: bool,

    pub dr: DrState,
    pub stats: StatsState,
    pub mixes: MixState,
    pub offline: OfflineState,
    pub merge_ui: MergeUiState,

    player: Option<player::Player>,
    mpris: Option<mpris::Handle>,
    pub queue: Vec<AudioItem>,
    pub current: Option<usize>,
    pub playing: bool,
    pub position: f64,
    pub seeking: Option<f64>,
    pub shuffle: bool,
    pub repeat: bool,
    /// The words of the song playing: its id and the lines (empty when there are none).
    pub lyrics: Option<(String, Vec<LyricLine>)>,
    last_lyric_index: Option<usize>,
    session: String,
    last_report: Instant,
    last_slow_tick: Instant,

    pub ipod: IpodState,
    theme_stamp: Option<SystemTime>,
    ticks: u64,
}

pub fn cover_path(id: &str) -> PathBuf {
    config::cache_dir().join("covers").join(format!("{id}.jpg"))
}

/// Where the small picture of a cover the user can pick is kept, named after its URL.
pub fn candidate_path(url: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    config::cache_dir().join("covers").join("candidates").join(format!("{:016x}.jpg", hasher.finish()))
}

#[derive(Debug, Clone)]
enum CoverSource {
    Url(String),
    File(PathBuf),
}

fn main() -> iced::Result {
    let _instance_lock = match desktop::acquire_single_instance() {
        Some(lock) => lock,
        None => return Ok(()),
    };
    style::reload();
    iced::application(App::boot, App::update, ui::view)
        .title("Ampfin")
        .theme(|_: &App| style::theme())
        .subscription(App::subscription)
        .window(iced::window::Settings {
            size: Size::new(1240.0, 800.0),
            min_size: Some(Size::new(780.0, 500.0)),
            platform_specific: iced::window::settings::PlatformSpecific { application_id: "ampfin".into(), ..Default::default() },
            ..Default::default()
        })
        .run()
}

impl App {
    fn boot() -> (App, Task<Msg>) {
        let config = Config::load();
        let accounts = config.is_logged_in().then(|| config.clients()).filter(|a| !a.is_empty());
        let api = accounts.as_ref().and_then(|a| a.main().cloned());
        let player = match player::Player::new() {
            Ok(player) => Some(player),
            Err(e) => {
                eprintln!("GStreamer non disponibile: {e}");
                None
            }
        };
        if let Some(player) = &player {
            player.set_volume(config.volume);
            player.set_eq(config.eq.effective_gains());
        }
        let covers = std::fs::read_dir(config::cache_dir().join("covers"))
            .map(|dir| dir.flatten().filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".jpg").map(str::to_string)).collect())
            .unwrap_or_default();
        let mut app = App {
            login: LoginForm { server: config.server_url.clone(), user: config.username.clone(), ..LoginForm::default() },
            config,
            api,
            accounts,
            library: Arc::new(Library::load_cached().unwrap_or_else(Library::empty)),
            loading: false,
            error: None,
            page: Page::Home,
            last_artist_name: None,
            history: Vec::new(),
            scroll_y: 0.0,
            window: Size::new(1240.0, 800.0),
            search: String::new(),
            album_sort: AlbumSort::Recent,
            track_sort: TrackSort::Name,
            view_tracks: Vec::new(),
            view_albums: Vec::new(),
            view_artists: Vec::new(),
            genres: Vec::new(),
            recent_played: Vec::new(),
            playlist_tracks: HashMap::new(),
            libraries: Vec::new(),
            account_user: String::new(),
            account_password: String::new(),
            account_busy: false,
            account_error: None,
            account_message: None,
            covers,
            cover_requested: HashSet::new(),
            cover_missing: HashSet::new(),
            cover_fresh: HashMap::new(),
            cover_changed: HashSet::new(),
            cover_colors: HashMap::new(),
            cover_color_requested: HashSet::new(),
            cover: CoverState::default(),
            playlist_form: PlaylistForm::default(),
            item_details: HashMap::new(),
            info_loading: false,
            dr: DrState::default(),
            stats: StatsState::default(),
            mixes: MixState::default(),
            offline: OfflineState::default(),
            merge_ui: MergeUiState::default(),
            player,
            mpris: Some(mpris::start()),
            queue: Vec::new(),
            current: None,
            playing: false,
            position: 0.0,
            seeking: None,
            shuffle: false,
            repeat: false,
            lyrics: None,
            last_lyric_index: None,
            session: String::new(),
            last_report: Instant::now(),
            last_slow_tick: Instant::now(),
            ipod: IpodState {
                selection: Selection::load(),
                snooze: SnoozeStore::load(),
                ..IpodState::default()
            },
            theme_stamp: style::stamp(),
            ticks: 0,
        };
        if app.login.server.is_empty() {
            app.login.server = "http://192.168.0.106:8096".into();
        }
        app.regenerate_mixes();
        app.rebuild_view();
        app.refresh_ipod();
        let start = if app.api.is_some() {
            Task::batch([app.fetch_everything(), app.sync_dr(false)])
        } else {
            Task::none()
        };
        (app, start)
    }

    fn subscription(&self) -> Subscription<Msg> {
        let tick = if self.playing && self.page == Page::NowPlaying {
            100
        } else if self.playing {
            150
        } else if self.ipod.running || self.dr.running {
            350
        } else {
            1500
        };
        Subscription::batch([
            iced::time::every(Duration::from_millis(tick)).map(|_| Msg::Tick),
            iced::event::listen_with(|event, status, _| match event {
                iced::Event::Window(iced::window::Event::Resized(size)) => Some(Msg::Resized(size)),
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                    Some(Msg::KeyPressed(key, modifiers, status == iced::event::Status::Ignored))
                }
                _ => None,
            }),
            Subscription::run(mpris::commands).map(Msg::Mpris),
        ])
    }

    pub fn logged_in(&self) -> bool {
        self.api.is_some()
    }

    pub fn can_go_back(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn current_track(&self) -> Option<&AudioItem> {
        self.current.and_then(|i| self.queue.get(i))
    }

    pub fn artist_of<'a>(&'a self, item: &'a AudioItem) -> &'a str {
        self.library.artist_name(item).unwrap_or("Artista sconosciuto")
    }

    /// Subtle background tint color for the active page (NowPlaying or Album), when enabled.
    pub fn active_bg_tint(&self) -> Option<(f32, f32, f32)> {
        if !self.config.album_color_bg {
            return None;
        }
        let id = match &self.page {
            Page::NowPlaying => self.current_track().map(|t| t.album_id.as_deref().unwrap_or(&t.id)),
            Page::Album(id) => Some(id.as_str()),
            _ => None,
        }?;
        self.cover_colors.get(id).copied()
    }

    fn request_cover_color(&mut self, id: String) -> Task<Msg> {
        if !self.config.album_color_bg || !self.covers.contains(&id) || self.cover_colors.contains_key(&id) || !self.cover_color_requested.insert(id.clone()) {
            return Task::none();
        }
        let path = cover_path(&id);
        Task::perform(
            async move {
                let rgb = tokio::task::spawn_blocking(move || covers::dominant_rgb(&path)).await.ok().flatten();
                (id, rgb)
            },
            |(id, rgb)| Msg::CoverColor(id, rgb),
        )
    }

    fn regenerate_mixes(&mut self) {
        if self.library.is_empty() {
            self.mixes.list.clear();
        } else {
            let user_key = if self.config.user_id.is_empty() { "local" } else { &self.config.user_id };
            self.mixes.list = mix::generate(&self.library, user_key);
        }
    }

    // MARK: Loading

    fn fetch_library(&mut self) -> Task<Msg> {
        let Some(accounts) = self.accounts.clone() else { return Task::none() };
        self.loading = true;
        let disabled = self.config.disabled_libraries.clone();
        Task::perform(
            async move { Library::fetch(&accounts, &disabled).await.map(Arc::new).map_err(|e| e.to_string()) },
            Msg::LibraryLoaded,
        )
    }

    fn fetch_recent_played(&self) -> Task<Msg> {
        let Some(accounts) = self.accounts.clone() else { return Task::none() };
        let disabled = self.config.disabled_libraries.clone();
        Task::perform(
            async move { Library::recently_played(&accounts, &disabled, 200).await },
            Msg::RecentPlayed,
        )
    }

    /// The songs of a playlist, asked for with the token of the account it came from.
    fn fetch_playlist(&self, id: &str) -> Task<Msg> {
        let Some(accounts) = self.accounts.clone() else { return Task::none() };
        let owner = self.library.playlist_owner(id).map(str::to_string);
        let Some(api) = accounts.get(owner.as_deref()).cloned() else { return Task::none() };
        let id = id.to_string();
        Task::perform(async move { (id.clone(), api.playlist_items(&id).await.unwrap_or_default()) }, |(id, items)| Msg::PlaylistTracks(id, items))
    }

    fn fetch_everything(&mut self) -> Task<Msg> {
        Task::batch([self.fetch_library(), self.fetch_recent_played()])
    }

    fn fetch_item_info(&mut self, target: &InfoTarget) -> Task<Msg> {
        let Some(api) = self.api.clone() else { return Task::none() };
        let id = match target {
            InfoTarget::Track(id) | InfoTarget::Album(id) => id.clone(),
        };
        if self.item_details.contains_key(&id) {
            self.info_loading = false;
            return Task::none();
        }
        self.info_loading = true;
        let is_album = matches!(target, InfoTarget::Album(_));
        let library = self.library.clone();
        let track_dr = self.dr.store.get(&id).map(|r| r.value);
        let album_dr_text = if is_album {
            self.dr
                .store
                .album_stats(&self.library, &id)
                .map(|s| format!("DR{} (min DR{}, max DR{}, {}/{})", s.dr, s.min_dr, s.max_dr, s.measured, s.total))
        } else {
            None
        };
        Task::perform(
            async move {
                let raw = api.fetch_item_details(&id).await.map_err(|e| e.to_string())?;
                let parsed = if is_album {
                    let tracks = library.album_tracks(&id);
                    info::parse_album_info(&raw, &tracks, album_dr_text)
                } else {
                    info::parse_track_info(&raw, track_dr)
                };
                Ok((id, parsed))
            },
            |res| match res {
                Ok((id, info)) => Msg::ItemDetailsLoaded(id, Ok(info)),
                Err(e) => Msg::ItemDetailsLoaded(String::new(), Err(e)),
            },
        )
    }

    /// Works out what the current page lists.
    fn rebuild_view(&mut self) {
        let library = self.library.clone();
        let (mut tracks, mut albums, mut artists): (Vec<AudioItem>, Vec<AlbumItem>, Vec<ArtistItem>) = Default::default();
        match &self.page {
            Page::Home => {
                albums = library.albums.iter().take(18).cloned().collect();
                tracks = self.recent_played.iter().take(30).cloned().collect();
            }
            Page::Mix(mix_id) => {
                if let Some(m) = self.mixes.list.iter().find(|m| &m.id == mix_id) {
                    tracks = m.tracks.clone();
                }
            }
            Page::Artists => {
                artists = library.artists().to_vec();
                artists.sort_by_cached_key(|a| ampfin_core::merge::key(&a.name));
            }
            Page::Artist(id) => {
                if let Some(artist) = library.artists().iter().find(|a| &a.id == id) {
                    self.last_artist_name = Some(artist.name.clone());
                    albums = library.albums_by_artist(artist).into_iter().cloned().collect();
                    albums.sort_by(|a, b| b.production_year.cmp(&a.production_year).then(a.name.cmp(&b.name)));
                    let order: HashMap<&str, usize> = albums.iter().enumerate().map(|(i, a)| (a.id.as_str(), i)).collect();
                    tracks = library.tracks_by_artist(artist).into_iter().cloned().collect();
                    tracks.sort_by_key(|t| {
                        let album = t.album_id.as_deref().and_then(|id| order.get(id)).copied().unwrap_or(usize::MAX);
                        (album, t.parent_index_number.unwrap_or(1), t.index_number.unwrap_or(i32::MAX))
                    });
                }
            }
            Page::Albums => {
                albums = library.albums.clone();
                match self.album_sort {
                    AlbumSort::Recent => {}
                    AlbumSort::Name => albums.sort_by_cached_key(|a| a.name.to_lowercase()),
                    AlbumSort::Artist => albums.sort_by_cached_key(|a| {
                        (ampfin_core::merge::key(a.album_artist.as_deref().unwrap_or("")), a.production_year)
                    }),
                }
            }
            Page::Album(id) => tracks = library.album_tracks(id).into_iter().cloned().collect(),
            Page::Genres => self.genres = library.genres(),
            Page::Genre(name) => {
                albums = library.albums.iter().filter(|a| in_genre(&a.genres, name)).cloned().collect();
                albums.sort_by_cached_key(|a| {
                    (ampfin_core::merge::key(a.album_artist.as_deref().unwrap_or("")), a.production_year, a.name.to_lowercase())
                });
                artists = library.artists().iter().filter(|a| in_genre(&a.genres, name)).cloned().collect();
                tracks = library.tracks.iter().filter(|t| in_genre(&t.genres, name)).cloned().collect();
            }
            Page::Tracks => {
                tracks = library.tracks.clone();
                self.track_sort.sort_tracks(&library, &mut tracks);
            }
            Page::Playlist(id) => tracks = self.playlist_tracks.get(id).cloned().unwrap_or_default(),
            Page::Favorites => {
                albums = library.favorite_albums().into_iter().cloned().collect();
                tracks = library.tracks.iter().filter(|t| library.is_favorite_track(&t.id)).cloned().collect();
            }
            Page::Search => {
                let query = self.search.trim().to_lowercase();
                if query.chars().count() >= 2 {
                    artists = library.artists().iter().filter(|a| a.name.to_lowercase().contains(&query)).take(12).cloned().collect();
                    albums = library.albums.iter().filter(|a| a.name.to_lowercase().contains(&query)).take(24).cloned().collect();
                    tracks = library.tracks.iter().filter(|t| t.name.to_lowercase().contains(&query)).take(100).cloned().collect();
                }
            }
            Page::Downloads => {
                let mut dl_tracks: Vec<AudioItem> = self
                    .offline
                    .downloads
                    .files
                    .keys()
                    .filter_map(|id| library.track(id).cloned())
                    .collect();
                dl_tracks.sort_by_cached_key(|t| t.name.to_lowercase());
                tracks = dl_tracks;
            }
            Page::Mixes
            | Page::Playlists
            | Page::NowPlaying
            | Page::Info(_)
            | Page::Dr
            | Page::Equalizer
            | Page::Stats
            | Page::ArtistMerge
            | Page::Cover(_)
            | Page::AddTo(_)
            | Page::Ipod
            | Page::Settings => {}
        }
        self.view_tracks = tracks;
        self.view_albums = albums;
        self.view_artists = artists;
    }

    fn go(&mut self, page: Page) -> Task<Msg> {
        if page == self.page {
            return Task::none();
        }
        // The pages of the side bar start a new trail.
        let root = !matches!(
            page,
            Page::Artist(_)
                | Page::Album(_)
                | Page::Genre(_)
                | Page::Playlist(_)
                | Page::Mix(_)
                | Page::NowPlaying
                | Page::Info(_)
                | Page::ArtistMerge
                | Page::Cover(_)
                | Page::AddTo(_)
        );
        if root {
            self.history.clear();
        } else {
            self.history.push((self.page.clone(), self.scroll_y));
        }
        self.open(page, 0.0)
    }

    fn open(&mut self, page: Page, scroll: f32) -> Task<Msg> {
        self.page = page;
        self.scroll_y = scroll;
        self.rebuild_view();
        let mut tasks = vec![operation::scroll_to(PAGE_SCROLL, scrollable::AbsoluteOffset { x: None, y: Some(scroll) })];
        match self.page.clone() {
            Page::Album(id) => {
                tasks.push(self.request_cover_color(id));
            }
            Page::NowPlaying => {
                self.last_lyric_index = None;
                if let Some(track) = self.current_track().cloned() {
                    let cid = track.album_id.clone().unwrap_or_else(|| track.id.clone());
                    tasks.push(self.request_cover_color(cid));
                    tasks.push(self.fetch_item_info(&InfoTarget::Track(track.id)));
                }
                tasks.push(self.sync_lyrics_scroll());
            }
            Page::Info(target) => {
                tasks.push(self.fetch_item_info(&target));
            }
            Page::Stats => {
                if self.stats.report.is_none() && !self.stats.loading {
                    tasks.push(self.load_stats());
                }
                if self.stats.avatar.is_none() {
                    if let Some(api) = self.api.clone() {
                        tasks.push(Task::perform(async move { api.user_image(160).await.ok() }, Msg::StatsAvatarLoaded));
                    }
                }
            }
            Page::Mixes => {
                if self.mixes.list.is_empty() && !self.library.is_empty() {
                    self.regenerate_mixes();
                }
            }
            Page::Playlist(id) => {
                self.playlist_form.confirm_delete = None;
                if !self.playlist_tracks.contains_key(&id) {
                    tasks.push(self.fetch_playlist(&id));
                }
            }
            Page::Ipod => {
                self.refresh_ipod();
                self.refresh_ipod_stats();
                let missing: Vec<String> = self
                    .ipod
                    .selection
                    .entries
                    .iter()
                    .filter(|e| e.kind == Kind::Playlist && !self.playlist_tracks.contains_key(&e.item_id))
                    .map(|e| e.item_id.clone())
                    .collect();
                tasks.extend(missing.iter().map(|id| self.fetch_playlist(id)));
            }
            Page::Cover(id) => {
                let query = self.library.album(&id).map(covers::search_term).unwrap_or_default();
                self.cover = CoverState { album: id.clone(), query: query.clone(), loading_server: true, searching: true, ..CoverState::default() };
                if let Some(api) = self.api.clone() {
                    let check = api.clone();
                    let for_album = id.clone();
                    tasks.push(Task::perform(
                        async move { check.is_administrator().await.map_err(|e| e.to_string()) },
                        move |result| Msg::CoverCanEdit(for_album.clone(), result),
                    ));
                    let album = id.clone();
                    let for_album = id.clone();
                    tasks.push(Task::perform(
                        async move { api.remote_covers(&album).await.map_err(|e| e.to_string()) },
                        move |result| Msg::CoverServer(for_album.clone(), result),
                    ));
                    tasks.push(Task::perform(async move { covers::search(&query).await }, Msg::CoverSearchDone));
                } else {
                    self.cover.loading_server = false;
                    self.cover.searching = false;
                }
            }
            Page::AddTo(song) => {
                self.playlist_form = PlaylistForm { add_track: Some(song), ..PlaylistForm::default() };
            }
            Page::Playlists => self.playlist_form = PlaylistForm::default(),
            Page::Settings => {
                if let Some(api) = self.api.clone() {
                    tasks.push(Task::perform(async move { api.music_libraries().await.unwrap_or_default() }, Msg::Libraries));
                }
            }
            _ => {}
        }
        Task::batch(tasks)
    }

    // MARK: Playback & Transparent Offline/Cache Resolution

    fn stream_url_and_key(&self, api: &Api, track: &AudioItem) -> (String, String) {
        let url = api.stream_url_for_quality(&track.id, self.config.quality);
        let ext = self.config.quality.ext_hint(track.container_name().as_deref());
        let key = cache::cache_key(&track.id, &url, Some(&ext));
        (url, key)
    }

    /// Resolves the best playback URI for `track`:
    /// 1) manual offline download, 2) smart replay cache, 3) Jellyfin HTTP stream (quality-aware).
    fn resolve_uri(&self, track: &AudioItem) -> Option<(String, Option<String>, bool)> {
        if let Some(local) = self.offline.downloads.local_path(&track.id) {
            return Some((desktop::path_to_file_uri(local), None, true));
        }
        let api = self.api.as_ref()?;
        let (url, key) = self.stream_url_and_key(api, track);
        if let Some(cached) = self.offline.cache.cached_file(&key) {
            return Some((desktop::path_to_file_uri(&cached), Some(key), true));
        }
        Some((url, Some(key), false))
    }

    fn protected_cache_keys(&self) -> HashSet<String> {
        let mut set = HashSet::new();
        let Some(api) = &self.api else { return set };
        if let Some(t) = self.current_track() {
            set.insert(self.stream_url_and_key(api, t).1);
        }
        if let Some(i) = self.next_index() {
            if let Some(t) = self.queue.get(i) {
                set.insert(self.stream_url_and_key(api, t).1);
            }
        }
        set
    }

    fn report(&self, kind: u8, item_id: String, position: f64, paused: bool) -> Task<Msg> {
        let Some(api) = self.api.clone() else { return Task::none() };
        let session = self.session.clone();
        Task::perform(
            async move {
                let _ = match kind {
                    0 => api.report_start(&item_id, &session).await,
                    1 => api.report_progress(&item_id, &session, position, paused).await,
                    _ => api.report_stopped(&item_id, &session, position).await,
                };
            },
            |_| Msg::Noop,
        )
    }

    fn next_index(&self) -> Option<usize> {
        let current = self.current?;
        if current + 1 < self.queue.len() {
            Some(current + 1)
        } else if self.repeat && !self.queue.is_empty() {
            Some(0)
        } else {
            None
        }
    }

    /// Tells the player which song follows, for a change without a gap.
    fn queue_next(&self) {
        let Some(player) = &self.player else { return };
        let next_uri = self.next_index().and_then(|i| self.queue.get(i)).and_then(|t| self.resolve_uri(t)).map(|(u, _, _)| u);
        player.set_next(next_uri);
    }

    /// The words of a song, from the server. Empty lines when the server has none.
    fn fetch_lyrics(&self, track_id: &str) -> Task<Msg> {
        let Some(api) = self.api.clone() else { return Task::none() };
        let id = track_id.to_string();
        Task::perform(async move { (id.clone(), api.lyrics(&id).await.unwrap_or_default()) }, |(id, lines)| Msg::Lyrics(id, lines))
    }

    /// Active synced lyric line index with a +0.2s lead matching Ampfin iOS/Mac (`NowPlayingFullView.swift`).
    pub fn current_lyric_index(&self) -> Option<usize> {
        let track = self.current_track()?;
        let (id, lines) = self.lyrics.as_ref()?;
        if id != &track.id || !lines.iter().any(|l| l.start.is_some()) {
            return None;
        }
        let pos = self.seeking.unwrap_or(self.position) + 0.2;
        lines.iter().rposition(|l| l.start.is_some_and(|start| start <= pos))
    }

    fn sync_lyrics_scroll(&mut self) -> Task<Msg> {
        if self.page != Page::NowPlaying {
            return Task::none();
        }
        let idx = self.current_lyric_index();
        if idx == self.last_lyric_index {
            return Task::none();
        }
        self.last_lyric_index = idx;
        let Some(idx) = idx else { return Task::none() };
        // Each lyric line row in `lyrics_block` is ~36px tall with 110px top padding inside a 320px box.
        let target_y = (idx as f32 * 36.0 - 20.0).max(0.0);
        operation::scroll_to(LYRICS_SCROLL, scrollable::AbsoluteOffset { x: None, y: Some(target_y) })
    }

    fn announce(&mut self) -> Task<Msg> {
        let Some(track) = self.current_track().cloned() else { return Task::none() };
        self.position = 0.0;
        self.last_lyric_index = None;
        self.last_report = Instant::now();
        self.session = format!("{}-{}", track.id, self.ticks);

        let cover_id = track.album_id.clone().unwrap_or_else(|| track.id.clone());
        let cover_file = self.covers.contains(&cover_id).then(|| cover_path(&cover_id));
        let artist = self.artist_of(&track).to_string();
        let album_str = track.album.clone().unwrap_or_default();

        if let Some(mpris) = &self.mpris {
            mpris.send(mpris::Update::Track {
                id: track.id.clone(),
                title: track.name.clone(),
                artist: artist.clone(),
                album: album_str.clone(),
                duration: track.duration(),
                art: cover_file.as_ref().map(|p| format!("file://{}", p.display())),
            });
            mpris.send(mpris::Update::Playing(true));
        }

        if self.config.notifications {
            let sub = if album_str.is_empty() { artist.clone() } else { format!("{artist} — {album_str}") };
            desktop::notify_track(&track.name, &sub, cover_file.as_deref());
        }

        self.queue_next();
        let mut tasks = vec![
            self.report(0, track.id.clone(), 0.0, false),
            self.need_cover(cover_id.clone()),
            self.request_cover_color(cover_id),
            self.fetch_lyrics(&track.id),
            self.fetch_item_info(&InfoTarget::Track(track.id.clone())),
        ];

        // Smart replay cache: record play or cache streamed track asynchronously.
        if let Some((uri, Some(key), is_local)) = self.resolve_uri(&track) {
            if is_local {
                self.offline.cache.record_play(&key);
                let prot = self.protected_cache_keys();
                self.offline.cache.trim(&self.config.song_cache, &prot);
            } else if !self.offline.downloads.is_downloaded(&track.id) && self.offline.caching.insert(key.clone()) {
                if let Some(api) = self.api.clone() {
                    tasks.push(Task::perform(
                        async move {
                            let ok = cache::cache_stream(&api, &uri, &key).await.is_ok();
                            (key, ok)
                        },
                        |(key, ok)| Msg::CacheStored(key, ok),
                    ));
                }
            }
        }

        Task::batch(tasks)
    }

    fn stop_report(&self) -> Task<Msg> {
        match self.current_track() {
            Some(track) => self.report(2, track.id.clone(), self.position, false),
            None => Task::none(),
        }
    }

    fn start(&mut self, index: usize) -> Task<Msg> {
        let stopped = self.stop_report();
        if index >= self.queue.len() {
            return stopped;
        }
        self.current = Some(index);
        self.playing = true;
        let uri = self.resolve_uri(&self.queue[index]).map(|(u, _, _)| u);
        if let (Some(player), Some(uri)) = (&self.player, uri) {
            if let Some(api) = &self.api {
                player.set_auth(&api.auth_header());
            }
            player.play(&uri);
        } else if self.player.is_none() {
            self.error = Some("GStreamer non disponibile: non posso riprodurre.".into());
        }
        Task::batch([stopped, self.announce()])
    }

    fn play_list(&mut self, mut tracks: Vec<AudioItem>, index: usize, shuffle: bool) -> Task<Msg> {
        if tracks.is_empty() {
            return Task::none();
        }
        let mut index = index.min(tracks.len() - 1);
        if shuffle {
            shuffle_from(&mut tracks, 0, self.ticks);
            index = 0;
        }
        self.queue = tracks;
        self.start(index)
    }

    fn toggle_play(&mut self) -> Task<Msg> {
        let Some(index) = self.current else { return Task::none() };
        let Some(track) = self.queue.get(index).cloned() else { return Task::none() };
        if !self.playing && self.player.as_ref().is_some_and(|p| p.is_stopped()) {
            return self.start(index);
        }
        self.playing = !self.playing;
        if let Some(player) = &self.player {
            if self.playing {
                player.resume();
            } else {
                player.pause();
            }
        }
        if let Some(mpris) = &self.mpris {
            mpris.send(mpris::Update::Playing(self.playing));
        }
        self.report(1, track.id, self.position, !self.playing)
    }

    fn next(&mut self) -> Task<Msg> {
        match self.next_index() {
            Some(index) => self.start(index),
            None => self.finish(),
        }
    }

    fn previous(&mut self) -> Task<Msg> {
        let Some(current) = self.current else { return Task::none() };
        if self.position > 4.0 || current == 0 {
            return self.seek(0.0);
        }
        self.start(current - 1)
    }

    fn seek(&mut self, seconds: f64) -> Task<Msg> {
        let Some(track) = self.current_track().cloned() else { return Task::none() };
        let seconds = seconds.clamp(0.0, (track.duration() - 1.0).max(0.0));
        if let Some(player) = &self.player {
            player.seek(seconds);
        }
        self.position = seconds;
        self.last_lyric_index = None;
        if let Some(mpris) = &self.mpris {
            mpris.send(mpris::Update::Seeked(seconds));
        }
        let scroll = self.sync_lyrics_scroll();
        Task::batch([self.report(1, track.id, seconds, !self.playing), scroll])
    }

    /// The queue ran out.
    fn finish(&mut self) -> Task<Msg> {
        let stopped = self.stop_report();
        if let Some(player) = &self.player {
            player.stop();
        }
        self.playing = false;
        self.position = 0.0;
        if let Some(mpris) = &self.mpris {
            mpris.send(mpris::Update::Stopped);
        }
        stopped
    }

    fn tick(&mut self) -> Task<Msg> {
        self.ticks += 1;
        let mut tasks: Vec<Task<Msg>> = Vec::new();
        let events = self.player.as_ref().map(|p| p.poll()).unwrap_or_default();
        for event in events {
            match event {
                player::Event::Advanced => {
                    if let Some(track) = self.current_track() {
                        tasks.push(self.report(2, track.id.clone(), track.duration(), false));
                    }
                    if let Some(index) = self.next_index() {
                        self.current = Some(index);
                        tasks.push(self.announce());
                    }
                }
                player::Event::Ended => tasks.push(self.next()),
                player::Event::Error(e) => {
                    self.error = Some(format!("Riproduzione: {e}"));
                    tasks.push(self.finish());
                }
            }
        }
        if self.playing && self.seeking.is_none() {
            if let Some(position) = self.player.as_ref().and_then(|p| p.position()) {
                self.position = position;
                if let Some(mpris) = &self.mpris {
                    mpris.send(mpris::Update::Position(position));
                }
                tasks.push(self.sync_lyrics_scroll());
            }
            if self.last_report.elapsed() > Duration::from_secs(10) {
                self.last_report = Instant::now();
                if let Some(track) = self.current_track() {
                    tasks.push(self.report(1, track.id.clone(), self.position, false));
                }
            }
        }
        // Slow chores (~every 2s): the iPod being plugged in or out, a theme change.
        if self.last_slow_tick.elapsed() >= Duration::from_secs(2) {
            self.last_slow_tick = Instant::now();
            if !self.ipod.running {
                self.refresh_ipod();
            }
            let stamp = style::stamp();
            if stamp != self.theme_stamp {
                self.theme_stamp = stamp;
                style::reload();
            }
        }
        Task::batch(tasks)
    }

    fn need_cover(&mut self, id: String) -> Task<Msg> {
        if self.covers.contains(&id) || self.cover_missing.contains(&id) || !self.cover_requested.insert(id.clone()) {
            return Task::none();
        }
        let Some(api) = self.api.clone() else { return Task::none() };
        Task::perform(
            async move {
                let ok = match api.image(&id, 400).await {
                    Ok(data) if !data.is_empty() => {
                        let path = cover_path(&id);
                        let _ = tokio::fs::create_dir_all(path.parent().unwrap()).await;
                        tokio::fs::write(&path, data).await.is_ok()
                    }
                    _ => false,
                };
                (id, ok)
            },
            |(id, ok)| Msg::CoverDone(id, ok),
        )
    }

    // MARK: DR Meter & Sync

    fn sync_dr(&mut self, force_upload: bool) -> Task<Msg> {
        let Some(api) = self.api.clone() else { return Task::none() };
        if self.dr.syncing {
            return Task::none();
        }
        self.dr.syncing = true;
        let mut store = self.dr.store.clone();
        Task::perform(
            async move {
                let summary = dr::sync_with_server(&api, &mut store, force_upload)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok((store, summary))
            },
            Msg::DrSynced,
        )
    }

    fn start_dr_measure(&mut self, tracks: Vec<AudioItem>) -> Task<Msg> {
        let Some(api) = self.api.clone() else { return Task::none() };
        if self.dr.running || tracks.is_empty() {
            return Task::none();
        }
        self.dr.running = true;
        self.dr.done = 0;
        self.dr.total = tracks.len();
        self.dr.current = None;
        self.dr.message = None;
        self.dr.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.dr.cancel.clone();
        let downloads = self.offline.downloads.clone();

        let stream = iced::stream::channel(64, async move |mut out: futures::channel::mpsc::Sender<DrEvent>| {
            use futures::SinkExt;
            let temp_dir = config::cache_dir().join("dr-tmp");
            let _ = tokio::fs::create_dir_all(&temp_dir).await;
            let total = tracks.len();
            let mut measured = 0usize;
            let mut failed = 0usize;
            for (idx, track) in tracks.into_iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    let _ = out.send(DrEvent::Done { measured, failed, cancelled: true }).await;
                    let _ = tokio::fs::remove_dir_all(&temp_dir).await;
                    return;
                }
                let _ = out
                    .send(DrEvent::Progress { done: idx, total, title: track.name.clone() })
                    .await;
                let (path, cleanup) = if let Some(local) = downloads.local_path(&track.id) {
                    (local.to_path_buf(), false)
                } else {
                    let ext = track.container_name().unwrap_or_else(|| "audio".into());
                    let tmp = temp_dir.join(format!("{}.{ext}", track.id));
                    match api.download_original(&track.id, &tmp).await {
                        Ok(_) => (tmp, true),
                        Err(e) => {
                            failed += 1;
                            let _ = out.send(DrEvent::Error(format!("{}: {e}", track.name))).await;
                            continue;
                        }
                    }
                };
                match dr::measure_file(&path).await {
                    Ok(value) => {
                        measured += 1;
                        let _ = out.send(DrEvent::Measured { id: track.id, value }).await;
                    }
                    Err(e) => {
                        failed += 1;
                        let _ = out.send(DrEvent::Error(format!("{}: {e}", track.name))).await;
                    }
                }
                if cleanup {
                    let _ = tokio::fs::remove_file(&path).await;
                }
            }
            let _ = tokio::fs::remove_dir_all(&temp_dir).await;
            let _ = out.send(DrEvent::Done { measured, failed, cancelled: false }).await;
        });
        Task::run(stream, Msg::DrEvent)
    }

    // MARK: Stats

    fn load_stats(&mut self) -> Task<Msg> {
        let Some(api) = self.api.clone() else { return Task::none() };
        self.stats.loading = true;
        let library = self.library.clone();
        Task::perform(async move { stats::fetch_report(&api, &library).await }, Msg::StatsLoaded)
    }

    // MARK: Downloads

    fn start_download_tracks(&mut self, tracks: Vec<AudioItem>) -> Task<Msg> {
        let Some(api) = self.api.clone() else { return Task::none() };
        let mut tasks = Vec::new();
        for track in tracks {
            if self.offline.downloads.is_downloaded(&track.id) || !self.offline.downloading.insert(track.id.clone()) {
                continue;
            }
            let api = api.clone();
            let id = track.id.clone();
            tasks.push(Task::perform(
                async move {
                    let res = cache::download_track(&api, &track).await.map_err(|e| e.to_string());
                    (id, res)
                },
                |(id, res)| Msg::DownloadDone(id, res),
            ));
        }
        Task::batch(tasks)
    }

    // MARK: Covers

    fn cover_thumb(&mut self, url: String) -> Task<Msg> {
        if self.cover.thumbs.contains(&url) || self.cover.thumb_failed.contains(&url) || !self.cover.thumb_requested.insert(url.clone()) {
            return Task::none();
        }
        let path = candidate_path(&url);
        if path.exists() {
            self.cover.thumbs.insert(url);
            return Task::none();
        }
        Task::perform(
            async move {
                let ok = match covers::fetch_image(&url).await {
                    Ok(data) => match tokio::task::spawn_blocking(move || covers::to_jpeg(&data, 500)).await {
                        Ok(Ok(jpeg)) => {
                            if let Some(dir) = path.parent() {
                                let _ = tokio::fs::create_dir_all(dir).await;
                            }
                            tokio::fs::write(&path, jpeg).await.is_ok()
                        }
                        _ => false,
                    },
                    Err(_) => false,
                };
                (url, ok)
            },
            |(url, ok)| Msg::CoverThumbDone(url, ok),
        )
    }

    fn apply_cover(&mut self, source: CoverSource) -> Task<Msg> {
        let Some(api) = self.api.clone() else { return Task::none() };
        if self.cover.busy {
            return Task::none();
        }
        let album = self.cover.album.clone();
        self.cover.busy = true;
        self.cover.error = None;
        self.cover.message = None;
        Task::perform(
            async move {
                let data = match source {
                    CoverSource::Url(url) => covers::fetch_image(&url).await?,
                    CoverSource::File(path) => {
                        tokio::fs::read(&path).await.map_err(|e| format!("non riesco a leggere {}: {e}", path.display()))?
                    }
                };
                let jpeg = tokio::task::spawn_blocking(move || covers::to_jpeg(&data, 1500))
                    .await
                    .map_err(|e| e.to_string())??;
                api.set_cover(&album, &jpeg).await.map_err(|e| e.to_string())?;
                Ok(album)
            },
            Msg::CoverApplied,
        )
    }

    // MARK: Playlists

    fn create_playlist(&mut self) -> Task<Msg> {
        let Some(api) = self.api.clone() else { return Task::none() };
        let name = self.playlist_form.name.trim().to_string();
        if name.is_empty() || self.playlist_form.busy {
            return Task::none();
        }
        let ids: Vec<String> = self.playlist_form.add_track.iter().cloned().collect();
        self.playlist_form.busy = true;
        self.playlist_form.message = None;
        Task::perform(async move { api.create_playlist(&name, &ids).await.map_err(|e| e.to_string()) }, Msg::PlaylistCreated)
    }

    // MARK: iPod

    fn refresh_ipod(&mut self) {
        let volume = ipod::find_volume();
        let changed = volume.as_ref().map(|v| &v.root) != self.ipod.volume.as_ref().map(|v| &v.root);
        if changed {
            self.ipod.plan = None;
            self.ipod.report = None;
            self.ipod.on_device = volume
                .as_ref()
                .and_then(|v| Manifest::read(&v.root).ok().flatten())
                .map(|m| (m.items.len(), m.total_bytes()));
        }
        self.ipod.volume = volume;
    }

    fn reread_manifest(&mut self) {
        self.ipod.on_device = self
            .ipod
            .volume
            .as_ref()
            .and_then(|v| Manifest::read(&v.root).ok().flatten())
            .map(|m| (m.items.len(), m.total_bytes()));
    }

    fn refresh_ipod_stats(&mut self) {
        let (stats, total) = sync::stats(&self.library, &self.ipod.selection, &self.playlist_tracks, &self.recent_played);
        self.ipod.stats = stats;
        self.ipod.total = total;
        self.ipod.plan = None;
    }

    fn start_ipod_sync(&mut self, heal_duplicates: bool) -> Task<Msg> {
        let (Some(accounts), Some(volume)) = (self.accounts.clone(), self.ipod.volume.clone()) else { return Task::none() };
        let Some(api) = accounts.main().cloned() else { return Task::none() };
        if self.ipod.running {
            return Task::none();
        }
        self.ipod.running = true;
        self.ipod.summary = None;
        self.ipod.message = None;
        self.ipod.progress = Some(sync::Progress::default());
        self.ipod.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.ipod.cancel.clone();
        let selection = self.ipod.selection.clone();
        let disabled = self.config.disabled_libraries.clone();
        let skip_duplicates = self.config.ipod_skip_duplicates;
        let user_matches = self.ipod.report.as_ref().map(|r| r.user_matches.clone()).unwrap_or_default();

        let stream = iced::stream::channel(64, async move |mut out: futures::channel::mpsc::Sender<SyncEvent>| {
            use futures::SinkExt;
            let stop = |reason: String| SyncEvent::Done(sync::Summary { stop_reason: Some(reason), ..Default::default() });
            let library = match Library::fetch(&accounts, &disabled).await {
                Ok(library) => Arc::new(library),
                Err(e) => {
                    let _ = out.send(stop(format!("Non riesco a leggere la libreria: {e}. Non tocco l'iPod."))).await;
                    return;
                }
            };
            let _ = out.send(SyncEvent::Library(library.clone())).await;
            let job = match sync::resolve(&accounts, &library, &selection, &disabled).await {
                Ok(job) => job,
                Err(failed) => {
                    let _ = out.send(stop(format!("Non riesco a leggere dal server: {}. Non tocco l'iPod.", failed.join(", ")))).await;
                    return;
                }
            };
            let sender = std::sync::Mutex::new(out.clone());
            let progress = move |p: sync::Progress| {
                let _ = sender.lock().unwrap().try_send(SyncEvent::Progress(p));
            };
            let summary = sync::run_with_matches(
                &volume.root,
                &api,
                &job,
                selection.format,
                selection.remove_unselected,
                &user_matches,
                skip_duplicates,
                heal_duplicates,
                cancel,
                &progress,
            )
            .await;
            let _ = out.send(SyncEvent::Done(summary)).await;
        });
        Task::run(stream, |event| Msg::Ipod(IpodMsg::Event(event)))
    }

    fn ipod(&mut self, msg: IpodMsg) -> Task<Msg> {
        match msg {
            IpodMsg::Format(format) => {
                self.ipod.selection.format = format;
                self.ipod.selection.save();
                self.refresh_ipod_stats();
            }
            IpodMsg::RemoveUnselected(on) => {
                self.ipod.selection.remove_unselected = on;
                self.ipod.selection.save();
                self.ipod.plan = None;
            }
            IpodMsg::SkipDuplicates(on) => {
                self.config.ipod_skip_duplicates = on;
                let _ = self.config.save();
                self.ipod.plan = None;
            }
            IpodMsg::SourceOn(source, on) => {
                self.ipod.selection.set_on(source, on);
                self.refresh_ipod_stats();
            }
            IpodMsg::SourceCount(source, count) => {
                self.ipod.selection.set_count(source, count);
                self.refresh_ipod_stats();
            }
            IpodMsg::Toggle(kind, id, name, owner) => {
                self.ipod.selection.toggle(kind, &id, &name, owner.as_deref());
                self.refresh_ipod_stats();
            }
            IpodMsg::RemoveEntry(index) => {
                if index < self.ipod.selection.entries.len() {
                    self.ipod.selection.entries.remove(index);
                    self.ipod.selection.save();
                    self.refresh_ipod_stats();
                }
            }
            IpodMsg::Import => {
                let manifest = self.ipod.volume.as_ref().and_then(|v| Manifest::read(&v.root).ok().flatten());
                match manifest {
                    Some(manifest) => {
                        let (entries, unknown) = sync::selection_from_manifest(&self.library, &manifest);
                        let mut added = 0;
                        for entry in entries {
                            if !self.ipod.selection.contains(entry.kind, &entry.item_id) {
                                self.ipod.selection.entries.push(entry);
                                added += 1;
                            }
                        }
                        self.ipod.selection.save();
                        self.refresh_ipod_stats();
                        self.ipod.message = Some(if unknown > 0 {
                            format!("{added} album aggiunti alla selezione. {unknown} brani dell'iPod non sono più in libreria.")
                        } else {
                            format!("{added} album aggiunti alla selezione.")
                        });
                    }
                    None => self.ipod.message = Some("Sull'iPod non c'è niente messo da Ampfin.".into()),
                }
            }
            IpodMsg::CheckLibrary => {
                let Some(volume) = self.ipod.volume.clone() else { return Task::none() };
                if self.ipod.checking {
                    return Task::none();
                }
                self.ipod.checking = true;
                self.ipod.message = None;
                let library = self.library.clone();
                let selection = self.ipod.selection.clone();
                let skip = self.config.ipod_skip_duplicates;
                return Task::perform(
                    async move { ipod_check::check_ipod_library(&volume, &library, &selection, skip).await },
                    |res| Msg::Ipod(IpodMsg::Checked(res)),
                );
            }
            IpodMsg::Checked(result) => {
                self.ipod.checking = false;
                match result {
                    Ok(report) => self.ipod.report = Some(report),
                    Err(e) => self.ipod.message = Some(format!("Verifica libreria fallita: {e}")),
                }
            }
            IpodMsg::HealDuplicates => return self.start_ipod_sync(true),
            IpodMsg::SnoozeSuggestion(album_id) => {
                self.ipod.snooze.snooze(&album_id);
                if let Some(report) = &mut self.ipod.report {
                    report.same_artist.retain(|s| s.album_id != album_id);
                    report.favorites.retain(|s| s.album_id != album_id);
                    report.most_played.retain(|s| s.album_id != album_id);
                }
            }
            IpodMsg::AddSuggestion(album_id, name) => {
                if !self.ipod.selection.contains(Kind::Album, &album_id) {
                    self.ipod.selection.toggle(Kind::Album, &album_id, &name, None);
                    self.refresh_ipod_stats();
                }
                if let Some(report) = &mut self.ipod.report {
                    report.same_artist.retain(|s| s.album_id != album_id);
                    report.favorites.retain(|s| s.album_id != album_id);
                    report.most_played.retain(|s| s.album_id != album_id);
                }
            }
            IpodMsg::Preview => {
                let (Some(accounts), Some(volume)) = (self.accounts.clone(), self.ipod.volume.clone()) else { return Task::none() };
                self.ipod.busy = true;
                self.ipod.message = None;
                let selection = self.ipod.selection.clone();
                let disabled = self.config.disabled_libraries.clone();
                let skip = self.config.ipod_skip_duplicates;
                let matches = self.ipod.report.as_ref().map(|r| r.user_matches.clone()).unwrap_or_default();
                return Task::perform(
                    async move {
                        let library = Library::fetch(&accounts, &disabled).await.map_err(|e| e.to_string())?;
                        let job = sync::resolve(&accounts, &library, &selection, &disabled)
                            .await
                            .map_err(|failed| format!("Non riesco a leggere dal server: {}.", failed.join(", ")))?;
                        let manifest = Manifest::read(&volume.root)
                            .map_err(|_| "Non riesco a leggere il manifest sull'iPod.".to_string())?
                            .unwrap_or_default();
                        let plan = sync::make_plan_with_matches(
                            &volume.root,
                            &manifest,
                            &job.tracks,
                            selection.format,
                            selection.remove_unselected,
                            &matches,
                            skip,
                            false,
                        );
                        let info = PlanInfo {
                            selected: job.tracks.len(),
                            add: plan.additions.len(),
                            add_bytes: plan.needed,
                            rename: plan.moves.len(),
                            remove: plan.removals.len(),
                            unchanged: plan.unchanged,
                            kept: plan.kept,
                            extra_bytes: plan.extra_bytes(),
                        };
                        Ok((info, Arc::new(library)))
                    },
                    |result| Msg::Ipod(IpodMsg::Planned(result)),
                );
            }
            IpodMsg::Planned(result) => {
                self.ipod.busy = false;
                match result {
                    Ok((info, library)) => {
                        self.library = library;
                        self.refresh_ipod_stats();
                        self.ipod.plan = Some(info);
                    }
                    Err(e) => self.ipod.message = Some(e),
                }
            }
            IpodMsg::Sync => return self.start_ipod_sync(false),
            IpodMsg::Event(SyncEvent::Library(library)) => self.library = library,
            IpodMsg::Event(SyncEvent::Progress(progress)) => self.ipod.progress = Some(progress),
            IpodMsg::Event(SyncEvent::Done(summary)) => {
                self.ipod.running = false;
                self.ipod.progress = None;
                self.ipod.summary = Some(summary);
                self.ipod.plan = None;
                self.ipod.report = None;
                self.refresh_ipod();
                self.reread_manifest();
            }
            IpodMsg::Cancel => self.ipod.cancel.store(true, Ordering::Relaxed),
            IpodMsg::Eject => {
                let Some(volume) = self.ipod.volume.clone() else { return Task::none() };
                self.ipod.busy = true;
                return Task::perform(
                    async move { tokio::task::spawn_blocking(move || ipod::eject(&volume)).await.unwrap_or_else(|e| Err(e.to_string())) },
                    |result| Msg::Ipod(IpodMsg::Ejected(result)),
                );
            }
            IpodMsg::Ejected(result) => {
                self.ipod.busy = false;
                self.ipod.message = Some(match result {
                    Ok(()) => "iPod espulso: puoi staccare il cavo.".into(),
                    Err(e) => format!("Non riesco a espellere l'iPod: {e}"),
                });
                self.refresh_ipod();
            }
        }
        Task::none()
    }

    // MARK: Update

    fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::LoginServer(v) => self.login.server = v,
            Msg::LoginUser(v) => self.login.user = v,
            Msg::LoginPassword(v) => self.login.password = v,
            Msg::LoginSubmit => {
                if self.login.busy || self.login.server.trim().is_empty() || self.login.user.trim().is_empty() {
                    return Task::none();
                }
                self.login.busy = true;
                self.login.error = None;
                let (server, user, password) = (self.login.server.clone(), self.login.user.clone(), self.login.password.clone());
                let device = self.config.device_id.clone();
                return Task::perform(
                    async move {
                        let login = api::login(&server, &device, user.trim(), &password).await.map_err(|e| e.to_string())?;
                        Ok((api::normalize_server(&server), login.user_name, login.user_id, login.token))
                    },
                    Msg::LoggedIn,
                );
            }
            Msg::LoggedIn(result) => {
                self.login.busy = false;
                self.login.password.clear();
                match result {
                    Ok((server, user, user_id, token)) => {
                        self.config.server_url = server;
                        self.config.username = user;
                        self.config.user_id = user_id;
                        let _ = self.config.save();
                        self.config.store_token(&token);
                        self.accounts = Some(self.config.clients()).filter(|a| !a.is_empty());
                        self.api = self.accounts.as_ref().and_then(|a| a.main().cloned());
                        return Task::batch([self.fetch_everything(), self.sync_dr(false)]);
                    }
                    Err(e) => self.login.error = Some(e),
                }
            }
            Msg::Logout => {
                let stopped = self.finish();
                self.config.forget_token();
                self.config.user_id.clear();
                let _ = self.config.save();
                Library::forget_cache();
                self.api = None;
                self.accounts = None;
                self.library = Arc::new(Library::empty());
                self.mixes.list.clear();
                self.stats.report = None;
                self.queue.clear();
                self.current = None;
                self.page = Page::Home;
                self.history.clear();
                self.rebuild_view();
                return stopped;
            }
            Msg::Refresh => return self.fetch_everything(),
            Msg::LibraryLoaded(result) => {
                self.loading = false;
                match result {
                    Ok(library) => {
                        self.library = library;
                        // Fix from HANDOFF.md: if an open Artist(id) disappeared due to merge changes, re-resolve by name.
                        if let Page::Artist(ref id) = self.page {
                            if !self.library.artists().iter().any(|a| &a.id == id) {
                                if let Some(name) = self.last_artist_name.as_deref() {
                                    if let Some(found) = self.library.artist_named(name) {
                                        self.page = Page::Artist(found.id.clone());
                                    }
                                }
                            }
                        }
                        self.regenerate_mixes();
                        self.rebuild_view();
                        if self.page == Page::Ipod {
                            self.refresh_ipod_stats();
                        }
                    }
                    Err(e) => self.error = Some(format!("Libreria: {e}")),
                }
            }
            Msg::RecentPlayed(tracks) => {
                self.recent_played = tracks;
                if matches!(self.page, Page::Home) {
                    self.rebuild_view();
                }
            }
            Msg::AccountUser(v) => self.account_user = v,
            Msg::AccountPassword(v) => self.account_password = v,
            Msg::AccountSubmit => {
                if self.account_busy || self.account_user.trim().is_empty() || !self.config.is_logged_in() {
                    return Task::none();
                }
                self.account_busy = true;
                self.account_error = None;
                self.account_message = None;
                let (server, device) = (self.config.server_url.clone(), self.config.device_id.clone());
                let user = self.account_user.trim().to_string();
                let password = self.account_password.clone();
                return Task::perform(
                    async move {
                        let login = api::login(&server, &device, &user, &password).await.map_err(|e| e.to_string())?;
                        Ok((login.user_name, login.user_id, login.token))
                    },
                    Msg::AccountDone,
                );
            }
            Msg::AccountDone(result) => {
                self.account_busy = false;
                self.account_password.clear();
                match result {
                    Ok((username, user_id, token)) => {
                        self.config.add_account(&username, &user_id);
                        self.config.store_token_for(&username, &token);
                        if let Err(e) = self.config.save() {
                            self.account_error = Some(format!("Non riesco a salvare la configurazione: {e}"));
                        }
                        self.accounts = Some(self.config.clients()).filter(|a| !a.is_empty());
                        self.account_user.clear();
                        self.account_message = Some(format!("Aggiunto {username}. Preferiti e playlist sono nella libreria."));
                        return self.fetch_everything();
                    }
                    Err(e) => self.account_error = Some(e),
                }
            }
            Msg::AccountRemove(username) => {
                self.config.remove_account(&username);
                let _ = self.config.save();
                self.accounts = Some(self.config.clients()).filter(|a| !a.is_empty());
                self.playlist_tracks.clear();
                self.account_message = Some(format!("Tolto {username}."));
                return self.fetch_everything();
            }
            Msg::PlaylistTracks(id, tracks) => {
                self.playlist_tracks.insert(id, tracks);
                self.rebuild_view();
                if self.page == Page::Ipod {
                    self.refresh_ipod_stats();
                }
            }
            Msg::Libraries(libraries) => self.libraries = libraries,
            Msg::LibraryOn(id, on) => {
                self.config.disabled_libraries.retain(|l| l != &id);
                if !on {
                    self.config.disabled_libraries.push(id);
                }
                let _ = self.config.save();
                return self.fetch_everything();
            }
            Msg::Go(page) => return self.go(page),
            Msg::Back => {
                if let Some((page, scroll)) = self.history.pop() {
                    return self.open(page, scroll);
                }
            }
            Msg::Search(query) => {
                self.search = query;
                if self.page != Page::Search {
                    self.history.clear();
                    self.page = Page::Search;
                }
                self.scroll_y = 0.0;
                self.rebuild_view();
            }
            Msg::AlbumSort(sort) => {
                self.album_sort = sort;
                self.rebuild_view();
            }
            Msg::TrackSort(sort) => {
                self.track_sort = sort;
                self.rebuild_view();
            }
            Msg::Scrolled(viewport) => self.scroll_y = viewport.absolute_offset().y,
            Msg::Resized(size) => self.window = size,
            Msg::NeedCover(id) => return self.need_cover(id),
            Msg::CoverDone(id, ok) => {
                if ok {
                    if self.cover_changed.remove(&id) {
                        if let Ok(bytes) = std::fs::read(cover_path(&id)) {
                            self.cover_fresh.insert(id.clone(), image::Handle::from_bytes(bytes));
                        }
                        self.cover_colors.remove(&id);
                        self.cover_color_requested.remove(&id);
                    }
                    self.covers.insert(id.clone());
                    return self.request_cover_color(id);
                } else {
                    self.cover_missing.insert(id);
                }
            }
            Msg::CoverColor(id, rgb) => {
                if let Some(rgb) = rgb {
                    self.cover_colors.insert(id, rgb);
                }
            }
            Msg::PlayAt(index) => return self.play_list(self.view_tracks.clone(), index, false),
            Msg::PlayAll { shuffle } => {
                self.shuffle = shuffle;
                if let Some(mpris) = &self.mpris {
                    mpris.send(mpris::Update::Shuffle(shuffle));
                }
                return self.play_list(self.view_tracks.clone(), 0, shuffle);
            }
            Msg::PlayAlbum(id) => {
                let tracks = self.library.album_tracks(&id).into_iter().cloned().collect();
                return self.play_list(tracks, 0, false);
            }
            Msg::PlayTrackList(tracks, index, shuffle) => {
                return self.play_list(tracks, index, shuffle);
            }
            Msg::InstantMix(item_id) => {
                let Some(api) = self.api.clone() else { return Task::none() };
                return Task::perform(
                    async move { api.fetch_instant_mix(&item_id, 50).await.map_err(|e| e.to_string()) },
                    Msg::InstantMixLoaded,
                );
            }
            Msg::InstantMixLoaded(result) => match result {
                Ok(tracks) if !tracks.is_empty() => return self.play_list(tracks, 0, false),
                Ok(_) => self.error = Some("Instant Mix: nessun brano trovato.".into()),
                Err(e) => self.error = Some(format!("Instant Mix: {e}")),
            },
            Msg::QueueJump(index) => return self.start(index),
            Msg::QueueAppend(id) => {
                if let Some(track) = self.library.track(&id).cloned() {
                    self.queue.push(track);
                    self.queue_next();
                    self.rebuild_view();
                }
            }
            Msg::QueueRemove(index) => {
                if index < self.queue.len() && self.current != Some(index) {
                    self.queue.remove(index);
                    if self.current.is_some_and(|current| index < current) {
                        self.current = self.current.map(|current| current - 1);
                    }
                    self.queue_next();
                    self.rebuild_view();
                }
            }
            Msg::QueueMove(index, delta) => {
                let target = index as i64 + delta as i64;
                if index < self.queue.len() && target >= 0 && (target as usize) < self.queue.len() {
                    let target = target as usize;
                    self.queue.swap(index, target);
                    self.current = match self.current {
                        Some(current) if current == index => Some(target),
                        Some(current) if current == target => Some(index),
                        other => other,
                    };
                    self.queue_next();
                    self.rebuild_view();
                }
            }
            Msg::QueueClear => {
                let stopped = self.finish();
                self.queue.clear();
                self.current = None;
                self.lyrics = None;
                self.rebuild_view();
                return stopped;
            }
            Msg::ToggleFavorite(id) => {
                let on = !self.library.is_native_favorite(&id);
                self.library.set_native_favorite(&id, on);
                self.rebuild_view();
                if self.page == Page::Ipod {
                    self.refresh_ipod_stats();
                }
                if let Some(api) = self.api.clone() {
                    let item = id.clone();
                    return Task::perform(
                        async move { api.set_favorite(&item, on).await.map_err(|e| e.to_string()) },
                        move |result| Msg::FavoriteDone(id.clone(), on, result),
                    );
                }
            }
            Msg::FavoriteDone(id, on, result) => {
                if let Err(e) = result {
                    self.library.set_native_favorite(&id, !on);
                    self.rebuild_view();
                    self.error = Some(format!("Cuore: {e}"));
                }
            }
            Msg::Lyrics(id, lines) => {
                if self.current_track().is_some_and(|t| t.id == id) {
                    self.lyrics = Some((id, lines));
                    self.last_lyric_index = None;
                    return self.sync_lyrics_scroll();
                }
            }
            Msg::ItemDetailsLoaded(id, result) => {
                self.info_loading = false;
                if let Ok(info) = result {
                    self.item_details.insert(id, info);
                }
            }
            // Covers
            Msg::CoverCanEdit(album, result) if album == self.cover.album => match result {
                Ok(can) => self.cover.can_edit = Some(can),
                Err(e) => {
                    self.cover.can_edit = Some(false);
                    self.cover.error = Some(format!("Permessi: {e}"));
                }
            },
            Msg::CoverCanEdit(..) => {}
            Msg::CoverServer(album, result) if album == self.cover.album => {
                self.cover.loading_server = false;
                match result {
                    Ok(mut covers) => {
                        covers.sort_by_key(|c| std::cmp::Reverse(c.width.unwrap_or(0)));
                        self.cover.server = covers;
                    }
                    Err(e) => self.cover.error = Some(format!("Copertine dal server: {e}")),
                }
            }
            Msg::CoverServer(..) => {}
            Msg::CoverQuery(query) => self.cover.query = query,
            Msg::CoverSearch => {
                let query = self.cover.query.clone();
                if !query.trim().is_empty() && !self.cover.searching {
                    self.cover.searching = true;
                    return Task::perform(async move { covers::search(&query).await }, Msg::CoverSearchDone);
                }
            }
            Msg::CoverSearchDone(found) => {
                self.cover.searching = false;
                self.cover.store = found;
            }
            Msg::CoverThumb(url) => return self.cover_thumb(url),
            Msg::CoverThumbDone(url, ok) => {
                if ok {
                    self.cover.thumbs.insert(url);
                } else {
                    self.cover.thumb_failed.insert(url);
                }
            }
            Msg::CoverPick(candidate) => self.cover.pending = Some(candidate),
            Msg::CoverUnpick => self.cover.pending = None,
            Msg::CoverApply => {
                if let Some(candidate) = self.cover.pending.clone() {
                    return self.apply_cover(CoverSource::Url(candidate.url));
                }
            }
            Msg::CoverFile(path) => self.cover.file = path,
            Msg::CoverBrowse => {
                return Task::perform(
                    desktop::pick_open_file("Scegli copertina", "Immagini", &["*.jpg", "*.jpeg", "*.png", "*.webp"]),
                    Msg::CoverBrowsed,
                );
            }
            Msg::CoverBrowsed(Some(path)) => {
                self.cover.file = path.to_string_lossy().into_owned();
            }
            Msg::CoverBrowsed(None) => {}
            Msg::CoverUpload => {
                let source = self.cover.file.trim().to_string();
                if source.starts_with("http://") || source.starts_with("https://") {
                    return self.apply_cover(CoverSource::Url(source));
                }
                if !source.is_empty() {
                    return self.apply_cover(CoverSource::File(PathBuf::from(source)));
                }
            }
            Msg::CoverApplied(result) => {
                self.cover.busy = false;
                match result {
                    Ok(album) => {
                        self.cover.pending = None;
                        self.cover.message = Some("Copertina cambiata sul server.".into());
                        let _ = std::fs::remove_file(cover_path(&album));
                        self.covers.remove(&album);
                        self.cover_missing.remove(&album);
                        self.cover_requested.remove(&album);
                        self.cover_fresh.remove(&album);
                        self.cover_changed.insert(album.clone());
                        return self.need_cover(album);
                    }
                    Err(e) => self.cover.error = Some(format!("Copertina non cambiata: {e}")),
                }
            }
            // Playlists
            Msg::PlaylistName(name) => self.playlist_form.name = name,
            Msg::PlaylistCreate => return self.create_playlist(),
            Msg::PlaylistCreated(result) => {
                self.playlist_form.busy = false;
                match result {
                    Ok(_) => {
                        let from_song = self.playlist_form.add_track.take().is_some();
                        self.playlist_form.name.clear();
                        let refresh = self.fetch_everything();
                        if from_song {
                            let leave = self.go(Page::Playlists);
                            self.playlist_form.message = Some("Playlist creata.".into());
                            return Task::batch([refresh, leave]);
                        }
                        self.playlist_form.message = Some("Playlist creata.".into());
                        return refresh;
                    }
                    Err(e) => self.playlist_form.message = Some(format!("Playlist non creata: {e}")),
                }
            }
            Msg::PlaylistAdd(song, playlist) => {
                let Some(api) = self.api.clone() else { return Task::none() };
                if self.playlist_form.busy {
                    return Task::none();
                }
                self.playlist_form.busy = true;
                self.playlist_form.message = None;
                let ids = vec![song];
                let added_to = playlist.clone();
                return Task::perform(
                    async move { api.add_to_playlist(&playlist, &ids).await.map_err(|e| e.to_string()) },
                    move |result| Msg::PlaylistDone(Some(added_to.clone()), result),
                );
            }
            Msg::PlaylistRemoveEntry(playlist, entry) => {
                let Some(api) = self.api.clone() else { return Task::none() };
                if self.playlist_form.busy {
                    return Task::none();
                }
                self.playlist_form.busy = true;
                let refresh = playlist.clone();
                return Task::perform(
                    async move { api.remove_from_playlist(&playlist, &[entry]).await.map_err(|e| e.to_string()) },
                    move |result| Msg::PlaylistDone(Some(refresh.clone()), result),
                );
            }
            Msg::PlaylistDeleteAsk(id) => self.playlist_form.confirm_delete = Some(id),
            Msg::PlaylistDelete(id) => {
                let Some(api) = self.api.clone() else { return Task::none() };
                self.playlist_form.confirm_delete = None;
                self.playlist_form.busy = true;
                let gone = id.clone();
                return Task::perform(
                    async move { api.delete_playlist(&id).await.map_err(|e| e.to_string()) },
                    move |result| Msg::PlaylistDeleted(gone.clone(), result),
                );
            }
            Msg::PlaylistDone(playlist, result) => {
                self.playlist_form.busy = false;
                match result {
                    Ok(()) => {
                        self.playlist_form.message = Some("Playlist aggiornata.".into());
                        if let Some(id) = playlist {
                            return self.fetch_playlist(&id);
                        }
                    }
                    Err(e) => self.playlist_form.message = Some(format!("Playlist non aggiornata: {e}")),
                }
            }
            Msg::PlaylistDeleted(id, result) => {
                self.playlist_form.busy = false;
                match result {
                    Ok(()) => {
                        self.playlist_tracks.remove(&id);
                        let refresh = self.fetch_everything();
                        let leave = if matches!(&self.page, Page::Playlist(p) if p == &id) {
                            self.go(Page::Playlists)
                        } else {
                            Task::none()
                        };
                        self.playlist_form.message = Some("Playlist eliminata.".into());
                        return Task::batch([refresh, leave]);
                    }
                    Err(e) => self.error = Some(format!("Playlist non eliminata: {e}")),
                }
            }
            // Playback
            Msg::PlayPause => return self.toggle_play(),
            Msg::Next => return self.next(),
            Msg::Previous => return self.previous(),
            Msg::SeekDrag(seconds) => self.seeking = Some(seconds),
            Msg::SeekCommit => {
                if let Some(seconds) = self.seeking.take() {
                    return self.seek(seconds);
                }
            }
            Msg::SeekTo(seconds) => return self.seek(seconds),
            Msg::Volume(volume) => {
                self.config.volume = volume;
                if let Some(player) = &self.player {
                    player.set_volume(volume);
                }
                if let Some(mpris) = &self.mpris {
                    mpris.send(mpris::Update::Volume(volume));
                }
                let _ = self.config.save();
            }
            Msg::ToggleShuffle => {
                self.shuffle = !self.shuffle;
                if let Some(current) = self.current {
                    if self.shuffle {
                        shuffle_from(&mut self.queue, current + 1, self.ticks);
                    }
                    self.queue_next();
                }
                if let Some(mpris) = &self.mpris {
                    mpris.send(mpris::Update::Shuffle(self.shuffle));
                }
            }
            Msg::ToggleRepeat => {
                self.repeat = !self.repeat;
                self.queue_next();
                if let Some(mpris) = &self.mpris {
                    mpris.send(mpris::Update::Repeat(self.repeat));
                }
            }
            // Quality & Settings
            Msg::SetQuality(q) => {
                self.config.quality = q;
                let _ = self.config.save();
                self.queue_next();
            }
            Msg::SetNotifications(on) => {
                self.config.notifications = on;
                let _ = self.config.save();
            }
            Msg::SetAlbumColorBg(on) => {
                self.config.album_color_bg = on;
                let _ = self.config.save();
            }
            Msg::SetDrPlayerBadge(on) => {
                self.config.dr_player_badge = on;
                let _ = self.config.save();
            }
            Msg::SetDrBadgeStyle(s) => {
                self.config.dr_badge_style = s;
                let _ = self.config.save();
            }
            // Equalizer
            Msg::EqEnabled(on) => {
                self.config.eq.enabled = on;
                if let Some(player) = &self.player {
                    player.set_eq(self.config.eq.effective_gains());
                }
                let _ = self.config.save();
            }
            Msg::EqPreset(preset) => {
                self.config.eq.apply_preset(preset);
                if let Some(player) = &self.player {
                    player.set_eq(self.config.eq.effective_gains());
                }
                let _ = self.config.save();
            }
            Msg::EqBand(idx, db) => {
                self.config.eq.set_band(idx, db as f32);
                if let Some(player) = &self.player {
                    player.set_eq(self.config.eq.effective_gains());
                }
                let _ = self.config.save();
            }
            Msg::EqReset => {
                self.config.eq.reset_flat();
                if let Some(player) = &self.player {
                    player.set_eq(self.config.eq.effective_gains());
                }
                let _ = self.config.save();
            }
            // DR Meter
            Msg::DrTab(tab) => self.dr.tab = tab,
            Msg::DrSearch(q) => self.dr.search = q,
            Msg::DrMeasureTrack(id) => {
                if let Some(track) = self.library.track(&id).cloned() {
                    return self.start_dr_measure(vec![track]);
                }
            }
            Msg::DrMeasureAlbum(album_id) => {
                let tracks: Vec<AudioItem> = self.library.album_tracks(&album_id).into_iter().cloned().collect();
                return self.start_dr_measure(tracks);
            }
            Msg::DrMeasureLibrary => {
                let missing: Vec<AudioItem> = self
                    .library
                    .tracks
                    .iter()
                    .filter(|t| self.dr.store.song_dr(&t.id).is_none())
                    .cloned()
                    .collect();
                if missing.is_empty() {
                    self.dr.message = Some("Tutti i brani della libreria sono già stati misurati.".into());
                } else {
                    return self.start_dr_measure(missing);
                }
            }
            Msg::DrCancel => self.dr.cancel.store(true, Ordering::Relaxed),
            Msg::DrEvent(ev) => match ev {
                DrEvent::Progress { done, total, title } => {
                    self.dr.done = done;
                    self.dr.total = total;
                    self.dr.current = Some(title);
                }
                DrEvent::Measured { id, value } => {
                    self.dr.store.record(&id, value);
                    self.dr.done += 1;
                    if self.dr.done % 10 == 0 {
                        self.dr.store.save();
                    }
                }
                DrEvent::Error(e) => {
                    self.dr.message = Some(e);
                }
                DrEvent::Done { measured, failed, cancelled } => {
                    self.dr.running = false;
                    self.dr.current = None;
                    self.dr.store.save();
                    self.dr.message = Some(if cancelled {
                        format!("Analisi interrotta: {measured} misurati.")
                    } else if failed > 0 {
                        format!("Analisi completata: {measured} misurati, {failed} errori.")
                    } else {
                        format!("Analisi completata: {measured} brani misurati.")
                    });
                    if measured > 0 {
                        return self.sync_dr(false);
                    }
                }
            },
            Msg::DrSync => return self.sync_dr(true),
            Msg::DrSynced(result) => {
                self.dr.syncing = false;
                match result {
                    Ok((store, summary)) => {
                        self.dr.store = store;
                        if summary.pulled > 0 || summary.pushed > 0 {
                            self.dr.message = Some(format!(
                                "Sync DR: {} ricevuti dal server, {} caricati.",
                                summary.pulled, summary.pushed
                            ));
                        }
                    }
                    Err(e) => self.dr.message = Some(format!("Sync DR fallito: {e}")),
                }
            }
            Msg::DrImportBrowse => {
                return Task::perform(
                    desktop::pick_open_file("Importa DR (JSON o CSV)", "DR JSON / CSV", &["*.json", "*.csv"]),
                    Msg::DrImportPicked,
                );
            }
            Msg::DrImportPicked(Some(path)) => match std::fs::read(&path) {
                Ok(bytes) => {
                    let known: HashSet<String> = self.library.tracks.iter().map(|t| t.id.clone()).collect();
                    match self.dr.store.import_bytes(&bytes, &known) {
                        Ok(DrImportSummary { imported, unchanged, skipped, invalid }) => {
                            self.dr.store.save();
                            self.dr.message = Some(format!(
                                "Importati {imported} valori DR ({unchanged} invariati, {skipped} non in libreria, {invalid} non validi)."
                            ));
                            if imported > 0 {
                                return self.sync_dr(true);
                            }
                        }
                        Err(e) => self.dr.message = Some(format!("Import DR fallito: {e}")),
                    }
                }
                Err(e) => self.dr.message = Some(format!("Lettura file fallita: {e}")),
            },
            Msg::DrImportPicked(None) => {}
            Msg::DrExportBrowse => {
                return Task::perform(
                    desktop::pick_save_file("Esporta DR in JSON", "ampfin-dr.json"),
                    Msg::DrExportPicked,
                );
            }
            Msg::DrExportPicked(Some(path)) => {
                let bytes = self.dr.store.export_json();
                match std::fs::write(&path, bytes) {
                    Ok(()) => self.dr.message = Some(format!("Esportato in {}.", path.display())),
                    Err(e) => self.dr.message = Some(format!("Esportazione fallita: {e}")),
                }
            }
            Msg::DrExportPicked(None) => {}
            Msg::DrCompareSetA(id) => self.dr.compare_a = Some(id),
            Msg::DrCompareSetB(id) => self.dr.compare_b = Some(id),
            // Stats
            Msg::StatsRefresh => return self.load_stats(),
            Msg::StatsPeriod(p) => self.stats.period = p,
            Msg::StatsLoaded(report) => {
                self.stats.loading = false;
                self.stats.report = Some(report);
            }
            Msg::StatsAvatarLoaded(bytes) => {
                if let Some(b) = bytes.filter(|b| !b.is_empty()) {
                    self.stats.avatar = Some(image::Handle::from_bytes(b));
                }
            }
            Msg::StatsToggleExpand(which) => match which {
                0 => self.stats.expanded_artists = !self.stats.expanded_artists,
                1 => self.stats.expanded_albums = !self.stats.expanded_albums,
                _ => self.stats.expanded_tracks = !self.stats.expanded_tracks,
            },
            // Mixes
            Msg::MixSave(mix_id) => {
                let Some(api) = self.api.clone() else { return Task::none() };
                let Some(m) = self.mixes.list.iter().find(|m| m.id == mix_id).cloned() else { return Task::none() };
                self.mixes.saving_id = Some(mix_id.clone());
                self.mixes.message = None;
                let existing: Vec<String> = self.library.playlists.iter().map(|p| p.playlist.id.clone()).collect();
                return Task::perform(
                    async move {
                        let pid = mix::save_mix_to_jellyfin(&api, &m, &existing).await.map_err(|e| e.to_string())?;
                        Ok((pid, m.title))
                    },
                    move |res| Msg::MixSaved(mix_id.clone(), res),
                );
            }
            Msg::MixSaved(_mix_id, result) => {
                self.mixes.saving_id = None;
                match result {
                    Ok((_playlist_id, title)) => {
                        self.mixes.saved = SavedMixMap::load();
                        self.mixes.message = Some(format!("Mix «{title}» salvato come playlist su Jellyfin."));
                        return self.fetch_everything();
                    }
                    Err(e) => self.mixes.message = Some(format!("Salvataggio mix fallito: {e}")),
                }
            }
            // Offline & Cache
            Msg::DownloadTrack(id) => {
                if let Some(t) = self.library.track(&id).cloned() {
                    return self.start_download_tracks(vec![t]);
                }
            }
            Msg::DownloadAlbum(album_id) => {
                let tracks: Vec<AudioItem> = self.library.album_tracks(&album_id).into_iter().cloned().collect();
                return self.start_download_tracks(tracks);
            }
            Msg::DownloadDone(id, result) => {
                self.offline.downloading.remove(&id);
                match result {
                    Ok(path) => {
                        self.offline.downloads.files.insert(id, path);
                        if self.page == Page::Downloads {
                            self.rebuild_view();
                        }
                    }
                    Err(e) => self.error = Some(format!("Download fallito: {e}")),
                }
            }
            Msg::RemoveDownload(id) => {
                self.offline.downloads.remove(&id);
                if self.page == Page::Downloads {
                    self.rebuild_view();
                }
            }
            Msg::ClearDownloads => {
                self.offline.downloads.clear_all();
                self.offline.message = Some("Tutti i brani scaricati sono stati rimossi.".into());
                if self.page == Page::Downloads {
                    self.rebuild_view();
                }
            }
            Msg::CacheStored(key, ok) => {
                self.offline.caching.remove(&key);
                if ok {
                    self.offline.cache.record_play(&key);
                    let prot = self.protected_cache_keys();
                    self.offline.cache.trim(&self.config.song_cache, &prot);
                }
            }
            Msg::CacheLimitGb(gb) => {
                self.config.song_cache.limit_gb = gb;
                let _ = self.config.save();
                let prot = self.protected_cache_keys();
                self.offline.cache.trim(&self.config.song_cache, &prot);
            }
            Msg::CacheWindowDays(days) => {
                self.config.song_cache.window_days = days;
                let _ = self.config.save();
                let prot = self.protected_cache_keys();
                self.offline.cache.trim(&self.config.song_cache, &prot);
            }
            Msg::CacheMinPlays(min) => {
                self.config.song_cache.min_plays = min.max(1);
                let _ = self.config.save();
            }
            Msg::ClearCache => {
                self.offline.cache.clear_all();
                self.offline.message = Some("Cache automatica svuotata.".into());
            }
            // Artist Merge
            Msg::MergeAutoToggle(on) => {
                let mut rules = self.library.rules.clone();
                rules.set_auto_merge(on);
                self.library = Arc::new(self.library.with_rules(rules));
                self.rebuild_view();
            }
            Msg::MergeSplitToggle(on) => {
                let mut rules = self.library.rules.clone();
                rules.set_split_credits(on);
                self.library = Arc::new(self.library.with_rules(rules));
                self.rebuild_view();
            }
            Msg::MergeSearch(q) => self.merge_ui.search = q,
            Msg::MergeSetPrimary(id) => {
                self.merge_ui.selected_ids.remove(&id);
                self.merge_ui.primary_id = Some(id);
            }
            Msg::MergeToggleSecondary(id) => {
                if self.merge_ui.primary_id.as_deref() == Some(id.as_str()) {
                    return Task::none();
                }
                if !self.merge_ui.selected_ids.remove(&id) {
                    self.merge_ui.selected_ids.insert(id);
                }
            }
            Msg::MergeApply => {
                let Some(primary_id) = self.merge_ui.primary_id.clone() else { return Task::none() };
                let Some(primary) = self.library.artists().iter().find(|a| a.id == primary_id).cloned() else { return Task::none() };
                let others: Vec<ArtistItem> = self
                    .merge_ui
                    .selected_ids
                    .iter()
                    .filter_map(|sid| self.library.artists().iter().find(|a| &a.id == sid).cloned())
                    .collect();
                if !others.is_empty() {
                    let refs: Vec<&ArtistItem> = others.iter().collect();
                    let mut rules = self.library.rules.clone();
                    rules.merge_artists(&refs, &primary);
                    self.library = Arc::new(self.library.with_rules(rules));
                    self.merge_ui.selected_ids.clear();
                    self.merge_ui.message = Some(format!("Uniti in «{}».", primary.name));
                    self.rebuild_view();
                }
            }
            Msg::MergeSeparateGroup(target) => {
                let mut rules = self.library.rules.clone();
                rules.separate_group(&target);
                self.library = Arc::new(self.library.with_rules(rules));
                self.merge_ui.message = Some(format!("Separato il gruppo «{target}»."));
                self.rebuild_view();
            }
            Msg::MergeStartFromArtist(id) => {
                self.merge_ui.primary_id = Some(id);
                self.merge_ui.selected_ids.clear();
                self.merge_ui.search.clear();
                self.merge_ui.message = None;
                return self.go(Page::ArtistMerge);
            }
            // System
            Msg::KeyPressed(key, modifiers, ignored) => {
                if !self.logged_in() {
                    return Task::none();
                }
                use iced::keyboard::key::Named;
                use iced::keyboard::Key;
                // Note: hardware MediaPlay/Pause/Next/Prev keys are handled globally via MPRIS;
                // handling them here too would cause a double-toggle when the window is focused.
                match key {
                    Key::Named(Named::Space) if ignored && self.current_track().is_some() => return self.toggle_play(),
                    Key::Named(Named::ArrowLeft) if modifiers.alt() => return self.update(Msg::Back),
                    Key::Named(Named::ArrowLeft) if modifiers.control() => return self.previous(),
                    Key::Named(Named::ArrowRight) if modifiers.control() => return self.next(),
                    Key::Named(Named::ArrowUp) if modifiers.control() => {
                        return self.update(Msg::Volume((self.config.volume + 0.05).min(1.0)));
                    }
                    Key::Named(Named::ArrowDown) if modifiers.control() => {
                        return self.update(Msg::Volume((self.config.volume - 0.05).max(0.0)));
                    }
                    Key::Character(ref c) if modifiers.control() => match c.as_str() {
                        "f" | "F" => return self.go(Page::Search),
                        "r" | "R" => return self.fetch_everything(),
                        "e" | "E" => return self.go(Page::Equalizer),
                        "i" | "I" => {
                            if let Some(id) = self.current_track().map(|t| t.id.clone()) {
                                return self.go(Page::Info(InfoTarget::Track(id)));
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            Msg::Tick => return self.tick(),
            Msg::Mpris(command) => {
                use mpris::Command::*;
                return match command {
                    Play if !self.playing => self.toggle_play(),
                    Pause if self.playing => self.toggle_play(),
                    PlayPause => self.toggle_play(),
                    Stop => self.finish(),
                    Next => self.next(),
                    Previous => self.previous(),
                    Seek(offset) => self.seek(self.position + offset),
                    SetPosition(seconds) => self.seek(seconds),
                    SetVolume(volume) => self.update(Msg::Volume(volume.clamp(0.0, 1.0))),
                    Shuffle(on) if on != self.shuffle => self.update(Msg::ToggleShuffle),
                    Repeat(on) if on != self.repeat => self.update(Msg::ToggleRepeat),
                    _ => Task::none(),
                };
            }
            Msg::Ipod(msg) => return self.ipod(msg),
            Msg::DismissError => self.error = None,
            Msg::Noop => {}
        }
        Task::none()
    }
}

/// Whether an item belongs to a genre (names compared without case).
fn in_genre(genres: &Option<Vec<String>>, name: &str) -> bool {
    genres
        .iter()
        .flatten()
        .any(|genre| genre.split_whitespace().collect::<Vec<_>>().join(" ").eq_ignore_ascii_case(name))
}

/// Shuffles `list[from..]` in place (xorshift seeded by the clock and `salt`).
fn shuffle_from<T>(list: &mut [T], from: usize, salt: u64) {
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    let mut state = (nanos ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15)) | 1;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for i in (from + 1..list.len()).rev() {
        let j = from + (random() % (i - from + 1) as u64) as usize;
        list.swap(i, j);
    }
}
