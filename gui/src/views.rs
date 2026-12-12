//! Feature screens ported from Ampfin iOS/Mac:
//! DR Ranking & Album Compare, 10-band Equalizer, Listening Stats & Profile,
//! Daily Mixes, Offline Downloads & Smart Cache, Manual Artist Merge, Item Info,
//! and iPod Library Check.

use crate::style::{self, p};
use crate::ui::{
    clipped, cover, duration_text, header, icon, initial, muted, pill, play_buttons, section, song_row, txt, El,
    I_CHECK, I_CLOSE, I_DOWNLOAD, I_EQ, I_INFO, I_PLAY, I_PLUS, I_SHUFFLE, I_TRASH, PAD,
};
use crate::{App, DrTab, InfoTarget, IpodMsg, Msg, Page, PAGE_SCROLL};
use ampfin_core::dr::{self, DrBadgeStyle};
use ampfin_core::eq::{EqPreset, BAND_LABELS};
use ampfin_core::ipod;
use ampfin_core::stats::{ScrobbleCount, ScrobblePeriod};
use iced::widget::{
    button, column, container, image, pick_list, progress_bar, row, scrollable, space, text, text_input,
    toggler, vertical_slider,
};
use iced::{Alignment, Color, Length::Fill};

// MARK: - DR Badge Helper

pub fn dr_badge<'a>(dr_val: i32, badge_style: DrBadgeStyle) -> El<'a> {
    let (bg, fg) = match badge_style {
        DrBadgeStyle::Colorata => {
            let (r, g, b) = dr::dr_color_rgb(dr_val as f64);
            let bg = Color { r, g, b, a: 1.0 };
            (bg, style::on(bg))
        }
        DrBadgeStyle::Bianca => (Color::WHITE, Color::BLACK),
        DrBadgeStyle::Nera => (Color::BLACK, Color::WHITE),
    };
    container(txt(format!("DR{dr_val}"), 12.0).color(fg))
        .padding([3, 7])
        .style(style::badge(bg, fg))
        .into()
}

pub fn tag_badge<'a>(label: impl text::IntoFragment<'a>) -> El<'a> {
    let pal = p();
    container(txt(label, 12.0).color(pal.text))
        .padding([3, 8])
        .style(style::badge(pal.selected, pal.text))
        .into()
}

// MARK: - Item Info Page (`ItemInfoSheet.swift`)

pub fn info_page<'a>(app: &'a App, target: &'a InfoTarget) -> El<'a> {
    let (id, is_album) = match target {
        InfoTarget::Track(id) => (id.as_str(), false),
        InfoTarget::Album(id) => (id.as_str(), true),
    };

    let mut body = column![].spacing(18).max_width(860);

    // Header summary card + action buttons
    if is_album {
        if let Some(album) = app.library.album(id) {
            let mut action_row = row![
                pill(txt("Misura DR album", 13.0).into(), (!app.dr.running).then_some(Msg::DrMeasureAlbum(id.to_string())), false),
                pill(txt("Instant Mix", 13.0).into(), Some(Msg::InstantMix(id.to_string())), false),
                pill(
                    row![icon(I_DOWNLOAD, 12.0), txt("Scarica album", 13.0)].spacing(6).align_y(Alignment::Center).into(),
                    Some(Msg::DownloadAlbum(id.to_string())),
                    false,
                ),
            ]
            .spacing(10);
            if let Some(st) = app.dr.store.album_stats(&app.library, id) {
                action_row = action_row.push(dr_badge(st.dr, app.config.dr_badge_style));
                action_row = action_row.push(muted(
                    format!("min DR{} · max DR{} ({}/{})", st.min_dr, st.max_dr, st.measured, st.total),
                    13.0,
                ));
            }
            let head = row![
                cover(app, id, &album.name, 110.0),
                column![
                    clipped(txt(album.name.as_str(), 26.0)),
                    clipped(muted(album.album_artist.as_deref().unwrap_or(""), 15.0)),
                    space().height(6),
                    action_row,
                ]
                .spacing(4)
                .width(Fill),
            ]
            .spacing(18)
            .align_y(Alignment::Center);
            body = body.push(container(head).padding(16).width(Fill).style(style::card));
        }
    } else if let Some(track) = app.library.track(id) {
        let cid = track.album_id.as_deref().unwrap_or(&track.id);
        let downloaded = app.offline.downloads.is_downloaded(id);
        let mut action_row = row![
            pill(txt("Misura DR", 13.0).into(), (!app.dr.running).then_some(Msg::DrMeasureTrack(id.to_string())), false),
            pill(txt("Instant Mix", 13.0).into(), Some(Msg::InstantMix(id.to_string())), false),
            pill(
                row![icon(if downloaded { I_CHECK } else { I_DOWNLOAD }, 12.0), txt(if downloaded { "Scaricato" } else { "Scarica" }, 13.0)]
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .into(),
                if downloaded { Some(Msg::RemoveDownload(id.to_string())) } else { Some(Msg::DownloadTrack(id.to_string())) },
                downloaded,
            ),
        ]
        .spacing(10);
        if let Some(val) = app.dr.store.song_dr(id) {
            action_row = action_row.push(dr_badge(val, app.config.dr_badge_style));
            if let Some(exact) = app.dr.store.get(id).map(|r| r.value) {
                action_row = action_row.push(muted(format!("{exact:.2} dB"), 13.0));
            }
        }
        let head = row![
            cover(app, cid, &track.name, 110.0),
            column![
                clipped(txt(track.name.as_str(), 26.0)),
                clipped(muted(app.artist_of(track), 15.0)),
                space().height(6),
                action_row,
            ]
            .spacing(4)
            .width(Fill),
        ]
        .spacing(18)
        .align_y(Alignment::Center);
        body = body.push(container(head).padding(16).width(Fill).style(style::card));
    }

    if let Some(info) = app.item_details.get(id) {
        for sec in &info.sections {
            let mut rows = column![].spacing(8);
            for (k, v) in &sec.rows {
                rows = rows.push(
                    row![
                        container(muted(k.as_str(), 14.0)).width(180),
                        txt(v.as_str(), 14.0).wrapping(text::Wrapping::Word).width(Fill),
                    ]
                    .spacing(12),
                );
            }
            body = body.push(section(&sec.title, rows.into()));
        }
    } else if app.info_loading {
        body = body.push(muted("Carico le informazioni dal server…", 15.0));
    } else {
        body = body.push(muted("Nessuna informazione dettagliata disponibile.", 15.0));
    }

    body = body.push(space().height(24));
    column![
        header(app, if is_album { "info album" } else { "info brano" }.into(), None),
        scrollable(container(body).padding([8.0, PAD]).width(Fill))
            .id(PAGE_SCROLL)
            .on_scroll(Msg::Scrolled)
            .style(style::scroll)
            .height(Fill),
    ]
    .into()
}

