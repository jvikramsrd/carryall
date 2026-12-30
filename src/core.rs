//! Backup / restore engine.
//!
//! An archive is a zstd-compressed tar stream (optionally wrapped by `crypto`):
//!
//! ```text
//! carryall.json   header: who/when/what + totals  (first, so previews are instant)
//! apps.json          optional inventory of installed apps (see `apps`)
//! <Label>/<path>…    the files, `/`-separated so archives move between Windows and Linux
//! manifest.json      SHA-256 of every file             (last, written once hashes are known)
//! ```
//!
//! Every file is read exactly once: it is hashed while it streams into the archive.
//! Restore and verify are also single-pass and check hashes against the manifest at the end.

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

use crate::crypto;

pub const HEADER: &str = "carryall.json";
pub const MANIFEST: &str = "manifest.json";
pub const APPS: &str = "apps.json";
const FORMAT_VERSION: u32 = 2;
/// Incremental backups only make sense to readers that understand `parents`; they carry this newer number so a
/// reader that is too old can say so instead of quietly restoring part of the files.
const INCREMENTAL_VERSION: u32 = 3;

/// The header, app list and checksum list are loaded into memory. A damaged or hostile archive must not be
/// able to make that unbounded, so anything larger than these limits is refused before it is read.
const MAX_HEADER: u64 = 8 << 20;
const MAX_APPS: u64 = 64 << 20;
// The checksum list has one entry per file (about 150 bytes plus the path's length, in JSON): 16 GiB is far beyond
// any real backup and only guards against a damaged size field. The old 1 GiB limit refused to verify or restore an
// archive of 1.8 million files with 500-character paths, although the backup itself had been written.
const MAX_MANIFEST: u64 = 16 << 30;
// ...but a few kilobytes of compressed zeros can expand to 16 GiB, so the limit also depends on the size of the archive.
// Checksums hardly compress (32 random bytes per file), so a real list is nowhere near 100 times its archive.
const MIN_MANIFEST_LIMIT: u64 = 256 << 20;
/// Long file names and similar tar records are read into memory by the tar library, without a limit of its own.
const MAX_TAR_RECORD: u64 = 1 << 20;

fn manifest_limit(archive: &Path) -> u64 {
    fs::metadata(archive).map_or(0, |m| m.len()).saturating_mul(100).clamp(MIN_MANIFEST_LIMIT, MAX_MANIFEST)
}

// ---------------------------------------------------------------------------
// Data types
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct LabelInfo {
    pub name: String,
    pub files: u64,
    pub bytes: u64,
}

/// Written first in every archive.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Header {
    pub version: u32,
    pub created_unix: u64,
    pub source_os: String,
    pub hostname: String,
    pub user: String,
    pub labels: Vec<LabelInfo>,
    pub files: u64,
    pub bytes: u64,
    #[serde(default)]
    pub has_apps: bool,
    /// Random identifier of this very archive, so a later backup (or a restore) can tell it from any other file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Incremental backups only: how many earlier backups this one builds on in a row.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub depth: u32,
    /// Incremental backups only: the earlier backups that hold the files that are not stored in this one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<ParentRef>,
    /// Incremental backups only: how much is stored in this archive itself (`files` and `bytes` count everything
    /// a restore will produce).
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub stored_files: u64,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub stored_bytes: u64,
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}
fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// An earlier backup that an incremental backup needs, found by its file name (next to the newer one) and
/// recognised by its id.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ParentRef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub created_unix: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    /// Modification time (seconds since 1970) when the file was backed up; the next incremental backup compares
    /// size and time to see what changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime: Option<u64>,
    /// Sub-second nanoseconds of `mtime`, so same-second edits on modern filesystems are detected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime_nsec: Option<u32>,
    /// Incremental backups: the id of the archive that holds this file's data (None = this archive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_in: Option<String>,
}

/// Written last in every archive.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Manifest {
    pub version: u32,
    pub created_unix: u64,
    pub source_os: String,
    pub hostname: String,
    pub user: String,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug)]
pub struct Source {
    pub label: String,
    pub path: PathBuf,
    /// Extra names to leave out of this folder only (on top of the exclusions for the whole backup).
    pub excludes: Vec<String>,
}

/// One finished backup, as remembered in the app's history.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct BackupRecord {
    pub path: PathBuf,
    pub created_unix: u64,
    pub files: u64,
    pub bytes: u64,
    pub archive_bytes: u64,
    pub encrypted: bool,
    pub labels: Vec<String>,
    #[serde(default)]
    pub last_verified_unix: Option<u64>,
    #[serde(default)]
    pub verify_ok: Option<bool>,
    /// Built on an earlier backup: it only holds what changed, and needs the earlier ones to restore everything.
    #[serde(default)]
    pub incremental: bool,
    /// Found in a backup folder, not made by pressing the button in the app. `files` and `bytes` are 0 when unknown.
    #[serde(default)]
    pub found: bool,
}

impl BackupRecord {
    /// Made by a schedule (they put the time in the name in a way of their own).
    pub fn automatic(&self) -> bool {
        self.path.file_name().and_then(|n| n.to_str()).is_some_and(|n| crate::auto::stamp_of(n).is_some())
    }

    /// The folders it holds, or where it came from when an encrypted file does not tell.
    pub fn title(&self) -> String {
        match (self.automatic(), self.labels.is_empty()) {
            (true, true) => "Automatic backup".into(),
            (true, false) => format!("Automatic · {}", self.labels.join(", ")),
            (false, true) => "Found in your backup folder".into(),
            (false, false) => self.labels.join(", "),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Conflict {
    #[default]
    Overwrite,
    Skip,
    KeepBoth,
}

pub struct BackupOptions {
    pub sources: Vec<Source>,
    pub out: PathBuf,
    pub password: Option<String>,
    pub level: i32,
    pub excludes: Vec<String>,
    /// Installed-app inventory to store in the archive (scan it first with `apps::scan`).
    pub apps: Option<crate::apps::Inventory>,
    /// An earlier backup to build on: only files that are new or changed since then are stored. The same password
    /// opens it (if it is encrypted). It must stay where it is: a restore needs it.
    pub base: Option<PathBuf>,
}

impl Drop for BackupOptions {
    fn drop(&mut self) {
        if let Some(p) = &mut self.password {
            zeroize::Zeroize::zeroize(p);
        }
    }
}

#[derive(Clone, Default)]
pub struct RestoreOptions {
    pub archive: PathBuf,
    pub dest: PathBuf,
    /// Put well-known labels (Documents, Pictures…) into this machine's own folders.
    pub standard: bool,
    pub password: Option<String>,
    /// Only restore these labels (None = everything).
    pub labels: Option<Vec<String>>,
    /// Only restore these files and folders, named as in the archive: `Documents/Work/plan.docx` (None = everything).
    pub paths: Option<Vec<String>>,
    /// Stop before writing anything when the drive looks too small.
    pub check_space: bool,
    pub conflict: Conflict,
    /// Also write a readable list of the apps that were on the old computer (when the archive has one).
    pub save_app_list: bool,
    /// Where to look for the earlier backups an incremental backup builds on, besides the folder it is in.
    /// A folder is searched by file name; a file is tried directly.
    pub bases: Vec<PathBuf>,
}

impl Drop for RestoreOptions {
    fn drop(&mut self) {
        if let Some(p) = &mut self.password {
            zeroize::Zeroize::zeroize(p);
        }
    }
}

/// Result of a finished job.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub title: String,
    pub message: String,
    pub path: Option<PathBuf>,
    pub record: Option<BackupRecord>,
    pub warnings: usize,
    /// Where the readable list of apps from the old computer was written (restore only).
    pub app_list: Option<PathBuf>,
    /// The places that got a copy of this backup.
    pub copied: Vec<String>,
}

// ---------------------------------------------------------------------------
// Progress / job plumbing (lock-free counters the UI polls every frame)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Preparing = 0,
    Scanning = 1,
    Archiving = 2,
    Restoring = 3,
    Verifying = 4,
    Finalizing = 5,
    Copying = 6,
}

impl Phase {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Phase::Scanning,
            2 => Phase::Archiving,
            3 => Phase::Restoring,
            4 => Phase::Verifying,
            5 => Phase::Finalizing,
            6 => Phase::Copying,
            _ => Phase::Preparing,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Phase::Preparing => "Preparing",
            Phase::Scanning => "Scanning folders",
            Phase::Archiving => "Compressing and saving",
            Phase::Restoring => "Restoring files",
            Phase::Copying => "Making a second copy",
            Phase::Verifying => "Checking files",
            Phase::Finalizing => "Finishing up",
        }
    }
}

#[derive(Default)]
pub struct Progress {
    pub bytes_done: AtomicU64,
    pub bytes_total: AtomicU64,
    pub files_done: AtomicU64,
    pub files_total: AtomicU64,
    phase: AtomicU8,
    item: Mutex<String>,
}

impl Progress {
    pub fn set_phase(&self, p: Phase) {
        self.phase.store(p as u8, Ordering::Relaxed);
    }
    pub fn phase(&self) -> Phase {
        Phase::from_u8(self.phase.load(Ordering::Relaxed))
    }
    pub fn set_item(&self, s: &str) {
        if let Ok(mut i) = self.item.lock() {
            i.clear();
            i.push_str(s);
        }
    }
    pub fn item(&self) -> String {
        self.item.lock().map(|i| i.clone()).unwrap_or_default()
    }
    fn add_bytes(&self, n: u64) {
        self.bytes_done.fetch_add(n, Ordering::Relaxed);
    }
    fn file_done(&self) {
        self.files_done.fetch_add(1, Ordering::Relaxed);
    }
    pub fn set_totals(&self, files: u64, bytes: u64) {
        self.files_total.store(files, Ordering::Relaxed);
        self.bytes_total.store(bytes, Ordering::Relaxed);
    }
}

pub enum Msg {
    Log(String),
    Done(Box<Report>),
    Failed(String),
}

pub struct Job {
    pub tx: Sender<Msg>,
    pub cancel: Arc<AtomicBool>,
    pub progress: Arc<Progress>,
}

impl Job {
    pub fn log(&self, s: impl Into<String>) {
        let _ = self.tx.send(Msg::Log(s.into()));
    }
    pub fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!("Cancelled");
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Folders, exclusions, scanning
// ---------------------------------------------------------------------------

pub const STANDARD_LABELS: [&str; 6] = ["Documents", "Pictures", "Music", "Videos", "Desktop", "Downloads"];

fn standard_target(label: &str) -> Option<PathBuf> {
    match label {
        "Documents" => dirs::document_dir(),
        "Pictures" => dirs::picture_dir(),
        "Music" => dirs::audio_dir(),
        "Videos" => dirs::video_dir(),
        "Desktop" => dirs::desktop_dir(),
        "Downloads" => dirs::download_dir(),
        _ => crate::secrets::restore_dir(label),
    }
}

/// Well-known user folders that exist on this machine.
pub fn standard_folders() -> Vec<Source> {
    STANDARD_LABELS
        .iter()
        .filter_map(|l| standard_target(l).filter(|p| p.is_dir()).map(|path| Source { label: l.to_string(), path, excludes: Vec::new() }))
        .collect()
}

pub fn default_excludes() -> Vec<String> {
    [
        "node_modules",
        ".git",
        "__pycache__",
        ".cache",
        "*.tmp",
        "~$*",
        "Thumbs.db",
        "desktop.ini",
        ".DS_Store",
        "$RECYCLE.BIN",
        ".Trash-*",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Case-insensitive `*` / `?` patterns matched against a single file or folder name.
pub struct Excludes(Vec<Vec<char>>);

impl Excludes {
    pub fn new(patterns: &[String]) -> Self {
        Excludes(
            patterns
                .iter()
                .map(|p| p.trim())
                .filter(|p| !p.is_empty())
                .map(|p| p.to_lowercase().chars().collect())
                .collect(),
        )
    }
    pub fn matches(&self, name: &str) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let n: Vec<char> = name.to_lowercase().chars().collect();
        self.0.iter().any(|p| wildcard(p, &n))
    }
}

fn wildcard(p: &[char], s: &[char]) -> bool {
    // Iterative glob match with backtracking on the last '*'.
    let (mut pi, mut si) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = si;
            pi += 1;
        } else if let Some(st) = star {
            pi = st + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn walk<'a>(root: &'a Path, ex: &'a Excludes) -> impl Iterator<Item = std::result::Result<walkdir::DirEntry, walkdir::Error>> + 'a {
    WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(move |e| e.depth() == 0 || !ex.matches(&e.file_name().to_string_lossy()))
}

/// Count files and bytes in one folder (honouring exclusions). Used for live size estimates.
pub fn scan_folder(path: &Path, excludes: &[String], cancel: &AtomicBool) -> (u64, u64) {
    let ex = Excludes::new(excludes);
    let (mut files, mut bytes) = (0u64, 0u64);
    for ent in walk(path, &ex).flatten() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if ent.file_type().is_file() {
            files += 1;
            bytes += ent.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    (files, bytes)
}

// ---------------------------------------------------------------------------
// Backup
// ---------------------------------------------------------------------------

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn os_name() -> String {
    std::env::consts::OS.to_string()
}

fn host() -> String {
    hostname::get().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default()
}

fn user() -> String {
    std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default()
}

struct Planned {
    path: PathBuf,
    name: String,
    size: u64,
    mtime: Option<u64>,
    mtime_nsec: Option<u32>,
    /// Incremental backups: the entry of the earlier backup that still describes this (unchanged) file.
    keep: Option<Entry>,
}

fn mtime_secs(t: io::Result<SystemTime>) -> Option<u64> {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs())
}

fn mtime_parts(t: io::Result<SystemTime>) -> (Option<u64>, Option<u32>) {
    match t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()) {
        Some(d) => (Some(d.as_secs()), Some(d.subsec_nanos())),
        None => (None, None),
    }
}

fn new_id() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| anyhow!("random numbers are not available: {e}"))?;
    Ok(hex::encode(b))
}

/// A bare file name: no folders, no `..`, nothing that could point somewhere else.
fn plain_file_name(n: &str) -> bool {
    let mut c = Path::new(n).components();
    !n.contains(['/', '\\']) && matches!((c.next(), c.next()), (Some(Component::Normal(x)), None) if x == std::ffi::OsStr::new(n))
}

