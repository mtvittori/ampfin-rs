# Ampfin per Omarchy (Rust) — passaggio di consegne, 12/11/2026

Player Jellyfin desktop per Omarchy con la sincronizzazione dell'iPod (Rockbox) portata
dall'app Mac. Questo file dice cosa c'è, cosa è stato verificato, cosa manca e in che ordine
farlo. Il piano originale è in `PIANO.md`.

## Da dove viene il codice portato

- Repo di riferimento: `github.com/mtvittori/Ampfin`, branch **`clean-ui`**, commit `b844a9a`
  (02/11/2026). È l'ultimo commit pushato su quel branch; il Mac mini (192.168.0.18) non era
  raggiungibile, quindi eventuale lavoro non pushato sul Mac non è stato visto.
- Da lì sono stati portati **i servizi**, non l'interfaccia:
  `Services/IPodSync.swift`, `IPodWorker.swift`, `IPodConverter.swift`, `IPodSelection.swift`,
  `IPodVolume.swift`, `ArtistMerge.swift`, le chiamate di `JellyfinAPIService.swift`, e la
  logica artisti di `JellyfinViewModel.swift` (`artistName(for:)`, `tracks(byArtist:)`,
  `albums(byArtist:)`, `credits(of:)`).
- **L'interfaccia è nuova**, scritta per iced, non una copia delle viste `Views/Mac/*` di
  `clean-ui` (`MacShell`, `MacHomeView`, `MacIPodPage`, `MacFullPlayer`, `MacSongsTable`…).
  Chi completa deve guardare quelle viste se vuole la stessa disposizione del Mac.

## Struttura

```
ampfin-rs/
  Cargo.toml            workspace (core, gui)
  core/                 crate libreria `ampfin-core` + binario `ampfin-cli`
    src/api.rs          client Jellyfin (reqwest async)
    src/models.rs       AudioItem, AlbumItem, ArtistItem, PlaylistItem… (nomi JSON PascalCase)
    src/covers.rs       copertine da iTunes/Deezer, qualunque immagine → JPEG, download
    src/config.rs       ~/.config/ampfin/config.json, token in keyring (secret-tool), cache dir
    src/merge.rs        chiave di confronto, crediti combinati, ArtistIndex (unione artisti)
    src/library.rs      Library in memoria + cache ~/.cache/ampfin/library.json, Favorites
    src/ipod/mod.rs     Format, Track, Selection (~/.config/ampfin/ipod.json), Manifest, Volume
    src/ipod/paths.rs   nomi di file/cartelle sull'iPod (devono coincidere col Mac)
    src/ipod/convert.rs ffprobe, FLAC→AAC (gst fdkaacenc + ffmpeg), cover.jpg baseline
    src/ipod/sync.rs    resolve (selezione→brani), make_plan, run (rimuovi/rinomina/copia/playlist)
    src/bin/ampfin-cli.rs
  gui/                  crate `ampfin` (iced 0.14)
    src/main.rs         stato App, Msg, update, subscription
    src/ui.rs           schermate, elenco virtuale, pagina iPod, barra del player
    src/style.rs        palette dal tema Omarchy (colors.toml), stili dei widget
    src/player.rs       GStreamer playbin, header Authorization, cambio brano senza pausa
    src/mpris.rs        MPRIS su thread proprio (mpris-server 0.10)
  misc/                 ampfin.desktop, ampfin.svg, install.sh
```

Circa 7300 righe di Rust.

## Build e avvio

```
cargo build -j2 -p ampfin          # GUI, debug   → target/debug/ampfin
cargo build -j2 -p ampfin-core     # core + CLI   → target/debug/ampfin-cli
cargo test  -j2 -p ampfin-core     # 6 test (merge, paths, copertine)
misc/install.sh                    # release + ~/.local/bin + .desktop (non ancora eseguito)
```

**Sempre `-j2`**: questa macchina (MacBook Pro 2015, 4 core, 8 GB, undervolt) si è bloccata
durante build a pieno carico. La prima build della GUI dura circa 30 minuti.

Dipendenze di sistema già presenti: GStreamer 1.28 (base, good, bad con `fdkaacenc`, libav),
ffmpeg/ffprobe, `secret-tool`, `udisksctl`, font «JetBrainsMono Nerd Font» (icone della GUI).

CLI:

