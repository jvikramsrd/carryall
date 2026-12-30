//! Settings page.

use super::icons::Icon;
use super::widgets::{self, Btn, Tone};
use super::{App, theme, util};
use crate::core::{self, Conflict};
use crate::copies::CopyPlace;
use crate::schedule::{self, Every, NewSchedule};
use crate::settings::{Compression, Settings, ThemePref};
use eframe::egui::{self, Align, Context, Layout, RichText, Ui};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use zeroize::{Zeroize, Zeroizing};

enum SchedMsg {
    /// What is scheduled, and how the newest automatic backup into the backup folder went.
    List(Result<Vec<String>, String>, Option<crate::auto::LastRun>),
    Done(Result<String, String>),
}

/// The "Automatic backups" card: what is scheduled now, and the form for a new schedule.
pub struct Sched {
    started: bool,
    busy: bool,
    list: Option<Result<Vec<String>, String>>,
    last: Option<crate::auto::LastRun>,
    /// How the newest add or remove ended (kept for the self-test).
    done: Option<Result<String, String>>,
    rx: Option<Receiver<SchedMsg>>,
    open: bool,
    name: String,
    /// 0 hourly, 1 daily, 2 weekly
    kind: u8,
    day: u8,
    at: String,
    incremental: bool,
    /// How the backups are locked: 0 not at all, 1 a password kept in the system's password store, 2 a password file
    lock: u8,
    pw: String,
    pw2: String,
    password_file: Option<PathBuf>,
    /// Sets to keep, 0 = all.
    keep: u32,
    /// Days between checks, 0 = never.
    verify_days: u32,
    /// Also copy to the places on the Safe copies page.
    copies: bool,
}

impl Drop for Sched {
    fn drop(&mut self) {
        self.pw.zeroize();
        self.pw2.zeroize();
    }
}

impl Default for Sched {
    fn default() -> Self {
        Sched { started: false, busy: false, list: None, last: None, done: None, rx: None, open: false, name: "carryall".into(), kind: 1, day: 6, at: "02:00".into(), incremental: true, lock: 0, pw: String::new(), pw2: String::new(), password_file: None, keep: 0, verify_days: 7, copies: true }
    }
}

#[derive(Default)]
pub struct State {
    new_pattern: String,
    confirm_clear: bool,
    sched: Sched,
}

impl State {
    /// Self-test: the Settings page has been drawn and asked the scheduler what it has.
    pub fn selftest_ready(&self) -> bool {
        self.sched.started && !self.sched.busy && self.sched.rx.is_none() && self.sched.list.is_some()
    }

    /// Self-test: fill in the form and press "Start automatic backups", as a click does.
    pub fn selftest_add(&mut self, ctx: &Context, name: &str, folders: &[PathBuf], out: &PathBuf) -> Result<(), String> {
        let sc = &mut self.sched;
        (sc.open, sc.name, sc.kind, sc.day, sc.at, sc.done) = (true, name.into(), 2, 6, "03:15".into(), None);
        let n = form_to_schedule(sc, folders, Some(out), true, &[]).map_err(str::to_string)?;
        spawn_add(ctx, sc, n);
        Ok(())
    }

    /// Self-test: press "Remove" next to a schedule.
    pub fn selftest_remove(&mut self, ctx: &Context, name: &str) {
        self.sched.done = None;
        spawn_remove(ctx, &mut self.sched, name.into());
    }

    /// Self-test: how the last add or remove ended, once the page has also refreshed its list.
    pub fn selftest_result(&self) -> Option<&Result<String, String>> {
        if self.sched.busy || self.sched.rx.is_some() { None } else { self.sched.done.as_ref() }
    }

    /// Self-test: the lines the page shows for what is scheduled.
    pub fn selftest_list(&self) -> Vec<String> {
        match &self.sched.list {
            Some(Ok(v)) => v.clone(),
            _ => Vec::new(),
        }
    }

    /// Open the form for a new schedule (asked for on another page).
    pub fn open_schedule(&mut self) {
        self.sched.open = true;
    }

