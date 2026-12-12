//! The screens. Long pages are a list of fixed-height items of which only the ones in view
//! are built, so a library of thousands of songs scrolls like a short one.

use crate::style::{self, p};
use crate::views;
use crate::{candidate_path, cover_path, AlbumSort, App, InfoTarget, IpodMsg, Msg, Page, LYRICS_SCROLL, PAGE_SCROLL};
use ampfin_core::covers::CoverCandidate;
use ampfin_core::dr::DrBadgeStyle;
use ampfin_core::info::{StreamQuality, TrackSort};
use ampfin_core::ipod::{self, sync, Format, Kind, Source};
use ampfin_core::models::*;
use iced::widget::{
    button, column, container, image, pick_list, progress_bar, row, scrollable, sensor, slider, space, text, text_input, toggler,
};
use iced::{Alignment, Element, Font, Length::Fill};

const SIDEBAR: f32 = 216.0;
pub(crate) const PAD: f32 = 28.0;
const ROW_H: f32 = 54.0;
const HEADING_H: f32 = 58.0;
const TILE: f32 = 164.0;
const TILE_GAP: f32 = 18.0;
const TILE_H: f32 = TILE + 58.0;

const ICONS: Font = Font::with_name("JetBrainsMono Nerd Font");
pub(crate) const I_PLAY: char = '\u{f04b}';
const I_PAUSE: char = '\u{f04c}';
const I_NEXT: char = '\u{f051}';
const I_PREV: char = '\u{f048}';
pub(crate) const I_SHUFFLE: char = '\u{f074}';
const I_REPEAT: char = '\u{f01e}';
const I_BACK: char = '\u{f053}';
const I_VOLUME: char = '\u{f028}';
pub(crate) const I_CLOSE: char = '\u{f00d}';
pub(crate) const I_CHECK: char = '\u{f00c}';
pub(crate) const I_PLUS: char = '\u{f067}';
const I_HEART: char = '\u{f004}';
const I_HEART_EMPTY: char = '\u{f08a}';
const I_UP: char = '\u{f077}';
const I_DOWN: char = '\u{f078}';
pub(crate) const I_TRASH: char = '\u{f1f8}';
const I_LIST: char = '\u{f0cb}';
const I_IMAGE: char = '\u{f03e}';
pub(crate) const I_INFO: char = '\u{f05a}';
pub(crate) const I_EQ: char = '\u{f1de}';
pub(crate) const I_DOWNLOAD: char = '\u{f019}';

pub(crate) type El<'a> = Element<'a, Msg>;

pub(crate) fn txt<'a>(content: impl text::IntoFragment<'a>, size: f32) -> text::Text<'a> {
    text(content).size(size).shaping(text::Shaping::Advanced).wrapping(text::Wrapping::None)
}

pub(crate) fn muted<'a>(content: impl text::IntoFragment<'a>, size: f32) -> text::Text<'a> {
    txt(content, size).color(p().muted)
}

pub(crate) fn icon<'a>(glyph: char, size: f32) -> text::Text<'a> {
    text(glyph.to_string()).font(ICONS).size(size).shaping(text::Shaping::Advanced)
}

/// One line that is cut where its space ends.
pub(crate) fn clipped<'a>(content: text::Text<'a>) -> El<'a> {
    container(content).width(Fill).clip(true).into()
}

pub(crate) fn duration_text(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub(crate) fn initial(name: &str) -> String {
    name.trim().chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "#".into())
}

/// The image of an album or artist, or a colored tile with its initial while it loads or
/// when there is none.
pub(crate) fn cover<'a>(app: &App, id: &str, name: &str, size: f32) -> El<'a> {
    if app.covers.contains(id) {
        // A cover changed here has the same file name: the picture kept in memory is new.
        let handle = app.cover_fresh.get(id).cloned().unwrap_or_else(|| image::Handle::from_path(cover_path(id)));
        return image(handle)
            .width(size)
            .height(size)
            .content_fit(iced::ContentFit::Cover)
            .border_radius(6.0)
            .into();
    }
    let tile: El<'a> = container(txt(initial(name), size * 0.42)).center(size).style(style::tile_box(style::tile(name))).into();
    if app.cover_missing.contains(id) {
        return tile;
    }
    let id = id.to_string();
    sensor(tile).on_show(move |_| Msg::NeedCover(id.clone())).into()
}

pub(crate) fn pill<'a>(label: El<'a>, msg: Option<Msg>, main: bool) -> El<'a> {
    let b = button(label).padding([8, 18]).on_press_maybe(msg);
    if main {
        b.style(style::primary).into()
    } else {
        b.style(style::secondary).into()
    }
}

fn ipod_toggle<'a>(app: &App, kind: Kind, id: &str, name: &str, owner: Option<&'a str>) -> El<'a> {
    let on = app.ipod.selection.contains(kind, id);
    let label = row![icon(if on { I_CHECK } else { I_PLUS }, 12.0), txt("iPod", 14.0)].spacing(8).align_y(Alignment::Center);
    let owner = owner.map(str::to_string);
    pill(label.into(), Some(Msg::Ipod(IpodMsg::Toggle(kind, id.to_string(), name.to_string(), owner))), on)
}

pub(crate) fn play_buttons<'a>(enabled: bool) -> iced::widget::Row<'a, Msg> {
    row![
        pill(
            row![icon(I_PLAY, 12.0), txt("Riproduci", 14.0)].spacing(8).align_y(Alignment::Center).into(),
            enabled.then_some(Msg::PlayAll { shuffle: false }),
            true
        ),
        pill(
            row![icon(I_SHUFFLE, 12.0), txt("Casuale", 14.0)].spacing(8).align_y(Alignment::Center).into(),
            enabled.then_some(Msg::PlayAll { shuffle: true }),
            false
        ),
    ]
    .spacing(10)
}

// MARK: - Virtual page

enum Item<'a> {
    Heading(String),
    Albums(&'a [AlbumItem]),
    Artists(&'a [ArtistItem]),
    /// A song of the page's list; `true` shows the track number instead of the cover.
    Track(usize, bool),
    Queue(usize),
    Custom(f32, El<'a>),
}

impl Item<'_> {
    fn height(&self) -> f32 {
        match self {
            Item::Heading(_) => HEADING_H,
            Item::Albums(_) | Item::Artists(_) => TILE_H + TILE_GAP,
            Item::Track(..) | Item::Queue(_) => ROW_H,
            Item::Custom(height, _) => *height,
        }
    }
}

fn columns(app: &App) -> usize {
    let width = app.window.width - SIDEBAR - PAD * 2.0;
    (((width + TILE_GAP) / (TILE + TILE_GAP)).floor() as usize).max(1)
}

fn album_tile<'a>(app: &App, album: &'a AlbumItem) -> El<'a> {
    let subtitle = match (album.album_artist.as_deref(), album.production_year) {
        (Some(artist), _) if !artist.is_empty() => artist.to_string(),
        (_, Some(year)) => year.to_string(),
        _ => String::new(),
    };
    button(column![cover(app, &album.id, &album.name, TILE), clipped(txt(album.name.as_str(), 14.0)), clipped(muted(subtitle, 12.0))].spacing(4))
        .padding(0)
        .width(TILE)
        .height(TILE_H)
        .style(style::ghost)
        .on_press(Msg::Go(Page::Album(album.id.clone())))
        .into()
}

fn artist_tile<'a>(app: &App, artist: &'a ArtistItem) -> El<'a> {
    let picture: El<'a> = if artist.has_photo() {
        cover(app, &artist.id, &artist.name, TILE)
    } else {
        container(txt(initial(&artist.name), TILE * 0.42)).center(TILE).style(style::tile_box(style::tile(&artist.name))).into()
    };
    button(column![picture, clipped(txt(artist.name.as_str(), 14.0))].spacing(4))
        .padding(0)
        .width(TILE)
        .height(TILE_H)
        .style(style::ghost)
        .on_press(Msg::Go(Page::Artist(artist.id.clone())))
        .into()
}