// MARK: - DR Ranking & Album Compare (`DRRankingView.swift` + `DRAlbumCompareView.swift`)

pub fn dr_page<'a>(app: &'a App) -> El<'a> {
    let state = &app.dr;
    let total_tracks = app.library.tracks.len();
    let measured = app.library.tracks.iter().filter(|t| state.store.song_dr(&t.id).is_some()).count();
    let mean_dr = if measured > 0 {
        let sum: f64 = app.library.tracks.iter().filter_map(|t| state.store.get(&t.id).map(|r| r.value)).sum();
        Some(sum / measured as f64)
    } else {
        None
    };

    // Toolbar actions
    let mut toolbar = row![].spacing(8).align_y(Alignment::Center);
    if state.running {
        toolbar = toolbar.push(pill(txt("Ferma", 13.0).into(), Some(Msg::DrCancel), false));
    } else {
        toolbar = toolbar.push(pill(
            txt("Misura libreria", 13.0).into(),
            (total_tracks > 0).then_some(Msg::DrMeasureLibrary),
            true,
        ));
    }
    toolbar = toolbar
        .push(pill(
            txt(if state.syncing { "Sincronizzo…" } else { "Sincronizza" }, 13.0).into(),
            (!state.syncing).then_some(Msg::DrSync),
            false,
        ))
        .push(pill(txt("Importa…", 13.0).into(), Some(Msg::DrImportBrowse), false))
        .push(pill(txt("Esporta JSON…", 13.0).into(), (!state.store.results.is_empty()).then_some(Msg::DrExportBrowse), false));

    let mut body = column![].spacing(18);

    // Summary card
    let mut summary_col = column![
        row![
            column![
                txt(format!("{measured} / {total_tracks} brani misurati"), 20.0),
                muted(
                    match mean_dr {
                        Some(m) => format!("Media libreria: DR{} ({m:.1} dB) · compatibile con Ampfin iOS/Mac", m.round() as i32),
                        None => "Misura il Dynamic Range (TT DR) dei tuoi brani o sincronizza dal server Jellyfin.".into(),
                    },
                    13.0,
                ),
            ]
            .spacing(4)
            .width(Fill),
            toolbar,
        ]
        .spacing(12)
        .align_y(Alignment::Center),
    ]
    .spacing(10);

    if state.running {
        summary_col = summary_col.push(progress_bar(0.0..=state.total.max(1) as f32, state.done as f32).girth(8));
        summary_col = summary_col.push(muted(
            format!(
                "Analisi {} di {}: {}",
                state.done,
                state.total,
                state.current.as_deref().unwrap_or("…")
            ),
            13.0,
        ));
    }
    if let Some(msg) = &state.message {
        summary_col = summary_col.push(txt(msg.as_str(), 13.0).color(p().accent).wrapping(text::Wrapping::Word));
    }
    body = body.push(container(summary_col).padding(18).width(Fill).style(style::card));

    // Tabs + Search
    let tab_btn = |label: &'a str, tab: DrTab| -> El<'a> {
        button(txt(label, 14.0).color(if state.tab == tab { p().accent } else { p().text }))
            .padding([7, 14])
            .style(style::nav(state.tab == tab))
            .on_press(Msg::DrTab(tab))
            .into()
    };
    body = body.push(
        row![
            tab_btn("Album", DrTab::Albums),
            tab_btn("Brani", DrTab::Songs),
            tab_btn("Confronta album", DrTab::Compare),
            space().width(Fill),
            text_input("Filtra per titolo o artista…", &state.search)
                .on_input(Msg::DrSearch)
                .padding(8)
                .size(14)
                .style(style::input)
                .width(260),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    );

    let q = state.search.trim().to_lowercase();

    match state.tab {
        DrTab::Albums => {
            let rows = state.store.album_ranking(&app.library);
            let mut list = column![].spacing(4);
            let mut shown = 0usize;
            for r in rows {
                if !q.is_empty() && !r.name.to_lowercase().contains(&q) && !r.artist.to_lowercase().contains(&q) {
                    continue;
                }
                if shown >= 150 {
                    list = list.push(muted("Usa la ricerca sopra per filtrare ulteriori album.", 13.0));
                    break;
                }
                shown += 1;
                let badge: El<'a> = if let Some(st) = &r.stats {
                    dr_badge(st.dr, app.config.dr_badge_style)
                } else {
                    tag_badge("—")
                };
                let detail = match &r.stats {
                    Some(st) => format!("DR{}–DR{} · {}/{} brani", st.min_dr, st.max_dr, st.measured, st.total),
                    None => "non misurato".into(),
                };
                let aid = r.album_id.clone();
                let line = row![
                    cover(app, &aid, &r.name, 42.0),
                    column![
                        clipped(txt(r.name, 15.0)),
                        clipped(muted(
                            match r.year {
                                Some(y) => format!("{} · {y}", r.artist),
                                None => r.artist,
                            },
                            12.0,
                        )),
                    ]
                    .spacing(2)
                    .width(Fill),
                    muted(detail, 12.0),
                    badge,
                    button(txt("A", 12.0))
                        .padding([4, 8])
                        .style(style::nav(state.compare_a.as_deref() == Some(aid.as_str())))
                        .on_press(Msg::DrCompareSetA(aid.clone())),
                    button(txt("B", 12.0))
                        .padding([4, 8])
                        .style(style::nav(state.compare_b.as_deref() == Some(aid.as_str())))
                        .on_press(Msg::DrCompareSetB(aid.clone())),
                ]
                .spacing(10)
                .align_y(Alignment::Center);
                list = list.push(
                    button(line)
                        .padding([6, 10])
                        .width(Fill)
                        .style(style::row)
                        .on_press(Msg::Go(Page::Album(aid))),
                );
            }
            if shown == 0 {
                list = list.push(muted("Nessun album trovato.", 14.0));
            }
            body = body.push(list);
        }
        DrTab::Songs => {
            let rows = state.store.song_ranking(&app.library);
            let mut list = column![].spacing(4);
            let mut shown = 0usize;
            for r in rows {
                if !q.is_empty()
                    && !r.title.to_lowercase().contains(&q)
                    && !r.artist.to_lowercase().contains(&q)
                    && !r.album.to_lowercase().contains(&q)
                {
                    continue;
                }
                if shown >= 150 {
                    list = list.push(muted("Mostrati i primi 150 brani. Usa la ricerca sopra per filtrare.", 13.0));
                    break;
                }
                shown += 1;
                let badge: El<'a> = match r.value {
                    Some(_) => dr_badge(r.dr, app.config.dr_badge_style),
                    None => tag_badge("—"),
                };
                let exact_str = r.value.map(|v| format!("{v:.1} dB")).unwrap_or_else(|| "—".into());
                let tid = r.track_id.clone();
                let cid = r.album_id.clone().unwrap_or_else(|| tid.clone());
                let play_track = app.library.track(&tid).cloned();
                let line = row![
                    cover(app, &cid, &r.title, 38.0),
                    column![
                        clipped(txt(r.title, 15.0)),
                        clipped(muted(format!("{} · {}", r.artist, r.album), 12.0)),
                    ]
                    .spacing(2)
                    .width(Fill),
                    muted(exact_str, 12.0),
                    badge,
                    button(txt("Misura", 12.0))
                        .padding([4, 8])
                        .style(style::secondary)
                        .on_press_maybe((!state.running).then_some(Msg::DrMeasureTrack(tid.clone()))),
                ]
                .spacing(10)
                .align_y(Alignment::Center);
                list = list.push(
                    button(line)
                        .padding([6, 10])
                        .width(Fill)
                        .style(style::row)
                        .on_press_maybe(play_track.map(|t| Msg::PlayTrackList(vec![t], 0, false))),
                );
            }
            if shown == 0 {
                list = list.push(muted("Nessun brano trovato.", 14.0));
            }
            body = body.push(list);
        }
        DrTab::Compare => {
            let panel_for = |label: &'a str, album_id: Option<&str>| -> El<'a> {
                match album_id.and_then(|id| app.library.album(id)) {
                    Some(album) => {
                        let stats = state.store.album_stats(&app.library, &album.id);
                        let tracks = app.library.album_tracks(&album.id);
                        let mut col = column![
                            row![
                                cover(app, &album.id, &album.name, 64.0),
                                column![
                                    muted(label, 12.0),
                                    clipped(txt(album.name.as_str(), 17.0)),
                                    clipped(muted(album.album_artist.as_deref().unwrap_or(""), 13.0)),
                                ]
                                .spacing(2)
                                .width(Fill),
                                match &stats {
                                    Some(st) => dr_badge(st.dr, app.config.dr_badge_style),
                                    None => tag_badge("—"),
                                },
                            ]
                            .spacing(12)
                            .align_y(Alignment::Center),
                        ]
                        .spacing(8);
                        if let Some(st) = &stats {
                            col = col.push(muted(
                                format!(
                                    "Media {:.1} dB · Min DR{} · Max DR{} · Spread {} dB ({}/{})",
                                    st.mean, st.min_dr, st.max_dr, st.spread, st.measured, st.total
                                ),
                                12.0,
                            ));
                        }
                        for t in tracks {
                            let b = match state.store.song_dr(&t.id) {
                                Some(v) => dr_badge(v, app.config.dr_badge_style),
                                None => tag_badge("—"),
                            };
                            col = col.push(
                                row![
                                    container(muted(t.index_number.map(|n| n.to_string()).unwrap_or_default(), 12.0)).width(24),
                                    clipped(txt(t.name.as_str(), 13.0)),
                                    b,
                                ]
                                .spacing(8)
                                .align_y(Alignment::Center),
                            );
                        }
                        container(col).padding(16).width(Fill).style(style::card).into()
                    }
                    None => container(
                        muted(
                            format!("Scegli l'album {label} dalla scheda «Album» premendo il pulsante «{label}»."),
                            14.0,
                        )
                        .wrapping(text::Wrapping::Word),
                    )
                    .padding(20)
                    .width(Fill)
                    .style(style::card)
                    .into(),
                }
            };
            body = body.push(
                row![
                    panel_for("A", state.compare_a.as_deref()),
                    panel_for("B", state.compare_b.as_deref()),
                ]
                .spacing(16)
                .align_y(Alignment::Start),
            );
        }
    }

    body = body.push(space().height(24));
    column![
        header(app, "classifica dr".into(), None),
        scrollable(container(body).padding([8.0, PAD]).width(Fill))
            .id(PAGE_SCROLL)
            .on_scroll(Msg::Scrolled)
            .style(style::scroll)
            .height(Fill),
    ]
    .into()
}