    /// Screenshots: show the form for a new schedule.
    pub fn demo_open_schedule(&mut self) {
        self.sched.open = true;
        self.sched.kind = 2;
        self.sched.day = 6;
        self.sched.lock = 1;
        self.sched.keep = 5;
    }
}

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// What the "Automatic backups" form asks for, as a schedule to create, or the one thing that is wrong with it.
fn form_to_schedule(sc: &Sched, folders: &[PathBuf], out_dir: Option<&PathBuf>, apps: bool, copies: &[CopyPlace]) -> Result<NewSchedule, &'static str> {
    let every = match sc.kind {
        0 => Every::Hourly,
        1 => Every::Daily,
        _ => Every::Weekly(sc.day),
    };
    if !schedule::valid_name(&sc.name) {
        return Err("The name may only have letters, digits, - and _.");
    }
    if folders.is_empty() {
        return Err("Tick at least one folder on the Back up page.");
    }
    let Some(dir) = out_dir else { return Err("Choose where to save backups on the Back up page.") };
    let Ok((hour, minute)) = schedule::parse_at(every, sc.at.trim()) else {
        return Err(if sc.kind == 0 { "The minute must be a number from 0 to 59." } else { "The time must look like 02:30." });
    };
    match sc.lock {
        1 if sc.pw.chars().count() < util::MIN_PW => return Err("Type a password of at least 8 characters."),
        1 if sc.pw != sc.pw2 => return Err("The two passwords are not the same."),
        2 if sc.password_file.is_none() => return Err("Choose the password file."),
        _ => {}
    }
    let copies = if sc.copies { copies } else { &[] };
    if sc.lock == 0 && copies.iter().any(|c| c.spot.kind == crate::drives::Kind::Online || !crate::copies::is_folder(&c.to)) {
        return Err("Only encrypted backups are copied online. Choose a password, or switch the copies off.");
    }
    let copy_to = copies.iter().map(|c| c.to.clone()).collect();
    Ok(NewSchedule { name: sc.name.clone(), dir: dir.clone(), dirs: folders.to_vec(), every, hour, minute, incremental: sc.incremental, full_every: 7, apps, password_file: sc.password_file.clone().filter(|_| sc.lock == 2), keyring: (sc.lock == 1).then(|| sc.name.clone()), keep: sc.keep, verify_days: sc.verify_days, copy_to })
}

fn spawn_list(ctx: &Context, sc: &mut Sched, backups: Option<PathBuf>) {
    let (tx, rx) = channel();
    sc.rx = Some(rx);
    sc.busy = true;
    let c = ctx.clone();
    std::thread::spawn(move || {
        let r = schedule::detect_backend().and_then(schedule::list).map_err(|e| format!("{e:#}"));
        let last = backups.and_then(|d| crate::auto::last_run(&d));
        let _ = tx.send(SchedMsg::List(r, last));
        c.request_repaint();
    });
}

