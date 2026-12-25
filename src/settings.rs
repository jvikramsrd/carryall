//! Persisted preferences and backup history (`<config dir>/Carryall/settings.json`).
//! Passwords are never stored.

use crate::core::{self, BackupRecord, Conflict};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Compression {
    Fast,
    #[default]
    Balanced,
    Smallest,
}

impl Compression {
    pub fn level(self) -> i32 {
        match self {
            Compression::Fast => 1,
            Compression::Balanced => 3,
            Compression::Smallest => 12,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SavedSource {
    pub label: String,
    pub path: PathBuf,
    pub on: bool,
    pub custom: bool,
    /// Names left out of this folder only (used by the settings folders of apps).
    #[serde(default)]
    pub excludes: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemePref,
    pub out_dir: Option<PathBuf>,
    pub compression: Compression,
    pub encrypt_default: bool,
    /// Store the list of installed apps in new backups.
    pub include_apps: bool,
    /// Build on the previous backup in the same folder: only new and changed files are stored.
    pub incremental: bool,
    pub excludes: Vec<String>,
    pub conflict: Conflict,
    pub sources: Vec<SavedSource>,
    pub history: Vec<BackupRecord>,
    /// Backups that were taken off the list. They would be found again in the backup folder otherwise.
    pub forgotten: Vec<PathBuf>,
    /// Size of everything on the screen, in percent.
    pub text_scale: u16,
    /// Places that get a copy of every backup.
    pub copies: Vec<crate::copies::CopyPlace>,
    /// What the newest backup was saved on (its drive may be unplugged now).
    pub last_spot: Option<crate::drives::Spot>,
    /// Warn when less than this many percent of the backup drive is free. 0 = never.
    pub low_space: u8,
    /// The first-start screen has been answered; it is never shown again.
    pub welcomed: bool,
}

/// No more than this many backups are listed, the newest ones.
pub const MAX_HISTORY: usize = 500;

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemePref::System,
            // a folder of its own: inside Documents every backup would hold the ones before it
            out_dir: dirs::home_dir().map(|h| h.join(crate::drives::FOLDER)),
            compression: Compression::Balanced,
            encrypt_default: false,
            include_apps: true,
            incremental: false,
            excludes: core::default_excludes(),
            conflict: Conflict::Overwrite,
            sources: Vec::new(),
            history: Vec::new(),
            forgotten: Vec::new(),
            text_scale: 100,
            copies: Vec::new(),
            last_spot: None,
            low_space: crate::space::DEFAULT_LIMIT,
            welcomed: false,
        }
    }
}

impl Settings {
    pub fn dir() -> Option<PathBuf> {
        if std::env::var_os("CARRYALL_SCREENSHOTS").is_some() || std::env::var_os("CARRYALL_SELFTEST").is_some() {
            return None; // screenshot mode never touches real settings
        }
        if let Some(d) = std::env::var_os("CARRYALL_CONFIG_DIR") {
            return Some(PathBuf::from(d));
        }
        dirs::config_dir().map(|d| d.join("Carryall"))
    }

    pub fn file() -> Option<PathBuf> {
        Self::dir().map(|d| d.join("settings.json"))
    }

    pub fn load() -> Self {
        let mut s = Self::file().map(|f| Self::read(&f)).unwrap_or_default();
        s.fill_sources();
        s
    }

    /// Settings that cannot be understood are put aside, not lost: the next save would replace them.
    fn read(file: &std::path::Path) -> Settings {
        let Ok(b) = fs::read(file) else { return Settings::default() };
        serde_json::from_slice(&b).unwrap_or_else(|_| {
            let _ = fs::write(file.with_extension("json.broken"), &b);
            Settings::default()
        })
    }

    /// Make sure every standard folder on this machine is listed (new installs, new folders).
    pub fn fill_sources(&mut self) {
        for std in core::standard_folders() {
            if !self.sources.iter().any(|s| !s.custom && s.label == std.label) {
                self.sources.push(SavedSource { label: std.label, path: std.path, on: true, custom: false, excludes: Vec::new() });
            }
        }
        // keys and app data are offered but never ticked for you
        for (label, path) in crate::secrets::found() {
            if !self.sources.iter().any(|s| !s.custom && s.label == label) {
                self.sources.push(SavedSource { label: label.to_string(), path, on: false, custom: false, excludes: Vec::new() });
            }
        }
        self.sources.retain(|s| s.custom || s.path.exists());
    }

    /// Atomic write: temp file then rename.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(file) = Self::file() else { return Ok(()) };
        if let Some(d) = file.parent() {
            fs::create_dir_all(d)?;
        }
        let tmp = file.with_extension("json.tmp");
        let mut f = fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut f, &serde_json::to_vec_pretty(self)?)?;
        let _ = f.sync_all(); // or a power cut could leave an empty file under the real name
        drop(f);
        fs::rename(tmp, file)
    }

    pub fn record_backup(&mut self, r: BackupRecord) {
        self.history.retain(|h| h.path != r.path);
        self.forgotten.retain(|p| *p != r.path);
        self.history.insert(0, r);
        self.history.truncate(MAX_HISTORY);
    }

    /// Take a backup off the list. The file stays.
    pub fn forget(&mut self, path: &std::path::Path) {
        self.history.retain(|h| h.path != path);
        if !self.forgotten.iter().any(|p| p == path) {
            self.forgotten.push(path.to_path_buf());
        }
    }

    pub fn forget_all(&mut self) {
        for h in std::mem::take(&mut self.history) {
            self.forget(&h.path);
        }
    }

    /// The largest of the newest backups in the backup folder: about what a new full backup needs.
    pub fn largest_recent(&self) -> u64 {
        self.history.iter().filter(|h| h.path.parent() == self.out_dir.as_deref()).take(crate::auto::RECENT).map(|h| h.archive_bytes).max().unwrap_or(0)
    }

    pub fn record_verify(&mut self, path: &std::path::Path, ok: bool) {
        if let Some(h) = self.history.iter_mut().find(|h| h.path == path) {
            h.last_verified_unix = Some(core::now_unix());
            h.verify_ok = Some(ok);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_that_cannot_be_read_are_put_aside() {
        let d = std::env::temp_dir().join(format!("pb-settings-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let f = d.join("settings.json");
        fs::write(&f, "{\"text_scale\": 120}").unwrap();
        assert_eq!(Settings::read(&f).text_scale, 120);
        assert!(!d.join("settings.json.broken").exists());
        fs::write(&f, "{\"text_scale\": 12").unwrap();
        assert_eq!(Settings::read(&f).text_scale, 100);
        assert_eq!(fs::read_to_string(d.join("settings.json.broken")).unwrap(), "{\"text_scale\": 12");
        let _ = fs::remove_dir_all(&d);
    }
}