// MARK: - 10-Band Equalizer (`EqualizerView.swift`)

pub fn equalizer_page<'a>(app: &'a App) -> El<'a> {
    let eq = &app.config.eq;

    let top = row![
        toggler(eq.enabled)
            .label("Attiva equalizzatore 10 bande")
            .text_size(16)
            .on_toggle(Msg::EqEnabled),
        space().width(Fill),
        pick_list(&EqPreset::ALL[..], Some(eq.preset), Msg::EqPreset).text_size(14),
        pill(txt("Ripristina piatto", 13.0).into(), Some(Msg::EqReset), false),
    ]
    .spacing(14)
    .align_y(Alignment::Center);

    let mut bands = row![].spacing(18).align_y(Alignment::Center);
    for (i, label) in BAND_LABELS.iter().enumerate() {
        let val = eq.gains[i] as f64;
        let readout = if val > 0.05 {
            format!("+{val:.1}")
        } else if val < -0.05 {
            format!("{val:.1}")
        } else {
            "0.0".into()
        };
        let col = column![
            txt(readout, 12.0).color(if eq.enabled { p().accent } else { p().muted }),
            vertical_slider(-12.0..=12.0, val, move |v: f64| Msg::EqBand(i, (v * 2.0).round() / 2.0))
                .step(0.5)
                .height(220),
            muted(*label, 12.0),
        ]
        .spacing(10)
        .align_x(Alignment::Center)
        .width(Fill);
        bands = bands.push(col);
    }

    let content = column![
        container(top).padding(18).width(Fill).style(style::card),
        container(
            column![
                row![
                    muted("+12 dB", 11.0),
                    space().width(Fill),
                    muted(if eq.enabled { "Attivo in tempo reale (GStreamer equalizer-10bands)" } else { "Bypass attivo (risposta piatta)" }, 12.0),
                    space().width(Fill),
                    muted("-12 dB", 11.0),
                ],
                bands,
            ]
            .spacing(16),
        )
        .padding(24)
        .width(Fill)
        .style(style::card),
    ]
    .spacing(20)
    .max_width(920);

    column![
        header(app, "equalizzatore".into(), None),
        scrollable(container(content).padding([8.0, PAD]).width(Fill))
            .id(PAGE_SCROLL)
            .on_scroll(Msg::Scrolled)
            .style(style::scroll)
            .height(Fill),
    ]
    .into()
}

