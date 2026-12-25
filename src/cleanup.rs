//! Removing old backups, only when asked to, and never one that a kept backup needs.
//!
//! A full backup and the incremental ones built on it form a set. Sets are kept or removed whole.

use crate::core;
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Old {
    pub path: PathBuf,
    pub bytes: u64,
    pub created_unix: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// In the order they are deleted: a backup always goes before the ones it builds on.
    pub delete: Vec<Old>,
    pub kept_files: usize,
    pub kept_sets: usize,
}

impl Plan {
    pub fn bytes(&self) -> u64 {
        self.delete.iter().map(|o| o.bytes).sum()
    }
}

/// `<name>-20261220T174200Z.tar.zst[.enc]` (automatic) or `<name>-20261220-174200.tar.zst[.enc]` (made in the app).
fn belongs(file: &str, name: &str) -> bool {
    let Some(stem) = file.strip_suffix(".enc").unwrap_or(file).strip_suffix(".tar.zst") else { return false };
    let Some(stamp) = stem.strip_prefix(name).and_then(|r| r.strip_prefix('-')) else { return false };
    crate::auto::parse_stamp(stamp).is_some() || (stamp.len() == 15 && stamp.as_bytes()[8] == b'-' && stamp.bytes().enumerate().all(|(i, b)| i == 8 || b.is_ascii_digit()))
}

/// The name of a backup file without its time stamp, or None for a file that is not named like one.
fn name_of(file: &str) -> Option<&str> {
    let stem = file.strip_suffix(".enc").unwrap_or(file).strip_suffix(".tar.zst")?;
    // the stamp is 16 characters (automatic) or 15 (made in the app), after a dash
    [17, 16].iter().find_map(|len| stem.len().checked_sub(*len).and_then(|at| stem.get(..at)).filter(|name| !name.is_empty() && belongs(file, name)))
}

/// Named like a backup made by a schedule or in the app, finished or still being written.
pub fn is_backup(file: &str) -> bool {
    name_of(file.strip_suffix(".partial").unwrap_or(file)).is_some()
}

/// The names backups in `dir` have, without the time stamp, and how many files each one has.
pub fn names(dir: &Path) -> Vec<(String, usize)> {
    let mut n: std::collections::BTreeMap<String, usize> = Default::default();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = e.file_name().to_string_lossy().into_owned();
        if let Some(name) = name_of(&file) {
            *n.entry(name.to_string()).or_default() += 1;
        }
    }
    n.into_iter().collect()
}