```
ampfin-cli login <server> <utente>   # chiede la password su tty
ampfin-cli library
ampfin-cli ipod status | import | plan | sync
ampfin-cli cover find <testo>        # copertine da iTunes e Deezer
ampfin-cli cover set <album> <url|file>   # cambia la copertina sul server (serve un admin)
ampfin-cli playlist list | items <playlist> | new <nome> [brani…] | add <playlist> <brani…>
ampfin-cli playlist remove <playlist> <voci…> | delete <playlist>
```

## Stato: cosa è verificato e cosa no

Verificato:

- Compila tutto senza warning; `cargo test -p ampfin-core`: 6 test su 6.
- La GUI parte e disegna la schermata di accesso col tema Omarchy (foto fatta).
- Pipeline di conversione provata a mano su un FLAC generato (96 kHz → 44,1 kHz AAC 256 FDK):
  tag `title/album_artist/date/track 3/12/disc 1/2` presenti, `moov` prima di `mdat`.
- iPod rilevato: volume `MARCO` su `/dev/sdc2`, `/run/media/mtvittori/MARCO`, `.rockbox`
  presente. Il manifest esistente si legge: 1969 brani, 181 copertine, 2 playlist, 72,3 GB,
  tutti con `format: "copy"`.
- Il server risponde (`/System/Info/Public`, Jellyfin 12.4.0 su `http://192.168.0.106:8096`).

Verificato nella prima sincronizzazione vera (12/11/2026, vedi sotto): login, `Library::fetch`,
`ipod plan`, `ipod sync` con conversione AAC 256, copertine, `.lrc`, manifest.

**Mai eseguito**:

- `ipod import`, il login di un secondo utente dalla finestra (i cuori e le playlist di un
  altro utente sono stati provati con una configurazione temporanea e il token di admin).
- La riproduzione GStreamer (header, gapless, seek, fine coda) e MPRIS/tasti media.
- La pagina iPod e il suo flusso dalla GUI.
- Report di riproduzione al server.
- Il *clic* su una copertina nella GUI (le API sotto sono provate via `ampfin-cli cover set`;
  le pagine si sono viste a schermo: Home, Album, Playlist, Generi, Genere, Copertina,
  «Aggiungi a playlist»).

## Prima sincronizzazione vera (12/11/2026)

Fatta da `ampfin-cli` con la selezione dell'utente: 187 album, 2300 brani, formato AAC 256,
«togli i non selezionati» acceso. Piano: 1919 da copiare, 381 già a posto, 0 rinomine, 0
togliere. Risultato: 2300 brani gestiti nel manifest (1794 `aac256`, 505 `copy`, 1 adottato a
mano), 0 da copiare al controllo successivo, 182 copertine. Gli mp3 e i 10 FLAC fuori
manifest in `/Musica/Harakiri for the Sky…` non sono stati toccati.

Due bug trovati e corretti solo grazie a questa prova:

1. **Conversione mai riuscita** (`convert.rs`): `gst-launch-1.0` legge la pipeline come *lista
   di argomenti* (`gst_parse_launchv`), non come una stringa; passandola come un solo
   argomento con le virgolette attorno ai percorsi dà sempre `erroneous pipeline: syntax
   error`. La sync quindi copiava i FLAC così com'erano, segnandoli `copy` (e riscrivendoli
   sopra se stessi). Ora la pipeline è una lista di token e il percorso va in un token suo
   (`fn location`), senza virgolette: uno spazio dentro un token è letterale.
2. **Corsa sul manifest** (`sync.rs`): `save()` scriveva un unico file temporaneo senza
   serializzare i due worker; quando due brani finivano insieme il secondo `rename` trovava
   il temporaneo già portato via (`ENOENT`) e il brano risultava fallito (192 su 1919). La
   voce restava in memoria e veniva salvata dopo, quindi il manifest era completo, ma gli
   errori erano falsi. Ora `save()` prende un `saving` mutex.

