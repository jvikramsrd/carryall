//! Screenshot mode: `CARRYALL_SCREENSHOTS=<dir> carryall` stages each page
//! with made-up sample data, saves a PNG of the real window, then exits.
//! Settings are neither read from nor written to disk in this mode.

use super::{App, Kind, Page, Running};
use crate::apps::{InstalledApp, Inventory};
use crate::core::{BackupRecord, Header, LabelInfo, Msg, ParentRef, ParentStatus, Progress, now_unix};
use crate::settings::{SavedSource, ThemePref};
use eframe::egui::{self, Context};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

const STAGES: [&str; 16] = ["01-home", "02-backup", "03-progress", "04-restore", "05-apps", "06-apps-install", "07-history", "08-settings", "09-home-dark", "10-restore-incremental", "11-restore-files", "12-restore-preview", "13-clean-up", "14-safe-copies", "15-licences", "16-welcome"];

pub struct Demo {
    dir: PathBuf,
    stage: usize,
    frames: u32,
    pending: Arc<AtomicBool>,
    keep: Option<Sender<Msg>>,
}

impl Demo {
    /// The picture of the first start, which has no page of its own.
    pub fn welcome(&self) -> bool {
        self.stage >= 15 // the counter moves on just before the picture is taken
    }

    pub fn from_env() -> Option<Demo> {
        std::env::var_os("CARRYALL_SCREENSHOTS").map(|d| Demo { dir: PathBuf::from(d), stage: 0, frames: 0, pending: Arc::new(AtomicBool::new(false)), keep: None })
    }
}

fn app(name: &str) -> InstalledApp {
    InstalledApp { name: name.into(), id: name.into(), version: String::new(), source: "registry".into(), manual: true }
}

