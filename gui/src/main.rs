//! Ampfin for Omarchy: a Jellyfin music player with the iPod sync of the Mac app.
//! This file holds the state and what every message does; `ui.rs` draws it.

mod mpris;
mod player;
mod style;
mod ui;

use ampfin_core::api::{self, Accounts, Api};
use ampfin_core::config::{self, Config};
use ampfin_core::covers::{self, CoverCandidate};
use ampfin_core::ipod::{self, sync, Format, Kind, Manifest, Selection, Source, Volume};
use ampfin_core::library::{GenreCount, Library};
use ampfin_core::models::*;
use iced::widget::{image, operation, scrollable};
use iced::{Size, Subscription, Task};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub const PAGE_SCROLL: &str = "page";

#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    Home,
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
pub enum IpodMsg {
    Format(Format),
    RemoveUnselected(bool),
    SourceOn(Source, bool),
    SourceCount(Source, usize),
    Toggle(Kind, String, String, Option<String>),
    RemoveEntry(usize),
    Import,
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
    Scrolled(scrollable::Viewport),
    Resized(Size),
    NeedCover(String),
    CoverDone(String, bool),
    /// Plays the songs of the current page from this one on.
    PlayAt(usize),
    PlayAll { shuffle: bool },
    PlayAlbum(String),
    QueueJump(usize),
    QueueAppend(String),
    QueueRemove(usize),
    QueueMove(usize, i32),
    QueueClear,
    ToggleFavorite(String),
    FavoriteDone(String, bool, Result<(), String>),
    Lyrics(String, Vec<LyricLine>),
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
    CoverUpload,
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
    PlayPause,
    Next,
    Previous,
    SeekDrag(f64),
    SeekCommit,
    Volume(f64),
    ToggleShuffle,
    ToggleRepeat,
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

#[derive(Default)]
pub struct IpodState {
    pub volume: Option<Volume>,
    /// Songs and bytes the manifest lists, read when the iPod shows up.
    pub on_device: Option<(usize, i64)>,
    pub selection: Selection,
    pub stats: HashMap<String, sync::Stats>,
    pub total: sync::Stats,
    pub plan: Option<PlanInfo>,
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
    history: Vec<(Page, f32)>,
    pub scroll_y: f32,
    pub window: Size,
    pub search: String,
    pub album_sort: AlbumSort,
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
    pub cover: CoverState,
    pub playlist_form: PlaylistForm,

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
    session: String,
    last_report: Instant,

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
    style::reload();
    iced::application(App::boot, App::update, ui::view)
        .title("Ampfin")
        .theme(|_: &App| style::theme())
        .subscription(App::subscription)
        .window(iced::window::Settings {
            size: Size::new(1180.0, 760.0),
            min_size: Some(Size::new(760.0, 480.0)),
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
            history: Vec::new(),
            scroll_y: 0.0,
            window: Size::new(1180.0, 760.0),
            search: String::new(),
            album_sort: AlbumSort::Recent,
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
            cover: CoverState::default(),
            playlist_form: PlaylistForm::default(),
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
            session: String::new(),
            last_report: Instant::now(),
            ipod: IpodState { selection: Selection::load(), ..IpodState::default() },
            theme_stamp: style::stamp(),
            ticks: 0,
        };
        if app.login.server.is_empty() {
            app.login.server = "http://192.168.0.106:8096".into();
        }
        app.rebuild_view();
        app.refresh_ipod();
        let start = if app.api.is_some() { app.fetch_everything() } else { Task::none() };
        (app, start)
    }

