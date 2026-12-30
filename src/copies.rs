//! Second and third copies of a backup, and the 3-2-1 rule: three copies of your files (the originals count as one),
//! on two kinds of storage, with one of them somewhere else.

use crate::core::{self, Job};
use crate::drives::{self, Kind, Spot};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// A place that gets a copy of every backup.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct CopyPlace {
    /// A folder (`/run/media/ana/STICK/Carryall backups`) or an rclone destination (`nas:backups`).
    pub to: String,
    pub name: String,
    /// It is kept in another building, so a fire or a theft at home does not take it too.
    pub far: bool,
    /// What it was on when it was added: a drive that is unplugged cannot be asked.
    pub spot: Spot,
    /// The file name of the newest backup copied there, and when.
    pub last: String,
    pub last_unix: u64,
}

pub fn is_folder(to: &str) -> bool {
    Path::new(to).is_absolute()
}

/// A full path of a folder, or `name:folder` for rclone.
pub fn valid(to: &str) -> bool {
    is_folder(to) && !to.chars().any(char::is_control) || crate::remote::valid(to)
}

/// The backup and every earlier one it needs, oldest first.
pub fn needed(archive: &Path, password: Option<&str>) -> Result<Vec<PathBuf>> {
    let h = core::read_header(archive, password)?;
    let mut files: Vec<PathBuf> = Vec::new();
    for s in core::find_parents(archive, &h.parents, &[], password)? {
        files.push(s.found.ok_or_else(|| anyhow!("{} is missing, and this backup cannot be restored without it", s.parent.name))?);
    }
    files.push(archive.to_path_buf());
    Ok(files)
}

/// The drive of a copy is not plugged in (or the share is not open). That is normal, not a failure.
#[derive(Debug)]
pub struct Away(pub String);

impl std::fmt::Display for Away {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is not there now (is the drive connected?), so nothing was copied to it", self.0)
    }
}

impl std::error::Error for Away {}

/// Copy a backup, and the earlier ones it needs, to a folder or an rclone destination.
pub fn copy(archive: &Path, password: Option<&str>, to: &str, job: &Job) -> Result<String> {
    if is_folder(to) { to_folder(archive, password, Path::new(to), job) } else { crate::remote::push(archive, password, to, job) }
}

fn name_of(f: &Path) -> Result<&str> {
    f.file_name().and_then(|n| n.to_str()).ok_or_else(|| anyhow!("the file name {} cannot be used", f.display()))
}

