//! Backups that are in the backup folders but were not made by pressing the button in the app: automatic ones, those
//! made on the command line, and those from before the history was cleared. No password is needed: what an encrypted
//! file does not tell is taken from its name and from the log that automatic backups keep beside it.

use crate::auto::{self, Logged};
use crate::core::{self, BackupRecord};
use crate::settings::{MAX_HISTORY, Settings};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// What a look into the folders found.
#[derive(Default, Debug)]
pub struct Look {
    /// The folders that could be read. Only there does a missing file mean that it is gone.
    pub dirs: Vec<PathBuf>,
    pub records: Vec<BackupRecord>,
    /// Files with the right ending that are not backups, so that they are not read again and again.
    pub not_backups: HashSet<PathBuf>,
}

/// The folders to look in: where the app saves, where the schedules save, and where a listed backup is.
pub fn folders(s: &Settings, scheduled: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    for d in s.out_dir.iter().map(PathBuf::as_path).chain(scheduled.iter().map(PathBuf::as_path)).chain(s.history.iter().filter_map(|h| h.path.parent())) {
        // comparing the parts makes /a/b and /a/b/ one folder
        if !d.as_os_str().is_empty() && !v.iter().any(|x| x == d) {
            v.push(d.components().collect());
        }
    }
    v
}

/// Look into `dirs`. A file in `known` is only looked up in the log; one in `not_backups` is passed over.
pub fn look(dirs: &[PathBuf], known: &HashSet<PathBuf>, not_backups: HashSet<PathBuf>) -> Look {
    let mut l = Look { not_backups, ..Look::default() };
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        l.dirs.push(dir.clone());
        let log = auto::logged(dir);
        for e in rd.flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            let path = dir.join(e.file_name());
            if file.starts_with('.') || !(file.ends_with(".tar.zst") || file.ends_with(".tar.zst.enc")) || l.not_backups.contains(&path) {
                continue;
            }
            let Some(meta) = e.metadata().ok().filter(|m| m.is_file()) else { continue };
            let said = log.iter().rev().find(|x| x.file == file);
            if known.contains(&path) && said.is_none() {
                continue;
            }
            match read(path.clone(), &file, &meta, said, known.contains(&path)) {
                Some(r) => l.records.push(r),
                None => drop(l.not_backups.insert(path)),
            }
        }
    }
    l
}

fn read(path: PathBuf, file: &str, meta: &std::fs::Metadata, said: Option<&Logged>, known: bool) -> Option<BackupRecord> {
    let changed = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let mut r = BackupRecord {
        created_unix: auto::stamp_of(file).unwrap_or(changed),
        files: said.map_or(0, |s| s.files),
        bytes: said.map_or(0, |s| s.bytes),
        archive_bytes: meta.len(),
        encrypted: core::is_encrypted(&path),
        labels: Vec::new(),
        last_verified_unix: said.and_then(|s| s.checked).map(|c| c.0),
        verify_ok: said.and_then(|s| s.checked).map(|c| c.1),
        incremental: said.is_some_and(|s| s.incremental),
        found: true,
        path,
    };
    if !r.encrypted && !known {
        // the file itself knows best (header-only so a multi-GB non-Carryall .tar.zst is never decompressed whole)
        let h = core::read_header_fast(&r.path, None).ok()?;
        r.created_unix = h.created_unix;
        r.files = h.labels.iter().fold(0u64, |acc, l| acc.saturating_add(l.files));
        r.bytes = h.labels.iter().fold(0u64, |acc, l| acc.saturating_add(l.bytes));
        r.incremental = !h.parents.is_empty();
        r.labels = h.labels.into_iter().map(|l| l.name).collect();
    }
    Some(r)
}

