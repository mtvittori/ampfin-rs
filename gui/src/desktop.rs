//! Linux / Omarchy desktop integration:
//! - Single-instance lock (`flock` + `hyprctl dispatch focuswindow class:ampfin`)
//! - Desktop notifications on track change (`notify-send` with synchronous replace hint)
//! - Native XDG Desktop Portal file picker (`org.freedesktop.portal.FileChooser` via `zbus`)

use futures::StreamExt;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

/// Acquires an exclusive non-blocking lock for Ampfin.
/// If another instance already holds it, attempts to focus the running Hyprland window and returns `None`.
pub fn acquire_single_instance() -> Option<File> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let lock_path = dir.join("ampfin.lock");
    let file = OpenOptions::new().create(true).read(true).write(true).open(&lock_path).ok()?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        Some(file)
    } else {
        let _ = Command::new("hyprctl")
            .args(["dispatch", "focuswindow", "class:ampfin"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        None
    }
}

/// Sends a non-blocking desktop notification via `notify-send` replacing any previous Now Playing toast.
pub fn notify_track(title: &str, subtitle: &str, cover: Option<&Path>) {
    let mut cmd = Command::new("notify-send");
    cmd.args([
        "-a",
        "Ampfin",
        "-u",
        "low",
        "-t",
        "4000",
        "-h",
        "string:x-canonical-private-synchronous:ampfin-nowplaying",
    ]);
    if let Some(path) = cover.filter(|p| p.exists()) {
        cmd.arg("-i").arg(path);
    } else {
        cmd.args(["-i", "ampfin"]);
    }
    cmd.arg("--").arg(title).arg(subtitle);
    let _ = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

/// Converts a local filesystem path into a valid percent-encoded `file://` URI for GStreamer.
pub fn path_to_file_uri(path: &Path) -> String {
    let s = path.to_string_lossy();
    let mut out = String::from("file://");
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn decode_file_uri(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://")?;
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
}

/// Opens a native XDG Desktop Portal `FileChooser.OpenFile` dialog.
pub async fn pick_open_file(title: &str, filter_label: &str, patterns: &[&str]) -> Option<PathBuf> {
    let conn = zbus::Connection::session().await.ok()?;
    let token = format!("ampfin_open_{}", std::process::id());
    let sender = conn.unique_name()?.as_str().trim_start_matches(':').replace('.', "_");
    let expected_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");

    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.Request")
        .ok()?
        .member("Response")
        .ok()?
        .path(expected_path.as_str())
        .ok()?
        .build();
    let mut stream = zbus::MessageStream::for_match_rule(rule, &conn, Some(4)).await.ok()?;

    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("modal", Value::from(true));
    if !patterns.is_empty() {
        let filter_rules: Vec<(u32, &str)> = patterns.iter().map(|&p| (0u32, p)).collect();
        let filters: Vec<(&str, Vec<(u32, &str)>)> = vec![(filter_label, filter_rules)];
        options.insert("filters", Value::from(filters));
    }

    let reply = conn
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.FileChooser"),
            "OpenFile",
            &("", title, options),
        )
        .await
        .ok()?;
    let _req_path: ObjectPath<'_> = reply.body().deserialize().ok()?;

    let msg = stream.next().await?.ok()?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().ok()?;
    if code != 0 {
        return None;
    }
    let uris_val = results.get("uris")?;
    let uris: Vec<String> = uris_val.try_clone().ok()?.try_into().ok()?;
    uris.first().and_then(|u| decode_file_uri(u))
}

/// Opens a native XDG Desktop Portal `FileChooser.SaveFile` dialog.
pub async fn pick_save_file(title: &str, current_name: &str) -> Option<PathBuf> {
    let conn = zbus::Connection::session().await.ok()?;
    let token = format!("ampfin_save_{}", std::process::id());
    let sender = conn.unique_name()?.as_str().trim_start_matches(':').replace('.', "_");
    let expected_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");

    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.Request")
        .ok()?
        .member("Response")
        .ok()?
        .path(expected_path.as_str())
        .ok()?
        .build();
    let mut stream = zbus::MessageStream::for_match_rule(rule, &conn, Some(4)).await.ok()?;

    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(token.as_str()));
    options.insert("modal", Value::from(true));
    options.insert("current_name", Value::from(current_name));

    let reply = conn
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.FileChooser"),
            "SaveFile",
            &("", title, options),
        )
        .await
        .ok()?;
    let _req_path: ObjectPath<'_> = reply.body().deserialize().ok()?;

    let msg = stream.next().await?.ok()?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().ok()?;
    if code != 0 {
        return None;
    }
    let uris_val = results.get("uris")?;
    let uris: Vec<String> = uris_val.try_clone().ok()?.try_into().ok()?;
    uris.first().and_then(|u| decode_file_uri(u))
}
