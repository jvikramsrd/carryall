//! History page: every backup this app has made, with quick actions.

use super::icons::Icon;
use super::widgets::{self, Btn, Tone};
use super::{App, Page, theme, util};
use crate::core;
use crate::cleanup;
use crate::found;
use crate::settings::Settings;
use eframe::egui::{self, Align, Context, Layout, RichText, Ui};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};
use zeroize::Zeroize;

type FinderOut = (found::Look, Vec<PathBuf>, HashMap<PathBuf, bool>);
type NamesOut = (PathBuf, Vec<(String, usize)>);
type DeleteOut = (Vec<PathBuf>, Result<u64, String>);

/// Looks for backups that were not made in this window, and checks file existence off the UI thread.
#[derive(Default)]
pub struct Finder {
    rx: Option<Receiver<FinderOut>>,
    at: Option<Instant>,
    /// Where the schedules save; asked once, and again after one was added.
    scheduled: Option<Vec<PathBuf>>,
    not_backups: HashSet<PathBuf>,
    exists: HashMap<PathBuf, bool>,
    done: bool,
}

impl Finder {
    /// Look again now.
    pub fn refresh(&mut self) {
        (self.rx, self.at, self.scheduled) = (None, None, None);
    }

    pub fn exists(&self, p: &std::path::Path) -> bool {
        self.exists.get(p).copied().unwrap_or(true)
    }

    /// True when the history changed.
    pub fn poll(&mut self, ctx: &Context, s: &mut Settings) -> bool {
        const EVERY: Duration = Duration::from_secs(20);
        let mut changed = false;
        match self.rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok((l, scheduled, exists))) => {
                changed = found::merge(s, &l);
                (self.not_backups, self.exists, self.done, self.rx) = (l.not_backups, exists, true, None);
                self.scheduled.get_or_insert(scheduled);
                self.at = Some(Instant::now());
            }
            Some(Err(TryRecvError::Disconnected)) => {
                (self.rx, self.done) = (None, true);
                self.at = Some(Instant::now());
            }
            _ => {}
        }
        if self.rx.is_none() && self.at.is_none_or(|t| t.elapsed() >= EVERY) {
            let (tx, rx) = channel();
            self.rx = Some(rx);
            let (s, c, scheduled, not) = (s.clone(), ctx.clone(), self.scheduled.clone(), self.not_backups.clone());
            std::thread::spawn(move || {
                let scheduled = scheduled.unwrap_or_else(crate::schedule::backup_folders);
                let known = s.history.iter().map(|h| h.path.clone()).collect();
                let look = found::look(&found::folders(&s, &scheduled), &known, not);
                let mut exists: HashMap<PathBuf, bool> = s.history.iter().map(|h| (h.path.clone(), h.path.exists())).collect();
                for r in &look.records {
                    exists.insert(r.path.clone(), true);
                }
                let _ = tx.send((look, scheduled, exists));
                c.request_repaint();
            });
        }
        // an automatic backup that finishes while the window is open shows up by itself
        ctx.request_repaint_after(EVERY);
        changed
    }
}

/// The "Remove old backups" card.
#[derive(Default)]
pub struct State {
    open: bool,
    /// The folder `names` belongs to, so changing `out_dir` refreshes automatically.
    names_dir: Option<PathBuf>,
    names_rx: Option<Receiver<NamesOut>>,
    /// The names found in the backup folder, looked up off-thread when the card opens.
    names: Vec<(String, usize)>,
    name: usize,
    keep: u32,
    pw: String,
    rx: Option<Receiver<Result<cleanup::Plan, String>>>,
    plan: Option<Result<cleanup::Plan, String>>,
    delete_rx: Option<Receiver<DeleteOut>>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.pw.zeroize();
    }
}

impl State {
    pub fn demo(&mut self, plan: cleanup::Plan) {
        self.pw.zeroize();
        let mut next = State::default();
        next.open = true;
        next.names = vec![("backup-laptop".into(), 9), ("carryall".into(), 24)];
        next.keep = 5;
        next.plan = Some(Ok(plan));
        *self = next;
    }