/// The folder must exist: creating it could quietly fill this computer's own drive while the real one is unplugged.
fn to_folder(archive: &Path, password: Option<&str>, dir: &Path, job: &Job) -> Result<String> {
    if !dir.is_dir() {
        return Err(anyhow::Error::new(Away(dir.display().to_string())));
    }
    let files = needed(archive, password)?;
    let src_dir = fs::canonicalize(archive).ok().and_then(|p| p.parent().map(Path::to_path_buf));
    if src_dir.is_some() && src_dir == fs::canonicalize(dir).ok() {
        bail!("{} is the folder the backup is already in. Choose another place for the copy.", dir.display());
    }
    if drives::at(dir).kind == Kind::Online
        && let Some(f) = files.iter().find(|f| !core::is_encrypted(f))
    {
        bail!("{} is copied to the internet, and {} is not encrypted. Only encrypted backups go there.", dir.display(), f.display());
    }
    let mut todo = Vec::new();
    for f in &files {
        let (name, size) = (name_of(f)?, fs::metadata(f)?.len());
        match fs::metadata(dir.join(name)) {
            Ok(m) if m.is_file() && m.len() == size => {}
            Ok(m) => bail!("{} already has something different called {name} ({} there, {} here). It was left alone.", dir.display(), core::human(m.len()), core::human(size)),
            Err(_) => todo.push((f, name, size)),
        }
    }
    let total: u64 = todo.iter().map(|t| t.2).sum();
    if let Some(free) = drives::free(dir).filter(|&f| f < total) {
        bail!("There is not enough room in {}: the copy needs {}, and {} is free. Nothing was copied.", dir.display(), core::human(total), core::human(free));
    }
    job.progress.set_phase(core::Phase::Copying);
    job.progress.set_totals(todo.len() as u64, total);
    job.progress.bytes_done.store(0, std::sync::atomic::Ordering::Relaxed);
    job.progress.files_done.store(0, std::sync::atomic::Ordering::Relaxed);
    static COPY_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    for (f, name, size) in &todo {
        job.log(format!("Copying {name} ({}) to {}", core::human(*size), dir.display()));
        job.progress.set_item(name);
        // half a copy never carries the name of a backup; unique temp name prevents symlink/concurrency races
        let seq = COPY_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let part = dir.join(format!(".{name}.{}.{seq}.part", std::process::id()));
        let r = copy_checked(f, &part, job).and_then(|()| {
            if fs::symlink_metadata(dir.join(name)).is_ok() {
                bail!("{name} appeared in {} while it was being copied", dir.display());
            }
            fs::rename(&part, dir.join(name)).context("giving the copy its name")
        });
        if let Err(e) = r {
            let _ = fs::remove_file(&part);
            return Err(core::explain_drive_limit(e).context(format!("copying {name} to {}", dir.display())));
        }
        job.progress.files_done.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(if todo.is_empty() { format!("{} already has this backup.", dir.display()) } else { format!("{} file(s) copied to {} and checked.", todo.len(), dir.display()) })
}

/// Copy, wait until the drive has it, then read the copy back and compare.
fn copy_checked(from: &Path, to: &Path, job: &Job) -> Result<()> {
    let mut buf = vec![0u8; 1 << 20];
    let mut hash = |r: &mut dyn Read, mut w: Option<&mut File>| -> Result<[u8; 32]> {
        let mut h = Sha256::new();
        loop {
            job.check()?;
            let n = r.read(&mut buf)?;
            if n == 0 {
                return Ok(h.finalize().into());
            }
            h.update(&buf[..n]);
            if let Some(w) = w.as_mut() {
                w.write_all(&buf[..n])?;
                job.progress.bytes_done.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed);
            }
        }
    };
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut out = opts.open(to)?;
    let sent = hash(&mut File::open(from)?, Some(&mut out))?;
    out.sync_all()?;
    drop(out);
    let mut back = File::open(to)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: a valid open file; this only asks the system to forget its own copy, so the drive itself is read.
        unsafe { libc::posix_fadvise(back.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
    if hash(&mut back, None)? != sent {
        bail!("The copy is not the same as the original, so it was removed. The drive may be failing.");
    }
    Ok(())
}

/// Whether two places are on different storage. None = the system does not say.
pub fn apart(a: &Spot, b: &Spot) -> Option<bool> {
    let elsewhere = |s: &Spot| matches!(s.kind, Kind::Network | Kind::Online);
    if elsewhere(a) || elsewhere(b) {
        return if a.kind == Kind::Unknown || b.kind == Kind::Unknown { None } else { Some(a.kind != b.kind) };
    }
    if a.disks.is_empty() || b.disks.is_empty() {
        return None;
    }
    Some(!a.disks.iter().any(|d| b.disks.contains(d)))
}

/// How the newest backup stands against the 3-2-1 rule.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Rule {
    /// Copies of the files, the originals included.
    pub copies: usize,
    /// Kinds of storage they are on, the originals included.
    pub storages: usize,
    pub far: bool,
}

impl Rule {
    pub fn done(&self) -> [bool; 3] {
        [self.copies >= 3, self.storages >= 2, self.far]
    }

    pub fn met(&self) -> bool {
        self.done().iter().all(|d| *d)
    }
}

/// `originals` is what the files themselves are on; `backups` is every place that has the newest backup, and whether
/// it is kept far away. Two copies on one drive count once, and a place counts as other storage only when that is known.
pub fn rule(originals: &[Spot], backups: &[(Spot, bool)]) -> Rule {
    let mut kept: Vec<&Spot> = Vec::new();
    let mut storages: Vec<&Spot> = Vec::new();
    let mut far = false;
    for (s, f) in backups {
        far |= *f;
        let same_place = |k: &&Spot| apart(k, s) == Some(false) || (k.disks.is_empty() && s.disks.is_empty() && k.kind == s.kind && k.kind != Kind::Unknown);
        if kept.iter().any(same_place) {
            continue;
        }
        kept.push(s);
        if !originals.is_empty() && originals.iter().chain(storages.iter().copied()).all(|o| apart(o, s) == Some(true)) {
            storages.push(s);
        }
    }
    Rule { copies: 1 + kept.len(), storages: 1 + storages.len(), far }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::channel;

    fn job() -> Job {
        Job { tx: channel().0, cancel: Arc::new(AtomicBool::new(false)), progress: Arc::new(core::Progress::default()) }
    }

    fn on(kind: Kind, disk: &str) -> Spot {
        Spot { kind, disks: if disk.is_empty() { vec![] } else { vec![disk.into()] } }
    }

    #[test]
    fn three_copies_two_storages_one_far_away() {
        let pc = [on(Kind::Internal, "a")];
        let r = |b: &[(Spot, bool)]| {
            let r = rule(&pc, b);
            (r.copies, r.storages, r.far)
        };
        assert_eq!(r(&[]), (1, 1, false));
        // on the same drive: a copy, but not on other storage
        assert_eq!(r(&[(on(Kind::Internal, "a"), false)]), (2, 1, false));
        assert_eq!(r(&[(on(Kind::External, "usb"), false)]), (2, 2, false));
        // two folders of one stick are one copy
        assert_eq!(r(&[(on(Kind::External, "usb"), false), (on(Kind::External, "usb"), false)]), (2, 2, false));
        // two folders on the same online/network storage (no disk id) must not double-count as 3 copies
        assert_eq!(r(&[(on(Kind::Online, ""), true), (on(Kind::Online, ""), true)]), (2, 2, true));
        assert_eq!(r(&[(on(Kind::Network, ""), false), (on(Kind::Network, ""), false)]), (2, 2, false));
        assert_eq!(r(&[(on(Kind::External, "usb"), false), (on(Kind::Online, ""), true)]), (3, 3, true));
        assert!(rule(&pc, &[(on(Kind::Internal, "a"), false), (on(Kind::Online, ""), true)]).met());
        assert!(!rule(&pc, &[(on(Kind::External, "usb"), false), (on(Kind::Network, ""), false)]).met(), "nothing is far away");
    }

    #[test]
    fn what_is_not_known_never_counts_as_other_storage() {
        assert_eq!(rule(&[on(Kind::Unknown, "")], &[(on(Kind::External, "usb"), false)]).storages, 1);
        assert_eq!(rule(&[on(Kind::Internal, "a")], &[(on(Kind::Unknown, ""), false)]).storages, 1);
        assert_eq!(rule(&[], &[(on(Kind::External, "usb"), false)]).storages, 1);
        // some of the originals are on the drive the backup is on
        assert_eq!(rule(&[on(Kind::Internal, "a"), on(Kind::External, "usb")], &[(on(Kind::External, "usb"), false)]).storages, 1);
    }

    #[test]
    fn a_copy_brings_the_backups_it_needs_and_is_never_written_over() {
        let t = std::env::temp_dir().join(format!("pb-copies-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let (src, bk, usb) = (t.join("src"), t.join("bk"), t.join("usb"));
        for d in [&src, &bk, &usb] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(src.join("a.txt"), "one").unwrap();
        let make = |name: &str, base: Option<PathBuf>| {
            let out = bk.join(name);
            core::backup(&core::BackupOptions { sources: vec![core::Source { label: "Docs".into(), path: src.clone(), excludes: vec![] }], out: out.clone(), password: None, level: 1, excludes: vec![], apps: None, base }, &job()).unwrap();
            out
        };
        let full = make("pc-1.tar.zst", None);
        fs::write(src.join("b.txt"), "two").unwrap();
        let inc = make("pc-2.tar.zst", Some(full.clone()));
        let to = usb.to_str().unwrap();
        assert!(copy(&inc, None, to, &job()).unwrap().starts_with("2 file(s)"));
        for f in [&full, &inc] {
            assert_eq!(fs::read(f).unwrap(), fs::read(usb.join(f.file_name().unwrap())).unwrap());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(fs::metadata(usb.join(f.file_name().unwrap())).unwrap().permissions().mode() & 0o777, 0o600, "copied archive must be private");
            }
        }
        assert!(copy(&inc, None, to, &job()).unwrap().contains("already has"));
        // the copy can be restored on its own
        core::verify_with(&usb.join("pc-2.tar.zst"), None, &[], &job()).unwrap();
        // a different file with the same name stays as it is
        fs::write(usb.join("pc-2.tar.zst"), "mine").unwrap();
        assert!(format!("{:#}", copy(&inc, None, to, &job()).unwrap_err()).contains("left alone"));
        assert_eq!(fs::read(usb.join("pc-2.tar.zst")).unwrap(), b"mine");
        // an unplugged drive is not created on this one
        let gone = t.join("unplugged/Carryall backups");
        assert!(copy(&inc, None, gone.to_str().unwrap(), &job()).unwrap_err().downcast_ref::<Away>().is_some());
        assert!(!gone.exists());
        assert!(copy(&inc, None, bk.to_str().unwrap(), &job()).is_err());
        // stopping leaves nothing behind
        let (stopped, empty) = (job(), t.join("empty"));
        stopped.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        fs::create_dir(&empty).unwrap();
        assert!(copy(&inc, None, empty.to_str().unwrap(), &stopped).is_err());
        assert_eq!(fs::read_dir(&empty).unwrap().count(), 0);
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn a_place_is_a_full_path_or_an_rclone_name() {
        let full = if cfg!(windows) { "E:\\Backups" } else { "/media/ana/STICK" };
        assert!(valid(full) && is_folder(full) && valid("nas:backups"));
        assert!(!valid("Backups") && !valid("") && !valid(":sftp,host=x:y"));
    }
}
