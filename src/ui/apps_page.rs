//! Apps page: take the list of apps from a computer or backup and plan how to
//! get them (or good alternatives) onto another system.

use super::icons::{self, Icon};
use super::pick::ArchivePick;
use super::theme::{self, Pal};
use super::widgets::{self, Btn, Tone};
use super::{App, util};
use crate::apps::{self, Inventory};
use crate::core;
use crate::catalog;
use crate::plan::{self, Choice, Kind as PKind, PlanItem, ScriptOpts, Shell, Target};
use eframe::egui::{self, Align, Context, Layout, RichText, Ui};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Src {
    #[default]
    ThisPc,
    Backup,
    File,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanKind {
    Source,
    Local,
}

struct ScanOut {
    kind: ScanKind,
    inv: Inventory,
    target: Option<Target>,
}

type AppsRx = Receiver<Result<Option<Inventory>, String>>;
type FileRx = Receiver<Result<Inventory, String>>;
type CheckSnap = Vec<(bool, Option<(String, String)>)>;
type CheckRx = Receiver<(Vec<PlanItem>, usize, CheckSnap)>;

#[derive(Default)]
pub struct State {
    src: Src,
    pub inv: Option<Inventory>,
    local: Option<Inventory>,
    local_target: Option<Target>,
    scan: Option<(ScanKind, u64, Receiver<ScanOut>)>,
    pub pick: ArchivePick,
    apps_rx: Option<(u64, AppsRx)>,
    file_rx: Option<(u64, FileRx)>,
    target_key: String,
    pub items: Vec<PlanItem>,
    check: Option<(u64, CheckRx, Arc<Mutex<String>>)>,
    /// Monotonic generation bumped on source/target switches so stale background results are ignored.
    epoch: u64,
    /// When availability was last checked against the repositories (Unix time).
    checked_at: Option<u64>,
    note: Option<String>,
    dry_run: bool,
    show_script: bool,
    show_unknown: bool,
    /// Show the full source picker even though a list is loaded.
    change_source: bool,
    /// The optional "install on another system" section. Closed unless the user opens it.
    plan_open: bool,
    /// Scroll down to the install section the next time it is drawn (just opened).
    scroll_to_plan: bool,
    /// Also list libraries, drivers and system components.
    show_all: bool,
    listed: Vec<plan::Listed>,
    /// How many libraries and system components are left out of `listed`.
    hidden: usize,
    listed_key: String,
    list_filter: String,
    plan_filter: String,
    error: Option<String>,
}

enum Act {
    Scan,
    SaveList,
    SaveMarkdown,
    CopyList,
    TogglePlan,
    ChooseFile,
    Target(String),
    Check,
    CopyScript,
    SaveScript,
    SaveReport,
    Select(bool),
}

fn target_options() -> Vec<(String, String)> {
    let mut v = vec![("local".to_string(), "This computer".to_string())];
    v.extend(plan::PRESETS.iter().map(|p| (p.key.to_string(), p.label.to_string())));
    v
}

impl State {
    fn key(&self) -> &str {
        if self.target_key.is_empty() { "local" } else { &self.target_key }
    }

    fn target(&self) -> Option<Target> {
        if self.key() == "local" { self.local_target.clone() } else { plan::preset_target(self.key()) }
    }

    fn bump(&mut self) -> u64 {
        self.epoch = self.epoch.wrapping_add(1);
        self.check = None;
        self.epoch
    }

    fn start_scan(&mut self, ctx: &Context, kind: ScanKind) {
        let epoch = if kind == ScanKind::Source { self.bump() } else { self.epoch };
        let (tx, rx) = channel();
        let need_target = self.local_target.is_none();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let inv = apps::scan();
            let target = need_target.then(plan::local_target);
            let _ = tx.send(ScanOut { kind, inv, target });
            c.request_repaint();
        });
        self.scan = Some((kind, epoch, rx));
        self.error = None;
    }

    /// Keep the readable list in step with the loaded inventory (cheap check, recomputed only on change).
    fn refresh_listed(&mut self) {
        let Some(inv) = &self.inv else {
            self.listed.clear();
            self.listed_key.clear();
            return;
        };
        let key = format!("{}|{}|{}|{}|{}|{}", inv.apps.len(), inv.created_unix, inv.hostname, self.show_all, inv.apps.first().map(|a| a.name.as_str()).unwrap_or(""), inv.apps.last().map(|a| a.name.as_str()).unwrap_or(""));
        if key != self.listed_key {
            self.listed = plan::listed_apps(inv, self.show_all);
            self.hidden = if self.show_all { 0 } else { plan::listed_apps(inv, true).len().saturating_sub(self.listed.len()) };
            self.listed_key = key;
        }
    }

    fn rebuild(&mut self, ctx: &Context) {
        self.bump();
        // Installing is optional: nothing is planned (and this computer is not even scanned) until asked.
        if !self.plan_open {
            self.items.clear();
            return;
        }
        let Some(inv) = &self.inv else {
            self.items.clear();
            return;
        };
        let Some(target) = self.target() else {
            // "This computer" needs its package managers detected first.
            if self.scan.is_none() {
                self.start_scan(ctx, ScanKind::Local);
            }
            self.items.clear();
            return;
        };
        let local = if self.key() == "local" { self.local.as_ref().or(if self.src == Src::ThisPc { Some(inv) } else { None }) } else { None };
        self.items = plan::build_plan(inv, &target, local);
        self.note = None;
        self.checked_at = None;
    }

    pub fn load_file(&mut self, ctx: &Context, path: PathBuf) {
        self.src = Src::File;
        self.apps_rx = None;
        let epoch = self.bump();
        let (tx, rx) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            const MAX_APP_JSON: u64 = 64 << 20;
            let res = std::fs::metadata(&path)
                .map_err(|e| e.to_string())
                .and_then(|m| if m.len() > MAX_APP_JSON { Err("That file is too large to be a Carryall app list.".into()) } else { std::fs::read(&path).map_err(|e| e.to_string()) })
                .and_then(|b| serde_json::from_slice::<Inventory>(&b).map_err(|_| "That isn't a Carryall app list.".to_string()));
            let _ = tx.send(res);
            c.request_repaint();
        });
        self.file_rx = Some((epoch, rx));
        self.error = None;
    }

    pub fn use_backup(&mut self, ctx: &Context, path: PathBuf) {
        self.src = Src::Backup;
        self.file_rx = None;
        self.apps_rx = None;
        self.bump();
        self.inv = None;
        self.items.clear();
        self.pick.set(ctx, path);
    }

    /// Open a backup's app list. `plan` also opens the optional install section.
    pub fn use_backup_pw(&mut self, ctx: &Context, path: PathBuf, pw: String, plan: bool) {
        let mut pw = zeroize::Zeroizing::new(pw);
        self.plan_open |= plan;
        self.scroll_to_plan |= plan;
        self.use_backup(ctx, path);
        if self.pick.encrypted && !pw.is_empty() {
            self.pick.pw = std::mem::take(&mut *pw);
            self.pick.load(ctx);
        }
    }

    fn load_from_backup(&mut self, ctx: &Context) {
        let Some(path) = self.pick.path.clone() else { return };
        let pw = self.pick.password();
        self.pick.clear_pw();
        let epoch = self.bump();
        let (tx, rx) = channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            let pw = pw.map(zeroize::Zeroizing::new);
            let r = core::read_apps(&path, pw.as_deref().map(String::as_str)).map_err(|e| format!("{e:#}"));
            let _ = tx.send(r);
            c.request_repaint();
        });
        self.apps_rx = Some((epoch, rx));
    }

    /// Returns true when something changed on screen.
    pub fn poll(&mut self, ctx: &Context) -> bool {
        let mut changed = false;
        let mut scan_done = None;
        if let Some((_, ep, rx)) = &self.scan {
            let ep = *ep;
            match rx.try_recv() {
                Ok(out) => scan_done = Some((ep, out)),
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => {
                    self.scan = None;
                    self.error = Some("Scanning stopped unexpectedly.".into());
                    changed = true;
                }
            }
        }
        if let Some((ep, out)) = scan_done {
            self.scan = None;
            if out.target.is_some() {
                self.local_target = out.target;
            }
            self.local = Some(out.inv.clone());
            if out.kind == ScanKind::Source && ep == self.epoch {
                self.inv = Some(out.inv);
                self.change_source = false;
                self.rebuild(ctx);
            } else if out.kind == ScanKind::Local && self.plan_open && self.items.is_empty() {
                self.rebuild(ctx);
            }
            changed = true;
        }
        if self.pick.poll() {
            changed = true;
            if self.pick.header.as_ref().is_some_and(|h| h.has_apps) && self.src == Src::Backup {
                self.load_from_backup(ctx);
            }
        }
        if let Some((ep, rx)) = &self.file_rx {
            let ep = *ep;
            match rx.try_recv() {
                Ok(r) => {
                    self.file_rx = None;
                    if ep == self.epoch {
                        match r {
                            Ok(inv) => {
                                self.inv = Some(inv);
                                self.change_source = false;
                                self.error = None;
                                self.rebuild(ctx);
                            }
                            Err(e) => self.error = Some(e),
                        }
                        changed = true;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => self.file_rx = None,
            }
        }
        if let Some((ep, rx)) = &self.apps_rx {
            let ep = *ep;
            match rx.try_recv() {
                Ok(r) => {
                    self.apps_rx = None;
                    if ep == self.epoch {
                        match r {
                            Ok(Some(inv)) => {
                                self.inv = Some(inv);
                                self.change_source = false;
                                self.error = None;
                                self.rebuild(ctx);
                            }
                            Ok(None) => self.error = Some("This backup was made without an app list.".into()),
                            Err(e) => self.error = Some(e),
                        }
                        changed = true;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => self.apps_rx = None,
            }
        }
        let mut checked = None;
        if let Some((ep, rx, _)) = &self.check {
            let ep = *ep;
            match rx.try_recv() {
                Ok(r) => checked = Some((ep, r)),
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => self.check = None,
            }
        }
        if let Some((ep, (mut items, n, snap))) = checked {
            self.check = None;
            if ep == self.epoch {
                self.note = Some(if n == 0 {
                    "None of this system's package managers are installed on this computer, so availability can't be checked from here. The script skips packages it can't find.".to_string()
                } else {
                    format!("Checked {n} package names against the repositories on this computer.")
                });
                // Preserve any checkbox or dropdown edits the user made while the check was running.
                if self.items.len() == items.len() && self.items.len() == snap.len() {
                    for ((cur, new), (orig_inc, orig_choice)) in self.items.iter().zip(items.iter_mut()).zip(snap) {
                        let cur_choice = cur.chosen().map(|c| (c.manager.clone(), c.entry_name.clone()));
                        if cur_choice != orig_choice
                            && let Some((ref mgr, ref ename)) = cur_choice
                            && let Some(idx) = new.choices.iter().position(|c| c.manager == *mgr && c.entry_name == *ename && c.available != Some(false))
                        {
                            new.selected = Some(idx);
                        }
                        if cur.include != orig_inc {
                            new.include = cur.include && new.selected.is_some();
                        }
                    }
                }
                self.items = items;
                if n > 0 {
                    self.checked_at = Some(core::now_unix());
                }
                changed = true;
            }
        }
        changed
    }

    fn script_opts(&self) -> ScriptOpts {
        ScriptOpts { dry_run: self.dry_run, refresh: true, checked_unix: self.checked_at }
    }

    /// Fill the page with sample data (screenshot mode).
    pub fn demo_load(&mut self, ctx: &Context, inv: Inventory, key: &str, plan_open: bool) {
        self.src = Src::File;
        self.inv = Some(inv);
        self.target_key = key.to_string();
        self.plan_open = plan_open;
        self.scroll_to_plan = plan_open;
        self.rebuild(ctx);
    }

    pub fn demo_mark_available(&mut self) {
        let mut guesses = 0;
        for it in &mut self.items {
            for c in &mut it.choices {
                // in the sample, the first same-name guess exists and the second does not
                c.available = Some(if c.guess { guesses += 1; guesses == 1 } else { true });
            }
        }
        self.checked_at = Some(core::now_unix() - 180);
        self.show_unknown = true;
    }
}

fn choice_label(c: &Choice) -> String {
    format!("{}{}  ·  {} ({})", if c.is_alt { "Instead: " } else { "" }, c.entry_name, util::truncate_end(plan::base_name(c.pkg()), 34), c.manager)
}

fn matches_filter(it: &PlanItem, f: &str) -> bool {
    f.is_empty() || it.name.to_lowercase().contains(f) || it.installed_as.iter().any(|n| n.to_lowercase().contains(f)) || it.category.to_lowercase().contains(f)
}

fn plan_row(ui: &mut Ui, p: &Pal, it: &mut PlanItem, n: usize) {
    // in a narrow window the choice goes under the name instead of over it
    let narrow = ui.available_width() < 640.0;
    ui.horizontal(|ui| {
        let can = it.selected.is_some();
        ui.add_enabled_ui(can, |ui| {
            let r = widgets::checkbox(ui, &mut it.include);
            widgets::ticked(&r, it.include, &it.name);
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&it.name).font(theme::font_sb(14.0)).color(if can { p.text } else { p.muted }));
                if it.kind == PKind::Alternative {
                    widgets::badge(ui, "Alternative", Tone::Accent);
                }
                if it.chosen().is_some_and(|c| c.guess) {
                    widgets::badge(ui, "Same-name guess", Tone::Warn).on_hover_text("A package with this app's name. It may be a different program: check before you tick it.");
                }
                if let Some(l) = &it.licence {
                    widgets::badge(ui, "Sign-in", Tone::Warn).on_hover_text(format!("Licence or sign-in: {l}"));
                }
                if it.already_installed {
                    widgets::badge_i(ui, Icon::Check, "Already here", Tone::Neutral);
                }
            });
            let sub = match (it.kind, it.chosen()) {
                (PKind::Same, _) => format!("Installed as {}", util::truncate_end(&it.installed_as.join(" · "), 70)),
                (PKind::Alternative, Some(c)) => format!("Not available for this system. Suggested instead: {}", c.entry_name),
                (PKind::Unavailable, _) => it.note.clone().unwrap_or_else(|| "No equivalent for this system yet.".into()),
                (PKind::Unknown, Some(_)) => "Not in the catalog. A same-name package may be another program.".to_string(),
                _ => String::new(),
            };
            if !sub.is_empty() {
                // keep the line clear of the badge and menu on the right; the full text is on hover
                let short = util::truncate_end(&sub, 60);
                let r = ui.label(RichText::new(&short).size(12.0).color(p.muted));
                if short != sub {
                    r.on_hover_text(sub);
                }
            }
        });
        if !narrow {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| plan_choice(ui, p, it, n, 330.0));
        }
    });
    if narrow {
        ui.horizontal(|ui| {
            ui.add_space(28.0);
            let width = (ui.available_width() - 110.0).clamp(120.0, 330.0);
            plan_choice(ui, p, it, n, width);
        });
    }
}