// MARK: - Listening Stats & Profile (`ScrobbleProfileView.swift`)

fn kpi_card<'a>(title: &'a str, value: String, sub: Option<String>) -> El<'a> {
    let mut c = column![muted(title, 12.0), txt(value, 24.0)].spacing(4);
    if let Some(s) = sub {
        c = c.push(muted(s, 12.0));
    }
    container(c).padding(16).width(Fill).style(style::card).into()
}

fn bar_chart<'a>(bars: Vec<(String, usize)>, max_height: f32) -> El<'a> {
    let max_val = bars.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1);
    let mut r = row![].spacing(4).align_y(Alignment::End);
    for (label, count) in bars {
        let h = if count == 0 {
            3.0
        } else {
            ((count as f32 / max_val as f32) * max_height).max(6.0)
        };
        let color = if count == 0 { style::alpha(p().muted, 0.25) } else { p().accent };
        r = r.push(
            column![
                container(space()).width(Fill).height(h).style(style::bar_fill(color)),
                muted(label, 10.0),
            ]
            .spacing(4)
            .align_x(Alignment::Center)
            .width(Fill),
        );
    }
    container(r).height(max_height + 24.0).width(Fill).align_y(Alignment::End).into()
}

fn format_duration_italian(seconds: f64) -> String {
    let mins = (seconds.max(0.0) / 60.0).round() as u64;
    if mins >= 60 {
        let h = mins / 60;
        let m = mins % 60;
        if m == 0 { format!("{h} h") } else { format!("{h} h {m} min") }
    } else {
        format!("{mins} min")
    }
}

fn rank_badge<'a>(change: Option<i32>, is_new: bool) -> El<'a> {
    if is_new {
        return container(txt("NUOVO", 10.0).color(style::on(p().accent)))
            .padding([2, 6])
            .style(style::badge(p().accent, style::on(p().accent)))
            .into();
    }
    match change {
        Some(n) if n > 0 => container(txt(format!("+{n}"), 11.0).color(Color::WHITE))
            .padding([2, 6])
            .style(style::badge(Color::from_rgb(0.20, 0.65, 0.35), Color::WHITE))
            .into(),
        Some(n) if n < 0 => container(txt(format!("{n}"), 11.0).color(Color::WHITE))
            .padding([2, 6])
            .style(style::badge(p().danger, Color::WHITE))
            .into(),
        _ => space().width(0).into(),
    }
}

fn top_list<'a>(
    app: &'a App,
    entries: &'a [ScrobbleCount],
    expanded: bool,
    expand_id: u8,
    kind: u8,
) -> El<'a> {
    if entries.is_empty() {
        return muted("Nessun dato in questo periodo.", 14.0).into();
    }
    let limit = if expanded { entries.len().min(30) } else { entries.len().min(8) };
    let max_cnt = entries.first().map(|e| e.count).unwrap_or(1).max(1);
    let mut col = column![].spacing(6);
    for (idx, item) in entries.iter().take(limit).enumerate() {
        let frac = item.count as f32 / max_cnt as f32;
        let click: Option<Msg> = match kind {
            0 => app.library.artist_named(&item.name).map(|a| Msg::Go(Page::Artist(a.id.clone()))),
            1 => item.image_item_id.as_ref().map(|id| Msg::Go(Page::Album(id.clone()))),
            _ => app.library.track(&item.id).cloned().map(|t| Msg::PlayTrackList(vec![t], 0, false)),
        };
        let row_body = column![
            row![
                container(muted(format!("{}.", idx + 1), 13.0)).width(28),
                column![
                    clipped(txt(item.name.as_str(), 14.0)),
                    if let Some(sub) = &item.subtitle {
                        clipped(muted(sub.as_str(), 12.0))
                    } else {
                        space().height(0).into()
                    },
                ]
                .width(Fill),
                rank_badge(item.rank_change, item.is_new),
                muted(format!("{} ascolti", item.count), 13.0),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            progress_bar(0.0..=1.0, frac).girth(4),
        ]
        .spacing(4);
        col = col.push(
            button(row_body)
                .padding([6, 8])
                .width(Fill)
                .style(style::row)
                .on_press_maybe(click),
        );
    }
    if entries.len() > 8 {
        col = col.push(
            button(muted(if expanded { "Mostra meno" } else { "Mostra di più…" }, 13.0))
                .padding([6, 8])
                .style(style::ghost)
                .on_press(Msg::StatsToggleExpand(expand_id)),
        );
    }
    col.into()
}