fn dir_of(p: &Path) -> PathBuf {
    fs::canonicalize(p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."))).unwrap_or_default()
}

/// What an incremental backup knows about the backup it builds on.
struct Base {
    id: String,
    name: String,
    created_unix: u64,
    depth: u32,
    parents: Vec<ParentRef>,
    entries: HashMap<String, Entry>,
}

/// Give every source a distinct label ("Docs", "Docs 2", …) when folders share the same file name.
pub fn unique_labels(mut sources: Vec<Source>) -> Vec<Source> {
    let mut used: HashSet<String> = HashSet::new();
    for s in &mut sources {
        let base = if plain_file_name(&s.label) { s.label.clone() } else { "Folder".to_string() };
        let mut label = base.clone();
        let mut n = 2u32;
        while !used.insert(label.clone()) {
            label = format!("{base} {n}");
            n += 1;
        }
        s.label = label;
    }
    sources
}

fn load_base(path: &Path, password: Option<&str>, out: &Path, job: &Job) -> Result<Base> {
    job.progress.set_item("Reading the previous backup");
    job.log(format!("Building on the previous backup: {}", path.display()));
    // Unchanged files keep the checksum the earlier backup gives them. Anyone who can write to the backup drive can make
    // an unencrypted one that lists false checksums, and the new encrypted backup would then vouch for them.
    let require_encrypted = password.is_some();
    if require_encrypted && !is_encrypted(path) {
        bail!("An encrypted backup can only build on an encrypted one, and {} is not encrypted. Make a new full backup first.", path.display());
    }
    // Single pass: one open, one Argon2id key derivation, reading header then manifest.
    let (mut ar, _) = open_tar_checked(path, password, require_encrypted)?;
    let mut entries_iter = ar.entries().map_err(|_| anyhow!("This is not a Carryall archive."))?;
    let Some(first) = entries_iter.next() else {
        bail!("This is not a Carryall archive.");
    };
    let mut first = first.map_err(|_| anyhow!("This is not a Carryall archive."))?;
    if entry_name(&first)? != HEADER {
        bail!("That backup was made by an older version of Carryall and cannot be built on. Make a new full backup first.");
    }
    let hbuf = read_meta(&mut first, MAX_HEADER, "header")?;
    let h: Header = serde_json::from_slice(&hbuf).map_err(|_| anyhow!("The archive header is damaged."))?;
    check_version(&h)?;
    if h.id.is_empty() {
        bail!("That backup was made by an older version of Carryall and cannot be built on. Make a new full backup first.");
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| plain_file_name(n))
        .ok_or_else(|| anyhow!("The previous backup's file name is not usable."))?;
    // The new archive is renamed into place when it is complete: it must never replace a backup it depends on.
    let same_file = fs::canonicalize(path).ok().zip(fs::canonicalize(out).ok()).is_some_and(|(a, b)| a == b);
    let out_key = out.file_name().map(|on| collision_key(Path::new(on)));
    let replaces_parent = out_key.as_deref().is_some_and(|ok| h.parents.iter().any(|x| collision_key(Path::new(&x.name)) == ok)) && dir_of(path) == dir_of(out);
    if same_file || replaces_parent {
        bail!("Save the incremental backup under a new name: it would replace an earlier backup that it needs.");
    }
    let mut manifest: Option<Manifest> = None;
    for e in entries_iter {
        let mut e = e?;
        if entry_name(&e)? == MANIFEST {
            let buf = read_meta(&mut e, manifest_limit(path), "checksum list")?;
            manifest = Some(serde_json::from_slice(&buf)?);
            break;
        }
    }
    let m = manifest.ok_or_else(|| anyhow!("This archive is incomplete: its checksum list is missing."))?;
    let entries = m.entries.into_iter().map(|e| (e.path.clone(), e)).collect();
    Ok(Base { id: h.id, name, created_unix: h.created_unix, depth: h.depth, parents: h.parents, entries })
}

pub fn backup(opts: &BackupOptions, job: &Job) -> Result<Report> {
    let mut seen_labels: HashSet<&str> = HashSet::new();
    for s in &opts.sources {
        if !plain_file_name(&s.label) {
            bail!("The folder label {:?} is not valid for a backup.", s.label);
        }
        if !seen_labels.insert(s.label.as_str()) {
            bail!("Two folders in this backup have the same name ({}). Give each folder a distinct name.", s.label);
        }
    }
    let secret = |s: &Source| crate::secrets::is_label(&s.label) || crate::secrets::label_of(&s.path).is_some();
    if opts.password.is_none() && opts.sources.iter().any(secret) {
        bail!("Keys and app data (SSH, GPG, Claude and the like) are only backed up encrypted. Set a password, or leave them out.");
    }
    let p = &job.progress;
    p.set_phase(Phase::Preparing);
    let base = match &opts.base {
        Some(b) => Some(load_base(b, opts.password.as_deref(), &opts.out, job)?),
        None => None,
    };
    p.set_phase(Phase::Scanning);
    let ex = Excludes::new(&opts.excludes);
    let partial = {
        let mut o = opts.out.clone().into_os_string();
        o.push(".partial");
        PathBuf::from(o)
    };
    // The archive being written must never end up inside itself (when it is saved in a folder being backed up).
    let own_names: Vec<std::ffi::OsString> = [&opts.out, &partial].iter().filter_map(|p| p.file_name().map(|n| n.to_os_string())).collect();
    let own_files: Vec<PathBuf> = [&opts.out, &partial].iter().filter_map(|p| fs::canonicalize(p).ok()).collect();
    let mut plan: Vec<Planned> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut labels: Vec<LabelInfo> = Vec::new();
    let mut warnings = 0usize;
    let mut links = 0usize;
    let mut total = 0u64;
    let mut open_keys: Vec<&'static str> = Vec::new();

    for src in &opts.sources {
        job.log(format!("Scanning {} ({})", src.label, src.path.display()));
        let mut info = LabelInfo { name: src.label.clone(), ..Default::default() };
        let own_ex;
        let ex_src = if src.excludes.is_empty() {
            &ex
        } else {
            own_ex = Excludes::new(&opts.excludes.iter().chain(&src.excludes).cloned().collect::<Vec<_>>());
            &own_ex
        };
        // Keys inside a larger folder (a whole home folder) are the person's choice, but not a silent one.
        let mut keys_here = if opts.password.is_none() { crate::secrets::inside(&src.path) } else { Vec::new() };
        for ent in walk(&src.path, ex_src) {
            job.check()?;
            let ent = match ent {
                Ok(e) => e,
                Err(e) => {
                    warnings += 1;
                    job.log(format!("Skipped (cannot read): {e}"));
                    continue;
                }
            };
            if let Some(i) = keys_here.iter().position(|(_, p)| p == ent.path()) {
                open_keys.push(keys_here.swap_remove(i).0);
            }
            let ft = ent.file_type();
            if ft.is_symlink() {
                // Never followed: a link can point outside the folder (or loop), and Windows
                // can't create links without extra rights. Say so instead of dropping it silently.
                links += 1;
                if links <= 20 {
                    job.log(format!("Skipped symbolic link: {}", ent.path().display()));
                }
                continue;
            }
            if !ft.is_file() {
                continue; // folders are recreated implicitly
            }
            if own_names.iter().any(|n| n == ent.file_name()) && fs::canonicalize(ent.path()).is_ok_and(|c| own_files.contains(&c)) {
                continue;
            }
            let mut rel = ent.path().strip_prefix(&src.path)?;
            if rel.as_os_str().is_empty() {
                rel = Path::new(ent.file_name()); // the source is a single file
            }
            let mut name = src.label.clone();
            for c in rel.components() {
                name.push('/');
                name.push_str(&c.as_os_str().to_string_lossy());
            }
            if !seen_names.insert(name.clone()) {
                warnings += 1;
                job.log(format!("Skipped duplicate archive path (non-UTF8 name collision): {}", ent.path().display()));
                continue;
            }
            let md = ent.metadata().ok();
            let size = md.as_ref().map(|m| m.len()).unwrap_or(0);
            let (mtime, mtime_nsec) = md.as_ref().map_or((None, None), |m| mtime_parts(m.modified()));
            info.files += 1;
            info.bytes += size;
            total += size;
            plan.push(Planned { path: ent.path().to_path_buf(), name, size, mtime, mtime_nsec, keep: None });
            if plan.len().is_multiple_of(500) {
                p.set_totals(plan.len() as u64, total);
                p.set_item(&plan.last().unwrap().name);
            }
        }
        labels.push(info);
    }
    p.set_totals(plan.len() as u64, total);
    if links > 20 {
        job.log(format!("... and {} more symbolic links", links - 20));
    }
    job.log(format!("Found {} ({})", count_files(plan.len() as u64), human(total)));

    // Incremental: a file whose size and modification time are what the previous backup recorded is not read or
    // stored again; its entry is carried over, pointing at the archive that holds it.
    let (mut kept, mut kept_bytes, mut removed) = (0u64, 0u64, 0usize);
    let mut parents: Vec<ParentRef> = Vec::new();
    if let Some(b) = &base {
        p.set_item("Comparing with the previous backup");
        for f in plan.iter_mut() {
            let Some(old) = b.entries.get(&f.name) else { continue };
            let time_matches = match (old.mtime, f.mtime) {
                (Some(omt), Some(fmt)) if omt == fmt => match (old.mtime_nsec, f.mtime_nsec) {
                    // Sub-second match catches same-second edits; on whole-second filesystems (nsec == 0)
                    // or older archives without mtime_nsec, re-read files modified at/after base creation.
                    (Some(on), Some(fn_)) if on == fn_ => on != 0 || fmt < b.created_unix,
                    (Some(_), Some(_)) => false,
                    _ => fmt < b.created_unix,
                },
                _ => false,
            };
            if old.size == f.size && time_matches {
                let holder = old.stored_in.clone().unwrap_or_else(|| b.id.clone());
                f.keep = Some(Entry { path: f.name.clone(), size: old.size, sha256: old.sha256.clone(), mtime: old.mtime, mtime_nsec: old.mtime_nsec, stored_in: Some(holder) });
                kept += 1;
                kept_bytes += f.size;
            }
        }
        let names: HashSet<&str> = plan.iter().map(|f| f.name.as_str()).collect();
        removed = b.entries.keys().filter(|k| !names.contains(k.as_str())).count();
        for f in &plan {
            let Some(holder) = f.keep.as_ref().and_then(|k| k.stored_in.as_deref()) else { continue };
            if parents.iter().any(|x| x.id == holder) {
                continue;
            }
            let found = if holder == b.id { Some(ParentRef { id: b.id.clone(), name: b.name.clone(), created_unix: b.created_unix }) } else { b.parents.iter().find(|x| x.id == holder).cloned() };
            parents.push(found.ok_or_else(|| anyhow!("The previous backup refers to an earlier backup that it does not describe. Make a new full backup."))?);
        }
        p.set_totals(plan.len() as u64 - kept, total - kept_bytes);
        job.log(format!("Unchanged, staying in earlier backups: {}. New or changed: {} ({})", count_files(kept), count_files(plan.len() as u64 - kept), human(total - kept_bytes)));
    }
    let incremental = !parents.is_empty();
    // Only a warning: compression may still make it fit, and nobody can know before trying.
    let to_store = total - kept_bytes;
    if let Some(free) = opts.out.parent().and_then(|d| crate::space::free(if d.as_os_str().is_empty() { Path::new(".") } else { d }))
        && free < to_store {
            job.log(format!("Warning: {} to save, but only {} free on the backup drive. It fits only if the files compress well.", human(to_store), human(free)));
        }

    let header = Header {
        version: if incremental { INCREMENTAL_VERSION } else { FORMAT_VERSION },
        created_unix: now_unix(),
        source_os: os_name(),
        hostname: host(),
        user: user(),
        labels: labels.clone(),
        files: plan.len() as u64,
        bytes: total,
        has_apps: opts.apps.is_some(),
        id: new_id()?,
        depth: if incremental { base.as_ref().map_or(0, |b| b.depth.saturating_add(1)) } else { 0 },
        parents,
        stored_files: if incremental { plan.len() as u64 - kept } else { 0 },
        stored_bytes: if incremental { total - kept_bytes } else { 0 },
    };

    p.set_phase(Phase::Archiving);
    // Written under a temporary name and renamed when complete, so a failed or cancelled backup never destroys an
    // earlier archive at the same path. Created private (0600 on Unix): an archive holds personal files.
    let file = BufWriter::with_capacity(1 << 20, create_new_file(&partial, 0o600).with_context(|| format!("creating {}", opts.out.display()))?);
    let result = match opts.password.as_deref() {
        Some(pw) => crypto::EncryptWriter::new(file, pw).and_then(|w| {
            let (w, m, warn) = write_archive(w, &header, opts.apps.as_ref(), plan, opts.level, job)?;
            finish_file(w.finish()?, job)?;
            Ok((m, warn))
        }),
        None => write_archive(file, &header, opts.apps.as_ref(), plan, opts.level, job).and_then(|(w, m, warn)| {
            finish_file(w, job)?;
            Ok((m, warn))
        }),
    };
    let (manifest, write_warnings) = match result {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_file(&partial); // never leave a half-written archive behind
            return Err(explain_drive_limit(e));
        }
    };
    if let Err(e) = fs::rename(&partial, &opts.out) {
        let _ = fs::remove_file(&partial);
        return Err(anyhow!(e).context(format!("saving {}", opts.out.display())));
    }
    sync_dir(&opts.out);
    warnings += write_warnings;

    let archive_bytes = fs::metadata(&opts.out).map(|m| m.len()).unwrap_or(0);
    let record = BackupRecord {
        path: opts.out.clone(),
        created_unix: header.created_unix,
        files: manifest.entries.len() as u64,
        bytes: total,
        archive_bytes,
        encrypted: opts.password.is_some(),
        labels: labels.iter().map(|l| l.name.clone()).collect(),
        last_verified_unix: None,
        verify_ok: None,
        incremental,
        found: false,
    };
    let mut message = if incremental {
        format!(
            "Covered: {} ({}). New or changed: {} ({}), saved as a {} archive. Unchanged: {}, which stay in the earlier backups this one builds on.",
            count_files(record.files),
            human(total),
            count_files(header.stored_files),
            human(header.stored_bytes),
            human(archive_bytes),
            count_files(kept)
        )
    } else {
        format!("{} ({}) saved as a {} archive.", count_files(record.files), human(total), human(archive_bytes))
    };
    if removed > 0 {
        message.push_str(&format!(" Removed since the previous backup: {} (deleted, or folders no longer selected).", count_files(removed as u64)));
    }
    if warnings > 0 {
        message.push_str(&format!(" {warnings} item(s) were skipped. See details."));
    }
    if !open_keys.is_empty() {
        let note = format!("This backup is NOT encrypted and contains keys or logins ({}). Anyone who gets the file can use them: encrypt it, or leave them out.", open_keys.join(", "));
        job.log(format!("Warning: {note}"));
        message.push_str(&format!(" {note}"));
    }
    if links > 0 {
        message.push_str(&format!(" {links} symbolic link(s) were not followed."));
    }
    Ok(Report {
        title: "Backup complete".into(),
        message,
        path: Some(opts.out.clone()),
        record: Some(record),
        warnings,
        app_list: None,
        copied: Vec::new(),
    })
}

/// Reads a file but turns read errors into EOF (remembering them), so one bad
/// sector can't corrupt the archive stream. Short files get zero-padded by the caller.
struct Lenient<'a, R> {
    inner: R,
    got: &'a mut u64,
    err: &'a mut Option<io::Error>,
}

impl<R: Read> Read for Lenient<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.err.is_some() {
            return Ok(0);
        }
        match self.inner.read(buf) {
            Ok(n) => {
                *self.got += n as u64;
                Ok(n)
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
            Err(e) => {
                *self.err = Some(e);
                Ok(0)
            }
        }
    }
}

/// Hashes and counts everything that passes through.
struct Hashing<'a, R> {
    inner: R,
    hasher: &'a mut Sha256,
    progress: &'a Progress,
}

impl<R: Read> Read for Hashing<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        self.progress.add_bytes(n as u64);
        Ok(n)
    }
}

fn data_header(size: u64, mtime: Option<u64>, mode: u32) -> tar::Header {
    let mut h = tar::Header::new_gnu();
    h.set_size(size);
    h.set_mode(mode & 0o777);
    h.set_mtime(mtime.unwrap_or_else(now_unix));
    h.set_cksum();
    h
}

/// Everything is on the drive itself, not in the system's memory, before a backup is called complete: a USB stick
/// pulled out right after "Backup complete" must hold the whole archive.
fn finish_file(w: BufWriter<File>, job: &Job) -> Result<()> {
    job.progress.set_item("Making sure everything is on the drive");
    let f = w.into_inner().map_err(|e| e.into_error())?;
    match f.sync_all() {
        // some network and virtual file systems have no such operation
        Err(e) if !matches!(e.kind(), io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported) => Err(e.into()),
        _ => Ok(()),
    }
}

