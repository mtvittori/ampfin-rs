//! File names on the iPod. They must come out exactly like the Mac app's, or a sync from
//! here would rename what the Mac wrote.

use super::{Format, Track};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

pub const MUSIC: &str = "/Musica";
pub const PLAYLISTS: &str = "/Playlists";
pub const MANIFEST: &str = "/Musica/.ampfin-ipod.json";

/// Rockbox's path limit is 260 bytes.
const MAX_PATH_BYTES: usize = 250;

/// A path from the volume root ("/Musica/…") as a real path.
pub fn on_volume(volume: &Path, path: &str) -> PathBuf {
    volume.join(path.trim_start_matches('/'))
}

/// Format characters (zero-width spaces, direction marks…): invisible, dropped like controls.
fn is_format_char(c: char) -> bool {
    matches!(c as u32, 0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E
        | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB)
}

fn trim(text: &str) -> String {
    text.trim().trim_end_matches(['.', ' ']).to_string()
}

/// One path component that FAT32 accepts: no `\ / : * ? " < > |` or control characters, no
/// trailing dots or spaces, at most `limit` characters, composed (NFC) like Rockbox shows it.
pub fn sanitize(name: &str, limit: usize) -> String {
    let cleaned: String = name
        .nfc()
        .map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() || is_format_char(c) { '_' } else { c })
        .collect();
    let mut cleaned = trim(&cleaned);
    if cleaned.chars().count() > limit {
        cleaned = trim(&cleaned.chars().take(limit).collect::<String>());
    }
    if cleaned.is_empty() {
        "_".into()
    } else {
        cleaned
    }
}

/// Folder of the album: "/Musica/<Artist>/<Year - Album>".
pub fn album_folder(track: &Track) -> String {
    let artist = sanitize(&track.album_artist, 100);
    let album = track.album.as_deref().filter(|a| !a.is_empty()).unwrap_or("Senza album");
    let folder = match track.year {
        Some(year) if year > 0 => format!("{year} - {album}"),
        _ => album.to_string(),
    };
    format!("{MUSIC}/{artist}/{}", sanitize(&folder, 100))
}

/// "03 Title", "02-03 Title" on a multi-disc album, just "Title" without a number.
pub fn stem(track: &Track) -> String {
    let mut prefix = String::new();
    if let Some(number) = track.track_number.filter(|n| *n > 0) {
        prefix = if track.disc_count > 1 {
            format!("{:02}-{:02} ", track.disc.unwrap_or(1), number)
        } else {
            format!("{number:02} ")
        };
    }
    prefix + &sanitize(&track.title, 100)
}

pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

pub fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map(|(_, name)| name).unwrap_or(path)
}

pub fn extension(path: &str) -> &str {
    let name = file_name(path);
    name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).map(|(_, ext)| ext).unwrap_or("")
}

pub fn without_extension(path: &str) -> &str {
    let ext = extension(path);
    if ext.is_empty() {
        path
    } else {
        &path[..path.len() - ext.len() - 1]
    }
}

pub fn lyrics_path(song: &str) -> String {
    format!("{}.lrc", without_extension(song))
}

/// The `._` companion macOS keeps for a file on the FAT32 volume.
pub fn apple_double(path: &str) -> String {
    format!("{}/._{}", parent(path), file_name(path))
}

/// Only paths this app writes are ever deleted or replaced.
pub fn is_ours(path: &str) -> bool {
    (path.starts_with("/Musica/") || path.starts_with("/Playlists/")) && !path.contains("/../") && !path.ends_with("/..")
}

/// Final path (without extension) for each song. Two songs that would get the same name
/// (FAT32 ignores case) get " (2)", " (3)"… The order is fixed, so a second sync names the
/// files the same way.
pub fn plan(tracks: &[Track], format: Format) -> Vec<(Track, String)> {
    let mut sorted: Vec<&Track> = tracks.iter().collect();
    sorted.sort_by_cached_key(|t| {
        (album_folder(t).to_lowercase(), t.disc.unwrap_or(0), t.track_number.unwrap_or(i32::MAX), t.title.to_lowercase(), t.id.clone())
    });
    let mut used: HashSet<String> = HashSet::new();
    sorted
        .into_iter()
        .map(|track| {
            let folder = album_folder(track);
            let ext = track.expected_extension(format);
            let mut stem = stem(track);
            // A long name is cut, keeping the number in front.
            while format!("{folder}/{stem}.{ext}").len() > MAX_PATH_BYTES && stem.chars().count() > 8 {
                let mut shorter = stem.clone();
                shorter.pop();
                stem = trim(&shorter);
            }
            let mut candidate = stem.clone();
            let mut n = 2;
            while !used.insert(format!("{folder}/{candidate}.{ext}").to_lowercase()) {
                candidate = format!("{stem} ({n})");
                n += 1;
            }
            (track.clone(), format!("{folder}/{candidate}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, number: Option<i32>) -> Track {
        Track {
            id: title.into(),
            title: title.into(),
            artist: "A".into(),
            album_artist: "Arctic Monkeys".into(),
            album: Some("AM".into()),
            album_id: None,
            genre: None,
            year: Some(2013),
            track_number: number,
            track_total: None,
            disc: None,
            disc_count: 1,
            container: Some("flac".into()),
            duration: 200.0,
            date_created: None,
        }
    }

    #[test]
    fn names() {
        assert_eq!(sanitize("AC/DC: Live?.", 100), "AC_DC_ Live_");
        assert_eq!(sanitize("  ...  ", 100), "_");
        let planned = plan(&[track("Do I Wanna Know?", Some(1)), track("do i wanna know?", Some(1))], Format::Original);
        assert_eq!(planned[0].1, "/Musica/Arctic Monkeys/2013 - AM/01 Do I Wanna Know_");
        assert_eq!(planned[1].1, "/Musica/Arctic Monkeys/2013 - AM/01 do i wanna know_ (2)");
        assert_eq!(extension("/a/b.c/01 x.flac"), "flac");
        assert_eq!(lyrics_path("/Musica/a/01 x.y.mp3"), "/Musica/a/01 x.y.lrc");
        assert!(is_ours("/Musica/a/b.mp3") && !is_ours("/Musica/../x") && !is_ours("/.rockbox/x"));
    }
}
