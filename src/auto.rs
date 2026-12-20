//! Automatic backups: what a scheduler runs (`carryall auto-backup`).
//!
//! Each run writes a new archive named `<name>-<UTC time>.tar.zst` (`.enc` when encrypted) into one folder. It builds
//! on the newest earlier backup of the same name, so only what changed is stored, and starts a fresh full backup
//! every so often so a restore never needs a long chain. Nothing is ever deleted: old backups are yours to remove.

use crate::core::{self, BackupOptions, Job, Report, Source};
use anyhow::{Context, Result, anyhow, bail};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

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
}

pub fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 60 && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) && !n.starts_with('.')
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

/// What to build on, and a sentence saying why (for the log).
pub fn choose_base(o: &AutoOptions, password: Option<&str>) -> (Option<PathBuf>, String) {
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
    match core::read_header(&prev, password) {
        Ok(h) if h.id.is_empty() => (None, "The newest earlier backup is from an older version of Carryall: making a full backup.".into()),
        Ok(h) if full_every > 0 && h.depth >= full_every => (None, format!("The chain of incremental backups is {} long: making a new full backup.", h.depth)),
        Ok(_) => (Some(prev.clone()), format!("Building on {}.", prev.display())),
        Err(e) => (None, format!("Could not read the newest earlier backup ({e:#}): making a full backup.")),
    }
}

/// The first line of a password file. On Unix the file must not be readable by anyone else.
pub fn read_password_file(path: &Path) -> Result<String> {
    let md = fs::metadata(path).with_context(|| format!("reading the password file {}", path.display()))?;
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
    let text = fs::read_to_string(path).with_context(|| format!("reading the password file {}", path.display()))?;
    let line = text.lines().next().unwrap_or("").trim_end_matches('\r');
    if line.is_empty() {
        bail!("The password file {} is empty.", path.display());
    }
    Ok(line.to_string())
}

/// Only one automatic backup per folder at a time: a slow run must not be overlapped by the next one.
struct Lock(PathBuf);

impl Lock {
    fn acquire(dir: &Path) -> Result<Lock> {
        let path = dir.join(".carryall-auto.lock");
        for _ in 0..2 {
            match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut f) => {
                    let _ = writeln!(f, "{}", std::process::id());
                    return Ok(Lock(path));
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // a lock that is a day old belongs to a run that died
                    let stale = fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > 24 * 3600);
                    if stale {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    bail!("Another automatic backup into {} is already running (or died less than a day ago; delete {} if you are sure it is not running).", dir.display(), path.display());
                }
                Err(e) => return Err(anyhow!(e).context(format!("creating {}", path.display()))),
            }
        }
        bail!("Could not take the lock {}", path.display())
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// A short record of each run next to the backups (a scheduler has no screen to print to).
fn append_log(dir: &Path, line: &str) {
    let path = dir.join("carryall-auto.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = fs::rename(&path, dir.join("carryall-auto.log.old"));
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{} {line}", core::stamp_utc(core::now_unix()));
    }
}

pub fn run(o: &AutoOptions, password: Option<String>, job: &Job) -> Result<Report> {
    if !valid_name(&o.name) {
        bail!("The backup name may only contain letters, digits, '.', '_' and '-' (and not start with a dot).");
    }
    if o.dirs.is_empty() {
        bail!("Say which folders to back up.");
    }
    fs::create_dir_all(&o.dir).with_context(|| format!("creating {}", o.dir.display()))?;
    let _lock = Lock::acquire(&o.dir)?;
    let (base, why) = choose_base(o, password.as_deref());
    job.log(why.clone());
    let out = o.dir.join(archive_name(&o.name, password.is_some(), core::now_unix()));
    if out.exists() {
        bail!("{} already exists (two runs in the same second?).", out.display());
    }
    let sources = o
        .dirs
        .iter()
        .map(|p| Source { label: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Folder".into()), path: p.clone(), excludes: Vec::new() })
        .collect();
    // The backups themselves are often saved inside a folder that is being backed up: never back them up again.
    let mut excludes = o.excludes.clone();
    excludes.push(format!("{}-*.tar.zst*", o.name));
    let apps = o.apps.then(|| {
        job.log("Listing installed apps…".to_string());
        crate::apps::scan()
    });
    let result = core::backup(&BackupOptions { sources, out: out.clone(), password, level: o.level, excludes, apps, base }, job);
    match &result {
        Ok(r) => append_log(&o.dir, &format!("OK {} — {}", out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), r.message)),
        Err(e) => append_log(&o.dir, &format!("FAILED {e:#}")),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn names_and_stamps() {
        assert!(valid_name("laptop-docs_2") && valid_name("a.b"));
        for bad in ["", ".hidden", "a b", "a/b", "a\\b", "..", "x;y", &"x".repeat(61)] {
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
        let opts = |full_every| AutoOptions { dir: dir.clone(), name: "pc".into(), dirs: vec![src.clone()], incremental: true, full_every, level: 1, excludes: vec![], apps: false };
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
        assert!(!dir.join(".carryall-auto.lock").exists(), "the lock is released");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_second_run_at_the_same_time_is_refused_and_a_dead_lock_is_not_forever() {
        let root = tmp("lock");
        let dir = root.join("b");
        fs::create_dir_all(&dir).unwrap();
        let guard = Lock::acquire(&dir).unwrap();
        let err = Lock::acquire(&dir).err().expect("second lock must fail").to_string();
        assert!(err.contains("already running"), "{err}");
        drop(guard);
        assert!(Lock::acquire(&dir).is_ok(), "released after the first run ends");
        let _ = fs::remove_dir_all(&root);
    }
}