impl App {
    fn demo_stage(&mut self, ctx: &Context, stage: usize) {
        let home = dirs::home_dir().unwrap_or_default();
        let now = now_unix();
        self.result = None;
        self.running = None;
        self.licenses_open = stage == 14;
        self.restore = super::restore::State::new(&self.settings);
        // Pages with more to show get a taller window so nothing important is below the fold.
        let mut size = egui::vec2(1100.0, match stage { 0 | 8 => 960.0, 1 => 1560.0, 13 => 1180.0, 3 => 1320.0, 4 | 5 => 980.0, 7 => 1760.0, 9 => 1100.0, 10 => 1000.0, 12 => 900.0, _ => 740.0 });
        // CARRYALL_SCREENSHOT_SIZE=640x800 renders every screen at another size, to check narrow (tiled) windows.
        if let Some((w, h)) = std::env::var("CARRYALL_SCREENSHOT_SIZE").ok().and_then(|v| v.split_once('x').map(|(w, h)| (w.to_string(), h.to_string())))
            && let (Ok(w), Ok(h)) = (w.trim().parse::<f32>(), h.trim().parse::<f32>()) {
                size = egui::vec2(w.clamp(300.0, 4000.0), h.clamp(300.0, 4000.0));
            }
        // CARRYALL_SCREENSHOT_TEXT=145 renders every screen with larger text, as chosen in Settings.
        if let Some(t) = std::env::var("CARRYALL_SCREENSHOT_TEXT").ok().and_then(|v| v.trim().parse().ok()) {
            self.settings.text_scale = t;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        // CARRYALL_SCREENSHOT_THEME=dark renders every screen in the dark theme (to check it); by default only one is.
        let all_dark = std::env::var("CARRYALL_SCREENSHOT_THEME").is_ok_and(|v| v.eq_ignore_ascii_case("dark"));
        self.settings.theme = if stage == 8 || all_dark { ThemePref::Dark } else { ThemePref::Light };
        let rec = |days: u64, files: u64, bytes: u64, enc: bool, verify: Option<bool>, labels: &[&str]| BackupRecord {
            path: home.join("Backups").join(format!("backup-laptop-{}.tar.zst{}", 20261220 - days, if enc { ".enc" } else { "" })),
            created_unix: now - days * 86400 - 5400,
            files,
            bytes,
            archive_bytes: bytes * 55 / 100,
            encrypted: enc,
            labels: labels.iter().map(|s| s.to_string()).collect(),
            last_verified_unix: verify.map(|_| now),
            verify_ok: verify,
            incremental: false,
            found: false,
        };
        let newest_incremental = |mut r: BackupRecord| {
            r.incremental = true;
            r.archive_bytes = r.bytes / 40;
            r
        };
        let docs = ["Documents", "Pictures", "Music", "Videos", "Desktop", "Downloads"];
        self.settings.history = vec![
            newest_incremental(rec(0, 4_321, 3_650_000_000, true, Some(true), &docs[..4])),
            BackupRecord {
                path: home.join("Backups").join("carryall-20261221T203000Z.tar.zst.enc"),
                archive_bytes: 112_000_000,
                incremental: true,
                found: true,
                ..rec(1, 4_307, 3_640_000_000, true, None, &[])
            },
            rec(6, 4_198, 3_540_000_000, true, Some(true), &docs[..4]),
            rec(21, 3_902, 3_210_000_000, false, None, &docs[..3]),
        ];
        self.settings.out_dir = Some(home.join("Backups"));
        self.settings.sources = [("Documents", 1_284u64, 1_240_000_000u64), ("Pictures", 2_410, 1_980_000_000), ("Music", 312, 410_000_000), ("Videos", 41, 20_000_000)]
            .iter()
            .map(|(n, _, _)| SavedSource { label: n.to_string(), path: home.join(n), on: true, custom: false, excludes: Vec::new() })
            .collect();
        for (label, dir) in [("Keys - SSH", ".ssh"), ("Keys - Claude", ".claude")] {
            self.settings.sources.push(SavedSource { label: label.into(), path: home.join(dir), on: false, custom: false, excludes: Vec::new() });
        }
        for (n, f, b) in [("Documents", 1_284u64, 1_240_000_000u64), ("Pictures", 2_410, 1_980_000_000), ("Music", 312, 410_000_000), ("Videos", 41, 20_000_000)] {
            self.backup.demo_set(home.join(n), f, b);
        }
        self.backup.demo_app_settings(&home);
        self.backup.demo_free(home.join("Backups"), crate::space::Room { free: 412_000_000_000, total: 1_000_000_000_000 });
        {
            use crate::copies::CopyPlace;
            use crate::drives::{Kind as On, Place, Spot};
            let spot = |kind, disk: &str| Spot { kind, disks: if disk.is_empty() { vec![] } else { vec![disk.into()] } };
            let place = |name: &str, path: PathBuf, spot: Spot, gb: u64| Place { path, name: name.into(), spot, free: Some(gb * 1_000_000_000), problem: None, note: None };
            let usb = PathBuf::from("/run/media/alex/Blue USB drive");
            self.settings.copies = vec![CopyPlace { to: usb.join(crate::drives::FOLDER).display().to_string(), name: "Blue USB drive".into(), far: false, spot: spot(On::External, "usb"), last: "x".into(), last_unix: now - 7200 }];
            self.copies.demo(super::copies_page::Found {
                places: vec![place("This computer", home.clone(), spot(On::Internal, "a"), 412), place("Blue USB drive", usb, spot(On::External, "usb"), 187), place("Google Drive", home.join("Google Drive"), spot(On::Online, ""), 11), place("photos on nas", PathBuf::from("/mnt/nas"), spot(On::Network, ""), 2_900)],
                originals: vec![spot(On::Internal, "a")],
                newest: Some((home.join("Backups/x.tar.zst.enc"), now)),
                main: Some(spot(On::Internal, "a")),
                copies: vec![(true, true)],
                ..Default::default()
            });
        }
        match stage {
            0 | 8 => self.go(ctx, Page::Home),
            13 => self.go(ctx, Page::Copies),
            1 => {
                self.backup.set_sample_password("correct-horse-battery");
                self.go(ctx, Page::Backup);
            }
            2 => {
                self.go(ctx, Page::Backup);
                let (tx, rx) = channel();
                if let Some(d) = &mut self.demo {
                    d.keep = Some(tx);
                }
                let progress = Arc::new(Progress::default());
                progress.set_totals(4_321, 3_650_000_000);
                progress.bytes_done.store(1_480_000_000, Ordering::Relaxed);
                progress.files_done.store(1_803, Ordering::Relaxed);
                progress.set_phase(crate::core::Phase::Archiving);
                progress.set_item("Pictures/2024/Holiday/IMG_2041.jpg");
                self.running = Some(Running {
                    kind: Kind::Backup,
                    title: "Backing up your files".into(),
                    rx,
                    cancel: Arc::new(AtomicBool::new(false)),
                    progress,
                    start: Instant::now() - Duration::from_secs(41),
                    log: vec![],
                    speed: 36_000_000.0,
                    last: (Instant::now(), 1_480_000_000),
                    archive: None,
                });
            }
            3 => {
                let labels: Vec<LabelInfo> = [("Documents", 1_284u64, 1_240_000_000u64), ("Pictures", 2_410, 1_980_000_000), ("Music", 312, 410_000_000), ("Videos", 41, 20_000_000)]
                    .iter()
                    .map(|(n, f, b)| LabelInfo { name: n.to_string(), files: *f, bytes: *b })
                    .collect();
                let header = Header { version: 2, created_unix: now - 5400, source_os: if cfg!(windows) { "linux".into() } else { "windows".into() }, hostname: "work-laptop".into(), user: "alex".into(), files: 4_047, bytes: 3_650_000_000, labels, has_apps: true, ..Default::default() };
                self.restore.demo_load(PathBuf::from(&home).join("Backups").join("backup-work-laptop-20261220.tar.zst.enc"), header);
                self.go(ctx, Page::Restore);
            }
            4 | 5 => {
                let names = [
                    "Mozilla Firefox (x64 en-US)", "Microsoft 365 - en-us", "VLC media player", "Notepad++ (64-bit x64)", "7-Zip 24.08 (x64)", "Discord", "Steam", "Visual Studio Code", "Git", "Python 3.12.4 (64-bit)", "WinRAR 7.01 (64-bit)", "Adobe Photoshop 2024", "Spotify", "OBS Studio",
                    "Mozilla Thunderbird", "qBittorrent", "Microsoft Edge", "Zoom Workplace", "Slack", "Telegram Desktop", "Blender 4.2", "Docker Desktop", "Contoso Inventory Tool", "Acme Notes Pro",
                ];
                let inv = Inventory { os: "windows".into(), distro: "Windows 11".into(), hostname: "DESKTOP-LAPTOP".into(), created_unix: now, apps: names.iter().map(|n| app(n)).collect(), ..Default::default() };
                // Stage 4: the list on its own (install is optional and closed). Stage 5: the optional install plan, opened.
                self.apps.demo_load(ctx, inv, "dnf", stage == 5);
                self.apps.demo_mark_available();
                self.go(ctx, Page::Apps);
            }
            6 => self.go(ctx, Page::History),
            10 | 11 => {
                let files = [("Documents/Budget 2026.xlsx", 48_200u64), ("Documents/Letters/Landlord.docx", 22_100), ("Documents/Letters/Bank.docx", 19_400), ("Documents/Thesis/Chapter 1.docx", 310_000), ("Documents/Thesis/Chapter 2.docx", 284_000), ("Documents/Thesis/Figures/plot.png", 1_840_000), ("Documents/Passport scan.pdf", 2_300_000), ("Documents/Recipes.txt", 8_100), ("Pictures/Holiday/IMG_2041.jpg", 4_100_000)];
                let entries: Vec<crate::core::Entry> = files.iter().map(|(p, s)| crate::core::Entry { path: p.to_string(), size: *s, sha256: String::new(), mtime: None, mtime_nsec: None, stored_in: None }).collect();
                let m = crate::core::Manifest { version: 2, created_unix: now, source_os: "windows".into(), hostname: "work-laptop".into(), user: "alex".into(), entries };
                self.demo_stage(ctx, 3);
                self.restore.demo_files(&m);
                if stage == 11 {
                    let docs = home.join("Documents");
                    use crate::core::Change;
                    self.restore.demo_preview(crate::core::Preview {
                        files: 4_047,
                        bytes: 3_650_000_000,
                        new: 3_912,
                        replace: 3,
                        same: 131,
                        beside: 1,
                        touched: vec![(Change::Replace, docs.join("Budget 2026.xlsx")), (Change::Replace, docs.join("Thesis/Chapter 2.docx")), (Change::Replace, docs.join("Recipes.txt")), (Change::Beside, docs.join("notes.txt"))],
                        ..Default::default()
                    });
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            }
            12 => {
                let old = |n: u64, mb: u64| crate::cleanup::Old { path: home.join("Backups").join(format!("backup-laptop-202609{n:02}-180000.tar.zst.enc")), bytes: mb * 1_000_000, created_unix: now };
                self.history.demo(crate::cleanup::Plan { delete: vec![old(21, 41), old(14, 38), old(7, 1_730)], kept_files: 6, kept_sets: 5 });
                self.go(ctx, Page::History);
            }
            9 => {
                let labels: Vec<LabelInfo> = [("Documents", 1_284u64, 1_240_000_000u64), ("Pictures", 2_410, 1_980_000_000)].iter().map(|(n, f, b)| LabelInfo { name: n.to_string(), files: *f, bytes: *b }).collect();
                let parent = |i: u64, name: &str| ParentRef { id: format!("{i:032x}"), name: name.into(), created_unix: now - i * 86400 };
                let parents = vec![parent(2, "backup-laptop-20261218.tar.zst.enc"), parent(1, "backup-laptop-20261219.tar.zst.enc")];
                let header = Header { version: 3, created_unix: now - 5400, source_os: if cfg!(windows) { "windows".into() } else { "linux".into() }, hostname: "laptop".into(), user: "alex".into(), files: 3_694, bytes: 3_220_000_000, labels, has_apps: true, stored_files: 37, stored_bytes: 18_400_000, depth: 2, parents: parents.clone(), ..Default::default() };
                self.restore.demo_load(PathBuf::from(&home).join("Backups").join("backup-laptop-20261220.tar.zst.enc"), header);
                self.restore.pick.chain = Some(Ok(parents.into_iter().map(|p| ParentStatus { found: Some(home.join("Backups").join(&p.name)), parent: p }).collect()));
                self.go(ctx, Page::Restore);
            }
            _ => {
                self.settings_state.demo_open_schedule();
                self.go(ctx, Page::Settings)
            }
        }
        self.page_since = -10.0; // skip the fade-in
    }

    pub(super) fn demo_tick(&mut self, ctx: &Context) {
        let Some(d) = &mut self.demo else { return };
        if d.pending.load(Ordering::Relaxed) {
            ctx.request_repaint();
            return; // waiting for the screenshot callback
        }
        if d.frames == 0 {
            let st = d.stage;
            if st >= STAGES.len() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            self.demo_stage(ctx, st);
        }
        let Some(d) = &mut self.demo else { return };
        d.frames += 1;
        ctx.request_repaint();
        if d.frames == 45 {
            let path = d.dir.join(format!("{}.png", STAGES[d.stage]));
            let pending = d.pending.clone();
            pending.store(true, Ordering::Relaxed);
            let c = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let [w, h] = img.resolution();
                let _ = image::save_buffer(&path, img.as_raw(), w as u32, h as u32, image::ExtendedColorType::Rgba8);
                pending.store(false, Ordering::Relaxed);
                c.request_repaint();
            })));
            d.stage += 1;
            d.frames = 0;
        }
    }
}

