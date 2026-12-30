//! "Safe copies": how the newest backup stands against the 3-2-1 rule, and the places that get a copy of it.

use super::icons::Icon;
use super::widgets::{self, Btn, Tone};
use super::{App, Kind, theme, util};
use crate::copies::{self, CopyPlace, Rule};
use crate::core;
use crate::drives::{self, Place, Spot};
use crate::remote::Account;
use crate::settings::Settings;
use eframe::egui::{Align, Context, Layout, RichText, Ui};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Instant;
use zeroize::{Zeroize, Zeroizing};

/// What was found on this computer a moment ago. Looked up on another thread: a network drive may take its time.
#[derive(Clone, Default)]
pub struct Found {
    pub places: Vec<Place>,
    pub unopened: Vec<String>,
    /// What the ticked folders are on.
    pub originals: Vec<Spot>,
    /// The newest backup, its time, and what it is on.
    pub newest: Option<(PathBuf, u64)>,
    pub main: Option<Spot>,
    pub main_far: bool,
    /// For each copy place, in the order of the settings: is it there now, and does it have the newest backup?
    pub copies: Vec<(bool, bool)>,
}

#[derive(Default)]
pub struct State {
    pub found: Option<Found>,
    rx: Option<Receiver<Found>>,
    at: Option<Instant>,
    /// Screenshots show made-up drives.
    fixed: bool,
    accounts: Option<Result<Vec<Account>, String>>,
    accounts_rx: Option<Receiver<Result<Vec<Account>, String>>>,
    add_rx: Option<Receiver<CopyPlace>>,
    pw: String,
}

impl Drop for State {
    fn drop(&mut self) {
        self.pw.zeroize();
    }
}

fn newest(s: &Settings) -> Option<(PathBuf, u64)> {
    let made = s.history.first().map(|h| (h.path.clone(), h.created_unix));
    // one that was made a moment ago may not be in the app's list yet
    let in_folder = s.out_dir.as_ref().and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().filter(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        !n.starts_with('.') && (n.ends_with(".tar.zst") || n.ends_with(".tar.zst.enc"))
    });
    let in_folder = in_folder.filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs()))).max_by_key(|x| x.1);
    let time = |p: &Path| std::fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs());
    match (made, in_folder) {
        (Some(m), Some(f)) => Some(if f.0 != m.0 && f.1 > time(&m.0).unwrap_or(m.1) { f } else { m }),
        (m, f) => m.or(f),
    }
}

fn look(s: &Settings) -> Found {
    let newest = newest(s);
    let name = newest.as_ref().and_then(|n| n.0.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let size = newest.as_ref().and_then(|n| std::fs::metadata(&n.0).ok()).map(|m| m.len());
    let from = newest.as_ref().and_then(|n| n.0.parent()).map(Path::to_path_buf).unwrap_or_default();
    let copies = s.copies.iter().map(|c| {
        if copies::is_folder(&c.to) && Path::new(&c.to).is_dir() {
            let there = std::fs::metadata(Path::new(&c.to).join(&name)).ok().filter(|m| m.is_file()).map(|m| m.len());
            return (true, !name.is_empty() && there.is_some() && (size.is_none() || there == size));
        }
        let known = !name.is_empty() && (c.last == name || crate::auto::was_copied(&from, &name, &c.to));
        (!copies::is_folder(&c.to), known)
    });
    let main = match &newest {
        Some((p, _)) if p.is_file() => Some(drives::at(p)),
        Some(_) => s.last_spot.clone(),
        None => None,
    };
    let mut originals: Vec<Spot> = Vec::new();
    for o in s.sources.iter().filter(|x| x.on).map(|x| drives::at(&x.path)) {
        if !originals.contains(&o) {
            originals.push(o);
        }
    }
    Found { places: drives::find(), unopened: drives::unopened(), originals, main_far: newest.as_ref().is_some_and(|n| drives::far(&n.0)), copies: copies.collect(), main, newest }
}

impl Found {
    pub fn rule(&self, s: &Settings) -> Rule {
        let mut b: Vec<(Spot, bool)> = Vec::new();
        if self.newest.is_some() {
            b.push((self.main.clone().unwrap_or_default(), self.main_far));
        }
        b.extend(s.copies.iter().zip(&self.copies).filter(|(_, f)| f.1).map(|(c, _)| (c.spot.clone(), c.far)));
        copies::rule(&self.originals, &b)
    }

    /// The backup folder is on the drive the files themselves are on.
    pub fn same_drive(&self, dir: &Spot) -> bool {
        self.originals.iter().any(|o| copies::apart(o, dir) == Some(false))
    }
}

impl State {
    pub fn demo(&mut self, f: Found) {
        (self.found, self.fixed) = (Some(f), true);
        self.accounts = Some(Ok(vec![Account { name: "gdrive".into(), service: "Google Drive".into(), far: true }]));
    }

    pub fn poll(&mut self, ctx: &Context, s: &Settings) -> bool {
        match self.accounts_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(a)) => {
                (self.accounts, self.accounts_rx) = (Some(a), None);
                return true;
            }
            Some(Err(TryRecvError::Disconnected)) => {
                (self.accounts, self.accounts_rx) = (Some(Err("Could not check rclone accounts.".into())), None);
                return true;
            }
            _ => {}
        }
        match self.rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(f)) => {
                // the list of copies may have changed while the thread was looking
                if f.copies.len() == s.copies.len() {
                    self.found = Some(f);
                    self.at = Some(Instant::now());
                } else {
                    self.at = None;
                }
                self.rx = None;
                return true;
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.rx = None;
                self.at = Some(Instant::now());
                return true;
            }
            _ => {}
        }
        if !self.fixed && self.rx.is_none() {
            if self.at.is_none_or(|t| t.elapsed().as_secs() >= 5) {
                let (tx, rx) = channel();
                self.rx = Some(rx);
                let (s, c) = (s.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(look(&s));
                    c.request_repaint();
                });
            }
            // a drive that is plugged in shows up without anything being clicked
            ctx.request_repaint_after(std::time::Duration::from_secs(5));
        }
        false
    }

    /// Look again at once, because something was changed.
    pub fn refresh(&mut self) {
        self.at = None;
    }

    fn look_accounts(&mut self, ctx: &Context) {
        let (tx, rx) = channel();
        self.accounts_rx = Some(rx);
        let c = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::remote::accounts().map_err(|e| format!("{e:#}")));
            c.request_repaint();
        });
    }
}