/// What will be installed for an app, and whether it was found.
fn plan_choice(ui: &mut Ui, p: &Pal, it: &mut PlanItem, n: usize, width: f32) {
    if it.choices.len() > 1 {
        let mut sel = it.selected;
        let text = it.chosen().map(choice_label).unwrap_or_default();
        egui::ComboBox::from_id_salt(("choice", n)).selected_text(util::truncate_end(&text, (width / 7.5) as usize)).width(width).show_ui(ui, |ui| {
            for (ci, c) in it.choices.iter().enumerate() {
                let mut label = choice_label(c);
                match c.available {
                    Some(true) => label.push_str("  ✓"),
                    Some(false) => label.push_str("  (not in repositories)"),
                    None => {}
                }
                if ui.selectable_label(sel == Some(ci), label).clicked() {
                    sel = Some(ci);
                }
            }
        });
        it.selected = sel;
    } else if let Some(c) = it.chosen() {
        ui.label(RichText::new(format!("{} ({})", util::truncate_end(plan::base_name(c.pkg()), 38), c.manager)).monospace().size(12.0).color(p.muted));
    }
    if let Some(c) = it.chosen() {
        match c.available {
            Some(true) => {
                widgets::badge_i(ui, Icon::Check, "Found", Tone::Ok);
            }
            Some(false) => {
                widgets::badge_i(ui, Icon::Alert, "Not found", Tone::Warn);
            }
            None => {}
        }
    }
}

