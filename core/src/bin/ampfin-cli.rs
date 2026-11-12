//! Ampfin from the terminal: log in, look at the library, sync the iPod.

use ampfin_core::api::{self, Accounts};
use ampfin_core::config::Config;
use ampfin_core::covers;
use ampfin_core::ipod::{self, sync, Manifest, Selection};
use ampfin_core::library::Library;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const HELP: &str = "ampfin-cli login <server> <utente>   accede (chiede la password)
ampfin-cli account add <utente>      aggiunge un altro utente: preferiti e playlist
ampfin-cli account list               utenti collegati
ampfin-cli account remove <utente>   toglie un utente
ampfin-cli library                    scarica la libreria e la riassume
ampfin-cli ipod status                iPod collegato e cosa c'è sopra
ampfin-cli ipod import                selezione = album già sull'iPod
ampfin-cli ipod plan                  cosa farebbe la sincronizzazione
ampfin-cli ipod sync                  sincronizza
ampfin-cli cover find <testo>         copertine su iTunes e Deezer
ampfin-cli cover set <album> <url|file>
                                      cambia la copertina sul server (serve un admin)
ampfin-cli playlist list              playlist sul server con il loro id
ampfin-cli playlist items <playlist>   brani di una playlist, con l'id della voce
ampfin-cli playlist new <nome> [brani…]
ampfin-cli playlist add <playlist> <brani…>
ampfin-cli playlist remove <playlist> <voci…>
ampfin-cli playlist delete <playlist>";

fn accounts(config: &Config) -> Result<Accounts, String> {
    if !config.is_logged_in() {
        return Err("non hai fatto l'accesso: ampfin-cli login <server> <utente>".into());
    }
    let accounts = config.clients();
    if accounts.is_empty() {
        return Err("token non trovato: rifai il login".into());
    }
    Ok(accounts)
}

