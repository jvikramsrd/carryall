//! Back up page: pick folders, destination, encryption, then go.

use super::icons::{self, Icon};
use super::widgets::{self, Btn, Tone};
use super::{App, Kind, Page, theme, util};
use crate::apps;
use crate::core::{self, BackupOptions, Source};
use crate::settings::{Compression, SavedSource, Settings};
use crate::space::Room;
use eframe::egui::{self, Align, Context, Layout, RichText, Ui};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::Arc;
use zeroize::{Zeroize, Zeroizing};

struct Est {
    epoch: u64,
    path: PathBuf,
    files: u64,
    bytes: u64,
}

pub struct State {
    pub encrypt: bool,
    pw: String,
    pw2: String,
    show_pw: bool,
    est: HashMap<PathBuf, (u64, u64)>,
    pending: HashSet<PathBuf>,
    tx: Sender<Est>,
    rx: Receiver<Est>,
    cancel: Arc<AtomicBool>,
    epoch: u64,
    ex_key: String,
    /// Settings folders of known apps that exist on this computer (looked up once).
    app_settings: Option<Vec<crate::catalog::SettingsFolder>>,
    /// Which of the optional cards are open.
    open_keys: bool,
    open_apps: bool,
    open_more: bool,
    /// Free space on the drive of the backup folder, looked up now and then on another thread (a network drive may
    /// take its time to answer).
    free: Option<(PathBuf, Option<Room>)>,
    free_rx: Option<Receiver<(PathBuf, Option<Room>)>>,
    free_at: Option<std::time::Instant>,
    /// Screenshots show a made-up number.
    free_fixed: bool,
    /// Cached result of `secrets::label_of(&path)` so we don't call `fs::canonicalize` every frame.
    secret_cache: HashMap<PathBuf, bool>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.pw.zeroize();
        self.pw2.zeroize();
    }
}

impl State {
    pub fn new(s: &Settings) -> Self {
        let (tx, rx) = channel();
        State {
            encrypt: s.encrypt_default,
            pw: String::new(),
            pw2: String::new(),
            show_pw: false,
            est: HashMap::new(),
            pending: HashSet::new(),
            tx,
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            epoch: 0,
            ex_key: s.excludes.join("\n"),
            app_settings: None,
            open_keys: false,
            open_apps: false,
            open_more: false,
            free: None,
            free_rx: None,
            free_at: None,
            free_fixed: false,
            secret_cache: HashMap::new(),
        }
    }

    pub fn clear_pw(&mut self) {
        self.pw.zeroize();
        self.pw2.zeroize();
    }

    fn is_secret(&mut self, s: &SavedSource) -> bool {
        if crate::secrets::is_label(&s.label) {
            return true;
        }
        *self.secret_cache.entry(s.path.clone()).or_insert_with(|| crate::secrets::label_of(&s.path).is_some())
    }

    pub fn demo_free(&mut self, dir: PathBuf, room: Room) {
        self.free = Some((dir, Some(room)));
        self.free_rx = None;
        self.free_fixed = true;
    }

    /// Bytes free where the next backup goes, when known.
    pub fn free(&self, s: &Settings) -> Option<u64> {
        self.room(s).map(|r| r.free)
    }

    fn room(&self, s: &Settings) -> Option<Room> {
        self.free.as_ref().filter(|f| Some(&f.0) == s.out_dir.as_ref()).and_then(|f| f.1)
    }

    /// What to say when the drive of the backup folder is almost full.
    pub fn low_space(&self, s: &Settings) -> Option<String> {
        self.room(s)?.low(s.low_space, s.largest_recent())
    }