pub(super) fn place_icon(k: drives::Kind) -> Icon {
    match k {
        drives::Kind::Online => Icon::Cloud,
        drives::Kind::Network => Icon::Monitor,
        _ => Icon::Disk,
    }
}

/// The three parts of the rule, each with what it means in plain words.
pub(super) fn rule_rows(ui: &mut Ui, r: &Rule, same_drive: bool) {
    let p = theme::pal(ui);
    let done = r.done();
    let backups = r.copies - 1;
    let rows = [
        ("Three copies", match backups {
            0 => "There are only the originals. Make a backup first.".to_string(),
            1 => "The originals and one backup. One more copy, and a single accident can't take them all.".into(),
            n => format!("The originals and {n} backups."),
        }),
        ("Two kinds of storage", if done[1] {
            "If a drive breaks, the other one still has your files.".into()
        } else if backups == 0 {
            "Keep a backup on something other than this computer's drive, like a USB drive.".into()
        } else if same_drive {
            "Your backup is on the same drive as your files. If it breaks, both are gone.".into()
        } else {
            "It is not certain that your backup is on another drive than your files.".into()
        }),
        ("One copy somewhere else", if done[2] { "Safe even from fire, theft or water at home.".into() } else { "Online, or on a drive you keep in another building.".into() }),
    ];
    for (i, (title, text)) in rows.into_iter().enumerate() {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(eframe::egui::vec2(26.0, 26.0), eframe::egui::Sense::hover());
            let (fg, soft) = widgets::tone(p, if done[i] { Tone::Ok } else { Tone::Warn });
            ui.painter().circle_filled(rect.center(), 13.0, soft);
            super::icons::paint(ui.painter(), rect.shrink(6.0), if done[i] { Icon::Check } else { Icon::X }, fg, soft);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(format!("{title}: {}", if done[i] { "yes" } else { "not yet" })).font(theme::font_sb(14.0)).color(p.text));
                ui.label(RichText::new(text).size(12.5).color(p.muted));
            });
        });
    }
}

impl App {
    /// Keep a copy of every backup at a place that was found.
    fn add_copy(&mut self, ctx: &Context, c: CopyPlace) {
        if copies::is_folder(&c.to) && !Path::new(&c.to).is_dir() {
            // only this folder, never the way to it: that would be this computer's own drive
            if let Err(e) = std::fs::create_dir(&c.to) {
                self.toast(ctx, Tone::Err, format!("Can't save on {}: {e}", c.name));
                return;
            }
        }
        if self.settings.copies.iter().any(|x| x.to == c.to) || self.settings.out_dir.as_deref() == Some(Path::new(&c.to)) {
            self.toast(ctx, Tone::Warn, "Backups are already kept there");
            return;
        }
        self.toast(ctx, Tone::Ok, format!("{} gets a copy of every new backup", c.name));
        self.settings.copies.push(c);
        self.save();
        self.copies.refresh();
    }