fn spawn_add(ctx: &Context, sc: &mut Sched, n: NewSchedule) {
    let (tx, rx) = channel();
    sc.rx = Some(rx);
    sc.busy = true;
    let c = ctx.clone();
    let pw = Zeroizing::new(std::mem::take(&mut sc.pw));
    sc.pw2.zeroize();
    std::thread::spawn(move || {
        let r = schedule::detect_backend()
            .and_then(|backend| {
                let spec = schedule::make_spec(&n)?;
                if let Some(k) = &n.keyring {
                    crate::keyring::set(k, &pw)?;
                }
                schedule::add(&spec, backend, false)
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(SchedMsg::Done(r));
        c.request_repaint();
    });
}

fn spawn_remove(ctx: &Context, sc: &mut Sched, name: String) {
    let (tx, rx) = channel();
    sc.rx = Some(rx);
    sc.busy = true;
    let c = ctx.clone();
    std::thread::spawn(move || {
        let r = schedule::detect_backend().and_then(|b| schedule::remove(&name, b)).map_err(|e| format!("{e:#}"));
        let _ = tx.send(SchedMsg::Done(r));
        c.request_repaint();
    });
}

impl App {
    pub(super) fn settings_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        widgets::page_header(ui, "Settings", "Changes are saved as you make them");
        let mut dirty = false;
        let mut toast: Option<(Tone, String)> = None;
        // results of the scheduler thread
        if let Some(rx) = &self.settings_state.sched.rx {
            match rx.try_recv() {
                Ok(SchedMsg::List(r, last)) => {
                    self.settings_state.sched.list = Some(r);
                    self.settings_state.sched.last = last;
                    self.settings_state.sched.rx = None;
                    self.settings_state.sched.busy = false;
                }
                Ok(SchedMsg::Done(r)) => {
                    self.settings_state.sched.rx = None;
                    self.settings_state.sched.busy = false;
                    self.settings_state.sched.done = Some(r.clone());
                    match r {
                        Ok(m) => {
                            toast = Some((Tone::Ok, m));
                            self.settings_state.sched.open = false;
                        }
                        Err(e) => toast = Some((Tone::Err, e)),
                    }
                    self.finder.refresh(); // it may save to a folder of its own
                    spawn_list(ctx, &mut self.settings_state.sched, self.settings.out_dir.clone());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => {
                    self.settings_state.sched.rx = None;
                    self.settings_state.sched.busy = false;
                }
            }
        }
        if !self.settings_state.sched.started {
            self.settings_state.sched.started = true;
            if self.demo.is_some() || self.selftest.as_ref().is_some_and(|t| !t.schedule()) {
                // screenshots and the self-test never look at the real scheduler (unless it is the self-test of the scheduler)
                self.settings_state.sched.list = Some(Ok(vec!["carryall  (daily at 02:00)".to_string()]));
                self.settings_state.sched.last = Some(crate::auto::LastRun { at: core::now_unix().saturating_sub(3 * 3600), ok: true, text: "2,410 files (1.9 GB) are covered. 14 new or changed (31.2 MB) were saved as a 28.4 MB archive; the rest stay in the earlier backups this one builds on.".into() });
            } else {
                spawn_list(ctx, &mut self.settings_state.sched, self.settings.out_dir.clone());
            }
        }
        let s = &mut self.settings;

        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Sun, "Appearance", None);
            dirty |= widgets::segmented(ui, &mut s.theme, &[(ThemePref::System, "Match system"), (ThemePref::Light, "Light"), (ThemePref::Dark, "Dark")]);
            ui.add_space(8.0);
            widgets::field_label(ui, "Text size");
            dirty |= widgets::segmented(ui, &mut s.text_scale, &[(100u16, "Normal"), (120, "Large"), (145, "Very large")]);
        });

        let mut enc_changed = false;
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Backup, "Backup defaults", None);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new("Save backups to").font(theme::font_sb(14.0)).color(p.text));
                    let shown = s.out_dir.as_ref().map(|d| util::short_path(d)).unwrap_or_else(|| "Not set".into());
                    ui.label(RichText::new(widgets::fit_path(ui, &shown, 145.0)).size(12.5).color(p.muted));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_i(ui, "Change…", Btn::Secondary, true, Some(Icon::Folder)).clicked()
                        && let Some(f) = rfd::FileDialog::new().pick_folder() {
                            s.out_dir = Some(f);
                            dirty = true;
                        }
                });
            });
            ui.add_space(4.0);
            widgets::divider(ui);
            ui.add_space(4.0);
            ui.label(RichText::new("Warn when the backup drive is almost full").font(theme::font_sb(14.0)).color(p.text));
            ui.label(RichText::new("When less than this much of the drive is free, or the next backup may not fit. Automatic backups show a notice too.").size(12.5).color(p.muted));
            dirty |= widgets::segmented(ui, &mut s.low_space, &[(0u8, "Never"), (5, "5%"), (10, "10%"), (20, "20%")]);
            ui.add_space(4.0);
            widgets::divider(ui);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Compression").font(theme::font_sb(14.0)).color(p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    dirty |= widgets::segmented(ui, &mut s.compression, &[(Compression::Fast, "Fast"), (Compression::Balanced, "Balanced"), (Compression::Smallest, "Smallest")]);
                });
            });
            ui.add_space(4.0);
            widgets::divider(ui);
            ui.add_space(4.0);
            if widgets::switch_row(ui, "Encrypt new backups by default", "You still enter the password each time. It is never saved.", &mut s.encrypt_default) {
                enc_changed = true;
                dirty = true;
            }
            ui.add_space(4.0);
            dirty |= widgets::switch_row(ui, "Include the list of installed apps", "Lets you plan an app install on another system.", &mut s.include_apps);
        });

        let mut sched_add: Option<NewSchedule> = None;
        let mut sched_remove: Option<String> = None;
        let mut sched_open: Option<bool> = None;
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Clock, "Automatic backups", Some("Carryall can back up on a schedule using this computer's own scheduler (systemd or cron on Linux, Task Scheduler on Windows). Only what changed is saved each time."));
            let sc = &mut self.settings_state.sched;
            match &sc.list {
                None => {
                    ui.horizontal(|ui| {
                        widgets::spinner(ui);
                        ui.label(RichText::new("Checking what is scheduled…").color(p.muted));
                    });
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e.as_str()).size(12.5).color(p.warn));
                }
                Some(Ok(items)) if items.is_empty() => {
                    ui.label(RichText::new("Nothing is scheduled.").color(p.muted));
                }
                Some(Ok(items)) => {
                    for it in items {
                        let (head, warning) = match it.split_once(schedule::WARNING) {
                            Some((h, w)) => (h, Some(w)),
                            None => (it.as_str(), None),
                        };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(head).color(p.text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let name = it.split_whitespace().next().unwrap_or("").to_string();
                                if widgets::button_i(ui, "Remove", Btn::Danger, !sc.busy && !name.is_empty(), Some(Icon::Trash)).clicked() {
                                    sched_remove = Some(name);
                                }
                            });
                        });
                        if let Some(w) = warning {
                            ui.label(RichText::new(format!("Warning: {w}")).size(12.5).color(p.warn));
                        }
                    }
                }
            }
            if matches!(&sc.list, Some(Ok(items)) if !items.is_empty()) {
                // Nobody watches a scheduled run, so say how the newest one went.
                let (text, tone) = match &sc.last {
                    None => ("No automatic backup has been saved into the backup folder yet.".to_string(), p.muted),
                    Some(l) if !l.ok => (format!("The last automatic backup failed {}: {}", util::ago(l.at), l.text), p.warn),
                    Some(l) if core::now_unix().saturating_sub(l.at) > 8 * 86_400 => (format!("The last automatic backup was {}. Check that this computer was on and that the schedule above still works.", util::ago(l.at)), p.warn),
                    Some(l) => (format!("Last automatic backup {}: {}", util::ago(l.at), l.text), p.muted),
                };
                ui.add_space(2.0);
                ui.label(RichText::new(text).size(12.5).color(tone));
            }
            ui.add_space(4.0);
            if !sc.open {
                if widgets::button_i(ui, "Set up automatic backups…", Btn::Secondary, !sc.busy, Some(Icon::Clock)).clicked() {
                    sched_open = Some(true);
                }
            } else {
                widgets::divider(ui);
                ui.add_space(4.0);
                let folders: Vec<PathBuf> = s.sources.iter().filter(|x| x.on).map(|x| x.path.clone()).collect();
                egui::Grid::new("sched_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    widgets::field_label(ui, "Name");
                    widgets::text_input_w(ui, &mut sc.name, "carryall", false, 220.0);
                    ui.end_row();
                    widgets::field_label(ui, "How often");
                    widgets::segmented(ui, &mut sc.kind, &[(0u8, "Hourly"), (1, "Daily"), (2, "Weekly")]);
                    ui.end_row();
                    if sc.kind == 2 {
                        widgets::field_label(ui, "On");
                        widgets::segmented(ui, &mut sc.day, &std::array::from_fn::<_, 7, _>(|i| (i as u8, DAYS[i])));
                        ui.end_row();
                    }
                    widgets::field_label(ui, if sc.kind == 0 { "Minute past the hour" } else { "Time (24 hours)" });
                    widgets::text_input_w(ui, &mut sc.at, if sc.kind == 0 { "00:30" } else { "02:00" }, false, 100.0);
                    ui.end_row();
                });
                ui.add_space(4.0);
                widgets::switch_row(ui, "Only save what changed", "Each run builds on the previous one, and a new full backup is made after 7. Leave this on unless you want every run to be complete on its own.", &mut sc.incremental);
                ui.add_space(4.0);
                ui.label(RichText::new(format!("Backs up the {} folder{} ticked on the Back up page into {}. {}", folders.len(), if folders.len() == 1 { "" } else { "s" }, s.out_dir.as_ref().map(|d| util::short_path(d)).unwrap_or_else(|| "(no folder chosen)".into()), if sc.keep == 0 { "Old backups are never deleted." } else { "Older sets are deleted after a good run, never one that a kept backup needs." })).size(12.5).color(p.muted));
                ui.add_space(4.0);
                widgets::divider(ui);
                ui.add_space(4.0);
                egui::Grid::new("sched_grid2").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    widgets::field_label(ui, "Encrypt");
                    widgets::segmented(ui, &mut sc.lock, &[(0u8, "No"), (1, "With a password"), (2, "With a password file")]);
                    ui.end_row();
                    if sc.lock == 1 {
                        widgets::field_label(ui, "Password");
                        widgets::text_input_w(ui, &mut sc.pw, "At least 8 characters", true, 300.0);
                        ui.end_row();
                        widgets::field_label(ui, "Repeat password");
                        widgets::text_input_w(ui, &mut sc.pw2, "Type it again", true, 300.0);
                        ui.end_row();
                    }
                    if sc.lock == 2 {
                        widgets::field_label(ui, "File");
                        let label = sc.password_file.as_ref().map(|f| util::truncate_start(&util::short_path(f), 36)).unwrap_or_else(|| "Choose a file…".into());
                        if widgets::button_i(ui, &label, Btn::Secondary, true, Some(Icon::Lock)).clicked()
                            && let Some(f) = rfd::FileDialog::new().pick_file() {
                                match crate::auto::read_password_file(&f) {
                                    Ok(_) => sc.password_file = Some(f),
                                    Err(e) => toast = Some((Tone::Err, format!("{e:#}"))),
                                }
                            }
                        ui.end_row();
                    }
                    widgets::field_label(ui, "Keep");
                    widgets::segmented(ui, &mut sc.keep, &[(0u32, "Everything"), (3, "3 sets"), (5, "5 sets"), (10, "10 sets")]);
                    ui.end_row();
                    widgets::field_label(ui, "Check for damage");
                    widgets::segmented(ui, &mut sc.verify_days, &[(0u32, "Never"), (7, "Every week"), (30, "Every month")]);
                    ui.end_row();
                });
                ui.add_space(4.0);
                if s.copies.is_empty() {
                    ui.label(RichText::new("To keep a second copy on a USB drive or online, add it on the Safe copies page first.").size(12.5).color(p.muted));
                } else {
                    let names: Vec<&str> = s.copies.iter().map(|c| c.name.as_str()).collect();
                    widgets::switch_row(ui, "Also make the safe copies", &format!("To {}. A drive that isn't connected is skipped until a later backup finds it.", names.join(", ")), &mut sc.copies);
                }
                ui.add_space(4.0);
                let lock = match sc.lock {
                    1 => "The password is kept in this system's own password store, which is open while you are signed in. Keep it somewhere else too: a new computer does not have it.",
                    2 => "A password file is a text file whose first line is the password, readable only by you. It also works while nobody is signed in, but anyone who can read the file can open those backups.",
                    _ => "These backups are not encrypted: anyone who gets the file can read it.",
                };
                ui.label(RichText::new(lock).size(12.5).color(if sc.lock == 0 { p.warn } else { p.muted }));
                ui.label(RichText::new("A set is a full backup and the smaller ones built on it.").size(12.5).color(p.muted));
                ui.add_space(6.0);
                let form = form_to_schedule(sc, &folders, s.out_dir.as_ref(), s.include_apps, &s.copies);
                ui.horizontal_wrapped(|ui| {
                    if widgets::button_i(ui, "Start automatic backups", Btn::Primary, form.is_ok() && !sc.busy, Some(Icon::Check)).clicked()
                        && let Ok(n) = &form {
                            sched_add = Some(n.clone());
                        }
                    if widgets::button(ui, "Cancel", Btn::Ghost, true).clicked() {
                        sched_open = Some(false);
                    }
                    if let Err(m) = form {
                        ui.label(RichText::new(m).size(12.5).color(p.warn));
                    }
                });
            }
        });
        if let Some(o) = sched_open {
            self.settings_state.sched.open = o;
            if !o {
                self.settings_state.sched.pw.zeroize();
                self.settings_state.sched.pw2.zeroize();
            }
        }
        if self.settings_state.sched.lock != 1 && (!self.settings_state.sched.pw.is_empty() || !self.settings_state.sched.pw2.is_empty()) {
            self.settings_state.sched.pw.zeroize();
            self.settings_state.sched.pw2.zeroize();
        }
        if let Some(n) = sched_add {
            spawn_add(ctx, &mut self.settings_state.sched, n);
        }
        if let Some(name) = sched_remove {
            spawn_remove(ctx, &mut self.settings_state.sched, name);
        }
        let s = &mut self.settings;

        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Filter, "Skipped files", Some("Names matching these patterns are left out of backups. * matches anything, ? matches one character."));
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                for (i, pat) in s.excludes.iter().enumerate() {
                    let r = widgets::badge(ui, &format!("{pat}  ×"), widgets::Tone::Neutral);
                    let r = ui.interact(r.rect, r.id.with("x"), eframe::egui::Sense::click()).on_hover_cursor(eframe::egui::CursorIcon::PointingHand).on_hover_text("Click to remove");
                    if r.clicked() {
                        remove = Some(i);
                    }
                }
            });
            if let Some(i) = remove {
                s.excludes.remove(i);
                dirty = true;
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let w = ui.available_width() - 110.0;
                let r = widgets::text_input_w(ui, &mut self.settings_state.new_pattern, "Add a pattern, like *.log", false, w);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(eframe::egui::Key::Enter));
                let pat = self.settings_state.new_pattern.trim().to_string();
                if (widgets::button_i(ui, "Add", Btn::Secondary, !pat.is_empty(), Some(Icon::Plus)).clicked() || (enter && !pat.is_empty())) && !s.excludes.contains(&pat) {
                    s.excludes.push(pat);
                    self.settings_state.new_pattern.clear();
                    dirty = true;
                }
            });
            if widgets::button(ui, "Reset to defaults", Btn::Ghost, true).clicked() {
                s.excludes = core::default_excludes();
                dirty = true;
            }
        });

        let mut conflict_changed = false;
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Restore, "Restore default", None);
            ui.horizontal(|ui| {
                ui.label(RichText::new("When a file already exists").font(theme::font_sb(14.0)).color(p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    conflict_changed = widgets::segmented(ui, &mut s.conflict, &[(Conflict::Overwrite, "Replace"), (Conflict::Skip, "Keep mine"), (Conflict::KeepBoth, "Keep both")]);
                    dirty |= conflict_changed;
                });
            });
        });

        let mut forget = false;
        let mut open_dir = false;
        let mut shortcuts = false;
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Lock, "Your data", Some("Carryall has no account and sends nothing anywhere. Files go only where you save them."));
            if let Some(f) = Settings::file() {
                ui.label(RichText::new(util::short_path(&f)).monospace().size(12.0).color(p.faint));
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if widgets::button_i(ui, "Open settings folder", Btn::Secondary, true, Some(Icon::Reveal)).clicked() {
                    open_dir = true;
                }
                let label = if self.settings_state.confirm_clear { "Click again to clear history" } else { "Clear history" };
                if widgets::button_i(ui, label, Btn::Danger, !s.history.is_empty(), Some(Icon::Trash)).clicked() {
                    if self.settings_state.confirm_clear {
                        forget = true;
                    }
                    self.settings_state.confirm_clear = !self.settings_state.confirm_clear;
                }
            });
        });

        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Info, "About", None);
            ui.label(RichText::new(format!("Carryall {}", env!("CARGO_PKG_VERSION"))).font(theme::font_sb(14.0)).color(p.text));
            ui.label(RichText::new("Free and open source (GPL-3.0), by Jyothi Vikrama Simha Reddy Dirisinapu. Backups are plain tar + zstd files; encrypted ones use Argon2id and XChaCha20-Poly1305.").size(12.5).color(p.muted));
            ui.add_space(4.0);
            if widgets::button_i(ui, "Keyboard shortcuts", Btn::Secondary, true, Some(Icon::Keyboard)).clicked() {
                shortcuts = true;
            }
            if widgets::button_i(ui, "Licences", Btn::Secondary, true, Some(Icon::Archive)).clicked() {
                self.licenses_open = true;
            }
        });

        if enc_changed {
            self.backup.encrypt = self.settings.encrypt_default;
            if !self.backup.encrypt {
                self.backup.clear_pw();
            }
        }
        if conflict_changed {
            self.restore.conflict = self.settings.conflict;
        }
        if let Some((t, m)) = toast {
            self.toast(ctx, t, m);
        }
        if dirty {
            self.save();
        }
        if forget {
            self.settings.forget_all();
            self.save();
        }
        if open_dir
            && let Some(d) = Settings::dir() {
                let _ = std::fs::create_dir_all(&d);
                util::reveal(&d);
            }
        if shortcuts {
            self.shortcuts_open = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(kind: u8, at: &str) -> Sched {
        let mut s = Sched::default();
        s.kind = kind;
        s.at = at.into();
        s
    }

    #[test]
    fn the_form_asks_for_a_password_it_can_use() {
        let (folders, out) = (vec![PathBuf::from("Docs")], PathBuf::from("Backups"));
        let nas = [CopyPlace { to: "nas:backups".into(), ..Default::default() }];
        let ask = |f: &Sched| form_to_schedule(f, &folders, Some(&out), true, &nas);
        let mut f = form(1, "02:00");
        assert!(ask(&f).unwrap_err().contains("Only encrypted"));
        f.lock = 1;
        f.pw = "short".into();
        assert!(ask(&f).unwrap_err().contains("at least 8"));
        (f.pw, f.pw2) = ("long-enough".into(), "long-enoughh".into());
        assert!(ask(&f).unwrap_err().contains("not the same"));
        f.pw2 = f.pw.clone();
        f.keep = 5;
        let n = ask(&f).unwrap();
        assert_eq!((n.keyring.as_deref(), n.password_file.is_none(), n.keep, n.copy_to), (Some("carryall"), true, 5, vec!["nas:backups".to_string()]));
        (f.copies, f.lock) = (false, 0);
        assert!(ask(&f).unwrap().copy_to.is_empty());
        f.lock = 2;
        assert!(ask(&f).unwrap_err().contains("Choose the password file"));
    }

    #[test]
    fn the_form_becomes_the_same_schedule_the_command_line_makes() {
        let folders = vec![PathBuf::from("Docs")];
        let out = PathBuf::from("Backups");
        let n = form_to_schedule(&form(1, "02:00"), &folders, Some(&out), true, &[]).unwrap();
        assert_eq!((n.every, n.hour, n.minute, n.name.as_str(), n.full_every, n.incremental, n.apps), (Every::Daily, 2, 0, "carryall", 7, true, true));
        // hourly takes the minute alone or as the form's old 00:MM
        for (text, minute) in [("30", 30), ("00:30", 30), (" 5 ", 5), ("0", 0)] {
            let n = form_to_schedule(&form(0, text), &folders, Some(&out), false, &[]).unwrap();
            assert_eq!((n.every, n.minute, n.apps), (Every::Hourly, minute, false), "{text:?}");
        }
        let mut weekly = form(2, "23:59");
        weekly.day = 3;
        assert_eq!(form_to_schedule(&weekly, &folders, Some(&out), true, &[]).unwrap().every, Every::Weekly(3));
        // each mistake says what is wrong
        assert!(form_to_schedule(&form(0, "60"), &folders, Some(&out), true, &[]).unwrap_err().contains("0 to 59"));
        assert!(form_to_schedule(&form(1, "2:5x"), &folders, Some(&out), true, &[]).unwrap_err().contains("02:30"));
        assert!(form_to_schedule(&form(1, "24:00"), &folders, Some(&out), true, &[]).is_err());
        assert!(form_to_schedule(&form(1, "02:00"), &[], Some(&out), true, &[]).unwrap_err().contains("Tick at least one folder"));
        assert!(form_to_schedule(&form(1, "02:00"), &folders, None, true, &[]).unwrap_err().contains("where to save"));
        let mut bad = form(1, "02:00");
        bad.name = "my backups".into();
        assert!(form_to_schedule(&bad, &folders, Some(&out), true, &[]).unwrap_err().contains("letters, digits"));
        // and the schedule it describes is the command a scheduler runs, with a password file when one is chosen
        let dir = std::env::temp_dir().join(format!("pb-form-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Docs")).unwrap();
        let mut n = form_to_schedule(&form(1, "02:00"), &[dir.join("Docs")], Some(&dir.join("out")), true, &[]).unwrap();
        let spec = schedule::make_spec(&n).unwrap();
        assert_eq!(&spec.args[..2], ["auto-backup", "--dir"], "{:?}", spec.args);
        assert!(spec.args.iter().any(|a| a == "--name") && !spec.args.iter().any(|a| a == "--password-file" || a == "--no-incremental" || a == "--no-apps"));
        n.incremental = false;
        n.apps = false;
        let spec = schedule::make_spec(&n).unwrap();
        assert!(spec.args.iter().any(|a| a == "--no-incremental") && spec.args.iter().any(|a| a == "--no-apps"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