    fn poll_free(&mut self, ctx: &Context, s: &Settings) -> bool {
        match self.free_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(f)) => {
                self.free = Some(f);
                self.free_rx = None;
                self.free_at = Some(std::time::Instant::now());
                return true;
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.free_rx = None;
                self.free_at = Some(std::time::Instant::now());
            }
            _ => {}
        }
        let Some(dir) = s.out_dir.clone().filter(|_| !self.free_fixed) else { return false };
        let old = self.free.as_ref().is_none_or(|f| f.0 != dir) || self.free_at.is_none_or(|t| t.elapsed().as_secs() >= 10);
        if old && self.free_rx.is_none() {
            let (tx, rx) = channel();
            self.free_rx = Some(rx);
            let c = ctx.clone();
            std::thread::spawn(move || {
                let free = crate::space::room(&dir);
                let _ = tx.send((dir, free));
                c.request_repaint();
            });
        }
        false
    }

    /// Collect finished folder-size scans and start missing ones (only when `scan_folders` is true, so launching
    /// directly to Welcome/Restore doesn't walk all 6 home folders). True if anything changed.
    pub fn poll(&mut self, ctx: &Context, s: &Settings, poll_free: bool, scan_folders: bool) -> bool {
        let mut changed = poll_free && self.poll_free(ctx, s);
        let key = s.excludes.join("\n");
        if key != self.ex_key {
            // Exclusions changed: every estimate is stale.
            self.cancel.store(true, Ordering::Relaxed);
            self.cancel = Arc::new(AtomicBool::new(false));
            self.est.clear();
            self.pending.clear();
            self.epoch += 1;
            self.ex_key = key;
            changed = true;
        }
        while let Ok(e) = self.rx.try_recv() {
            if e.epoch == self.epoch {
                self.pending.remove(&e.path);
                self.est.insert(e.path, (e.files, e.bytes));
                changed = true;
            }
        }
        if scan_folders {
            for src in s.sources.iter().filter(|x| x.on) {
                if self.est.contains_key(&src.path) || self.pending.contains(&src.path) {
                    continue;
                }
                self.pending.insert(src.path.clone());
                let (tx, cancel, epoch, path, excl, c) = (self.tx.clone(), self.cancel.clone(), self.epoch, src.path.clone(), s.excludes.iter().chain(&src.excludes).cloned().collect::<Vec<_>>(), ctx.clone());
                std::thread::spawn(move || {
                    let (files, bytes) = core::scan_folder(&path, &excl, &cancel);
                    if !cancel.load(Ordering::Relaxed) {
                        let _ = tx.send(Est { epoch, path, files, bytes });
                        c.request_repaint();
                    }
                });
            }
        }
        changed
    }

    pub fn add_folder(&mut self, s: &mut Settings, p: PathBuf) {
        if let Some(x) = s.sources.iter_mut().find(|x| x.path == p) {
            x.on = true;
            return;
        }
        let base = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Folder".into());
        let mut label = base.clone();
        let mut n = 2;
        while s.sources.iter().any(|x| x.label == label) {
            label = format!("{base} {n}");
            n += 1;
        }
        s.sources.push(SavedSource { label, path: p, on: true, custom: true, excludes: Vec::new() });
    }

    fn password_ok(&self) -> bool {
        !self.encrypt || (self.pw.chars().count() >= util::MIN_PW && self.pw == self.pw2)
    }

    pub fn demo_set(&mut self, path: PathBuf, files: u64, bytes: u64) {
        self.est.insert(path, (files, bytes));
    }

    /// Sample settings folders for the screenshots, so they never show this computer's own.
    pub fn demo_app_settings(&mut self, home: &std::path::Path) {
        let mk = |app: &str, rel: &str, skip: &[&str]| crate::catalog::SettingsFolder { app: app.into(), label: format!("Settings - {app}"), path: home.join(rel), skip: skip.iter().map(|s| s.to_string()).collect() };
        self.app_settings = Some(vec![mk("Visual Studio Code", "AppData/Roaming/Code/User", &["workspaceStorage", "History"]), mk("VLC media player", "AppData/Roaming/vlc", &[])]);
    }

    pub fn set_sample_password(&mut self, pw: &str) {
        self.encrypt = true;
        self.pw = pw.into();
        self.pw2 = pw.into();
    }
}

impl App {
    pub(super) fn backup_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        widgets::page_header(ui, "Back up", "Choose what to protect. It all goes into one file you can open on Windows or Linux.");