    pub(super) fn copies_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        widgets::page_header(ui, "Safe copies", "One backup is good. A second one somewhere else is what saves you when things go really wrong.");
        if self.copies.accounts.is_none() && self.copies.accounts_rx.is_none() && self.demo.is_none() && self.selftest.is_none() {
            self.copies.look_accounts(ctx);
        }
        if let Some(rx) = &self.copies.add_rx {
            match rx.try_recv() {
                Ok(c) => {
                    self.copies.add_rx = None;
                    self.add_copy(ctx, c);
                }
                Err(TryRecvError::Empty) => {}
                Err(_) => self.copies.add_rx = None,
            }
        }
        let Some(found) = self.copies.found.clone() else {
            ui.horizontal(|ui| {
                widgets::spinner(ui);
                ui.label(RichText::new("Looking for your drives…").color(p.muted));
            });
            return;
        };
        let rule = found.rule(&self.settings);
        let same = found.main.as_ref().is_some_and(|m| found.same_drive(m));

        widgets::card(ui, |ui| {
            widgets::card_title(ui, if rule.met() { Icon::ShieldCheck } else { Icon::Shield }, if rule.met() { "Your backup is well protected" } else { "How safe is your newest backup?" }, Some("Experts call this the 3-2-1 rule: three copies, two kinds of storage, one copy somewhere else."));
            rule_rows(ui, &rule, same);
        });

