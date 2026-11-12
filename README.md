# ampfin-rs

Player Jellyfin per Linux (Omarchy) scritto in Rust: interfaccia **iced**, audio **GStreamer**,
e la sincronizzazione dell'**iPod Rockbox** portata dall'app Mac
[Ampfin](https://github.com/mtvittori/Ampfin). L'interfaccia è nuova, i servizi (sync, nomi dei
file, conversione, unione artisti) vengono da lì.

Stato, verifiche fatte, trappole e cose da fare: [`HANDOFF.md`](HANDOFF.md). Il piano originale:
[`PIANO.md`](PIANO.md).

## Cosa fa

- Libreria Jellyfin, anche con più account: i brani sono del principale, preferiti e playlist
  si uniscono (ogni playlist viene letta col token del suo utente).
- Home, Artisti, Album, Brani, **Generi**, Playlist, Preferiti, Cerca, testi sincronizzati,
  coda modificabile, cuori (i preferiti nativi di Jellyfin, per account).
- **Playlist**: create (anche da un brano), aggiunta e rimozione di voci, eliminazione.
- **Copertine**: cambio dalla pagina album con le proposte del server (MusicBrainz, TheAudioDB…),
  iTunes e Deezer, oppure un file o un link; l'immagine va sul server, quindi la vedono tutti i
  client. Serve un utente amministratore.
- Riproduzione con playbin (gapless, seek), barra del player, MPRIS e tasti media, volume.
- **iPod Rockbox**: selezione per album/artista/playlist/preferiti, piano prima di toccare
  niente, conversione FLAC→AAC (FDK), copertine `cover.jpg`, testi `.lrc`, playlist `.m3u8`,
  manifest con protezioni (si tocca solo ciò che ha scritto l'app).

## Build

```sh
cargo build -j2 -p ampfin        # GUI       → target/debug/ampfin
cargo build -j2 -p ampfin-core   # core+CLI  → target/debug/ampfin-cli
cargo test  -j2 -p ampfin-core   # test del core
misc/install.sh                  # release + ~/.local/bin + .desktop
```

`-j2` non è un vezzo: la macchina di sviluppo (MacBook Pro 2015, 4 core, 8 GB) si è bloccata
con build a pieno carico.

Dipendenze di sistema: GStreamer 1.28 (base, good, bad con `fdkaacenc`, libav), ffmpeg/ffprobe,
`secret-tool` (token nel portachiavi), `udisksctl` (iPod), font «JetBrainsMono Nerd Font» per le
icone della GUI.

## CLI

```
ampfin-cli login <server> <utente>       accede (chiede la password su tty)
ampfin-cli account add|list|remove …     altri utenti: preferiti e playlist
ampfin-cli library                       scarica la libreria e la riassume
ampfin-cli cover find <testo>            copertine da iTunes e Deezer
ampfin-cli cover set <album> <url|file>  cambia la copertina sul server
ampfin-cli playlist list|items|new|add|remove|delete …
ampfin-cli ipod status|import|plan|sync  iPod Rockbox
```

## Struttura

```
core/   crate `ampfin-core`: client Jellyfin, libreria, unione artisti, copertine,
        sync dell'iPod. Binario `ampfin-cli`.
gui/    crate `ampfin`: stato e messaggi (main.rs), schermate (ui.rs), stile dal tema
        Omarchy (style.rs), GStreamer (player.rs), MPRIS (mpris.rs).
misc/   ampfin.desktop, icona, script di installazione.
```

I token stanno nel portachiavi (`secret-tool`), non su disco; la configurazione in
`~/.config/ampfin/config.json`, le copertine in cache in `~/.cache/ampfin/covers`.