pub(crate) fn song_row<'a>(app: &App, track: &'a AudioItem, numbered: bool, press: Msg, extra: Option<El<'a>>) -> El<'a> {
    let now = app.current_track().is_some_and(|t| t.id == track.id);
    let lead: El<'a> = if numbered {
        container(muted(track.index_number.map(|n| n.to_string()).unwrap_or_default(), 14.0)).center_x(40).into()
    } else {
        let id = track.album_id.as_deref().unwrap_or(&track.id);
        cover(app, id, track.album.as_deref().unwrap_or(&track.name), 40.0)
    };
    let title = txt(track.name.as_str(), 15.0).color(if now { p().accent } else { p().text });
    let mut under = app.artist_of(track).to_string();
    if !numbered {
        if let Some(album) = track.album.as_deref().filter(|a| !a.is_empty()) {
            under = format!("{under} · {album}");
        }
    }
    let mut body_row = row![
        lead,
        column![clipped(title), clipped(muted(under, 12.0))].spacing(2).width(Fill),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if let Some(dr_val) = app.dr.store.song_dr(&track.id) {
        body_row = body_row.push(views::dr_badge(dr_val, app.config.dr_badge_style));
    }
    body_row = body_row.push(muted(duration_text(track.duration()), 13.0));
    let body = button(body_row)
        .padding([0, 10])
        .width(Fill)
        .height(ROW_H)
        .style(style::row)
        .on_press(press);
    let downloaded = app.offline.downloads.is_downloaded(&track.id);
    let dl_btn = button(icon(if downloaded { I_CHECK } else { I_DOWNLOAD }, 12.0))
        .padding(6)
        .style(style::ghost_on(downloaded))
        .on_press(if downloaded {
            Msg::RemoveDownload(track.id.clone())
        } else {
            Msg::DownloadTrack(track.id.clone())
        });
    let mut actions = row![
        heart_button(app, &track.id),
        dl_btn,
        queue_button(&track.id),
        button(icon(I_LIST, 13.0))
            .padding(6)
            .style(style::ghost)
            .on_press(Msg::Go(Page::AddTo(track.id.clone()))),
        button(icon(I_INFO, 13.0))
            .padding(6)
            .style(style::ghost)
            .on_press(Msg::Go(Page::Info(InfoTarget::Track(track.id.clone())))),
    ]
    .align_y(Alignment::Center);
    if let Some(extra) = extra {
        actions = actions.push(extra);
    }
    row![body, actions].align_y(Alignment::Center).height(ROW_H).into()
}

/// Takes a song out of the playlist the page is showing (it stays in the library).
fn remove_entry_button<'a>(app: &'a App, playlist: &str, track: &'a AudioItem) -> El<'a> {
    match (&track.playlist_item_id, app.playlist_form.busy) {
        (Some(entry), false) => button(icon(I_TRASH, 12.0))
            .padding(6)
            .style(style::ghost)
            .on_press(Msg::PlaylistRemoveEntry(playlist.to_string(), entry.clone()))
            .into(),
        _ => space().width(24).into(),
    }
}

/// The heart of a song: filled when it has one (from this app or from the iOS/Mac one).
fn heart_button<'a>(app: &App, id: &str) -> El<'a> {
    let on = app.library.is_favorite_track(id);
    button(icon(if on { I_HEART } else { I_HEART_EMPTY }, 14.0))
        .padding(6)
        .style(style::ghost_on(on))
        .on_press(Msg::ToggleFavorite(id.to_string()))
        .into()
}

fn queue_button<'a>(id: &str) -> El<'a> {
    button(icon(I_PLUS, 13.0))
        .padding(6)
        .style(style::ghost)
        .on_press(Msg::QueueAppend(id.to_string()))
        .into()
}

/// A song of the queue: click to play it, arrows to move it, the cross to take it out.
fn queue_row<'a>(app: &'a App, index: usize) -> El<'a> {
    let track = &app.queue[index];
    let now = app.current == Some(index);
    let id = track.album_id.as_deref().unwrap_or(&track.id);
    let title = txt(track.name.as_str(), 15.0).color(if now { p().accent } else { p().text });
    let under = format!("{} · {}", app.artist_of(track), track.album.clone().unwrap_or_default());
    let body = button(
        row![
            cover(app, id, track.album.as_deref().unwrap_or(&track.name), 40.0),
            column![clipped(title), clipped(muted(under, 12.0))].spacing(2).width(Fill),
            muted(duration_text(track.duration()), 13.0)
        ]
        .spacing(14)
        .align_y(Alignment::Center),
    )
    .padding([0, 10])
    .width(Fill)
    .height(ROW_H)
    .style(style::row)
    .on_press(Msg::QueueJump(index));
    let mut line = row![body, heart_button(app, &track.id)].align_y(Alignment::Center).height(ROW_H);
    if !now {
        line = line
            .push(button(icon(I_UP, 12.0)).padding(6).style(style::ghost).on_press(Msg::QueueMove(index, -1)))
            .push(button(icon(I_DOWN, 12.0)).padding(6).style(style::ghost).on_press(Msg::QueueMove(index, 1)))
            .push(button(icon(I_TRASH, 12.0)).padding(6).style(style::ghost).on_press(Msg::QueueRemove(index)));
    } else {
        line = line.push(container(muted("in riproduzione", 12.0)).padding([0, 6]));
    }
    line.into()
}

fn build<'a>(app: &'a App, item: Item<'a>) -> El<'a> {
    match item {
        Item::Heading(title) => container(txt(title, 24.0)).height(HEADING_H).align_y(Alignment::End).padding([8, 0]).into(),
        Item::Albums(albums) => container(row(albums.iter().map(|a| album_tile(app, a))).spacing(TILE_GAP)).height(TILE_H + TILE_GAP).into(),
        Item::Artists(artists) => {
            container(row(artists.iter().map(|a| artist_tile(app, a))).spacing(TILE_GAP)).height(TILE_H + TILE_GAP).into()
        }
        Item::Track(index, numbered) => {
            let track = &app.view_tracks[index];
            let extra = match &app.page {
                Page::Playlist(id) => Some(remove_entry_button(app, id, track)),
                _ => None,
            };
            song_row(app, track, numbered, Msg::PlayAt(index), extra)
        }
        Item::Queue(index) => queue_row(app, index),
        Item::Custom(height, element) => container(element).height(height).into(),
    }
}

/// The scrolling page: only the items around the visible part are built, the rest is space.
fn virtual_page<'a>(app: &'a App, items: Vec<Item<'a>>) -> El<'a> {
    let top = app.scroll_y - 400.0;
    let bottom = app.scroll_y + app.window.height + 400.0;
    let (mut before, mut after, mut y) = (0.0f32, 0.0f32, 0.0f32);
    let mut shown: Vec<El<'a>> = Vec::new();
    for item in items {
        let height = item.height();
        if y + height < top {
            before += height;
        } else if y > bottom {
            after += height;
        } else {
            shown.push(build(app, item));
        }
        y += height;
    }
    let mut content = column![space().height(before)];
    content = content.extend(shown);
    content = content.push(space().height(after + 24.0));
    scrollable(container(content).padding([0.0, PAD]).width(Fill))
        .id(PAGE_SCROLL)
        .on_scroll(Msg::Scrolled)
        .style(style::scroll)
        .height(Fill)
        .into()
}

fn album_rows<'a>(app: &'a App, albums: &'a [AlbumItem], items: &mut Vec<Item<'a>>) {
    items.extend(albums.chunks(columns(app)).map(Item::Albums));
}

fn track_rows<'a>(app: &'a App, numbered: bool, items: &mut Vec<Item<'a>>) {
    items.extend((0..app.view_tracks.len()).map(|i| Item::Track(i, numbered)));
}

// MARK: - Pages

pub(crate) fn header<'a>(app: &'a App, title: String, actions: Option<El<'a>>) -> El<'a> {
    let mut line = row![].spacing(14).align_y(Alignment::Center);
    if app.can_go_back() {
        line = line.push(button(icon(I_BACK, 18.0)).padding(8).style(style::ghost).on_press(Msg::Back));
    }
    line = line.push(clipped(txt(title, 40.0)));
    if app.loading {
        line = line.push(muted("aggiorno…", 13.0));
    }
    if let Some(actions) = actions {
        line = line.push(actions);
    }
    container(line).padding(iced::Padding { top: 22.0, right: PAD, bottom: 8.0, left: PAD }).into()
}

fn empty<'a>(message: &'a str) -> Item<'a> {
    Item::Custom(120.0, container(muted(message, 15.0)).padding([30, 0]).into())
}

fn hero<'a>(picture: El<'a>, lines: Vec<El<'a>>, buttons: El<'a>) -> Item<'a> {
    let info = column(lines).spacing(6).push(space().height(8)).push(buttons).width(Fill);
    Item::Custom(232.0, row![picture, info].spacing(24).align_y(Alignment::End).into())
}