        // ---- the places that get a copy
        let mut remove = None;
        let mut dirty = false;
        let mut copy_now = false;
        if !self.settings.copies.is_empty() {
            let encrypted = found.newest.as_ref().is_some_and(|n| n.0.to_string_lossy().ends_with(".enc"));
            let behind = found.newest.as_ref().is_some_and(|n| n.0.is_file()) && found.copies.iter().any(|c| c.0 && !c.1);
            widgets::card(ui, |ui| {
                widgets::card_title(ui, Icon::Copies, "Every new backup is copied to", Some("This happens by itself after each backup. A drive that isn't connected is skipped. Connect it and open this page, or let the next backup do it."));
                for (i, (c, (there, has))) in self.settings.copies.iter_mut().zip(found.copies.iter().copied()).enumerate() {
                    if i > 0 {
                        widgets::divider(ui);
                    }
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(eframe::egui::vec2(20.0, 20.0), eframe::egui::Sense::hover());
                        super::icons::paint(ui.painter(), rect, place_icon(c.spot.kind), p.muted, p.card);
                        ui.vertical(|ui| {
                            ui.set_max_width((ui.available_width() - 210.0).max(120.0));
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(&c.name).font(theme::font_sb(14.0)).color(p.text));
                            let when = if c.last_unix > 0 { format!("Last copy {}.", util::ago(c.last_unix)) } else { "Nothing copied yet.".into() };
                            let text = if there { when } else { format!("{when} Connect it to copy the newest backup.") };
                            ui.label(RichText::new(text).size(12.5).color(p.muted));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::icon_button(ui, Icon::Trash, &format!("Stop copying to {} (the copies stay)", c.name)).clicked() {
                                remove = Some(i);
                            }
                            match (there, has) {
                                (_, true) => widgets::badge_i(ui, Icon::Check, "Up to date", Tone::Ok),
                                (false, _) => widgets::badge(ui, "Not connected", Tone::Neutral),
                                _ => widgets::badge(ui, "Needs a copy", Tone::Warn),
                            };
                        });
                    });
                    if c.spot.kind != drives::Kind::Online {
                        ui.horizontal(|ui| {
                            ui.add_space(30.0);
                            dirty |= widgets::checkbox_l(ui, &mut c.far, "I keep this one in another building").changed();
                        });
                    }
                }
                if behind {
                    ui.add_space(4.0);
                    widgets::divider(ui);
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if encrypted {
                            widgets::text_input_w(ui, &mut self.copies.pw, "Password of the backup", true, 240.0);
                        }
                        let ok = !encrypted || !self.copies.pw.is_empty();
                        copy_now = widgets::button_i(ui, "Copy the newest backup now", Btn::Primary, ok, Some(Icon::Backup)).clicked();
                    });
                    if encrypted {
                        ui.label(RichText::new("The password is needed to see which earlier backups belong to it.").size(12.5).color(p.muted));
                    }
                }
            });
        }

        // ---- drives and online folders found here
        let mut add: Option<CopyPlace> = None;
        let mut refresh = false;
        let used = |to: &Path| self.settings.out_dir.as_deref().is_some_and(|d| d == to) || self.settings.copies.iter().any(|c| Path::new(&c.to) == to);
        let free_places: Vec<&Place> = found.places.iter().skip(1).filter(|x| !used(&x.folder()) && !used(&x.path)).collect();
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Plus, "Add a drive or an online folder", Some("Plug in a USB drive and it appears here. Folders of Google Drive, OneDrive, Dropbox and Nextcloud appear when their program is set up on this computer."));
            for (i, x) in free_places.iter().enumerate() {
                if i > 0 {
                    widgets::divider(ui);
                }
                let same = found.same_drive(&x.spot);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(eframe::egui::vec2(20.0, 20.0), eframe::egui::Sense::hover());
                    super::icons::paint(ui.painter(), rect, place_icon(x.spot.kind), p.muted, p.card);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 180.0).max(120.0));
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new(&x.name).font(theme::font_sb(14.0)).color(p.text));
                        ui.label(RichText::new(place_text(x, false)).size(12.5).color(p.muted));
                        if same {
                            ui.label(RichText::new("The same drive as your files, so it breaks with them.").size(12.5).color(p.warn));
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button_i(ui, "Keep a copy here", if same { Btn::Ghost } else { Btn::Secondary }, x.problem.is_none(), Some(Icon::Plus)).clicked() {
                            add = Some(CopyPlace { to: x.folder().to_string_lossy().into_owned(), name: x.name.clone(), far: drives::far(&x.path), spot: x.spot.clone(), ..Default::default() });
                        }
                    });
                });
            }
            if free_places.is_empty() {
                ui.label(RichText::new("No other drive is connected now.").color(p.muted));
            }
            for u in &found.unopened {
                ui.label(RichText::new(format!("{u} is plugged in but not opened. Click it once in your file manager, and it appears here.")).size(12.5).color(p.warn));
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if widgets::button_i(ui, "Choose another folder…", Btn::Ghost, self.copies.add_rx.is_none(), Some(Icon::Folder)).clicked()
                    && let Some(f) = rfd::FileDialog::new().pick_folder()
                {
                    let (tx, rx) = channel();
                    let c = ctx.clone();
                    std::thread::spawn(move || {
                        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string());
                        let place = CopyPlace { name, far: drives::far(&f), spot: drives::at(&f), to: f.to_string_lossy().into_owned(), ..Default::default() };
                        let _ = tx.send(place);
                        c.request_repaint();
                    });
                    self.copies.add_rx = Some(rx);
                }
                refresh = widgets::button(ui, "Look again", Btn::Ghost, true).clicked();
            });
        });

        // ---- online accounts
        let mut connect: Option<&'static str> = None;
        let mut help = false;
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Cloud, "Online accounts", Some("Only encrypted backups go online, so the company that stores them can't read your files."));
            match &self.copies.accounts {
                None => {
                    ui.horizontal(|ui| {
                        widgets::spinner(ui);
                        ui.label(RichText::new("Looking…").color(p.muted));
                    });
                }
                Some(Err(e)) if e.starts_with("rclone is not installed") => {
                    ui.label(RichText::new("The easiest way: install the program of your online storage (Google Drive, OneDrive, Dropbox or Nextcloud) and sign in there. Its folder then appears above.").color(p.text));
                    ui.label(RichText::new("Where there is no such program, as for Google Drive on Linux, the free tool rclone does the same. Install it from your app store or rclone.org, then press Look again.").size(12.5).color(p.muted));
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).size(12.5).color(p.warn));
                }
                Some(Ok(list)) => {
                    for a in list {
                        let to = format!("{}:{}", a.name, drives::FOLDER);
                        let used = self.settings.copies.iter().any(|c| c.to.split(':').next() == Some(a.name.as_str()));
                        ui.horizontal(|ui| {
                            let (rect, _) = ui.allocate_exact_size(eframe::egui::vec2(20.0, 20.0), eframe::egui::Sense::hover());
                            super::icons::paint(ui.painter(), rect, Icon::Cloud, p.muted, p.card);
                            ui.vertical(|ui| {
                                ui.set_max_width((ui.available_width() - 180.0).max(120.0));
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.label(RichText::new(&a.service).font(theme::font_sb(14.0)).color(p.text));
                                ui.label(RichText::new(format!("Called {} in rclone", a.name)).size(12.5).color(p.muted));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if used {
                                    widgets::badge_i(ui, Icon::Check, "In use", Tone::Ok);
                                } else if widgets::button_i(ui, "Keep a copy here", Btn::Secondary, true, Some(Icon::Plus)).clicked() {
                                    // a server of one's own may be at home: then the person says whether it is far away
                                    let kind = if a.far { drives::Kind::Online } else { drives::Kind::Network };
                                    add = Some(CopyPlace { to, name: format!("{} ({})", a.service, a.name), far: a.far, spot: Spot { kind, disks: vec![] }, ..Default::default() });
                                }
                            });
                        });
                    }
                    if list.is_empty() {
                        ui.label(RichText::new("No account is set up yet. Your browser opens, and you sign in there. Carryall never sees your password.").color(p.muted));
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for (label, kind) in crate::remote::SIGN_IN {
                            if widgets::button_i(ui, &format!("Sign in to {label}"), Btn::Secondary, true, Some(Icon::Plus)).clicked() {
                                connect = Some(kind);
                            }
                        }
                        help = widgets::button(ui, "Google Drive: open the guide", Btn::Ghost, true).clicked();
                    });
                    ui.label(RichText::new("Google Drive needs a few extra steps that only you can do with your Google account. The guide shows them; afterwards run  rclone config  in a terminal and press Look again.").size(12.5).color(p.muted));
                }
            }
        });
        ui.label(RichText::new("Automatic backups that are already set up keep the places they were given then. Set them up again in Settings to include new ones.").size(12.5).color(p.muted));

        if help {
            ctx.open_url(eframe::egui::OpenUrl::new_tab("https://rclone.org/drive/#making-your-own-client-id"));
        }
        if let Some(i) = remove {
            self.settings.copies.remove(i);
            self.copies.refresh();
            if let Some(f) = &mut self.copies.found
                && i < f.copies.len()
            {
                f.copies.remove(i);
            }
            dirty = true;
        }
        if dirty {
            self.save();
        }
        if refresh {
            self.copies.refresh();
            self.copies.accounts = None;
        }
        if let Some(c) = add {
            self.add_copy(ctx, c);
        }
        if let Some(kind) = connect {
            self.copies.accounts = None;
            self.spawn(ctx, Kind::Connect, "Sign in, in your browser", None, move |job| {
                let name = crate::remote::connect(kind, job)?;
                Ok(core::Report { title: "You are signed in".into(), message: format!("The account is called {name} in rclone. Press “Keep a copy here” next to it to use it."), ..Default::default() })
            });
        }
        if copy_now && let Some((archive, _)) = found.newest {
            let pw = Zeroizing::new(std::mem::take(&mut self.copies.pw));
            let to: Vec<CopyPlace> = self.settings.copies.iter().zip(&found.copies).filter(|(_, f)| f.0 && !f.1).map(|(c, _)| c.clone()).collect();
            self.spawn(ctx, Kind::Copy, "Copying your newest backup", None, move |job| {
                let pw_str = (!pw.is_empty()).then_some(pw.as_str());
                let mut r = core::Report { title: "Copied".into(), path: Some(archive.clone()), ..Default::default() };
                send(&archive, pw_str, &to, &mut r, job)?;
                if r.copied.is_empty() {
                    anyhow::bail!("{}", r.message.trim());
                }
                Ok(r)
            });
        }
    }
}

