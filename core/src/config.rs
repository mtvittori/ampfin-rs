//! Where things live on disk, the saved login and the token.
//! The token goes in the keyring through `secret-tool` (like `ha-token`); a 0600 file is
//! the fallback when there is no keyring.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into()))
}

pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
    base.join("ampfin")
}

pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".cache"));
    base.join("ampfin")
}

/// Writes through a temporary file, so a crash never leaves half a file.
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Another Jellyfin user whose favorites, playlists and listening the app reads too. The
/// password is never kept: only the token, in the keyring, with the same scheme as the main
/// account (`<user>@<server>`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Account {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub user_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub user_id: String,
    /// The other users, read-only: their hearts and playlists end up on the iPod too.
    #[serde(default)]
    pub accounts: Vec<Account>,
    /// Stable for this install: Jellyfin ties the session to it.
    #[serde(default)]
    pub device_id: String,
    /// Ids of the music libraries switched off.
    #[serde(default)]
    pub disabled_libraries: Vec<String>,
    #[serde(default = "default_volume")]
    pub volume: f64,
    #[serde(default)]
    pub quality: crate::info::StreamQuality,
    #[serde(default)]
    pub eq: crate::eq::EqConfig,
    #[serde(default = "default_true")]
    pub notifications: bool,
    #[serde(default = "default_true")]
    pub album_color_bg: bool,
    #[serde(default = "default_true")]
    pub dr_player_badge: bool,
    #[serde(default)]
    pub dr_badge_style: crate::dr::DrBadgeStyle,
    #[serde(default)]
    pub song_cache: crate::cache::SongCacheConfig,
    #[serde(default = "default_true")]
    pub ipod_skip_duplicates: bool,
}

fn default_volume() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

impl Config {
    fn path() -> PathBuf {
        config_dir().join("config.json")
    }

    pub fn load() -> Config {
        let mut config: Config = std::fs::read(Self::path())
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        if config.volume <= 0.0 && config.server_url.is_empty() {
            config.volume = 1.0;
            config.notifications = true;
            config.album_color_bg = true;
            config.dr_player_badge = true;
            config.ipod_skip_duplicates = true;
        }
        if config.device_id.is_empty() {
            config.device_id = new_device_id();
            let _ = config.save();
        }
        config
    }

    pub fn save(&self) -> std::io::Result<()> {
        write_atomic(&Self::path(), &serde_json::to_vec_pretty(self).unwrap_or_default())
    }

    pub fn is_logged_in(&self) -> bool {
        !self.server_url.is_empty() && !self.user_id.is_empty()
    }

    /// The main account and the other users, main first.
    pub fn all_accounts(&self) -> Vec<Account> {
        let mut list = Vec::new();
        if !self.user_id.is_empty() {
            list.push(Account { username: self.username.clone(), user_id: self.user_id.clone() });
        }
        for account in &self.accounts {
            if account.username != self.username && !account.user_id.is_empty() && !list.iter().any(|a| a.username == account.username) {
                list.push(account.clone());
            }
        }
        list
    }

    /// Adds a user (or refreshes it) and keeps the other ones.
    pub fn add_account(&mut self, username: &str, user_id: &str) {
        self.accounts.retain(|a| a.username != username);
        if username != self.username {
            self.accounts.push(Account { username: username.to_string(), user_id: user_id.to_string() });
        }
    }

    pub fn remove_account(&mut self, username: &str) {
        self.accounts.retain(|a| a.username != username);
        self.forget_token_for(username);
    }

    fn account_key(&self, username: &str) -> String {
        format!("{username}@{}", self.server_url)
    }

    /// The token of any account. The main one has `token` from older versions as a fallback.
    pub fn token_for(&self, username: &str) -> Option<String> {
        if let Ok(out) = Command::new("secret-tool")
            .args(["lookup", "service", "ampfin", "account", &self.account_key(username)])
            .stderr(Stdio::null())
            .output()
        {
            let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if out.status.success() && !token.is_empty() {
                return Some(token);
            }
        }
        let mut files = vec![token_file_for(username)];
        if username == self.username {
            files.push(token_file());
        }
        files.iter().find_map(|path| {
            std::fs::read_to_string(path).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
        })
    }

    pub fn token(&self) -> Option<String> {
        self.token_for(&self.username)
    }

    pub fn store_token_for(&self, username: &str, token: &str) {
        let stored = Command::new("secret-tool")
            .args(["store", "--label=Ampfin (Jellyfin)", "service", "ampfin", "account", &self.account_key(username)])
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .and_then(|mut child| {
                if let Some(stdin) = child.stdin.as_mut() {
                    stdin.write_all(token.as_bytes())?;
                }
                child.wait()
            })
            .map(|status| status.success())
            .unwrap_or(false);
        if stored {
            let _ = std::fs::remove_file(token_file_for(username));
            if username == self.username {
                let _ = std::fs::remove_file(token_file());
            }
            return;
        }
        use std::os::unix::fs::OpenOptionsExt;
        let _ = std::fs::create_dir_all(config_dir());
        if let Ok(mut file) = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(token_file_for(username)) {
            let _ = file.write_all(token.as_bytes());
        }
    }

    pub fn store_token(&self, token: &str) {
        self.store_token_for(&self.username, token);
    }

    pub fn forget_token_for(&self, username: &str) {
        let _ = Command::new("secret-tool")
            .args(["clear", "service", "ampfin", "account", &self.account_key(username)])
            .stderr(Stdio::null())
            .status();
        let _ = std::fs::remove_file(token_file_for(username));
        if username == self.username {
            let _ = std::fs::remove_file(token_file());
        }
    }

    pub fn forget_token(&self) {
        self.forget_token_for(&self.username);
    }
}

fn token_file() -> PathBuf {
    config_dir().join("token")
}

fn token_file_for(username: &str) -> PathBuf {
    let clean: String = username.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    config_dir().join(format!("token-{clean}"))
}

fn new_device_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/uuid")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| format!("ampfin-{}", std::process::id()))
}

/// The machine's name, shown in Jellyfin's device list.
pub fn device_name() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Linux".into())
}