    fn subscription(&self) -> Subscription<Msg> {
        let tick = if self.playing || self.ipod.running { 500 } else { 2000 };
        Subscription::batch([
            iced::time::every(Duration::from_millis(tick)).map(|_| Msg::Tick),
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Window(iced::window::Event::Resized(size)) => Some(Msg::Resized(size)),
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

    /// Works out what the current page lists.
    fn rebuild_view(&mut self) {
        let library = self.library.clone();
        let (mut tracks, mut albums, mut artists): (Vec<AudioItem>, Vec<AlbumItem>, Vec<ArtistItem>) = Default::default();
        match &self.page {
            Page::Home => {
                albums = library.albums.iter().take(18).cloned().collect();
                tracks = self.recent_played.iter().take(30).cloned().collect();
            }
            Page::Artists => {
                artists = library.artists().to_vec();
                artists.sort_by_cached_key(|a| ampfin_core::merge::key(&a.name));
            }
            Page::Artist(id) => {
                if let Some(artist) = library.artists().iter().find(|a| &a.id == id) {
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
            Page::Tracks => tracks = library.tracks.clone(),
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
            Page::Playlists | Page::NowPlaying | Page::Cover(_) | Page::AddTo(_) | Page::Ipod | Page::Settings => {}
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
                | Page::NowPlaying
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
        match &self.page {
            Page::Playlist(id) => {
                self.playlist_form.confirm_delete = None;
                if !self.playlist_tracks.contains_key(id) {
                    tasks.push(self.fetch_playlist(id));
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
                let query = self.library.album(id).map(covers::search_term).unwrap_or_default();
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
                self.playlist_form = PlaylistForm { add_track: Some(song.clone()), ..PlaylistForm::default() };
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

    // MARK: Playback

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
        let (Some(player), Some(api)) = (&self.player, &self.api) else { return };
        player.set_next(self.next_index().map(|i| api.stream_url(&self.queue[i].id)));
    }

    /// The words of a song, from the server. Empty lines when the server has none.
    fn fetch_lyrics(&self, track_id: &str) -> Task<Msg> {
        let Some(api) = self.api.clone() else { return Task::none() };
        let id = track_id.to_string();
        Task::perform(async move { (id.clone(), api.lyrics(&id).await.unwrap_or_default()) }, |(id, lines)| Msg::Lyrics(id, lines))
    }

    fn announce(&mut self) -> Task<Msg> {
        let Some(track) = self.current_track().cloned() else { return Task::none() };
        self.position = 0.0;
        self.last_report = Instant::now();
        self.session = format!("{}-{}", track.id, self.ticks);
        if let Some(mpris) = &self.mpris {
            let cover_id = track.album_id.clone().unwrap_or_else(|| track.id.clone());
            mpris.send(mpris::Update::Track {
                id: track.id.clone(),
                title: track.name.clone(),
                artist: self.artist_of(&track).to_string(),
                album: track.album.clone().unwrap_or_default(),
                duration: track.duration(),
                art: self.covers.contains(&cover_id).then(|| format!("file://{}", cover_path(&cover_id).display())),
            });
            mpris.send(mpris::Update::Playing(true));
        }
        self.queue_next();
        let cover = self.need_cover(track.album_id.clone().unwrap_or_else(|| track.id.clone()));
        let lyrics = self.fetch_lyrics(&track.id);
        Task::batch([self.report(0, track.id, 0.0, false), cover, lyrics])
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
        if let (Some(player), Some(api)) = (&self.player, &self.api) {
            player.set_auth(&api.auth_header());
            player.play(&api.stream_url(&self.queue[index].id));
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
        let Some(track) = self.current_track().cloned() else { return Task::none() };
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
        if let Some(mpris) = &self.mpris {
            mpris.send(mpris::Update::Seeked(seconds));
        }
        self.report(1, track.id, seconds, !self.playing)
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
                    // The old song played to its end.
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
            }
            if self.last_report.elapsed() > Duration::from_secs(10) {
                self.last_report = Instant::now();
                if let Some(track) = self.current_track() {
                    tasks.push(self.report(1, track.id.clone(), self.position, false));
                }
            }
        }
        // Slow chores: the iPod being plugged in or out, a theme change.
        if self.ticks % 4 == 0 || !self.playing {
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

    // MARK: Covers

    /// The small picture of a cover the user can pick, downloaded when its tile shows up.
    fn cover_thumb(&mut self, url: String) -> Task<Msg> {
        if self.cover.thumbs.contains(&url) || self.cover.thumb_failed.contains(&url) || !self.cover.thumb_requested.insert(url.clone()) {
            return Task::none();
        }
        let path = candidate_path(&url);
        // Already downloaded when the page was open before: no need to ask again.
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

    /// Downloads the picture (or reads the file), makes it a JPEG and makes it the cover on
    /// the server. The server would download a store's picture itself, but on this network it
    /// can take minutes: doing it here always works.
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
            IpodMsg::Preview => {
                let (Some(accounts), Some(volume)) = (self.accounts.clone(), self.ipod.volume.clone()) else { return Task::none() };
                self.ipod.busy = true;
                self.ipod.message = None;
                let selection = self.ipod.selection.clone();
                let disabled = self.config.disabled_libraries.clone();
                return Task::perform(
                    async move {
                        let library = Library::fetch(&accounts, &disabled).await.map_err(|e| e.to_string())?;
                        let job = sync::resolve(&accounts, &library, &selection, &disabled)
                            .await
                            .map_err(|failed| format!("Non riesco a leggere dal server: {}.", failed.join(", ")))?;
                        let manifest = Manifest::read(&volume.root)
                            .map_err(|_| "Non riesco a leggere il manifest sull'iPod.".to_string())?
                            .unwrap_or_default();
                        let plan = sync::make_plan(&volume.root, &manifest, &job.tracks, selection.format, selection.remove_unselected);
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
            IpodMsg::Sync => {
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
                    let summary =
                        sync::run(&volume.root, &api, &job, selection.format, selection.remove_unselected, cancel, &progress).await;
                    let _ = out.send(SyncEvent::Done(summary)).await;
                });
                return Task::run(stream, |event| Msg::Ipod(IpodMsg::Event(event)));
            }
            IpodMsg::Event(SyncEvent::Library(library)) => self.library = library,
            IpodMsg::Event(SyncEvent::Progress(progress)) => self.ipod.progress = Some(progress),
            IpodMsg::Event(SyncEvent::Done(summary)) => {
                self.ipod.running = false;
                self.ipod.progress = None;
                self.ipod.summary = Some(summary);
                self.ipod.plan = None;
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
                        return self.fetch_everything();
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
            Msg::Scrolled(viewport) => self.scroll_y = viewport.absolute_offset().y,
            Msg::Resized(size) => self.window = size,
            Msg::NeedCover(id) => return self.need_cover(id),
            Msg::CoverDone(id, ok) => {
                if ok {
                    // A cover changed here keeps the file name: the picture in memory is what
                    // makes iced's cache show the new one.
                    if self.cover_changed.remove(&id) {
                        if let Ok(bytes) = std::fs::read(cover_path(&id)) {
                            self.cover_fresh.insert(id.clone(), image::Handle::from_bytes(bytes));
                        }
                    }
                    self.covers.insert(id);
                } else {
                    self.cover_missing.insert(id);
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
                }
            }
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
                        // Biggest first: the order the server lists them in is not the best.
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
                            // From a song: back to the playlists, where it now is. Opening the
                            // page clears the form, so the message goes in after it.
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
            Msg::PlayPause => return self.toggle_play(),
            Msg::Next => return self.next(),
            Msg::Previous => return self.previous(),
            Msg::SeekDrag(seconds) => self.seeking = Some(seconds),
            Msg::SeekCommit => {
                if let Some(seconds) = self.seeking.take() {
                    return self.seek(seconds);
                }
            }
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