/// The rename that gives a finished archive its name must survive a power cut too (Unix keeps it in the folder).
fn sync_dir(file: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(file.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."))) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = file;
}

/// Some drives refuse a file above a size limit: FAT32, which many USB sticks use, stops at 4 GB per file. Say what
/// to do about that instead of only the system's "File too large" text (which stays in the message).
pub fn explain_drive_limit(e: anyhow::Error) -> anyhow::Error {
    let too_large = e.chain().any(|c| {
        c.downcast_ref::<io::Error>().is_some_and(|io| {
            // Linux and macOS report EFBIG, which Rust names FileTooLarge; Windows reports ERROR_FILE_TOO_LARGE (223)
            io.kind() == io::ErrorKind::FileTooLarge || (cfg!(windows) && io.raw_os_error() == Some(223))
        })
    });
    let full = e.chain().any(|c| c.downcast_ref::<io::Error>().is_some_and(|io| io.kind() == io::ErrorKind::StorageFull));
    if full {
        anyhow!("The drive is full. Free some space or use another drive, then try again. ({e:#})")
    } else if too_large {
        anyhow!("This drive cannot hold a file this large. FAT32 drives (common on USB sticks) stop at 4 GB per file, so use an exFAT or NTFS drive instead. ({e:#})")
    } else {
        e
    }
}

fn write_archive<W: Write>(sink: W, header: &Header, apps: Option<&crate::apps::Inventory>, plan: Vec<Planned>, level: i32, job: &Job) -> Result<(W, Manifest, usize)> {
    let p = &job.progress;
    let mut enc = zstd::Encoder::new(sink, level)?;
    let threads = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1).clamp(1, 8);
    let _ = enc.multithread(threads);
    let mut tar = tar::Builder::new(enc);

    let json = serde_json::to_vec_pretty(header)?;
    tar.append_data(&mut data_header(json.len() as u64, None, 0o644), HEADER, json.as_slice())?;
    if let Some(inv) = apps {
        let json = serde_json::to_vec(inv)?;
        tar.append_data(&mut data_header(json.len() as u64, None, 0o644), APPS, json.as_slice())?;
    }

    let mut entries = Vec::with_capacity(plan.len());
    let mut warnings = 0usize;
    for f in plan {
        job.check()?;
        if let Some(k) = f.keep {
            entries.push(k); // unchanged since the previous backup: nothing to read or store
            continue;
        }
        p.set_item(&f.name);
        let file = match File::open(&f.path) {
            Ok(file) => file,
            Err(e) => {
                warnings += 1;
                job.log(format!("Skipped {}: {e}", f.path.display()));
                p.add_bytes(f.size);
                p.file_done();
                continue;
            }
        };
        let md = file.metadata().ok();
        let size = md.as_ref().map_or(f.size, |m| m.len());
        let mode = md.as_ref().map_or(0o644, unix_mode);
        let (mtime, mtime_nsec) = md.as_ref().map_or((None, None), |m| mtime_parts(m.modified()));
        let mut hasher = Sha256::new();
        let (mut got, mut err) = (0u64, None);
        let mut reader = BufReader::with_capacity(256 * 1024, file);
        {
            let lenient = Lenient { inner: &mut reader, got: &mut got, err: &mut err };
            // Exactly `size` bytes: truncated if the file grew, zero-padded if it shrank.
            let exact = lenient.take(size).chain(io::repeat(0)).take(size);
            let data = Hashing { inner: exact, hasher: &mut hasher, progress: p };
            tar.append_data(&mut data_header(size, mtime, mode), &f.name, data)?;
        }
        let mut grew = false;
        if err.is_none() && got == size {
            let mut extra = [0u8; 1];
            if matches!(reader.read(&mut extra), Ok(1)) {
                grew = true;
            }
        }
        let incomplete = if let Some(e) = err {
            warnings += 1;
            job.log(format!("Read error in {} ({e}); the copy in the backup is incomplete", f.path.display()));
            true
        } else if got < size {
            warnings += 1;
            job.log(format!("{} shrank while it was being backed up; the copy may be incomplete", f.path.display()));
            true
        } else if grew {
            warnings += 1;
            job.log(format!("{} grew while it was being backed up; the copy may be incomplete", f.path.display()));
            true
        } else {
            false
        };
        // Never record a fresh mtime for an incomplete/changed read, or future incremental backups would keep it forever.
        let (entry_mtime, entry_nsec) = if incomplete { (None, None) } else { (mtime, mtime_nsec) };
        // The name is moved, not copied: a large backup holds one name per file in memory, not two.
        entries.push(Entry { path: f.name, size, sha256: hex::encode(hasher.finalize()), mtime: entry_mtime, mtime_nsec: entry_nsec, stored_in: None });
        p.file_done();
    }

    p.set_phase(Phase::Finalizing);
    p.set_item("Writing checksums");
    let manifest = Manifest {
        version: FORMAT_VERSION,
        created_unix: header.created_unix,
        source_os: header.source_os.clone(),
        hostname: header.hostname.clone(),
        user: header.user.clone(),
        entries,
    };
    // Compact JSON: the checksum list is the largest part of an archive's metadata, and indentation would add a third to it
    let json = serde_json::to_vec(&manifest)?;
    tar.append_data(&mut data_header(json.len() as u64, None, 0o644), MANIFEST, json.as_slice())?;
    let w = tar.into_inner()?.finish()?;
    Ok((w, manifest, warnings))
}

// ---------------------------------------------------------------------------
// Reading archives
// ---------------------------------------------------------------------------

pub fn is_encrypted(path: &Path) -> bool {
    let mut m = [0u8; 6];
    File::open(path).and_then(|mut f| f.read_exact(&mut m)).is_ok() && &m == crypto::MAGIC
}

fn open_tar_checked(path: &Path, password: Option<&str>, require_encrypted: bool) -> Result<(tar::Archive<Box<dyn Read>>, bool)> {
    let mut f = BufReader::with_capacity(1 << 20, File::open(path).with_context(|| format!("opening {}", path.display()))?);
    let mut magic = [0u8; 6];
    f.read_exact(&mut magic).map_err(|_| anyhow!("This file is too small to be a Carryall archive."))?;
    let encrypted = &magic == crypto::MAGIC;
    if require_encrypted && !encrypted {
        bail!("This archive is not encrypted, even though a password was expected.");
    }
    let raw: Box<dyn Read> = if encrypted {
        let Some(pw) = password.filter(|p| !p.is_empty()) else {
            bail!("This archive is encrypted. Enter its password.");
        };
        Box::new(crypto::DecryptReader::new(f, pw)?)
    } else {
        Box::new(io::Cursor::new(magic).chain(f))
    };
    let dec = zstd::Decoder::new(raw).map_err(|_| anyhow!("This is not a Carryall archive."))?;
    Ok((tar::Archive::new(Box::new(RecordGuard::new(dec))), encrypted))
}

fn open_tar(path: &Path, password: Option<&str>) -> Result<tar::Archive<Box<dyn Read>>> {
    Ok(open_tar_checked(path, password, password.is_some())?.0)
}

/// Follows the tar structure of the stream passing through it and stops at records that only exist to describe another
/// entry (long names, extended headers) when they are larger than any real one. The tar library reads those into memory
/// whole, so a small hostile archive could otherwise use up all of it.
struct RecordGuard<R> {
    inner: R,
    head: Vec<u8>,
    /// Bytes until the next header: the entry's data and its padding.
    skip: u64,
    /// The data of an extended header, while it passes (`Some` = still collecting this many bytes).
    pax: Option<(u64, Vec<u8>)>,
}

impl<R: Read> RecordGuard<R> {
    fn new(inner: R) -> Self {
        RecordGuard { inner, head: Vec::with_capacity(512), skip: 0, pax: None }
    }

    fn follow(&mut self, mut b: &[u8]) -> io::Result<()> {
        let bad = |what: &str| Err(io::Error::new(io::ErrorKind::InvalidData, format!("{what}. The archive is damaged or not trustworthy.")));
        while !b.is_empty() {
            if self.skip > 0 {
                let n = self.skip.min(b.len() as u64) as usize;
                if let Some((left, data)) = &mut self.pax {
                    let take = (*left).min(n as u64) as usize;
                    data.extend_from_slice(&b[..take]);
                    *left -= take as u64;
                    if *left == 0 {
                        // It would change where the next header is, and Carryall never writes one.
                        if data.windows(6).any(|w| w == b" size=") {
                            return bad("This archive overrides the size of an entry");
                        }
                        self.pax = None;
                    }
                }
                self.skip -= n as u64;
                b = &b[n..];
                continue;
            }
            let n = (512 - self.head.len()).min(b.len());
            self.head.extend_from_slice(&b[..n]);
            b = &b[n..];
            if self.head.len() < 512 {
                return Ok(());
            }
            if self.head.iter().any(|x| *x != 0) {
                let h = tar::Header::from_byte_slice(&self.head);
                let (ty, size) = (h.entry_type(), h.entry_size()?);
                if ty.is_gnu_sparse() {
                    return bad("This archive contains a sparse file, which Carryall never writes");
                }
                let pax = ty.is_pax_local_extensions() || ty.is_pax_global_extensions();
                if (pax || ty.is_gnu_longname() || ty.is_gnu_longlink()) && size > MAX_TAR_RECORD {
                    return bad("A file name in this archive is implausibly long");
                }
                self.pax = (pax && size > 0).then(|| (size, Vec::new()));
                self.skip = size.checked_next_multiple_of(512).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "size overflow"))?;
            }
            self.head.clear();
        }
        Ok(())
    }
}

impl<R: Read> Read for RecordGuard<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.follow(&buf[..n])?;
        Ok(n)
    }
}

fn entry_name(e: &tar::Entry<'_, Box<dyn Read>>) -> Result<String> {
    // As it is: `/` separates folders on every system, and a `\` is part of a Linux file name (Windows gets a legal
    // name from `sanitize`). Changing it here would make the file look missing from the checksum list.
    Ok(e.path()?.to_string_lossy().into_owned())
}

/// Read a small metadata entry (header, app list, checksum list) into memory, refusing absurd sizes.
fn read_meta(e: &mut tar::Entry<'_, Box<dyn Read>>, limit: u64, what: &str) -> Result<Vec<u8>> {
    let size = e.header().size()?;
    if size > limit {
        bail!("The {what} in this archive claims to be {}, which is not plausible. The archive is damaged or not trustworthy.", human(size));
    }
    let mut b = Vec::with_capacity(size.min(1 << 20) as usize);
    e.read_to_end(&mut b)?;
    Ok(b)
}

/// Split an entry name into `Label/dir/file` parts, or None if anything in it could point outside the
/// destination (empty, `.`, `..`, drive prefixes) or if it is not inside a labelled folder at all.
fn safe_parts(name: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = name.split('/').collect();
    if parts.len() < 2 {
        return None;
    }
    for part in &parts {
        if part.is_empty() || *part == "." || *part == ".." {
            return None;
        }
        // After making the name legal for this OS it must be exactly one ordinary path component.
        let (legal, _) = sanitize(part);
        let mut comps = Path::new(&legal).components();
        if !matches!((comps.next(), comps.next()), (Some(Component::Normal(_)), None)) {
            return None;
        }
    }
    Some(parts)
}

/// Where two names that differ only by case are the same file (Windows, macOS), compare them lower-cased.
fn collision_key(p: &Path) -> String {
    let s = p.to_string_lossy();
    if cfg!(any(windows, target_os = "macos")) { s.to_lowercase() } else { s.into_owned() }
}

fn unix_mode(m: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        0o644
    }
}

/// Create a brand-new file (never follows a link planted at `path`). On Unix the file is created with `mode`
/// (before the umask is applied), so a private file is never readable by others, not even briefly.
fn create_new_file(path: &Path, mode: u32) -> io::Result<File> {
    let open = || {
        let mut o = fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(mode & 0o777);
        }
        #[cfg(not(unix))]
        let _ = mode;
        o.open(path)
    };
    match open() {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            fs::remove_file(path)?; // removes a leftover file or a link itself, never what a link points to
            open()
        }
        r => r,
    }
}

/// Create a brand-new uniquely named scratch file next to `target` without ever deleting or following existing files.
fn create_new_unique(target: &Path, mode: u32) -> io::Result<(PathBuf, File)> {
    static PARTIAL_SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = PARTIAL_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = target.with_file_name(format!(".carryall-partial.{pid}.{seq}"));
        let mut o = fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(mode & 0o777);
        }
        #[cfg(not(unix))]
        let _ = mode;
        match o.open(&tmp) {
            Ok(f) => return Ok((tmp, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "could not create a unique temporary file"))
}

/// Header-only read (no full-stream fallback): safe to call on arbitrary `.tar.zst` files when scanning a folder.
pub fn read_header_fast(archive: &Path, password: Option<&str>) -> Result<Header> {
    let (mut ar, _) = open_tar_checked(archive, password, false)?;
    let mut entries = ar.entries().map_err(|_| anyhow!("This is not a Carryall archive."))?;
    let Some(first) = entries.next() else {
        bail!("This is not a Carryall archive.");
    };
    let mut first = first.map_err(|_| anyhow!("This is not a Carryall archive."))?;
    if entry_name(&first)? != HEADER {
        bail!("This is not a Carryall archive.");
    }
    let buf = read_meta(&mut first, MAX_HEADER, "header")?;
    let h: Header = serde_json::from_slice(&buf).map_err(|_| anyhow!("The archive header is damaged."))?;
    check_version(&h)?;
    Ok(h)
}

/// Quick preview: reads only the first entry. Falls back to scanning the
/// whole archive for format-1 archives that have no header.
pub fn read_header(archive: &Path, password: Option<&str>) -> Result<Header> {
    read_header_checked(archive, password, false)
}

fn read_header_checked(archive: &Path, password: Option<&str>, require_encrypted: bool) -> Result<Header> {
    let (mut ar, _) = open_tar_checked(archive, password, require_encrypted)?;
    let mut entries = ar.entries().map_err(|_| anyhow!("This is not a Carryall archive."))?;
    let mut manifest: Option<Manifest> = None;
    if let Some(first) = entries.next() {
        let mut first = first.map_err(|_| anyhow!("This is not a Carryall archive."))?;
        let first_name = entry_name(&first)?;
        if first_name == HEADER {
            let buf = read_meta(&mut first, MAX_HEADER, "header")?;
            let h: Header = serde_json::from_slice(&buf).map_err(|_| anyhow!("The archive header is damaged."))?;
            check_version(&h)?;
            return Ok(h);
        }
        if first_name == MANIFEST {
            let buf = read_meta(&mut first, manifest_limit(archive), "checksum list")?;
            manifest = Some(serde_json::from_slice(&buf)?);
        }
    }
    // Format 1: continue scanning the already-open stream for the manifest (no second Argon2id derivation).
    if manifest.is_none() {
        for e in entries {
            let mut e = e?;
            if entry_name(&e)? == MANIFEST {
                let buf = read_meta(&mut e, manifest_limit(archive), "checksum list")?;
                manifest = Some(serde_json::from_slice(&buf)?);
                break;
            }
        }
    }
    let m = manifest.ok_or_else(|| anyhow!("This archive is incomplete: its checksum list is missing."))?;
    let mut labels: Vec<LabelInfo> = Vec::new();
    for e in &m.entries {
        let l = e.path.split('/').next().unwrap_or("").to_string();
        match labels.iter_mut().find(|x| x.name == l) {
            Some(x) => {
                x.files = x.files.saturating_add(1);
                x.bytes = x.bytes.saturating_add(e.size);
            }
            None => labels.push(LabelInfo { name: l, files: 1, bytes: e.size }),
        }
    }
    Ok(Header {
        version: m.version,
        created_unix: m.created_unix,
        source_os: m.source_os,
        hostname: m.hostname,
        user: m.user,
        files: m.entries.len() as u64,
        bytes: m.entries.iter().fold(0u64, |acc, e| acc.saturating_add(e.size)),
        labels,
        has_apps: false,
        ..Default::default()
    })
}

fn check_version(h: &Header) -> Result<()> {
    if h.version > INCREMENTAL_VERSION {
        bail!("This backup was made by a newer version of Carryall. Update Carryall to open it.");
    }
    Ok(())
}