/// Full scrollable lyrics panel: synced lines auto-scroll to keep the active line centered,
/// and clicking any timed line seeks directly to that timestamp.
fn lyrics_block<'a>(app: &'a App) -> (f32, El<'a>) {
    let waiting = |text: &'a str| (44.0, container(muted(text, 14.0)).padding([8, 0]).into());
    let Some((id, lines)) = &app.lyrics else {
        return waiting("Cerco il testo…");
    };
    if app.current_track().map(|t| &t.id) != Some(id) {
        return waiting("Cerco il testo…");
    }
    if lines.is_empty() {
        return waiting("Nessun testo per questo brano.");
    }
    let timed = lines.iter().any(|line| line.start.is_some());
    let current = app.current_lyric_index();
    let mut words = column![].spacing(6).width(Fill);
    if timed {
        words = words.push(space().height(110));
    }
    for (index, line) in lines.iter().enumerate() {
        let active = current == Some(index);
        let label = if line.text.trim().is_empty() { "♪" } else { line.text.as_str() };
        let color = if !timed {
            p().text
        } else if active {
            p().accent
        } else {
            p().muted
        };
        let t = txt(label, if active { 19.0 } else { 15.0 }).color(color).wrapping(text::Wrapping::Word);
        if let Some(start) = line.start {
            words = words.push(
                button(container(t).width(Fill))
                    .padding([4, 8])
                    .width(Fill)
                    .style(style::row)
                    .on_press(Msg::SeekTo(start)),
            );
        } else {
            words = words.push(container(t).padding([2, 8]).width(Fill));
        }
    }
    if timed {
        words = words.push(space().height(140));
    }
    (
        320.0,
        container(
            scrollable(container(words).padding([12, 16]).width(Fill))
                .id(LYRICS_SCROLL)
                .style(style::scroll)
                .height(Fill),
        )
        .height(320)
        .width(Fill)
        .style(style::card)
        .into(),
    )
}

