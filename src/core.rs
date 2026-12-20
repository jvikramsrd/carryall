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
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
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
}

pub struct RestoreOptions {
    pub archive: PathBuf,
    pub dest: PathBuf,
    /// Put well-known labels (Documents, Pictures…) into this machine's own folders.
    pub standard: bool,
    pub password: Option<String>,
    /// Only restore these labels (None = everything).
    pub labels: Option<Vec<String>>,
    pub conflict: Conflict,
    /// Also write a readable list of the apps that were on the old computer (when the archive has one).
    pub save_app_list: bool,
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
}

impl Phase {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Phase::Scanning,
            2 => Phase::Archiving,
            3 => Phase::Restoring,
            4 => Phase::Verifying,
            5 => Phase::Finalizing,
            _ => Phase::Preparing,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Phase::Preparing => "Preparing",
            Phase::Scanning => "Scanning folders",
            Phase::Archiving => "Compressing and saving",
            Phase::Restoring => "Restoring files",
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
    Done(Report),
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
        _ => None,
    }
}

/// Well-known user folders that exist on this machine.
pub fn standard_folders() -> Vec<Source> {
    STANDARD_LABELS
        .iter()
        .filter_map(|l| standard_target(l).filter(|p| p.is_dir()).map(|path| Source { label: l.to_string(), path }))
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
}