/// "USB or other removable drive · 41.2 GB free", or why it cannot be used.
pub(super) fn place_text(x: &Place, with_path: bool) -> String {
    let mut t = x.spot.kind.label().to_string();
    if let Some(f) = x.free {
        t.push_str(&format!(" · {} free", core::human(f)));
    }
    if with_path {
        t = format!("{} · {t}", util::short_path(&x.path));
    }
    if let Some(n) = x.problem.as_deref().or(x.note) {
        t.push_str(&format!(". {n}"));
    }
    t
}

/// Copy a finished backup to each place. A copy that does not work never spoils the backup: it is a warning.
pub(super) fn send(archive: &Path, password: Option<&str>, to: &[CopyPlace], r: &mut core::Report, job: &core::Job) -> anyhow::Result<()> {
    for c in to {
        match copies::copy(archive, password, &c.to, job) {
            Ok(m) => {
                job.log(m);
                r.message.push_str(&format!(" {} has a copy.", c.name));
                r.copied.push(c.to.clone());
            }
            Err(e) if job.check().is_err() => return Err(e),
            Err(e) if e.downcast_ref::<copies::Away>().is_some() => r.message.push_str(&format!(" {} isn't connected, so it has no copy yet.", c.name)),
            Err(e) => {
                job.log(format!("{}: {e:#}", c.name));
                r.message.push_str(&format!(" The copy to {} did not work: {e:#}.", c.name));
                r.warnings += 1;
            }
        }
    }
    Ok(())
}
