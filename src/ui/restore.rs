//! Restore page.

use super::icons::{self, Icon};
use super::pick::ArchivePick;
use super::widgets::{self, Btn, Tone};
use super::{App, Kind, Page, theme, util};
use crate::core::{self, Conflict, RestoreOptions};
use crate::device;
use crate::settings::Settings;
use eframe::egui::{self, Align, Context, Layout, RichText, Ui};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

pub struct State {
    pub pick: ArchivePick,
    labels_on: Vec<(String, bool)>,
    standard: bool,
    dest: PathBuf,
    pub conflict: Conflict,
    /// Write "Apps from <computer>.md" next to the restored files.
    app_list: bool,
    /// Choose single files instead of whole folders.
    single: bool,
    pub files: super::browse::Browser,
    preview: Option<Preview>,
    open_steps: bool,
    device: Option<&'static device::Checklist>,
    device_rx: Option<Receiver<&'static device::Checklist>>,
}

/// The "what would happen" window.
struct Preview {
    rx: Option<Receiver<Result<core::Preview, String>>>,
    cancel: Arc<AtomicBool>,
    result: Option<Result<core::Preview, String>>,
    /// What to run when the person says yes.
    opts: RestoreOptions,
}

impl State {
    pub fn has_preview(&self) -> bool {
        self.preview.is_some()
    }

    pub fn new(s: &Settings) -> Self {
        State {
            pick: ArchivePick::default(),
            labels_on: Vec::new(),
            standard: true,
            dest: dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default().join("Restored from backup"),
            conflict: s.conflict,
            app_list: true,
            single: false,
            files: Default::default(),
            preview: None,
            open_steps: false,
            device: None,
            device_rx: None,
        }
    }

    pub fn demo_load(&mut self, path: PathBuf, header: core::Header) {
        self.single = false;
        self.files = Default::default();
        self.preview = None;
        self.device = Some(device::this_computer());
        self.pick.path = Some(path);
        self.pick.encrypted = true;
        self.labels_on = header.labels.iter().map(|l| (l.name.clone(), true)).collect();
        self.pick.header = Some(header);
    }

    /// Screenshots: single files, with the list open.
    pub fn demo_files(&mut self, m: &core::Manifest) {
        self.single = true;
        self.files.demo(m);
    }

    /// Screenshots: the preview window.
    pub fn demo_preview(&mut self, v: core::Preview) {
        self.preview = Some(Preview { rx: None, cancel: Arc::default(), result: Some(Ok(v)), opts: RestoreOptions::default() });
    }

    pub fn poll(&mut self, ctx: Context) -> bool {
        let mut changed = self.files.poll();
        if let Some(rx) = &self.device_rx {
            match rx.try_recv() {
                Ok(c) => {
                    self.device = Some(c);
                    self.device_rx = None;
                    changed = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => self.device_rx = None,
            }
        }
        // the list is only read when someone wants it: the whole archive has to be read for it
        if self.single && self.pick.header.is_some() && !self.files.started()
            && let Some(path) = self.pick.path.clone() {
                self.files.load(&ctx, path, self.pick.password());
            }
        if let Some(p) = &mut self.preview {
            match p.rx.as_ref().map(|rx| rx.try_recv()) {
                Some(Ok(r)) => {
                    p.result = Some(r);
                    p.rx = None;
                    changed = true;
                }
                Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                    p.result = Some(Err("Preview stopped unexpectedly.".into()));
                    p.rx = None;
                    changed = true;
                }
                _ => {}
            }
        }
        if self.pick.poll() {
            self.files = Default::default();
            self.labels_on = self.pick.header.as_ref().map(|h| h.labels.iter().map(|l| (l.name.clone(), true)).collect()).unwrap_or_default();
            return true;
        }
        changed
    }
}

