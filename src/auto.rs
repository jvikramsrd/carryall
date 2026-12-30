//! Automatic backups: what a scheduler runs (`carryall auto-backup`).
//!
//! Each run writes a new archive named `<name>-<UTC time>.tar.zst` (`.enc` when encrypted) into one folder. It builds
//! on the newest earlier backup of the same name, so only what changed is stored, and starts a fresh full backup
//! every so often so a restore never needs a long chain. Old backups are only deleted when `keep` says so (see `cleanup`).
//!
//! Nobody watches a scheduled run, so every outcome is written to `carryall-auto.log` next to the backups, and a failure
//! also shows a desktop notice (once in a while, not every hour). A run that cannot start is a failure too: a backup
//! folder on a drive that is not plugged in must never look like a backup that worked.

use crate::core::{self, BackupOptions, Job, Report, Source};
use anyhow::{Context, Result, bail};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const LOCK_FILE: &str = ".carryall-auto.lock";
const LOG_FILE: &str = "carryall-auto.log";
/// A failure that keeps repeating (an hourly backup to a drive that is unplugged) is shown once per this long.
const NOTIFY_EVERY: u64 = 12 * 3600;
/// A drive that is nearly full is a reminder, not a failure: once in three days is enough.
const REMIND_EVERY: u64 = 3 * 86_400;
/// How many of the newest backups are looked at to guess how large the next full one will be. A full backup is made
/// after seven by default, so there is one among them.
pub const RECENT: usize = 8;

pub struct AutoOptions {
    pub dir: PathBuf,
    /// Archive name prefix (letters, digits, `.`, `_`, `-`).
    pub name: String,
    pub dirs: Vec<PathBuf>,
    /// Build on the newest earlier backup (otherwise every run is a full backup).
    pub incremental: bool,
    /// Make a full backup again once the chain is this many backups long (0 = never).
    pub full_every: u32,
    pub level: i32,
    pub excludes: Vec<String>,
    pub apps: bool,
    /// Keep the newest this many sets (a full backup and what builds on it) and delete older ones. 0 = keep all.
    pub keep: u32,
    /// Read the newest backup back and check it when that was last done this many days ago. 0 = never.
    pub verify_days: u32,
    /// Also copy the backup to these folders and rclone destinations.
    pub copy_to: Vec<String>,
    /// Warn when less than this many percent of the backup drive is free. 0 = never.
    pub low_space: u8,
}

pub fn valid_name(n: &str) -> bool {
    let mut chars = n.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric()) && n.len() <= 60 && chars.all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

pub fn archive_name(name: &str, encrypted: bool, unix: u64) -> String {
    format!("{name}-{}.tar.zst{}", core::stamp_utc(unix), if encrypted { ".enc" } else { "" })
}

/// `20261220T174200Z`
fn is_stamp(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 16 && b[8] == b'T' && b[15] == b'Z' && b[..8].iter().chain(&b[9..15]).all(u8::is_ascii_digit)
}

/// The newest earlier backup called `name` in `dir`, by the time stamp in its file name.
pub fn newest_previous(dir: &Path, name: &str) -> Option<PathBuf> {
    let prefix = format!("{name}-");
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            let rest = file.strip_prefix(&prefix)?;
            let stamp = rest.strip_suffix(".tar.zst.enc").or_else(|| rest.strip_suffix(".tar.zst"))?;
            (is_stamp(stamp) && e.file_type().is_ok_and(|t| t.is_file())).then(|| (stamp.to_string(), e.path()))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, p)| p)
}

/// Which schedule a log line belongs to, if known (`None` for legacy untagged lines).
fn line_schedule<'a>(word: &str, text: &'a str) -> Option<&'a str> {
    if word == "OK" {
        let file = text.split_whitespace().next()?;
        let stem = file.strip_suffix(".enc").unwrap_or(file).strip_suffix(".tar.zst")?;
        let (name, stamp) = stem.rsplit_once('-')?;
        return (valid_name(name) && is_stamp(stamp)).then_some(name);
    }
    text.strip_prefix('[').and_then(|r| r.split_once("] ")).map(|(n, _)| n).filter(|n| valid_name(n))
}

fn strip_tag(text: &str) -> &str {
    text.strip_prefix('[').and_then(|r| r.split_once("] ")).filter(|(n, _)| valid_name(n)).map_or(text, |(_, rest)| rest)
}

/// What to build on, and a sentence saying why (for the log).
pub fn choose_base(o: &AutoOptions, password: Option<&str>) -> (Option<PathBuf>, String) {
    // the word of the newest check for this schedule counts until a new backup has been made
    let lines = log_lines(&o.dir);
    let latest = lines
        .iter()
        .rev()
        .filter(|(_, w, t)| matches!(w.as_str(), "OK" | "DAMAGED") && line_schedule(w, t).is_none_or(|n| n == o.name))
        .map(|(_, w, _)| w.as_str())
        .next();
    if latest == Some("DAMAGED") {
        return (None, "The newest earlier backup is damaged: making a full backup.".into());
    }
    pick_base(o.incremental.then(|| newest_previous(&o.dir, &o.name)).flatten(), o.incremental, o.full_every, password)
}

