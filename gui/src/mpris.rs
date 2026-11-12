//! MPRIS: media keys, `playerctl` and the bar's player widget. The D-Bus object lives on its
//! own thread; commands come back to the app through a channel read by a subscription.

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use mpris_server::{LoopStatus, Metadata, PlaybackStatus, Player, Time};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone)]
pub enum Command {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    /// Seconds, relative.
    Seek(f64),
    /// Seconds, absolute.
    SetPosition(f64),
    SetVolume(f64),
    Shuffle(bool),
    Repeat(bool),
    Raise,
}

pub enum Update {
    Track { id: String, title: String, artist: String, album: String, duration: f64, art: Option<String> },
    Playing(bool),
    Stopped,
    Position(f64),
    Seeked(f64),
    Volume(f64),
    Shuffle(bool),
    Repeat(bool),
}

static COMMANDS: OnceLock<Mutex<Option<UnboundedReceiver<Command>>>> = OnceLock::new();

/// The commands coming from D-Bus. Only the first call gets them.
pub fn commands() -> impl futures::Stream<Item = Command> {
    let receiver = COMMANDS.get().and_then(|slot| slot.lock().unwrap().take());
    match receiver {
        Some(receiver) => futures::future::Either::Left(receiver),
        None => futures::future::Either::Right(futures::stream::pending()),
    }
}

pub struct Handle {
    updates: async_channel::Sender<Update>,
}

impl Handle {
    pub fn send(&self, update: Update) {
        let _ = self.updates.try_send(update);
    }
}

pub fn start() -> Handle {
    let (command_tx, command_rx) = unbounded::<Command>();
    let _ = COMMANDS.set(Mutex::new(Some(command_rx)));
    let (update_tx, update_rx) = async_channel::unbounded::<Update>();
    std::thread::Builder::new()
        .name("mpris".into())
        .spawn(move || {
            if let Err(e) = futures::executor::block_on(serve(command_tx, update_rx)) {
                eprintln!("MPRIS non disponibile: {e}");
            }
        })
        .ok();
    Handle { updates: update_tx }
}

async fn serve(commands: UnboundedSender<Command>, updates: async_channel::Receiver<Update>) -> mpris_server::zbus::Result<()> {
    let player = Player::builder("ampfin")
        .identity("Ampfin")
        .desktop_entry("ampfin")
        .can_play(true)
        .can_pause(true)
        .can_go_next(true)
        .can_go_previous(true)
        .can_seek(true)
        .can_control(true)
        .can_raise(true)
        .build()
        .await?;
    let send = |command: Command| {
        let commands = commands.clone();
        move |_: &Player| {
            let _ = commands.unbounded_send(command.clone());
        }
    };
    player.connect_play(send(Command::Play));
    player.connect_pause(send(Command::Pause));
    player.connect_play_pause(send(Command::PlayPause));
    player.connect_stop(send(Command::Stop));
    player.connect_next(send(Command::Next));
    player.connect_previous(send(Command::Previous));
    player.connect_raise(send(Command::Raise));
    let tx = commands.clone();
    player.connect_seek(move |_, offset| {
        let _ = tx.unbounded_send(Command::Seek(offset.as_micros() as f64 / 1e6));
    });
    let tx = commands.clone();
    player.connect_set_position(move |_, _, position| {
        let _ = tx.unbounded_send(Command::SetPosition(position.as_micros() as f64 / 1e6));
    });
    let tx = commands.clone();
    player.connect_set_volume(move |_, volume| {
        let _ = tx.unbounded_send(Command::SetVolume(volume));
    });
    let tx = commands.clone();
    player.connect_set_shuffle(move |_, on| {
        let _ = tx.unbounded_send(Command::Shuffle(on));
    });
    let tx = commands.clone();
    player.connect_set_loop_status(move |_, status| {
        let _ = tx.unbounded_send(Command::Repeat(status != LoopStatus::None));
    });

    let micros = |seconds: f64| Time::from_micros((seconds * 1e6) as i64);
    let apply = async {
        while let Ok(update) = updates.recv().await {
            let _ = match update {
                Update::Track { id, title, artist, album, duration, art } => {
                    let mut metadata = Metadata::builder().title(title).artist([artist]).album(album).length(micros(duration)).build();
                    if let Ok(track_id) = mpris_server::TrackId::try_from(format!("/org/ampfin/track/{id}")) {
                        metadata.set_trackid(Some(track_id));
                    }
                    metadata.set_art_url(art);
                    player.set_position(Time::ZERO);
                    player.set_metadata(metadata).await
                }
                Update::Playing(true) => player.set_playback_status(PlaybackStatus::Playing).await,
                Update::Playing(false) => player.set_playback_status(PlaybackStatus::Paused).await,
                Update::Stopped => player.set_playback_status(PlaybackStatus::Stopped).await,
                Update::Position(seconds) => {
                    player.set_position(micros(seconds));
                    Ok(())
                }
                Update::Seeked(seconds) => {
                    player.set_position(micros(seconds));
                    player.seeked(micros(seconds)).await
                }
                Update::Volume(volume) => player.set_volume(volume).await,
                Update::Shuffle(on) => player.set_shuffle(on).await,
                Update::Repeat(on) => player.set_loop_status(if on { LoopStatus::Playlist } else { LoopStatus::None }).await,
            };
        }
    };
    futures::future::join(player.run(), apply).await;
    Ok(())
}