fn page<'a>(app: &'a App) -> El<'a> {
    let library = &app.library;
    let mut items: Vec<Item<'a>> = Vec::new();
    let mut actions: Option<El<'a>> = None;
    let title: String = match &app.page {
        Page::Home => {
            if library.is_empty() {
                items.push(empty(if app.loading { "Carico la libreria…" } else { "La libreria è vuota." }));
            } else {
                items.push(Item::Heading("aggiunti di recente".into()));
                album_rows(app, &app.view_albums, &mut items);
                if !app.view_tracks.is_empty() {
                    items.push(Item::Heading("ascoltati di recente".into()));
                    track_rows(app, false, &mut items);
                }
            }
            "home".into()
        }
        Page::Artists => {
            items.extend(app.view_artists.chunks(columns(app)).map(Item::Artists));
            actions = Some(muted(format!("{} artisti", app.view_artists.len()), 13.0).into());
            "artisti".into()
        }
        Page::Artist(id) => {
            let Some(artist) = library.artists().iter().find(|a| &a.id == id) else {
                return column![header(app, "artista".into(), None), virtual_page(app, vec![empty("Artista non trovato.")])].into();
            };
            let picture = if artist.has_photo() {
                cover(app, &artist.id, &artist.name, 200.0)
            } else {
                container(txt(initial(&artist.name), 84.0)).center(200).style(style::tile_box(style::tile(&artist.name))).into()
            };
            let buttons = play_buttons(!app.view_tracks.is_empty())
                .push(ipod_toggle(app, Kind::Artist, &artist.id, &artist.name, None))
                .push(pill(txt("Instant Mix", 13.0).into(), Some(Msg::InstantMix(artist.id.clone())), false))
                .push(pill(txt("Unisci artisti…", 13.0).into(), Some(Msg::MergeStartFromArtist(artist.id.clone())), false));
            items.push(hero(
                picture,
                vec![
                    clipped(txt(artist.name.as_str(), 44.0)),
                    muted(format!("{} album · {} brani", app.view_albums.len(), app.view_tracks.len()), 14.0).into(),
                ],
                buttons.into(),
            ));
            if !app.view_albums.is_empty() {
                items.push(Item::Heading("album".into()));
                album_rows(app, &app.view_albums, &mut items);
            }
            items.push(Item::Heading("brani".into()));
            track_rows(app, false, &mut items);
            "artista".into()
        }
        Page::Albums => {
            album_rows(app, &app.view_albums, &mut items);
            let sorts = row([AlbumSort::Recent, AlbumSort::Name, AlbumSort::Artist].into_iter().map(|sort| {
                button(txt(sort.label(), 13.0)).padding([6, 12]).style(style::nav(sort == app.album_sort)).on_press(Msg::AlbumSort(sort)).into()
            }))
            .spacing(4);
            actions = Some(sorts.into());
            "album".into()
        }
        Page::Album(id) => {
            let Some(album) = library.album(id) else {
                return column![header(app, "album".into(), None), virtual_page(app, vec![empty("Album non trovato.")])].into();
            };
            let total: f64 = app.view_tracks.iter().map(|t| t.duration()).sum();
            let artist_name = album.album_artist.clone().unwrap_or_default();
            let artist_line: El<'a> = match library.artist_named(&artist_name) {
                Some(artist) => button(txt(artist_name, 18.0).color(p().accent))
                    .padding(0)
                    .style(style::ghost)
                    .on_press(Msg::Go(Page::Artist(artist.id.clone())))
                    .into(),
                None => txt(artist_name, 18.0).into(),
            };
            let mut facts = Vec::new();
            if let Some(year) = album.production_year {
                facts.push(year.to_string());
            }
            facts.push(format!("{} brani", app.view_tracks.len()));
            facts.push(duration_text(total));
            let buttons = play_buttons(!app.view_tracks.is_empty())
                .push(ipod_toggle(app, Kind::Album, &album.id, &album.name, None))
                .push(pill(
                    row![icon(I_DOWNLOAD, 12.0), txt("Scarica", 13.0)].spacing(6).align_y(Alignment::Center).into(),
                    (!app.view_tracks.is_empty()).then_some(Msg::DownloadAlbum(album.id.clone())),
                    false,
                ))
                .push(pill(
                    txt("Misura DR", 13.0).into(),
                    (!app.dr.running && !app.view_tracks.is_empty()).then_some(Msg::DrMeasureAlbum(album.id.clone())),
                    false,
                ));
            actions = Some(
                row![
                    pill(
                        row![icon(I_INFO, 12.0), txt("Info", 13.0)].spacing(6).align_y(Alignment::Center).into(),
                        Some(Msg::Go(Page::Info(InfoTarget::Album(album.id.clone())))),
                        false,
                    ),
                    pill(
                        row![icon(I_IMAGE, 12.0), txt("Copertina", 13.0)].spacing(8).align_y(Alignment::Center).into(),
                        Some(Msg::Go(Page::Cover(album.id.clone()))),
                        false,
                    ),
                ]
                .spacing(8)
                .into(),
            );
            let mut hero_lines: Vec<El<'a>> = vec![clipped(txt(album.name.as_str(), 36.0)), artist_line];
            let mut fact_row = row![muted(facts.join(" · "), 14.0)].spacing(10).align_y(Alignment::Center);
            if let Some(st) = app.dr.store.album_stats(library, &album.id) {
                fact_row = fact_row.push(views::dr_badge(st.dr, app.config.dr_badge_style));
            }
            hero_lines.push(fact_row.into());
            items.push(hero(cover(app, &album.id, &album.name, 200.0), hero_lines, buttons.into()));
            items.push(Item::Custom(16.0, space().into()));
            track_rows(app, true, &mut items);
            "album".into()
        }
        Page::Genres => {
            if app.genres.is_empty() {
                items.push(empty(if app.loading { "Leggo la libreria…" } else { "Nessun genere nella libreria." }));
            }
            for genre in &app.genres {
                let mut facts = vec![format!("{} album", genre.albums)];
                if genre.artists > 0 {
                    facts.push(format!("{} artisti", genre.artists));
                }
                facts.push(format!("{} brani", genre.tracks));
                let line = row![
                    container(txt(initial(&genre.name), 16.0)).center(40).style(style::tile_box(style::tile(&genre.name))),
                    clipped(txt(genre.name.as_str(), 15.0)),
                    muted(facts.join(" · "), 13.0),
                ]
                .spacing(14)
                .align_y(Alignment::Center);
                items.push(Item::Custom(
                    ROW_H,
                    button(line)
                        .padding([0, 10])
                        .width(Fill)
                        .height(ROW_H)
                        .style(style::row)
                        .on_press(Msg::Go(Page::Genre(genre.name.clone())))
                        .into(),
                ));
            }
            actions = Some(muted(format!("{} generi", app.genres.len()), 13.0).into());
            "generi".into()
        }
        Page::Genre(name) => {
            let picture: El<'a> = container(txt(initial(name), 84.0))
                .center(200)
                .style(style::tile_box(style::tile(name)))
                .into();
            let facts = format!(
                "{} album · {} artisti · {} brani",
                app.view_albums.len(),
                app.view_artists.len(),
                app.view_tracks.len()
            );
            items.push(hero(
                picture,
                vec![clipped(txt(name.as_str(), 44.0)), muted(facts, 14.0).into()],
                play_buttons(!app.view_tracks.is_empty()).into(),
            ));
            if !app.view_albums.is_empty() {
                items.push(Item::Heading("album".into()));
                album_rows(app, &app.view_albums, &mut items);
            }
            if !app.view_artists.is_empty() {
                items.push(Item::Heading("artisti".into()));
                items.extend(app.view_artists.chunks(columns(app)).map(Item::Artists));
            }
            if !app.view_tracks.is_empty() {
                items.push(Item::Heading("brani".into()));
                track_rows(app, false, &mut items);
            }
            name.clone()
        }
        Page::Tracks => {
            if app.track_sort == TrackSort::Added {
                for (month, indices) in TrackSort::month_sections(&app.view_tracks) {
                    items.push(Item::Heading(month));
                    items.extend(indices.into_iter().map(|i| Item::Track(i, false)));
                }
            } else {
                track_rows(app, false, &mut items);
            }
            let sorts = row(TrackSort::ALL.into_iter().map(|sort| {
                button(txt(sort.label(), 13.0))
                    .padding([6, 12])
                    .style(style::nav(sort == app.track_sort))
                    .on_press(Msg::TrackSort(sort))
                    .into()
            }))
            .spacing(4);
            actions = Some(
                row![sorts, muted(format!("{} brani", app.view_tracks.len()), 13.0), play_buttons(!app.view_tracks.is_empty())]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .into(),
            );
            "brani".into()
        }
        Page::Playlists => {
            let many = app.config.all_accounts().len() > 1;
            items.push(Item::Custom(76.0, new_playlist_row(app)));
            if let Some(message) = &app.playlist_form.message {
                items.push(Item::Custom(34.0, container(txt(message.as_str(), 13.0).color(p().accent)).into()));
            }
            if app.library.playlists.is_empty() {
                items.push(empty(if app.loading { "Leggo le playlist…" } else { "Nessuna playlist sul server." }));
            }
            for entry in &app.library.playlists {
                let playlist = &entry.playlist;
                let line = row![
                    container(txt(initial(&playlist.name), 18.0)).center(40).style(style::tile_box(style::tile(&playlist.name))),
                    clipped(txt(playlist.name.as_str(), 15.0)),
                    if entry.shared {
                        muted("condivisa", 12.0)
                    } else if many {
                        muted(entry.owner.as_str(), 12.0)
                    } else {
                        muted("", 12.0)
                    },
                    muted(playlist.child_count.map(|n| format!("{n} brani")).unwrap_or_default(), 13.0),
                ]
                .spacing(14)
                .align_y(Alignment::Center);
                items.push(Item::Custom(
                    ROW_H,
                    button(line)
                        .padding([0, 10])
                        .width(Fill)
                        .height(ROW_H)
                        .style(style::row)
                        .on_press(Msg::Go(Page::Playlist(playlist.id.clone())))
                        .into(),
                ));
            }
            "playlist".into()
        }
        Page::Playlist(id) => {
            let entry = app.library.playlist(id);
            let name = entry.map(|e| e.playlist.name.clone()).unwrap_or_else(|| "playlist".into());
            let owner = entry.map(|e| e.owner.as_str());
            actions = Some(
                row![
                    play_buttons(!app.view_tracks.is_empty()),
                    ipod_toggle(app, Kind::Playlist, id, &name, owner),
                    delete_playlist_button(app, id)
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into(),
            );
            if app.view_tracks.is_empty() {
                items.push(empty(if app.playlist_tracks.contains_key(id) { "Playlist vuota." } else { "Carico…" }));
            }
            track_rows(app, false, &mut items);
            name
        }
        Page::Favorites => {
            if app.view_albums.is_empty() && app.view_tracks.is_empty() {
                items.push(empty("Nessun preferito: tocca il cuore accanto a un brano per metterlo qui."));
            }
            if !app.view_albums.is_empty() {
                items.push(Item::Heading("album".into()));
                album_rows(app, &app.view_albums, &mut items);
            }
            if !app.view_tracks.is_empty() {
                items.push(Item::Heading("brani".into()));
                track_rows(app, false, &mut items);
            }
            "preferiti".into()
        }
        Page::Search => {
            if app.search.trim().chars().count() < 2 {
                items.push(empty("Scrivi almeno due lettere."));
            } else if app.view_artists.is_empty() && app.view_albums.is_empty() && app.view_tracks.is_empty() {
                items.push(empty("Nessun risultato."));
            }
            if !app.view_artists.is_empty() {
                items.push(Item::Heading("artisti".into()));
                items.extend(app.view_artists.chunks(columns(app)).map(Item::Artists));
            }
            if !app.view_albums.is_empty() {
                items.push(Item::Heading("album".into()));
                album_rows(app, &app.view_albums, &mut items);
            }
            if !app.view_tracks.is_empty() {
                items.push(Item::Heading("brani".into()));
                track_rows(app, false, &mut items);
            }
            "cerca".into()
        }
        Page::NowPlaying => {
            match app.current_track() {
                Some(track) => {
                    let id = track.album_id.as_deref().unwrap_or(&track.id);
                    let mut lines: Vec<El<'a>> = vec![
                        clipped(txt(track.name.as_str(), 34.0)),
                        txt(app.artist_of(track), 18.0).color(p().accent).into(),
                    ];
                    if let Some(album_id) = &track.album_id {
                        lines.push(
                            button(muted(track.album.clone().unwrap_or_default(), 14.0))
                                .padding(0)
                                .style(style::ghost)
                                .on_press(Msg::Go(Page::Album(album_id.clone())))
                                .into(),
                        );
                    }
                    // Format & DR badges line
                    let fmt_badge = app
                        .item_details
                        .get(&track.id)
                        .and_then(|info| info.audio_badge.clone())
                        .or_else(|| track.container_name().map(|c| c.to_uppercase()))
                        .unwrap_or_default();
                    let mut badges = row![].spacing(8).align_y(Alignment::Center);
                    if !fmt_badge.is_empty() {
                        badges = badges.push(views::tag_badge(fmt_badge));
                    }
                    if app.offline.downloads.is_downloaded(&track.id) {
                        badges = badges.push(views::tag_badge("OFFLINE"));
                    }
                    if app.config.dr_player_badge {
                        if let Some(song_dr) = app.dr.store.song_dr(&track.id) {
                            badges = badges.push(views::dr_badge(song_dr, app.config.dr_badge_style));
                        }
                        if let Some(aid) = &track.album_id {
                            if let Some(st) = app.dr.store.album_stats(library, aid) {
                                badges = badges.push(muted(format!("Album DR{}", st.dr), 12.0));
                            }
                        }
                    }
                    lines.push(badges.into());

                    let mut extras = row![
                        pill(
                            row![icon(I_INFO, 12.0), txt("Info", 13.0)].spacing(6).align_y(Alignment::Center).into(),
                            Some(Msg::Go(Page::Info(InfoTarget::Track(track.id.clone())))),
                            false,
                        ),
                        pill(
                            row![icon(I_EQ, 12.0), txt("EQ", 13.0)].spacing(6).align_y(Alignment::Center).into(),
                            Some(Msg::Go(Page::Equalizer)),
                            app.config.eq.enabled,
                        ),
                        pill(txt("Instant Mix", 13.0).into(), Some(Msg::InstantMix(track.id.clone())), false),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center);
                    if let Some(album_id) = &track.album_id {
                        extras = extras.push(pill(
                            row![icon(I_IMAGE, 12.0), txt("Copertina", 13.0)].spacing(6).align_y(Alignment::Center).into(),
                            Some(Msg::Go(Page::Cover(album_id.clone()))),
                            false,
                        ));
                    }
                    items.push(hero(cover(app, id, &track.name, 200.0), lines, extras.into()));
                    let (height, block) = lyrics_block(app);
                    items.push(Item::Heading("testi".into()));
                    items.push(Item::Custom(height, block));
                    items.push(Item::Heading("in coda".into()));
                    items.extend((0..app.queue.len()).map(Item::Queue));
                    if !app.queue.is_empty() {
                        actions = Some(pill(txt("Svuota la coda", 13.0).into(), Some(Msg::QueueClear), false).into());
                    }
                }
                None => items.push(empty("Niente in riproduzione.")),
            }
            "in riproduzione".into()
        }
        Page::Mixes => return views::mixes_page(app),
        Page::Mix(id) => return views::mix_detail_page(app, id),
        Page::Info(target) => return views::info_page(app, target),
        Page::Dr => return views::dr_page(app),
        Page::Equalizer => return views::equalizer_page(app),
        Page::Stats => return views::stats_page(app),
        Page::Downloads => return views::downloads_page(app),
        Page::ArtistMerge => return views::artist_merge_page(app),
        Page::Cover(_) => return cover_page(app),
        Page::AddTo(_) => return add_to_page(app),
        Page::Ipod => return column![header(app, "ipod".into(), None), ipod_page(app)].into(),
        Page::Settings => return column![header(app, "impostazioni".into(), None), settings_page(app)].into(),
    };
    column![header(app, title, actions), virtual_page(app, items)].into()
}