impl App {
    /// The summary and the button, pinned under the page so they are always in reach.
    pub(super) fn restore_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        let Some(h) = self.restore.pick.header.clone() else { return };
        let mut start: Option<RestoreOptions> = None;
        let mut look = false;
        let single = self.restore.single;
        let selected: Vec<String> = self.restore.labels_on.iter().filter(|l| l.1).map(|l| l.0.clone()).collect();
        let (n, files, bytes) = h.labels.iter().filter(|l| selected.contains(&l.name)).fold((0usize, 0u64, 0u64), |a, l| (a.0 + 1, a.1.saturating_add(l.files), a.2.saturating_add(l.bytes)));
        let (files, bytes) = if single { self.restore.files.totals() } else { (files, bytes) };
        let nothing = files == 0 && (single || n == 0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - 250.0).max(120.0));
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(if single { format!("{} selected", core::count_files(files)) } else { format!("{n} folder{} selected", if n == 1 { "" } else { "s" }) }).font(theme::font_sb(14.0)).color(p.text));
                ui.label(RichText::new(if nothing { if single { "Tick a file or folder in the list." } else { "Tick at least one folder." }.to_string() } else if single { core::human(bytes) } else { format!("{} · {}", core::count_files(files), core::human(bytes)) }).size(12.5).color(if nothing { p.warn } else { p.muted }));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ready = !nothing && !self.restore.pick.chain_blocking();
                let go = widgets::button_i(ui, "Restore", Btn::Primary, ready, Some(Icon::Restore)).clicked();
                look = widgets::button_i(ui, "Preview", Btn::Secondary, ready, Some(Icon::Info)).on_hover_text("See what would be added or replaced. Nothing is written.").clicked();
                if go || look {
                    let all = selected.len() == h.labels.len();
                    let opts = RestoreOptions {
                        archive: self.restore.pick.path.clone().unwrap_or_default(),
                        dest: self.restore.dest.clone(),
                        standard: self.restore.standard,
                        password: self.restore.pick.password(),
                        labels: (!all && !single).then_some(selected.clone()),
                        paths: single.then(|| self.restore.files.chosen()),
                        check_space: true,
                        conflict: self.restore.conflict,
                        save_app_list: h.has_apps && self.restore.app_list && !single,
                        bases: self.restore.pick.bases.clone(),
                    };
                    self.settings.conflict = opts.conflict;
                    let _ = self.settings.save();
                    start = Some(opts);
                }
            });
        });
        if let Some(opts) = start.take_if(|_| look) {
            let (tx, rx) = channel();
            let cancel = Arc::new(AtomicBool::new(false));
            let job = core::Job { tx: channel().0, cancel: cancel.clone(), progress: Arc::default() };
            let (c, o) = (ctx.clone(), opts.clone());
            std::thread::spawn(move || {
                let _ = tx.send(core::preview(&o, &job).map_err(|e| format!("{e:#}")));
                c.request_repaint();
            });
            self.restore.preview = Some(Preview { rx: Some(rx), cancel, result: None, opts });
        }
        if let Some(opts) = start.take() {
            self.restore.pick.clear_pw();
            self.spawn(ctx, Kind::Restore, "Restoring your files", None, move |job| core::restore(&opts, job));
        }
    }

    pub(super) fn restore_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        widgets::page_header(ui, "Restore", "Bring your files back from a Carryall file made on Windows or Linux");
        self.restore.pick.ui(ui, ctx, "Backup file", "Choose the file you made with Carryall, or drop it on this window.");

        let Some(h) = self.restore.pick.header.clone() else { return };

        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Folder, "What to restore", None);
            widgets::segmented(ui, &mut self.restore.single, &[(false, "Whole folders"), (true, "Single files")]);
            ui.add_space(4.0);
            if self.restore.single {
                self.restore.files.ui(ui);
                return;
            }
            ui.horizontal(|ui| {
                if widgets::button(ui, "Select all", Btn::Ghost, true).clicked() {
                    self.restore.labels_on.iter_mut().for_each(|l| l.1 = true);
                }
                if widgets::button(ui, "Select none", Btn::Ghost, true).clicked() {
                    self.restore.labels_on.iter_mut().for_each(|l| l.1 = false);
                }
            });
            for (i, (name, on)) in self.restore.labels_on.iter_mut().enumerate() {
                let info = h.labels.iter().find(|l| &l.name == name);
                if i > 0 {
                    widgets::divider(ui);
                }
                ui.horizontal(|ui| {
                    let r = widgets::checkbox(ui, on);
                    widgets::ticked(&r, *on, name);
                    widgets::folder_tile(ui, icons::for_folder(name), *on);
                    ui.label(RichText::new(name.as_str()).font(theme::font_sb(14.0)).color(if *on { p.text } else { p.muted }));
                    if let Some(l) = info {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(format!("{} · {}", core::count_files(l.files), core::human(l.bytes))).size(12.5).color(p.muted));
                        });
                    }
                });
            }
        });

        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Pin, "Where to put it", None);
            widgets::segmented(ui, &mut self.restore.standard, &[(true, "This computer's own folders"), (false, "One folder I choose")]);
            ui.add_space(2.0);
            let text = if self.restore.standard {
                "Documents, Pictures, Music, Videos, Desktop and Downloads go into your own folders, and keys and app data go back where their programs look for them. Anything else goes to the folder below."
            } else {
                "Everything is placed in the folder below, one subfolder per backed-up folder."
            };
            ui.label(RichText::new(text).size(12.5).color(p.muted));
            ui.horizontal(|ui| {
                ui.label(RichText::new(widgets::fit_path(ui, &util::short_path(&self.restore.dest), 145.0)).color(p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_i(ui, "Change…", Btn::Secondary, true, Some(Icon::Folder)).clicked()
                        && let Some(f) = rfd::FileDialog::new().pick_folder() {
                            self.restore.dest = f;
                        }
                });
            });
        });

        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Copies, "If a file already exists", None);
            widgets::segmented(ui, &mut self.restore.conflict, &[(Conflict::Overwrite, "Replace it"), (Conflict::Skip, "Keep mine"), (Conflict::KeepBoth, "Keep both")]);
            let t = match self.restore.conflict {
                Conflict::Overwrite => "The file from the backup replaces the one on this computer.",
                Conflict::Skip => "Files that are already here are left exactly as they are.",
                Conflict::KeepBoth => "The restored file gets a new name, like “report (2).docx”.",
            };
            ui.label(RichText::new(t).size(12.5).color(p.muted));
        });

        let here = if cfg!(windows) { "windows" } else { "linux" };
        if h.source_os != here {
            widgets::banner(
                ui,
                Tone::Accent,
                Icon::Info,
                &format!("Moving from {} to {}", util::os_name(&h.source_os), util::os_name(here)),
                "File names that this system can't store (for example ones containing : ? or *) are given a safe new name, and the summary tells you how many.",
                |_| {},
            );
        }

        let mut open_apps: Option<bool> = None;
        if h.has_apps {
            widgets::banner(ui, Tone::Ok, Icon::Archive, "This backup includes the list of apps from the old computer", "You can keep it as a readable file. Installing those apps here is optional, and Carryall never does it by itself.", |ui| {
                ui.add_space(4.0);
                let file = if h.hostname.is_empty() { "Apps from the old computer.md".to_string() } else { format!("Apps from {}.md", h.hostname) };
                widgets::switch_row(ui, "Save the list of apps with my files", &format!("Writes “{file}” so you can see what you had."), &mut self.restore.app_list);
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if widgets::button(ui, "View the app list", Btn::Secondary, true).clicked() {
                        open_apps = Some(false);
                    }
                    if widgets::button(ui, "Plan an install (optional)", Btn::Ghost, true).clicked() {
                        open_apps = Some(true);
                    }
                });
            });
        }

        if let Some(plan) = open_apps
            && let Some(path) = self.restore.pick.path.clone() {
                let pw = self.restore.pick.pw.clone();
                self.apps.use_backup_pw(ctx, path, pw, plan);
                self.go(ctx, Page::Apps);
            }
        if self.restore.device.is_none() && self.restore.device_rx.is_none() {
            let (tx, rx) = channel();
            let c = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(device::this_computer());
                c.request_repaint();
            });
            self.restore.device_rx = Some(rx);
        }
        if let Some(c) = self.restore.device {
            let mut open = self.restore.open_steps;
            after_restore_card(ui, c, &mut open);
            self.restore.open_steps = open;
        }
    }
}