pub fn backup(opts: &BackupOptions, job: &Job) -> Result<Report> {
    let p = &job.progress;
    p.set_phase(Phase::Scanning);
    let ex = Excludes::new(&opts.excludes);
    let mut plan: Vec<Planned> = Vec::new();
    let mut labels: Vec<LabelInfo> = Vec::new();
    let mut warnings = 0usize;
    let mut links = 0usize;
    let mut total = 0u64;

    for src in &opts.sources {
        job.log(format!("Scanning {} ({})", src.label, src.path.display()));
        let mut info = LabelInfo { name: src.label.clone(), ..Default::default() };
        for ent in walk(&src.path, &ex) {
            job.check()?;
            let ent = match ent {
                Ok(e) => e,
                Err(e) => {
                    warnings += 1;
                    job.log(format!("Skipped (cannot read): {e}"));
                    continue;
                }
            };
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
            let rel = ent.path().strip_prefix(&src.path)?;
            let mut name = src.label.clone();
            for c in rel.components() {
                name.push('/');
                name.push_str(&c.as_os_str().to_string_lossy());
            }
            let size = ent.metadata().map(|m| m.len()).unwrap_or(0);
            info.files += 1;
            info.bytes += size;
            total += size;
            plan.push(Planned { path: ent.path().to_path_buf(), name, size });
            if plan.len() % 500 == 0 {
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
    job.log(format!("Found {} files ({})", plan.len(), human(total)));

    let header = Header {
        version: FORMAT_VERSION,
        created_unix: now_unix(),
        source_os: os_name(),
        hostname: host(),
        user: user(),
        labels: labels.clone(),
        files: plan.len() as u64,
        bytes: total,
        has_apps: opts.apps.is_some(),
    };

    p.set_phase(Phase::Archiving);
    let file = BufWriter::with_capacity(1 << 20, File::create(&opts.out).with_context(|| format!("creating {}", opts.out.display()))?);
    let result = match opts.password.as_deref() {
        Some(pw) => crypto::EncryptWriter::new(file, pw).and_then(|w| {
            let (w, m, warn) = write_archive(w, &header, opts.apps.as_ref(), &plan, opts.level, job)?;
            w.finish()?.flush()?;
            Ok((m, warn))
        }),
        None => write_archive(file, &header, opts.apps.as_ref(), &plan, opts.level, job).and_then(|(mut w, m, warn)| {
            w.flush()?;
            Ok((m, warn))
        }),
    };
    let (manifest, write_warnings) = match result {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_file(&opts.out); // never leave a half-written archive behind
            return Err(e);
        }
    };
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
    };
    let mut message = format!(
        "{} files ({}) saved as a {} archive.",
        fmt_int(record.files),
        human(total),
        human(archive_bytes)
    );
    if warnings > 0 {
        message.push_str(&format!(" {warnings} item(s) were skipped. See details."));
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

fn data_header(size: u64, mtime: Option<u64>) -> tar::Header {
    let mut h = tar::Header::new_gnu();
    h.set_size(size);
    h.set_mode(0o644);
    h.set_mtime(mtime.unwrap_or_else(now_unix));
    h.set_cksum();
    h
}

fn write_archive<W: Write>(sink: W, header: &Header, apps: Option<&crate::apps::Inventory>, plan: &[Planned], level: i32, job: &Job) -> Result<(W, Manifest, usize)> {
    let p = &job.progress;
    let mut enc = zstd::Encoder::new(sink, level)?;
    let threads = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1).clamp(1, 8);
    let _ = enc.multithread(threads);
    let mut tar = tar::Builder::new(enc);

    let json = serde_json::to_vec_pretty(header)?;
    tar.append_data(&mut data_header(json.len() as u64, None), HEADER, json.as_slice())?;
    if let Some(inv) = apps {
        let json = serde_json::to_vec(inv)?;
        tar.append_data(&mut data_header(json.len() as u64, None), APPS, json.as_slice())?;
    }

    let mut entries = Vec::with_capacity(plan.len());
    let mut warnings = 0usize;
    for f in plan {
        job.check()?;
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
        let mtime = file
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        let mut hasher = Sha256::new();
        let (mut got, mut err) = (0u64, None);
        {
            let lenient = Lenient { inner: BufReader::with_capacity(256 * 1024, file), got: &mut got, err: &mut err };
            // Exactly `size` bytes: truncated if the file grew, zero-padded if it shrank.
            let exact = lenient.take(f.size).chain(io::repeat(0)).take(f.size);
            let data = Hashing { inner: exact, hasher: &mut hasher, progress: p };
            tar.append_data(&mut data_header(f.size, mtime), &f.name, data)?;
        }
        if let Some(e) = err {
            warnings += 1;
            job.log(format!("Read error in {} ({e}); the copy in the backup is incomplete", f.path.display()));
        } else if got < f.size {
            warnings += 1;
            job.log(format!("{} shrank while it was being backed up; the copy may be incomplete", f.path.display()));
        }
        entries.push(Entry { path: f.name.clone(), size: f.size, sha256: hex::encode(hasher.finalize()) });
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
    let json = serde_json::to_vec_pretty(&manifest)?;
    tar.append_data(&mut data_header(json.len() as u64, None), MANIFEST, json.as_slice())?;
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

fn open_tar(path: &Path, password: Option<&str>) -> Result<tar::Archive<Box<dyn Read>>> {
    let mut f = BufReader::with_capacity(1 << 20, File::open(path).with_context(|| format!("opening {}", path.display()))?);
    let mut magic = [0u8; 6];
    f.read_exact(&mut magic).map_err(|_| anyhow!("This file is too small to be a Carryall archive."))?;
    let raw: Box<dyn Read> = if &magic == crypto::MAGIC {
        let Some(pw) = password.filter(|p| !p.is_empty()) else {
            bail!("This archive is encrypted. Enter its password.");
        };
        Box::new(crypto::DecryptReader::new(f, pw)?)
    } else {
        Box::new(io::Cursor::new(magic).chain(f))
    };
    let dec = zstd::Decoder::new(raw).map_err(|_| anyhow!("This is not a Carryall archive."))?;
    Ok(tar::Archive::new(Box::new(dec)))
}

fn entry_name(e: &tar::Entry<'_, Box<dyn Read>>) -> Result<String> {
    Ok(e.path()?.to_string_lossy().replace('\\', "/"))
}

/// Quick preview: reads only the first entry. Falls back to scanning the
/// whole archive for format-1 archives that have no header.
pub fn read_header(archive: &Path, password: Option<&str>) -> Result<Header> {
    {
        let mut ar = open_tar(archive, password)?;
        let mut entries = ar.entries().map_err(|_| anyhow!("This is not a Carryall archive."))?;
        if let Some(first) = entries.next() {
            let mut first = first.map_err(|_| anyhow!("This is not a Carryall archive."))?;
            if entry_name(&first)? == HEADER {
                let mut buf = Vec::new();
                first.read_to_end(&mut buf)?;
                return serde_json::from_slice(&buf).map_err(|_| anyhow!("The archive header is damaged."));
            }
        }
    }
    // Format 1: derive a header from the manifest.
    let m = read_manifest(archive, password)?;
    let mut labels: Vec<LabelInfo> = Vec::new();
    for e in &m.entries {
        let l = e.path.split('/').next().unwrap_or("").to_string();
        match labels.iter_mut().find(|x| x.name == l) {
            Some(x) => {
                x.files += 1;
                x.bytes += e.size;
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
        bytes: m.entries.iter().map(|e| e.size).sum(),
        labels,
        has_apps: false,
    })
}

/// The app inventory stored in an archive, if it has one. Reads only the first entries.
pub fn read_apps(archive: &Path, password: Option<&str>) -> Result<Option<crate::apps::Inventory>> {
    let mut ar = open_tar(archive, password)?;
    for e in ar.entries()?.take(3) {
        let mut e = e?;
        if entry_name(&e)? == APPS {
            let mut buf = Vec::new();
            e.read_to_end(&mut buf)?;
            return Ok(Some(serde_json::from_slice(&buf).map_err(|_| anyhow!("The app list in this archive is damaged."))?));
        }
    }
    Ok(None)
}

pub fn read_manifest(archive: &Path, password: Option<&str>) -> Result<Manifest> {
    let mut ar = open_tar(archive, password)?;
    for e in ar.entries()? {
        let mut e = e?;
        if entry_name(&e)? == MANIFEST {
            let mut buf = Vec::new();
            e.read_to_end(&mut buf)?;
            return Ok(serde_json::from_slice(&buf)?);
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
        if !c.exists() {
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
    if target.exists() {
        match conflict {
            Conflict::Overwrite => {}
            Conflict::Skip => return Ok(None),
            Conflict::KeepBoth => target = unique_path(&target),
        }
    }
    fs::write(&target, crate::plan::inventory_markdown(inv)).with_context(|| format!("writing {}", target.display()))?;
    Ok(Some(target))
}

pub fn restore(o: &RestoreOptions, job: &Job) -> Result<Report> {
    let p = &job.progress;
    p.set_phase(Phase::Preparing);
    p.set_item("Opening archive");
    let mut ar = open_tar(&o.archive, o.password.as_deref())?;
    let wanted: Option<HashSet<&str>> = o.labels.as_ref().map(|l| l.iter().map(|s| s.as_str()).collect());

    let mut manifest: Option<Manifest> = None;
    let mut apps_json: Option<Vec<u8>> = None;
    let mut written: Vec<(String, String)> = Vec::new();
    let mut skipped_names: HashSet<String> = HashSet::new();
    let (mut renamed, mut kept_both, mut skipped_existing) = (0usize, 0usize, 0usize);
    let mut buf = vec![0u8; 256 * 1024];

    p.set_phase(Phase::Restoring);
    for e in ar.entries()? {
        let mut e = e?;
        let name = entry_name(&e)?;
        if name == HEADER {
            let mut b = Vec::new();
            e.read_to_end(&mut b)?;
            if let Ok(h) = serde_json::from_slice::<Header>(&b) {
                let sel = h.labels.iter().filter(|l| wanted.as_ref().is_none_or(|w| w.contains(l.name.as_str())));
                let (files, bytes) = sel.fold((0, 0), |a, l| (a.0 + l.files, a.1 + l.bytes));
                p.set_totals(files, bytes);
                job.log(format!("Archive from {} ({}), restoring on {}", h.hostname, h.source_os, os_name()));
            }
            continue;
        }
        if name == APPS {
            // metadata, not a user file; kept to write the readable app list afterwards (see `read_apps`)
            let mut b = Vec::new();
            e.read_to_end(&mut b)?;
            apps_json = Some(b);
            continue;
        }
        if name == MANIFEST {
            let mut b = Vec::new();
            e.read_to_end(&mut b)?;
            manifest = Some(serde_json::from_slice(&b).context("checksum list is damaged")?);
            continue;
        }
        let mut parts = name.split('/');
        let label = parts.next().unwrap_or("");
        if wanted.as_ref().is_some_and(|w| !w.contains(label)) {
            continue; // tar skips the unread data for us
        }
        job.check()?;
        p.set_item(&name);
        let size = e.header().size().unwrap_or(0);

        // Build the target, rejecting anything that could escape the destination.
        let base = if o.standard { standard_target(label) } else { None }.unwrap_or_else(|| o.dest.join(label));
        let mut target = base;
        let mut was_renamed = false;
        for part in parts {
            if part.is_empty() || part == "." || part == ".." || Path::new(part).components().any(|c| !matches!(c, Component::Normal(_))) {
                bail!("Unsafe path in archive, refusing to continue: {name}");
            }
            let (s, ch) = sanitize(part);
            was_renamed |= ch;
            target.push(s);
        }
        if was_renamed {
            renamed += 1;
        }
        if target.exists() {
            match o.conflict {
                Conflict::Overwrite => {}
                Conflict::Skip => {
                    skipped_existing += 1;
                    skipped_names.insert(name);
                    p.add_bytes(size);
                    p.file_done();
                    continue;
                }
                Conflict::KeepBoth => {
                    target = unique_path(&target);
                    kept_both += 1;
                }
            }
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let mut out = BufWriter::with_capacity(256 * 1024, File::create(&target).with_context(|| format!("writing {}", target.display()))?);
        let mut hasher = Sha256::new();
        loop {
            let n = e.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            p.add_bytes(n as u64);
        }
        out.flush()?;
        drop(out);
        if let Ok(secs) = e.header().mtime() {
            if let Ok(f) = File::options().write(true).open(&target) {
                let _ = f.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(secs));
            }
        }
        written.push((name, hex::encode(hasher.finalize())));
        p.file_done();
    }

    p.set_phase(Phase::Finalizing);
    p.set_item("Checking checksums");
    let manifest = manifest.ok_or_else(|| anyhow!("The archive ended early (it may be truncated). Restored files could not be verified."))?;
    let expected: HashMap<&str, &Entry> = manifest.entries.iter().map(|e| (e.path.as_str(), e)).collect();
    let mut bad = Vec::new();
    let mut unlisted = 0usize;
    for (name, sha) in &written {
        match expected.get(name.as_str()) {
            Some(e) if e.sha256 == *sha => {}
            Some(_) => bad.push(name.clone()),
            None => unlisted += 1,
        }
    }
    let restored: HashSet<&str> = written.iter().map(|(n, _)| n.as_str()).collect();
    let missing = manifest
        .entries
        .iter()
        .filter(|e| wanted.as_ref().is_none_or(|w| w.contains(e.path.split('/').next().unwrap_or(""))))
        .filter(|e| !restored.contains(e.path.as_str()) && !skipped_names.contains(&e.path))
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

    let mut message = format!("{} files restored and verified.", fmt_int(written.len() as u64));
    let mut notes = Vec::new();
    if skipped_existing > 0 {
        notes.push(format!("{skipped_existing} already existed and were skipped"));
    }
    if kept_both > 0 {
        notes.push(format!("{kept_both} were saved with a new name next to existing files"));
    }
    if renamed > 0 {
        notes.push(format!("{renamed} were renamed to be valid on {}", os_name()));
    }
    if unlisted > 0 {
        notes.push(format!("{unlisted} were not in the checksum list"));
    }
    if !notes.is_empty() {
        message.push_str(&format!(" {}.", capitalize(&notes.join("; "))));
    }
    // The list is a courtesy: failing to write it must never turn a good restore into a failed one.
    let mut app_list = None;
    if o.save_app_list {
        if let Some(inv) = apps_json.and_then(|b| serde_json::from_slice::<crate::apps::Inventory>(&b).ok()) {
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
    }
    Ok(Report {
        title: "Restore complete".into(),
        message,
        path: Some(o.dest.clone()),
        record: None,
        warnings: unlisted,
        app_list,
    })
}

// ---------------------------------------------------------------------------
// Verify
// ---------------------------------------------------------------------------

/// Check an archive end to end without extracting anything.
pub fn verify(archive: &Path, password: Option<&str>, job: &Job) -> Result<Report> {
    let p = &job.progress;
    p.set_phase(Phase::Preparing);
    let mut ar = open_tar(archive, password)?;
    p.set_phase(Phase::Verifying);
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut manifest: Option<Manifest> = None;
    let mut buf = vec![0u8; 256 * 1024];
    for e in ar.entries()? {
        let mut e = e?;
        let name = entry_name(&e)?;
        job.check()?;
        if name == HEADER {
            let mut b = Vec::new();
            e.read_to_end(&mut b)?;
            if let Ok(h) = serde_json::from_slice::<Header>(&b) {
                p.set_totals(h.files, h.bytes);
            }
            continue;
        }
        if name == APPS {
            continue;
        }
        if name == MANIFEST {
            let mut b = Vec::new();
            e.read_to_end(&mut b)?;
            manifest = Some(serde_json::from_slice(&b).context("checksum list is damaged")?);
            continue;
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
    p.set_phase(Phase::Finalizing);
    let manifest = manifest.ok_or_else(|| anyhow!("The archive ended early. It is incomplete or truncated."))?;
    let got: HashMap<&str, &str> = seen.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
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
        bail!("{bad} damaged and {missing} missing out of {} files.", manifest.entries.len());
    }
    Ok(Report {
        title: "Archive is healthy".into(),
        message: format!("All {} files match their checksums.", fmt_int(ok as u64)),
        path: Some(archive.to_path_buf()),
        record: None,
        warnings: 0,
        app_list: None,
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

pub fn fmt_int(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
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
            sources: vec![Source { label: "Docs".into(), path: src.clone() }],
            out: out.clone(),
            password: Some("test-password".into()),
            level: 3,
            excludes: default_excludes(),
            apps: Some(crate::apps::Inventory { os: "test".into(), apps: vec![crate::apps::InstalledApp { name: "Firefox".into(), id: "firefox".into(), version: "1".into(), source: "apt".into(), manual: true }], ..Default::default() }),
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
            labels: None,
            conflict,
            save_app_list: true,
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
}