pub fn stats_page<'a>(app: &'a App) -> El<'a> {
    let st = &app.stats;

    let avatar: El<'a> = if let Some(handle) = &st.avatar {
        image(handle.clone()).width(68).height(68).content_fit(iced::ContentFit::Cover).border_radius(34.0).into()
    } else {
        container(txt(initial(&app.config.username), 28.0))
            .center(68)
            .style(style::tile_box(style::tile(&app.config.username)))
            .into()
    };

    let period_bar = row(ScrobblePeriod::ALL.into_iter().map(|per| {
        button(txt(per.label(), 13.0).color(if st.period == per { p().accent } else { p().text }))
            .padding([6, 12])
            .style(style::nav(st.period == per))
            .on_press(Msg::StatsPeriod(per))
            .into()
    }))
    .spacing(4);

    let actions = row![
        period_bar,
        pill(
            txt(if st.loading { "Carico…" } else { "Aggiorna" }, 13.0).into(),
            (!st.loading).then_some(Msg::StatsRefresh),
            false,
        ),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let mut body = column![].spacing(20).max_width(960);

    // Profile card
    let streak_str = match &st.report {
        Some(r) => format!("Serie: {} giorni · Oggi: {} ascolti", r.streak_days, r.today_count),
        None => "Calcolo statistiche di ascolto…".into(),
    };
    body = body.push(
        container(
            row![
                avatar,
                column![
                    txt(app.config.username.as_str(), 24.0),
                    muted(streak_str, 14.0),
                ]
                .spacing(4)
                .width(Fill),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        )
        .padding(18)
        .width(Fill)
        .style(style::card),
    );

    if let Some(report) = &st.report {
        if report.is_approximate {
            body = body.push(
                container(
                    muted(
                        "Modalità approssimata: il plugin Jellyfin Playback Reporting non è disponibile sul server. I dati sono stimati dai conteggi di riproduzione di Jellyfin.",
                        13.0,
                    )
                    .wrapping(text::Wrapping::Word),
                )
                .padding(12)
                .width(Fill)
                .style(style::card),
            );
        }

        if let Some(sum) = report.summary(st.period) {
            let delta_str = sum.previous_total.map(|prev| {
                if prev == 0 {
                    if sum.total_scrobbles > 0 { "+100% rispetto al periodo prec.".into() } else { "invariato".into() }
                } else {
                    let pct = ((sum.total_scrobbles as f64 - prev as f64) / prev as f64 * 100.0).round() as i64;
                    if pct >= 0 { format!("+{pct}% rispetto al periodo prec.") } else { format!("{pct}% rispetto al periodo prec.") }
                }
            });
            let hour_str = sum.top_hour.map(|h| format!("{h:02}:00")).unwrap_or_else(|| "—".into());

            body = body.push(
                row![
                    kpi_card("Ascolti", sum.total_scrobbles.to_string(), delta_str),
                    kpi_card("Tempo di ascolto", format_duration_italian(sum.listening_time), None),
                    kpi_card("Artisti unici", sum.unique_artists.to_string(), None),
                    kpi_card("Brani unici", sum.unique_tracks.to_string(), Some(format!("Ora top: {hour_str}"))),
                ]
                .spacing(12),
            );

            // Activity by day/month chart
            if !sum.by_day.is_empty() {
                let step = (sum.by_day.len() / 12).max(1);
                let bars: Vec<(String, usize)> = sum
                    .by_day
                    .iter()
                    .enumerate()
                    .map(|(i, b)| (if i % step == 0 || i + 1 == sum.by_day.len() { b.label.clone() } else { String::new() }, b.count))
                    .collect();
                body = body.push(section("attività nel periodo", bar_chart(bars, 110.0)));
            }

            // 24-hour chart
            let hours: Vec<(String, usize)> = sum
                .by_hour
                .iter()
                .enumerate()
                .map(|(h, &c)| (if h % 3 == 0 { format!("{h:02}") } else { String::new() }, c))
                .collect();
            body = body.push(section("distribuzione per ora", bar_chart(hours, 90.0)));

            body = body.push(section(
                "top artisti",
                top_list(app, &sum.top_artists, st.expanded_artists, 0, 0),
            ));
            body = body.push(section(
                "top album",
                top_list(app, &sum.top_albums, st.expanded_albums, 1, 1),
            ));
            body = body.push(section(
                "top brani",
                top_list(app, &sum.top_tracks, st.expanded_tracks, 2, 2),
            ));
        }

        // Recent scrobbles
        if !report.recent.is_empty() {
            let mut rec = column![].spacing(4);
            for s in report.recent.iter().take(25) {
                let click = app.library.track(&s.item_id).cloned().map(|t| Msg::PlayTrackList(vec![t], 0, false));
                let dt = ampfin_core::timeutil::italian_date_long(s.date);
                rec = rec.push(
                    button(
                        row![
                            column![
                                clipped(txt(s.title.as_str(), 14.0)),
                                clipped(muted(
                                    match &s.album {
                                        Some(a) if !a.is_empty() => format!("{} · {a}", s.artist),
                                        _ => s.artist.clone(),
                                    },
                                    12.0,
                                )),
                            ]
                            .width(Fill),
                            muted(dt, 12.0),
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 8])
                    .width(Fill)
                    .style(style::row)
                    .on_press_maybe(click),
                );
            }
            body = body.push(section("ascolti recenti", rec.into()));
        }
    } else if st.loading {
        body = body.push(muted("Interrogo Jellyfin per le statistiche di ascolto…", 15.0));
    }

    body = body.push(space().height(24));
    column![
        header(app, "statistiche".into(), Some(actions.into())),
        scrollable(container(body).padding([8.0, PAD]).width(Fill))
            .id(PAGE_SCROLL)
            .on_scroll(Msg::Scrolled)
            .style(style::scroll)
            .height(Fill),
    ]
    .into()
}

// MARK: - Daily Mixes (`MixEngine.swift`)

pub fn mixes_page<'a>(app: &'a App) -> El<'a> {
    let mut body = column![].spacing(16);
    if let Some(msg) = &app.mixes.message {
        body = body.push(txt(msg.as_str(), 14.0).color(p().accent));
    }
    if app.mixes.list.is_empty() {
        body = body.push(muted("Nessun mix disponibile: carica prima la libreria.", 15.0));
    } else {
        let mut grid = column![].spacing(14);
        for chunk in app.mixes.list.chunks(2) {
            let mut r = row![].spacing(14);
            for m in chunk {
                let first_cover = m
                    .cover_album_ids
                    .first()
                    .map(String::as_str)
                    .or_else(|| m.tracks.first().map(|t| t.album_id.as_deref().unwrap_or(&t.id)));
                let art: El<'a> = match first_cover {
                    Some(cid) => cover(app, cid, &m.title, 80.0),
                    None => container(txt(initial(&m.title), 32.0))
                        .center(80)
                        .style(style::tile_box(style::tile(&m.title)))
                        .into(),
                };
                let card = button(
                    row![
                        art,
                        column![
                            clipped(txt(m.title.as_str(), 18.0)),
                            muted(m.subtitle.as_str(), 13.0).wrapping(text::Wrapping::Word),
                            muted(format!("{} brani", m.tracks.len()), 12.0),
                        ]
                        .spacing(4)
                        .width(Fill),
                    ]
                    .spacing(16)
                    .align_y(Alignment::Center),
                )
                .padding(14)
                .width(Fill)
                .style(style::row)
                .on_press(Msg::Go(Page::Mix(m.id.clone())));
                r = r.push(container(card).width(Fill).style(style::card));
            }
            if chunk.len() == 1 {
                r = r.push(space().width(Fill));
            }
            grid = grid.push(r);
        }
        body = body.push(grid);
    }

    body = body.push(space().height(24));
    column![
        header(app, "mix giornalieri".into(), Some(muted("Rigenerati automaticamente ogni giorno", 13.0).into())),
        scrollable(container(body).padding([8.0, PAD]).width(Fill))
            .id(PAGE_SCROLL)
            .on_scroll(Msg::Scrolled)
            .style(style::scroll)
            .height(Fill),
    ]
    .into()
}

