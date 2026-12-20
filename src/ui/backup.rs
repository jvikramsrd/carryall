//! Back up page: pick folders, destination, encryption, then go.

use super::icons::Icon;
use super::widgets::{self, Btn, Tone};
use super::{App, Kind, theme, util};
use crate::apps;
use crate::core::{self, BackupOptions, Source};
use crate::settings::{Compression, SavedSource, Settings};
use eframe::egui::{self, Align, Context, Layout, RichText, Ui};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;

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
        }
    }

    /// Collect finished folder-size scans and start the ones still missing. True if anything changed.
    pub fn poll(&mut self, ctx: &Context, s: &Settings) -> bool {
        let mut changed = false;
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

        // ---- folders
        let mut remove: Option<usize> = None;
        let mut go_settings = false;
        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Folders", Some("Tick the folders to include."));
            let n = self.settings.sources.len();
            for (i, s) in self.settings.sources.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    widgets::checkbox(ui, &mut s.on);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new(&s.label).font(theme::font_sb(14.0)).color(if s.on { p.text } else { p.muted }));
                        ui.label(RichText::new(util::truncate_start(&util::short_path(&s.path), 52)).size(12.0).color(p.faint));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if s.custom && widgets::icon_button(ui, Icon::Trash, "Remove this folder from the list").clicked() {
                            remove = Some(i);
                        }
                        if s.on {
                            match self.backup.est.get(&s.path) {
                                Some((f, b)) => {
                                    ui.label(RichText::new(format!("{} files · {}", core::fmt_int(*f), core::human(*b))).size(12.5).color(p.muted));
                                }
                                None => {
                                    ui.label(RichText::new("Counting…").size(12.5).color(p.faint));
                                    widgets::spinner(ui);
                                }
                            }
                        }
                    });
                });
                if i + 1 < n {
                    widgets::divider(ui);
                }
            }
            ui.add_space(4.0);
            if widgets::button_i(ui, "Add a folder…", Btn::Secondary, true, Some(Icon::Plus)).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_folder() {
                    self.backup.add_folder(&mut self.settings, f);
                    let _ = self.settings.save();
                }
            }
        });
        if let Some(i) = remove {
            self.settings.sources.remove(i);
            self.save();
        }

        // ---- settings of apps (optional)
        let found = self.backup.app_settings.get_or_insert_with(crate::catalog::settings_folders).clone();
        if !found.is_empty() {
            let mut add: Option<usize> = None;
            widgets::card(ui, |ui| {
                widgets::card_title(ui, "Settings of your apps", Some("Optional. These apps keep their settings in folders Carryall knows. Add the ones you want: they are saved in the backup, and you copy back what you need by hand. Settings can hold saved logins or tokens, so encrypt the backup."));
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
            if let Some(i) = add {
                let f = &found[i];
                self.settings.sources.push(SavedSource { label: f.label.clone(), path: f.path.clone(), on: true, custom: true, excludes: f.skip.clone() });
                self.save();
            }
        }

        // ---- destination
        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Save to", Some("A new file is created each time. Older backups are never overwritten."));
            ui.horizontal(|ui| {
                let shown = self.settings.out_dir.as_ref().map(|d| util::short_path(d)).unwrap_or_else(|| "No folder chosen".into());
                ui.label(RichText::new(util::truncate_start(&shown, 60)).color(p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_i(ui, "Change…", Btn::Secondary, true, Some(Icon::Folder)).clicked() {
                        if let Some(f) = rfd::FileDialog::new().pick_folder() {
                            self.settings.out_dir = Some(f);
                            let _ = self.settings.save();
                        }
                    }
                });
            });
        });

        // ---- protection & options
        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Options", None);
            if widgets::switch_row(ui, "Encrypt with a password", "Recommended if the file will leave this computer. There is no way to recover a forgotten password.", &mut self.backup.encrypt) {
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
            ui.add_space(6.0);
            widgets::divider(ui);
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

        if go_settings {
            self.go(ctx, super::Page::Settings);
        }

        // ---- go
        let chosen_n = self.settings.sources.iter().filter(|s| s.on).count();
        let (files, bytes) = self.settings.sources.iter().filter(|s| s.on).filter_map(|s| self.backup.est.get(&s.path)).fold((0u64, 0u64), |a, e| (a.0 + e.0, a.1 + e.1));
        let counting = self.settings.sources.iter().filter(|s| s.on).any(|s| !self.backup.est.contains_key(&s.path));
        let problem = if chosen_n == 0 {
            Some("Tick at least one folder.")
        } else if self.settings.out_dir.is_none() {
            Some("Choose where to save the backup.")
        } else if !self.backup.password_ok() {
            Some("Enter a password of at least 8 characters, twice.")
        } else {
            None
        };
        let mut go_backup = false;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(format!("{} folder{} selected", chosen_n, if chosen_n == 1 { "" } else { "s" })).font(theme::font_sb(14.0)).color(p.text));
                match problem {
                    Some(m) => ui.label(RichText::new(m).size(12.5).color(p.warn)),
                    None if counting => ui.label(RichText::new(format!("{} so far…", core::human(bytes))).size(12.5).color(p.muted)),
                    None => ui.label(RichText::new(format!("{} files · {} before compression", core::fmt_int(files), core::human(bytes))).size(12.5).color(p.muted)),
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
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.toast(ctx, Tone::Err, format!("Can't use that folder: {e}"));
            return;
        }
        let enc = self.backup.encrypt;
        let host = hostname::get().ok().and_then(|h| h.into_string().ok()).unwrap_or_else(|| "pc".into());
        let out = dir.join(format!("backup-{host}-{}.tar.zst{}", util::stamp(), if enc { ".enc" } else { "" }));
        let password = enc.then(|| self.backup.pw.clone());
        let (level, excludes, want_apps) = (self.settings.compression.level(), self.settings.excludes.clone(), self.settings.include_apps);
        // The newest earlier backup in this folder made the same way (its password is the one just typed).
        let incremental = self.settings.incremental;
        let candidate = self.settings.history.iter().find(|h| h.encrypted == enc && h.path.parent() == Some(dir.as_path()) && h.path.is_file()).map(|h| h.path.clone());
        self.backup.pw.clear();
        self.backup.pw2.clear();
        self.spawn(ctx, Kind::Backup, "Backing up your files", None, move |job| {
            let inv = want_apps.then(|| {
                job.progress.set_item("Listing installed apps");
                apps::scan()
            });
            let (base, why) = crate::auto::pick_base(candidate, incremental, 7, password.as_deref());
            if incremental {
                job.log(why);
            }
            core::backup(&BackupOptions { sources, out, password, level, excludes, apps: inv, base }, job)
        });
    }
}