// MARK: - Playlist creates and covers

fn new_playlist_row<'a>(app: &'a App) -> El<'a> {
    let form = &app.playlist_form;
    let can_create = !form.name.trim().is_empty() && !form.busy;
    container(
        row![
            text_input("Nome della nuova playlist", &form.name)
                .on_input(Msg::PlaylistName)
                .on_submit(Msg::PlaylistCreate)
                .padding(9)
                .size(14)
                .style(style::input)
                .width(Fill),
            pill(
                row![icon(I_PLUS, 12.0), txt("Crea playlist", 13.0)].spacing(8).align_y(Alignment::Center).into(),
                can_create.then_some(Msg::PlaylistCreate),
                true,
            ),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding([0, 0])
    .width(Fill)
    .height(76)
    .align_y(Alignment::Center)
    .into()
}

fn delete_playlist_button<'a>(app: &App, id: &str) -> El<'a> {
    let confirming = app.playlist_form.confirm_delete.as_deref() == Some(id);
    let (label, msg) = if confirming {
        ("Confermi?", Msg::PlaylistDelete(id.to_string()))
    } else {
        ("Elimina", Msg::PlaylistDeleteAsk(id.to_string()))
    };
    pill(
        row![icon(I_TRASH, 12.0), txt(label, 13.0)].spacing(8).align_y(Alignment::Center).into(),
        Some(msg),
        false,
    )
}

/// "Aggiungi a playlist": the song, the playlists on the server and a new one.
fn add_to_page<'a>(app: &'a App) -> El<'a> {
    let form = &app.playlist_form;
    let Some(song) = form.add_track.as_deref() else {
        let note: El<'a> = container(muted("Nessun brano scelto.", 14.0)).padding([24.0, PAD]).into();
        return column![header(app, "aggiungi a playlist".into(), None), note].into();
    };
    let Some(track) = app.library.track(song) else {
        let note: El<'a> = container(muted("Questo brano non è più in libreria.", 14.0)).padding([24.0, PAD]).into();
        return column![header(app, "aggiungi a playlist".into(), None), note].into();
    };

    let line = row![
        cover(app, track.album_id.as_deref().unwrap_or(&track.id), track.album.as_deref().unwrap_or(&track.name), 54.0),
        column![clipped(txt(track.name.as_str(), 16.0)), clipped(muted(app.artist_of(track), 13.0))].spacing(3).width(Fill),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let can_create = !form.name.trim().is_empty() && !form.busy;
    let create = row![
        text_input("Nome della nuova playlist", &form.name)
            .on_input(Msg::PlaylistName)
            .on_submit(Msg::PlaylistCreate)
            .padding(9)
            .size(14)
            .style(style::input)
            .width(Fill),
        pill(txt("Crea", 13.0).into(), can_create.then_some(Msg::PlaylistCreate), true),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let mut list = column![].spacing(4);
    for entry in &app.library.playlists {
        let playlist = &entry.playlist;
        list = list.push(
            button(
                row![
                    container(txt(initial(&playlist.name), 15.0)).center(34).style(style::tile_box(style::tile(&playlist.name))),
                    clipped(txt(playlist.name.as_str(), 14.0)),
                    muted(playlist.child_count.map(|n| format!("{n} brani")).unwrap_or_default(), 12.0),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .padding([0, 8])
            .width(Fill)
            .height(46)
            .style(style::row)
            .on_press(Msg::PlaylistAdd(song.to_string(), playlist.id.clone())),
        );
    }
    if app.library.playlists.is_empty() {
        list = list.push(muted("Nessuna playlist sul server: creane una qui sopra.", 13.0));
    }

    let mut body = column![
        line,
        section_cover("nuova playlist", create.into()),
        section_cover("playlist esistenti", list.into()),
    ]
    .spacing(20);
    if let Some(message) = &form.message {
        body = body.push(txt(message.as_str(), 14.0).color(p().accent));
    }

    column![
        header(app, "aggiungi a playlist".into(), None),
        scrollable(container(body).padding([0.0, PAD]).width(Fill))
            .id(PAGE_SCROLL)
            .on_scroll(Msg::Scrolled)
            .style(style::scroll)
            .height(Fill)
    ]
    .into()
}

const CAND: f32 = 132.0;
const CAND_GAP: f32 = 14.0;

fn section_cover<'a>(title: &'a str, body: El<'a>) -> El<'a> {
    column![txt(title, 19.0), body].spacing(10).into()
}

fn candidate_grid<'a>(app: &'a App, list: &'a [CoverCandidate]) -> El<'a> {
    let width = app.window.width - SIDEBAR - PAD * 2.0;
    let per_row = (((width + CAND_GAP) / (CAND + CAND_GAP)).floor() as usize).max(1);
    let mut grid = column![].spacing(CAND_GAP);
    for chunk in list.chunks(per_row) {
        grid = grid.push(row(chunk.iter().map(|candidate| candidate_tile(app, candidate))).spacing(CAND_GAP));
    }
    grid.into()
}

fn candidate_tile<'a>(app: &'a App, candidate: &'a CoverCandidate) -> El<'a> {
    let url = candidate.url.clone();
    let picture: El<'a> = if app.cover.thumbs.contains(&url) {
        image(image::Handle::from_path(candidate_path(&url)))
            .width(CAND)
            .height(CAND)
            .content_fit(iced::ContentFit::Cover)
            .border_radius(8.0)
            .into()
    } else if app.cover.thumb_failed.contains(&url) {
        container(muted("senza anteprima", 11.0)).center(CAND).style(style::card).into()
    } else {
        let request = url.clone();
        let placeholder: El<'a> = container(muted(candidate.source.clone(), 11.0)).center(CAND).style(style::card).into();
        sensor(placeholder).on_show(move |_| Msg::CoverThumb(request.clone())).into()
    };
    let selected = app.cover.pending.as_ref().is_some_and(|pending| pending.url == candidate.url);
    button(
        column![
            container(picture).style(style::card_on(selected)),
            clipped(muted(candidate.line(), 11.0)),
            clipped(muted(candidate.title.clone().unwrap_or_default(), 11.0)),
        ]
        .spacing(4)
        .width(CAND),
    )
    .padding(0)
    .width(CAND)
    .style(style::ghost)
    .on_press(Msg::CoverPick(candidate.clone()))
    .into()
}

fn pending_bar<'a>(pending: &'a CoverCandidate) -> El<'a> {
    container(
        row![
            icon(I_CHECK, 14.0).color(p().accent),
            txt("Usare questa copertina?", 14.0),
            muted(pending.line(), 12.0),
            space().width(Fill),
            pill(txt("Usa", 13.0).into(), Some(Msg::CoverApply), true),
            pill(txt("Annulla", 13.0).into(), Some(Msg::CoverUnpick), false),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    )
    .padding(12)
    .width(Fill)
    .style(style::card)
    .into()
}

/// "Cambia copertina": the server's own suggestions, iTunes and Deezer, or a file.
fn cover_page<'a>(app: &'a App) -> El<'a> {
    let state = &app.cover;
    let album = app.library.album(&state.album);
    let name = album.map(|a| a.name.clone()).unwrap_or_else(|| "copertina".into());
    let artist = album.and_then(|a| a.album_artist.clone()).unwrap_or_default();

    let head = row![
        cover(app, &state.album, &name, 120.0),
        column![
            clipped(txt(name, 28.0)),
            clipped(txt(artist, 16.0).color(p().muted)),
            muted("La copertina si cambia sul server: la vedono tutti i client.", 13.0).wrapping(text::Wrapping::Word),
        ]
        .spacing(5)
        .width(Fill),
    ]
    .spacing(20)
    .align_y(Alignment::End);

    let mut body = column![head].spacing(18);
    if let Some(error) = &state.error {
        body = body.push(txt(error.as_str(), 14.0).color(p().danger).wrapping(text::Wrapping::Word));
    }

    match state.can_edit {
        None => body = body.push(muted("Controllo se puoi cambiare le copertine…", 14.0)),
        Some(false) => body = body.push(
            container(
                muted("Solo gli amministratori di Jellyfin possono cambiare le copertine: il tuo utente non lo è.", 14.0)
                    .wrapping(text::Wrapping::Word),
            )
            .padding(16)
            .width(Fill)
            .style(style::card),
        ),
        Some(true) => {
            if let Some(message) = &state.message {
                body = body.push(txt(message.as_str(), 14.0).color(p().accent));
            }
            if state.busy {
                body = body.push(muted("Salvo la copertina sul server…", 14.0));
            }
            if let Some(pending) = &state.pending {
                body = body.push(pending_bar(pending));
            }

            let server: El<'a> = if state.loading_server {
                muted("Chiedo le proposte al server…", 14.0).into()
            } else if state.server.is_empty() {
                muted("Nessuna proposta dai provider di Jellyfin.", 14.0).into()
            } else {
                candidate_grid(app, &state.server)
            };
            body = body.push(section_cover("dal server", server));

            let search = row![
                text_input("Artista e album", &state.query)
                    .on_input(Msg::CoverQuery)
                    .on_submit(Msg::CoverSearch)
                    .padding(9)
                    .size(14)
                    .style(style::input)
                    .width(Fill),
                pill(txt("Cerca", 13.0).into(), Some(Msg::CoverSearch), true),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            let found: El<'a> = if state.searching {
                muted("Cerco nei negozi…", 14.0).into()
            } else if state.store.is_empty() {
                muted("Nessun risultato: prova con artista e album.", 14.0).into()
            } else {
                candidate_grid(app, &state.store)
            };
            body = body.push(section_cover("iTunes e Deezer", column![search, found].spacing(14).into()));

            let file = row![
                text_input("Percorso di un'immagine (JPEG, PNG, WebP) o un link", &state.file)
                    .on_input(Msg::CoverFile)
                    .on_submit(Msg::CoverUpload)
                    .padding(9)
                    .size(14)
                    .style(style::input)
                    .width(Fill),
                pill(txt("Scegli file…", 13.0).into(), Some(Msg::CoverBrowse), false),
                pill(txt("Carica", 13.0).into(), Some(Msg::CoverUpload), true),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            body = body.push(section_cover("da un file o un link", file.into()));
        }
    }

    column![
        header(app, "copertina".into(), None),
        scrollable(container(body).padding([0.0, PAD]).width(Fill))
            .id(PAGE_SCROLL)
            .on_scroll(Msg::Scrolled)
            .style(style::scroll)
            .height(Fill)
    ]
    .into()
}