pub fn mix_detail_page<'a>(app: &'a App, mix_id: &'a str) -> El<'a> {
    let Some(m) = app.mixes.list.iter().find(|m| m.id == mix_id) else {
        return column![
            header(app, "mix".into(), None),
            container(muted("Mix non trovato.", 15.0)).padding([24.0, PAD]),
        ]
        .into();
    };
    let saving = app.mixes.saving_id.as_deref() == Some(mix_id);
    let already_saved = app
        .mixes
        .saved
        .by_user
        .get(&app.config.user_id)
        .and_then(|u| u.get(mix_id))
        .is_some();
    let save_label = if saving {
        "Salvo…"
    } else if already_saved {
        "Aggiorna playlist su Jellyfin"
    } else {
        "Salva come playlist su Jellyfin"
    };
    let total_dur: f64 = app.view_tracks.iter().map(|t| t.duration()).sum();

    let buttons = play_buttons(!app.view_tracks.is_empty()).push(pill(
        txt(save_label, 13.0).into(),
        (!saving && !app.view_tracks.is_empty()).then_some(Msg::MixSave(mix_id.to_string())),
        false,
    ));

    let mut body = column![
        container(
            column![
                txt(m.title.as_str(), 28.0),
                muted(format!("{} · {} brani · {}", m.subtitle, app.view_tracks.len(), duration_text(total_dur)), 14.0),
                space().height(8),
                buttons,
            ]
            .spacing(6),
        )
        .padding(18)
        .width(Fill)
        .style(style::card),
    ]
    .spacing(12);

    if let Some(msg) = &app.mixes.message {
        body = body.push(txt(msg.as_str(), 14.0).color(p().accent));
    }

    for (idx, track) in app.view_tracks.iter().enumerate() {
        body = body.push(song_row(app, track, false, Msg::PlayAt(idx), None));
    }
    body = body.push(space().height(24));

    column![
        header(app, m.title.clone(), None),
        scrollable(container(body).padding([8.0, PAD]).width(Fill))
            .id(PAGE_SCROLL)
            .on_scroll(Msg::Scrolled)
            .style(style::scroll)
            .height(Fill),
    ]
    .into()
}

// MARK: - Offline Downloads & Smart Replay Cache (`SongCache.swift`)