Verifica fatta sui file: 2300/2300 presenti, nessuno vuoto, estensione coerente col formato;
campione di 40 brani decodificato per intero senza errori; su 7 brani scelti (compresi quelli
degli errori `ENOENT`, titoli coreani, e l'unico file già a 256 kbps lasciato dal Mac) tag
`title/artist/album/album_artist/track/disc/date/genre` corretti, durata uguale a quella del
server (±1 s), `moov` prima di `mdat`, `cover.jpg` nella cartella, `.lrc` dove il server ha i
testi.

Resta da fare a mano: **aggiornare il database di Rockbox** (Impostazioni → Database →
Aggiorna ora, o riavviare l'iPod) perché i brani nuovi compaiano, poi espellere con
`udisksctl unmount -b /dev/sdc2`.

## Più utenti Jellyfin (12/11/2026)

Serve a portare sull'iPod anche i preferiti e le playlist di un altro utente del server.

- `Config::accounts` tiene gli utenti in più (nome e id, mai la password); il token di ognuno
  sta nel keyring con lo stesso schema del principale, `<utente>@<server_url>`
  (`Config::token_for` / `store_token_for`). `config.clients()` costruisce `api::Accounts`
  (principale primo).
- `Library::fetch(&accounts, …)`: i brani, gli album e gli artisti restano quelli del
  principale; **i preferiti sono l'unione** dei backup `app_backup` di tutti gli account
  (le regole di unione artisti restano quelle del principale), e **le playlist sono quelle di
  tutti**, deduplicate per id e ognuna col suo `owner` (`library::PlaylistEntry`).
- `Entry` della selezione iPod ha `owner: Option<String>` (assente = principale, così le
  selezioni vecchie continuano a funzionare). `sync::resolve` legge i brani di una playlist
  con **il token del suo owner**: è questo che fa funzionare le playlist non visibili al
  principale.
- `Library::recently_played(&accounts, …)`: unione degli ascoltati di recente, ordinata per
  `LastPlayedDate`.
- GUI: **Impostazioni → altri utenti** (aggiungi con nome e password, togli con «Togli»);
  nella pagina Playlist compare l'utente quando gli account sono più di uno; nella pagina
  iPod le playlist scelte mostrano il loro utente.
- CLI: `ampfin-cli account add <utente>`, `account list`, `account remove <utente>`;
  `ampfin-cli library` stampa quante playlist per utente.

Verificato il 12/11/2026 con una configurazione temporanea (XDG_CONFIG_HOME separata) e
l'utente `beartice` letto col token di amministratore: preferiti 1244 brani e 57 album
(24/10 del principale + 1228/49 dell'altro, con 8 e 2 sovrapposti), 54 playlist deduplicate,
una playlist con `"owner": "beartice"` risolta in 16 brani e un piano da 1683 brani
(~9,9 GB). La configurazione vera dell'utente non è stata toccata.

Da sapere:

- Su questo server (12.4.0) le playlist sono **globali**: i due utenti vedono le stesse 54 e
  senza campi `OwnerUserId`/`OpenAccess`. Il doppio login quindi serve per i **preferiti**
  (e per gli ascoltati di recente), non per vedere le playlist; su un server con playlist
  per-utente lo stesso codice funziona senza modifiche.
- I preferiti su disco (`favorites.json`) sono ricalcolati a ogni fetch: si parte dal file,
  poi il backup del principale **sostituisce** album e brani, poi si aggiungono gli altri
  utenti. Togliendo un utente i suoi cuori spariscono al fetch successivo.
- Non ancora provato: il login vero di un secondo utente dalla finestra (serve la password) e
  una sync che scriva davvero i `.m3u8` in `/Playlists` (la scrittura delle playlist è l'unico
  pezzo della sync mai eseguito).

## Coda, cuori e testi (12/11/2026)

Le tre cose che mancavano rispetto ad Ampfin, portate nella GUI:

- **Coda modificabile** (`Msg::QueueAppend/QueueRemove/QueueMove/QueueClear`): in ogni riga di
  brano c'è un «+» che accoda; nella pagina «in riproduzione» ogni brano della coda ha le
  frecce per spostarlo e il cestino per toglierlo (non il brano in ascolto), più «Svuota la
  coda» in alto. Dopo ogni modifica si richiama `queue_next()` così il passaggio senza pausa
  resta giusto, e `current` viene seguito quando si sposta o si toglie un brano prima di lui.
- **Cuori dall'app**: `Api::set_favorite` (`POST`/`DELETE /Users/{id}/FavoriteItems/{item}`),
  cioè i preferiti nativi di Jellyfin, per account. `Library` tiene `native_tracks` (una
  `Mutex<HashSet>`, così si aggiorna anche da `&self` dentro l'`Arc`) riempita in `Library::new`
  da `UserData.IsFavorite` (ora `EnableUserData=true` nella richiesta dei brani). Il cuore in
  riga e nella barra del lettore è pieno se il brano è un preferito dell'app **o** dell'app
  Mac/iOS; il clic cambia solo quello nativo (i cuori del backup Mac restano di sola lettura).
  La sorgente «Preferiti» dell'iPod e la pagina Preferiti usano l'unione
  (`Library::is_favorite_track` / `favorite_tracks`).
- **Testi**: `Api::lyrics` esisteva già; la pagina «in riproduzione» ha una sezione «testi» che
  mostra nove righe centrate su quella in ascolto (evidenziata) e avanza con `position`, senza
  widget di scorrimento. Se il server non ha testi lo dice; i testi senza tempi si mostrano
  dall'inizio.

Le playlist viste da più di un account ora sono etichettate **«condivisa»**
(`PlaylistEntry::shared`) invece che col nome del primo utente che le ha elencate: su questo
server, dove le playlist sono globali, è il caso di tutte e 54. È così che si spiega perché
aggiungendo `beartice` non compaiono playlist nuove: sono le stesse, condivise.

Verificato: `POST`/`DELETE` del cuore rispondono 200 e `UserData.IsFavorite` cambia; i testi
arrivano con i tempi (56 righe su «Long Live A$AP»); coda, cuori e testi compilano e l'app
parte. La sync con un utente in più ha scritto 3662 brani (30,2 GB), 701 copertine e **4
playlist** in `/Playlists` (`Ampfin - Preferiti` 1644 brani, `Ampfin - Ascoltati di recente`
200, `Ampfin - Aggiunti di recente` 427, `beatriste` 104): la scrittura dei `.m3u8` ora è
provata. `ipod plan` dopo la sync: 0 da copiare.

## Copertine, playlist e generi (12/11/2026)

Le tre cose di Ampfin che mancavano all'app, portate e provate sul server vero.

**Cambio copertina** (`Page::Cover`): dalla pagina di un album, «Cambia copertina» in alto a
destra. La pagina ha tre sorgenti, come il foglio del Mac:

- *dal server*: `GET /Items/{id}/RemoteImages?type=Primary&includeAllLanguages=true` (MusicBrainz,
  TheAudioDB…), in ordine di grandezza. Su questo server la chiamata **non risponde**: i
  provider non si raggiungono da lì, così la richiesta ha un limite di 25 s e la pagina dice
  «nessuna proposta» invece di restare appesa. Se un giorno il server li raggiunge, compare la
  griglia.
- *iTunes e Deezer*: `core/src/covers.rs` chiama le due API pubbliche (nessuna chiave), 12
  risultati per parte; iTunes usa `artworkUrl100` riscritto a 1500 px, Deezer `cover_xl`.
  La ricerca parte da sola con `search_term` (artista + album senza «(Deluxe Edition)» ecc.).
- *da un file o un link*: un percorso incollato nel campo (JPEG, PNG, WebP) **o un URL
  https** (scarica e converte come le altre sorgenti), JPEG ≤1500 px dal crate `image`.
  Il selettore di file nativo manca: su Wayland iced non riceve il drag & drop e qui non ci
  sono `zenity`/`kdialog`; il passo naturale è `rfd` con la feature `xdg-portal` (c'è il
  portale GTK), ma porta dentro un albero di dipendenze grosso.

Il cambio è **sul server** (`POST /Items/{id}/Images/Primary`), quindi lo vedono tutti i
client. Due trappole trovate provando:

- Jellyfin 12 vuole il **corpo in base64** con `Content-Type: image/jpeg`: i byte grezzi danno
  500 (verificato: raw 500, base64 204).
- l'app **scarica l'immagine da sé** (`covers::fetch_image`) e la ricarica come JPEG, invece di
  far scaricare il server (`RemoteImages/Download`): così non dipende dalla rete del server,
  normalizza la dimensione e iTunes/Deezer funzionano anche se il server è isolato.

Serve un **amministratore** (`GET /Users/{id}` → `Policy.IsAdministrator`); con un utente
normale la pagina dice che Jellyfin non lo permette. Dopo il cambio la copia in
`~/.cache/ampfin/covers/<id>.jpg` viene cancellata e riscaricata; la nuova immagine resta in
memoria in `App::cover_fresh` (`Handle::from_bytes`) perché iced identifica un'immagine da
file **dal percorso** e mostrerebbe quella vecchia. Provato con `cover set` via CLI (file e
URL) e dall'interfaccia fino alla griglia delle anteprime.

**Playlist** (come il menu «Aggiungi a playlist» del Mac):

- `POST /Playlists` con `{Name, Ids, UserId, MediaType: Audio}` crea (anche vuota);
- `POST /Playlists/{id}/Items?ids=…&userId=…` aggiunge in coda (a blocchi di 80: la lista
  finirebbe nell'URL); `DELETE …?entryIds=…` toglie le voci (`PlaylistItemId`, non l'id del
  brano: su questo server coincidono, in generale no — `AudioItem::playlist_item_id`);
- `DELETE /Items/{id}` elimina la playlist.

Nella GUI: icona elenco in ogni riga di brano → pagina «aggiungi a playlist» (brano, campo per
una nuova playlist, elenco di quelle esistenti); nella pagina Playlist il campo «Nome della
nuova playlist» crea una playlist vuota; in fondo a ogni riga della playlist un cestino toglie
la voce; «Elimina» nell'intestazione chiede «Confermi?» prima di cancellare. Dopo una
modifica la libreria viene riletta (`fetch_everything`) e, per aggiunte e rimozioni, anche i
brani di quella playlist. **Provato tutto via CLI** su una playlist di prova (creata, 2 brani
aggiunti, una voce tolta, eliminata).

**Generi** (`Page::Genres` / `Page::Genre`, voce «Generi» nella barra): elenco dei generi con
quanti album, artisti e brani, e per ogni genere le tre sezioni. `Library::genres()` conta una
volta per elemento e unisce i nomi che differiscono solo per maiuscole o spazi. Per avere i
generi di album e artisti la richiesta ora chiede `Fields=…,Genres` (i brani lo avevano già).
Sul server: 387 generi, «Alternative» 148 album / 52 artisti / 1437 brani.

## Primi passi per chi continua, in ordine

1. Login (finestra o `ampfin-cli login`), poi `ampfin-cli library`: deve stampare conteggi
   sensati (attesi circa 477 artisti dopo l'unione, come sul Mac).
2. **Controllo dei nomi, prima di qualsiasi sync.** `ampfin-cli ipod import` e poi
   `ampfin-cli ipod plan`. Con la selezione importata ci si aspetta quasi tutto «già a posto»
   e **zero «da rinominare»**. Ogni rinomina è una differenza tra `paths.rs` e
   `IPodPaths` in Swift (vedi «Punti delicati»): va capita e corretta, non accettata.
   `plan` non scrive nulla.
3. Sync piccola dalla GUI (la conversione è già stata provata via CLI): aggiungere un album
   dalla sua pagina (pulsante «iPod»), «Anteprima», «Sincronizza».
4. Riproduzione: un album FLAC, passaggio al brano dopo senza pausa, seek, tasti media
   (`playerctl -p ampfin play-pause`), fine della coda.
5. Provare una sync con una playlist scelta e con «Preferiti» acceso: è l'unico pezzo mai
   eseguito (i `.m3u8` in `/Playlists`). Attenzione: i preferiti di `beartice` sono ~1200
   brani, quindi il piano cresce di ~10 GB.
6. `misc/install.sh`, poi voce di menu sotto **Personale**
   (`~/.config/omarchy/extensions/omarchy-menu.jsonc`, id `personale.ampfin`, azione
   `omarchy-launch-or-focus ampfin /home/mtvittori/.local/bin/ampfin`). Esiste già
   `personale.musica` (Jellyfin nel terminale): chiedere all'utente se tenerla.

## Sicurezza dell'iPod: regole da non rompere

- Si cancellano e si sostituiscono **solo** i percorsi elencati nel manifest e che passano
  `paths::is_ours` (`/Musica/…`, `/Playlists/…`). La musica dell'utente in `/Musica` che non
  è nel manifest non si tocca; un file omonimo non nostro fa saltare il brano.
- Un manifest illeggibile ferma la sync: non si sovrascrive mai.
- Se un'origine non si legge dal server (`resolve` torna `Err`), la sync non parte: altrimenti
  i suoi brani sembrerebbero deselezionati.
- `Selection.remove_unselected` è **spento di default**. La selezione del Mac sta nei suoi
  UserDefaults (`ipodSelection`) e non è nel backup su Jellyfin: qui parte vuota, e con la
  rimozione accesa una sync toglierebbe i 72 GB. Non cambiare il default. `ipod import` /
  «Importa gli album già sull'iPod» ricostruisce una selezione per album dal manifest (può
  selezionare album interi dove il Mac aveva solo singoli brani da playlist o «Ascoltati di
  recente»).
- Formato di default `Original`: l'iPod è stato riempito così. Con AAC come default tutti i
  FLAC verrebbero rifatti (`needs_redo`).
- I brani si scrivono come `<nome>.ampfin-part` e poi si rinominano; il manifest via file
  temporaneo. Alla fine `syncfs`. L'utente deve comunque espellere (pulsante «Espelli»,
  `udisksctl unmount`).

## Punti delicati / differenze note dal Mac

- **Nomi dei file** (`paths.rs` contro `IPodPaths`): Swift conta i `Character` (grafemi) per
  il limite di 100 e per l'accorciamento, qui si contano i `char`; Swift toglie i caratteri
  `Cc` e `Cf`, qui `is_control()` più un elenco parziale di `Cf`; l'ordinamento di `plan`
  usa il confronto di stringhe di Rust (byte) invece di quello Unicode di Swift, e conta solo
  per i suffissi ` (2)`. Il passo 2 sopra dice se sui dati veri esce qualche differenza.
- **Chiave degli artisti** (`merge::key`): NFKD + via i segni combinanti + minuscole, al posto
  di `folding(caseInsensitive, diacriticInsensitive, widthInsensitive)`. Le unioni manuali del
  backup sono indicizzate con le chiavi calcolate da Swift: se una non combacia, quell'unione
  non si applica.
- **Album degli elenchi**: Swift chiedeva i brani di ogni album al server durante la sync;
  qui si rilegge tutta la libreria una volta (`Library::fetch`) e si usa quella.
- **Encoder**: FDK AAC via `gst-launch-1.0` (o `ffmpeg -c:a aac` se manca il plugin), non
  quello Apple. La stringa nel manifest resta `aac256`/`aac192`, quindi un file convertito
  sul Mac non viene rifatto qui e viceversa.
- **Preferiti**: quelli di Ampfin sono locali all'app e stanno nel backup
  (`DisplayPreferences/amplifin-backup`, plist binario in base64). Qui si leggono soltanto.
  Non scrivere quel backup: questa app non conosce tutte le chiavi e vince l'ultimo che salva.
- `api_key` nell'URL non è usato da nessuna parte: il server di casa lo rifiuta. Il player
  mette l'header con `extra-headers` su `souphttpsrc` (segnale `source-setup`).
- Copertine: chieste con `format=Jpg`, salvate in `~/.cache/ampfin/covers/<id>.jpg` (400 px).
- MPRIS: i comandi tornano all'app con una `Subscription`; il `Player` di mpris-server non è
  `Send`, per questo vive su un thread suo con `futures::executor::block_on`.

## Cosa manca rispetto al piano e ad Ampfin

Dal `PIANO.md`:

- Fase 4, stile Zune vero: pivot orizzontale con titoli giganti, pagina artista con foto a
  tutta larghezza e nome che esce dallo schermo, player con la foto dell'artista. Ora ci sono
  solo titoli grandi minuscoli e tessere colorate con l'iniziale. Font Selawik non incluso
  (nel repo Ampfin i font non sono tracciati); si usa Fira Sans.
- Fase 5: voce di menu, installazione, icona nello stile lunar-ui, notifica al cambio brano.
- Fase 6: qualità/transcodifica, impostazioni oltre a librerie e logout.
- Cache libreria in JSON, non SQLite (scelta di semplicità).

Di Ampfin non portati: unione artisti a mano, equalizzatore, DR meter, statistiche di ascolto,
mix, download offline. (Testi, coda modificabile, cuori, playlist, copertine e generi ci sono
dal 12/11/2026, vedi sopra.)

Rifiniture note della GUI:

- `rebuild_view` clona gli elenchi a ogni cambio pagina (15.000 brani in «Brani»): va bene
  ma si può evitare con indici.
- Nessuna istanza unica, nessuna scorciatoia da tastiera (spazio, frecce).
- La pagina artista non è aggiornata se l'id dell'artista unito cambia dopo un refresh.
- Il seek usa `KEY_UNIT`; su FLAC in streaming va provato.
- L'altezza degli elementi dell'elenco virtuale è fissa: se un testo va a capo, sfora. La
  sezione dei testi ha altezza fissa 250 px e mostra nove righe: una riga lunghissima va a capo
  e sfora.

## Git

`~/Work/ampfin-rs` non è un repository suo: è una cartella non tracciata dentro `~/Work`
(monorepo `lab`). Niente è stato committato. Decidere con l'utente se farne un repo a parte
(come `rtete` e `Pivot`).