// MARK: - iPod

pub(crate) fn section<'a>(title: &'a str, body: El<'a>) -> El<'a> {
    column![txt(title, 22.0), container(body).padding(18).width(Fill).style(style::card)].spacing(10).into()
}

fn stats_text(stats: Option<&sync::Stats>) -> String {
    match stats {
        Some(s) if s.tracks > 0 => format!("{} brani · ~{}", s.tracks, ipod::size_text(s.bytes)),
        Some(_) => "0 brani".into(),
        None => "…".into(),
    }
}

fn ipod_page<'a>(app: &'a App) -> El<'a> {
    let state = &app.ipod;
    let selection = &state.selection;
    let msg = |m: IpodMsg| Msg::Ipod(m);
    let idle = !state.running && !state.busy;

    // The device.
    let device: El<'a> = match &state.volume {
        Some(volume) => {
            let used = volume.total.saturating_sub(volume.free);
            let on_device = match state.on_device {
                Some((count, bytes)) => format!("Messi da Ampfin: {count} brani ({})", ipod::size_text(bytes)),
                None => "Nessun brano messo da Ampfin.".into(),
            };
            column![
                row![
                    txt(volume.name.as_str(), 20.0),
                    muted(format!("Rockbox · {}", volume.root.display()), 13.0),
                    space().width(Fill),
                    pill(txt("Espelli", 14.0).into(), idle.then_some(msg(IpodMsg::Eject)), false)
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                progress_bar(0.0..=volume.total.max(1) as f32, used as f32).girth(8),
                row![
                    muted(format!("Liberi {} di {}", ipod::size_text(volume.free as i64), ipod::size_text(volume.total as i64)), 13.0),
                    space().width(Fill),
                    muted(on_device, 13.0)
                ],
            ]
            .spacing(10)
            .into()
        }
        None => muted("Nessun iPod collegato. Collega un iPod con Rockbox: compare qui da solo.", 15.0).into(),
    };

    // How.
    let options = column![
        row![
            txt("Formato dei file senza perdita", 15.0),
            space().width(Fill),
            pick_list(&Format::ALL[..], Some(selection.format), move |f| msg(IpodMsg::Format(f))).text_size(14)
        ]
        .align_y(Alignment::Center),
        muted(
            format!("mp3, m4a, ogg e opus si copiano sempre come sono. Encoder AAC: {}.", ipod::convert::encoder_name()),
            12.0
        ),
        toggler(selection.remove_unselected)
            .label("Togli dall'iPod i brani non più selezionati")
            .text_size(15)
            .on_toggle_maybe(idle.then_some(move |on| msg(IpodMsg::RemoveUnselected(on)))),
        muted(
            "Riguarda solo i brani messi da Ampfin (anche dal Mac). La tua musica in /Musica non viene mai toccata.",
            12.0
        ),
    ]
    .spacing(10);

    // Automatic sources.
    let mut sources = column![].spacing(12);
    for source in Source::ALL {
        let mut line = row![
            toggler(selection.is_on(source)).on_toggle(move |on| msg(IpodMsg::SourceOn(source, on))),
            column![txt(source.title(), 15.0), muted(source.detail(), 12.0)].spacing(2).width(Fill),
        ]
        .spacing(14)
        .align_y(Alignment::Center);
        if !source.count_choices().is_empty() {
            line = line.push(
                pick_list(source.count_choices(), Some(selection.count(source)), move |c| msg(IpodMsg::SourceCount(source, c))).text_size(14),
            );
        }
        line = line.push(container(muted(stats_text(state.stats.get(&source.stats_key())), 13.0)).width(150).align_x(Alignment::End));
        sources = sources.push(line);
    }

    // The manual selection.
    let mut entries = column![].spacing(2);
    if selection.entries.is_empty() {
        entries = entries.push(muted("Niente di scelto. Usa il pulsante «iPod» nelle pagine di album, artisti e playlist.", 14.0));
    }
    for (index, entry) in selection.entries.iter().enumerate() {
        entries = entries.push(
            row![
                container(muted(entry.kind.label(), 12.0)).width(64),
                clipped(txt(entry.name.as_str(), 14.0)),
                match &entry.owner {
                    Some(owner) => muted(owner.as_str(), 12.0),
                    None => muted("", 12.0),
                },
                muted(stats_text(state.stats.get(&entry.key())), 13.0),
                button(icon(I_CLOSE, 12.0)).padding(6).style(style::ghost).on_press_maybe(idle.then_some(msg(IpodMsg::RemoveEntry(index)))),
            ]
            .spacing(12)
            .height(34)
            .align_y(Alignment::Center),
        );
    }
    let chosen = column![
        entries,
        row![
            muted(format!("In tutto: {}", stats_text(Some(&state.total))), 13.0),
            space().width(Fill),
            pill(
                txt("Importa gli album già sull'iPod", 13.0).into(),
                (idle && state.on_device.is_some()).then_some(msg(IpodMsg::Import)),
                false
            )
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(14);

    // Running it.
    let mut run = column![].spacing(12);
    if let Some(progress) = &state.progress {
        let phase = match progress.phase {
            sync::Phase::Preparing => "Leggo la libreria e preparo…".to_string(),
            sync::Phase::Removing => format!("Tolgo i brani non più selezionati: {} di {}", progress.done, progress.total),
            sync::Phase::Copying => format!("Copio: {} di {} ({})", progress.done, progress.total, ipod::size_text(progress.bytes)),
            sync::Phase::Playlists => "Scrivo le playlist…".to_string(),
        };
        run = run.push(txt(phase, 15.0));
        run = run.push(progress_bar(0.0..=progress.total.max(1) as f32, progress.done as f32).girth(8));
        if let Some(title) = &progress.current_title {
            run = run.push(clipped(muted(title.as_str(), 13.0)));
        }
        run = run.push(pill(txt("Annulla", 14.0).into(), Some(msg(IpodMsg::Cancel)), false));
    } else {
        if let Some(plan) = &state.plan {
            let mut parts = vec![format!("{} da copiare (~{})", plan.add, ipod::size_text(plan.add_bytes))];
            if plan.rename > 0 {
                parts.push(format!("{} da rinominare", plan.rename));
            }
            parts.push(format!("{} da togliere", plan.remove));
            parts.push(format!("{} già a posto", plan.unchanged));
            if plan.kept > 0 {
                parts.push(format!("{} non selezionati restano sull'iPod", plan.kept));
            }
            run = run.push(txt(format!("{} brani selezionati: {}.", plan.selected, parts.join(", ")), 15.0).wrapping(text::Wrapping::Word));
            if let Some(volume) = &state.volume {
                if plan.extra_bytes + 16 * 1024 * 1024 > volume.free as i64 {
                    run = run.push(txt("Non c'è abbastanza spazio sull'iPod.", 14.0).color(p().danger));
                }
            }
        }
        let ready = idle && state.volume.is_some();
        run = run.push(
            row![
                pill(txt(if state.busy { "Un attimo…" } else { "Anteprima" }, 14.0).into(), ready.then_some(msg(IpodMsg::Preview)), false),
                pill(txt("Sincronizza", 14.0).into(), ready.then_some(msg(IpodMsg::Sync)), true),
            ]
            .spacing(10),
        );
    }
    if let Some(message) = &state.message {
        run = run.push(txt(message.as_str(), 14.0).wrapping(text::Wrapping::Word));
    }
    if let Some(summary) = &state.summary {
        if let Some(reason) = &summary.stop_reason {
            run = run.push(txt(reason.as_str(), 14.0).color(p().danger).wrapping(text::Wrapping::Word));
        }
        run = run.push(txt(
            format!(
                "Ultima sincronizzazione: {} aggiunti, {} rinominati, {} tolti, {} già a posto.",
                summary.added, summary.renamed, summary.removed, summary.skipped
            ),
            14.0,
        ));
        for error in summary.errors.iter().take(40) {
            run = run.push(muted(error.as_str(), 12.0).wrapping(text::Wrapping::Word));
        }
        if summary.errors.len() > 40 {
            run = run.push(muted(format!("… e altri {} avvisi", summary.errors.len() - 40), 12.0));
        }
    }

    let content = column![
        container(device).padding(18).width(Fill).style(style::card),
        section("sincronizza", run.into()),
        views::ipod_check_section(app),
        section("automatici", sources.into()),
        section("scelti a mano", chosen.into()),
        section("opzioni", options.into()),
        space().height(24),
    ]
    .spacing(24)
    .max_width(860);
    scrollable(container(content).padding([8.0, PAD]).width(Fill))
        .id(PAGE_SCROLL)
        .on_scroll(Msg::Scrolled)
        .style(style::scroll)
        .height(Fill)
        .into()
}

// MARK: - Settings and login

fn settings_page<'a>(app: &'a App) -> El<'a> {
    let library = &app.library;
    let account = column![
        row![
            column![txt(app.config.username.as_str(), 18.0), muted(app.config.server_url.as_str(), 13.0)].spacing(2).width(Fill),
            pill(txt("Esci", 14.0).into(), Some(Msg::Logout), false)
        ]
        .align_y(Alignment::Center),
    ];
    // The other Jellyfin users: their hearts and playlists end up on the iPod too.
    let users_cfg = app.config.all_accounts();
    let mut others = column![].spacing(10);
    let mut have_others = false;
    for other in &users_cfg {
        if other.username == app.config.username {
            continue;
        }
        have_others = true;
        let username = other.username.clone();
        others = others.push(
            row![
                column![txt(other.username.clone(), 16.0), muted("preferiti e playlist arrivano anche da questo utente", 12.0)]
                    .spacing(2)
                    .width(Fill),
                pill(txt("Togli", 13.0).into(), Some(Msg::AccountRemove(username)), false),
            ]
            .align_y(Alignment::Center),
        );
    }
    if !have_others {
        others = others.push(muted(
            "Nessun altro utente. Aggiungine uno per portare sull'iPod anche i suoi preferiti e le sue playlist.",
            13.0,
        ));
    }
    let form = row![
        text_input("Altro utente", &app.account_user)
            .on_input(Msg::AccountUser)
            .on_submit(Msg::AccountSubmit)
            .padding(10)
            .size(14)
            .style(style::input)
            .width(220),
        text_input("Password", &app.account_password)
            .on_input(Msg::AccountPassword)
            .on_submit(Msg::AccountSubmit)
            .secure(true)
            .padding(10)
            .size(14)
            .style(style::input)
            .width(220),
        pill(
            txt(if app.account_busy { "Accedo…" } else { "Aggiungi" }, 14.0).into(),
            (!app.account_busy).then_some(Msg::AccountSubmit),
            false
        ),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let mut others = column![others, form].spacing(14);
    if let Some(error) = &app.account_error {
        others = others.push(muted(error.as_str(), 13.0).color(p().danger));
    }
    if let Some(message) = &app.account_message {
        others = others.push(muted(message.as_str(), 13.0));
    }
    let mut libraries = column![].spacing(10);
    if app.libraries.is_empty() {
        libraries = libraries.push(muted("Leggo le librerie…", 14.0));
    }
    for view in &app.libraries {
        let id = view.id.clone();
        libraries = libraries.push(
            toggler(!app.config.disabled_libraries.contains(&view.id))
                .label(view.name.as_str())
                .text_size(15)
                .on_toggle(move |on| Msg::LibraryOn(id.clone(), on)),
        );
    }
    let audio_opts = column![
        row![
            txt("Qualità streaming", 15.0),
            space().width(Fill),
            pick_list(&StreamQuality::ALL[..], Some(app.config.quality), Msg::SetQuality).text_size(14),
        ]
        .align_y(Alignment::Center),
        muted(
            "Originale usa Direct Play; le altre opzioni richiedono transcodifica al server Jellyfin.",
            12.0,
        ),
        row![
            txt("Equalizzatore 10 bande", 15.0),
            space().width(Fill),
            muted(
                if app.config.eq.enabled {
                    format!("Attivo · {}", app.config.eq.preset.label())
                } else {
                    "Spento".into()
                },
                13.0,
            ),
            pill(txt("Apri EQ", 13.0).into(), Some(Msg::Go(Page::Equalizer)), false),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    ]
    .spacing(12);

    let look_opts = column![
        toggler(app.config.album_color_bg)
            .label("Sfondo tinto dai colori della copertina (In riproduzione e Album)")
            .text_size(14)
            .on_toggle(Msg::SetAlbumColorBg),
        toggler(app.config.notifications)
            .label("Notifiche desktop al cambio brano")
            .text_size(14)
            .on_toggle(Msg::SetNotifications),
        toggler(app.config.dr_player_badge)
            .label("Mostra badge Dynamic Range nel player")
            .text_size(14)
            .on_toggle(Msg::SetDrPlayerBadge),
        row![
            txt("Stile badge DR", 14.0),
            space().width(Fill),
            pick_list(&DrBadgeStyle::ALL[..], Some(app.config.dr_badge_style), Msg::SetDrBadgeStyle).text_size(13),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(10);

    let counts = column![
        txt(
            format!(
                "{} brani, {} album, {} artisti ({} voci sul server)",
                library.tracks.len(),
                library.albums.len(),
                library.artists().len(),
                library.raw_artists.len()
            ),
            15.0
        ),
        muted(
            format!(
                "{} preferiti (cuori di tutti gli utenti), {} playlist (di {} utenti)",
                library.favorites.tracks.len() + library.favorites.albums.len(),
                library.playlists.len(),
                users_cfg.len()
            ),
            13.0
        ),
        muted(
            "Unione degli artisti e preferiti arrivano dal backup dell'app su iPhone e Mac, a ogni aggiornamento.",
            12.0
        ),
        row![
            pill(txt(if app.loading { "Aggiorno…" } else { "Aggiorna la libreria" }, 14.0).into(), (!app.loading).then_some(Msg::Refresh), false),
            pill(txt("Gestisci unione artisti", 14.0).into(), Some(Msg::Go(Page::ArtistMerge)), false),
            pill(txt("Offline e cache", 14.0).into(), Some(Msg::Go(Page::Downloads)), false),
        ]
        .spacing(10),
    ]
    .spacing(10);
    let content = column![
        section("audio e qualità", audio_opts.into()),
        section("aspetto e player", look_opts.into()),
        section("account", account.into()),
        section("altri utenti", others.into()),
        section("librerie musicali", libraries.into()),
        section("libreria", counts.into()),
        space().height(24),
    ]
    .spacing(24)
    .max_width(860);
    scrollable(container(content).padding([8.0, PAD]).width(Fill)).id(PAGE_SCROLL).style(style::scroll).height(Fill).into()
}

fn login<'a>(app: &'a App) -> El<'a> {
    let form = &app.login;
    let field = |placeholder: &'a str, value: &'a str, on: fn(String) -> Msg, secret: bool| {
        text_input(placeholder, value).on_input(on).on_submit(Msg::LoginSubmit).secure(secret).padding(11).size(15).style(style::input)
    };
    let mut card = column![
        txt("ampfin", 44.0),
        muted("Accedi al tuo server Jellyfin", 14.0),
        space().height(8),
        field("Server (http://…:8096)", &form.server, Msg::LoginServer, false),
        field("Utente", &form.user, Msg::LoginUser, false),
        field("Password", &form.password, Msg::LoginPassword, true),
        button(container(txt(if form.busy { "Accedo…" } else { "Accedi" }, 15.0)).center_x(Fill))
            .padding(11)
            .width(Fill)
            .style(style::primary)
            .on_press_maybe((!form.busy).then_some(Msg::LoginSubmit)),
    ]
    .spacing(12)
    .width(380);
    if let Some(error) = &form.error {
        card = card.push(txt(error.as_str(), 14.0).color(p().danger).wrapping(text::Wrapping::Word));
    }
    container(card).center(Fill).into()
}

// MARK: - Frame

fn sidebar<'a>(app: &'a App) -> El<'a> {
    let entry = |label: &'a str, page: Page| -> El<'a> {
        let selected = app.page == page;
        button(txt(label, 15.0).color(if selected { p().accent } else { p().text }))
            .padding([7, 14])
            .width(Fill)
            .style(style::nav(selected))
            .on_press(Msg::Go(page))
            .into()
    };
    let ipod_label = if app.ipod.running {
        "iPod · copia…"
    } else if app.ipod.volume.is_some() {
        "iPod · collegato"
    } else {
        "iPod"
    };
    let eq_label = if app.config.eq.enabled { "Equalizzatore · ON" } else { "Equalizzatore" };
    let nav_items = column![
        entry("Home", Page::Home),
        entry("Mix", Page::Mixes),
        entry("Artisti", Page::Artists),
        entry("Album", Page::Albums),
        entry("Brani", Page::Tracks),
        entry("Generi", Page::Genres),
        entry("Playlist", Page::Playlists),
        entry("Preferiti", Page::Favorites),
        space().height(8),
        entry("Classifica DR", Page::Dr),
        entry("Statistiche", Page::Stats),
        entry("Offline / Cache", Page::Downloads),
        entry(eq_label, Page::Equalizer),
    ]
    .spacing(2);
    container(
        column![
            container(txt("ampfin", 30.0)).padding(iced::Padding { top: 6.0, right: 0.0, bottom: 10.0, left: 14.0 }),
            text_input("Cerca", &app.search).on_input(Msg::Search).padding(9).size(14).style(style::input),
            space().height(8),
            scrollable(nav_items).style(style::scroll).height(Fill),
            space().height(6),
            entry(ipod_label, Page::Ipod),
            entry("Impostazioni", Page::Settings),
        ]
        .spacing(2),
    )
    .padding(12)
    .width(SIDEBAR)
    .height(Fill)
    .style(style::panel)
    .into()
}

