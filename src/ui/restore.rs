//! Restore page.

use super::icons::Icon;
use super::pick::ArchivePick;
use super::widgets::{self, Btn, Tone};
use super::{App, Kind, Page, theme, util};
use crate::core::{self, Conflict, RestoreOptions};
use crate::device;
use crate::settings::Settings;
use eframe::egui::{Align, Context, Layout, RichText, Ui};
use std::path::PathBuf;

pub struct State {
    pub pick: ArchivePick,
    labels_on: Vec<(String, bool)>,
    standard: bool,
    dest: PathBuf,
    conflict: Conflict,
    /// Write "Apps from <computer>.md" next to the restored files.
    app_list: bool,
}

impl State {
    pub fn new(s: &Settings) -> Self {
        State {
            pick: ArchivePick::default(),
            labels_on: Vec::new(),
            standard: true,
            dest: dirs::document_dir().or_else(dirs::home_dir).unwrap_or_default().join("Restored from backup"),
            conflict: s.conflict,
            app_list: true,
        }
    }

    pub fn demo_load(&mut self, path: PathBuf, header: core::Header) {
        self.pick.path = Some(path);
        self.pick.encrypted = true;
        self.labels_on = header.labels.iter().map(|l| (l.name.clone(), true)).collect();
        self.pick.header = Some(header);
    }

    pub fn poll(&mut self) -> bool {
        if self.pick.poll() {
            self.labels_on = self.pick.header.as_ref().map(|h| h.labels.iter().map(|l| (l.name.clone(), true)).collect()).unwrap_or_default();
            return true;
        }
        false
    }
}

impl App {
    /// The summary and the button, pinned under the page so they are always in reach.
    pub(super) fn restore_bar(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        let Some(h) = self.restore.pick.header.clone() else { return };
        let mut start: Option<RestoreOptions> = None;
        let selected: Vec<String> = self.restore.labels_on.iter().filter(|l| l.1).map(|l| l.0.clone()).collect();
        let (n, files, bytes) = h.labels.iter().filter(|l| selected.contains(&l.name)).fold((0, 0u64, 0u64), |a, l| (a.0 + 1, a.1 + l.files, a.2 + l.bytes));
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(format!("{n} folder{} selected", if n == 1 { "" } else { "s" })).font(theme::font_sb(14.0)).color(p.text));
                ui.label(RichText::new(if n == 0 { "Tick at least one folder.".to_string() } else { format!("{} · {}", core::count_files(files), core::human(bytes)) }).size(12.5).color(if n == 0 { p.warn } else { p.muted }));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button_i(ui, "Restore", Btn::Primary, n > 0 && !self.restore.pick.chain_blocking(), Some(Icon::Restore)).clicked() {
                    let all = selected.len() == h.labels.len();
                    let opts = RestoreOptions {
                        archive: self.restore.pick.path.clone().unwrap_or_default(),
                        dest: self.restore.dest.clone(),
                        standard: self.restore.standard,
                        password: self.restore.pick.password(),
                        labels: (!all).then_some(selected.clone()),
                        conflict: self.restore.conflict,
                        save_app_list: h.has_apps && self.restore.app_list,
                        bases: self.restore.pick.bases.clone(),
                    };
                    self.settings.conflict = opts.conflict;
                    let _ = self.settings.save();
                    start = Some(opts);
                }
            });
        });
        if let Some(opts) = start.take() {
            self.spawn(ctx, Kind::Restore, "Restoring your files", None, move |job| core::restore(&opts, job));
        }
    }

    pub(super) fn restore_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        widgets::page_header(ui, "Restore", "Bring your files back from a Carryall file made on Windows or Linux.");
        self.restore.pick.ui(ui, ctx, "Backup file", "Choose the file you made with Carryall, or drop it on this window.");

        let Some(h) = self.restore.pick.header.clone() else { return };

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "What to restore", None);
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
                    widgets::checkbox(ui, on);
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
            widgets::card_title(ui, "Where to put it", None);
            widgets::segmented(ui, &mut self.restore.standard, &[(true, "This computer's own folders"), (false, "One folder I choose")]);
            ui.add_space(2.0);
            let text = if self.restore.standard {
                "Documents, Pictures, Music, Videos, Desktop and Downloads go into your own folders, and keys and app data go back where their programs look for them. Anything else goes to the folder below."
            } else {
                "Everything is placed in the folder below, one subfolder per backed-up folder."
            };
            ui.label(RichText::new(text).size(12.5).color(p.muted));
            ui.horizontal(|ui| {
                ui.label(RichText::new(util::truncate_start(&util::short_path(&self.restore.dest), 56)).color(p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_i(ui, "Change…", Btn::Secondary, true, Some(Icon::Folder)).clicked() {
                        if let Some(f) = rfd::FileDialog::new().pick_folder() {
                            self.restore.dest = f;
                        }
                    }
                });
            });
        });

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "If a file already exists", None);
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

        if let Some(plan) = open_apps {
            if let Some(path) = self.restore.pick.path.clone() {
                let pw = self.restore.pick.pw.clone();
                self.apps.use_backup_pw(ctx, path, pw, plan);
                self.go(ctx, Page::Apps);
            }
        }
        after_restore_card(ui);
    }
}

/// The steps for this computer after a restore. Advice only: Carryall never runs them.
fn after_restore_card(ui: &mut Ui) {
    let p = theme::pal(ui);
    let c = device::this_computer();
    let found = device::found_summary(&c.profile);
    widgets::card(ui, |ui| {
        widgets::card_title(ui, "After you restore", Some("Carryall never runs these steps. A badge marks each command that changes this computer."));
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
