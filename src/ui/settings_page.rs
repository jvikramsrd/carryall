//! Settings page.

use super::icons::Icon;
use super::widgets::{self, Btn, Tone};
use super::{App, theme, util};
use crate::core::{self, Conflict};
use crate::schedule::{self, Every, NewSchedule};
use crate::settings::{Compression, Settings, ThemePref};
use eframe::egui::{self, Align, Context, Layout, RichText, Ui};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

enum SchedMsg {
    List(Result<Vec<String>, String>),
    Done(Result<String, String>),
}

/// The "Automatic backups" card: what is scheduled now, and the form for a new schedule.
pub struct Sched {
    started: bool,
    busy: bool,
    list: Option<Result<Vec<String>, String>>,
    rx: Option<Receiver<SchedMsg>>,
    open: bool,
    name: String,
    /// 0 hourly, 1 daily, 2 weekly
    kind: u8,
    day: u8,
    at: String,
    incremental: bool,
    password_file: Option<PathBuf>,
}

impl Default for Sched {
    fn default() -> Self {
        Sched { started: false, busy: false, list: None, rx: None, open: false, name: "carryall".into(), kind: 1, day: 6, at: "02:00".into(), incremental: true, password_file: None }
    }
}

#[derive(Default)]
pub struct State {
    new_pattern: String,
    confirm_clear: bool,
    sched: Sched,
}

impl State {
    /// Screenshots: show the form for a new schedule.
    pub fn demo_open_schedule(&mut self) {
        self.sched.open = true;
        self.sched.kind = 2;
        self.sched.day = 6;
    }
}

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn spawn_list(ctx: &Context, sc: &mut Sched) {
    let (tx, rx) = channel();
    sc.rx = Some(rx);
    sc.busy = true;
    let c = ctx.clone();
    std::thread::spawn(move || {
        let r = schedule::detect_backend().and_then(schedule::list).map_err(|e| format!("{e:#}"));
        let _ = tx.send(SchedMsg::List(r));
        c.request_repaint();
    });
}