/// An earlier backup that an incremental backup needs, and where it was found.
#[derive(Clone, Debug)]
pub struct ParentStatus {
    pub parent: ParentRef,
    pub found: Option<PathBuf>,
}

/// Look for the earlier backups in `parents`: next to `archive`, then in `extra` (folders are searched by file
/// name, files are tried directly). A file only counts if its id is the expected one.
pub fn find_parents(archive: &Path, parents: &[ParentRef], extra: &[PathBuf], password: Option<&str>) -> Result<Vec<ParentStatus>> {
    let here = archive.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let require_encrypted = password.is_some();
    let mut out = Vec::new();
    for par in parents {
        let mut found = None;
        let mut pw_err: Option<anyhow::Error> = None;
        if !par.id.is_empty() && plain_file_name(&par.name) {
            let mut candidates = vec![here.join(&par.name)];
            for x in extra {
                candidates.push(if x.is_dir() { x.join(&par.name) } else { x.clone() });
            }
            for c in candidates {
                if !c.is_file() {
                    continue;
                }
                match read_header_checked(&c, password, require_encrypted) {
                    Ok(h) if h.id == par.id => {
                        found = Some(c);
                        break;
                    }
                    Ok(_) => {}
                    // Record password errors so other --base candidates still get tried before reporting it.
                    Err(e) if is_encrypted(&c) && pw_err.is_none() => pw_err = Some(e.context(format!("opening {}", c.display()))),
                    Err(_) => {}
                }
            }
        }
        if found.is_none()
            && let Some(e) = pw_err
        {
            return Err(e);
        }
        out.push(ParentStatus { parent: par.clone(), found });
    }
    Ok(out)
}

fn missing_parents_error(st: &[ParentStatus]) -> anyhow::Error {
    let names: Vec<String> = st.iter().filter(|s| s.found.is_none()).map(|s| format!("{} (made {})", s.parent.name, date_utc(s.parent.created_unix))).collect();
    anyhow!(
        "This is an incremental backup: it only holds what changed, and it also needs {} earlier {}: {}. Put {} in the same folder as this file (or choose their folder), then try again.",
        names.len(),
        if names.len() == 1 { "backup" } else { "backups" },
        names.join(", "),
        if names.len() == 1 { "it" } else { "them" }
    )
}

/// `20261220T174200Z`: a sortable, file-name-safe UTC time stamp.
pub fn stamp_utc(unix: u64) -> String {
    let sec = unix % 86_400;
    format!("{}T{:02}{:02}{:02}Z", date_utc(unix).replace('-', ""), sec / 3600, sec % 3600 / 60, sec % 60)
}

/// `2026-12-20` for a Unix time (UTC), without a date library.
fn date_utc(unix: u64) -> String {
    let z = (unix / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The app inventory stored in an archive, if it has one. Reads only the first entries.
pub fn read_apps(archive: &Path, password: Option<&str>) -> Result<Option<crate::apps::Inventory>> {
    let mut ar = open_tar(archive, password)?;
    for e in ar.entries()?.take(3) {
        let mut e = e?;
        if entry_name(&e)? == APPS {
            let buf = read_meta(&mut e, MAX_APPS, "app list")?;
            return Ok(Some(serde_json::from_slice(&buf).map_err(|_| anyhow!("The app list in this archive is damaged."))?));
        }
    }
    Ok(None)
}

pub fn read_manifest(archive: &Path, password: Option<&str>) -> Result<Manifest> {
    Ok(read_manifest_checked(archive, password, password.is_some())?.0)
}

fn read_manifest_checked(archive: &Path, password: Option<&str>, require_encrypted: bool) -> Result<(Manifest, bool)> {
    let (mut ar, encrypted) = open_tar_checked(archive, password, require_encrypted)?;
    for e in ar.entries()? {
        let mut e = e?;
        if entry_name(&e)? == MANIFEST {
            let buf = read_meta(&mut e, manifest_limit(archive), "checksum list")?;
            return Ok((serde_json::from_slice(&buf)?, encrypted));
        }
    }
    bail!("This archive is incomplete: its checksum list is missing.")
}

// ---------------------------------------------------------------------------
// Restore
// ---------------------------------------------------------------------------

/// Make one path component legal on the current OS. Returns (name, changed).
fn sanitize(comp: &str) -> (String, bool) {
    if !cfg!(windows) {
        return (comp.to_string(), false);
    }
    let mut s: String = comp
        .chars()
        .map(|c| if "<>:\"|?*\\".contains(c) || (c as u32) < 32 { '_' } else { c })
        .collect();
    s = s.trim_end_matches(['.', ' ']).to_string();
    if s.is_empty() {
        s.push('_');
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.insert(0, '_');
    }
    let changed = s != comp;
    (s, changed)
}

/// `report.pdf` -> `report (1).pdf`, `report (2).pdf`…
fn unique_path(p: &Path) -> PathBuf {
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut i = 1u64;
    loop {
        let c = p.with_file_name(format!("{stem} ({i}){ext}"));
        if fs::symlink_metadata(&c).is_err() {
            return c;
        }
        i += 1;
    }
}

/// Write `Apps from <host>.md` into `dir`, honouring the restore's conflict mode.
/// Returns None when an existing list was left alone (Skip).
pub fn write_app_list(dir: &Path, inv: &crate::apps::Inventory, conflict: Conflict) -> Result<Option<PathBuf>> {
    let host: String = inv.hostname.chars().filter(|c| c.is_alphanumeric() || "-_ .".contains(*c)).collect();
    let host = host.trim().trim_matches('.');
    let name = if host.is_empty() { "Apps from the old computer.md".to_string() } else { format!("Apps from {host}.md") };
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let mut target = dir.join(sanitize(&name).0);
    if fs::symlink_metadata(&target).is_ok() {
        match conflict {
            Conflict::Overwrite => {}
            Conflict::Skip => return Ok(None),
            Conflict::KeepBoth => target = unique_path(&target),
        }
    }
    // Like every restored file: written beside the target and renamed, so a link there is replaced, not written through.
    let (tmp, mut f) = create_new_unique(&target, 0o644).with_context(|| format!("writing {}", target.display()))?;
    let written = f
        .write_all(crate::plan::inventory_markdown(inv).as_bytes())
        .and_then(|()| {
            let _ = f.sync_data();
            drop(f);
            fs::rename(&tmp, &target)
        });
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written.with_context(|| format!("writing {}", target.display()))?;
    Ok(Some(target))
}

/// Which entries of an archive a restore takes.
struct Selection<'a> {
    labels: Option<HashSet<&'a str>>,
    paths: Option<HashSet<&'a str>>,
}

impl<'a> Selection<'a> {
    fn new(o: &'a RestoreOptions) -> Self {
        Selection {
            labels: o.labels.as_ref().map(|l| l.iter().map(String::as_str).collect()),
            paths: o.paths.as_ref().map(|l| l.iter().map(|p| p.trim_end_matches('/')).collect()),
        }
    }
    fn label(&self, label: &str) -> bool {
        self.labels.as_ref().is_none_or(|w| w.contains(label))
    }
    /// The entry itself was chosen, or a folder it is in.
    fn takes(&self, name: &str) -> bool {
        self.label(name.split('/').next().unwrap_or(""))
            && self.paths.as_ref().is_none_or(|w| w.contains(name) || name.match_indices('/').any(|(i, _)| w.contains(&name[..i])))
    }
}

/// Where the files of one backed-up folder go.
struct Home {
    dir: PathBuf,
    renamed: bool,
    secret: bool,
    /// Keys of an archive that is not encrypted, kept away from their real place.
    aside: bool,
}

fn entry_home(o: &RestoreOptions, encrypted: bool, label: &str, rel: &[&str]) -> Home {
    // Single-file secret labels map to $HOME or ~/.config; never allow any other path under them into $HOME.
    if o.standard
        && let Some(want) = crate::secrets::expected_file(label)
        && rel != [want]
    {
        let (s, renamed) = sanitize(label);
        return Home { dir: o.dest.join(s), renamed, secret: true, aside: true };
    }
    home_of(o, encrypted, label)
}

fn home_of(o: &RestoreOptions, encrypted: bool, label: &str) -> Home {
    // Carryall only ever saves keys encrypted. An unencrypted archive that has them was made or changed by something
    // else, and a file such as ~/.ssh/authorized_keys or ~/.gitconfig can hand over the account: keep them apart.
    let secret = crate::secrets::is_label(label);
    let aside = o.standard && secret && !encrypted;
    match if o.standard && !aside { standard_target(label) } else { None } {
        Some(dir) => Home { dir, renamed: false, secret, aside },
        None => {
            let (s, renamed) = sanitize(label);
            Home { dir: o.dest.join(s), renamed, secret, aside }
        }
    }
}

/// Stable filesystem identity for grouping folders that share the same drive's free space.
fn fs_key(dir: &Path) -> Option<String> {
    let full = std::path::absolute(dir).ok()?;
    let there = full.ancestors().find(|p| p.is_dir())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(format!("dev:{}", fs::metadata(there).ok()?.dev()))
    }
    #[cfg(windows)]
    {
        let s = there.to_string_lossy();
        let trimmed = s.trim_start_matches("\\\\?\\");
        if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
            Some(format!("drv:{}", trimmed[..2].to_ascii_uppercase()))
        } else {
            Some(trimmed.to_lowercase())
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        Some(there.to_string_lossy().into_owned())
    }
}

/// What is missing when the drives do not have room for `need` (folder, bytes).
fn space_problem(need: &[(PathBuf, u64)]) -> Option<String> {
    let mut drives: HashMap<String, (u64, u64, &Path)> = HashMap::new();
    for (dir, bytes) in need {
        if let Some(free) = crate::space::free(dir) {
            let key = fs_key(dir).unwrap_or_else(|| format!("free:{free}"));
            let entry = drives.entry(key).or_insert((0, free, dir.as_path()));
            entry.0 = entry.0.saturating_add(*bytes);
        }
    }
    drives
        .into_values()
        .find(|(need, free, _)| need > free)
        .map(|(need, free, dir)| format!("{} is needed for {}, but its drive has only {} free.", human(need), dir.display(), human(free)))
}

/// Stream-compare a file on disk against an expected size and SHA-256 hex digest without loading it into RAM.
fn same_file_sha256(path: &Path, expected_size: u64, expected_hex: &str, buf: &mut [u8]) -> bool {
    let Ok(md) = fs::symlink_metadata(path) else { return false };
    if !md.file_type().is_file() || md.len() != expected_size {
        return false;
    }
    let Ok(mut f) = File::open(path) else { return false };
    let mut h = Sha256::new();
    loop {
        match f.read(buf) {
            Ok(0) => return hex::encode(h.finalize()) == expected_hex,
            Ok(n) => h.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
}

/// What a restore would do to one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    New,
    Replace,
    /// Already here, same size and time (or, for keys, the same content).
    Same,
    /// Already here and left alone (Conflict::Skip).
    Keep,
    /// Saved under a new name next to the one that is here.
    Beside,
}

#[derive(Clone, Debug, Default)]
pub struct Preview {
    pub files: u64,
    pub bytes: u64,
    pub new: u64,
    pub replace: u64,
    pub same: u64,
    pub keep: u64,
    pub beside: u64,
    /// Files that get a changed name because this system cannot store the original one.
    pub renamed: u64,
    /// Keys that would not go to their real place.
    pub aside: u64,
    /// The files that touch something already here, and where (the first `PREVIEW_LIST`).
    pub touched: Vec<(Change, PathBuf)>,
    pub space: Option<String>,
}

const PREVIEW_LIST: usize = 1000;

impl Preview {
    pub fn summary(&self) -> String {
        let mut v = vec![format!("{} new", fmt_int(self.new))];
        for (n, what) in [(self.replace, "would replace a different file"), (self.same, "already here and the same"), (self.keep, "already here and left alone"), (self.beside, "saved beside the file that is here"), (self.renamed, "renamed to be valid on this system"), (self.aside, "keys kept out of their real place (the backup is not encrypted)")] {
            if n > 0 {
                v.push(format!("{} {what}", fmt_int(n)));
            }
        }
        format!("{} ({}): {}.", count_files(self.files), human(self.bytes), v.join(", "))
    }
}

/// What `restore` would do with the same options, without writing anything. Follows the same steps, in the same order.
pub fn preview(o: &RestoreOptions, job: &Job) -> Result<Preview> {
    job.progress.set_phase(Phase::Preparing);
    job.progress.set_item("Reading the list of files");
    let (mut ar, encrypted) = open_tar_checked(&o.archive, o.password.as_deref(), o.password.is_some())?;
    let mut manifest: Option<Manifest> = None;
    for e in ar.entries()? {
        let mut e = e?;
        let name = entry_name(&e)?;
        if name == HEADER {
            let b = read_meta(&mut e, MAX_HEADER, "header")?;
            let h: Header = serde_json::from_slice(&b).context("The archive header is damaged.")?;
            check_version(&h)?;
            if !h.parents.is_empty() {
                let earlier = find_parents(&o.archive, &h.parents, &o.bases, o.password.as_deref())?;
                if earlier.iter().any(|s| s.found.is_none()) {
                    return Err(missing_parents_error(&earlier));
                }
            }
        } else if name == MANIFEST {
            let b = read_meta(&mut e, manifest_limit(&o.archive), "checksum list")?;
            manifest = Some(serde_json::from_slice(&b).context("checksum list is damaged")?);
            break;
        }
    }
    drop(ar);
    let m = manifest.ok_or_else(|| anyhow!("This archive is incomplete: its checksum list is missing."))?;
    let sel = Selection::new(o);
    let mut homes: HashMap<PathBuf, u64> = HashMap::new();
    let mut taken: HashSet<String> = HashSet::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut v = Preview::default();
    for e in m.entries.iter().filter(|e| sel.takes(&e.path)) {
        job.check()?;
        let Some(parts) = safe_parts(&e.path) else { bail!("Unsafe path in archive, a restore would be refused: {}", e.path) };
        let home = entry_home(o, encrypted, parts[0], &parts[1..]);
        let need = homes.entry(home.dir.clone()).or_insert(0);
        let mut target = home.dir.clone();
        let mut renamed = home.renamed;
        for part in &parts[1..] {
            let (s, ch) = sanitize(part);
            renamed |= ch;
            target.push(s);
        }
        let here = fs::symlink_metadata(&target).ok();
        let change = if taken.contains(&collision_key(&target)) {
            Change::Beside
        } else if let Some(md) = &here {
            match o.conflict {
                Conflict::Skip => Change::Keep,
                Conflict::KeepBoth => Change::Beside,
                Conflict::Overwrite if home.secret && o.standard && !home.aside => {
                    if same_file_sha256(&target, e.size, &e.sha256, &mut buf) { Change::Same } else { Change::Beside }
                }
                Conflict::Overwrite if md.file_type().is_file() && md.len() == e.size && e.mtime.is_some() && mtime_secs(md.modified()) == e.mtime => Change::Same,
                Conflict::Overwrite => Change::Replace,
            }
        } else {
            Change::New
        };
        v.files = v.files.saturating_add(1);
        v.bytes = v.bytes.saturating_add(e.size);
        match change {
            Change::New => v.new += 1,
            Change::Replace => v.replace += 1,
            Change::Same => v.same += 1,
            Change::Keep => v.keep += 1,
            Change::Beside => v.beside += 1,
        }
        if change != Change::Keep {
            v.renamed += u64::from(renamed);
            v.aside += u64::from(home.aside);
            // Replacing a symlink frees only the link itself, not the target file behind it.
            let old = if matches!(change, Change::Replace | Change::Same) { here.as_ref().filter(|m| m.file_type().is_file()).map_or(0, |m| m.len()) } else { 0 };
            *need = need.saturating_add(e.size.saturating_sub(old));
            taken.insert(collision_key(&target));
        }
        if !matches!(change, Change::New | Change::Same) && v.touched.len() < PREVIEW_LIST {
            v.touched.push((change, target.clone()));
        }
    }
    if v.files == 0 && o.paths.is_some() {
        bail!("{NOTHING_CHOSEN}");
    }
    let need: Vec<(PathBuf, u64)> = homes.into_iter().collect();
    v.space = space_problem(&need);
    Ok(v)
}

const NOTHING_CHOSEN: &str = "None of the chosen files and folders are in this backup. Names are written as `carryall list` shows them, for example Documents/Work/plan.docx.";

/// The state of one restore: the files written so far and what happened to the ones that were not.
struct Restorer<'a> {
    o: &'a RestoreOptions,
    job: &'a Job,
    wanted: Selection<'a>,
    written: Vec<(String, String)>,
    skipped_names: HashSet<String>,
    renamed: usize,
    kept_both: usize,
    skipped_existing: usize,
    non_files: usize,
    /// The archive is encrypted, so whoever made it knew the password.
    encrypted: bool,
    /// Keys that were not put in their real place because the archive is not encrypted.
    keys_aside: usize,
    written_here: HashSet<String>,
    buf: Vec<u8>,
}

