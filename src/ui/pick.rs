//! "Choose a backup file" card shared by Restore, Verify and Apps: file picker,
//! password prompt for encrypted archives, and a summary once it has been read.

use super::icons::Icon;
use super::theme;
use super::util;
use super::widgets::{self, Btn, Tone};
use crate::core::{self, Header};
use eframe::egui::{self, Context, RichText, Ui};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use zeroize::Zeroize;

#[derive(Default)]
pub struct ArchivePick {
    pub path: Option<PathBuf>,
    pub encrypted: bool,
    pub pw: String,
    show_pw: bool,
    pub header: Option<Header>,
    pub error: Option<String>,
    rx: Option<Receiver<Result<Header, String>>>,
    /// Extra places to look for the earlier backups an incremental backup builds on.
    pub bases: Vec<PathBuf>,
    /// Whether each earlier backup was found (only for incremental backups).
    pub chain: Option<Result<Vec<core::ParentStatus>, String>>,
    chain_rx: Option<Receiver<Result<Vec<core::ParentStatus>, String>>>,
}

impl Drop for ArchivePick {
    fn drop(&mut self) {
        self.pw.zeroize();
    }
}

impl ArchivePick {
    pub fn clear_pw(&mut self) {
        self.pw.zeroize();
    }

    pub fn set(&mut self, ctx: &Context, p: PathBuf) {
        self.pw.zeroize();
        *self = ArchivePick::default();
        self.encrypted = core::is_encrypted(&p);
        self.path = Some(p);
        if !self.encrypted {
            self.load(ctx);
        }
    }

    pub fn load(&mut self, ctx: &Context) {
        let Some(path) = self.path.clone() else { return };
        let pw = self.password().map(zeroize::Zeroizing::new);
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.error = None;
        let c = ctx.clone();
        std::thread::spawn(move || {
            let r = core::read_header(&path, pw.as_deref().map(String::as_str)).map_err(|e| format!("{e:#}"));
            let _ = tx.send(r);
            c.request_repaint();
        });
    }

