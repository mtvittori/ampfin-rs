//! Playback through GStreamer's playbin: streams from Jellyfin (with the Authorization header
//! the server wants) or local offline/cached `file://` paths, supports 10-band EQ via
//! `equalizer-10bands`, reliable seeking, and gapless playback.

use ampfin_core::stats::log_playback;
use gstreamer as gst;
use gstreamer::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub enum Event {
    /// The song that was queued as next has started, without a gap.
    Advanced,
    /// The song ended and nothing was queued.
    Ended,
    Error(String),
}

pub struct Player {
    playbin: gst::Element,
    eq: Option<gst::Element>,
    bus: gst::Bus,
    auth: Arc<Mutex<String>>,
    /// The URL playbin takes when the current song is about to end.
    next: Arc<Mutex<Option<String>>>,
    /// Set by the streaming thread when it took `next`.
    took_next: Arc<AtomicBool>,
}

impl Player {
    pub fn new() -> Result<Player, String> {
        gst::init().map_err(|e| e.to_string())?;
        let playbin = gst::ElementFactory::make("playbin").build().map_err(|e| e.to_string())?;
        // Audio only: an embedded cover is a video stream and would open a window.
        playbin.set_property_from_str("flags", "audio+soft-volume");

        // Attach 10-band equalizer audio-filter when gst-plugins-good provides it.
        let eq = gst::ElementFactory::make("equalizer-10bands").build().ok();
        if let Some(ref eq_el) = eq {
            playbin.set_property("audio-filter", eq_el);
        }

        let bus = playbin.bus().ok_or("playbin senza bus")?;
        let auth = Arc::new(Mutex::new(String::new()));
        let next: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let took_next = Arc::new(AtomicBool::new(false));

        let header = auth.clone();
        playbin.connect("source-setup", false, move |values| {
            let source = values.get(1)?.get::<gst::Element>().ok()?;
            let value = header.lock().unwrap().clone();
            if !value.is_empty() && source.find_property("extra-headers").is_some() {
                let headers = gst::Structure::builder("extra-headers").field("Authorization", value).build();
                source.set_property("extra-headers", headers);
            }
            None
        });
        let (queued, took) = (next.clone(), took_next.clone());
        playbin.connect("about-to-finish", false, move |values| {
            let playbin = values.first()?.get::<gst::Element>().ok()?;
            if let Some(uri) = queued.lock().unwrap().take() {
                playbin.set_property("uri", uri);
                took.store(true, Ordering::SeqCst);
            }
            None
        });
        Ok(Player { playbin, eq, bus, auth, next, took_next })
    }

    pub fn set_auth(&self, header: &str) {
        *self.auth.lock().unwrap() = header.to_string();
    }

    /// Applies 10-band EQ gains (dB, -12..+12) live without interrupting playback.
    pub fn set_eq(&self, gains: [f64; 10]) {
        let Some(eq) = &self.eq else { return };
        for (i, g) in gains.iter().enumerate() {
            let prop = format!("band{i}");
            eq.set_property(&prop, g.clamp(-12.0, 12.0));
        }
    }

    /// Starts `uri` from the beginning, dropping whatever was playing.
    pub fn play(&self, uri: &str) {
        let _ = self.playbin.set_state(gst::State::Null);
        // Drain stale EOS/Error messages from the previous stream so poll() never stops the new song.
        while self.bus.pop().is_some() {}
        self.took_next.store(false, Ordering::SeqCst);
        *self.next.lock().unwrap() = None;
        self.playbin.set_property("uri", uri);
        let _ = self.playbin.set_state(gst::State::Playing);
        let kind = if uri.starts_with("file://") { "local" } else { "stream" };
        log_playback(&format!("play ({kind})"));
    }

    pub fn is_stopped(&self) -> bool {
        self.playbin.current_state() == gst::State::Null
    }

    /// The song to go to when this one ends.
    pub fn set_next(&self, uri: Option<String>) {
        if !self.took_next.load(Ordering::SeqCst) {
            *self.next.lock().unwrap() = uri;
        }
    }

    pub fn pause(&self) {
        let _ = self.playbin.set_state(gst::State::Paused);
    }

    pub fn resume(&self) {
        let _ = self.playbin.set_state(gst::State::Playing);
    }

    pub fn stop(&self) {
        let _ = self.playbin.set_state(gst::State::Null);
        *self.next.lock().unwrap() = None;
        self.took_next.store(false, Ordering::SeqCst);
    }

    /// Seeks accurately first, falling back to key-unit seek if a stream rejects accurate seek.
    pub fn seek(&self, seconds: f64) {
        let position = gst::ClockTime::from_mseconds((seconds.max(0.0) * 1000.0) as u64);
        if self.playbin.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, position).is_err() {
            let _ = self.playbin.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, position);
        }
    }

    pub fn position(&self) -> Option<f64> {
        self.playbin.query_position::<gst::ClockTime>().map(|t| t.mseconds() as f64 / 1000.0)
    }

    pub fn set_volume(&self, volume: f64) {
        self.playbin.set_property("volume", volume.clamp(0.0, 1.0));
    }

    /// What happened since the last call.
    pub fn poll(&self) -> Vec<Event> {
        let mut events = Vec::new();
        while let Some(message) = self.bus.pop() {
            match message.view() {
                gst::MessageView::Eos(_) => {
                    log_playback("eos");
                    events.push(Event::Ended);
                }
                gst::MessageView::Error(e) => {
                    let msg = e.error().to_string();
                    log_playback(&format!("error: {msg}"));
                    events.push(Event::Error(msg));
                }
                gst::MessageView::StreamStart(_) => {
                    if self.took_next.swap(false, Ordering::SeqCst) {
                        log_playback("gapless advance");
                        events.push(Event::Advanced);
                    }
                }
                _ => {}
            }
        }
        events
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.playbin.set_state(gst::State::Null);
    }
}