/// Decide whether a backup can build on `candidate` (the newest earlier backup, if there is one), and say why or why
/// not. Anything unexpected means "make a full backup": that is always safe.
pub fn pick_base(candidate: Option<PathBuf>, incremental: bool, full_every: u32, password: Option<&str>) -> (Option<PathBuf>, String) {
    if !incremental {
        return (None, "Incremental backups are off: making a full backup.".into());
    }
    let Some(prev) = candidate else {
        return (None, "No earlier backup found: making a full backup.".into());
    };
    // `core::backup` refuses this too; here it must not make a scheduled backup fail.
    if password.is_some() && !core::is_encrypted(&prev) {
        return (None, "The newest earlier backup is not encrypted, so an encrypted one cannot build on it: making a full backup.".into());
    }
    match core::read_header(&prev, password) {
        Ok(h) if h.id.is_empty() => (None, "The newest earlier backup is from an older version of Carryall: making a full backup.".into()),
        Ok(h) if full_every > 0 && h.depth >= full_every => (None, format!("The chain of incremental backups is {} long: making a new full backup.", h.depth)),
        Ok(_) => (Some(prev.clone()), format!("Building on {}.", prev.display())),
        Err(e) => (None, format!("Could not read the newest earlier backup ({e:#}): making a full backup.")),
    }
}

/// The first line of a password file. On Unix the file must not be readable by anyone else.
pub fn read_password_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let f = fs::File::open(path).with_context(|| format!("reading the password file {}", path.display()))?;
    let md = f.metadata().with_context(|| format!("reading the password file {}", path.display()))?;
    if !md.is_file() || md.len() > 4096 {
        bail!("{} is not a password file (it should be a short text file).", path.display());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if md.permissions().mode() & 0o077 != 0 {
            bail!("{} can be read by other users. Make it private first:  chmod 600 {}", path.display(), path.display());
        }
    }
    let mut buf = Vec::with_capacity(md.len().min(4096) as usize);
    f.take(4097).read_to_end(&mut buf).with_context(|| format!("reading the password file {}", path.display()))?;
    if buf.len() > 4096 {
        bail!("{} is not a password file (it should be a short text file).", path.display());
    }
    let text = String::from_utf8(buf).with_context(|| format!("reading the password file {}", path.display()))?;
    let line = text.lines().next().unwrap_or("").trim_end_matches('\r');
    if line.is_empty() {
        bail!("The password file {} is empty.", path.display());
    }
    Ok(line.to_string())
}

/// Another run into the same folder is still going. That is not a failure and needs no notice.
#[derive(Debug)]
struct Busy(String);

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Busy {}

/// Only one automatic backup per folder at a time: a slow run must not be overlapped by the next one.
///
/// This is a lock the operating system holds for the running program, so it vanishes by itself when the program ends
/// for any reason (a power cut, a killed process). The file is left in place on purpose: deleting it would let two
/// runs end up holding different files.
struct Lock(#[allow(dead_code)] fs::File);

impl Lock {
    fn acquire(dir: &Path) -> Result<Lock> {
        let path = dir.join(LOCK_FILE);
        let mut f = fs::OpenOptions::new().write(true).create(true).truncate(false).open(&path).with_context(|| format!("creating {}", path.display()))?;
        match f.try_lock() {
            Ok(()) => {
                let _ = f.set_len(0);
                let _ = writeln!(f, "{}", std::process::id());
                Ok(Lock(f))
            }
            Err(fs::TryLockError::WouldBlock) => Err(anyhow::Error::new(Busy(format!("Another automatic backup into {} is still running, so this run was skipped.", dir.display())))),
            // a file system without locks (some network shares): carry on, the worst case is two runs at once
            Err(fs::TryLockError::Error(_)) => Ok(Lock(f)),
        }
    }
}

/// A short record of each run next to the backups (a scheduler has no screen to print to). It never creates the folder:
/// if the backup drive is missing there is nowhere to write, and the notice has to carry the news.
fn append_log_inner(dir: &Path, line: &str, may_rotate: bool) {
    if !dir.is_dir() {
        return;
    }
    let path = dir.join(LOG_FILE);
    if may_rotate && fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = fs::rename(&path, dir.join("carryall-auto.log.old"));
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {line}", core::stamp_utc(core::now_unix()));
    }
}

fn append_log(dir: &Path, line: &str) {
    append_log_inner(dir, line, false);
}

fn append_log_locked(dir: &Path, line: &str) {
    append_log_inner(dir, line, true);
}

/// Where the "already told you" marker for backups into `dir` lives.
fn notified_marker(base: &Path, dir: &Path) -> PathBuf {
    let full = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut h: u64 = 0xcbf2_9ce4_8422_2325; // FNV-1a
    for b in full.to_string_lossy().bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    base.join(format!("carryall-notified-{h:016x}"))
}

/// True when the person has not been told about a failure of backups into `dir` lately, and notes that they now are.
fn should_notify(base: &Path, dir: &Path) -> bool {
    first_in(base, notified_marker(base, dir), NOTIFY_EVERY)
}

/// True when `marker` was not touched for `secs`, and touches it.
fn first_in(base: &Path, marker: PathBuf, secs: u64) -> bool {
    let recent = fs::metadata(&marker).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() < secs);
    if recent {
        return false;
    }
    let _ = fs::create_dir_all(base);
    let _ = fs::write(&marker, b"");
    true
}

fn notice_base() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("carryall")
}

/// Record that a run did not make a backup, and tell the person unless it only had to wait for another run.
/// Also used for failures before a run starts, such as a password file that cannot be read.
pub fn record_failure(dir: &Path, e: &anyhow::Error) {
    if e.downcast_ref::<Busy>().is_some() {
        append_log(dir, &format!("SKIPPED {e:#}"));
        return;
    }
    append_log(dir, &format!("FAILED {e:#}"));
    notice(dir, "Carryall: an automatic backup did not run", e);
}