/// Headless-ish end-to-end check of the GUI's job plumbing:
/// `CARRYALL_SELFTEST=<workdir> carryall` makes an encrypted backup of a
/// sample folder, verifies it, restores it, compares every byte, then exits 0 (or 1).
pub struct SelfTest {
    dir: PathBuf,
    step: u32,
    started: Instant,
    /// `CARRYALL_SELFTEST_SCHEDULE=1`: afterwards also set up and remove a real schedule through the Settings page
    /// (it exists for a few seconds, under a name of its own).
    schedule: bool,
}

const SELFTEST_SCHEDULE: &str = "carryallselftest";

const SELFTEST_PW: &str = "selftest-password-123";

impl SelfTest {
    pub fn from_env() -> Option<SelfTest> {
        std::env::var_os("CARRYALL_SELFTEST").map(|d| SelfTest { dir: PathBuf::from(d), step: 0, started: Instant::now(), schedule: std::env::var_os("CARRYALL_SELFTEST_SCHEDULE").is_some() })
    }

    pub fn schedule(&self) -> bool {
        self.schedule
    }
}

/// Do not leave the self-test's schedule behind when something went wrong.
fn remove_selftest_schedule() {
    let _ = crate::schedule::detect_backend().and_then(|b| crate::schedule::remove(SELFTEST_SCHEDULE, b));
}