    /// Returns true when the header was just loaded.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        match rx.try_recv() {
            Ok(Ok(h)) => {
                self.header = Some(h);
                self.rx = None;
                true
            }
            Ok(Err(e)) => {
                self.error = Some(e);
                self.rx = None;
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(_) => {
                self.rx = None;
                false
            }
        }
    }

    pub fn loading(&self) -> bool {
        self.rx.is_some()
    }

    /// An incremental backup whose earlier backups are not all in hand yet: restoring or verifying it would fail.
    pub fn chain_blocking(&self) -> bool {
        let needs = self.header.as_ref().is_some_and(|h| !h.parents.is_empty());
        needs && !matches!(&self.chain, Some(Ok(v)) if v.iter().all(|s| s.found.is_some()))
    }

    fn start_chain(&mut self, ctx: &Context) {
        let (Some(h), Some(path)) = (&self.header, &self.path) else { return };
        let (path, parents, extra, pw) = (path.clone(), h.parents.clone(), self.bases.clone(), self.password().map(zeroize::Zeroizing::new));
        let (tx, rx) = channel();
        self.chain_rx = Some(rx);
        self.chain = None;
        let c = ctx.clone();
        std::thread::spawn(move || {
            let r = core::find_parents(&path, &parents, &extra, pw.as_deref().map(String::as_str)).map_err(|e| format!("{e:#}"));
            let _ = tx.send(r);
            c.request_repaint();
        });
    }

    pub fn password(&self) -> Option<String> {
        (self.encrypted && !self.pw.is_empty()).then(|| self.pw.clone())
    }

    /// Draw the card. Returns true when the user picked a new file.
    pub fn ui(&mut self, ui: &mut Ui, ctx: &Context, title: &str, hint: &str) -> bool {
        let p = theme::pal(ui);
        let mut picked = false;
        if let Some(rx) = &self.chain_rx {
            match rx.try_recv() {
                Ok(r) => {
                    self.chain = Some(r);
                    self.chain_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => {
                    self.chain = Some(Err("Could not look for the earlier backups.".into()));
                    self.chain_rx = None;
                }
            }
        }
        if self.chain.is_none() && self.chain_rx.is_none() && self.header.as_ref().is_some_and(|h| !h.parents.is_empty()) {
            self.start_chain(ctx);
        }
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Archive, title, Some(hint));
            ui.horizontal(|ui| {
                let label = self.path.as_ref().map(|p| util::short_path(p)).unwrap_or_else(|| "No file chosen. Pick one or drop it here.".into());
                ui.label(RichText::new(widgets::fit_path(ui, &label, 155.0)).color(if self.path.is_some() { p.text } else { p.muted }));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button_i(ui, "Choose file…", Btn::Secondary, true, Some(Icon::Folder)).clicked()
                        && let Some(f) = rfd::FileDialog::new().add_filter("Carryall archive", &["zst", "enc"]).add_filter("All files", &["*"]).pick_file() {
                            self.set(ctx, f);
                            picked = true;
                        }
                });
            });
            if self.encrypted && self.header.is_none() {
                ui.add_space(4.0);
                widgets::field_label(ui, "This backup is encrypted. Enter its password");
                let r = widgets::text_input(ui, &mut self.pw, "Password", !self.show_pw);
                let mut go = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.show_pw, "Show password");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::button_i(ui, "Unlock", Btn::Primary, !self.pw.is_empty() && !self.loading(), Some(Icon::Lock)).clicked() {
                            go = true;
                        }
                    });
                });
                if go && !self.pw.is_empty() && !self.loading() {
                    self.load(ctx);
                }
            }
            if self.loading() {
                ui.horizontal(|ui| {
                    widgets::spinner(ui);
                    ui.label(RichText::new(if self.encrypted { "Checking password…" } else { "Reading backup…" }).color(p.muted));
                });
            }
            if let Some(e) = self.error.clone() {
                ui.add_space(4.0);
                widgets::banner(ui, Tone::Err, Icon::Alert, "Can't open this backup", &e, |_| {});
            }
            if let Some(h) = &self.header {
                ui.add_space(6.0);
                widgets::divider(ui);
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    widgets::badge_i(ui, if h.source_os == "windows" { Icon::Windows } else { Icon::Linux }, &format!("Made on {}", util::os_name(&h.source_os)), Tone::Accent);
                    if self.encrypted {
                        widgets::badge_i(ui, Icon::Lock, "Encrypted", Tone::Neutral);
                    }
                    if h.has_apps {
                        widgets::badge_i(ui, Icon::Archive, "Includes app list", Tone::Ok);
                    }
                });
                ui.label(RichText::new(format!("{} · {} · from {} ({}) on {}", core::count_files(h.files), core::human(h.bytes), h.hostname, h.user, util::date(h.created_unix))).color(p.muted));
            }
            let inc = self.header.as_ref().filter(|h| !h.parents.is_empty()).map(|h| (h.parents.len(), h.stored_files, h.stored_bytes));
            if let Some((n, stored_files, stored_bytes)) = inc {
                ui.add_space(6.0);
                widgets::divider(ui);
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    widgets::badge(ui, "Incremental", Tone::Accent);
                    ui.label(RichText::new(format!("This file holds only the new or changed files: {} ({}). The rest is in {n} earlier backup{}, which must be kept with it.", core::count_files(stored_files), core::human(stored_bytes), if n == 1 { "" } else { "s" })).size(12.5).color(p.muted));
                });
                match self.chain.clone() {
                    None => {
                        ui.horizontal(|ui| {
                            widgets::spinner(ui);
                            ui.label(RichText::new("Looking for the earlier backups…").color(p.muted));
                        });
                    }
                    Some(Err(e)) => {
                        widgets::banner(ui, Tone::Err, Icon::Alert, "Can't check the earlier backups", &e, |_| {});
                    }
                    Some(Ok(list)) => {
                        for s in &list {
                            ui.horizontal(|ui| {
                                match &s.found {
                                    Some(_) => widgets::badge_i(ui, Icon::Check, "Found", Tone::Ok),
                                    None => widgets::badge_i(ui, Icon::Alert, "Missing", Tone::Warn),
                                };
                                ui.label(RichText::new(format!("{} · made {}", s.parent.name, util::date(s.parent.created_unix))).size(12.5).color(p.text));
                            });
                        }
                        if list.iter().any(|s| s.found.is_none()) {
                            ui.add_space(2.0);
                            ui.label(RichText::new("Put the missing files in the same folder as this one, or tell Carryall where they are.").size(12.5).color(p.warn));
                            if widgets::button_i(ui, "Look in another folder…", Btn::Secondary, true, Some(Icon::Folder)).clicked()
                                && let Some(f) = rfd::FileDialog::new().pick_folder() {
                                    self.bases.push(f);
                                    self.chain = None;
                                }
                        }
                    }
                }
            }
        });
        picked
    }
}
