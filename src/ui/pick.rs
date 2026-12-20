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

#[derive(Default)]
pub struct ArchivePick {
    pub path: Option<PathBuf>,
    pub encrypted: bool,
    pub pw: String,
    show_pw: bool,
    pub header: Option<Header>,
    pub error: Option<String>,
    rx: Option<Receiver<Result<Header, String>>>,
}

impl ArchivePick {
    pub fn set(&mut self, ctx: &Context, p: PathBuf) {
        *self = ArchivePick::default();
        self.encrypted = core::is_encrypted(&p);
        self.path = Some(p);
        if !self.encrypted {
            self.load(ctx);
        }
    }

    pub fn load(&mut self, ctx: &Context) {
        let Some(path) = self.path.clone() else { return };
        let pw = self.password();
        let (tx, rx) = channel();
        self.rx = Some(rx);
        self.error = None;
        let c = ctx.clone();
        std::thread::spawn(move || {
            let r = core::read_header(&path, pw.as_deref()).map_err(|e| format!("{e:#}"));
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

    pub fn password(&self) -> Option<String> {
        (self.encrypted && !self.pw.is_empty()).then(|| self.pw.clone())
    }

    /// Draw the card. Returns true when the user picked a new file.
    pub fn ui(&mut self, ui: &mut Ui, ctx: &Context, title: &str, hint: &str) -> bool {
        let p = theme::pal(ui);
        let mut picked = false;
        widgets::card(ui, |ui| {
            widgets::card_title(ui, title, Some(hint));
            ui.horizontal(|ui| {
                let label = self.path.as_ref().map(|p| util::short_path(p)).unwrap_or_else(|| "No file chosen. Pick one or drop it here.".into());
                ui.label(RichText::new(util::truncate_start(&label, 70)).color(if self.path.is_some() { p.text } else { p.muted }));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button_i(ui, "Choose file…", Btn::Secondary, true, Some(Icon::Folder)).clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("Carryall archive", &["zst", "enc"]).add_filter("All files", &["*"]).pick_file() {
                            self.set(ctx, f);
                            picked = true;
                        }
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
                ui.label(RichText::new(format!("{} files · {} · from {} ({}) on {}", core::fmt_int(h.files), core::human(h.bytes), h.hostname, h.user, util::date(h.created_unix))).color(p.muted));
            }
        });
        picked
    }
}