impl App {
    /// What the restore would do, and the button that does it.
    pub(super) fn preview_modal(&mut self, ctx: &Context) {
        let Some(pv) = &self.restore.preview else { return };
        let p = theme::pal_ctx(ctx);
        let (mut close, mut go) = (false, false);
        let m = egui::Modal::new(egui::Id::unique("preview")).show(ctx, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                ui.set_width(540.0_f32.min(ctx.content_rect().width() - 80.0));
                ui.label(RichText::new("What this restore would do").font(theme::font_h(19.0)).color(p.text));
                ui.label(RichText::new("Nothing has been written yet.").color(p.muted));
                ui.add_space(6.0);
                match &pv.result {
                    None => {
                        ui.horizontal(|ui| {
                            widgets::spinner(ui);
                            ui.label(RichText::new("Comparing the backup with this computer…").color(p.muted));
                        });
                    }
                    Some(Err(e)) => widgets::banner(ui, Tone::Err, Icon::Alert, "Can't show a preview", e, |_| {}),
                    Some(Ok(v)) => {
                        let rows = [
                            (v.new, "new", "not on this computer yet", Tone::Ok),
                            (v.replace, "replaced", "a different file with this name is here", Tone::Warn),
                            (v.same, "the same", "already here, unchanged", Tone::Neutral),
                            (v.keep, "left alone", "already here, and yours is kept", Tone::Neutral),
                            (v.beside, "saved beside", "gets a new name next to the one here", Tone::Accent),
                            (v.renamed, "renamed", "this system can't store the original name", Tone::Neutral),
                            (v.aside, "kept apart", "keys from a backup that is not encrypted", Tone::Warn),
                        ];
                        egui::Grid::new("preview_grid").num_columns(3).spacing([12.0, 8.0]).show(ui, |ui| {
                            for (n, what, why, tone) in rows.into_iter().filter(|r| r.0 > 0) {
                                ui.label(RichText::new(core::fmt_int(n)).font(theme::font_sb(16.0)).color(p.text));
                                widgets::badge(ui, what, tone);
                                ui.label(RichText::new(why).size(12.5).color(p.muted));
                                ui.end_row();
                            }
                        });
                        if let Some(s) = &v.space {
                            widgets::banner(ui, Tone::Warn, Icon::Disk, "There may not be enough room", s, |_| {});
                        }
                        if !v.touched.is_empty() {
                            ui.add_space(4.0);
                            widgets::divider(ui);
                            widgets::field_label(ui, "Files that are already here");
                            ui.spacing_mut().interact_size.y = 20.0;
                            ui.spacing_mut().item_spacing.y = 4.0;
                            egui::ScrollArea::vertical().max_height(170.0).auto_shrink([false, true]).show_rows(ui, 20.0, v.touched.len(), |ui, r| {
                                for (change, path) in &v.touched[r] {
                                    let (what, tone) = match change {
                                        core::Change::Replace => ("replaced", Tone::Warn),
                                        core::Change::Keep => ("left alone", Tone::Neutral),
                                        _ => ("saved beside", Tone::Accent),
                                    };
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(util::truncate_start(&crate::cli::printable(&util::short_path(path)), 58)).size(12.5).color(p.text));
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(what).size(12.0).color(widgets::tone(p, tone).0)));
                                    });
                                }
                            });
                        }
                    }
                }
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let ok = matches!(pv.result, Some(Ok(_)));
                    let tight = matches!(&pv.result, Some(Ok(v)) if v.space.is_some());
                    go = widgets::button_i(ui, if tight { "Restore anyway" } else { "Restore now" }, Btn::Primary, ok, Some(Icon::Restore)).clicked();
                    close = widgets::button(ui, "Cancel", Btn::Secondary, true).clicked();
                });
            });
        });
        if go {
            if let Some(mut pv) = self.restore.preview.take() {
                // the preview has shown the space problem, if there is one
                pv.opts.check_space = false;
                let opts = pv.opts;
                self.restore.pick.clear_pw();
                self.spawn(ctx, Kind::Restore, "Restoring your files", None, move |job| core::restore(&opts, job));
            }
        } else if close || m.should_close() {
            pv.cancel.store(true, Ordering::Relaxed);
            self.restore.preview = None;
        }
    }
}