impl App {
    pub(super) fn apps_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        widgets::page_header(ui, "Apps", "The apps from your old computer, in one place. Installing them somewhere else is optional.");
        let mut act: Option<Act> = None;
        let mut toasts: Vec<(Tone, String)> = Vec::new();
        let cat_warn = catalog::user_warnings();
        if !cat_warn.is_empty() {
            let shown = cat_warn.iter().take(3).cloned().collect::<Vec<_>>().join("\n");
            let more = cat_warn.len().saturating_sub(3);
            widgets::banner(ui, Tone::Warn, Icon::Alert, "Some entries in your own catalog file were skipped", &format!("{shown}{}", if more > 0 { format!("\n…and {more} more") } else { String::new() }), |_| {});
        }

        // ---- source
        let compact = self.apps.inv.is_some() && !self.apps.change_source;
        if compact {
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    // the badges take a second line in a narrow window, and never run under the button
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 140.0).max(120.0));
                        ui.horizontal_wrapped(|ui| {
                            if let Some(inv) = &self.apps.inv {
                                widgets::badge_i(ui, if inv.os == "windows" { Icon::Windows } else { Icon::Linux }, &format!("{}{}", if inv.distro.is_empty() { util::os_name(&inv.os).to_string() } else { inv.distro.clone() }, if inv.wsl { " (WSL)" } else { "" }), Tone::Neutral);
                                // the computer's name and the count are meta, not status: quiet text, not pills
                                if !inv.hostname.is_empty() {
                                    ui.label(RichText::new(&inv.hostname).font(theme::mono(12.0)).color(p.muted));
                                }
                                ui.label(RichText::new(format!("{} {} found", core::fmt_int(inv.apps.len() as u64), if inv.apps.len() == 1 { "package" } else { "packages" })).size(12.5).color(p.muted));
                            }
                        });
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button(ui, "Change source", Btn::Ghost, true).clicked() {
                            self.apps.change_source = true;
                        }
                    });
                });
            });
        } else {
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Grid, "Where is the list of apps?", None);
            widgets::segmented(ui, &mut self.apps.src, &[(Src::ThisPc, "This computer"), (Src::Backup, "A backup"), (Src::File, "A saved list")]);
            ui.add_space(6.0);
            match self.apps.src {
                Src::ThisPc => {
                    ui.horizontal(|ui| {
                        if matches!(self.apps.scan, Some((ScanKind::Source, _, _))) {
                            widgets::spinner(ui);
                            ui.label(RichText::new("Listing installed apps…").color(p.muted));
                        } else {
                            let has = self.apps.inv.is_some();
                            if widgets::button_i(ui, if has { "Scan again" } else { "Scan this computer" }, if has { Btn::Secondary } else { Btn::Primary }, true, Some(Icon::Archive)).clicked() {
                                act = Some(Act::Scan);
                            }
                            if has && widgets::button_i(ui, "Save list…", Btn::Ghost, true, Some(Icon::Folder)).clicked() {
                                act = Some(Act::SaveList);
                            }
                        }
                    });
                    ui.label(RichText::new("Reads the names of installed apps from every package manager and the Windows app list. Nothing is changed.").size(12.5).color(p.muted));
                }
                Src::Backup => {
                    ui.label(RichText::new("Pick a backup that was made with “Include the list of installed apps”.").size(12.5).color(p.muted));
                }
                Src::File => {
                    ui.horizontal(|ui| {
                        if widgets::button_i(ui, "Choose a saved list…", Btn::Secondary, true, Some(Icon::Folder)).clicked() {
                            act = Some(Act::ChooseFile);
                        }
                    });
                }
            }
            if let Some(inv) = &self.apps.inv {
                ui.add_space(8.0);
                widgets::divider(ui);
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    widgets::badge_i(ui, if inv.os == "windows" { Icon::Windows } else { Icon::Linux }, &format!("{}{}", if inv.distro.is_empty() { util::os_name(&inv.os).to_string() } else { inv.distro.clone() }, if inv.wsl { " (WSL)" } else { "" }), Tone::Neutral);
                    if !inv.hostname.is_empty() {
                        ui.label(RichText::new(&inv.hostname).font(theme::mono(12.0)).color(p.muted));
                    }
                    ui.label(RichText::new(format!("{} {} found", core::fmt_int(inv.apps.len() as u64), if inv.apps.len() == 1 { "package" } else { "packages" })).size(12.5).color(p.muted));
                });
            }
        });
        if self.apps.src == Src::Backup {
            self.apps.pick.ui(ui, ctx, "Backup file", "Choose a backup, or drop it on this window.");
            if self.apps.apps_rx.is_some() {
                ui.horizontal(|ui| {
                    widgets::spinner(ui);
                    ui.label(RichText::new("Reading the app list…").color(p.muted));
                });
            }
        }
        }
        if let Some(e) = self.apps.error.clone() {
            widgets::banner(ui, Tone::Err, Icon::Alert, "Couldn't get the app list", &e, |_| {});
        }

        let Some(inv) = self.apps.inv.clone() else {
            if self.apps.src == Src::ThisPc && self.apps.scan.is_none() {
                widgets::card(ui, |ui| widgets::empty_state(ui, Icon::Archive, "No app list yet", "Scan this computer, or open one from a backup, to get started."));
            }
            self.apps_finish(ctx, act, toasts);
            return;
        };

        // ---- the list: always available, nothing to install
        self.apps.refresh_listed();
        let host = if inv.hostname.is_empty() { "the old computer".to_string() } else { inv.hostname.clone() };
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Grid, &format!("Apps on {host}"), Some("A record of what was installed there, for your reference. You don't have to install anything."));
            ui.horizontal_wrapped(|ui| {
                if widgets::button_i(ui, "Save list…", Btn::Primary, true, Some(Icon::Archive)).clicked() {
                    act = Some(Act::SaveMarkdown);
                }
                if widgets::button(ui, "Copy list", Btn::Secondary, true).clicked() {
                    act = Some(Act::CopyList);
                }
                if widgets::button_i(ui, "Save for later (.json)", Btn::Ghost, true, Some(Icon::Folder)).clicked() {
                    act = Some(Act::SaveList);
                }
            });
            ui.add_space(4.0);
            let w = ui.available_width();
            widgets::text_input_w(ui, &mut self.apps.list_filter, "Filter apps", false, w);
            widgets::switch_row(ui, "Include libraries and system components", "Drivers, runtimes and other things you didn't install yourself.", &mut self.apps.show_all);
            let filter_l = self.apps.list_filter.to_lowercase();
            let rows: Vec<(bool, usize)> = {
                let mut v = Vec::with_capacity(self.apps.listed.len() + 12);
                let mut current = "";
                for (i, l) in self.apps.listed.iter().enumerate() {
                    if !filter_l.is_empty() && !(l.name.to_lowercase().contains(&filter_l) || l.category.to_lowercase().contains(&filter_l) || l.source.to_lowercase().contains(&filter_l)) {
                        continue;
                    }
                    if l.category != current {
                        current = &l.category;
                        v.push((true, i));
                    }
                    v.push((false, i));
                }
                v
            };
            if rows.is_empty() {
                ui.label(RichText::new(if self.apps.listed.is_empty() { "Nothing to list." } else { "No app matches that filter." }).color(p.muted));
            } else {
                let row_h = 26.0;
                // Rows are drawn edge to edge, so the scroll area must not add its own spacing between them.
                ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                egui::ScrollArea::vertical().id_salt("apps_list").max_height(280.0).auto_shrink([false, true]).show_rows(ui, row_h, rows.len(), |ui, range| {
                    for &(is_head, i) in &rows[range] {
                        let l = &self.apps.listed[i];
                        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), row_h), Layout::left_to_right(Align::Center), |ui| {
                            if is_head {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(15.0, 15.0), egui::Sense::hover());
                                // A group heading is a label, not a highlight: it keeps the text colours.
                                icons::paint(ui.painter(), r, icons::for_apps(&l.category), p.muted, p.card);
                                ui.label(RichText::new(&l.category).font(theme::font_sb(12.5)).color(p.muted));
                            } else {
                                ui.add_space(8.0);
                                ui.label(RichText::new(util::truncate_end(&l.name, 60)).color(p.text));
                                if !l.version.is_empty() {
                                    ui.label(RichText::new(util::truncate_end(&l.version, 18)).size(12.0).color(p.faint));
                                }
                                if l.licence.is_some() || l.settings.is_some() {
                                    let tip = [l.licence.as_ref().map(|n| format!("Licence or sign-in: {n}")), l.settings.as_ref().map(|s| format!("Settings are kept in {s}. Add that folder to a backup to keep them."))].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
                                    // A note on most rows, not a warning: amber here would drown the rows that really need it.
                                    widgets::badge(ui, if l.licence.is_some() { "Sign-in or licence" } else { "Settings" }, Tone::Neutral).on_hover_text(tip);
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(RichText::new(&l.source).font(theme::mono(11.5)).color(p.faint));
                                });
                            }
                        });
                    }
                });
                });
            }
            let hidden = self.apps.hidden;
            if hidden > 0 && !self.apps.show_all {
                ui.label(RichText::new(if hidden == 1 { "1 library and system component is kept in the backup but not listed here.".to_string() } else { format!("{} libraries and system components are kept in the backup but not listed here.", core::fmt_int(hidden as u64)) }).size(12.0).color(p.faint));
            }
        });

        // ---- optional: install somewhere else
        widgets::card(ui, |ui| {
            ui.horizontal(|ui| {
                widgets::heading(ui, Icon::Download, "Install them on another system?");
                widgets::badge(ui, "Optional", Tone::Neutral);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button(ui, if self.apps.plan_open { "Hide" } else { "Plan an install" }, if self.apps.plan_open { Btn::Ghost } else { Btn::Secondary }, true).clicked() {
                        act = Some(Act::TogglePlan);
                    }
                });
            });
            ui.label(RichText::new("Only if you want help setting the apps up again. Carryall finds the same app or a good alternative and writes a script you can read first. It never installs anything by itself.").size(12.5).color(p.muted));
        });
        if !self.apps.plan_open {
            self.apps_finish(ctx, act, toasts);
            return;
        }

        // ---- target
        if std::mem::take(&mut self.apps.scroll_to_plan) {
            ui.scroll_to_cursor(Some(Align::TOP));
        }
        widgets::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Install on").font(theme::font_sb(14.0)).color(p.text));
                let options = target_options();
                let cur = options.iter().find(|(k, _)| k == self.apps.key()).map(|(_, l)| l.clone()).unwrap_or_default();
                egui::ComboBox::from_id_salt("apps_target").selected_text(cur).width(330.0).show_ui(ui, |ui| {
                    for (k, label) in &options {
                        if ui.selectable_label(k == self.apps.key(), label).clicked() {
                            act = Some(Act::Target(k.clone()));
                        }
                    }
                });
                if let Some(t) = self.apps.target() {
                    ui.label(RichText::new("using").size(12.5).color(p.muted));
                    for m in &t.managers {
                        widgets::badge(ui, m, Tone::Neutral);
                    }
                    if t.managers.is_empty() {
                        ui.label(RichText::new("No supported package manager was found on this computer.").size(12.5).color(p.warn));
                    }
                } else {
                    widgets::spinner(ui);
                    ui.label(RichText::new("Detecting package managers…").color(p.muted));
                }
            });
        });

        if self.apps.items.is_empty() {
            self.apps_finish(ctx, act, toasts);
            return;
        }

        // ---- 3. plan
        let (same, alt, na, unk) = plan::summary(&self.apps.items);
        let selected = self.apps.items.iter().filter(|i| i.include && i.selected.is_some()).count();
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Steps, "Review the plan", None);
            ui.horizontal_wrapped(|ui| {
                widgets::badge_i(ui, Icon::Check, &format!("{same} available"), Tone::Ok);
                widgets::badge(ui, &format!("{alt} with an alternative"), Tone::Accent);
                if na > 0 {
                    widgets::badge(ui, &format!("{na} no equivalent"), Tone::Warn);
                }
                widgets::badge(ui, &format!("{unk} not recognised"), Tone::Neutral);
            });
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 240.0).max(120.0);
                widgets::text_input_w(ui, &mut self.apps.plan_filter, "Filter plan", false, w);
                if widgets::button(ui, "Select all", Btn::Ghost, true).clicked() {
                    act = Some(Act::Select(true));
                }
                if widgets::button(ui, "Select none", Btn::Ghost, true).clicked() {
                    act = Some(Act::Select(false));
                }
            });
        });
        let filter = self.apps.plan_filter.to_lowercase();
        let sections: [(Icon, &str, &str, &[PKind]); 3] = [
            (Icon::Check, "Ready to install", "The same app is available for the target system.", &[PKind::Same]),
            (Icon::Copies, "Replaced by an alternative", "Not available for the target system. Pick what to use instead.", &[PKind::Alternative]),
            (Icon::X, "No equivalent yet", "These are left out of the script.", &[PKind::Unavailable]),
        ];
        for (icon, title, sub, kinds) in sections {
            let count = self.apps.items.iter().filter(|i| kinds.contains(&i.kind) && matches_filter(i, &filter)).count();
            if count == 0 {
                continue;
            }
            widgets::card(ui, |ui| {
                widgets::card_title(ui, icon, &format!("{title} ({count})"), Some(sub));
                let mut first = true;
                for (idx, it) in self.apps.items.iter_mut().enumerate().filter(|(_, i)| kinds.contains(&i.kind) && matches_filter(i, &filter)) {
                    if !first {
                        widgets::divider(ui);
                    }
                    first = false;
                    plan_row(ui, p, it, idx);
                }
            });
        }
        let unk_matching = self.apps.items.iter().filter(|i| i.kind == PKind::Unknown && matches_filter(i, &filter)).count();
        if unk_matching > 0 {
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    widgets::heading(ui, Icon::Info, &format!("Not recognised ({unk_matching})"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button(ui, if self.apps.show_unknown { "Hide" } else { "Show" }, Btn::Ghost, true).clicked() {
                            self.apps.show_unknown = !self.apps.show_unknown;
                        }
                    });
                });
                ui.label(RichText::new("These aren't in Carryall's catalog. Where a package with the same name might exist it is offered below, unticked: it could be a different program, so use Check availability and read the script. The rest you install by hand.").size(12.5).color(p.muted));
                if self.apps.show_unknown || !filter.is_empty() {
                    ui.add_space(4.0);
                    let mut shown = 0usize;
                    let mut more = 0usize;
                    let mut plain: Vec<String> = Vec::new();
                    egui::ScrollArea::vertical().id_salt("unknown_guesses").max_height(340.0).auto_shrink([false, true]).show(ui, |ui| {
                        for (idx, it) in self.apps.items.iter_mut().enumerate().filter(|(_, i)| i.kind == PKind::Unknown && matches_filter(i, &filter)) {
                            if it.choices.is_empty() {
                                plain.push(it.name.clone());
                            } else if shown < 80 {
                                if shown > 0 {
                                    widgets::divider(ui);
                                }
                                shown += 1;
                                plan_row(ui, p, it, idx);
                            } else {
                                more += 1;
                                plain.push(it.name.clone());
                            }
                        }
                    });
                    if more > 0 {
                        ui.label(RichText::new(format!("{more} more have a possible same-name package too; they are listed below with the others.")).size(12.0).color(p.faint));
                    }
                    if !plain.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(util::truncate_end(&plain.join("  ·  "), 4000)).size(12.0).color(p.faint));
                    }
                }
            });
        }

        // ---- 4. script
        let target = self.apps.target();
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Download, "Install", Some("Carryall writes a script you can read before running it. It never installs anything by itself."));
            widgets::switch_row(ui, "Test run", "The script only simulates installing, to check that everything can be found.", &mut self.apps.dry_run);
            let pv = plan::privileges(&self.apps.items);
            if !pv.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new("What the script will run").font(theme::font_sb(13.0)).color(p.text));
                for v in &pv {
                    let name = crate::apps::manager(&v.manager).map(|d| d.name).unwrap_or(&v.manager);
                    ui.label(RichText::new(format!("{} package{} with {}: {}", v.count, if v.count == 1 { "" } else { "s" }, name, v.how)).size(12.5).color(if v.admin { p.warn } else { p.muted }));
                }
                ui.label(RichText::new("These are your own package managers, run with your rights. Read the script first.").size(12.0).color(p.faint));
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let checking = self.apps.check.is_some();
                if checking {
                    widgets::spinner(ui);
                    let st = self.apps.check.as_ref().and_then(|(_, _, s)| s.lock().ok().map(|g| g.clone())).unwrap_or_default();
                    ui.label(RichText::new(st).color(p.muted));
                } else if widgets::button_i(ui, "Check availability", Btn::Secondary, true, Some(Icon::ShieldCheck)).clicked() {
                    act = Some(Act::Check);
                }
                if !checking {
                    match self.apps.checked_at {
                        None => {
                            ui.label(RichText::new("Not checked yet: packages come and go.").size(12.5).color(p.warn));
                        }
                        Some(t) => {
                            let old = core::now_unix().saturating_sub(t) > 3600;
                            ui.label(RichText::new(format!("Checked {}{}", util::ago(t), if old { ". Things may have changed: check again before you install." } else { "." })).size(12.5).color(if old { p.warn } else { p.muted }));
                        }
                    }
                }
                if widgets::button_i(ui, "Copy script", Btn::Secondary, selected > 0, Some(Icon::Archive)).clicked() {
                    act = Some(Act::CopyScript);
                }
                if widgets::button_i(ui, &format!("Save script ({selected})…"), Btn::Primary, selected > 0, Some(Icon::Backup)).clicked() {
                    act = Some(Act::SaveScript);
                }
                if widgets::button(ui, "Save report…", Btn::Ghost, true).clicked() {
                    act = Some(Act::SaveReport);
                }
            });
            if let Some(n) = &self.apps.note {
                ui.label(RichText::new(n).size(12.5).color(p.muted));
            }
            if let Some(t) = &target {
                let how = match plan::shell_for(t) {
                    Shell::Sh => "On the new system, open a terminal in the folder with the file and run:  sh install-apps.sh",
                    Shell::PowerShell => "On the new PC, open PowerShell in the folder with the file and run:  powershell -ExecutionPolicy Bypass -File install-apps.ps1",
                };
                ui.label(RichText::new(how).size(12.5).color(p.muted));
                ui.add_space(2.0);
                if widgets::button(ui, if self.apps.show_script { "Hide script" } else { "Show script" }, Btn::Ghost, true).clicked() {
                    self.apps.show_script = !self.apps.show_script;
                }
                if self.apps.show_script {
                    let text = plan::script(&self.apps.items, t, &self.apps.script_opts());
                    egui::Frame::new().fill(p.input).corner_radius(egui::CornerRadius::same(8)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::both().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                            ui.label(RichText::new(text).monospace().size(11.5).color(p.text));
                        });
                    });
                }
            }
        });

        // ---- act on button presses
        if let (Some(a), Some(t)) = (&act, &target) {
            let script = || plan::script(&self.apps.items, t, &self.apps.script_opts());
            match a {
                Act::CopyScript => {
                    ctx.copy_text(script());
                    toasts.push((Tone::Ok, "Script copied. Paste it into a file or a terminal.".into()));
                }
                Act::SaveScript => {
                    let (name, ext) = if plan::shell_for(t) == Shell::PowerShell { ("install-apps.ps1", "ps1") } else { ("install-apps.sh", "sh") };
                    if let Some(f) = rfd::FileDialog::new().set_file_name(name).add_filter("Script", &[ext]).save_file() {
                        let mut text = script();
                        if ext == "ps1" {
                            text.insert(0, '\u{feff}');
                        }
                        match std::fs::write(&f, text) {
                            Ok(_) => toasts.push((Tone::Ok, format!("Saved {}", util::short_path(&f)))),
                            Err(e) => toasts.push((Tone::Err, format!("Couldn't save: {e}"))),
                        }
                    }
                }
                Act::SaveReport => {
                    if let Some(f) = rfd::FileDialog::new().set_file_name("app-migration-plan.md").add_filter("Markdown", &["md"]).save_file() {
                        match std::fs::write(&f, plan::report_markdown(&inv, t, &self.apps.items)) {
                            Ok(_) => toasts.push((Tone::Ok, format!("Saved {}", util::short_path(&f)))),
                            Err(e) => toasts.push((Tone::Err, format!("Couldn't save: {e}"))),
                        }
                    }
                }
                _ => {}
            }
        }
        self.apps_finish(ctx, act, toasts);
    }

    fn apps_finish(&mut self, ctx: &Context, act: Option<Act>, toasts: Vec<(Tone, String)>) {
        for (t, m) in toasts {
            self.toast(ctx, t, m);
        }
        match act {
            Some(Act::Scan) => self.apps.start_scan(ctx, ScanKind::Source),
            Some(Act::TogglePlan) => {
                self.apps.plan_open = !self.apps.plan_open;
                self.apps.scroll_to_plan = self.apps.plan_open;
                self.apps.rebuild(ctx);
            }
            Some(Act::CopyList) => {
                if let Some(inv) = &self.apps.inv {
                    ctx.copy_text(plan::inventory_markdown(inv));
                    self.toast(ctx, Tone::Ok, "App list copied");
                }
            }
            Some(Act::SaveMarkdown) => {
                if let Some(inv) = &self.apps.inv {
                    let host = if inv.hostname.is_empty() { "the old computer".to_string() } else { inv.hostname.clone() };
                    let name = format!("Apps from {host}.md").replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
                    if let Some(f) = rfd::FileDialog::new().set_file_name(name).add_filter("Markdown", &["md"]).save_file() {
                        match std::fs::write(&f, plan::inventory_markdown(inv)) {
                            Ok(_) => self.toast(ctx, Tone::Ok, format!("Saved {}", util::short_path(&f))),
                            Err(e) => self.toast(ctx, Tone::Err, format!("Couldn't save: {e}")),
                        }
                    }
                }
            }
            Some(Act::SaveList) => {
                if let Some(inv) = &self.apps.inv {
                    let host = if inv.hostname.is_empty() { "pc".to_string() } else { inv.hostname.clone() };
                    if let Some(f) = rfd::FileDialog::new().set_file_name(format!("apps-{host}.json")).add_filter("App list", &["json"]).save_file() {
                        match std::fs::write(&f, serde_json::to_vec_pretty(inv).unwrap_or_default()) {
                            Ok(_) => self.toast(ctx, Tone::Ok, format!("Saved {}", util::short_path(&f))),
                            Err(e) => self.toast(ctx, Tone::Err, format!("Couldn't save: {e}")),
                        }
                    }
                }
            }
            Some(Act::ChooseFile) => {
                if let Some(f) = rfd::FileDialog::new().add_filter("App list", &["json"]).pick_file() {
                    self.apps.load_file(ctx, f);
                }
            }
            Some(Act::Target(k)) => {
                self.apps.target_key = k;
                self.apps.note = None;
                self.apps.rebuild(ctx);
            }
            Some(Act::Select(on)) => {
                for it in &mut self.apps.items {
                    it.include = on && it.selected.is_some() && !it.already_installed && it.kind != PKind::Unknown;
                }
            }
            Some(Act::Check) => {
                let epoch = self.apps.epoch;
                let (tx, rx) = channel();
                let status = Arc::new(Mutex::new("Starting…".to_string()));
                let snap: CheckSnap = self.apps.items.iter().map(|it| (it.include, it.chosen().map(|c| (c.manager.clone(), c.entry_name.clone())))).collect();
                let (s2, c, mut items) = (status.clone(), ctx.clone(), self.apps.items.clone());
                std::thread::spawn(move || {
                    let n = plan::check_plan(&mut items, &mut |m, i, t| {
                        if let Ok(mut g) = s2.lock() {
                            *g = format!("Checking {m} ({}/{t})…", i + 1);
                        }
                        c.request_repaint();
                    });
                    let _ = tx.send((items, n, snap));
                    c.request_repaint();
                });
                self.apps.check = Some((epoch, rx, status));
            }
            _ => {}
        }
    }
}
