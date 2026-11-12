# Ampfin per Omarchy (Rust) — piano

Player Jellyfin desktop per Omarchy, ispirato ad Ampfin iOS (`~/Developer/Ampfin` sul Mac).
Stesso approccio di Rondine (`~/Work/rtete`): iced, core separato dalla GUI.

## Server
- Jellyfin di casa: v12, LXC 101, `http://192.168.0.106:8096`
- Trappola: rifiuta `X-Emby-Authorization` e `api_key` (401). Serve
  `Authorization: MediaBrowser Client="Ampfin", Device="Omarchy", DeviceId="<stabile>", Version="0.1", Token="<token>"`
- DeviceId stabile salvato in config, token nel portachiavi (come `ha-token`).
- Trappola dati: molti brani senza AlbumArtists/Artists → ricavare l'artista dall'album
  (come `artistName(for:)` e `tracks(byArtist:)` in Ampfin).

## Stack
- GUI: `iced` (come Rondine)
- HTTP: `reqwest` + `serde`, async con `tokio`
- Audio: `gstreamer` (playbin, gapless, streaming HTTP) — più robusto di rodio per FLAC/hi-res e seek in streaming
- Controlli di sistema: `mpris-server` (tasti media, barra Omarchy, playerctl)
- Cache: copertine su disco in `~/.cache/ampfin`, libreria in SQLite (`rusqlite`) per avvio offline
- Font: Selawik (OFL) per lo stile Zune

## Struttura
```
ampfin-rs/
  core/   # crate libreria: client Jellyfin, modelli, cache, coda di riproduzione
  gui/    # crate iced: schermate, stile Zune, MPRIS
```

## Fasi
1. **Core API** — login (utente/password → token), elenco librerie musicali con filtro,
   artisti/album/brani, URL di streaming (`/Audio/{id}/universal`), copertine. Test a riga di comando.
2. **Riproduzione** — GStreamer playbin, coda, play/pausa/avanti/indietro/seek, gapless,
   report a Jellyfin (`/Sessions/Playing`, `/Progress`, `/Stopped`).
3. **GUI base** — iced: Home, Artisti, Album, dettaglio album, Brani, Cerca, mini player, player a tutto schermo.
4. **Stile Zune** — pivot orizzontale con titoli giganti, lettere degli artisti in tessere colorate,
   pagina artista con foto e nome che esce dallo schermo, player con foto dell'artista.
5. **Integrazione Omarchy** — MPRIS, voce nel menu Personale (vedi memoria omarchy-menu-personale),
   .desktop, icona nello stile del tema lunar-ui, preferiti, cache offline.
6. **Rifiniture** — impostazioni (server, librerie, qualità/transcodifica), notifiche al cambio brano.

## Primo passo alla ripresa
`cargo new --lib core && cargo new gui`, workspace, poi fase 1 con login e lista artisti stampata a terminale.