fn fail(msg: &str) -> ! {
    eprintln!("SELFTEST FAILED: {msg}");
    std::process::exit(1)
}

impl App {
    pub(super) fn selftest_tick(&mut self, ctx: &Context) {
        let Some(t) = &mut self.selftest else { return };
        ctx.request_repaint_after(Duration::from_millis(50));
        if t.started.elapsed() > Duration::from_secs(600) {
            fail("timed out");
        }
        if self.running.is_some() {
            return;
        }
        let (src, out, restored) = (t.dir.join("src"), t.dir.join("out"), t.dir.join("restored"));
        match t.step {
            0 => {
                let docs = src.join("Docs");
                std::fs::create_dir_all(docs.join("nested")).unwrap_or_else(|e| fail(&e.to_string()));
                for i in 0..40u32 {
                    let data: Vec<u8> = (0..(i * 7919 + 100)).map(|n| (n.wrapping_mul(31) ^ i) as u8).collect();
                    std::fs::write(docs.join(if i % 2 == 0 { format!("f{i}.bin") } else { format!("nested/f{i}.bin") }), data).unwrap_or_else(|e| fail(&e.to_string()));
                }
                self.settings.sources = vec![SavedSource { label: "Docs".into(), path: docs, on: true, custom: true, excludes: Vec::new() }];
                self.settings.out_dir = Some(out);
                // a second place, as if a USB drive were connected, and one that is not
                let usb = t.dir.join("usb");
                std::fs::create_dir_all(&usb).unwrap_or_else(|e| fail(&e.to_string()));
                self.settings.copies = [("USB", usb), ("Unplugged", t.dir.join("unplugged/copies"))].map(|(n, p)| crate::copies::CopyPlace { to: p.to_string_lossy().into_owned(), name: n.into(), ..Default::default() }).into();
                self.settings.include_apps = true;
                self.backup.set_sample_password(SELFTEST_PW);
                t.step = 1;
                println!("selftest: starting backup");
                self.start_backup(ctx);
            }
            1 => {
                match &self.result {
                    Some(r) if r.ok => println!("selftest: backup ok: {}", r.message),
                    Some(r) => fail(&format!("backup failed: {}", r.message)),
                    None => fail("no result after backup"),
                }
                let Some(rec) = self.settings.history.first().cloned() else { fail("backup not recorded in history") };
                if !rec.path.is_file() || !rec.encrypted {
                    fail("archive missing or not encrypted");
                }
                let copy = t.dir.join("usb").join(rec.path.file_name().unwrap_or_default());
                if std::fs::read(&copy).ok() != std::fs::read(&rec.path).ok() || self.settings.copies[0].last_unix == 0 {
                    fail("the second place has no copy of the backup");
                }
                if t.dir.join("unplugged").exists() || self.settings.copies[1].last_unix != 0 {
                    fail("a drive that is not connected was written to");
                }
                if crate::core::read_apps(&rec.path, Some(SELFTEST_PW)).ok().flatten().is_none() {
                    fail("app list missing from archive");
                }
                t.step = 2;
                self.start_verify(ctx, rec.path, Some(SELFTEST_PW.into()), Vec::new());
            }
            2 => {
                match &self.result {
                    Some(r) if r.ok => println!("selftest: verify ok: {}", r.message),
                    Some(r) => fail(&format!("verify failed: {}", r.message)),
                    None => fail("no result after verify"),
                }
                if self.settings.history[0].verify_ok != Some(true) {
                    fail("verify result not recorded");
                }
                let opts = crate::core::RestoreOptions {
                    archive: self.settings.history[0].path.clone(),
                    dest: restored,
                    standard: false,
                    password: Some(SELFTEST_PW.into()),
                    labels: None, paths: None, check_space: false,
                    conflict: crate::core::Conflict::Overwrite,
                    save_app_list: true,
                    bases: vec![],
                };
                t.step = 3;
                self.spawn(ctx, Kind::Restore, "Restoring your files", None, move |job| crate::core::restore(&opts, job));
            }
            3 => {
                match &self.result {
                    Some(r) if r.ok => println!("selftest: restore ok: {}", r.message),
                    Some(r) => fail(&format!("restore failed: {}", r.message)),
                    None => fail("no result after restore"),
                }
                // The readable list of apps from the old computer is written next to the restored files.
                let has_list = std::fs::read_dir(&restored)
                    .map(|d| d.filter_map(|e| e.ok()).any(|e| {
                        let n = e.file_name().to_string_lossy().into_owned();
                        n.starts_with("Apps from") && n.ends_with(".md")
                    }))
                    .unwrap_or(false);
                if !has_list {
                    fail("restore did not write the readable app list");
                }
                let (a, b) = (src.join("Docs"), restored.join("Docs"));
                let mut n = 0;
                for e in walkdir::WalkDir::new(&a).into_iter().filter_map(|e| e.ok()).filter(|e| e.file_type().is_file()) {
                    let rel = e.path().strip_prefix(&a).unwrap_or(e.path());
                    let got = std::fs::read(b.join(rel)).unwrap_or_else(|_| fail(&format!("missing restored file {}", rel.display())));
                    if got != std::fs::read(e.path()).unwrap_or_default() {
                        fail(&format!("content differs: {}", rel.display()));
                    }
                    n += 1;
                }
                if n != 40 {
                    fail(&format!("expected 40 files, compared {n}"));
                }
                println!("SELFTEST OK ({n} files restored byte-for-byte)");
                if !t.schedule {
                    std::process::exit(0);
                }
                t.step = 4;
            }
            // The scheduler, through the Settings page: add a schedule, see it listed, remove it, see it gone.
            4 => {
                t.step = 5;
                self.go(ctx, Page::Settings);
            }
            5 => {
                if self.settings_state.selftest_ready() {
                    println!("selftest: scheduling {SELFTEST_SCHEDULE}");
                    if let Err(e) = self.settings_state.selftest_add(ctx, SELFTEST_SCHEDULE, &[src.join("Docs")], &out) {
                        fail(&format!("the schedule form refused: {e}"));
                    }
                    t.step = 6;
                }
            }
            6 => {
                let Some(done) = self.settings_state.selftest_result().cloned() else { return };
                match done {
                    Ok(m) => println!("selftest: schedule added: {m}"),
                    Err(e) => fail(&format!("adding the schedule failed: {e}")),
                }
                if !self.settings_state.selftest_list().iter().any(|l| l.starts_with(SELFTEST_SCHEDULE)) {
                    remove_selftest_schedule();
                    fail("the new schedule is not in the list the page shows");
                }
                println!("selftest: the page lists it: {}", self.settings_state.selftest_list().join(" | "));
                self.settings_state.selftest_remove(ctx, SELFTEST_SCHEDULE);
                t.step = 7;
            }
            _ => {
                let Some(done) = self.settings_state.selftest_result().cloned() else { return };
                match done {
                    Ok(m) => println!("selftest: schedule removed: {m}"),
                    Err(e) => {
                        remove_selftest_schedule();
                        fail(&format!("removing the schedule failed: {e}"))
                    }
                }
                if self.settings_state.selftest_list().iter().any(|l| l.starts_with(SELFTEST_SCHEDULE)) {
                    fail("the schedule is still in the list after removing it");
                }
                println!("SELFTEST SCHEDULE OK (added, listed, removed through the Settings page)");
                std::process::exit(0);
            }
        }
    }
}