    fn look(&mut self, ctx: &Context, dir: Option<&PathBuf>) {
        self.pw.zeroize();
        let keep = if self.keep == 0 { 5 } else { self.keep };
        let mut next = State::default();
        next.open = true;
        next.keep = keep;
        next.names_dir = dir.cloned();
        *self = next;
        if let Some(d) = dir.cloned() {
            let (tx, rx) = channel();
            self.names_rx = Some(rx);
            let c = ctx.clone();
            std::thread::spawn(move || {
                let names = cleanup::names(&d);
                let _ = tx.send((d, names));
                c.request_repaint();
            });
        }
    }
}

impl App {
    fn cleanup_card(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        let dir = self.settings.out_dir.clone();
        // Poll off-thread directory scan, plan computation, and deletion.
        match self.history.names_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok((d, names))) => {
                if self.history.names_dir.as_ref() == Some(&d) {
                    self.history.names = names;
                }
                self.history.names_rx = None;
            }
            Some(Err(TryRecvError::Disconnected)) => self.history.names_rx = None,
            _ => {}
        }
        match self.history.rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(r)) => {
                self.history.plan = Some(r);
                self.history.rx = None;
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.history.plan = Some(Err("Reading backups stopped unexpectedly.".into()));
                self.history.rx = None;
            }
            _ => {}
        }
        let mut del_done = None;
        match self.history.delete_rx.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(res)) => {
                del_done = Some(res);
                self.history.delete_rx = None;
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.history.delete_rx = None;
                self.toast(ctx, Tone::Err, "Deleting old backups stopped unexpectedly.");
            }
            _ => {}
        }
        if let Some((deleted, res)) = del_done {
            match res {
                Ok(b) => self.toast(ctx, Tone::Ok, format!("Freed {}", core::human(b))),
                Err(e) => self.toast(ctx, Tone::Err, e),
            }
            self.settings.history.retain(|h| !deleted.contains(&h.path));
            self.save();
            self.finder.refresh();
            self.history.look(ctx, dir.as_ref());
        }
        if self.history.open && self.demo.is_none() && self.history.names_dir != dir {
            self.history.look(ctx, dir.as_ref());
        }
        let st = &mut self.history;
        let mut open = st.open;
        let mut delete = false;
        widgets::fold(ui, Icon::Trash, "Remove old backups", "Free space without breaking a backup that is still needed.", &mut open, |ui| {
            if st.names_rx.is_some() {
                ui.horizontal(|ui| {
                    widgets::spinner(ui);
                    ui.label(RichText::new("Looking in your backup folder…").color(p.muted));
                });
                return;
            }
            if st.names.is_empty() {
                ui.label(RichText::new("There are no backups in the backup folder.").color(p.muted));
                return;
            }
            let shown: Vec<String> = st.names.iter().map(|(n, c)| format!("{} ({c})", util::truncate_end(n, 28))).collect();
            let mut changed = false;
            egui::Grid::new("clean_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                widgets::field_label(ui, "Backups called");
                if shown.len() <= 3 {
                    let items: Vec<(usize, &str)> = shown.iter().enumerate().map(|(i, s)| (i, s.as_str())).collect();
                    changed |= widgets::segmented(ui, &mut st.name, &items);
                } else {
                    egui::ComboBox::from_id_salt("clean_name").selected_text(shown.get(st.name).cloned().unwrap_or_default()).show_ui(ui, |ui| {
                        for (i, s) in shown.iter().enumerate() {
                            changed |= ui.selectable_value(&mut st.name, i, s).changed();
                        }
                    });
                }
                ui.end_row();
                widgets::field_label(ui, "Keep the newest");
                changed |= widgets::segmented(ui, &mut st.keep, &[(1u32, "1 set"), (3, "3 sets"), (5, "5 sets"), (10, "10 sets")]);
                ui.end_row();
                widgets::field_label(ui, "Password");
                changed |= widgets::text_input_w(ui, &mut st.pw, "Only if they are encrypted", true, 300.0).changed();
                ui.end_row();
            });
            if changed {
                st.plan = None;
                st.rx = None;
            }
            ui.label(RichText::new("A set is a full backup and the smaller ones built on it. Sets are kept or removed whole.").size(12.5).color(p.muted));
            if st.delete_rx.is_some() {
                ui.horizontal(|ui| {
                    widgets::spinner(ui);
                    ui.label(RichText::new("Deleting old backups…").color(p.muted));
                });
                return;
            }
            match &st.plan {
                None => {
                    ui.horizontal(|ui| {
                        if widgets::button_i(ui, "See what would go", Btn::Secondary, st.rx.is_none(), Some(Icon::Info)).clicked()
                            && let (Some(dir), Some((name, _))) = (dir.clone(), st.names.get(st.name).cloned()) {
                                let pw = Some(std::mem::take(&mut st.pw)).filter(|p| !p.is_empty());
                                let keep = st.keep as usize;
                                let (tx, rx) = channel();
                                st.rx = Some(rx);
                                let c = ctx.clone();
                                std::thread::spawn(move || {
                                    let pw = pw.map(zeroize::Zeroizing::new);
                                    let _ = tx.send(cleanup::plan(&dir, &name, keep, pw.as_deref().map(String::as_str)).map_err(|e| format!("{e:#}")));
                                    c.request_repaint();
                                });
                            }
                        if st.rx.is_some() {
                            widgets::spinner(ui);
                            ui.label(RichText::new("Reading the backups…").color(p.muted));
                        }
                    });
                }
                Some(Err(e)) => widgets::banner(ui, Tone::Err, Icon::Alert, "Nothing was deleted", e, |_| {}),
                Some(Ok(plan)) if plan.delete.is_empty() => {
                    ui.label(RichText::new(format!("Nothing to remove: there are {} set(s) with {} backup(s).", plan.kept_sets, plan.kept_files)).color(p.text));
                }
                Some(Ok(plan)) => {
                    let n = plan.delete.len();
                    let title = format!("{n} backup{} would be deleted for good, freeing {}", if n == 1 { "" } else { "s" }, core::human(plan.bytes()));
                    widgets::banner(ui, Tone::Warn, Icon::Trash, &title, &format!("{} backup(s) in {} set(s) stay.", plan.kept_files, plan.kept_sets), |ui| {
                        egui::ScrollArea::vertical().max_height(130.0).show(ui, |ui| {
                            for o in &plan.delete {
                                let name = o.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                ui.label(RichText::new(format!("{}  ·  {}", widgets::fit_path(ui, &name, 80.0), core::human(o.bytes))).size(12.5).color(p.text));
                            }
                        });
                        ui.add_space(4.0);
                        delete = widgets::button_i(ui, &format!("Delete {n} backup{}", if n == 1 { "" } else { "s" }), Btn::Danger, true, Some(Icon::Trash)).clicked();
                    });
                }
            }
        });
        if open != st.open {
            if open && self.demo.is_none() {
                st.look(ctx, dir.as_ref());
            } else if !open {
                st.pw.zeroize();
            }
            st.open = open;
        }
        if delete
            && let Some(Ok(plan)) = self.history.plan.take() {
                let (tx, rx) = channel();
                self.history.delete_rx = Some(rx);
                let c = ctx.clone();
                std::thread::spawn(move || {
                    let res = cleanup::run(&plan).map_err(|e| format!("{e:#}"));
                    let removed: Vec<PathBuf> = plan.delete.iter().filter(|o| !o.path.exists()).map(|o| o.path.clone()).collect();
                    let _ = tx.send((removed, res));
                    c.request_repaint();
                });
            }
    }

    /// Go to History with "Remove old backups" open.
    pub(super) fn open_cleanup(&mut self, ctx: &Context) {
        let dir = self.settings.out_dir.clone();
        self.history.look(ctx, dir.as_ref());
        self.go(ctx, Page::History);
    }

    pub(super) fn history_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        widgets::page_header(ui, "History", "All backups in your backup folders, automatic ones too. \"Remove from list\" never deletes the file.");
        self.cleanup_card(ui, ctx);
        if self.settings.history.is_empty() {
            widgets::card(ui, |ui| {
                if !self.finder.done && self.settings.welcomed && self.demo.is_none() && self.selftest.is_none() {
                    ui.horizontal(|ui| {
                        widgets::spinner(ui);
                        ui.label(RichText::new("Looking in your backup folders…").color(p.muted));
                    });
                    return;
                }
                widgets::empty_state(ui, Icon::Clock, "No backups yet", "Backups you make, and automatic ones, will show up here.");
                ui.vertical_centered(|ui| {
                    if widgets::button_i(ui, "Create a backup", Btn::Primary, true, Some(Icon::Backup)).clicked() {
                        self.pending_go = Some(Page::Backup);
                    }
                });
                ui.add_space(8.0);
            });
        }
        enum Act {
            Restore(usize),
            Verify(usize),
            Reveal(usize),
            Forget(usize),
        }
        let mut act: Option<Act> = None;
        for (i, h) in self.settings.history.iter().enumerate() {
            let exists = self.demo.is_some() || self.finder.exists(&h.path);
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 160.0).max(120.0)); // the one status badge
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new(util::date(h.created_unix)).font(theme::font_h(16.0)).color(p.text));
                        // What kind of backup it is belongs in the line that describes it, not in a badge of its own.
                        let kind = if h.incremental { format!("{} · Incremental", h.title()) } else { h.title() };
                        ui.label(RichText::new(format!("{} · {kind}", util::ago(h.created_unix))).size(12.5).color(p.muted));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !exists {
                            widgets::badge_i(ui, Icon::Alert, "File not found", Tone::Warn);
                        } else {
                            match h.verify_ok {
                                Some(true) => widgets::badge_i(ui, Icon::Check, "Verified", Tone::Ok),
                                Some(false) => widgets::badge_i(ui, Icon::Alert, "Damaged", Tone::Err),
                                None => widgets::badge(ui, "Not checked", Tone::Neutral),
                            };
                        }
                    });
                });
                let stored = core::human(h.archive_bytes);
                let sizes = if h.files == 0 { format!("{stored} stored") } else { format!("{} · {stored} stored ({} original)", core::count_files(h.files), core::human(h.bytes)) };
                // Figures and paths are set in the mono face, so the columns line up down the page.
                ui.label(RichText::new(if h.encrypted { format!("{sizes} · Encrypted") } else { sizes }).font(theme::mono(12.0)).color(p.muted));
                ui.label(RichText::new(widgets::fit_path(ui, &util::short_path(&h.path), 0.0)).font(theme::mono(11.0)).color(p.faint));
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    if widgets::button_i(ui, "Restore", Btn::Secondary, exists, Some(Icon::Restore)).clicked() {
                        act = Some(Act::Restore(i));
                    }
                    if widgets::button_i(ui, "Check", Btn::Secondary, exists, Some(Icon::ShieldCheck)).clicked() {
                        act = Some(Act::Verify(i));
                    }
                    if widgets::button_i(ui, "Show in folder", Btn::Ghost, exists, Some(Icon::Reveal)).clicked() {
                        act = Some(Act::Reveal(i));
                    }
                    // This only drops the entry; the file stays. Red would overstate it.
                    if widgets::button_i(ui, "Remove from list", Btn::Ghost, true, Some(Icon::Trash)).clicked() {
                        act = Some(Act::Forget(i));
                    }
                });
            });
        }
        match act {
            Some(Act::Restore(i)) => {
                let path = self.settings.history[i].path.clone();
                self.restore.pick.set(ctx, path);
                self.go(ctx, Page::Restore);
            }
            Some(Act::Verify(i)) => {
                let path = self.settings.history[i].path.clone();
                self.verify.pick.set(ctx, path);
                self.go(ctx, Page::Verify);
            }
            Some(Act::Reveal(i)) => util::reveal(&self.settings.history[i].path),
            Some(Act::Forget(i)) => {
                let path = self.settings.history[i].path.clone();
                self.settings.forget(&path);
                self.save();
            }
            None => {}
        }
        let hidden = self.settings.forgotten.len();
        if hidden > 0 && widgets::button_i(ui, &format!("Show {hidden} backup{} removed from the list", if hidden == 1 { "" } else { "s" }), Btn::Ghost, true, Some(Icon::Clock)).clicked() {
            self.settings.forgotten.clear();
            self.save();
            self.finder.refresh();
        }
        if let Some(pg) = self.pending_go.take() {
            self.go(ctx, pg);
        }
    }
}