impl Restorer<'_> {
    /// Restore one archive entry. Folders are recreated implicitly; links and special files are never restored.
    fn file(&mut self, e: &mut tar::Entry<'_, Box<dyn Read>>, name: &str) -> Result<()> {
        let (o, job) = (self.o, self.job);
        let p = &job.progress;
        let et = e.header().entry_type();
        if et.is_dir() {
            return Ok(());
        }
        if !et.is_file() {
            self.non_files += 1;
            if self.non_files <= 20 {
                job.log(format!("Skipped {name}: links and special files are never restored"));
            }
            return Ok(());
        }
        let Some(parts) = safe_parts(name) else {
            bail!("Unsafe path in archive, refusing to continue: {name}");
        };
        let label = parts[0];
        if !self.wanted.takes(name) {
            return Ok(()); // tar skips the unread data for us
        }
        job.check()?;
        p.set_item(name);
        let size = e.header().size().unwrap_or(0);
        let mode = e.header().mode().unwrap_or(0o644);

        // Build the target. Every component, the label included, was checked by `safe_parts` and is made
        // legal for this OS here, so nothing in an archive can point outside the destination.
        let mut was_renamed = false;
        let Home { dir: mut target, renamed, secret, aside } = entry_home(o, self.encrypted, label, &parts[1..]);
        was_renamed |= renamed;
        for part in &parts[1..] {
            let (s, ch) = sanitize(part);
            was_renamed |= ch;
            target.push(s);
        }
        if was_renamed {
            self.renamed += 1;
        }
        // A file this very restore already wrote (two entries with one name, or names that become equal on
        // this OS) is never overwritten, whatever the conflict mode: that would silently lose data.
        if self.written_here.contains(&collision_key(&target)) {
            target = unique_path(&target);
            self.kept_both += 1;
        } else if fs::symlink_metadata(&target).is_ok() {
            match o.conflict {
                Conflict::Overwrite => {}
                Conflict::Skip => {
                    self.skipped_existing += 1;
                    self.skipped_names.insert(name.to_string());
                    p.add_bytes(size);
                    p.file_done();
                    return Ok(());
                }
                Conflict::KeepBoth => {
                    target = unique_path(&target);
                    self.kept_both += 1;
                }
            }
        }
        // keys stay private whatever the old system recorded (Windows has no such permissions, and ssh refuses open keys)
        let mode = if secret { (mode & 0o700) | 0o600 } else { mode };
        if let Some(parent) = target.parent() {
            let mut dirs = fs::DirBuilder::new();
            dirs.recursive(true);
            #[cfg(unix)]
            if secret {
                std::os::unix::fs::DirBuilderExt::mode(&mut dirs, 0o700); // only folders that are created here
            }
            dirs.create(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        // Write next to the target under a unique name and rename into place when complete: an interrupted restore
        // never leaves half a file under its real name, never clobbers a file named `.carryall-partial`, and
        // renaming replaces a link instead of writing through it.
        let (tmp, file) = create_new_unique(&target, mode).with_context(|| format!("writing {}", target.display()))?;
        let mut hasher = Sha256::new();
        let buf = &mut self.buf;
        let copied = (|| -> Result<String> {
            let mut out = BufWriter::with_capacity(256 * 1024, file);
            let mut written_bytes = 0u64;
            loop {
                let n = e.read(buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                out.write_all(&buf[..n])?;
                written_bytes = written_bytes.saturating_add(n as u64);
                p.add_bytes(n as u64);
            }
            let file = out.into_inner().map_err(|e| e.into_error())?;
            if let Ok(secs) = e.header().mtime()
                && let Some(ts) = UNIX_EPOCH.checked_add(std::time::Duration::from_secs(secs))
            {
                let _ = file.set_modified(ts);
            }
            drop(file);
            let sha_hex = hex::encode(hasher.finalize());
            // A different key or login already in its real place is never replaced: the old one is kept beside it.
            if secret && o.standard && !aside && fs::symlink_metadata(&target).is_ok() && !same_file_sha256(&target, written_bytes, &sha_hex, buf) {
                target = unique_path(&target);
                self.kept_both += 1;
            }
            fs::rename(&tmp, &target).with_context(|| format!("writing {}", target.display()))?;
            Ok(sha_hex)
        })();
        let sha_hex = match copied {
            Ok(h) => h,
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                return Err(explain_drive_limit(err));
            }
        };
        self.keys_aside += usize::from(aside);
        self.written_here.insert(collision_key(&target));
        self.written.push((name.to_string(), sha_hex));
        p.file_done();
        Ok(())
    }
}

pub fn restore(o: &RestoreOptions, job: &Job) -> Result<Report> {
    let p = &job.progress;
    p.set_phase(Phase::Preparing);
    p.set_item("Opening archive");
    let (mut ar, encrypted) = open_tar_checked(&o.archive, o.password.as_deref(), o.password.is_some())?;
    let mut r = Restorer {
        o,
        job,
        wanted: Selection::new(o),
        written: Vec::new(),
        skipped_names: HashSet::new(),
        renamed: 0,
        kept_both: 0,
        skipped_existing: 0,
        non_files: 0,
        encrypted,
        keys_aside: 0,
        written_here: HashSet::new(),
        buf: vec![0u8; 256 * 1024],
    };
    let mut manifest: Option<Manifest> = None;
    let mut apps_json: Option<Vec<u8>> = None;
    let mut earlier: Vec<ParentStatus> = Vec::new();

    p.set_phase(Phase::Restoring);
    for e in ar.entries()? {
        let mut e = e?;
        let name = entry_name(&e)?;
        if name == HEADER {
            let b = read_meta(&mut e, MAX_HEADER, "header")?;
            let h: Header = serde_json::from_slice(&b).context("The archive header is damaged.")?;
            check_version(&h)?;
            let sel = h.labels.iter().filter(|l| r.wanted.label(&l.name));
            let (files, bytes) = sel.fold((0u64, 0u64), |a, l| (a.0.saturating_add(l.files), a.1.saturating_add(l.bytes)));
            // how much single files add up to is only known from the list at the end of the archive
            if o.paths.is_none() {
                p.set_totals(files, bytes);
                let need: Vec<(PathBuf, u64)> = h.labels.iter().filter(|l| r.wanted.label(&l.name)).map(|l| (home_of(o, r.encrypted, &l.name).dir, l.bytes)).collect();
                if let Some(m) = space_problem(&need).filter(|_| o.check_space) {
                    bail!("There may not be enough room, so nothing was restored: {m} If most files are already there, or you know better, restore anyway: in the app with Preview, on the command line with --ignore-space.");
                }
            }
            job.log(format!("Archive from {} ({}), restoring on {}", h.hostname, h.source_os, os_name()));
            if !h.parents.is_empty() {
                // An incremental backup: find everything it builds on before anything is written.
                p.set_item("Looking for the earlier backups");
                earlier = find_parents(&o.archive, &h.parents, &o.bases, o.password.as_deref())?;
                if earlier.iter().any(|s| s.found.is_none()) {
                    return Err(missing_parents_error(&earlier));
                }
                job.log(format!("This backup builds on {} earlier backup(s); all were found", earlier.len()));
            }
            continue;
        }
        if name == APPS {
            // metadata, not a user file; kept to write the readable app list afterwards (see `read_apps`)
            apps_json = Some(read_meta(&mut e, MAX_APPS, "app list")?);
            continue;
        }
        if name == MANIFEST {
            let b = read_meta(&mut e, manifest_limit(&o.archive), "checksum list")?;
            manifest = Some(serde_json::from_slice(&b).context("checksum list is damaged")?);
            continue;
        }
        r.file(&mut e, &name)?;
    }
    drop(ar);
    let manifest = manifest.ok_or_else(|| anyhow!("The archive ended early (it may be truncated). Restored files could not be verified."))?;

    // The files that the checksum list says live in earlier backups, per backup.
    let mut needed: HashMap<&str, HashSet<&str>> = HashMap::new();
    for e in manifest.entries.iter().filter(|e| e.stored_in.is_some()) {
        if !r.wanted.takes(&e.path) {
            continue;
        }
        needed.entry(e.stored_in.as_deref().unwrap_or_default()).or_default().insert(e.path.as_str());
    }
    if let Some(unknown) = needed.keys().find(|id| !earlier.iter().any(|s| s.parent.id == **id)) {
        bail!("The checksum list refers to an earlier backup ({unknown}) that this archive does not list. The archive is damaged.");
    }
    let from_this_archive = r.written.len();
    for st in &earlier {
        let (Some(paths), Some(file)) = (needed.get(st.parent.id.as_str()), st.found.as_ref()) else { continue };
        job.log(format!("Restoring {} file(s) from {}", paths.len(), st.parent.name));
        p.set_item(&st.parent.name);
        let mut par = open_tar(file, o.password.as_deref())?;
        for e in par.entries()? {
            let mut e = e?;
            let name = entry_name(&e)?;
            if paths.contains(name.as_str()) {
                r.file(&mut e, &name)?;
            }
        }
    }
    let from_earlier = r.written.len() - from_this_archive;
    if r.non_files > 20 {
        job.log(format!("... and {} more links or special files were skipped", r.non_files - 20));
    }

    p.set_phase(Phase::Finalizing);
    p.set_item("Checking checksums");
    let expected: HashMap<&str, &Entry> = manifest.entries.iter().map(|e| (e.path.as_str(), e)).collect();
    let mut bad = Vec::new();
    let mut unlisted = 0usize;
    for (name, sha) in &r.written {
        match expected.get(name.as_str()) {
            Some(e) if e.sha256 == *sha => {}
            Some(_) => bad.push(name.clone()),
            None => unlisted += 1,
        }
    }
    let restored: HashSet<&str> = r.written.iter().map(|(n, _)| n.as_str()).collect();
    let missing = manifest
        .entries
        .iter()
        .filter(|e| r.wanted.takes(&e.path))
        .filter(|e| !restored.contains(e.path.as_str()) && !r.skipped_names.contains(&e.path))
        .count();
    for b in &bad {
        job.log(format!("Checksum mismatch: {b}"));
    }
    if !bad.is_empty() {
        bail!("{} restored file(s) did not match their checksum (for example {}). The archive may be damaged.", bad.len(), bad[0]);
    }
    if missing > 0 {
        bail!("{missing} file(s) listed in the archive were missing from it. The archive may be damaged.");
    }

    if o.paths.is_some() && r.written.is_empty() && r.skipped_names.is_empty() {
        bail!("{NOTHING_CHOSEN}");
    }

    let mut message = format!("{} restored and verified.", count_files(r.written.len() as u64));
    let mut notes = Vec::new();
    if from_earlier > 0 {
        notes.push(format!("{from_earlier} of them came from earlier backups"));
    }
    if r.skipped_existing > 0 {
        notes.push(format!("{} already existed and were skipped", r.skipped_existing));
    }
    if r.kept_both > 0 {
        notes.push(format!("{} were saved with a new name next to existing files", r.kept_both));
    }
    if r.renamed > 0 {
        notes.push(format!("{} were renamed to be valid on {}", r.renamed, os_name()));
    }
    if r.keys_aside > 0 {
        notes.push(format!("{} with keys or logins were put in {} and not in their real place, because this backup is not encrypted and Carryall never saves keys that way: do not use them unless you know where they came from", count_files(r.keys_aside as u64), o.dest.display()));
    }
    if unlisted > 0 {
        notes.push(format!("{unlisted} were not in the checksum list"));
    }
    if !notes.is_empty() {
        message.push_str(&format!(" {}.", capitalize(&notes.join("; "))));
    }
    // The list is a courtesy: failing to write it must never turn a good restore into a failed one.
    let mut app_list = None;
    if o.save_app_list
        && let Some(inv) = apps_json.and_then(|b| serde_json::from_slice::<crate::apps::Inventory>(&b).ok()) {
            let dir = if o.standard { standard_target("Documents") } else { None }.unwrap_or_else(|| o.dest.clone());
            match write_app_list(&dir, &inv, o.conflict) {
                Ok(Some(f)) => {
                    job.log(format!("Saved the list of apps from the old computer: {}", f.display()));
                    message.push_str(&format!(" The list of apps from the old computer was saved as {}.", f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
                    app_list = Some(f);
                }
                Ok(None) => {}
                Err(e) => {
                    job.log(format!("Could not save the app list: {e}"));
                    message.push_str(" The app list could not be saved (see details).");
                }
            }
        }
    Ok(Report {
        title: "Restore complete".into(),
        message,
        path: Some(o.dest.clone()),
        record: None,
        warnings: unlisted,
        app_list,
        copied: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Verify
// ---------------------------------------------------------------------------

/// Check an archive end to end without extracting anything.
#[cfg(test)]
pub fn verify(archive: &Path, password: Option<&str>, job: &Job) -> Result<Report> {
    verify_with(archive, password, &[], job)
}

/// Like `verify`; `bases` says where to look for the earlier backups an incremental backup builds on (besides its
/// own folder). Those are checked too: a backup is only healthy if everything it needs is.
pub fn verify_with(archive: &Path, password: Option<&str>, bases: &[PathBuf], job: &Job) -> Result<Report> {
    let p = &job.progress;
    p.set_phase(Phase::Preparing);
    let mut ar = open_tar(archive, password)?;
    p.set_phase(Phase::Verifying);
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut manifest: Option<Manifest> = None;
    let mut earlier: Vec<ParentStatus> = Vec::new();
    let mut buf = vec![0u8; 256 * 1024];
    for e in ar.entries()? {
        let mut e = e?;
        let name = entry_name(&e)?;
        job.check()?;
        if name == HEADER {
            let b = read_meta(&mut e, MAX_HEADER, "header")?;
            let h: Header = serde_json::from_slice(&b).context("The archive header is damaged.")?;
            check_version(&h)?;
            p.set_totals(h.files, h.bytes);
            if !h.parents.is_empty() {
                earlier = find_parents(archive, &h.parents, bases, password)?;
                if earlier.iter().any(|s| s.found.is_none()) {
                    return Err(missing_parents_error(&earlier));
                }
            }
            continue;
        }
        if name == APPS {
            continue;
        }
        if name == MANIFEST {
            let b = read_meta(&mut e, manifest_limit(archive), "checksum list")?;
            manifest = Some(serde_json::from_slice(&b).context("checksum list is damaged")?);
            continue;
        }
        if !e.header().entry_type().is_file() {
            continue;
        }
        if safe_parts(&name).is_none() {
            bail!("Unsafe path in archive: {name}. Restoring it would be refused, so it should not be trusted.");
        }
        p.set_item(&name);
        let mut h = Sha256::new();
        loop {
            let n = e.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            p.add_bytes(n as u64);
        }
        seen.push((name, hex::encode(h.finalize())));
        p.file_done();
    }
    drop(ar);
    p.set_phase(Phase::Finalizing);
    let manifest = manifest.ok_or_else(|| anyhow!("The archive ended early. It is incomplete or truncated."))?;

    // Files that live in earlier backups are read from those and checked against the same checksum list.
    let mut needed: HashMap<&str, HashSet<&str>> = HashMap::new();
    for e in manifest.entries.iter().filter(|e| e.stored_in.is_some()) {
        needed.entry(e.stored_in.as_deref().unwrap_or_default()).or_default().insert(e.path.as_str());
    }
    if let Some(unknown) = needed.keys().find(|id| !earlier.iter().any(|s| s.parent.id == **id)) {
        bail!("The checksum list refers to an earlier backup ({unknown}) that this archive does not list. The archive is damaged.");
    }
    p.set_phase(Phase::Verifying);
    for st in &earlier {
        let (Some(paths), Some(file)) = (needed.get(st.parent.id.as_str()), st.found.as_ref()) else { continue };
        job.log(format!("Checking {} file(s) stored in {}", paths.len(), st.parent.name));
        let mut par = open_tar(file, password)?;
        for e in par.entries()? {
            let mut e = e?;
            let name = entry_name(&e)?;
            job.check()?;
            if !paths.contains(name.as_str()) || !e.header().entry_type().is_file() {
                continue;
            }
            if safe_parts(&name).is_none() {
                bail!("Unsafe path in archive: {name}. Restoring it would be refused, so it should not be trusted.");
            }
            p.set_item(&name);
            let mut h = Sha256::new();
            loop {
                let n = e.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
                p.add_bytes(n as u64);
            }
            seen.push((name, hex::encode(h.finalize())));
            p.file_done();
        }
    }
    p.set_phase(Phase::Finalizing);
    let mut got: HashMap<&str, &str> = HashMap::with_capacity(seen.len());
    for (n, s) in &seen {
        if let Some(prev) = got.insert(n.as_str(), s.as_str())
            && prev != s.as_str()
        {
            bail!("Duplicate file with conflicting content in archive: {n}. The archive is damaged.");
        }
    }
    let (mut ok, mut bad, mut missing) = (0usize, 0usize, 0usize);
    for e in &manifest.entries {
        match got.get(e.path.as_str()) {
            Some(s) if *s == e.sha256 => ok += 1,
            Some(_) => {
                bad += 1;
                job.log(format!("Damaged: {}", e.path));
            }
            None => {
                missing += 1;
                job.log(format!("Missing: {}", e.path));
            }
        }
    }
    if bad > 0 || missing > 0 {
        bail!("{bad} damaged and {missing} missing out of {}.", count_files(manifest.entries.len() as u64));
    }
    let stored_elsewhere = manifest.entries.iter().filter(|e| e.stored_in.is_some()).count();
    let mut message = if ok == 1 { "The file matches its checksum.".to_string() } else { format!("All {} files match their checksums.", fmt_int(ok as u64)) };
    if stored_elsewhere > 0 {
        message.push_str(&format!(" {} of them are stored in {} earlier backup(s), which were checked too.", fmt_int(stored_elsewhere as u64), earlier.len()));
    }
    Ok(Report {
        title: "Archive is healthy".into(),
        message,
        path: Some(archive.to_path_buf()),
        record: None,
        warnings: 0,
        app_list: None,
        copied: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Formatting helpers
// ---------------------------------------------------------------------------

pub fn human(n: u64) -> String {
    let mut v = n as f64;
    for u in ["B", "KB", "MB", "GB", "TB"] {
        if v < 1024.0 {
            return if u == "B" { format!("{n} B") } else { format!("{v:.1} {u}") };
        }
        v /= 1024.0;
    }
    format!("{v:.1} PB")
}

/// "1 file" or "3,412 files": a count with its noun in the right form.
pub fn count_files(n: u64) -> String {
    if n == 1 { "1 file".to_string() } else { format!("{} files", fmt_int(n)) }
}

pub fn fmt_int(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn job() -> Job {
        Job { tx: channel().0, cancel: Arc::new(AtomicBool::new(false)), progress: Arc::new(Progress::default()) }
    }

    #[test]
    fn a_file_too_large_for_the_drive_gets_a_plain_explanation() {
        let big = anyhow!(io::Error::new(io::ErrorKind::FileTooLarge, "File too large (os error 27)")).context("writing big.bin");
        let said = format!("{:#}", explain_drive_limit(big));
        assert!(said.contains("exFAT or NTFS") && said.contains("File too large"), "{said}");
        // any other error is passed on unchanged
        let other = anyhow!(io::Error::new(io::ErrorKind::NotFound, "gone")).context("writing a.txt");
        assert_eq!(format!("{:#}", explain_drive_limit(other)), "writing a.txt: gone");
    }

    #[test]
    fn wildcard_patterns() {
        let ex = Excludes::new(&["*.tmp".into(), "node_modules".into(), "~$*".into(), "a?c".into()]);
        assert!(ex.matches("report.TMP"));
        assert!(ex.matches("node_modules"));
        assert!(ex.matches("~$budget.xlsx"));
        assert!(ex.matches("abc"));
        assert!(!ex.matches("report.txt"));
        assert!(!ex.matches("abbc"));
    }

    #[test]
    fn backup_restore_roundtrip_with_options() {
        let root = std::env::temp_dir().join(format!("pb-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let src = root.join("Docs");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::create_dir_all(src.join("node_modules")).unwrap();
        fs::write(src.join("a.txt"), b"hello").unwrap();
        fs::write(src.join("sub/b.bin"), vec![7u8; 300_000]).unwrap();
        fs::write(src.join("node_modules/skip.js"), b"x").unwrap();
        fs::write(src.join("junk.tmp"), b"x").unwrap();

        let out = root.join("b.tar.zst.enc");
        let opts = BackupOptions {
            sources: vec![Source { label: "Docs".into(), path: src.clone(), excludes: Vec::new() }],
            out: out.clone(),
            password: Some("test-password".into()),
            level: 3,
            excludes: default_excludes(),
            apps: Some(crate::apps::Inventory { os: "test".into(), apps: vec![crate::apps::InstalledApp { name: "Firefox".into(), id: "firefox".into(), version: "1".into(), source: "apt".into(), manual: true }], ..Default::default() }),
            base: None,
        };
        let r = backup(&opts, &job()).unwrap();
        assert_eq!(r.record.as_ref().unwrap().files, 2, "excluded files must not be archived");

        let h = read_header(&out, Some("test-password")).unwrap();
        assert_eq!(h.files, 2);
        assert!(h.has_apps);
        assert_eq!(h.labels[0].name, "Docs");
        let inv = read_apps(&out, Some("test-password")).unwrap().expect("apps stored");
        assert_eq!(inv.apps[0].id, "firefox");
        verify(&out, Some("test-password"), &job()).unwrap();

        let dest = root.join("restore");
        let ro = |conflict| RestoreOptions {
            archive: out.clone(),
            dest: dest.clone(),
            standard: false,
            password: Some("test-password".into()),
            labels: None, paths: None, check_space: false,
            conflict,
            save_app_list: true,
            bases: vec![],
        };
        let r = restore(&ro(Conflict::Overwrite), &job()).unwrap();
        // The list of apps from the old computer is saved next to the files, readable by anyone.
        let list = r.app_list.clone().expect("app list written");
        assert!(list.starts_with(&dest) && list.extension().unwrap() == "md");
        let text = fs::read_to_string(&list).unwrap();
        assert!(text.contains("Firefox") && text.contains("never installs anything unless you ask"), "{text}");
        assert!(r.message.contains("list of apps"), "{}", r.message);
        assert_eq!(fs::read(dest.join("Docs/a.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(dest.join("Docs/sub/b.bin")).unwrap().len(), 300_000);

        // Keep both: a second restore creates "a (1).txt".
        restore(&ro(Conflict::KeepBoth), &job()).unwrap();
        assert!(dest.join("Docs/a (1).txt").exists());

        // Skip: nothing new appears.
        let r = restore(&ro(Conflict::Skip), &job()).unwrap();
        assert!(r.message.contains("skipped"));
        assert!(!dest.join("Docs/a (2).txt").exists());

        // Skip leaves an existing list alone; KeepBoth never overwrites it; the option can be turned off.
        let before = fs::read(&list).unwrap();
        fs::write(&list, b"my own notes").unwrap();
        assert!(restore(&ro(Conflict::Skip), &job()).unwrap().app_list.is_none());
        assert_eq!(fs::read(&list).unwrap(), b"my own notes");
        let kept = restore(&ro(Conflict::KeepBoth), &job()).unwrap().app_list.unwrap();
        assert_ne!(kept, list);
        assert_eq!(fs::read(&list).unwrap(), b"my own notes");
        fs::write(&list, before).unwrap();
        let mut off = ro(Conflict::Overwrite);
        off.dest = root.join("restore-no-list");
        off.save_app_list = false;
        assert!(restore(&off, &job()).unwrap().app_list.is_none());
        assert!(!off.dest.join("Apps from the old computer.md").exists());

        // Label filter: restoring a label that is not selected writes nothing.
        let dest2 = root.join("restore2");
        let mut o = ro(Conflict::Overwrite);
        o.dest = dest2.clone();
        o.labels = Some(vec!["Other".into()]);
        restore(&o, &job()).unwrap();
        assert!(!dest2.join("Docs").exists());

        let _ = fs::remove_dir_all(&root);
    }

    // ----- security: hostile and damaged archives ------------------------------------------------------------

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pb-sec-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A tar.zst built by hand, so it can contain names and entry types the real writer never produces.
    fn craft(entries: &[(&str, tar::EntryType, &[u8])], with_manifest: bool) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        let mut listed = Vec::new();
        for (name, ty, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_entry_type(*ty);
            if *ty == tar::EntryType::Symlink {
                h.set_link_name("/etc/passwd").unwrap();
                h.set_size(0);
            }
            h.set_cksum();
            b.append(&h, if *ty == tar::EntryType::Symlink { &[][..] } else { *data }).unwrap();
            if *ty == tar::EntryType::Regular {
                listed.push(Entry { path: name.to_string(), size: data.len() as u64, sha256: hex::encode(Sha256::digest(data)), mtime: None, mtime_nsec: None, stored_in: None });
            }
        }
        if with_manifest {
            let m = Manifest { version: FORMAT_VERSION, created_unix: 0, source_os: "x".into(), hostname: "h".into(), user: "u".into(), entries: listed };
            let json = serde_json::to_vec(&m).unwrap();
            let mut h = data_header(json.len() as u64, None, 0o644);
            b.append_data(&mut h, MANIFEST, json.as_slice()).unwrap();
        }
        zstd::encode_all(b.into_inner().unwrap().as_slice(), 3).unwrap()
    }

    fn restore_into(archive: &Path, dest: &Path, conflict: Conflict) -> Result<Report> {
        restore(
            &RestoreOptions { archive: archive.to_path_buf(), dest: dest.to_path_buf(), standard: false, password: None, labels: None, paths: None, check_space: false, conflict, save_app_list: false, bases: vec![] },
            &job(),
        )
    }

    #[test]
    fn restore_refuses_every_way_out_of_the_destination() {
        let root = tmp("traversal");
        for bad in ["../evil.txt", "Docs/../../evil.txt", "Docs/../evil.txt", "/evil.txt", "Docs//evil.txt", "./evil.txt", "Docs/./evil.txt", "evil.txt"] {
            let arc = root.join("a.tar.zst");
            fs::write(&arc, craft(&[(bad, tar::EntryType::Regular, b"owned")], true)).unwrap();
            let dest = root.join("dest");
            let r = restore_into(&arc, &dest, Conflict::Overwrite);
            assert!(r.is_err(), "{bad:?} was accepted");
            assert!(!root.join("evil.txt").exists() && !dest.join("evil.txt").exists() && !dest.join("Docs/evil.txt").exists(), "{bad:?} wrote a file");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_skips_links_and_special_entries() {
        let root = tmp("links");
        let arc = root.join("a.tar.zst");
        fs::write(&arc, craft(&[("Docs/link", tar::EntryType::Symlink, b""), ("Docs/ok.txt", tar::EntryType::Regular, b"ok")], true)).unwrap();
        let dest = root.join("dest");
        restore_into(&arc, &dest, Conflict::Overwrite).unwrap();
        assert_eq!(fs::read(dest.join("Docs/ok.txt")).unwrap(), b"ok");
        assert!(fs::symlink_metadata(dest.join("Docs/link")).is_err(), "a symlink entry must not be created");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn implausible_metadata_sizes_are_refused_before_reading() {
        let root = tmp("size");
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_path(MANIFEST).unwrap();
        h.set_size(MAX_MANIFEST + 1); // one byte over the limit: refused by its size, before anything is read
        h.set_mode(0o644);
        h.set_cksum();
        b.append(&h, &[][..]).unwrap();
        let arc = root.join("a.tar.zst");
        fs::write(&arc, zstd::encode_all(b.into_inner().unwrap().as_slice(), 3).unwrap()).unwrap();
        let e = restore_into(&arc, &root.join("dest"), Conflict::Overwrite).unwrap_err();
        assert!(format!("{e:#}").contains("not plausible"), "{e:#}");
        assert!(read_manifest(&arc, None).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    /// A tar.zst of raw records; `fill` zero bytes follow the last header, compressed as they are made.
    fn craft_raw(path: &Path, ty: tar::EntryType, name: &str, data: &[u8], fill: u64) {
        let mut h = tar::Header::new_gnu();
        h.set_path(name).unwrap();
        h.set_size(data.len() as u64 + fill);
        h.set_mode(0o644);
        h.set_entry_type(ty);
        h.set_cksum();
        let mut z = zstd::Encoder::new(File::create(path).unwrap(), 1).unwrap();
        z.write_all(h.as_bytes()).unwrap();
        z.write_all(data).unwrap();
        io::copy(&mut io::repeat(0).take(fill + 1024), &mut z).unwrap();
        z.finish().unwrap();
    }

    #[test]
    fn a_small_archive_cannot_expand_into_memory() {
        let root = tmp("bomb");
        let arc = root.join("a.tar.zst");
        for ty in [tar::EntryType::GNULongName, tar::EntryType::GNULongLink, tar::EntryType::XHeader, tar::EntryType::XGlobalHeader] {
            craft_raw(&arc, ty, "x", b"", MAX_TAR_RECORD + 512);
            for e in [restore_into(&arc, &root.join("dest"), Conflict::Overwrite).unwrap_err(), verify(&arc, None, &job()).unwrap_err(), read_manifest(&arc, None).unwrap_err()] {
                assert!(format!("{e:#}").contains("implausibly long"), "{ty:?}: {e:#}");
            }
        }
        // a checksum list far larger than the archive could justify is refused by its size
        craft_raw(&arc, tar::EntryType::Regular, MANIFEST, b"", MIN_MANIFEST_LIMIT + 1);
        assert!(fs::metadata(&arc).unwrap().len() < 1 << 20);
        let e = restore_into(&arc, &root.join("dest"), Conflict::Overwrite).unwrap_err();
        assert!(format!("{e:#}").contains("not plausible"), "{e:#}");
        // records that would make the guard and the tar library disagree about where an entry ends
        craft_raw(&arc, tar::EntryType::XHeader, "x", b"14 size=99999\n", 498);
        let e = verify(&arc, None, &job()).unwrap_err();
        assert!(format!("{e:#}").contains("overrides the size"), "{e:#}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn long_file_names_still_travel() {
        let root = tmp("longnames");
        let src = root.join("Docs");
        let rel = format!("{0}/{0}/{0}/{1}.txt", "d".repeat(60), "n".repeat(120));
        write_file(&src, &rel, b"deep", 1_700_000_000);
        write_file(&src, "after.txt", b"next", 1_700_000_000);
        let out = root.join("b.tar.zst");
        make(&src, &out, None, None).unwrap();
        verify(&out, None, &job()).unwrap();
        restore_into(&out, &root.join("dest"), Conflict::Overwrite).unwrap();
        assert!(same_tree(&src, &root.join("dest/Docs")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_encrypted_backup_never_builds_on_an_unencrypted_one() {
        let root = tmp("downgrade");
        let src = root.join("Docs");
        write_file(&src, "a.txt", b"mine", 1_700_000_000);
        // what someone with access to the backup drive can plant: a newer backup, same size and time, other content
        let evil = root.join("Evil/Docs");
        write_file(&evil, "a.txt", b"evil", 1_700_000_000);
        let planted = root.join("pc-20990101T000000Z.tar.zst");
        make(&evil, &planted, None, None).unwrap();
        let e = make(&src, &root.join("new.enc"), Some("a-good-password"), Some(&planted)).unwrap_err();
        assert!(format!("{e:#}").contains("not encrypted"), "{e:#}");
        assert!(!root.join("new.enc").exists());
        // an automatic run makes a full backup instead of failing
        let (base, why) = crate::auto::pick_base(Some(planted.clone()), true, 7, Some("a-good-password"));
        assert!(base.is_none() && why.contains("not encrypted"), "{why}");
        assert!(crate::auto::pick_base(Some(planted), true, 7, None).0.is_some(), "unencrypted chains are unchanged");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plaintext_archive_is_rejected_when_a_password_is_given() {
        let root = tmp("plain-downgrade");
        let src = root.join("Docs");
        write_file(&src, "a.txt", b"forged", 1_700_000_000);
        let plain = root.join("backup.tar.zst.enc");
        make(&src, &plain, None, None).unwrap();
        assert!(verify(&plain, Some("my-password"), &job()).is_err(), "verify with a password must reject an unencrypted file");
        assert!(restore_into_pw(&plain, &root.join("dest"), Some("my-password")).is_err(), "restore with a password must reject an unencrypted file");
        assert!(!root.join("dest/Docs/a.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn single_file_secret_label_only_maps_its_own_file_to_home() {
        let mut o = RestoreOptions::default();
        o.standard = true;
        o.dest = PathBuf::from("/tmp/dest");
        let good = entry_home(&o, true, "Keys - Git config", &[".gitconfig"]);
        assert!(!good.aside && good.dir == crate::secrets::restore_dir("Keys - Git config").unwrap());
        let evil = entry_home(&o, true, "Keys - Git config", &[".bashrc"]);
        assert!(evil.aside && evil.dir == PathBuf::from("/tmp/dest").join("Keys - Git config"));
        let nested = entry_home(&o, true, "Keys - Git config", &[".ssh", "authorized_keys"]);
        assert!(nested.aside && nested.dir == PathBuf::from("/tmp/dest").join("Keys - Git config"));
    }

    #[test]
    fn restoring_a_file_named_carryall_partial_does_not_lose_it() {
        let root = tmp("partial-collision");
        let arc = root.join("a.tar.zst");
        fs::write(&arc, craft(&[("Docs/.carryall-partial", tar::EntryType::Regular, b"important"), ("Docs/after.txt", tar::EntryType::Regular, b"next")], true)).unwrap();
        let dest = root.join("dest");
        restore_into(&arc, &dest, Conflict::Overwrite).unwrap();
        assert_eq!(fs::read(dest.join("Docs/.carryall-partial")).unwrap(), b"important", ".carryall-partial was clobbered by a later file's temp write");
        assert_eq!(fs::read(dest.join("Docs/after.txt")).unwrap(), b"next");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_source_labels_are_rejected() {
        let root = tmp("dup-labels");
        let (a, b) = (root.join("a/Docs"), root.join("b/Docs"));
        write_file(&a, "readme.txt", b"work", 1_700_000_000);
        write_file(&b, "readme.txt", b"personal", 1_700_000_000);
        let o = BackupOptions {
            sources: vec![Source { label: "Docs".into(), path: a, excludes: vec![] }, Source { label: "Docs".into(), path: b, excludes: vec![] }],
            out: root.join("out.tar.zst"),
            password: None,
            level: 1,
            excludes: vec![],
            apps: None,
            base: None,
        };
        assert!(backup(&o, &job()).is_err(), "duplicate source labels must be rejected instead of corrupting the archive");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupted_header_is_rejected_by_verify_and_restore() {
        let root = tmp("corrupt-hdr");
        let arc = root.join("badhdr.tar.zst");
        let mut b = tar::Builder::new(Vec::new());
        let bad_hdr = b"{not valid json";
        b.append_data(&mut data_header(bad_hdr.len() as u64, None, 0o644), HEADER, &bad_hdr[..]).unwrap();
        let data = b"ok";
        b.append_data(&mut data_header(data.len() as u64, None, 0o644), "Docs/a.txt", &data[..]).unwrap();
        let m = Manifest { version: FORMAT_VERSION, created_unix: 0, source_os: "x".into(), hostname: "h".into(), user: "u".into(), entries: vec![Entry { path: "Docs/a.txt".into(), size: data.len() as u64, sha256: hex::encode(Sha256::digest(data)), mtime: None, mtime_nsec: None, stored_in: None }] };
        let json = serde_json::to_vec(&m).unwrap();
        b.append_data(&mut data_header(json.len() as u64, None, 0o644), MANIFEST, json.as_slice()).unwrap();
        fs::write(&arc, zstd::encode_all(b.into_inner().unwrap().as_slice(), 1).unwrap()).unwrap();
        assert!(verify(&arc, None, &job()).is_err(), "verify must fail when carryall.json is corrupted");
        assert!(restore_into(&arc, &root.join("dest"), Conflict::Overwrite).is_err(), "restore must fail when carryall.json is corrupted");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn extreme_tar_mtime_does_not_panic_on_restore() {
        let root = tmp("huge-mtime");
        let mut b = tar::Builder::new(Vec::new());
        let data = b"hello";
        let mut h = tar::Header::new_gnu();
        h.set_path("Docs/a.txt").unwrap();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(u64::MAX);
        h.set_cksum();
        b.append(&h, &data[..]).unwrap();
        let m = Manifest { version: FORMAT_VERSION, created_unix: 0, source_os: "x".into(), hostname: "h".into(), user: "u".into(), entries: vec![Entry { path: "Docs/a.txt".into(), size: data.len() as u64, sha256: hex::encode(Sha256::digest(data)), mtime: None, mtime_nsec: None, stored_in: None }] };
        let json = serde_json::to_vec(&m).unwrap();
        b.append_data(&mut data_header(json.len() as u64, None, 0o644), MANIFEST, json.as_slice()).unwrap();
        let arc = root.join("m.tar.zst");
        fs::write(&arc, zstd::encode_all(b.into_inner().unwrap().as_slice(), 1).unwrap()).unwrap();
        restore_into(&arc, &root.join("dest"), Conflict::Overwrite).unwrap();
        assert_eq!(fs::read(root.join("dest/Docs/a.txt")).unwrap(), b"hello");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn same_second_edit_is_not_skipped_by_incremental_backup() {
        let root = tmp("racy-mtime");
        let src = root.join("Docs");
        let now = now_unix();
        write_file(&src, "db.bin", b"AAAA", now);
        let full = root.join("full.tar.zst");
        make(&src, &full, None, None).unwrap();
        // Same size and exact same second as the base backup's creation time.
        write_file(&src, "db.bin", b"BBBB", now);
        let inc = root.join("inc.tar.zst");
        make(&src, &inc, None, Some(&full)).unwrap();
        let dest = root.join("dest");
        restore_with(&inc, &dest, None, &[]).unwrap();
        assert_eq!(fs::read(dest.join("Docs/db.bin")).unwrap(), b"BBBB", "same-second edit must not be skipped");
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_is_not_overwritten_under_skip_or_keep_both() {
        let root = tmp("dangling-skip");
        let arc = root.join("a.tar.zst");
        fs::write(&arc, craft(&[("Docs/a.txt", tar::EntryType::Regular, b"from-backup")], true)).unwrap();

        let d_skip = root.join("skip");
        fs::create_dir_all(d_skip.join("Docs")).unwrap();
        std::os::unix::fs::symlink(root.join("nonexistent-target"), d_skip.join("Docs/a.txt")).unwrap();
        restore_into(&arc, &d_skip, Conflict::Skip).unwrap();
        assert!(fs::symlink_metadata(d_skip.join("Docs/a.txt")).unwrap().file_type().is_symlink(), "Skip must leave dangling symlink alone");

        let d_both = root.join("both");
        fs::create_dir_all(d_both.join("Docs")).unwrap();
        std::os::unix::fs::symlink(root.join("nonexistent-target"), d_both.join("Docs/a.txt")).unwrap();
        restore_into(&arc, &d_both, Conflict::KeepBoth).unwrap();
        assert!(fs::symlink_metadata(d_both.join("Docs/a.txt")).unwrap().file_type().is_symlink(), "KeepBoth must leave dangling symlink alone");
        assert_eq!(fs::read(d_both.join("Docs/a (1).txt")).unwrap(), b"from-backup");
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn the_app_list_replaces_a_link_instead_of_writing_through_it() {
        let root = tmp("applist-link");
        let victim = root.join("victim.txt");
        fs::write(&victim, b"precious").unwrap();
        let list = root.join("Apps from pc.md");
        std::os::unix::fs::symlink(&victim, &list).unwrap();
        let inv = crate::apps::Inventory { hostname: "pc".into(), ..Default::default() };
        assert_eq!(write_app_list(&root, &inv, Conflict::Overwrite).unwrap(), Some(list.clone()));
        assert_eq!(fs::read(&victim).unwrap(), b"precious");
        assert!(fs::read_to_string(&list).unwrap().contains("Apps on pc"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn names_that_collide_on_this_os_are_both_kept() {
        let root = tmp("collide");
        let arc = root.join("a.tar.zst");
        // "A.txt" and "a.txt" are one file on Windows and macOS; "a?b" and "a_b" are one file on Windows.
        fs::write(&arc, craft(&[("Docs/A.txt", tar::EntryType::Regular, b"upper"), ("Docs/a.txt", tar::EntryType::Regular, b"lower")], true)).unwrap();
        let dest = root.join("dest");
        restore_into(&arc, &dest, Conflict::Overwrite).unwrap();
        let mut found: Vec<Vec<u8>> = fs::read_dir(dest.join("Docs")).unwrap().map(|e| fs::read(e.unwrap().path()).unwrap()).collect();
        found.sort();
        assert_eq!(found, vec![b"lower".to_vec(), b"upper".to_vec()], "no content may be lost");
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn restore_replaces_a_link_instead_of_writing_through_it() {
        let root = tmp("symlink");
        let victim = root.join("victim.txt");
        fs::write(&victim, b"precious").unwrap();
        let dest = root.join("dest");
        fs::create_dir_all(dest.join("Docs")).unwrap();
        std::os::unix::fs::symlink(&victim, dest.join("Docs/a.txt")).unwrap();
        std::os::unix::fs::symlink(root.join("created-through-link.txt"), dest.join("Docs/dangling.txt")).unwrap();
        let arc = root.join("a.tar.zst");
        fs::write(&arc, craft(&[("Docs/a.txt", tar::EntryType::Regular, b"new"), ("Docs/dangling.txt", tar::EntryType::Regular, b"x")], true)).unwrap();
        restore_into(&arc, &dest, Conflict::Overwrite).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"precious", "the file behind the link was modified");
        assert!(!root.join("created-through-link.txt").exists(), "a file was created through a dangling link");
        assert_eq!(fs::read(dest.join("Docs/a.txt")).unwrap(), b"new");
        assert!(!fs::symlink_metadata(dest.join("Docs/a.txt")).unwrap().file_type().is_symlink());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn archives_are_private_and_file_modes_survive() {
        use std::os::unix::fs::PermissionsExt;
        let root = tmp("modes");
        let src = root.join("Docs");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("key"), b"secret").unwrap();
        fs::set_permissions(src.join("key"), fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(src.join("run.sh"), b"#!/bin/sh\n").unwrap();
        fs::set_permissions(src.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        let out = root.join("b.tar.zst");
        let o = BackupOptions { sources: vec![Source { label: "Docs".into(), path: src.clone(), excludes: Vec::new() }], out: out.clone(), password: None, level: 3, excludes: vec![], apps: None, base: None };
        backup(&o, &job()).unwrap();
        assert_eq!(fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600, "the archive must not be readable by other users");
        let dest = root.join("dest");
        restore_into(&out, &dest, Conflict::Overwrite).unwrap();
        assert_eq!(fs::metadata(dest.join("Docs/key")).unwrap().permissions().mode() & 0o777, 0o600, "a private key must stay private");
        assert_eq!(fs::metadata(dest.join("Docs/run.sh")).unwrap().permissions().mode() & 0o111, 0o111, "executables must stay executable");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_backup_never_destroys_the_previous_archive() {
        let root = tmp("atomic");
        let src = root.join("Docs");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"x").unwrap();
        let out = root.join("b.tar.zst");
        fs::write(&out, b"PREVIOUS GOOD BACKUP").unwrap();
        // Block the temporary name so the new backup cannot start.
        fs::create_dir_all(root.join("b.tar.zst.partial")).unwrap();
        let o = BackupOptions { sources: vec![Source { label: "Docs".into(), path: src, excludes: Vec::new() }], out: out.clone(), password: None, level: 3, excludes: vec![], apps: None, base: None };
        assert!(backup(&o, &job()).is_err());
        assert_eq!(fs::read(&out).unwrap(), b"PREVIOUS GOOD BACKUP");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_archive_is_never_backed_up_into_itself() {
        let root = tmp("self");
        let src = root.join("Docs");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"x").unwrap();
        let out = src.join("b.tar.zst");
        let o = BackupOptions { sources: vec![Source { label: "Docs".into(), path: src.clone(), excludes: Vec::new() }], out: out.clone(), password: None, level: 3, excludes: vec![], apps: None, base: None };
        backup(&o, &job()).unwrap();
        backup(&o, &job()).unwrap(); // the first archive now exists inside the folder
        let m = read_manifest(&out, None).unwrap();
        assert_eq!(m.entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), vec!["Docs/a.txt"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn damaged_archives_fail_cleanly_and_never_panic() {
        let root = tmp("fuzz");
        let src = root.join("Docs");
        fs::create_dir_all(src.join("sub")).unwrap();
        for i in 0..6 {
            fs::write(src.join(format!("f{i}.txt")), vec![i as u8; 20_000 + i * 777]).unwrap();
        }
        fs::write(src.join("sub/x.bin"), (0..70_000u32).map(|i| (i * 7 % 251) as u8).collect::<Vec<u8>>()).unwrap();
        for pw in [None, Some("fuzz-password".to_string())] {
            let out = root.join("good.arc");
            let o = BackupOptions { sources: vec![Source { label: "Docs".into(), path: src.clone(), excludes: Vec::new() }], out: out.clone(), password: pw.clone(), level: 3, excludes: vec![], apps: None, base: None };
            backup(&o, &job()).unwrap();
            let good = fs::read(&out).unwrap();
            // Each attempt on an encrypted archive derives a key (deliberately slow), so try fewer positions.
            let step = if pw.is_some() { good.len() / 10 + 1 } else { 53 };
            let bad = root.join("bad.arc");
            let mut cases = 0;
            // Flip one byte at many positions, and cut the file at many lengths.
            for pos in (0..good.len()).step_by(step) {
                let mut b = good.clone();
                b[pos] ^= 0x55;
                fs::write(&bad, &b).unwrap();
                let _ = verify(&bad, pw.as_deref(), &job());
                let _ = restore_into_pw(&bad, &root.join("d1"), pw.as_deref());
                let _ = read_header(&bad, pw.as_deref());
                cases += 1;
            }
            for cut in (0..good.len()).step_by(step * 3 + 1) {
                fs::write(&bad, &good[..cut]).unwrap();
                assert!(verify(&bad, pw.as_deref(), &job()).is_err(), "a truncated archive ({cut} of {} bytes) verified as healthy", good.len());
                let _ = restore_into_pw(&bad, &root.join("d2"), pw.as_deref());
                cases += 1;
            }
            assert!(cases >= 8, "only {cases} cases ran");
            // And the untouched file still works, so the loop above was exercising real archives.
            assert!(verify(&out, pw.as_deref(), &job()).is_ok());
        }
        let _ = fs::remove_dir_all(&root);
    }

    fn restore_into_pw(archive: &Path, dest: &Path, pw: Option<&str>) -> Result<Report> {
        restore(
            &RestoreOptions { archive: archive.to_path_buf(), dest: dest.to_path_buf(), standard: false, password: pw.map(String::from), labels: None, paths: None, check_space: false, conflict: Conflict::Overwrite, save_app_list: false, bases: vec![] },
            &job(),
        )
    }

    // ---- incremental backups, and progress inside one large file ----

    /// Incompressible bytes, so archive sizes mean something.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    fn write_file(dir: &Path, rel: &str, data: &[u8], mtime: u64) {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, data).unwrap();
        let f = fs::OpenOptions::new().write(true).open(&p).unwrap();
        f.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(mtime)).unwrap();
    }

    fn make(src: &Path, out: &Path, pw: Option<&str>, base: Option<&Path>) -> Result<Report> {
        let o = BackupOptions {
            sources: vec![Source { label: "Docs".into(), path: src.to_path_buf(), excludes: Vec::new() }],
            out: out.to_path_buf(),
            password: pw.map(String::from),
            level: 3,
            excludes: vec![],
            apps: None,
            base: base.map(Path::to_path_buf),
        };
        backup(&o, &job())
    }

    fn restore_with(archive: &Path, dest: &Path, pw: Option<&str>, bases: &[PathBuf]) -> Result<Report> {
        restore(
            &RestoreOptions { archive: archive.to_path_buf(), dest: dest.to_path_buf(), standard: false, password: pw.map(String::from), labels: None, paths: None, check_space: false, conflict: Conflict::Overwrite, save_app_list: false, bases: bases.to_vec() },
            &job(),
        )
    }

    /// Every file under `a` exists under `b` with the same bytes and the other way round.
    fn same_tree(a: &Path, b: &Path) -> bool {
        fn files(d: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
            WalkDir::new(d).into_iter().flatten().filter(|e| e.file_type().is_file()).map(|e| (e.path().strip_prefix(d).unwrap().to_string_lossy().replace('\\', "/"), fs::read(e.path()).unwrap())).collect()
        }
        files(a) == files(b)
    }

    #[test]
    fn incremental_backups_store_only_what_changed_and_restore_everything() {
        for pw in [None, Some("pw-incremental")] {
            let root = tmp(&format!("incr-{}", pw.is_some()));
            let src = root.join("Docs");
            let t0 = 1_700_000_000u64;
            write_file(&src, "keep.txt", b"unchanged", t0);
            write_file(&src, "sub/edit.txt", b"version one", t0);
            write_file(&src, "gone.txt", b"will be deleted", t0);
            write_file(&src, "big.bin", &noise(400_000, 1), t0);
            let full = root.join("full.tar.zst");
            let r = make(&src, &full, pw, None).unwrap();
            assert!(!r.record.unwrap().incremental);
            assert!(read_header(&full, pw).unwrap().parents.is_empty());

            write_file(&src, "sub/edit.txt", b"version two!!", t0 + 100);
            fs::remove_file(src.join("gone.txt")).unwrap();
            write_file(&src, "new.txt", b"brand new", t0 + 100);
            let inc1 = root.join("inc1.tar.zst");
            let r = make(&src, &inc1, pw, Some(&full)).unwrap();
            assert!(r.record.as_ref().unwrap().incremental, "{}", r.message);
            assert!(r.message.contains("Removed since the previous backup: 1 file"), "a deleted file must be mentioned: {}", r.message);
            let h = read_header(&inc1, pw).unwrap();
            assert_eq!((h.version, h.depth, h.files, h.stored_files), (INCREMENTAL_VERSION, 1, 4, 2));
            assert_eq!(h.parents.len(), 1);
            assert_eq!(h.parents[0].name, "full.tar.zst");
            assert!(fs::metadata(&inc1).unwrap().len() < fs::metadata(&full).unwrap().len() / 2, "the unchanged 400 KB file must not be stored again");
            let m = read_manifest(&inc1, pw).unwrap();
            let by: HashMap<&str, &Entry> = m.entries.iter().map(|e| (e.path.as_str(), e)).collect();
            assert_eq!(by.len(), 4, "the checksum list describes the whole state: {:?}", by.keys());
            assert!(by["Docs/keep.txt"].stored_in.is_some() && by["Docs/big.bin"].stored_in.is_some());
            assert!(by["Docs/sub/edit.txt"].stored_in.is_none() && by["Docs/new.txt"].stored_in.is_none());
            assert!(!by.contains_key("Docs/gone.txt"), "a deleted file is not part of the new state");

            let dest = root.join("r1");
            let rr = restore_with(&inc1, &dest, pw, &[]).unwrap();
            assert!(rr.message.contains("came from earlier backups"), "{}", rr.message);
            assert!(same_tree(&src, &dest.join("Docs")), "restore must equal the source as it is now");
            assert!(!dest.join("Docs/gone.txt").exists());
            let v = verify_with(&inc1, pw, &[], &job()).unwrap();
            assert!(v.message.contains("earlier backup"), "{}", v.message);

            // a second step builds on the first, and needs both earlier ones
            write_file(&src, "keep.txt", b"changed now", t0 + 200);
            let inc2 = root.join("inc2.tar.zst");
            make(&src, &inc2, pw, Some(&inc1)).unwrap();
            let h2 = read_header(&inc2, pw).unwrap();
            assert_eq!((h2.depth, h2.parents.len()), (2, 2));
            let dest2 = root.join("r2");
            restore_with(&inc2, &dest2, pw, &[]).unwrap();
            assert!(same_tree(&src, &dest2.join("Docs")));

            // alone, it says exactly what is missing and writes nothing
            let lone = root.join("lone");
            fs::create_dir_all(&lone).unwrap();
            fs::copy(&inc2, lone.join("inc2.tar.zst")).unwrap();
            let dest3 = root.join("r3");
            let err = restore_with(&lone.join("inc2.tar.zst"), &dest3, pw, &[]).unwrap_err().to_string();
            assert!(err.contains("incremental") && err.contains("full.tar.zst") && err.contains("inc1.tar.zst"), "{err}");
            assert!(!dest3.join("Docs").exists(), "nothing may be restored when an earlier backup is missing");
            assert!(verify_with(&lone.join("inc2.tar.zst"), pw, &[], &job()).is_err(), "an incremental backup without what it needs is not healthy");
            // ...and works when told where they are
            let dest4 = root.join("r4");
            restore_with(&lone.join("inc2.tar.zst"), &dest4, pw, std::slice::from_ref(&root)).unwrap();
            assert!(same_tree(&src, &dest4.join("Docs")));
            verify_with(&lone.join("inc2.tar.zst"), pw, std::slice::from_ref(&root), &job()).unwrap();
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn a_damaged_or_wrong_earlier_backup_is_never_accepted() {
        for pw in [None, Some("pw-chain")] {
            let root = tmp(&format!("chain-{}", pw.is_some()));
            let src = root.join("Docs");
            write_file(&src, "big.bin", &noise(400_000, 5), 1_700_000_000);
            write_file(&src, "small.txt", b"x", 1_700_000_000);
            let full = root.join("full.tar.zst");
            make(&src, &full, pw, None).unwrap();
            write_file(&src, "small.txt", b"changed", 1_700_000_100);
            let inc = root.join("inc.tar.zst");
            make(&src, &inc, pw, Some(&full)).unwrap();

            // the new backup must not be saved over the one it needs
            let before = fs::read(&full).unwrap();
            assert!(make(&src, &full, pw, Some(&full)).is_err());
            assert_eq!(fs::read(&full).unwrap(), before, "the base must be untouched");
            let same_name = root.join("inc.tar.zst");
            assert!(make(&src, &same_name, pw, Some(&inc)).is_err(), "must not replace the backup it builds on");

            // a different backup under the right file name is not the earlier backup
            let other_src = root.join("Other");
            write_file(&other_src, "o.txt", b"other", 1_700_000_000);
            let other = root.join("other.tar.zst");
            make(&other_src, &other, pw, None).unwrap();
            let elsewhere = root.join("elsewhere");
            fs::create_dir_all(&elsewhere).unwrap();
            fs::copy(&inc, elsewhere.join("inc.tar.zst")).unwrap();
            fs::copy(&other, elsewhere.join("full.tar.zst")).unwrap();
            assert!(restore_with(&elsewhere.join("inc.tar.zst"), &root.join("rx"), pw, &[]).is_err(), "an archive with the wrong id was accepted as the earlier backup");

            // damage inside the data that the incremental backup needs from the earlier one
            let mut bad = before.clone();
            let mid = bad.len() / 2;
            bad[mid] ^= 0x55;
            let damaged = root.join("damaged");
            fs::create_dir_all(&damaged).unwrap();
            fs::write(damaged.join("full.tar.zst"), &bad).unwrap();
            fs::copy(&inc, damaged.join("inc.tar.zst")).unwrap();
            assert!(restore_with(&damaged.join("inc.tar.zst"), &root.join("rd"), pw, &[]).is_err(), "damage in the earlier backup went unnoticed");
            assert!(verify_with(&damaged.join("inc.tar.zst"), pw, &[], &job()).is_err());
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn incremental_restore_can_pick_folders_and_old_or_newer_archives_are_handled() {
        let root = tmp("incr-labels");
        let (a, b) = (root.join("A"), root.join("B"));
        write_file(&a, "a.txt", b"aaa", 1_700_000_000);
        write_file(&b, "b.txt", b"bbb", 1_700_000_000);
        let sources = || vec![Source { label: "Alpha".into(), path: a.clone(), excludes: Vec::new() }, Source { label: "Beta".into(), path: b.clone(), excludes: Vec::new() }];
        let opts = |out: &Path, base: Option<&Path>| BackupOptions { sources: sources(), out: out.to_path_buf(), password: None, level: 3, excludes: vec![], apps: None, base: base.map(Path::to_path_buf) };
        let full = root.join("full.tar.zst");
        backup(&opts(&full, None), &job()).unwrap();
        write_file(&a, "a.txt", b"aaa changed", 1_700_000_100);
        let inc = root.join("inc.tar.zst");
        backup(&opts(&inc, Some(&full)), &job()).unwrap();
        // only Beta, which is entirely stored in the earlier backup
        let dest = root.join("only-beta");
        let mut o = RestoreOptions { archive: inc.clone(), dest: dest.clone(), standard: false, password: None, labels: Some(vec!["Beta".into()]), paths: None, check_space: false, conflict: Conflict::Overwrite, save_app_list: false, bases: vec![] };
        restore(&o, &job()).unwrap();
        assert_eq!(fs::read(dest.join("Beta/b.txt")).unwrap(), b"bbb");
        assert!(!dest.join("Alpha").exists());
        o.labels = None;
        o.dest = root.join("all");
        restore(&o, &job()).unwrap();
        assert_eq!(fs::read(root.join("all/Alpha/a.txt")).unwrap(), b"aaa changed");
        assert_eq!(fs::read(root.join("all/Beta/b.txt")).unwrap(), b"bbb");

        // a backup from before ids existed cannot be built on (it cannot be told apart from other files)
        let old = root.join("old.tar.zst");
        let hdr = br#"{"version":2,"created_unix":1,"source_os":"x","hostname":"h","user":"u","labels":[],"files":0,"bytes":0}"#;
        fs::write(&old, craft(&[(HEADER, tar::EntryType::Regular, hdr)], true)).unwrap();
        let e = make(&a, &root.join("n.tar.zst"), None, Some(&old)).unwrap_err().to_string();
        assert!(e.contains("older version"), "{e}");
        // an archive from a future version says so instead of being half understood
        let future = root.join("future.tar.zst");
        let hdr = br#"{"version":99,"created_unix":1,"source_os":"x","hostname":"h","user":"u","labels":[],"files":0,"bytes":0}"#;
        fs::write(&future, craft(&[(HEADER, tar::EntryType::Regular, hdr)], true)).unwrap();
        assert!(read_header(&future, None).unwrap_err().to_string().contains("newer version"));
        assert!(restore_into(&future, &root.join("rf"), Conflict::Overwrite).is_err());
        // names taken from an archive are never used as paths
        for bad in ["../x", "a/b", "..", "", "a\\b", "/abs"] {
            assert!(!plain_file_name(bad), "{bad:?}");
        }
        assert!(plain_file_name("backup 2026-12-20.tar.zst.enc"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn progress_moves_while_a_single_large_file_is_being_saved() {
        let root = tmp("progress");
        let src = root.join("Docs");
        write_file(&src, "one.bin", &noise(48 << 20, 9), 1_700_000_000);
        let j = job();
        let progress = j.progress.clone();
        let watcher = std::thread::spawn(move || {
            let mut seen = HashSet::new();
            let started = std::time::Instant::now();
            while started.elapsed().as_secs() < 120 {
                let (d, t) = (progress.bytes_done.load(Ordering::Relaxed), progress.bytes_total.load(Ordering::Relaxed));
                if t > 0 && d >= t {
                    break;
                }
                if t > 0 && d > 0 {
                    seen.insert(d >> 20);
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            seen.len()
        });
        let o = BackupOptions { sources: vec![Source { label: "Docs".into(), path: src, excludes: Vec::new() }], out: root.join("p.tar.zst"), password: None, level: 1, excludes: vec![], apps: None, base: None };
        backup(&o, &j).unwrap();
        let distinct = watcher.join().unwrap();
        assert!(distinct >= 4, "the bar jumped from nothing to done: only {distinct} distinct positions were seen inside one 48 MB file");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_can_leave_out_names_of_its_own_without_touching_other_folders() {
        let root = tmp("source-excludes");
        let (settings, docs) = (root.join("Code"), root.join("Docs"));
        write_file(&settings, "User/settings.json", b"{}", 1_700_000_000);
        write_file(&settings, "User/workspaceStorage/big.db", &noise(50_000, 3), 1_700_000_000);
        write_file(&settings, "User/History/old.txt", b"old", 1_700_000_000);
        write_file(&docs, "workspaceStorage/mine.txt", b"my own folder with that name", 1_700_000_000);
        write_file(&docs, "note.txt", b"note", 1_700_000_000);
        let out = root.join("s.tar.zst");
        let o = BackupOptions {
            sources: vec![
                Source { label: "Settings - Code".into(), path: settings.clone(), excludes: vec!["workspaceStorage".into(), "History".into()] },
                Source { label: "Docs".into(), path: docs.clone(), excludes: Vec::new() },
            ],
            out: out.clone(),
            password: None,
            level: 3,
            excludes: vec!["*.tmp".into()],
            apps: None,
            base: None,
        };
        backup(&o, &job()).unwrap();
        let dest = root.join("r");
        restore_with(&out, &dest, None, &[]).unwrap();
        assert!(dest.join("Settings - Code/User/settings.json").is_file());
        assert!(!dest.join("Settings - Code/User/workspaceStorage").exists() && !dest.join("Settings - Code/User/History").exists(), "the folder's own exclusions apply");
        assert!(dest.join("Docs/workspaceStorage/mine.txt").is_file(), "another folder with the same name is not affected");
        assert!(dest.join("Docs/note.txt").is_file());
        // the size estimate agrees with what is backed up
        let ex: Vec<String> = ["*.tmp", "workspaceStorage", "History"].iter().map(|s| s.to_string()).collect();
        assert_eq!(scan_folder(&settings, &ex, &AtomicBool::new(false)).0, 1);
        let _ = fs::remove_dir_all(&root);
    }
}