/// Bring the history up to date with what was found. True when something changed.
pub fn merge(s: &mut Settings, l: &Look) -> bool {
    let before = (s.history.clone(), s.forgotten.clone());
    // an automatic clean-up removes old automatic backups all the time: that is no reason for a warning
    let gone = |p: &Path| p.parent().is_some_and(|d| l.dirs.iter().any(|x| x == d)) && !p.exists();
    s.history.retain(|h| !(h.automatic() && gone(&h.path)));
    s.forgotten.retain(|p| !gone(p));
    for r in &l.records {
        if let Some(h) = s.history.iter_mut().find(|h| h.path == r.path) {
            // the newest check counts, whoever made it
            if r.last_verified_unix > h.last_verified_unix {
                (h.last_verified_unix, h.verify_ok) = (r.last_verified_unix, r.verify_ok);
            }
        } else if !s.forgotten.contains(&r.path) {
            s.history.push(r.clone());
        }
    }
    s.history.sort_by_key(|h| std::cmp::Reverse(h.created_unix));
    s.history.truncate(MAX_HISTORY);
    before != (s.history.clone(), s.forgotten.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{BackupOptions, Job, Progress, Source};
    use std::fs;
    use std::sync::Arc;

    fn job() -> Job {
        Job { tx: std::sync::mpsc::channel().0, cancel: Arc::default(), progress: Arc::new(Progress::default()) }
    }

    fn all(s: &Settings) -> Look {
        look(&folders(s, &[]), &s.history.iter().map(|h| h.path.clone()).collect(), HashSet::new())
    }

    #[test]
    fn automatic_and_other_backups_are_listed_with_what_is_known_about_them() {
        let root = std::env::temp_dir().join(format!("pb-found-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (src, dir) = (root.join("Docs"), root.join("Backups"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dir).unwrap();
        for i in 0..1200 {
            fs::write(src.join(format!("{i}.txt")), vec![b'x'; 100]).unwrap();
        }
        let pw = || Some("a-good-password".to_string());
        let o = crate::auto::AutoOptions { dir: dir.clone(), name: "pc".into(), dirs: vec![src.clone()], incremental: true, full_every: 7, level: 1, excludes: vec![], apps: false, keep: 0, verify_days: 7, copy_to: vec![], low_space: 0 };
        let first = crate::auto::run(&o, pw(), &job()).unwrap().record.unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        fs::write(src.join("new.txt"), b"new").unwrap();
        let second = crate::auto::run(&o, pw(), &job()).unwrap().record.unwrap();
        // made on the command line, not encrypted
        let plain = dir.join("my own.tar.zst");
        core::backup(&BackupOptions { sources: vec![Source { label: "Docs".into(), path: src.clone(), excludes: vec![] }], out: plain.clone(), password: None, level: 1, excludes: vec![], apps: None, base: None }, &job()).unwrap();
        // not ours
        fs::write(dir.join("linux-6.1.tar.zst"), b"something else entirely").unwrap();
        fs::write(dir.join("notes.txt"), b"x").unwrap();

        let mut s = Settings { out_dir: Some(dir.clone()), ..Settings::default() };
        let l = all(&s);
        assert_eq!(l.not_backups.len(), 1, "{:?}", l.not_backups);
        assert!(merge(&mut s, &l));
        assert_eq!(s.history.len(), 3, "{:#?}", s.history);
        let get = |s: &Settings, p: &Path| s.history.iter().find(|h| h.path == p).cloned().unwrap();
        for (made, incremental) in [(&first, false), (&second, true)] {
            let h = get(&s, &made.path);
            // the log rounds the size, and it reads the same afterwards
            assert_eq!((h.files, core::human(h.bytes), h.archive_bytes), (made.files, core::human(made.bytes), made.archive_bytes));
            assert!(h.encrypted && h.found && h.automatic() && h.incremental == incremental && made.incremental == incremental, "{h:?}");
            assert!(h.created_unix.abs_diff(made.created_unix) <= 2);
        }
        assert_eq!((get(&s, &first.path).verify_ok, get(&s, &second.path).verify_ok), (Some(true), None), "only the first was checked");
        let h = get(&s, &plain);
        assert_eq!((h.files, h.labels, h.encrypted, h.path.is_file()), (1201, vec!["Docs".to_string()], false, true));
        assert!(!get(&s, &plain).automatic());

        // nothing new: nothing to save
        let l = all(&s);
        assert!(!merge(&mut s, &l));

        // taken off the list stays off the list, until it is asked for again
        s.forget(&first.path);
        let l = all(&s);
        assert!(!merge(&mut s, &l) && s.history.len() == 2 && first.path.is_file());
        s.forgotten.clear();
        let l = all(&s);
        assert!(merge(&mut s, &l) && s.history.len() == 3);

        // cleaned up by itself: gone from the list. One that was made by hand is reported as missing instead
        fs::remove_file(&second.path).unwrap();
        fs::remove_file(&plain).unwrap();
        let l = all(&s);
        assert!(merge(&mut s, &l));
        assert_eq!(s.history.iter().map(|h| &h.path).collect::<Vec<_>>(), [&plain, &first.path]);

        // a drive that is not there says nothing about its backups
        fs::rename(&dir, root.join("elsewhere")).unwrap();
        let l = all(&s);
        assert!(!merge(&mut s, &l) && s.history.len() == 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn every_backup_folder_is_looked_in_once() {
        let rec = |p: &str| BackupRecord { path: p.into(), created_unix: 0, files: 0, bytes: 0, archive_bytes: 0, encrypted: false, labels: vec![], last_verified_unix: None, verify_ok: None, incremental: false, found: false };
        let s = Settings { out_dir: Some("/a/b".into()), history: vec![rec("/a/b/x.tar.zst"), rec("/old/y.tar.zst")], ..Settings::default() };
        assert_eq!(folders(&s, &["/a/b/".into(), "/s".into()]), [PathBuf::from("/a/b"), "/s".into(), "/old".into()]);
    }
}