fn player_bar<'a>(app: &'a App) -> El<'a> {
    let track = app.current_track();
    let control = |glyph: char, size: f32, msg: Msg| {
        button(container(icon(glyph, size)).center(28))
            .padding(6)
            .style(style::ghost)
            .on_press_maybe(track.map(|_| msg))
    };
    let info: El<'a> = match track {
        Some(track) => {
            let id = track.album_id.as_deref().unwrap_or(&track.id);
            button(
                row![
                    cover(app, id, &track.name, 54.0),
                    column![clipped(txt(track.name.as_str(), 15.0)), clipped(muted(app.artist_of(track), 13.0))].spacing(3).width(Fill)
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .padding(0)
            .width(250)
            .style(style::ghost)
            .on_press(Msg::Go(Page::NowPlaying))
            .into()
        }
        None => container(muted("Niente in riproduzione", 14.0)).width(250).into(),
    };
    let duration = track.map(|t| t.duration()).unwrap_or(0.0);
    let position = app.seeking.unwrap_or(app.position).min(duration.max(0.0));
    let seek: El<'a> = if duration > 0.0 {
        slider(0.0..=duration, position, Msg::SeekDrag).on_release(Msg::SeekCommit).step(1.0).into()
    } else {
        space().width(Fill).into()
    };
    let mut bar = row![
        info,
        row![
            control(I_PREV, 16.0, Msg::Previous),
            control(if app.playing { I_PAUSE } else { I_PLAY }, 22.0, Msg::PlayPause),
            control(I_NEXT, 16.0, Msg::Next),
        ]
        .align_y(Alignment::Center),
        container(muted(duration_text(position), 12.0)).width(44).align_x(Alignment::End),
        seek,
        container(muted(duration_text(duration), 12.0)).width(44),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    if app.config.dr_player_badge {
        if let Some(dr_val) = track.and_then(|t| app.dr.store.song_dr(&t.id)) {
            bar = bar.push(views::dr_badge(dr_val, app.config.dr_badge_style));
        }
    }
    bar = bar
        .push(button(icon(I_EQ, 14.0)).padding(8).style(style::ghost_on(app.config.eq.enabled)).on_press(Msg::Go(Page::Equalizer)))
        .push(button(icon(I_SHUFFLE, 15.0)).padding(8).style(style::ghost_on(app.shuffle)).on_press(Msg::ToggleShuffle))
        .push(button(icon(I_REPEAT, 15.0)).padding(8).style(style::ghost_on(app.repeat)).on_press(Msg::ToggleRepeat))
        .push(icon(I_VOLUME, 15.0).color(p().muted))
        .push(slider(0.0..=1.0, app.config.volume, Msg::Volume).step(0.02).width(90));
    container(bar).padding([0, 18]).height(84).width(Fill).align_y(Alignment::Center).style(style::panel).into()
}

pub fn view(app: &App) -> El<'_> {
    if !app.logged_in() {
        return login(app);
    }
    let page_box = container(page(app)).width(Fill).height(Fill).style(style::tinted_bg(app.active_bg_tint()));
    let mut main = column![row![sidebar(app), page_box].height(Fill)];
    if let Some(error) = &app.error {
        main = main.push(
            container(
                row![
                    clipped(txt(error.as_str(), 14.0).color(p().danger)),
                    button(icon(I_CLOSE, 12.0)).padding(6).style(style::ghost).on_press(Msg::DismissError)
                ]
                .align_y(Alignment::Center),
            )
            .padding([6, 18])
            .width(Fill)
            .style(style::card),
        );
    }
    main.push(player_bar(app)).into()
}