fn spawn_add(ctx: &Context, sc: &mut Sched, n: NewSchedule) {
    let (tx, rx) = channel();
    sc.rx = Some(rx);
    sc.busy = true;
    let c = ctx.clone();
    std::thread::spawn(move || {
        let r = schedule::make_spec(&n).and_then(|spec| schedule::add(&spec, schedule::detect_backend()?, false)).map_err(|e| format!("{e:#}"));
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
        widgets::page_header(ui, "Settings", "Changes are saved as you make them.");
        let mut dirty = false;
        let mut toast: Option<(Tone, String)> = None;
        // results of the scheduler thread
        if let Some(rx) = &self.settings_state.sched.rx {
            match rx.try_recv() {
                Ok(SchedMsg::List(r)) => {
                    self.settings_state.sched.list = Some(r);
                    self.settings_state.sched.rx = None;
                    self.settings_state.sched.busy = false;
                }
                Ok(SchedMsg::Done(r)) => {
                    self.settings_state.sched.rx = None;
                    self.settings_state.sched.busy = false;
                    match r {
                        Ok(m) => {
                            toast = Some((Tone::Ok, m));
                            self.settings_state.sched.open = false;
                        }
                        Err(e) => toast = Some((Tone::Err, e)),
                    }
                    spawn_list(ctx, &mut self.settings_state.sched);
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
            if self.demo.is_some() || self.selftest.is_some() {
                // screenshots and the self-test never look at the real scheduler
                self.settings_state.sched.list = Some(Ok(vec!["carryall  (daily at 02:00)".to_string()]));
            } else {
                spawn_list(ctx, &mut self.settings_state.sched);
            }
        }
        let s = &mut self.settings;

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Appearance", None);
            dirty |= widgets::segmented(ui, &mut s.theme, &[(ThemePref::System, "Match system"), (ThemePref::Light, "Light"), (ThemePref::Dark, "Dark")]);
        });

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Backup defaults", None);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new("Save backups to").font(theme::font_sb(14.0)).color(p.text));
                    let shown = s.out_dir.as_ref().map(|d| util::short_path(d)).unwrap_or_else(|| "Not set".into());
                    ui.label(RichText::new(util::truncate_start(&shown, 60)).size(12.5).color(p.muted));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button_i(ui, "Change…", Btn::Secondary, true, Some(Icon::Folder)).clicked() {
                        if let Some(f) = rfd::FileDialog::new().pick_folder() {
                            s.out_dir = Some(f);
                            dirty = true;
                        }
                    }
                });
            });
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
            dirty |= widgets::switch_row(ui, "Encrypt new backups by default", "You still enter the password each time. It is never saved.", &mut s.encrypt_default);
            ui.add_space(4.0);
            dirty |= widgets::switch_row(ui, "Include the list of installed apps", "Lets you plan an app install on another system.", &mut s.include_apps);
        });

        let mut sched_add: Option<NewSchedule> = None;
        let mut sched_remove: Option<String> = None;
        let mut sched_open: Option<bool> = None;
        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Automatic backups", Some("Carryall can back up on a schedule using this computer's own scheduler (systemd or cron on Linux, Task Scheduler on Windows). Only what changed is saved each time."));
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
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(it.as_str()).color(p.text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let name = it.split_whitespace().next().unwrap_or("").to_string();
                                if widgets::button_i(ui, "Remove", Btn::Danger, !sc.busy && !name.is_empty(), Some(Icon::Trash)).clicked() {
                                    sched_remove = Some(name);
                                }
                            });
                        });
                    }
                }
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
                        ui.horizontal_wrapped(|ui| {
                            for (i, d) in DAYS.iter().enumerate() {
                                if ui.selectable_label(sc.day == i as u8, *d).clicked() {
                                    sc.day = i as u8;
                                }
                            }
                        });
                        ui.end_row();
                    }
                    widgets::field_label(ui, if sc.kind == 0 { "Minute past the hour" } else { "Time (24 hours)" });
                    widgets::text_input_w(ui, &mut sc.at, if sc.kind == 0 { "00:30" } else { "02:00" }, false, 100.0);
                    ui.end_row();
                });
                ui.add_space(4.0);
                widgets::switch_row(ui, "Only save what changed", "Each run builds on the previous one, and a new full backup is made after 7. Leave this on unless you want every run to be complete on its own.", &mut sc.incremental);
                ui.add_space(4.0);
                ui.label(RichText::new(format!("Backs up the {} folder{} ticked on the Back up page into {}. Old backups are never deleted automatically.", folders.len(), if folders.len() == 1 { "" } else { "s" }, s.out_dir.as_ref().map(|d| util::short_path(d)).unwrap_or_else(|| "(no folder chosen)".into()))).size(12.5).color(p.muted));
                ui.add_space(4.0);
                ui.label(RichText::new(match &sc.password_file {
                    Some(f) => format!("Encrypted with the password in {}", util::short_path(f)),
                    None => "These backups are not encrypted.".to_string(),
                }).size(12.5).color(if sc.password_file.is_some() { p.ok } else { p.warn }));
                ui.horizontal(|ui| {
                    if widgets::button_i(ui, if sc.password_file.is_some() { "Use another password file…" } else { "Encrypt with a password file…" }, Btn::Ghost, true, Some(Icon::Lock)).clicked() {
                        if let Some(f) = rfd::FileDialog::new().pick_file() {
                            match crate::auto::read_password_file(&f) {
                                Ok(_) => sc.password_file = Some(f),
                                Err(e) => toast = Some((Tone::Err, format!("{e:#}"))),
                            }
                        }
                    }
                    if sc.password_file.is_some() && widgets::button(ui, "Don't encrypt", Btn::Ghost, true).clicked() {
                        sc.password_file = None;
                    }
                });
                ui.label(RichText::new("A password file is a text file whose first line is the password, readable only by you. Nobody is there to type it when a scheduled backup runs, and anyone who can read the file can open those backups.").size(12.0).color(p.faint));
                ui.add_space(6.0);
                let time = schedule::parse_time(&if sc.kind == 0 { format!("00:{}", sc.at.trim().trim_start_matches("00:")) } else { sc.at.clone() });
                let problem = if !schedule::valid_name(&sc.name) {
                    Some("The name may only have letters, digits, - and _.")
                } else if folders.is_empty() {
                    Some("Tick at least one folder on the Back up page.")
                } else if s.out_dir.is_none() {
                    Some("Choose where to save backups on the Back up page.")
                } else if time.is_err() {
                    Some("The time must look like 02:30.")
                } else {
                    None
                };
                ui.horizontal(|ui| {
                    if widgets::button_i(ui, "Start automatic backups", Btn::Primary, problem.is_none() && !sc.busy, Some(Icon::Check)).clicked() {
                        if let (Ok((hour, minute)), Some(dir)) = (time, s.out_dir.clone()) {
                            let every = match sc.kind {
                                0 => Every::Hourly,
                                1 => Every::Daily,
                                _ => Every::Weekly(sc.day),
                            };
                            sched_add = Some(NewSchedule { name: sc.name.clone(), dir, dirs: folders.clone(), every, hour, minute, incremental: sc.incremental, full_every: 7, apps: s.include_apps, password_file: sc.password_file.clone() });
                        }
                    }
                    if widgets::button(ui, "Cancel", Btn::Ghost, true).clicked() {
                        sched_open = Some(false);
                    }
                    if let Some(m) = problem {
                        ui.label(RichText::new(m).size(12.5).color(p.warn));
                    }
                });
            }
        });
        if let Some(o) = sched_open {
            self.settings_state.sched.open = o;
        }
        if let Some(n) = sched_add {
            spawn_add(ctx, &mut self.settings_state.sched, n);
        }
        if let Some(name) = sched_remove {
            spawn_remove(ctx, &mut self.settings_state.sched, name);
        }
        let s = &mut self.settings;

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Skipped files", Some("Names matching these patterns are left out of backups. * matches anything, ? matches one character."));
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

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Restore default", None);
            ui.horizontal(|ui| {
                ui.label(RichText::new("When a file already exists").font(theme::font_sb(14.0)).color(p.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    dirty |= widgets::segmented(ui, &mut s.conflict, &[(Conflict::Overwrite, "Replace"), (Conflict::Skip, "Keep mine"), (Conflict::KeepBoth, "Keep both")]);
                });
            });
        });

        let mut forget = false;
        let mut open_dir = false;
        let mut shortcuts = false;
        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Your data", Some("Carryall has no account and sends nothing anywhere. Files go only where you save them."));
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
            widgets::card_title(ui, "About", None);
            ui.label(RichText::new(format!("Carryall {}", env!("CARGO_PKG_VERSION"))).font(theme::font_sb(14.0)).color(p.text));
            ui.label(RichText::new("Free and open source (MIT). Backups are plain tar + zstd files; encrypted ones use Argon2id and XChaCha20-Poly1305.").size(12.5).color(p.muted));
            ui.add_space(4.0);
            if widgets::button_i(ui, "Keyboard shortcuts", Btn::Secondary, true, Some(Icon::Keyboard)).clicked() {
                shortcuts = true;
            }
        });

        if let Some((t, m)) = toast {
            self.toast(ctx, t, m);
        }
        if dirty {
            self.save();
        }
        if forget {
            self.settings.history.clear();
            self.save();
        }
        if open_dir {
            if let Some(d) = Settings::dir() {
                let _ = std::fs::create_dir_all(&d);
                util::reveal(&d);
            }
        }
        if shortcuts {
            self.shortcuts_open = true;
        }
    }
}