fn notice(dir: &Path, title: &str, e: &anyhow::Error) {
    if !cfg!(test) && std::env::var_os("CARRYALL_NO_NOTIFY").is_none() && should_notify(&notice_base(), dir) {
        crate::notify::show(title, &format!("{e:#}"));
    }
}

fn notice_damage(dir: &Path, title: &str, e: &anyhow::Error) {
    let marker = notified_marker(&notice_base(), dir).with_extension("damaged");
    if !cfg!(test) && std::env::var_os("CARRYALL_NO_NOTIFY").is_none() && first_in(&notice_base(), marker, NOTIFY_EVERY) {
        crate::notify::show(title, &format!("{e:#}"));
    }
}

pub fn run(o: &AutoOptions, password: Option<String>, job: &Job) -> Result<Report> {
    // held until the very end: no other run may build on a backup that the clean-up is about to remove
    let mut lock = None;
    let result = run_inner(o, password.clone(), job, &mut lock);
    match &result {
        Ok(r) => append_log_locked(&o.dir, &format!("OK {} — {}", r.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), r.message)),
        Err(e) => record_failure(&o.dir, e),
    }
    let mut report = result?;
    let after = afterwards(o, password.as_deref(), &mut report, job);
    // Only clear the failure notification throttle once the whole run (including copies, verify, cleanup) succeeded.
    if after.is_ok() {
        let _ = fs::remove_file(notified_marker(&notice_base(), &o.dir));
        let _ = fs::remove_file(notified_marker(&notice_base(), &o.dir).with_extension("damaged"));
    }
    // last, because the clean-up may just have made room
    if let Some(text) = warn_space(o, crate::space::room(&o.dir)) {
        report.message.push_str(&format!(" {text}"));
    }
    after?;
    Ok(report)
}

/// The largest of the newest backups called `name` in `dir`.
fn largest_recent(dir: &Path, name: &str) -> u64 {
    let prefix = format!("{name}-");
    let mut v: Vec<(u64, u64)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().to_string_lossy().into_owned();
            let at = stamp_of(&file).filter(|_| file.strip_prefix(&prefix).is_some_and(|r| !r.contains('-')))?;
            Some((at, e.metadata().ok()?.len()))
        })
        .collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v.iter().take(RECENT).map(|x| x.1).max().unwrap_or(0)
}

/// Say so while there is still room, instead of failing on the day the drive is full.
fn warn_space(o: &AutoOptions, room: Option<crate::space::Room>) -> Option<String> {
    let marker = notified_marker(&notice_base(), &o.dir).with_extension("space");
    let Some(low) = room?.low(o.low_space, largest_recent(&o.dir, &o.name)) else {
        // there is room again, so the next time is news
        if !cfg!(test) {
            let _ = fs::remove_file(marker);
        }
        return None;
    };
    let text = format!("The backup drive is almost full. {low} Save backups to an external drive or an online folder, or remove old ones.");
    append_log(&o.dir, &format!("LOWSPACE {text}"));
    if !cfg!(test) && std::env::var_os("CARRYALL_NO_NOTIFY").is_none() && first_in(&notice_base(), marker, REMIND_EVERY) {
        crate::notify::show("Carryall: your backup drive is almost full", &format!("{low} The backup was made. Open Carryall to save the next ones to an external drive or an online folder, or to remove old ones."));
    }
    Some(text)
}