/// Decide what can go so that the newest `keep` sets called `name` stay. Anything that cannot be understood means no.
pub fn plan(dir: &Path, name: &str, keep: usize, password: Option<&str>) -> Result<Plan> {
    if keep == 0 {
        bail!("At least one set of backups must be kept.");
    }
    struct Found {
        old: Old,
        ours: bool,
        id: String,
        parents: Vec<String>,
        /// The folders in it, and how many files each one had.
        folders: Vec<(String, u64)>,
    }
    let mut found: Vec<Found> = Vec::new();
    let mut unreadable_foreign = false;
    for e in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let e = e?;
        let file = e.file_name().to_string_lossy().into_owned();
        if !e.file_type()?.is_file() || !(file.ends_with(".tar.zst") || file.ends_with(".tar.zst.enc")) {
            continue;
        }
        let (path, ours) = (e.path(), belongs(&file, name));
        match core::read_header(&path, password) {
            Ok(h) => found.push(Found { old: Old { bytes: e.metadata()?.len(), created_unix: h.created_unix, path }, ours, id: h.id, folders: h.labels.into_iter().map(|l| (l.name, l.files)).collect(), parents: h.parents.into_iter().map(|p| p.id).collect() }),
            Err(e) if ours => bail!("{file} could not be read, so it is not known which backups it needs. Nothing was deleted. ({e:#})"),
            Err(_) => unreadable_foreign |= core::is_encrypted(&path),
        }
    }
    // An encrypted backup could build on an unencrypted one before version 0.1.4, and this one cannot be asked.
    if unreadable_foreign && found.iter().any(|f| f.ours && !core::is_encrypted(&f.old.path)) {
        bail!("There is another backup in this folder that could not be read, and it may need one of these. Nothing was deleted.");
    }
    // join everything that is linked through "needs" into one set
    let ids: HashMap<&str, usize> = found.iter().enumerate().filter(|(_, f)| !f.id.is_empty()).map(|(i, f)| (f.id.as_str(), i)).collect();
    let mut set: Vec<usize> = (0..found.len()).collect();
    fn root(set: &mut [usize], mut i: usize) -> usize {
        while set[i] != i {
            set[i] = set[set[i]];
            i = set[i];
        }
        i
    }
    for (i, f) in found.iter().enumerate() {
        for p in &f.parents {
            if let Some(&j) = ids.get(p.as_str()) {
                let (a, b) = (root(&mut set, i), root(&mut set, j));
                set[a] = b;
            }
        }
    }
    struct Group {
        newest: u64,
        foreign: bool,
        whole: bool,
        files: Vec<usize>,
    }
    let mut groups: HashMap<usize, Group> = HashMap::new();
    for (i, f) in found.iter().enumerate() {
        let g = groups.entry(root(&mut set, i)).or_insert(Group { newest: 0, foreign: false, whole: true, files: Vec::new() });
        g.newest = g.newest.max(f.old.created_unix);
        g.foreign |= !f.ours;
        g.whole &= f.parents.iter().all(|p| ids.contains_key(p.as_str()));
        g.files.push(i);
    }
    let mut groups: Vec<Group> = groups.into_values().filter(|g| g.files.iter().any(|&i| found[i].ours)).collect();
    groups.sort_by_key(|g| std::cmp::Reverse(g.newest));
    // A folder that is empty in the newest backup may be on a drive that is not connected. Then the newest set that
    // still has its files can be the only copy, and it stays however many sets there are.
    let newest = found.iter().filter(|f| f.ours).max_by_key(|f| f.old.created_unix);
    let has = |g: &Group, folder: &str| g.whole && g.files.iter().any(|&i| found[i].folders.iter().any(|(n, files)| n == folder && *files > 0));
    let last_with_files: Vec<usize> = newest.iter().flat_map(|f| &f.folders).filter(|(_, files)| *files == 0).filter_map(|(n, _)| groups.iter().position(|g| has(g, n))).collect();
    let mut p = Plan::default();
    let mut whole = 0;
    for (at, g) in groups.into_iter().enumerate() {
        // a set with a missing part cannot be restored, so it does not count as one of the kept ones
        if whole < keep || g.foreign || last_with_files.contains(&at) {
            whole += usize::from(g.whole);
            p.kept_sets += 1;
            p.kept_files += g.files.len();
        } else {
            p.delete.extend(g.files.iter().map(|&i| found[i].old.clone()));
        }
    }
    let depth: HashMap<&Path, usize> = found.iter().map(|f| (f.old.path.as_path(), f.parents.len())).collect();
    p.delete.sort_by_key(|o| (std::cmp::Reverse(depth.get(o.path.as_path()).copied().unwrap_or(0)), std::cmp::Reverse(o.created_unix)));
    Ok(p)
}

