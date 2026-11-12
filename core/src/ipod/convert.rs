//! What the iPod sync does to a file: lossless → AAC in an .m4a with iTunes tags, and the
//! album cover as a small baseline JPEG, which is what Rockbox can read.
//! The Mac app uses Apple's encoder; here it is FDK AAC through GStreamer when the plugin is
//! installed, otherwise ffmpeg's own encoder. ffmpeg writes the tags and puts the index first.

use std::path::Path;
use std::process::Stdio;
use std::sync::OnceLock;
use tokio::process::Command;

#[derive(Debug, Clone, Default)]
pub struct Tags {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub track_number: Option<i32>,
    pub track_total: Option<i32>,
    pub disc: Option<i32>,
    pub disc_total: Option<i32>,
}

#[derive(Debug, Clone)]
pub struct Probe {
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
}

async fn run(command: &mut Command) -> Result<Vec<u8>, String> {
    let name = command.as_std().get_program().to_string_lossy().into_owned();
    let out = command
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("{name} non parte ({e})"))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr);
        Err(format!("{name}: {}", stderr.lines().last().unwrap_or("errore").trim()))
    }
}

/// Codec, rate and channels of the first audio stream.
pub async fn probe(file: &Path) -> Result<Probe, String> {
    let out = run(Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_name,sample_rate,channels", "-of", "default=noprint_wrappers=1"])
        .arg(file))
    .await?;
    let text = String::from_utf8_lossy(&out);
    let get = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().to_string());
    Ok(Probe {
        codec: get("codec_name").ok_or("il file non ha tracce audio leggibili")?,
        sample_rate: get("sample_rate").and_then(|v| v.parse().ok()).unwrap_or(44_100),
        channels: get("channels").and_then(|v| v.parse().ok()).unwrap_or(2),
    })
}

/// Codecs that lose nothing: these are the ones converted to AAC.
pub async fn is_lossless(file: &Path, container: Option<&str>) -> bool {
    let container = container.map(str::to_lowercase).unwrap_or_default();
    if ["flac", "alac", "wav", "wave", "aif", "aiff", "ape", "wv", "wavpack"].contains(&container.as_str()) {
        return true;
    }
    // An .m4a can hold ALAC or AAC: look inside.
    if !["m4a", "mp4"].contains(&container.as_str()) {
        return false;
    }
    match probe(file).await {
        Ok(p) => p.codec == "alac" || p.codec == "flac" || p.codec.starts_with("pcm_"),
        Err(_) => false,
    }
}

/// Whether GStreamer has the FDK AAC encoder.
pub fn has_fdk() -> bool {
    static FDK: OnceLock<bool> = OnceLock::new();
    *FDK.get_or_init(|| {
        std::process::Command::new("gst-inspect-1.0")
            .args(["--exists", "fdkaacenc"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

pub fn encoder_name() -> &'static str {
    if has_fdk() {
        "FDK AAC"
    } else {
        "ffmpeg AAC"
    }
}

/// A `gst-launch` property with a path in it. gst-launch reads the pipeline as a list of
/// arguments (one token each), not as one string: a token may contain spaces, quotes don't
/// work, so the path goes in as it is.
fn location(path: &Path) -> std::ffi::OsString {
    let mut value = std::ffi::OsString::from("location=");
    value.push(path);
    value
}

/// Decodes `source` and writes it as AAC at `bitrate` (bits per second) into `destination`.
/// Keeps the sample rate up to 48 kHz, otherwise 44.1 kHz; stereo (a mono file stays mono).
pub async fn convert_to_aac(source: &Path, destination: &Path, bitrate: u32, tags: &Tags) -> Result<(), String> {
    let info = probe(source).await?;
    let rate = if info.sample_rate <= 48_000 { info.sample_rate } else { 44_100 };
    let channels = info.channels.clamp(1, 2);
    // The bitrate is for a stereo pair.
    let bitrate = if channels == 1 { bitrate / 2 } else { bitrate };
    let _ = tokio::fs::remove_file(destination).await;

    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.args(["-v", "error", "-nostdin", "-y"]);
    let mut raw = destination.as_os_str().to_owned();
    raw.push(".enc.m4a");
    let raw = std::path::PathBuf::from(raw);

    if has_fdk() {
        let caps = format!("audio/x-raw,rate={rate},channels={channels}");
        let bitrate = bitrate.to_string();
        let encoded = run(Command::new("gst-launch-1.0")
            .arg("-q")
            .arg("filesrc")
            .arg(location(source))
            .args(["!", "decodebin", "!", "audioconvert", "!", "audioresample", "quality=10", "!"])
            .arg(caps)
            .args(["!", "fdkaacenc"])
            .arg(format!("bitrate={bitrate}"))
            .args(["!", "mp4mux", "!", "filesink"])
            .arg(location(&raw)))
            .await;
        if let Err(e) = encoded {
            let _ = tokio::fs::remove_file(&raw).await;
            return Err(e);
        }
        ffmpeg.arg("-i").arg(&raw).args(["-map", "0:a:0", "-c", "copy"]);
    } else {
        ffmpeg
            .arg("-i")
            .arg(source)
            .args(["-map", "0:a:0", "-vn", "-c:a", "aac"])
            .args(["-b:a", &bitrate.to_string(), "-ar", &rate.to_string(), "-ac", &channels.to_string()]);
    }

    // iTunes-style atoms, which is what Rockbox's m4a reader looks for.
    let mut meta = |key: &str, value: Option<String>| {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            ffmpeg.arg("-metadata").arg(format!("{key}={value}"));
        }
    };
    let of = |n: Option<i32>, total: Option<i32>| {
        n.filter(|n| *n > 0).map(|n| match total.filter(|t| *t > 0) {
            Some(total) => format!("{n}/{total}"),
            None => n.to_string(),
        })
    };
    meta("title", Some(tags.title.clone()));
    meta("artist", tags.artist.clone());
    meta("album", tags.album.clone());
    meta("album_artist", tags.album_artist.clone());
    meta("genre", tags.genre.clone());
    meta("date", tags.year.filter(|y| *y > 0).map(|y| y.to_string()));
    meta("track", of(tags.track_number, tags.track_total));
    meta("disc", of(tags.disc, tags.disc_total));
    // moov first: Rockbox reads the file front to back and can't start a song whose index is at the end.
    ffmpeg.args(["-map_metadata", "-1", "-movflags", "+faststart", "-f", "mp4"]).arg(destination);
    let result = run(&mut ffmpeg).await;
    let _ = tokio::fs::remove_file(&raw).await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(destination).await;
    }
    result.map(|_| ())
}

/// A baseline JPEG of at most `side` pixels on its longer side (Rockbox can't read
/// progressive JPEGs; the encoder here only writes baseline).
pub fn cover_jpeg(data: &[u8], side: u32) -> Result<Vec<u8>, String> {
    let image = image::load_from_memory(data).map_err(|_| "copertina non leggibile".to_string())?;
    let image = if image.width() > side || image.height() > side {
        image.resize(side, side, image::imageops::FilterType::Lanczos3)
    } else {
        image
    };
    let mut out = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
    image.to_rgb8().write_with_encoder(encoder).map_err(|e| e.to_string())?;
    Ok(out)
}
