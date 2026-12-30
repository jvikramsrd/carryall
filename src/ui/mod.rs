//! The desktop app: sidebar navigation, pages, background jobs, toasts.

mod apps_page;
mod backup;
mod browse;
mod copies_page;
mod demo;
mod history;
mod home;
mod icons;
mod pick;
mod restore;
mod settings_page;
mod theme;
mod util;
mod verify;
mod widgets;

use crate::core::{self, Job, Msg, Progress, Report};
use crate::settings::{Settings, ThemePref};
use eframe::egui::{self, Align, Align2, Color32, Context, CornerRadius, Frame, Id, Key, Layout, Margin, RichText, Sense, Stroke, Ui, pos2, vec2};
use icons::Icon;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Instant;
use widgets::{Btn, Tone};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Backup,
    Restore,
    Copies,
    Apps,
    Verify,
    History,
    Settings,
}

impl Page {
    const ALL: [Page; 8] = [Page::Home, Page::Backup, Page::Restore, Page::Copies, Page::Apps, Page::Verify, Page::History, Page::Settings];

    fn label(self) -> &'static str {
        match self {
            Page::Home => "Home",
            Page::Backup => "Back up",
            Page::Restore => "Restore",
            Page::Copies => "Safe copies",
            Page::Apps => "Apps",
            Page::Verify => "Check a backup",
            Page::History => "History",
            Page::Settings => "Settings",
        }
    }

    /// For the narrow side bar.
    fn short(self) -> &'static str {
        match self {
            Page::Copies => "Copies",
            Page::Verify => "Check",
            p => p.label(),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Page::Home => Icon::Home,
            Page::Backup => Icon::Backup,
            Page::Restore => Icon::Restore,
            Page::Copies => Icon::Disk,
            Page::Apps => Icon::Archive,
            Page::Verify => Icon::ShieldCheck,
            Page::History => Icon::Clock,
            Page::Settings => Icon::Sliders,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Backup,
    Restore,
    Verify,
    /// Bringing the newest backup to the places that have no copy of it yet.
    Copy,
    /// Signing in to an online account through rclone.
    Connect,
}

pub struct Running {
    kind: Kind,
    title: String,
    rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    progress: Arc<Progress>,
    start: Instant,
    log: Vec<String>,
    /// Smoothed bytes per second.
    speed: f64,
    last: (Instant, u64),
    archive: Option<PathBuf>,
}

pub struct Toast {
    tone: Tone,
    text: String,
    born: f64,
}

/// What the last job reported, shown at the top of the page it came from.
pub struct ResultCard {
    ok: bool,
    cancelled: bool,
    title: String,
    message: String,
    path: Option<PathBuf>,
    warnings: usize,
    details: Vec<String>,
    page: Page,
    /// Archive that can be verified straight away.
    can_verify: bool,
    /// The readable list of apps written by a restore.
    app_list: Option<PathBuf>,
}

pub struct App {
    settings: Settings,
    page: Page,
    page_since: f64,
    applied_theme: Option<ThemePref>,
    applied_scale: u16,
    running: Option<Running>,
    toasts: Vec<Toast>,
    result: Option<ResultCard>,
    backup: backup::State,
    restore: restore::State,
    verify: verify::State,
    copies: copies_page::State,
    apps: apps_page::State,
    settings_state: settings_page::State,
    history: history::State,
    finder: history::Finder,
    pending_go: Option<Page>,
    spot_rx: Option<Receiver<crate::drives::Spot>>,
    shortcuts_open: bool,
    licenses_open: bool,
    demo: Option<demo::Demo>,
    selftest: Option<demo::SelfTest>,
}