/// Delete what `plan` found. Stops at the first file that cannot be deleted, so nothing is left without its base.
pub fn run(p: &Plan) -> Result<u64> {
    for o in &p.delete {
        std::fs::remove_file(&o.path).with_context(|| format!("deleting {}", o.path.display()))?;
    }
    Ok(p.bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{BackupOptions, Job, Progress, Source, backup};
    use std::fs;
    use std::sync::Arc;

    #[test]
    fn the_last_files_of_a_folder_that_became_empty_are_kept() {
        let root = std::env::temp_dir().join(format!("pb-clean-empty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (src, out) = (root.join("Docs"), root.join("out"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&out).unwrap();
        let day = |n: u32| out.join(format!("pc-202601{n:02}T000000Z.tar.zst"));
        for n in 1..=4 {
            // the drive is connected on the first two days
            if n <= 2 { fs::write(src.join("a"), format!("{n}")).unwrap() } else { let _ = fs::remove_file(src.join("a")); }
            make(&src, &day(n), None, None);
        }
        let gone: Vec<_> = plan(&out, "pc", 1, None).unwrap().delete.into_iter().map(|o| o.path).collect();
        assert_eq!(gone.len(), 2, "{gone:?}");
        assert!(gone.contains(&day(1)) && gone.contains(&day(3)));
        assert!(is_backup("pc-20260101T000000Z.tar.zst.enc.partial") && is_backup("My PC-20260101-000000.tar.zst") && !is_backup("photos.tar.zst"));
        let _ = fs::remove_dir_all(&root);
    }

    fn make(src: &Path, out: &Path, pw: Option<&str>, base: Option<&Path>) {
        let job = Job { tx: std::sync::mpsc::channel().0, cancel: Arc::default(), progress: Arc::new(Progress::default()) };
        let o = BackupOptions { sources: vec![Source { label: "Docs".into(), path: src.into(), excludes: vec![] }], out: out.into(), password: pw.map(String::from), level: 1, excludes: vec![], apps: None, base: base.map(PathBuf::from) };
        backup(&o, &job).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1010)); // creation times have a resolution of one second
    }

    #[test]
    fn whole_sets_go_and_nothing_that_is_needed() {
        let root = std::env::temp_dir().join(format!("pb-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (src, dir) = (root.join("Docs"), root.join("bk"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(src.join("a"), b"1").unwrap();
        let f = |n: u32| dir.join(format!("pc-2026010{n}T000000Z.tar.zst"));
        make(&src, &f(1), None, None);
        fs::write(src.join("b"), b"2").unwrap();
        make(&src, &f(2), None, Some(&f(1)));
        make(&src, &f(3), None, None);
        make(&src, &dir.join("pc-20260104-000000.tar.zst"), None, None);
        fs::write(dir.join("pc-notes.tar.zst"), b"not a backup").unwrap();
        fs::write(dir.join("holiday.zip"), b"x").unwrap();

        let names = |p: &Plan| p.delete.iter().map(|o| o.path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(super::names(&dir), [("pc".to_string(), 4)]);
        assert!(plan(&dir, "pc", 0, None).is_err());
        assert!(plan(&dir, "pc", 3, None).unwrap().delete.is_empty());
        let p = plan(&dir, "pc", 2, None).unwrap();
        assert_eq!(names(&p), ["pc-20260102T000000Z.tar.zst", "pc-20260101T000000Z.tar.zst"], "the newer one goes first");
        assert_eq!((p.kept_sets, p.kept_files), (2, 2));
        assert_eq!(names(&plan(&dir, "pc", 1, None).unwrap()).len(), 3);
        assert!(plan(&dir, "other", 1, None).unwrap().delete.is_empty());

        // a backup with another name that builds on ours protects the whole set
        fs::write(src.join("c"), b"3").unwrap();
        let other = dir.join("mine.tar.zst");
        make(&src, &other, None, Some(&f(2)));
        let p = plan(&dir, "pc", 1, None).unwrap();
        assert!(!names(&p).iter().any(|n| n.contains("0101") || n.contains("0102")), "{:?}", names(&p));
        fs::remove_file(&other).unwrap();

        // the newest set has lost its base: it cannot be restored, so an older whole one stays too
        fs::write(src.join("d"), b"4").unwrap();
        make(&src, &f(5), None, Some(&f(3)));
        let away = root.join("away");
        fs::rename(f(3), &away).unwrap();
        let p = plan(&dir, "pc", 1, None).unwrap();
        assert!(!names(&p).iter().any(|n| n.contains("0104") || n.contains("0105")), "{:?}", names(&p));
        fs::rename(&away, f(3)).unwrap();

        // one of ours that cannot be read stops everything
        fs::write(f(9), b"PBENC1 damaged").unwrap();
        assert!(plan(&dir, "pc", 1, None).unwrap_err().to_string().contains("Nothing was deleted"));
        fs::remove_file(f(9)).unwrap();

        // so does an encrypted stranger next to unencrypted backups
        make(&src, &dir.join("other-20260101T000000Z.tar.zst.enc"), Some("another-password"), None);
        assert!(plan(&dir, "pc", 1, None).is_err());
        fs::remove_file(dir.join("other-20260101T000000Z.tar.zst.enc")).unwrap();

        let p = plan(&dir, "pc", 1, None).unwrap();
        assert!(run(&p).unwrap() > 0);
        assert!(f(3).exists() && f(5).exists() && !f(1).exists() && !f(2).exists());
        assert!(dir.join("pc-notes.tar.zst").exists() && dir.join("holiday.zip").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