/// The steps for this computer after a restore. Advice only: Carryall never runs them.
fn after_restore_card(ui: &mut Ui, c: &device::Checklist, open: &mut bool) {
    let p = theme::pal(ui);
    let found = device::found_summary(&c.profile);
    let count: usize = c.groups.iter().map(|g| g.steps.len()).sum();
    let summary = format!("{count} steps that suit {}. Carryall never runs them.", c.profile.distro_name);
    widgets::fold(ui, Icon::Steps, "After you restore", &summary, open, |ui| {
        ui.label(RichText::new("A badge marks each command that changes this computer.").size(12.5).color(p.muted));
        if !found.is_empty() {
            ui.label(RichText::new(format!("Found on this computer: {found}")).size(12.5).color(p.muted));
        }
        for g in &c.groups {
            ui.add_space(8.0);
            ui.label(RichText::new(g.title).font(theme::font_sb(13.0)).color(p.accent));
            for (i, s) in g.steps.iter().enumerate() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}. {}", i + 1, s.title)).font(theme::font_sb(14.0)).color(p.text));
                    if s.changes {
                        widgets::badge_i(ui, Icon::Alert, "changes this computer", Tone::Warn);
                    }
                });
                ui.label(RichText::new(&s.detail).size(12.5).color(p.muted));
                if let Some(cmd) = &s.command {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(cmd).monospace().color(p.text));
                        if widgets::button(ui, "Copy", Btn::Ghost, true).clicked() {
                            ui.ctx().copy_text(cmd.clone());
                        }
                    });
                }
                if let Some(src) = s.source {
                    ui.hyperlink_to(RichText::new("Guide").size(12.0), src);
                }
            }
        }
    });
}