pub fn downloads_page<'a>(app: &'a App) -> El<'a> {
    let dl = &app.offline.downloads;
    let cache = &app.offline.cache;
    let cfg = &app.config.song_cache;

    let (cache_count, cache_bytes) = cache.total_bytes();

    let mut body = column![].spacing(20).max_width(920);
    if let Some(msg) = &app.offline.message {
        body = body.push(txt(msg.as_str(), 14.0).color(p().accent));
    }

    // Smart Cache card
    let limit_row = row![
        txt("Limite dimensione cache", 14.0),
        space().width(Fill),
        row([1u64, 2, 5, 10, 20].into_iter().map(|gb| {
            button(txt(format!("{gb} GB"), 13.0))
                .padding([5, 10])
                .style(style::nav(cfg.limit_gb == gb))
                .on_press(Msg::CacheLimitGb(gb))
                .into()
        }))
        .spacing(4),
    ]
    .align_y(Alignment::Center);

    let window_row = row![
        txt("Scadenza brani poco ascoltati", 14.0),
        space().width(Fill),
        row([7u32, 30, 90, 0].into_iter().map(|d| {
            let label = if d == 0 { "Mai".into() } else { format!("{d} giorni") };
            button(txt(label, 13.0))
                .padding([5, 10])
                .style(style::nav(cfg.window_days == d))
                .on_press(Msg::CacheWindowDays(d))
                .into()
        }))
        .spacing(4),
    ]
    .align_y(Alignment::Center);

    let min_plays_row = row![
        txt("Ascolti minimi per restare in cache", 14.0),
        space().width(Fill),
        row([1usize, 2, 3, 5].into_iter().map(|n| {
            button(txt(format!("{n}"), 13.0))
                .padding([5, 10])
                .style(style::nav(cfg.min_plays == n))
                .on_press(Msg::CacheMinPlays(n))
                .into()
        }))
        .spacing(4),
    ]
    .align_y(Alignment::Center);

    let cache_body = column![
        row![
            column![
                txt(format!("{cache_count} brani in cache ({})", ipod::size_text(cache_bytes as i64)), 16.0),
                muted("I brani riprodotti vengono salvati automaticamente in locale per i riascolti immediati.", 12.0),
            ]
            .spacing(3)
            .width(Fill),
            pill(txt("Svuota cache", 13.0).into(), (cache_count > 0).then_some(Msg::ClearCache), false),
        ]
        .align_y(Alignment::Center),
        limit_row,
        window_row,
        min_plays_row,
    ]
    .spacing(12);
    body = body.push(section("cache automatica riascolti", cache_body.into()));

    // Manual offline downloads
    let mut dl_col = column![
        row![
            column![
                txt(format!("{} brani scaricati ({})", dl.files.len(), ipod::size_text(dl.total_bytes() as i64)), 16.0),
                muted(
                    if app.offline.downloading.is_empty() {
                        "Riproducibili anche senza connessione al server Jellyfin.".into()
                    } else {
                        format!("{} download in corso…", app.offline.downloading.len())
                    },
                    12.0,
                ),
            ]
            .spacing(3)
            .width(Fill),
            play_buttons(!app.view_tracks.is_empty()),
            pill(txt("Rimuovi tutti", 13.0).into(), (!dl.files.is_empty()).then_some(Msg::ClearDownloads), false),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    ]
    .spacing(8);

    if app.view_tracks.is_empty() {
        dl_col = dl_col.push(muted("Nessun brano scaricato. Usa il pulsante Scarica sugli album o sui brani.", 14.0));
    } else {
        for (idx, track) in app.view_tracks.iter().enumerate() {
            let rm = button(icon(I_TRASH, 12.0))
                .padding(6)
                .style(style::ghost)
                .on_press(Msg::RemoveDownload(track.id.clone()))
                .into();
            dl_col = dl_col.push(song_row(app, track, false, Msg::PlayAt(idx), Some(rm)));
        }
    }
    body = body.push(section("brani offline", dl_col.into()));
    body = body.push(space().height(24));

    column![
        header(app, "offline e cache".into(), None),
        scrollable(container(body).padding([8.0, PAD]).width(Fill))
            .id(PAGE_SCROLL)
            .on_scroll(Msg::Scrolled)
            .style(style::scroll)
            .height(Fill),
    ]
    .into()
}

// MARK: - Manual Artist Merge (`ArtistMergeManager.swift`)