async fn run(args: &[String]) -> Result<(), String> {
    let mut config = Config::load();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["login", server, user] => {
            let password = rpassword::prompt_password(format!("Password di {user}: ")).map_err(|e| e.to_string())?;
            let login = api::login(server, &config.device_id, user, &password).await.map_err(|e| e.to_string())?;
            config.server_url = api::normalize_server(server);
            config.username = login.user_name.clone();
            config.user_id = login.user_id;
            config.save().map_err(|e| e.to_string())?;
            config.store_token(&login.token);
            println!("Accesso fatto come {}.", login.user_name);
        }
        ["account", "add", user] => {
            if !config.is_logged_in() {
                return Err("fai prima l'accesso con il tuo utente".into());
            }
            let password = rpassword::prompt_password(format!("Password di {user}: ")).map_err(|e| e.to_string())?;
            let login = api::login(&config.server_url, &config.device_id, user, &password).await.map_err(|e| e.to_string())?;
            config.add_account(&login.user_name, &login.user_id);
            config.store_token_for(&login.user_name, &login.token);
            config.save().map_err(|e| e.to_string())?;
            println!("Aggiunto {}. Preferiti e playlist arrivano al prossimo aggiornamento della libreria.", login.user_name);
        }
        ["account", "list"] => {
            for account in config.all_accounts() {
                let token = if config.token_for(&account.username).is_some() { "token ok" } else { "senza token" };
                let main = if account.username == config.username { " (principale)" } else { "" };
                println!("{}{main}: {token}", account.username);
            }
        }
        ["account", "remove", user] => {
            if *user == config.username {
                return Err("è l'utente principale: per toglierlo usa il logout dall'app".into());
            }
            config.remove_account(user);
            config.save().map_err(|e| e.to_string())?;
            println!("Tolto {user}.");
        }
        ["library"] => {
            let library = Library::fetch(&accounts(&config)?, &config.disabled_libraries).await.map_err(|e| e.to_string())?;
            println!(
                "{} brani, {} album, {} artisti ({} sul server), {} album e {} brani preferiti",
                library.tracks.len(),
                library.albums.len(),
                library.artists().len(),
                library.raw_artists.len(),
                library.favorites.albums.len(),
                library.favorites.tracks.len()
            );
            let mut per_owner: std::collections::BTreeMap<&str, usize> = Default::default();
            for entry in &library.playlists {
                *per_owner.entry(entry.owner.as_str()).or_default() += 1;
            }
            for (owner, count) in per_owner {
                println!("  {count} playlist di {owner}");
            }
        }
        ["ipod", "status"] => {
            let volume = ipod::find_volume().ok_or("nessun iPod con Rockbox collegato")?;
            println!("{} su {} ({}): liberi {} di {}", volume.name, volume.root.display(), volume.device,
                ipod::size_text(volume.free as i64), ipod::size_text(volume.total as i64));
            match Manifest::read(&volume.root)? {
                Some(m) => println!("Messi da Ampfin: {} brani ({}), {} copertine, {} playlist",
                    m.items.len(), ipod::size_text(m.total_bytes()), m.covers.len(), m.playlists.len()),
                None => println!("Nessun brano messo da Ampfin."),
            }
            let selection = Selection::load();
            println!("Selezione: {} voci, formato {}, rimozione {}", selection.entries.len(), selection.format,
                if selection.remove_unselected { "accesa" } else { "spenta" });
        }
        ["ipod", "import"] => {
            let volume = ipod::find_volume().ok_or("nessun iPod con Rockbox collegato")?;
            let manifest = Manifest::read(&volume.root)?.ok_or("sull'iPod non c'è niente messo da Ampfin")?;
            let library = Library::fetch(&accounts(&config)?, &config.disabled_libraries).await.map_err(|e| e.to_string())?;
            let (entries, unknown) = sync::selection_from_manifest(&library, &manifest);
            let mut selection = Selection::load();
            let mut added = 0;
            for entry in entries {
                if !selection.contains(entry.kind, &entry.item_id) {
                    selection.entries.push(entry);
                    added += 1;
                }
            }
            selection.save();
            println!("{added} album aggiunti alla selezione ({unknown} brani dell'iPod non sono più in libreria).");
        }
        ["cover", "find", term] => {
            let found = covers::search(term).await;
            if found.is_empty() {
                println!("Nessun risultato per «{term}».");
            }
            for candidate in found {
                println!("{}  {}", candidate.line(), candidate.title.unwrap_or_default());
                println!("   {}", candidate.url);
            }
        }
        ["cover", "set", album, source] => {
            let api = accounts(&config)?.main().cloned().ok_or("token non trovato: rifai il login")?;
            if !api.is_administrator().await.map_err(|e| e.to_string())? {
                return Err("questo utente non è amministratore: Jellyfin lascia cambiare le copertine solo agli admin".into());
            }
            let data = if source.starts_with("http://") || source.starts_with("https://") {
                covers::fetch_image(source).await?
            } else {
                std::fs::read(source).map_err(|e| format!("non riesco a leggere {source}: {e}"))?
            };
            let jpeg = tokio::task::spawn_blocking(move || covers::to_jpeg(&data, 1500)).await.map_err(|e| e.to_string())??;
            println!("Copertina di {album}: un JPEG di {} KB.", jpeg.len() / 1024);
            api.set_cover(album, &jpeg).await.map_err(|e| e.to_string())?;
            println!("Fatto: la copertina è sul server, la vedono tutti i client.");
        }
        ["playlist", "list"] => {
            let api = accounts(&config)?.main().cloned().ok_or("token non trovato: rifai il login")?;
            for playlist in api.playlists().await.map_err(|e| e.to_string())? {
                println!("{:32}  {} ({} brani)", playlist.id, playlist.name, playlist.child_count.unwrap_or(0));
            }
        }
        ["playlist", "items", playlist] => {
            let api = accounts(&config)?.main().cloned().ok_or("token non trovato: rifai il login")?;
            for track in api.playlist_items(playlist).await.map_err(|e| e.to_string())? {
                println!("{:32}  {:32}  {}", track.playlist_item_id.as_deref().unwrap_or("?"), track.id, track.name);
            }
        }
        ["playlist", "new", name, items @ ..] => {
            let api = accounts(&config)?.main().cloned().ok_or("token non trovato: rifai il login")?;
            let ids: Vec<String> = items.iter().map(|s| s.to_string()).collect();
            let id = api.create_playlist(name, &ids).await.map_err(|e| e.to_string())?;
            println!("Playlist «{name}» creata ({id}), {} brani.", ids.len());
        }
        ["playlist", "add", playlist, items @ ..] => {
            if items.is_empty() {
                return Err("quali brani? ampfin-cli playlist add <playlist> <brano>…".into());
            }
            let api = accounts(&config)?.main().cloned().ok_or("token non trovato: rifai il login")?;
            let ids: Vec<String> = items.iter().map(|s| s.to_string()).collect();
            api.add_to_playlist(playlist, &ids).await.map_err(|e| e.to_string())?;
            println!("{} brani aggiunti alla playlist {playlist}.", ids.len());
        }
        ["playlist", "remove", playlist, entries @ ..] => {
            if entries.is_empty() {
                return Err("quali voci? ampfin-cli playlist items <playlist> le elenca".into());
            }
            let api = accounts(&config)?.main().cloned().ok_or("token non trovato: rifai il login")?;
            let ids: Vec<String> = entries.iter().map(|s| s.to_string()).collect();
            api.remove_from_playlist(playlist, &ids).await.map_err(|e| e.to_string())?;
            println!("{} voci tolte dalla playlist {playlist}.", ids.len());
        }
        ["playlist", "delete", playlist] => {
            let api = accounts(&config)?.main().cloned().ok_or("token non trovato: rifai il login")?;
            api.delete_playlist(playlist).await.map_err(|e| e.to_string())?;
            println!("Playlist {playlist} eliminata.");
        }
        ["ipod", action @ ("plan" | "sync")] => {
            let volume = ipod::find_volume().ok_or("nessun iPod con Rockbox collegato")?;
            let accounts = accounts(&config)?;
            let api = accounts.main().cloned().ok_or("token non trovato: rifai il login")?;
            let selection = Selection::load();
            println!("Leggo la libreria…");
            let library = Library::fetch(&accounts, &config.disabled_libraries).await.map_err(|e| e.to_string())?;
            let job = sync::resolve(&accounts, &library, &selection, &config.disabled_libraries)
                .await
                .map_err(|failed| format!("non riesco a leggere dal server: {}. Non tocco l'iPod.", failed.join(", ")))?;
            let manifest = Manifest::read(&volume.root)?.unwrap_or_default();
            let plan = sync::make_plan(&volume.root, &manifest, &job.tracks, selection.format, selection.remove_unselected);
            println!(
                "Selezionati {} brani: {} da copiare (~{}), {} da rinominare, {} da togliere, {} già a posto, {} lasciati sull'iPod.",
                job.tracks.len(), plan.additions.len(), ipod::size_text(plan.needed), plan.moves.len(),
                plan.removals.len(), plan.unchanged, plan.kept
            );
            if *action == "plan" {
                for (_, base, old) in plan.moves.iter().take(15) {
                    println!("  rinomina: {}\n        in: {base}.*", old.path);
                }
                for (track, base) in plan.additions.iter().take(15) {
                    println!("  copia: {base}.{}", track.expected_extension(selection.format));
                }
                for (_, item) in plan.removals.iter().take(15) {
                    println!("  toglie: {}", item.path);
                }
                return Ok(());
            }
            let progress = |p: sync::Progress| {
                if let Some(title) = p.current_title {
                    eprint!("\r\x1b[K{:?} {}/{} {title}", p.phase, p.done, p.total);
                }
            };
            let summary = sync::run(&volume.root, &api, &job, selection.format, selection.remove_unselected,
                Arc::new(AtomicBool::new(false)), &progress).await;
            eprintln!();
            println!("Aggiunti {}, rinominati {}, tolti {}, saltati {}.", summary.added, summary.renamed, summary.removed, summary.skipped);
            for error in &summary.errors {
                println!("  ! {error}");
            }
            if let Some(reason) = summary.stop_reason {
                return Err(reason);
            }
        }
        _ => println!("{HELP}"),
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args).await {
        eprintln!("Errore: {e}");
        std::process::exit(1);
    }
}