/// What is asked for on top of the backup itself: a copy elsewhere, a check, and only then making room. Each one that
/// goes wrong is logged and shown, does not undo the backup, and keeps old backups from being deleted.
fn afterwards(o: &AutoOptions, password: Option<&str>, report: &mut Report, job: &Job) -> Result<()> {
    let Some(archive) = report.path.clone() else { return Ok(()) };
    let mut say = |word: &str, text: String| {
        append_log_locked(&o.dir, &format!("{word} [{}] {text}", o.name));
        report.message.push_str(&format!(" {text}"));
    };
    let problem: std::cell::RefCell<Option<anyhow::Error>> = Default::default();
    let trouble = |word: &str, title: &str, e: anyhow::Error| {
        append_log_locked(&o.dir, &format!("{word} [{}] {e:#}", o.name));
        if word == "DAMAGED" {
            notice_damage(&o.dir, title, &e);
        } else {
            notice(&o.dir, title, &e);
        }
        problem.borrow_mut().get_or_insert(e);
    };
    for dest in &o.copy_to {
        match crate::copies::copy(&archive, password, dest, job) {
            Ok(m) => say("COPIED", m),
            // a stick in a drawer is no failure, until it has been there for too long
            Err(e) if e.downcast_ref::<crate::copies::Away>().is_some() && !long_since_copied(&o.dir, dest) => say("COPYWAITS", format!("{e:#}. The next run tries again.")),
            Err(e) => trouble("COPYFAILED", "Carryall: a backup was made, but not copied", e.context(format!("The backup was made, but the copy to {dest} failed"))),
        }
    }
    if o.verify_days > 0 && verify_due(&o.dir, &o.name, o.verify_days) {
        job.log("Checking the backup that was just made…".to_string());
        match core::verify_with(&archive, password, &[], job) {
            Ok(r) => say("VERIFIED", r.message),
            Err(e) => trouble("DAMAGED", "Carryall: a backup is damaged", e.context("The newest backup failed its check, so the next one will be a full backup")),
        }
    }
    if o.keep > 0 && problem.borrow().is_none() {
        match crate::cleanup::plan(&o.dir, &o.name, o.keep as usize, password).and_then(|p| crate::cleanup::run(&p).map(|b| (p.delete.len(), b))) {
            Ok((0, _)) => {}
            Ok((n, bytes)) => say("CLEANED", format!("Removed {n} old backup file(s) and freed {}.", core::human(bytes))),
            Err(e) => trouble("CLEANFAILED", "Carryall: old backups were not removed", e.context("The backup was made, but old ones were not removed")),
        }
    }
    match problem.into_inner() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Whether a log line speaks of this place, and not of one whose name only starts the same.
fn about(text: &str, dest: &str) -> bool {
    let text = strip_tag(text);
    text.ends_with(&format!(" to {dest}.")) || text.contains(&format!(" to {dest} and checked")) || text.starts_with(&format!("{dest} already has")) || text.starts_with(&format!("{dest} is not there"))
}

/// Nothing has reached `dest` for two weeks, although backups were made all that time.
fn long_since_copied(dir: &Path, dest: &str) -> bool {
    let old = |t: u64| core::now_unix().saturating_sub(t) > 14 * 86_400;
    let lines = log_lines(dir);
    let last = lines.iter().rev().find(|l| l.1 == "COPIED" && about(&l.2, dest)).map(|l| l.0);
    let waiting_since = lines.iter().find(|l| l.1 == "COPYWAITS" && about(&l.2, dest) && last.is_none_or(|t| l.0 > t)).map(|l| l.0);
    waiting_since.is_some_and(old)
}

/// Whether the log says that the backup called `file` was copied to `dest`.
pub fn was_copied(dir: &Path, file: &str, dest: &str) -> bool {
    let lines = log_lines(dir);
    let Some(at) = lines.iter().rposition(|l| l.1 == "OK" && l.2.starts_with(file)) else { return false };
    lines[at + 1..].iter().take_while(|l| l.1 != "OK").any(|l| l.1 == "COPIED" && about(&l.2, dest))
}

fn verify_due(dir: &Path, name: &str, days: u32) -> bool {
    let last = log_lines(dir)
        .iter()
        .rev()
        .find(|(_, w, t)| w == "VERIFIED" && line_schedule(w, t).is_none_or(|n| n == name))
        .map(|l| l.0);
    // an hour of slack, or a daily check would slip to every second day
    last.is_none_or(|t| core::now_unix().saturating_sub(t) + 3600 >= u64::from(days) * 86_400)
}

fn run_inner(o: &AutoOptions, password: Option<String>, job: &Job, lock: &mut Option<Lock>) -> Result<Report> {
    if !valid_name(&o.name) {
        bail!("The backup name may only contain letters, digits, '.', '_' and '-' (and start with a letter or digit).");
    }
    if password.is_none() && o.copy_to.iter().any(|d| !crate::copies::is_folder(d) || crate::drives::at(Path::new(d)).kind == crate::drives::Kind::Online) {
        bail!("Only encrypted backups are copied to another place. Choose a password, or leave the copy out.");
    }
    if let Some(d) = o.copy_to.iter().find(|d| !crate::copies::valid(d)) {
        bail!("\"{d}\" is not a place for a copy. Give the full path of a folder, or name:folder for rclone.");
    }
    if o.dirs.is_empty() {
        bail!("Say which folders to back up.");
    }
    // A folder that is not there (an unplugged drive) must not turn into an "empty" backup that looks like it worked.
    for d in &o.dirs {
        if !d.exists() {
            bail!("The folder {} was not found (is its drive connected?). Nothing was backed up.", d.display());
        }
    }
    if o.dirs.iter().all(|d| fs::read_dir(d).is_ok_and(|mut r| r.next().is_none())) {
        bail!("The folders to back up are all empty (is their drive connected?). Nothing was backed up.");
    }
    // Only the last folder is created: if the one above it is missing, the backup drive is not there, and quietly
    // creating the whole path would fill the wrong disk.
    if !o.dir.is_dir() {
        match o.dir.parent().filter(|p| !p.as_os_str().is_empty()) {
            Some(parent) if !parent.is_dir() => bail!("The backup folder {} is not there, and neither is {} (is the backup drive connected?). Nothing was backed up.", o.dir.display(), parent.display()),
            _ => fs::create_dir(&o.dir).with_context(|| format!("creating {}", o.dir.display()))?,
        }
    }
    *lock = Some(Lock::acquire(&o.dir)?);
    let (base, why) = choose_base(o, password.as_deref());
    job.log(why.clone());
    let out = o.dir.join(archive_name(&o.name, password.is_some(), core::now_unix()));
    if out.exists() {
        bail!("{} already exists (two runs in the same second?).", out.display());
    }
    let sources = core::unique_labels(
        o.dirs
            .iter()
            .map(|p| Source { label: crate::secrets::exact_label(p).map(String::from).or_else(|| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "Folder".into()), path: p.clone(), excludes: Vec::new() })
            .collect(),
    );
    // The backups themselves are often saved inside a folder that is being backed up: never back them up again
    // (nor the lock and the log, which are being written while the backup runs).
    let mut excludes = o.excludes.clone();
    excludes.extend([format!("{}-*.tar.zst*", o.name), LOCK_FILE.to_string(), LOG_FILE.to_string(), "carryall-auto.log.old".to_string()]);
    let apps = o.apps.then(|| {
        job.log("Listing installed apps…".to_string());
        crate::apps::scan()
    });
    core::backup(&BackupOptions { sources, out, password, level: o.level, excludes, apps, base }, job)
}

/// What the log says about the newest run.
#[derive(Clone, Debug, PartialEq)]
pub struct LastRun {
    /// Unix time of the run (UTC).
    pub at: u64,
    pub ok: bool,
    /// What the log line says after the word OK, FAILED or SKIPPED.
    pub text: String,
}

/// `20261220T174200Z` as a Unix time.
pub fn parse_stamp(s: &str) -> Option<u64> {
    if !is_stamp(s) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s[r].parse::<i64>().ok();
    let (y, m, d, hh, mm, ss) = (n(0..4)?, n(4..6)?, n(6..8)?, n(9..11)?, n(11..13)?, n(13..15)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    // days since 1970-01-01 for a civil date (the inverse of core::date_utc)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}

/// The time in the name of an automatic backup: `<name>-20261220T174200Z.tar.zst[.enc]`. `None` for any other file.
pub fn stamp_of(file: &str) -> Option<u64> {
    let stem = file.strip_suffix(".enc").unwrap_or(file).strip_suffix(".tar.zst")?;
    let (name, stamp) = stem.rsplit_once('-')?;
    valid_name(name).then(|| parse_stamp(stamp))?
}

/// What the log says about one backup.
#[derive(Clone, Debug, PartialEq)]
pub struct Logged {
    pub file: String,
    /// 0 when the line could not be read. The size is as rounded as it is in the log.
    pub files: u64,
    pub bytes: u64,
    pub incremental: bool,
    /// When it was checked, and whether it was fine.
    pub checked: Option<(u64, bool)>,
}

/// The backups in the log of `dir`, oldest first.
pub fn logged(dir: &Path) -> Vec<Logged> {
    let mut v: Vec<Logged> = Vec::new();
    for (at, word, text) in log_lines(dir) {
        match word.as_str() {
            "OK" => {
                let Some((file, said)) = text.split_once(" — ") else { continue };
                let covered = said.strip_prefix("Covered: ");
                let (files, bytes) = amount(covered.unwrap_or(said)).unwrap_or_default();
                v.push(Logged { file: file.to_string(), files, bytes, incremental: covered.is_some(), checked: None });
            }
            // a check belongs to the newest backup of the same schedule (or the last backup for legacy lines)
            "VERIFIED" | "DAMAGED" => {
                let target = match line_schedule(&word, &text) {
                    Some(name) => v.iter_mut().rev().find(|l| crate::cleanup::belongs(&l.file, name)),
                    None => v.last_mut(),
                };
                if let Some(l) = target {
                    l.checked = Some((at, word == "VERIFIED"));
                }
            }
            _ => {}
        }
    }
    v
}

/// Reads `1,284 files (1.2 GB)…`, as written by `core::count_files` and `core::human`.
fn amount(s: &str) -> Option<(u64, u64)> {
    let (n, rest) = s.split_once(" file")?;
    let (size, unit) = rest.split_once('(')?.1.split_once(')')?.0.split_once(' ')?;
    let power = ["B", "KB", "MB", "GB", "TB", "PB"].iter().position(|u| *u == unit)?;
    let bytes = size.parse::<f64>().ok().filter(|b| b.is_finite() && *b >= 0.0)? * 1024f64.powi(power as i32);
    Some((n.replace(',', "").parse().ok()?, bytes.round() as u64))
}

/// The newest line of `carryall-auto.log` in `dir`, if there is one. Skipped runs (another run was busy) do not count.
pub fn last_run(dir: &Path) -> Option<LastRun> {
    log_lines(dir).into_iter().rev().find_map(|(at, word, text)| match word.as_str() {
        "OK" => Some(LastRun { at, ok: true, text }),
        "FAILED" | "DAMAGED" | "COPYFAILED" | "CLEANFAILED" => Some(LastRun { at, ok: false, text: strip_tag(&text).to_string() }),
        _ => None,
    })
}

/// The newest lines of the log, oldest first: time, word, text. Reads `.old` tail when the current log just rotated.
fn log_lines(dir: &Path) -> Vec<(u64, String, String)> {
    use std::io::{Read, Seek, SeekFrom};
    // the end of the file is enough, and the log may be a megabyte
    const END: u64 = 64 * 1024;
    let tail = |path: PathBuf, max: u64| -> Vec<u8> {
        let Ok(mut f) = fs::File::open(path) else { return Vec::new() };
        let Ok(len) = f.metadata().map(|m| m.len()) else { return Vec::new() };
        let _ = f.seek(SeekFrom::Start(len.saturating_sub(max)));
        let mut buf = Vec::new();
        let _ = f.take(max).read_to_end(&mut buf);
        buf
    };
    let cur = tail(dir.join(LOG_FILE), END);
    let buf = if (cur.len() as u64) < END {
        let mut old = tail(dir.join("carryall-auto.log.old"), END - cur.len() as u64);
        if !old.is_empty() && !old.ends_with(b"\n") {
            old.push(b'\n');
        }
        old.extend_from_slice(&cur);
        old
    } else {
        cur
    };
    String::from_utf8_lossy(&buf)
        .lines()
        .filter_map(|l| {
            let (stamp, rest) = l.split_once(' ')?;
            let (word, text) = rest.split_once(' ').unwrap_or((rest, ""));
            Some((parse_stamp(stamp)?, word.to_string(), text.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::channel;
    use std::sync::Arc;

    fn job() -> Job {
        Job { tx: channel().0, cancel: Arc::new(AtomicBool::new(false)), progress: Arc::new(core::Progress::default()) }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pb-auto-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_copy_to_a_drive_that_is_not_there_waits_and_is_reported_after_two_weeks() {
        let d = tmp("waits");
        let log = |lines: &[(u64, &str)]| fs::write(d.join(LOG_FILE), lines.iter().map(|(days, l)| format!("{} {l}\n", core::stamp_utc(core::now_unix() - days * 86_400))).collect::<String>()).unwrap();
        log(&[(3, "OK pc-1 x"), (3, "COPYWAITS /usb is not there")]);
        assert!(!long_since_copied(&d, "/usb"));
        log(&[(20, "OK pc-1 x"), (20, "COPYWAITS /usb is not there"), (1, "OK pc-2 x"), (1, "COPIED 1 file(s) copied to nas:x.")]);
        assert!(long_since_copied(&d, "/usb"));
        assert!(was_copied(&d, "pc-2", "nas:x") && !was_copied(&d, "pc-1", "nas:x") && !was_copied(&d, "pc-3", "nas:x") && !was_copied(&d, "pc-2", "nas:"));
        log(&[(20, "COPYWAITS /usb is not there"), (2, "OK pc-1 x"), (2, "COPIED 1 file(s) copied to /usb and checked.")]);
        assert!(!long_since_copied(&d, "/usb"), "it has been copied since");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_drive_that_fills_up_is_reported_and_is_no_failure() {
        use crate::space::Room;
        const MB: u64 = 1 << 20;
        let d = tmp("low");
        let mut o = AutoOptions { dir: d.clone(), name: "pc".into(), dirs: vec![], incremental: true, full_every: 7, level: 1, excludes: vec![], apps: false, keep: 0, verify_days: 0, copy_to: vec![], low_space: 10 };
        fs::write(d.join("pc-20261220T100000Z.tar.zst"), vec![0u8; 3000]).unwrap();
        fs::write(d.join("pc-20261221T100000Z.tar.zst"), vec![0u8; 10]).unwrap();
        fs::write(d.join("pc-old-20261221T100000Z.tar.zst"), vec![0u8; 9000]).unwrap(); // another schedule
        assert_eq!(largest_recent(&d, "pc"), 3000);
        append_log(&d, "OK pc-20261221T100000Z.tar.zst — 3 files (1 KB) saved as a 1 KB archive.");
        assert_eq!(warn_space(&o, Some(Room { free: 50 * MB, total: 100 * MB })), None);
        assert_eq!(warn_space(&o, None), None);
        let said = warn_space(&o, Some(Room { free: 5 * MB, total: 100 * MB })).unwrap();
        assert!(said.contains("5.0 MB of 100.0 MB is free (5%)") && said.contains("external drive or an online folder"), "{said}");
        assert!(log_lines(&d).iter().any(|l| l.1 == "LOWSPACE"));
        assert!(last_run(&d).unwrap().ok, "the newest run still counts as a good one");
        assert_eq!(logged(&d).len(), 1);
        o.low_space = 0;
        assert_eq!(warn_space(&o, Some(Room { free: 0, total: 100 * MB })), None);
        // reminded once, and again when the marker is old or gone
        let marker = notified_marker(&d, &d).with_extension("space");
        assert!(first_in(&d, marker.clone(), REMIND_EVERY) && !first_in(&d, marker.clone(), REMIND_EVERY));
        assert!(first_in(&d, marker, 0) && should_notify(&d, &d), "a failure is still shown");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn names_and_stamps() {
        assert!(valid_name("laptop-docs_2") && valid_name("a.b"));
        for bad in ["", ".hidden", "-daily", "--all", "a b", "a/b", "a\\b", "..", "x;y", &"x".repeat(61)] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        assert_eq!(core::stamp_utc(0), "19700101T000000Z");
        assert_eq!(core::stamp_utc(1_766_252_520), "20251220T174200Z");
        assert!(is_stamp("20261220T174200Z") && !is_stamp("20261220T17420Z") && !is_stamp("2026-12-20T174200Z"));
        assert_eq!(archive_name("pc", true, 0), "pc-19700101T000000Z.tar.zst.enc");
    }

    #[test]
    fn automatic_runs_build_on_each_other_and_restart_the_chain() {
        let root = tmp("chain");
        let src = root.join("Docs");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"one").unwrap();
        let dir = root.join("backups");
        let opts = |full_every| AutoOptions { dir: dir.clone(), name: "pc".into(), dirs: vec![src.clone()], incremental: true, full_every, level: 1, excludes: vec![], apps: false, keep: 0, verify_days: 0, copy_to: vec![], low_space: 0 };
        // Archive names have one-second resolution, so each finished backup is renamed to an earlier, distinct
        // time stamp (a later backup records its earlier ones by the file name they have at that moment).
        let (base, why) = choose_base(&opts(2), None);
        assert!(base.is_none() && why.contains("No earlier backup"), "{why}");

        let r1 = run(&opts(2), None, &job()).unwrap();
        let first = r1.path.unwrap();
        assert!(!r1.record.unwrap().incremental);
        let first_planted = dir.join("pc-20200101T000000Z.tar.zst");
        fs::rename(&first, &first_planted).unwrap();
        assert_eq!(newest_previous(&dir, "pc"), Some(first_planted.clone()));

        fs::write(src.join("b.txt"), b"two").unwrap();
        let r2 = run(&opts(2), None, &job()).unwrap();
        assert!(r2.record.as_ref().unwrap().incremental, "{}", r2.message);
        let second = r2.path.unwrap();
        let second_planted = dir.join("pc-20200102T000000Z.tar.zst");
        fs::rename(&second, &second_planted).unwrap();
        assert_eq!(core::read_header(&second_planted, None).unwrap().depth, 1);

        fs::write(src.join("c.txt"), b"three").unwrap();
        let r3 = run(&opts(2), None, &job()).unwrap();
        let third = r3.path.unwrap();
        assert_eq!(core::read_header(&third, None).unwrap().depth, 2, "the third backup builds on the second");
        let third_planted = dir.join("pc-20200103T000000Z.tar.zst");
        fs::rename(&third, &third_planted).unwrap();

        // the chain is now 2 long: the next one starts over
        let (base, why) = choose_base(&opts(2), None);
        assert!(base.is_none() && why.contains("new full backup"), "{why}");
        // with no limit it keeps building
        assert_eq!(choose_base(&opts(0), None).0, Some(third_planted.clone()));
        // incremental switched off: always full
        let mut o = opts(2);
        o.incremental = false;
        assert!(choose_base(&o, None).0.is_none());
        // a newest backup that cannot be read (here: encrypted, no password) is not an error for a scheduled run
        let enc = dir.join("pc-20200104T000000Z.tar.zst.enc");
        fs::write(&enc, b"PBENC1 not really").unwrap();
        let (base, why) = choose_base(&opts(2), None);
        assert!(base.is_none() && why.contains("Could not read"), "{why}");
        // other names and stray files are ignored
        fs::write(dir.join("pc-other-20200105T000000Z.tar.zst"), b"x").unwrap();
        fs::write(dir.join("pc-20200106T000000Z.tar.zst.partial"), b"x").unwrap();
        assert_eq!(newest_previous(&dir, "pc"), Some(enc));
        assert!(dir.join("carryall-auto.log").exists(), "each run leaves a line in the log");
        assert!(Lock::acquire(&dir).is_ok(), "the lock is released after a run");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_second_run_at_the_same_time_waits_and_a_dead_run_blocks_nothing() {
        let root = tmp("lock");
        let dir = root.join("b");
        fs::create_dir_all(&dir).unwrap();
        let guard = Lock::acquire(&dir).unwrap();
        let err = Lock::acquire(&dir).err().expect("second lock must fail");
        assert!(err.downcast_ref::<Busy>().is_some(), "{err:#}");
        assert!(err.to_string().contains("still running"), "{err:#}");
        // a run that waited is logged as skipped, never as a failure
        record_failure(&dir, &err);
        let log = fs::read_to_string(dir.join("carryall-auto.log")).unwrap();
        assert!(log.contains(" SKIPPED ") && !log.contains("FAILED"), "{log}");
        drop(guard);
        assert!(Lock::acquire(&dir).is_ok(), "released after the first run ends");
        // a lock file that nobody holds (left by a run that was killed, even by an older version) is just a file
        fs::write(dir.join(LOCK_FILE), "12345\n").unwrap();
        assert!(Lock::acquire(&dir).is_ok(), "an unheld lock file never blocks");
        let _ = fs::remove_dir_all(&root);
    }

    fn opts(dir: &Path, dirs: Vec<PathBuf>) -> AutoOptions {
        AutoOptions { dir: dir.to_path_buf(), name: "pc".into(), dirs, incremental: true, full_every: 7, level: 1, excludes: vec![], apps: false, keep: 0, verify_days: 0, copy_to: vec![], low_space: 0 }
    }

    fn log_of(dir: &Path) -> String {
        fs::read_to_string(dir.join("carryall-auto.log")).unwrap_or_default()
    }

    #[test]
    fn runs_that_cannot_start_fail_loudly_and_say_why() {
        let root = tmp("fail");
        let src = root.join("Docs");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"one").unwrap();
        let dir = root.join("backups");
        fs::create_dir_all(&dir).unwrap();

        // a source folder that is gone (an unplugged drive) is a failure, not an empty backup
        let gone = root.join("USB-drive");
        let e = run(&opts(&dir, vec![src.clone(), gone.clone()]), None, &job()).expect_err("a missing source must fail").to_string();
        assert!(e.contains("was not found") && e.contains("Nothing was backed up"), "{e}");
        assert!(newest_previous(&dir, "pc").is_none(), "no archive is made");
        assert!(log_of(&dir).contains(" FAILED The folder"), "{}", log_of(&dir));

        // folders that exist but hold nothing (a drive that is not mounted) are one too
        let empty = root.join("mountpoint");
        fs::create_dir_all(&empty).unwrap();
        let e = run(&opts(&dir, vec![empty]), None, &job()).expect_err("empty sources must fail").to_string();
        assert!(e.contains("all empty"), "{e}");

        // a backup folder whose parent is missing is not created from scratch
        let below_missing = root.join("not-mounted").join("backups");
        let e = run(&opts(&below_missing, vec![src.clone()]), None, &job()).expect_err("a missing parent must fail").to_string();
        assert!(e.contains("backup drive") && !root.join("not-mounted").exists(), "{e}");
        // ...but the last folder is created when its parent is there
        let fresh = root.join("fresh");
        assert!(run(&opts(&fresh, vec![src.clone()]), None, &job()).is_ok());
        assert!(log_of(&fresh).contains(" OK pc-"), "{}", log_of(&fresh));

        // a bad name is logged too
        let mut o = opts(&dir, vec![src.clone()]);
        o.name = "a b".into();
        assert!(run(&o, None, &job()).is_err());
        assert!(log_of(&dir).lines().filter(|l| l.contains(" FAILED ")).count() >= 3);
        // a failure before the run starts (a bad password file) is recorded by the caller
        record_failure(&dir, &anyhow!("The password file x is empty."));
        assert!(log_of(&dir).lines().last().unwrap().ends_with("FAILED The password file x is empty."));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_backups_own_files_are_never_backed_up() {
        let root = tmp("self");
        let src = root.join("Docs");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"one").unwrap();
        // the backups are saved inside the folder being backed up
        let dir = src.join("backups");
        let r1 = run(&opts(&dir, vec![src.clone()]), None, &job()).unwrap();
        let first = dir.join("pc-20200101T000000Z.tar.zst");
        fs::rename(r1.path.unwrap(), &first).unwrap();
        let r2 = run(&opts(&dir, vec![src.clone()]), None, &job()).unwrap();
        let m = core::read_manifest(&r2.path.unwrap(), None).unwrap();
        let names: Vec<&str> = m.entries.iter().map(|e| e.path.as_str()).collect();
        assert!(names.iter().any(|n| n.ends_with("a.txt")), "{names:?}");
        assert!(!names.iter().any(|n| n.contains("carryall-auto") || n.contains(".carryall-auto") || n.contains("pc-2020")), "{names:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_log_says_when_the_last_run_was_and_how_it_went() {
        for t in [0u64, 951_782_400 /* 2000-02-29 */, 1_766_252_520, 1_800_000_000, 4_102_444_799] {
            assert_eq!(parse_stamp(&core::stamp_utc(t)), Some(t), "{t}");
        }
        assert_eq!(parse_stamp("20261320T000000Z"), None);
        assert_eq!(parse_stamp("nonsense"), None);
        let root = tmp("lastrun");
        assert_eq!(last_run(&root), None, "no log yet");
        let log = "20261220T100000Z OK pc-1.tar.zst — 3 files saved.\n20261220T110000Z FAILED No space left on device (os error 28)\n20261220T110500Z SKIPPED Another automatic backup is still running.\n";
        fs::write(root.join("carryall-auto.log"), log).unwrap();
        let l = last_run(&root).unwrap();
        assert!(!l.ok && l.text == "No space left on device (os error 28)", "{l:?}");
        assert_eq!(l.at, parse_stamp("20261220T110000Z").unwrap());
        fs::write(root.join("carryall-auto.log"), format!("{log}20261221T020000Z OK pc-2.tar.zst — 4 files saved.\n")).unwrap();
        assert!(last_run(&root).unwrap().ok);
        // a huge log is only read at its end
        fs::write(root.join("carryall-auto.log"), format!("{}20261222T020000Z OK x — y\n", "20261221T020000Z OK pc — filler line\n".repeat(100_000))).unwrap();
        assert_eq!(last_run(&root).unwrap().at, parse_stamp("20261222T020000Z").unwrap());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_repeating_failure_is_announced_once_in_a_while() {
        let base = tmp("notice");
        let dir = Path::new("backups-on-a-usb-drive");
        assert!(should_notify(&base, dir), "the first failure is news");
        assert!(!should_notify(&base, dir), "the same failure an hour later is not");
        assert!(should_notify(&base, Path::new("another-folder")), "other backups are separate");
        fs::remove_file(notified_marker(&base, dir)).unwrap(); // a good run in between
        assert!(should_notify(&base, dir));
        // a marker from long ago no longer counts
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(NOTIFY_EVERY + 60);
        fs::File::options().write(true).open(notified_marker(&base, dir)).unwrap().set_modified(old).unwrap();
        assert!(should_notify(&base, dir));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn multiple_schedules_in_one_folder_keep_damage_and_verify_separate() {
        let d = tmp("multi-sched");
        let src = d.join("Docs");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"one").unwrap();
        let bk = d.join("bk");
        fs::create_dir_all(&bk).unwrap();
        // Make a real docs backup so newest_previous finds it
        let docs_arc = bk.join("docs-20260101T000000Z.tar.zst");
        core::backup(&BackupOptions { sources: vec![Source { label: "Docs".into(), path: src.clone(), excludes: vec![] }], out: docs_arc, password: None, level: 1, excludes: vec![], apps: None, base: None }, &job()).unwrap();
        let now = core::now_unix();
        // docs was DAMAGED, then photos succeeded and was VERIFIED; docs must still make a full backup and still be due for verify
        let log = format!(
            "{t1} OK docs-20260101T000000Z.tar.zst — 1 file (3 B) saved.\n\
             {t1} DAMAGED [docs] The newest backup failed its check\n\
             {t2} OK photos-20260101T010000Z.tar.zst — 1 file (3 B) saved.\n\
             {t2} VERIFIED [photos] All 1 files match.\n",
            t1 = core::stamp_utc(now - 3600),
            t2 = core::stamp_utc(now - 60),
        );
        fs::write(bk.join(LOG_FILE), log).unwrap();
        let mut o = opts(&bk, vec![src]);
        o.name = "docs".into();
        let (base, why) = choose_base(&o, None);
        assert!(base.is_none() && why.contains("damaged"), "docs must not build on its own damaged backup after photos ran: {base:?} {why}");
        assert!(verify_due(&bk, "docs", 7), "docs verification must not be starved by photos");
        assert!(!verify_due(&bk, "photos", 7), "photos was just verified");
        let _ = fs::remove_dir_all(&d);
    }
}
