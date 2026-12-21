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
    /// The first-start screen has been answered; it is never shown again.
    pub welcomed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemePref::System,
            out_dir: dirs::document_dir().or_else(dirs::home_dir),
            compression: Compression::Balanced,
            encrypt_default: false,
            include_apps: true,
            incremental: false,
            excludes: core::default_excludes(),
            conflict: Conflict::Overwrite,
            sources: Vec::new(),
            history: Vec::new(),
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
        let mut s: Settings = Self::file()
            .and_then(|f| fs::read(f).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        s.fill_sources();
        s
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
        fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default())?;
        fs::rename(tmp, file)
    }

    pub fn record_backup(&mut self, r: BackupRecord) {
        self.history.retain(|h| h.path != r.path);
        self.history.insert(0, r);
        self.history.truncate(200);
    }

    pub fn record_verify(&mut self, path: &std::path::Path, ok: bool) {
        if let Some(h) = self.history.iter_mut().find(|h| h.path == path) {
            h.last_verified_unix = Some(core::now_unix());
            h.verify_ok = Some(ok);
        }
    }
}