        // ---- folders, then keys and app data
        let mut remove: Option<usize> = None;
        let mut sources_changed = false;
        let mut go_settings = false;
        let secret_flags: Vec<bool> = self.settings.sources.iter().map(|s| self.backup.is_secret(s)).collect();
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Folder, "Folders", None);
            let rows: Vec<usize> = (0..self.settings.sources.len()).filter(|&i| !secret_flags[i]).collect();
            sources_changed |= self.source_rows(ui, &rows, &mut remove);
            ui.add_space(4.0);
            if widgets::button_i(ui, "Add a folder…", Btn::Secondary, true, Some(Icon::Plus)).clicked()
                && let Some(f) = rfd::FileDialog::new().pick_folder() {
                    self.backup.add_folder(&mut self.settings, f);
                    let _ = self.settings.save();
                }
        });
        let keys: Vec<usize> = (0..self.settings.sources.len()).filter(|&i| secret_flags[i]).collect();
        if !keys.is_empty() {
            let on: Vec<&str> = keys.iter().map(|&i| &self.settings.sources[i]).filter(|s| s.on).map(|s| s.label.trim_start_matches("Keys - ")).collect();
            let summary = if on.is_empty() { "SSH, GPG, Claude and other logins. None ticked; they are only saved encrypted.".to_string() } else { format!("Ticked: {}. Saved encrypted only.", on.join(", ")) };
            let before = on.len();
            let mut open = self.backup.open_keys;
            widgets::fold(ui, Icon::Key, "Keys and app data", &summary, &mut open, |ui| {
                sources_changed |= self.source_rows(ui, &keys, &mut remove);
            });
            self.backup.open_keys = open;
            // ticking a key switches the password on, so it is asked for right away
            if keys.iter().filter(|&&i| self.settings.sources[i].on).count() > before {
                self.backup.encrypt = true;
            }
        }
        if let Some(i) = remove {
            self.settings.sources.remove(i);
            sources_changed = true;
        }
        if sources_changed {
            self.save();
        }

        // ---- settings of apps (optional)
        let found = self.backup.app_settings.get_or_insert_with(crate::catalog::settings_folders).clone();
        if !found.is_empty() {
            let mut add: Option<usize> = None;
            let mut open = self.backup.open_apps;
            let summary = format!("{} app{} found. Add their settings folders if you want them too.", found.len(), if found.len() == 1 { "" } else { "s" });
            widgets::fold(ui, Icon::Grid, "Settings of your apps", &summary, &mut open, |ui| {
                ui.label(RichText::new("You copy back what you need by hand. Settings can hold saved logins, so encrypt the backup.").size(12.5).color(p.muted));
                for (i, f) in found.iter().enumerate() {
                    if i > 0 {
                        widgets::divider(ui);
                    }
                    let added = self.settings.sources.iter().any(|s| s.path == f.path);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(&f.app).font(theme::font_sb(14.0)).color(p.text));
                            ui.label(RichText::new(util::truncate_start(&util::short_path(&f.path), 58)).size(12.0).color(p.faint));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if added {
                                widgets::badge_i(ui, Icon::Check, "Added", Tone::Ok);
                            } else if widgets::button_i(ui, "Add to backup", Btn::Secondary, true, Some(Icon::Plus)).clicked() {
                                add = Some(i);
                            }
                        });
                    });
                }
            });
            self.backup.open_apps = open;
            if let Some(i) = add {
                let f = &found[i];
                self.settings.sources.push(SavedSource { label: f.label.clone(), path: f.path.clone(), on: true, custom: true, excludes: f.skip.clone() });
                self.save();
            }
        }

        // ---- destination
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Disk, "Save to", Some("A new file is created each time. Older backups are never overwritten."));
            let found = self.copies.found.clone().unwrap_or_default();
            // the deepest place the folder is in: a drive can be opened inside the home folder
            let dir = self.settings.out_dir.clone().unwrap_or_default();
            let chosen = found.places.iter().filter(|x| dir.starts_with(&x.path)).max_by_key(|x| x.path.components().count()).map(|x| x.path.clone());
            let mut pick: Option<PathBuf> = None;
            for x in &found.places {
                let on = chosen.as_ref() == Some(&x.path);
                if widgets::radio_row(ui, on, x.problem.is_none(), super::copies_page::place_icon(x.spot.kind), &x.name, &super::copies_page::place_text(x, false)) && !on {
                    pick = Some(x.folder());
                }
            }
            for u in &found.unopened {
                ui.label(RichText::new(format!("{u} is plugged in but not opened. Click it once in your file manager, and it appears here.")).size(12.5).color(p.warn));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let shown = self.settings.out_dir.as_ref().map(|d| util::short_path(d)).unwrap_or_else(|| "No folder chosen".into());
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(widgets::fit_path(ui, &shown, 190.0)).color(p.text));
                    if let Some(free) = self.backup.free(&self.settings) {
                        ui.label(RichText::new(format!("{} free", core::human(free))).size(12.5).color(p.muted));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_i(ui, "Another folder…", Btn::Secondary, true, Some(Icon::Folder)).clicked() {
                        pick = rfd::FileDialog::new().pick_folder();
                    }
                });
            });
            if let Some(low) = self.backup.low_space(&self.settings) {
                ui.add_space(4.0);
                if self.low_space_banner(ui, &low, false).is_some() {
                    self.open_cleanup(ctx);
                }
            }
            if let Some(d) = pick {
                self.settings.out_dir = Some(d);
                let _ = self.settings.save();
                self.copies.refresh();
            }
            let here = found.places.iter().find(|x| chosen.as_ref() == Some(&x.path)).map(|x| x.spot.clone()).unwrap_or_default();
            if found.same_drive(&here) {
                ui.label(RichText::new("This is the same drive your files are on. It helps when you delete something by mistake, but not when the drive breaks. A USB drive is safer.").size(12.5).color(p.warn));
            } else if here.kind == crate::drives::Kind::Online && !self.backup.encrypt {
                ui.label(RichText::new("This folder goes to the internet. Switch on the password below, or the company that stores it can read your files.").size(12.5).color(p.warn));
            }
            if !self.settings.copies.is_empty() {
                let names: Vec<&str> = self.settings.copies.iter().map(|c| c.name.as_str()).collect();
                ui.label(RichText::new(format!("Then copied to: {}.", names.join(", "))).size(12.5).color(p.muted));
                if !self.backup.encrypt && self.settings.copies.iter().any(|c| c.spot.kind == crate::drives::Kind::Online || !crate::copies::is_folder(&c.to)) {
                    ui.label(RichText::new("Only encrypted backups go online. Without a password, those copies are left out.").size(12.5).color(p.warn));
                }
            }
        });

        // ---- protection & options
        widgets::card(ui, |ui| {
            if widgets::switch_row(ui, "Encrypt with a password", "Recommended if the file will leave this computer. There is no way to recover a forgotten password.", &mut self.backup.encrypt) {
                if !self.backup.encrypt {
                    self.backup.clear_pw();
                }
                self.settings.encrypt_default = self.backup.encrypt;
                let _ = self.settings.save();
            }
            let t = ctx.animate_bool_with_time(ui.scope_id().with("enc_open"), self.backup.encrypt, 0.18);
            if t > 0.01 {
                ui.scope(|ui| {
                    ui.set_opacity(t);
                    ui.add_space(4.0);
                    egui::Grid::new("pw_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                        widgets::field_label(ui, "Password");
                        widgets::text_input_w(ui, &mut self.backup.pw, "At least 8 characters", !self.backup.show_pw, 340.0);
                        ui.end_row();
                        widgets::field_label(ui, "Repeat password");
                        widgets::text_input_w(ui, &mut self.backup.pw2, "Type it again", !self.backup.show_pw, 340.0);
                        ui.end_row();
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.backup.show_pw, "Show password");
                    });
                    if !self.backup.pw.is_empty() {
                        let (lvl, text) = util::strength(&self.backup.pw);
                        widgets::strength_meter(ui, lvl);
                        let tone = if lvl >= 3 { Tone::Ok } else if lvl == 0 { Tone::Err } else { Tone::Warn };
                        ui.label(RichText::new(text).size(12.5).color(widgets::tone(p, tone).0));
                        if !self.backup.pw2.is_empty() && self.backup.pw != self.backup.pw2 {
                            ui.label(RichText::new("The two passwords don't match.").size(12.5).color(p.err));
                        }
                    }
                });
            }
        });
        let mut open = self.backup.open_more;
        let summary = format!("App list {}, {}, {} patterns skipped.", if self.settings.include_apps { "included" } else { "left out" }, if self.settings.incremental { "only changes saved" } else { "full backup each time" }, self.settings.excludes.len());
        widgets::fold(ui, Icon::Sliders, "More options", &summary, &mut open, |ui| {
            ui.add_space(6.0);
            if widgets::switch_row(ui, "Include the list of installed apps", "A record of your apps travels with the backup, so you can always see what you had. Installing any of them again is optional. Only names and versions are stored.", &mut self.settings.include_apps) {
                let _ = self.settings.save();
            }
            ui.add_space(6.0);
            widgets::divider(ui);
            ui.add_space(6.0);
            if widgets::switch_row(ui, "Only save what changed since the last backup", "Faster and much smaller. Restoring needs the earlier backups too, so keep them in the same folder. After 7 of these a new full backup is made.", &mut self.settings.incremental) {
                let _ = self.settings.save();
            }
            ui.add_space(6.0);
            widgets::divider(ui);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new("Compression").font(theme::font_sb(14.0)).color(p.text));
                    ui.label(RichText::new("Smaller files take longer to create.").size(12.5).color(p.muted));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::segmented(ui, &mut self.settings.compression, &[(Compression::Fast, "Fast"), (Compression::Balanced, "Balanced"), (Compression::Smallest, "Smallest")]) {
                        let _ = self.settings.save();
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} patterns are skipped (caches, node_modules, temp files…).", self.settings.excludes.len())).size(12.5).color(p.muted));
                if widgets::button(ui, "Edit", Btn::Ghost, true).clicked() {
                    go_settings = true;
                }
            });
        });
        self.backup.open_more = open;

        widgets::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 130.0).max(120.0));
                    ui.spacing_mut().item_spacing.y = 1.0;
                    widgets::heading(ui, Icon::Clock, "Do this automatically");
                    ui.label(RichText::new("Every day or every week, without having to think of it.").size(12.5).color(p.muted));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_i(ui, "Set up", Btn::Secondary, true, Some(Icon::Clock)).clicked() {
                        self.settings_state.open_schedule();
                        go_settings = true;
                    }
                });
            });
        });

        if go_settings {
            self.go(ctx, super::Page::Settings);
        }
    }

    fn source_rows(&mut self, ui: &mut Ui, rows: &[usize], remove: &mut Option<usize>) -> bool {
        let p = theme::pal(ui);
        let mut changed = false;
        for (n, &i) in rows.iter().enumerate() {
            let s = &mut self.settings.sources[i];
            ui.horizontal(|ui| {
                let r = widgets::checkbox(ui, &mut s.on);
                changed |= r.changed();
                widgets::ticked(&r, s.on, s.label.trim_start_matches("Keys - "));
                widgets::folder_tile(ui, icons::for_folder(&s.label), s.on);
                // what is left beside the size on the right
                let fits = (((ui.available_width() - 150.0) / 6.8) as usize).clamp(14, 52);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(s.label.trim_start_matches("Keys - ")).font(theme::font_sb(14.0)).color(if s.on { p.text } else { p.muted }));
                    ui.label(RichText::new(util::truncate_start(&util::short_path(&s.path), fits)).size(12.0).color(p.faint));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if s.custom && widgets::icon_button(ui, Icon::Trash, "Remove this folder from the list").clicked() {
                        *remove = Some(i);
                    }
                    if s.on {
                        match self.backup.est.get(&s.path) {
                            Some((f, b)) => {
                                // a column of figures down the right of the list: the mono face keeps it lined up
                                ui.label(RichText::new(format!("{} · {}", core::count_files(*f), core::human(*b))).font(theme::mono(12.0)).color(p.muted));
                            }
                            None => {
                                ui.label(RichText::new("Counting…").size(12.5).color(p.faint));
                                widgets::spinner(ui);
                            }
                        }
                    }
                });
            });
            if n + 1 < rows.len() {
                widgets::divider(ui);
            }
        }
        changed
    }

    /// The backup drive is almost full: what that means and the ways out. Returns the page of the button that was pressed.
    pub(super) fn low_space_banner(&mut self, ui: &mut Ui, low: &str, elsewhere: bool) -> Option<Page> {
        let mut text = format!("{low} Save your next backups to an external drive or an online folder, or remove old ones.");
        // a schedule keeps the folder it was given
        if self.settings.history.iter().take(crate::auto::RECENT).any(|h| h.automatic() && h.path.parent() == self.settings.out_dir.as_deref()) {
            text.push_str(" Automatic backups keep using this drive until you set them up again in Settings.");
        }
        let mut go = None;
        widgets::banner(ui, Tone::Warn, Icon::Disk, "Your backup drive is almost full", &text, |ui| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if elsewhere && widgets::button_i(ui, "Choose another place", Btn::Primary, true, Some(Icon::Disk)).clicked() {
                    go = Some(Page::Backup);
                }
                if widgets::button_i(ui, "Remove old backups", Btn::Secondary, true, Some(Icon::Trash)).clicked() {
                    go = Some(Page::History);
                }
            });
        });
        go
    }

    /// The summary and the button, pinned under the page so they are always in reach.
    pub(super) fn backup_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        // ---- go
        let chosen_n = self.settings.sources.iter().filter(|s| s.on).count();
        let (files, bytes) = self.settings.sources.iter().filter(|s| s.on).filter_map(|s| self.backup.est.get(&s.path)).fold((0u64, 0u64), |a, e| (a.0 + e.0, a.1 + e.1));
        let counting = self.settings.sources.iter().filter(|s| s.on).any(|s| !self.backup.est.contains_key(&s.path));
        let has_secret_on = self.settings.sources.iter().filter(|s| s.on).any(|s| self.backup.is_secret(s));
        let problem = if chosen_n == 0 {
            Some("Tick at least one folder.")
        } else if self.settings.out_dir.is_none() {
            Some("Choose where to save the backup.")
        } else if !self.backup.password_ok() {
            Some("Enter a password of at least 8 characters, twice.")
        } else if !self.backup.encrypt && has_secret_on {
            Some("Keys and app data are only saved encrypted. Switch on the password, or untick them.")
        } else {
            None
        };
        let tight = self.backup.free(&self.settings).filter(|&f| !self.settings.incremental && !counting && f < bytes);
        let mut go_backup = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - 170.0).max(120.0));
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(format!("{} folder{} selected", chosen_n, if chosen_n == 1 { "" } else { "s" })).font(theme::font_sb(14.0)).color(p.text));
                match problem {
                    Some(m) => ui.label(RichText::new(m).size(12.5).color(p.warn)),
                    None if tight.is_some() => ui.label(RichText::new(format!("{}, but only {} free. It fits only if the files compress well.", core::human(bytes), core::human(tight.unwrap_or(0)))).size(12.5).color(p.warn)),
                    None if counting => ui.label(RichText::new(format!("{} so far…", core::human(bytes))).size(12.5).color(p.muted)),
                    None => ui.label(RichText::new(format!("{} · {} before compression", core::count_files(files), core::human(bytes))).size(12.5).color(p.muted)),
                };
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button_i(ui, "Create backup", Btn::Primary, problem.is_none(), Some(Icon::Backup)).clicked() {
                    go_backup = true;
                }
            });
        });
        if go_backup {
            self.start_backup(ctx);
        }
    }

    pub(super) fn start_backup(&mut self, ctx: &Context) {
        let sources: Vec<Source> = self.settings.sources.iter().filter(|s| s.on).map(|s| Source { label: s.label.clone(), path: s.path.clone(), excludes: s.excludes.clone() }).collect();
        let Some(dir) = self.settings.out_dir.clone() else { return };
        // Only the last folder is made: when the one above it is missing, the drive is not connected, and making the
        // whole path would quietly fill this computer's own drive.
        if !dir.is_dir() {
            if dir.parent().is_some_and(|p| !p.is_dir()) {
                self.toast(ctx, Tone::Err, "The backup folder isn't there. Is its drive connected?");
                return;
            }
            if let Err(e) = std::fs::create_dir(&dir) {
                self.toast(ctx, Tone::Err, format!("Can't use that folder: {e}"));
                return;
            }
        }
        let copies: Vec<crate::copies::CopyPlace> = self.settings.copies.iter().filter(|c| std::path::Path::new(&c.to) != dir).cloned().collect();
        let enc = self.backup.encrypt;
        let raw_host = hostname::get().ok().and_then(|h| h.into_string().ok()).unwrap_or_default();
        let host: String = raw_host.chars().filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).collect();
        let host = if host.is_empty() { "pc".to_string() } else { host };
        let out = dir.join(format!("backup-{host}-{}.tar.zst{}", util::stamp(), if enc { ".enc" } else { "" }));
        let password = enc.then(|| Zeroizing::new(std::mem::take(&mut self.backup.pw)));
        let (level, excludes, want_apps) = (self.settings.compression.level(), self.settings.excludes.clone(), self.settings.include_apps);
        // The newest earlier backup in this folder made the same way (its password is the one just typed).
        let incremental = self.settings.incremental;
        let candidate = self.settings.history.iter().find(|h| !h.found && h.encrypted == enc && h.path.parent() == Some(dir.as_path()) && h.path.is_file()).map(|h| h.path.clone());
        self.backup.clear_pw();
        self.spawn(ctx, Kind::Backup, "Backing up your files", None, move |job| {
            let inv = want_apps.then(|| {
                job.progress.set_item("Listing installed apps");
                apps::scan()
            });
            let pw_str = password.as_deref().map(String::as_str);
            let (base, why) = crate::auto::pick_base(candidate, incremental, 7, pw_str);
            if incremental {
                job.log(why);
            }
            let archive = out.clone();
            let mut r = core::backup(&BackupOptions { sources, out, password: password.as_deref().cloned(), level, excludes, apps: inv, base }, job)?;
            // stopping now only leaves out copies: the backup itself is finished, and is reported
            if let Err(e) = super::copies_page::send(&archive, pw_str, &copies, &mut r, job) {
                r.message.push_str(&format!(" The copies were not finished: {e:#}."));
                r.warnings += 1;
            }
            Ok(r)
        });
    }
}