pub fn artist_merge_page<'a>(app: &'a App) -> El<'a> {
    let rules = &app.library.rules;
    let ui = &app.merge_ui;

    let mut body = column![].spacing(20).max_width(920);
    if let Some(msg) = &ui.message {
        body = body.push(txt(msg.as_str(), 14.0).color(p().accent));
    }

    // Automatic options
    let auto_opts = column![
        txt(
            format!("{} artisti risultanti da {} voci del server", app.library.artists().len(), app.library.raw_artists.len()),
            16.0,
        ),
        toggler(rules.auto_merge_duplicates)
            .label("Unisci i doppioni (maiuscole, accenti, punteggiatura, «The»)")
            .text_size(14)
            .on_toggle(Msg::MergeAutoToggle),
        toggler(rules.split_credits)
            .label("Separa i featuring e le collaborazioni («A feat. B»)")
            .text_size(14)
            .on_toggle(Msg::MergeSplitToggle),
        muted(
            "Le modifiche locali restano salvate su questo PC e si applicano sopra il backup sola-lettura di iOS/Mac.",
            12.0,
        ),
    ]
    .spacing(10);
    body = body.push(section("regole automatiche", auto_opts.into()));

    // Existing manual merge groups
    let groups = rules.manual_groups();
    let mut grp_col = column![].spacing(8);
    if groups.is_empty() {
        grp_col = grp_col.push(muted("Nessun gruppo di unione manuale.", 14.0));
    } else {
        for (target, members) in groups {
            let t_clone = target.clone();
            grp_col = grp_col.push(
                row![
                    column![
                        txt(target, 15.0),
                        muted(format!("include: {}", members.join(", ")), 12.0).wrapping(text::Wrapping::Word),
                    ]
                    .spacing(2)
                    .width(Fill),
                    pill(txt("Separa", 12.0).into(), Some(Msg::MergeSeparateGroup(t_clone)), false),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
        }
    }
    body = body.push(section("gruppi uniti manualmente", grp_col.into()));

    // Interactive picker to merge artists
    let primary_name = ui
        .primary_id
        .as_deref()
        .and_then(|id| app.library.artists().iter().find(|a| a.id == id))
        .map(|a| a.name.clone());

    let header_pick = row![
        column![
            txt(
                match &primary_name {
                    Some(n) => format!("Artista principale: {n}"),
                    None => "Scegli un artista principale dall'elenco sotto (pulsante «Principale»)".into(),
                },
                15.0,
            ),
            muted(
                format!("{} artisti selezionati da unire nel principale", ui.selected_ids.len()),
                12.0,
            ),
        ]
        .spacing(2)
        .width(Fill),
        pill(
            txt(format!("Unisci ({})", ui.selected_ids.len()), 13.0).into(),
            (primary_name.is_some() && !ui.selected_ids.is_empty()).then_some(Msg::MergeApply),
            true,
        ),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let search_box = text_input("Cerca artista…", &ui.search)
        .on_input(Msg::MergeSearch)
        .padding(9)
        .size(14)
        .style(style::input)
        .width(Fill);

    let q = ui.search.trim().to_lowercase();
    let mut artists_sorted: Vec<_> = app.library.artists().iter().collect();
    artists_sorted.sort_by_cached_key(|a| ampfin_core::merge::key(&a.name));

    let mut artist_list = column![].spacing(4);
    let mut shown = 0usize;
    for a in artists_sorted {
        if !q.is_empty() && !a.name.to_lowercase().contains(&q) {
            continue;
        }
        if shown >= 80 {
            artist_list = artist_list.push(muted("Usa la ricerca sopra per trovare altri artisti.", 12.0));
            break;
        }
        shown += 1;
        let is_primary = ui.primary_id.as_deref() == Some(a.id.as_str());
        let is_sel = ui.selected_ids.contains(&a.id);
        artist_list = artist_list.push(
            row![
                clipped(txt(a.name.as_str(), 14.0).color(if is_primary { p().accent } else { p().text })),
                button(txt(if is_primary { "Principale ✓" } else { "Principale" }, 12.0))
                    .padding([4, 10])
                    .style(style::nav(is_primary))
                    .on_press(Msg::MergeSetPrimary(a.id.clone())),
                button(txt(if is_sel { "Selezionato ✓" } else { "Unisci qui" }, 12.0))
                    .padding([4, 10])
                    .style(style::nav(is_sel))
                    .on_press_maybe((!is_primary && ui.primary_id.is_some()).then_some(Msg::MergeToggleSecondary(a.id.clone()))),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }

    body = body.push(section(
        "unisci nuovi artisti",
        column![header_pick, search_box, artist_list].spacing(12).into(),
    ));
    body = body.push(space().height(24));

    column![
        header(app, "unione artisti".into(), None),
        scrollable(container(body).padding([8.0, PAD]).width(Fill))
            .id(PAGE_SCROLL)
            .on_scroll(Msg::Scrolled)
            .style(style::scroll)
            .height(Fill),
    ]
    .into()
}

// MARK: - iPod Library Check Section (`IPodLibraryCheck.swift`)

pub fn ipod_check_section<'a>(app: &'a App) -> El<'a> {
    let state = &app.ipod;
    let idle = !state.running && !state.busy && !state.checking;
    let msg = |m: IpodMsg| Msg::Ipod(m);

    let mut col = column![
        row![
            column![
                txt("Verifica libreria sull'iPod", 15.0),
                muted("Scansiona i tuoi file in /Musica per rilevare doppioni e suggerire album da aggiungere.", 12.0),
            ]
            .spacing(2)
            .width(Fill),
            pill(
                txt(if state.checking { "Scansiono…" } else { "Verifica libreria" }, 13.0).into(),
                (idle && state.volume.is_some()).then_some(msg(IpodMsg::CheckLibrary)),
                false,
            ),
        ]
        .spacing(12)
        .align_y(Alignment::Center),
        toggler(app.config.ipod_skip_duplicates)
            .label("Salta brani già presenti sull'iPod tra i tuoi file")
            .text_size(14)
            .on_toggle(move |on| msg(IpodMsg::SkipDuplicates(on))),
    ]
    .spacing(12);

    if let Some(report) = &state.report {
        col = col.push(txt(
            format!(
                "Ampfin: {} brani ({}) · Tuoi file: {} brani ({}, {} trovati in Jellyfin)",
                report.ampfin_songs,
                ipod::size_text(report.ampfin_bytes),
                report.user_songs,
                ipod::size_text(report.user_bytes),
                report.user_in_jellyfin,
            ),
            13.0,
        ));
        if report.owned_selected > 0 {
            col = col.push(muted(
                format!("{} brani selezionati sono già presenti tra i tuoi file sull'iPod.", report.owned_selected),
                12.0,
            ));
        }
        if !report.to_copy.is_empty() {
            col = col.push(muted(
                format!(
                    "In attesa di copia: {} brani in {} album (~{})",
                    report.to_copy_tracks,
                    report.to_copy.len(),
                    ipod::size_text(report.to_copy_bytes)
                ),
                12.0,
            ));
        }

        // Healable duplicates
        let heal_cnt = report.healable_count();
        if heal_cnt > 0 {
            col = col.push(
                row![
                    txt(
                        format!(
                            "{heal_cnt} doppioni Ampfin+Utente ({} recuperabili)",
                            ipod::size_text(report.healable_bytes())
                        ),
                        14.0,
                    )
                    .color(p().accent),
                    space().width(Fill),
                    pill(
                        txt("Sistema doppioni", 13.0).into(),
                        idle.then_some(msg(IpodMsg::HealDuplicates)),
                        true,
                    ),
                ]
                .align_y(Alignment::Center),
            );
        }

        if !report.duplicates.is_empty() {
            let mut dups = column![].spacing(4);
            for d in report.duplicates.iter().take(12) {
                let kind_tag = if d.ampfin_size.is_some() { "Ampfin+Tuo" } else { "Solo tuoi" };
                dups = dups.push(
                    row![
                        tag_badge(kind_tag),
                        clipped(txt(format!("{} — {}", d.artist, d.title), 13.0)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            if report.duplicates.len() > 12 {
                dups = dups.push(muted(format!("… e altri {} doppioni", report.duplicates.len() - 12), 12.0));
            }
            col = col.push(dups);
        }

        // Suggestions
        let render_sugs = |title: &'a str, items: &'a [ampfin_core::ipod::check::AlbumSuggestion]| -> Option<El<'a>> {
            if items.is_empty() {
                return None;
            }
            let mut list = column![muted(title, 13.0)].spacing(4);
            for s in items {
                list = list.push(
                    row![
                        column![
                            clipped(txt(s.name.as_str(), 13.0)),
                            clipped(muted(format!("{} · {}", s.artist, s.reason), 11.0)),
                        ]
                        .width(Fill),
                        pill(
                            row![icon(I_PLUS, 11.0), txt("Aggiungi", 12.0)].spacing(4).align_y(Alignment::Center).into(),
                            Some(msg(IpodMsg::AddSuggestion(s.album_id.clone(), s.name.clone()))),
                            false,
                        ),
                        button(icon(I_CLOSE, 11.0))
                            .padding(6)
                            .style(style::ghost)
                            .on_press(msg(IpodMsg::SnoozeSuggestion(s.album_id.clone()))),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            Some(list.into())
        };

        if let Some(el) = render_sugs("Suggeriti — stesso artista già sull'iPod", &report.same_artist) {
            col = col.push(el);
        }
        if let Some(el) = render_sugs("Suggeriti — tuoi album preferiti", &report.favorites) {
            col = col.push(el);
        }
        if let Some(el) = render_sugs("Suggeriti — album più ascoltati", &report.most_played) {
            col = col.push(el);
        }
    }

    section("verifica libreria", col.into())
}

// Keep unused imports clean if any icon is used in future
#[allow(dead_code)]
fn _keep_icons() {
    let _ = (I_EQ, I_INFO, I_PLAY, I_SHUFFLE);
}