pub fn run() -> eframe::Result {
    // The app id must match the launcher (carryall.desktop) for docks, taskbars and window rules (Hyprland's
    // `class:` rules, for instance) to recognise the window. Without it the toolkit would use the title.
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Carryall")
        .with_app_id("carryall")
        .with_inner_size([1100.0, 740.0])
        .with_min_inner_size([600.0, 480.0])
        .with_drag_and_drop(true);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    eframe::run_native("Carryall", eframe::NativeOptions { viewport, ..Default::default() }, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

fn load_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory_with_format(include_bytes!("../../packaging/linux/carryall.png"), image::ImageFormat::Png).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData { rgba: img.into_raw(), width, height })
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install(&cc.egui_ctx);
        let settings = Settings::load();
        let demo = demo::Demo::from_env();
        let mut app = App {
            backup: backup::State::new(&settings),
            restore: restore::State::new(&settings),
            verify: verify::State::default(),
            copies: copies_page::State::default(),
            apps: apps_page::State::default(),
            settings,
            page: Page::Home,
            page_since: 0.0,
            applied_theme: None,
            applied_scale: 100,
            running: None,
            toasts: Vec::new(),
            result: None,
            settings_state: settings_page::State::default(),
            history: history::State::default(),
            finder: history::Finder::default(),
            pending_go: None,
            spot_rx: None,
            shortcuts_open: false,
            licenses_open: false,
            demo,
            selftest: demo::SelfTest::from_env(),
        };
        app.apply_theme(&cc.egui_ctx);
        app
    }

    fn apply_theme(&mut self, ctx: &Context) {
        if self.applied_theme != Some(self.settings.theme) {
            ctx.set_theme(match self.settings.theme {
                ThemePref::System => egui::ThemePreference::System,
                ThemePref::Light => egui::ThemePreference::Light,
                ThemePref::Dark => egui::ThemePreference::Dark,
            });
            self.applied_theme = Some(self.settings.theme);
        }
        // only when the setting changes, so Ctrl and + or - still work
        if self.applied_scale != self.settings.text_scale {
            ctx.set_zoom_factor(f32::from(self.settings.text_scale.clamp(100, 200)) / 100.0);
            self.applied_scale = self.settings.text_scale;
        }
    }

    fn save(&self) {
        let _ = self.settings.save();
    }

    fn go(&mut self, ctx: &Context, page: Page) {
        if self.page != page {
            self.page = page;
            self.page_since = ctx.input(|i| i.time);
            ctx.request_repaint();
        }
    }

    fn toast(&mut self, ctx: &Context, tone: Tone, text: impl Into<String>) {
        let born = ctx.input(|i| i.time);
        self.toasts.push(Toast { tone, text: text.into(), born });
        ctx.request_repaint();
    }

    fn busy(&self) -> bool {
        self.running.is_some()
    }

    // -- background jobs -------------------------------------------------

    fn spawn<F>(&mut self, ctx: &Context, kind: Kind, title: &str, archive: Option<PathBuf>, f: F)
    where
        F: FnOnce(&Job) -> anyhow::Result<Report> + Send + 'static,
    {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Progress::default());
        let job = Job { tx, cancel: cancel.clone(), progress: progress.clone() };
        let c = ctx.clone();
        std::thread::spawn(move || {
            let msg = match f(&job) {
                Ok(r) => Msg::Done(Box::new(r)),
                Err(e) => Msg::Failed(format!("{e:#}")),
            };
            let _ = job.tx.send(msg);
            c.request_repaint();
        });
        self.result = None;
        self.running = Some(Running {
            kind,
            title: title.to_string(),
            rx,
            cancel,
            progress,
            start: Instant::now(),
            log: Vec::new(),
            speed: 0.0,
            last: (Instant::now(), 0),
            archive,
        });
    }

    fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.spot_rx {
            match rx.try_recv() {
                Ok(spot) => {
                    self.spot_rx = None;
                    self.settings.last_spot = Some(spot);
                    self.save();
                }
                Err(TryRecvError::Empty) => {}
                Err(_) => self.spot_rx = None,
            }
        }
        let mut outcome: Option<Result<Report, String>> = None;
        if let Some(run) = &mut self.running {
            loop {
                match run.rx.try_recv() {
                    Ok(Msg::Log(s)) => {
                        run.log.push(s);
                        if run.log.len() > 500 {
                            run.log.remove(0);
                        }
                    }
                    Ok(Msg::Done(r)) => outcome = Some(Ok(*r)),
                    Ok(Msg::Failed(e)) => outcome = Some(Err(e)),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        // Demo runs keep the sender alive; real jobs always send a result first.
                        if outcome.is_none() && self.demo.is_none() {
                            outcome = Some(Err("The operation stopped unexpectedly.".into()));
                        }
                        break;
                    }
                }
            }
            // Smooth the transfer speed (about a one second window).
            let done = run.progress.bytes_done.load(Ordering::Relaxed);
            let dt = run.last.0.elapsed().as_secs_f64();
            if dt >= 0.5 && self.demo.is_none() {
                let inst = done.saturating_sub(run.last.1) as f64 / dt;
                run.speed = if run.speed == 0.0 { inst } else { run.speed * 0.6 + inst * 0.4 };
                run.last = (Instant::now(), done);
            }
            let interval = if run.kind == Kind::Connect { 250 } else { 100 };
            ctx.request_repaint_after(std::time::Duration::from_millis(interval));
        }
        if let Some(res) = outcome
            && let Some(run) = self.running.take() {
                self.finish(ctx, run, res);
            }
    }

    fn finish(&mut self, ctx: &Context, run: Running, res: Result<Report, String>) {
        let page = match run.kind {
            Kind::Backup => Page::Backup,
            Kind::Restore => Page::Restore,
            Kind::Verify => Page::Verify,
            Kind::Copy | Kind::Connect => Page::Copies,
        };
        match res {
            Ok(rep) => {
                if let Some(rec) = rep.record.clone() {
                    let path = rec.path.clone();
                    let (tx, rx) = channel();
                    let c = ctx.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(crate::drives::at(&path));
                        c.request_repaint();
                    });
                    self.spot_rx = Some(rx);
                    self.settings.record_backup(rec);
                    self.save();
                }
                if let Some(name) = rep.path.as_ref().filter(|_| !rep.copied.is_empty()).and_then(|p| p.file_name()) {
                    for c in self.settings.copies.iter_mut().filter(|c| rep.copied.contains(&c.to)) {
                        (c.last, c.last_unix) = (name.to_string_lossy().into_owned(), core::now_unix());
                    }
                    self.save();
                }
                self.copies.refresh();
                if run.kind == Kind::Verify
                    && let Some(a) = &run.archive {
                        self.settings.record_verify(a, true);
                        self.save();
                    }
                self.toast(ctx, Tone::Ok, rep.title.clone());
                self.result = Some(ResultCard {
                    ok: true,
                    cancelled: false,
                    title: rep.title,
                    message: rep.message,
                    can_verify: run.kind == Kind::Backup && rep.path.is_some(),
                    app_list: rep.app_list,
                    path: rep.path,
                    warnings: rep.warnings,
                    details: run.log,
                    page,
                });
            }
            Err(e) => {
                let cancelled = e == "Cancelled";
                if run.kind == Kind::Verify && !cancelled
                    && let Some(a) = &run.archive {
                        self.settings.record_verify(a, false);
                        self.save();
                    }
                self.toast(ctx, if cancelled { Tone::Warn } else { Tone::Err }, if cancelled { "Cancelled".to_string() } else { format!("{} failed", run.title) });
                self.result = Some(ResultCard {
                    ok: false,
                    cancelled,
                    title: if cancelled { "Cancelled".into() } else { "Something went wrong".into() },
                    message: if cancelled { "Nothing was changed on the destination that needs cleaning up.".into() } else { e },
                    path: None,
                    warnings: 0,
                    details: run.log,
                    page,
                    can_verify: false,
                    app_list: None,
                });
            }
        }
    }

    // -- frame -----------------------------------------------------------

    fn handle_input(&mut self, ctx: &Context) {
        let (cmd, keys, f1, esc) = ctx.input(|i| {
            let nums = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8].map(|k| i.key_pressed(k));
            (i.modifiers.command, nums, i.key_pressed(Key::F1), i.key_pressed(Key::Escape))
        });
        if self.busy() || self.restore.has_preview() || self.shortcuts_open || self.licenses_open {
            if esc && !self.busy() {
                self.shortcuts_open = false;
                self.licenses_open = false;
            }
            return;
        }
        if cmd {
            for (n, pressed) in keys.iter().enumerate() {
                if *pressed {
                    self.go(ctx, Page::ALL[n]);
                }
            }
        }
        if f1 {
            self.shortcuts_open = !self.shortcuts_open;
        }
        if esc {
            self.shortcuts_open = false;
        }
        // Files dropped anywhere on the window.
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for p in dropped {
            self.handle_drop(ctx, p);
        }
    }

    fn handle_drop(&mut self, ctx: &Context, p: PathBuf) {
        let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if p.is_dir() {
            self.go(ctx, Page::Backup);
            self.backup.add_folder(&mut self.settings, p);
            self.save();
            self.toast(ctx, Tone::Accent, "Folder added to your backup");
        } else if name.ends_with(".json") {
            self.go(ctx, Page::Apps);
            self.apps.load_file(ctx, p);
        } else if name.ends_with(".zst") || name.ends_with(".enc") || name.contains(".tar") {
            if self.page == Page::Verify {
                self.verify.pick.set(ctx, p);
            } else if self.page == Page::Apps {
                self.apps.use_backup(ctx, p);
            } else {
                self.go(ctx, Page::Restore);
                self.restore.pick.set(ctx, p);
            }
        } else {
            self.toast(ctx, Tone::Warn, "Drop a backup file, an app list (.json) or a folder");
        }
    }

    fn welcome_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        let mut pick: Option<Page> = None;
        ui.vertical_centered(|ui| {
            let picture = ui.available_height() > 420.0; // a very low window needs the room for the buttons
            ui.add_space((ui.available_height() / 2.0 - if picture { 150.0 } else { 100.0 }).max(24.0));
            if picture {
                widgets::journey(ui);
                ui.add_space(16.0);
            }
            ui.label(RichText::new("Carryall").font(theme::font_h(40.0)).color(p.text));
            ui.label(RichText::new("Keeps your files safe, and brings them along to a new computer").size(15.0).color(p.muted));
            ui.add_space(24.0);
            let width = 2.0 * 180.0 + 12.0;
            ui.allocate_ui(vec2(width, 48.0), |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if widgets::button_w(ui, "Back up", Btn::Primary, Icon::Backup, 180.0).clicked() {
                        pick = Some(Page::Backup);
                    }
                    if widgets::button_w(ui, "Restore", Btn::Secondary, Icon::Restore, 180.0).clicked() {
                        pick = Some(Page::Restore);
                    }
                });
            });
            ui.add_space(12.0);
            ui.label(RichText::new("Back up saves your files somewhere safe. Restore brings them back from a backup you made.").size(13.0).color(p.muted));
        });
        if let Some(page) = pick {
            self.settings.welcomed = true;
            self.save();
            self.go(ctx, page);
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, ctx: &Context, compact: bool) {
        let p = theme::pal(ui);
        // Brand
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(10), p.accent);
            icons::paint(ui.painter(), egui::Rect::from_center_size(r.center(), vec2(20.0, 20.0)), Icon::Shield, Color32::WHITE, p.accent);
            if !compact {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new("Carryall").font(theme::font_h(18.0)).color(p.text));
                    ui.label(RichText::new("Windows ⇄ Linux").size(11.5).color(p.muted));
                });
            }
        });
        ui.add_space(20.0);
        // Navigation is the densest part of the app: rows sit close together, and a section
        // caption sits nearer its own items than the section above it, so each group reads as one.
        ui.spacing_mut().item_spacing.y = 4.0;
        for (n, page) in Page::ALL.into_iter().enumerate() {
            // what people come for, then looking after the backups, then the rest
            if let Some(caption) = [(4, "Tools"), (7, "App")].iter().find(|c| c.0 == n).map(|c| c.1) {
                ui.add_space(16.0);
                if compact {
                    widgets::divider(ui);
                } else {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new(caption).font(theme::font_sb(11.5)).color(p.faint));
                    });
                }
            }
            self.nav_item(ui, ctx, page, n, compact);
        }
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            // Theme switch
            let (icon, label) = match self.settings.theme {
                ThemePref::System => (Icon::Monitor, "Theme: Auto"),
                ThemePref::Light => (Icon::Sun, "Theme: Light"),
                ThemePref::Dark => (Icon::Moon, "Theme: Dark"),
            };
            let r = if compact { widgets::icon_button(ui, icon, label) } else { widgets::button_i(ui, label, Btn::Ghost, true, Some(icon)) };
            if r.clicked() {
                self.settings.theme = match self.settings.theme {
                    ThemePref::System => ThemePref::Light,
                    ThemePref::Light => ThemePref::Dark,
                    ThemePref::Dark => ThemePref::System,
                };
                self.save();
            }
            if !compact {
                ui.horizontal(|ui| {
                    let os = if cfg!(windows) { Icon::Windows } else { Icon::Linux };
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    icons::paint(ui.painter(), r, os, p.faint, p.sidebar);
                    ui.label(RichText::new(format!("v{}  ·  F1 shortcuts", env!("CARGO_PKG_VERSION"))).size(11.5).color(p.faint));
                });
            }
        });
    }

    fn nav_item(&mut self, ui: &mut Ui, ctx: &Context, page: Page, n: usize, compact: bool) {
        let p = theme::pal(ui);
        let size = vec2(ui.available_width(), if compact { 52.0 } else { 36.0 });
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let sel = self.page == page;
        let t_sel = ctx.animate_bool_with_time(resp.id.with("sel"), sel, 0.18);
        let t_hov = ctx.animate_bool_with_time(resp.id.with("hov"), resp.hovered() && !sel, 0.12);
        let bg = Color32::TRANSPARENT.lerp_to_gamma(p.hover, t_hov).lerp_to_gamma(p.accent_soft, t_sel);
        ui.painter().rect_filled(rect, CornerRadius::same(10), bg);
        if t_sel > 0.01 {
            let bar = egui::Rect::from_min_size(pos2(rect.left(), rect.center().y - 9.0 * t_sel), vec2(3.0, 18.0 * t_sel));
            ui.painter().rect_filled(bar, CornerRadius::same(2), p.accent);
        }
        let fg = p.muted.lerp_to_gamma(p.text, t_hov.max(t_sel)).lerp_to_gamma(p.accent_text_on_soft(), t_sel);
        let ix = if compact { rect.center().x } else { rect.left() + 26.0 };
        icons::paint(ui.painter(), egui::Rect::from_center_size(pos2(ix, rect.center().y - if compact { 8.0 } else { 0.0 }), vec2(20.0, 20.0)), page.icon(), fg, bg);
        if compact {
            // an icon alone is a riddle
            ui.painter().text(pos2(ix, rect.bottom() - 11.0), Align2::CENTER_CENTER, page.short(), theme::font(11.0), fg);
        } else {
            ui.painter().text(pos2(rect.left() + 46.0, rect.center().y), Align2::LEFT_CENTER, page.label(), if sel { theme::font_sb(14.0) } else { theme::font(14.0) }, fg);
            let hint = format!("Ctrl+{}", n + 1);
            ui.painter().text(pos2(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, hint, theme::font(11.0), p.faint.gamma_multiply(t_hov.max(0.0)));
        }
        widgets::focus_ring(ui, rect, 10.0, &resp);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, sel, page.label()));
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        let resp = if compact { resp.on_hover_text(page.label()) } else { resp };
        if resp.clicked() {
            self.go(ctx, page);
        }
    }

    fn page_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let t = ((ctx.input(|i| i.time) - self.page_since) / 0.22).clamp(0.0, 1.0) as f32;
        let ease = 1.0 - (1.0 - t).powi(3);
        if t < 1.0 {
            ctx.request_repaint();
        }
        if self.page == Page::Backup || (self.page == Page::Restore && self.restore.pick.header.is_some()) {
            let pal = theme::pal(ui);
            let bar = Frame::new().fill(pal.bg).inner_margin(Margin { left: 0, right: 0, top: 10, bottom: 0 });
            egui::Panel::bottom("action_bar").frame(bar).show(ui, |ui| {
                let w = ui.available_width().min(920.0);
                let pad = ((ui.available_width() - w) / 2.0).max(0.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(pad);
                    ui.vertical(|ui| {
                        ui.set_width(w - 4.0);
                        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                        if self.page == Page::Backup {
                            self.backup_bar(ui, ctx);
                        } else {
                            self.restore_bar(ui, ctx);
                        }
                    });
                });
            });
        }
        // each page remembers its own place
        egui::ScrollArea::vertical().id_salt(("page", self.page as u8)).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_opacity(ease);
            ui.add_space((1.0 - ease) * 14.0);
            let avail = ui.available_width();
            let w = avail.min(920.0);
            let pad = ((avail - w) / 2.0).max(0.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                    ui.set_width(w - 4.0);
                    self.result_ui(ui, ctx);
                    match self.page {
                        Page::Home => self.home_ui(ui, ctx),
                        Page::Backup => self.backup_ui(ui, ctx),
                        Page::Restore => self.restore_ui(ui, ctx),
                        Page::Copies => self.copies_ui(ui, ctx),
                        Page::Apps => self.apps_ui(ui, ctx),
                        Page::Verify => self.verify_ui(ui, ctx),
                        Page::History => self.history_ui(ui, ctx),
                        Page::Settings => self.settings_ui(ui, ctx),
                    }
                    ui.add_space(24.0);
                });
            });
        });
    }

    /// The outcome of the last backup, restore or verify, on the page it belongs to.
    fn result_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(r) = &self.result else { return };
        if r.page != self.page {
            return;
        }
        let tone = if r.ok { Tone::Ok } else if r.cancelled { Tone::Warn } else { Tone::Err };
        let icon = if r.ok { Icon::Check } else { Icon::Alert };
        let (mut dismiss, mut reveal, mut verify, mut reveal_list) = (false, false, false, false);
        let title = if r.warnings > 0 { format!("{} ({} warning{})", r.title, r.warnings, if r.warnings == 1 { "" } else { "s" }) } else { r.title.clone() };
        widgets::banner(ui, tone, icon, &title, &r.message, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if r.ok && r.path.is_some() && widgets::button_i(ui, "Show in folder", Btn::Secondary, true, Some(Icon::Reveal)).clicked() {
                    reveal = true;
                }
                if r.app_list.is_some() && widgets::button_i(ui, "Show app list", Btn::Secondary, true, Some(Icon::Archive)).clicked() {
                    reveal_list = true;
                }
                if r.can_verify && widgets::button_i(ui, "Check it now", Btn::Secondary, true, Some(Icon::ShieldCheck)).clicked() {
                    verify = true;
                }
                if widgets::button_i(ui, "Dismiss", Btn::Ghost, true, Some(Icon::X)).clicked() {
                    dismiss = true;
                }
            });
            if !r.details.is_empty() {
                ui.add_space(4.0);
                egui::CollapsingHeader::new(RichText::new(format!("Details ({} lines)", r.details.len())).size(12.5)).id_salt("result_details").show(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                        for l in &r.details {
                            ui.label(RichText::new(l).monospace().size(12.0));
                        }
                    });
                });
            }
        });
        ui.add_space(4.0);
        let path = r.path.clone();
        if reveal
            && let Some(p) = &path {
                util::reveal(p);
            }
        if reveal_list
            && let Some(p) = self.result.as_ref().and_then(|r| r.app_list.clone()) {
                util::reveal(&p);
            }
        if verify
            && let Some(p) = path {
                if core::is_encrypted(&p) {
                    // The password was never kept: ask for it on the Verify page.
                    self.verify.pick.set(ctx, p);
                    self.go(ctx, Page::Verify);
                } else {
                    self.start_verify(ctx, p, None, Vec::new());
                }
            }
        if dismiss {
            self.result = None;
        }
    }

    pub(crate) fn start_verify(&mut self, ctx: &Context, archive: PathBuf, password: Option<String>, bases: Vec<PathBuf>) {
        let a = archive.clone();
        self.go(ctx, Page::Verify);
        self.spawn(ctx, Kind::Verify, "Checking backup", Some(archive), move |job| core::verify_with(&a, password.as_deref(), &bases, job));
    }

    // -- overlays ----------------------------------------------------------

    fn job_modal(&mut self, ctx: &Context) {
        let Some(run) = &self.running else { return };
        let p = theme::pal_ctx(ctx);
        let cancelled = run.cancel.load(Ordering::Relaxed);
        let (done, total) = (run.progress.bytes_done.load(Ordering::Relaxed), run.progress.bytes_total.load(Ordering::Relaxed));
        let (fd, ft) = (run.progress.files_done.load(Ordering::Relaxed), run.progress.files_total.load(Ordering::Relaxed));
        let frac = (total > 0).then(|| done as f32 / total as f32);
        let smooth = frac.map(|f| ctx.animate_value_with_time(Id::unique("job_frac"), f, 0.25));
        let elapsed = run.start.elapsed().as_secs();
        let eta = (run.speed > 1.0 && total > done).then(|| ((total - done) as f64 / run.speed) as u64);
        let phase = run.progress.phase().label();
        let item = run.progress.item();
        let icon = match run.kind {
            Kind::Backup => Icon::Backup,
            Kind::Restore => Icon::Restore,
            Kind::Verify => Icon::ShieldCheck,
            Kind::Copy => Icon::Disk,
            Kind::Connect => Icon::Cloud,
        };
        let mut do_cancel = false;
        egui::Modal::new(Id::unique("job_modal")).backdrop_color(Color32::from_black_alpha(if p.dark { 170 } else { 100 })).show(ctx, |ui| {
            Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width((ctx.content_rect().width() - 80.0).clamp(240.0, 440.0));
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 20.0, p.accent_soft);
                icons::paint(ui.painter(), egui::Rect::from_center_size(r.center(), vec2(22.0, 22.0)), icon, p.accent_text_on_soft(), p.accent_soft);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(&run.title).font(theme::font_h(18.0)).color(p.text));
                    ui.label(RichText::new(if cancelled { "Cancelling…" } else if run.kind == Kind::Connect { "Waiting for you. Come back here when the browser says it is done." } else { phase }).color(p.muted));
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let pct = smooth.map(|f| format!("{:.0}%", f.clamp(0.0, 1.0) * 100.0)).unwrap_or_else(|| "…".into());
                ui.label(RichText::new(pct).font(theme::font_sb(34.0)).color(p.text));
                ui.with_layout(Layout::right_to_left(Align::BOTTOM), |ui| {
                    ui.label(RichText::new(format!("{} elapsed", util::fmt_secs(elapsed))).size(12.5).color(p.muted));
                });
            });
            widgets::progress_bar(ui, smooth, 12.0);
            if total > 0 {
                let mut line = format!("{} of {}", core::human(done), core::human(total));
                if run.speed > 1.0 {
                    line.push_str(&format!("  ·  {}/s", core::human(run.speed as u64)));
                }
                if let Some(e) = eta {
                    line.push_str(&format!("  ·  about {} left", util::fmt_secs(e)));
                }
                ui.label(RichText::new(line).color(p.text));
            }
            if ft > 0 {
                ui.label(RichText::new(format!("{} of {}", core::fmt_int(fd), core::count_files(ft))).size(12.5).color(p.muted));
            }
            if !item.is_empty() {
                ui.label(RichText::new(util::truncate_start(&item, 62)).monospace().size(11.5).color(p.faint));
            }
            ui.add_space(6.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button(ui, if cancelled { "Cancelling…" } else { "Cancel" }, Btn::Secondary, !cancelled).clicked() {
                    do_cancel = true;
                }
            });
            });
        });
        if do_cancel {
            run.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn shortcuts_modal(&mut self, ctx: &Context) {
        if !self.shortcuts_open {
            return;
        }
        let p = theme::pal_ctx(ctx);
        let rows: [(&str, &str); 7] = [("Ctrl + 1 … 8", "Switch page"), ("Ctrl + plus / minus", "Larger or smaller text"), ("F1", "Show or hide this help"), ("Esc", "Close dialogs"), ("Tab / Shift + Tab", "Move between controls"), ("Space / Enter", "Press the focused button"), ("Drop a file or folder", "Open a backup, an app list, or add a folder")];
        let m = egui::Modal::new(Id::unique("shortcuts")).show(ctx, |ui| {
            Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width((ctx.content_rect().width() - 80.0).clamp(240.0, 400.0));
            ui.label(RichText::new("Keyboard shortcuts").font(theme::font_h(19.0)).color(p.text));
            ui.add_space(6.0);
            for (k, d) in rows {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(k).monospace().color(p.accent_text_on_soft()));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(d).color(p.muted)));
                });
            }
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::button(ui, "Close", Btn::Primary, true).clicked() {
                    ui.close();
                }
            });
            });
        });
        if m.should_close() {
            self.shortcuts_open = false;
        }
    }

    fn licenses_modal(&mut self, ctx: &Context) {
        if !self.licenses_open {
            return;
        }
        static LINES: std::sync::LazyLock<Vec<&str>> = std::sync::LazyLock::new(|| crate::licenses().lines().collect());
        let p = theme::pal_ctx(ctx);
        let screen = ctx.content_rect();
        let m = egui::Modal::new(Id::unique("licenses")).show(ctx, |ui| {
            Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width((screen.width() - 80.0).clamp(240.0, 720.0));
                ui.label(RichText::new("Licences").font(theme::font_h(19.0)).color(p.text));
                ui.label(RichText::new("Carryall's own licence first, then the libraries inside it.").color(p.muted));
                ui.add_space(6.0);
                let row = ui.fonts_mut(|f| f.row_height(&egui::FontId::monospace(12.0)));
                egui::ScrollArea::both().max_height((screen.height() - 220.0).max(120.0)).auto_shrink([false, false]).show_rows(ui, row, LINES.len(), |ui, range| {
                    for l in &LINES[range] {
                        ui.add(egui::Label::new(RichText::new(*l).monospace().size(12.0).color(p.text)).extend());
                    }
                });
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button(ui, "Close", Btn::Primary, true).clicked() {
                        ui.close();
                    }
                });
            });
        });
        if m.should_close() {
            self.licenses_open = false;
        }
    }

    fn drop_overlay(&self, ctx: &Context) {
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let t = ctx.animate_bool_with_time(Id::unique("drop_t"), hovering, 0.15);
        if t < 0.01 {
            return;
        }
        let p = theme::pal_ctx(ctx);
        let screen = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop_layer")));
        painter.rect_filled(screen, 0.0, Color32::from_black_alpha(120).gamma_multiply(t));
        let box_r = egui::Rect::from_center_size(screen.center(), vec2((screen.width() - 60.0).clamp(240.0, 420.0), 190.0));
        painter.rect(box_r, CornerRadius::same(18), p.card.gamma_multiply(t), Stroke::new(2.0, p.accent.gamma_multiply(t)), egui::StrokeKind::Inside);
        icons::paint(&painter, egui::Rect::from_center_size(pos2(box_r.center().x, box_r.top() + 62.0), vec2(40.0, 40.0)), Icon::Archive, p.accent.gamma_multiply(t), p.card);
        painter.text(pos2(box_r.center().x, box_r.top() + 112.0), Align2::CENTER_CENTER, "Drop to open", theme::font_h(21.0), p.text.gamma_multiply(t));
        painter.text(pos2(box_r.center().x, box_r.top() + 142.0), Align2::CENTER_CENTER, "A backup, an app list or a folder", theme::font(13.5), p.muted.gamma_multiply(t));
    }

    fn toasts_ui(&mut self, ctx: &Context) {
        let now = ctx.input(|i| i.time);
        const LIFE: f64 = 4.5;
        self.toasts.retain(|t| now - t.born < LIFE);
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
        let p = theme::pal_ctx(ctx);
        egui::Area::new(Id::unique("toasts")).anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -20.0)).order(egui::Order::Tooltip).interactable(false).show(ctx, |ui| {
            ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
                for t in self.toasts.iter().rev() {
                    let age = now - t.born;
                    let a = ((age / 0.18).min(1.0).min(((LIFE - age) / 0.35).clamp(0.0, 1.0))) as f32;
                    let (fg, _) = widgets::tone(p, t.tone);
                    ui.scope(|ui| {
                        ui.set_opacity(a);
                        ui.add_space((1.0 - a) * 8.0);
                        Frame::new()
                            .fill(p.card)
                            .stroke(Stroke::new(1.0, p.border_strong))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(14, 10))
                            .shadow(egui::Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(if p.dark { 120 } else { 40 }) })
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                    let icon = match t.tone {
                                        Tone::Ok => Icon::Check,
                                        Tone::Warn | Tone::Err => Icon::Alert,
                                        _ => Icon::Info,
                                    };
                                    icons::paint(ui.painter(), r, icon, fg, p.card);
                                    ui.label(RichText::new(&t.text).color(p.text));
                                });
                            });
                    });
                }
            });
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.apply_theme(&ctx);
        self.poll(&ctx);
        let welcomed = self.settings.welcomed || !self.settings.history.is_empty();
        let (a, b, c, d) = (
            self.apps.poll(&ctx),
            self.backup.poll(&ctx, &self.settings, welcomed && matches!(self.page, Page::Home | Page::Backup), welcomed && self.page == Page::Backup),
            self.restore.poll(ctx.clone()),
            self.verify.poll(),
        );
        let e = welcomed && matches!(self.page, Page::Home | Page::Backup | Page::Copies) && self.selftest.is_none() && self.copies.poll(&ctx, &self.settings);
        // not before the first-start question is answered, or finding something would take the screen away
        if welcomed && matches!(self.page, Page::Home | Page::History) && self.demo.is_none() && self.selftest.is_none() && self.finder.poll(&ctx, &mut self.settings) {
            let _ = self.settings.save();
            ctx.request_repaint();
        }
        if a || b || c || d || e {
            ctx.request_repaint();
        }
        self.handle_input(&ctx);

        // Only on the very first start: nothing but the two things people come for.
        if !self.settings.welcomed && (self.settings.history.is_empty() && self.demo.is_none() || self.demo.as_ref().is_some_and(|d| d.welcome())) && self.selftest.is_none() {
            let p = theme::pal_ctx(&ctx);
            egui::CentralPanel::default().frame(Frame::new().fill(p.bg)).show(ui, |ui| self.welcome_ui(ui, &ctx));
            self.toasts_ui(&ctx);
            self.demo_tick(&ctx);
            return;
        }

        let p = theme::pal_ctx(&ctx);
        let compact = ui.max_rect().width() < 880.0;
        egui::Panel::left("nav")
            .exact_size(if compact { 84.0 } else { 232.0 })
            .resizable(false)
            .frame(Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(if compact { 10 } else { 14 }, 18)).stroke(Stroke::new(1.0, p.border)))
            .show(ui, |ui| self.sidebar(ui, &ctx, compact));
        egui::CentralPanel::default().frame(Frame::new().fill(p.bg).inner_margin(Margin::symmetric(28, 22))).show(ui, |ui| self.page_ui(ui, &ctx));

        self.job_modal(&ctx);
        self.preview_modal(&ctx);
        self.shortcuts_modal(&ctx);
        self.licenses_modal(&ctx);
        self.drop_overlay(&ctx);
        self.toasts_ui(&ctx);
        self.demo_tick(&ctx);
        self.selftest_tick(&ctx);
    }
}
