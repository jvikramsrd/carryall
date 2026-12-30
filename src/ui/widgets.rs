//! Reusable, hand-drawn widgets: cards, buttons, switches, segmented controls,
//! progress bars and friends. Everything reads colours from the active palette.

use super::icons::{self, Icon};
use super::theme::{self, Pal};
use eframe::egui::{self, Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, Response, RichText, Sense, Shadow, Stroke, StrokeKind, Ui, WidgetInfo, Role, pos2, vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Neutral,
    Accent,
    Ok,
    Warn,
    Err,
}

/// (foreground, soft background) for a tone.
pub fn tone(p: &Pal, t: Tone) -> (Color32, Color32) {
    match t {
        Tone::Neutral => (p.muted, p.hover),
        Tone::Accent => (p.accent_text_on_soft(), p.accent_soft),
        Tone::Ok => (p.ok, p.ok_soft),
        Tone::Warn => (p.warn, p.warn_soft),
        Tone::Err => (p.err, p.err_soft),
    }
}

impl Pal {
    /// Accent colour that stays readable on `accent_soft`.
    pub fn accent_text_on_soft(&self) -> Color32 {
        self.accent_text
    }
}

fn rounding(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}

pub fn focus_ring(ui: &Ui, rect: Rect, radius: f32, resp: &Response) {
    if resp.has_focus() {
        let p = theme::pal(ui);
        ui.painter().rect_stroke(rect.expand(2.0), rounding(radius + 2.0), Stroke::new(2.0, p.accent.gamma_multiply(0.65)), StrokeKind::Outside);
    }
}

// ---------------------------------------------------------------------------
// Containers
// ---------------------------------------------------------------------------

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = theme::pal(ui);
    Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(rounding(14.0))
        .inner_margin(Margin::same(20))
        .shadow(Shadow { offset: [0, 1], blur: 3, spread: 0, color: Color32::from_black_alpha(if p.dark { 70 } else { 10 }) })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// The small drawing on the first screen: from this computer, protected, to a drive or the cloud.
pub fn journey(ui: &mut Ui) {
    let p = theme::pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(270.0, 76.0), Sense::hover());
    let (c, paint) = (r.center(), ui.painter());
    for side in [-1.0, 1.0] {
        for i in 0..4 {
            paint.circle_filled(pos2(c.x + side * (49.0 + i as f32 * 9.0), c.y), 1.7, p.border_strong);
        }
    }
    let place = |x: f32, half: f32, icon: Icon, size: f32, fg: Color32, bg: Color32| {
        let at = pos2(c.x + x, c.y);
        paint.circle_filled(at, half, bg);
        icons::paint(paint, Rect::from_center_size(at, vec2(size, size)), icon, fg, bg);
    };
    let (blue, blue_soft) = theme::folder_colours(p, Icon::Doc);
    let (teal, teal_soft) = theme::folder_colours(p, Icon::Video);
    place(-108.0, 26.0, Icon::Monitor, 26.0, blue, blue_soft);
    place(0.0, 38.0, Icon::ShieldCheck, 38.0, Color32::WHITE, p.accent);
    place(108.0, 26.0, Icon::Disk, 26.0, teal, teal_soft);
}

/// A heading with its small picture. The picture only repeats the words, so screen readers get the words alone.
pub fn heading(ui: &mut Ui, icon: Icon, title: &str) {
    let p = theme::pal(ui);
    let line = ui.fonts_mut(|f| f.row_height(&theme::font_h(17.0)));
    // one piece, so that it lines up with a badge or a button beside it, and a long heading still wraps
    let text = ui.painter().layout(title.to_string(), theme::font_h(17.0), p.text, (ui.available_width() - 27.0).max(80.0));
    let (r, resp) = ui.allocate_exact_size(vec2(27.0 + text.size().x, text.size().y), Sense::hover());
    // The picture beside a title takes the text's own colour. The accent is saved for the one thing
    // that matters on a page: the primary action and the page you are on.
    icons::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 9.0, r.top() + line / 2.0), vec2(18.0, 18.0)), icon, p.muted, p.card);
    ui.painter().galley(pos2(r.left() + 27.0, r.top()), text, p.text);
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, title));
}

/// The coloured square with a picture beside a folder. Grey when the folder is not ticked.
pub fn folder_tile(ui: &mut Ui, icon: Icon, on: bool) {
    let p = theme::pal(ui);
    let (fg, soft) = if on { theme::folder_colours(p, icon) } else { (p.faint, p.hover) };
    let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
    ui.painter().rect_filled(r, rounding(8.0), soft);
    icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(17.0, 17.0)), icon, fg, soft);
}

pub fn card_title(ui: &mut Ui, icon: Icon, title: &str, hint: Option<&str>) {
    let p = theme::pal(ui);
    heading(ui, icon, title);
    if let Some(h) = hint {
        ui.label(RichText::new(h).size(12.5).color(p.muted));
    }
    ui.add_space(6.0);
}

/// A card for optional things: one line saying what is inside until it is opened.
pub fn fold(ui: &mut Ui, icon: Icon, title: &str, summary: &str, open: &mut bool, add: impl FnOnce(&mut Ui)) {
    card(ui, |ui| {
        let p = theme::pal(ui);
        ui.horizontal(|ui| {
            let text_w = (ui.available_width() - 90.0).max(120.0);
            ui.vertical(|ui| {
                ui.set_max_width(text_w);
                ui.spacing_mut().item_spacing.y = 1.0;
                heading(ui, icon, title);
                ui.label(RichText::new(summary).size(12.5).color(p.muted));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button_i(ui, if *open { "Hide" } else { "Show" }, Btn::Ghost, true, Some(if *open { Icon::ChevronDown } else { Icon::ChevronRight })).clicked() {
                    *open = !*open;
                }
            });
        });
        if *open {
            ui.add_space(8.0);
            divider(ui);
            add(ui);
        }
    });
}

pub fn page_header(ui: &mut Ui, title: &str, subtitle: &str) {
    let p = theme::pal(ui);
    ui.label(RichText::new(title).font(theme::font_h(28.0)).color(p.text));
    ui.label(RichText::new(subtitle).size(14.0).color(p.muted));
    ui.add_space(16.0);
}

pub fn field_label(ui: &mut Ui, text: &str) {
    let p = theme::pal(ui);
    ui.label(RichText::new(text).font(theme::font_sb(12.5)).color(p.muted));
}


pub fn divider(ui: &mut Ui) {
    let p = theme::pal(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, p.border);
}

/// A tinted message box with an icon.
pub fn banner<R>(ui: &mut Ui, t: Tone, icon: Icon, title: &str, text: &str, actions: impl FnOnce(&mut Ui) -> R) -> R {
    let p = theme::pal(ui);
    let (fg, soft) = tone(p, t);
    Frame::new()
        .fill(soft)
        .stroke(Stroke::new(1.0, fg.gamma_multiply(0.22)))
        .corner_radius(rounding(14.0))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                icons::paint(ui.painter(), r, icon, fg, soft);
                ui.vertical(|ui| {
                    ui.label(RichText::new(title).font(theme::font_sb(14.0)).color(fg));
                    if !text.is_empty() {
                        ui.label(RichText::new(text).color(p.text));
                    }
                    actions(ui)
                })
                .inner
            })
            .inner
        })
        .inner
}

/// The one big statement of the Home page: an icon, what is true now, and what to do about it on the right.
pub fn hero(ui: &mut Ui, t: Tone, icon: Icon, title: &str, text: &str, actions: impl FnOnce(&mut Ui)) {
    let p = theme::pal(ui);
    let (fg, soft) = tone(p, t);
    card(ui, |ui| {
        let wide = ui.available_width() > 620.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 28.0, soft);
            icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(28.0, 28.0)), icon, fg, soft);
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - if wide { 270.0 } else { 0.0 }).max(160.0));
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.add_space(4.0);
                ui.label(RichText::new(title).font(theme::font_h(20.0)).color(p.text));
                ui.label(RichText::new(text).color(p.muted));
                if !wide {
                    ui.add_space(8.0);
                }
            });
        });
        if wide {
            let r = ui.min_rect();
            let area = Rect::from_min_max(pos2(r.right() - 270.0, r.top()), r.right_bottom());
            ui.scope_builder(egui::UiBuilder::new().max_rect(area).layout(Layout::right_to_left(Align::Center)), actions);
        } else {
            ui.horizontal(actions);
        }
    });
}

pub fn empty_state(ui: &mut Ui, icon: Icon, title: &str, text: &str) {
    let p = theme::pal(ui);
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 32.0, p.accent_soft);
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(28.0, 28.0)), icon, p.accent_text_on_soft(), p.accent_soft);
        ui.add_space(6.0);
        ui.label(RichText::new(title).font(theme::font_h(18.0)).color(p.text));
        ui.label(RichText::new(text).color(p.muted));
    });
    ui.add_space(20.0);
}

pub fn stat_card(ui: &mut Ui, icon: Icon, label: &str, value: &str, sub: &str, t: Tone) {
    let p = theme::pal(ui);
    let (fg, soft) = tone(p, t);
    card(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
            ui.painter().rect_filled(r, rounding(10.0), soft);
            icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(18.0, 18.0)), icon, fg, soft);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(label).size(12.5).color(p.muted));
                let size = if ui.available_width() < 130.0 { 15.0 } else { 19.0 };
                ui.label(RichText::new(value).font(theme::font_sb(size)).color(p.text));
            });
        });
        ui.add_space(2.0);
        ui.vertical(|ui| ui.label(RichText::new(sub).size(12.5).color(p.muted)));
    });
}

/// The end of a path, as much as fits when `reserve` points are kept free for what stands to its right.
pub fn fit_path(ui: &Ui, s: &str, reserve: f32) -> String {
    super::util::truncate_start(s, (((ui.available_width() - reserve) / 7.8) as usize).clamp(12, 80))
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

pub fn button(ui: &mut Ui, label: &str, kind: Btn, enabled: bool) -> Response {
    button_i(ui, label, kind, enabled, None)
}

pub fn button_i(ui: &mut Ui, label: &str, kind: Btn, enabled: bool, icon: Option<Icon>) -> Response {
    button_sized(ui, label, kind, enabled, icon, 0.0)
}

/// A wider, taller button for the first-start screen.
pub fn button_w(ui: &mut Ui, label: &str, kind: Btn, icon: Icon, width: f32) -> Response {
    button_sized(ui, label, kind, true, Some(icon), width)
}

fn button_sized(ui: &mut Ui, label: &str, kind: Btn, enabled: bool, icon: Option<Icon>, width: f32) -> Response {
    let p = theme::pal(ui);
    let galley = ui.painter().layout_no_wrap(label.to_string(), theme::font_sb(13.5), Color32::PLACEHOLDER);
    let icon_w = if icon.is_some() { 25.0 } else { 0.0 };
    let size = if width > 0.0 { vec2(width, 48.0) } else { vec2(galley.size().x + icon_w + 32.0, 34.0) };
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let hov = ui.ctx().animate_bool_with_time(resp.id.with("hover"), enabled && resp.hovered(), 0.12);
    let down = enabled && resp.is_pointer_button_down_on();
    let (bg, fg, stroke) = if !enabled {
        match kind {
            Btn::Primary | Btn::Secondary => (p.hover, p.faint, Stroke::new(1.0, p.border)),
            _ => (Color32::TRANSPARENT, p.faint, Stroke::NONE),
        }
    } else {
        match kind {
            Btn::Primary => (p.accent.lerp_to_gamma(p.accent_hover, if down { 1.0 } else { hov }), Color32::WHITE, Stroke::NONE),
            Btn::Secondary => (p.card.lerp_to_gamma(p.hover, hov), p.text, Stroke::new(1.0, p.border_strong)),
            Btn::Ghost => (Color32::TRANSPARENT.lerp_to_gamma(p.hover, hov), p.text, Stroke::NONE),
            Btn::Danger => (Color32::TRANSPARENT.lerp_to_gamma(p.err_soft, hov), p.err, Stroke::NONE),
        }
    };
    let painter = ui.painter();
    if kind == Btn::Primary && enabled {
        painter.rect_filled(rect.translate(vec2(0.0, 1.0)), rounding(9.0), Color32::from_black_alpha(if p.dark { 60 } else { 24 }).gamma_multiply(0.5));
    }
    painter.rect(rect, rounding(9.0), bg, stroke, StrokeKind::Inside);
    let mut x = rect.center().x - (galley.size().x + icon_w) / 2.0;
    if let Some(ic) = icon {
        icons::paint(painter, Rect::from_center_size(pos2(x + 9.0, rect.center().y), vec2(18.0, 18.0)), ic, fg, bg);
        x += icon_w;
    }
    painter.galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    focus_ring(ui, rect, 9.0, &resp);
    named(&resp, Role::Button, enabled, label);
    if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

pub fn icon_button(ui: &mut Ui, icon: Icon, tip: &str) -> Response {
    let p = theme::pal(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    let hov = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
    let bg = Color32::TRANSPARENT.lerp_to_gamma(p.hover, hov);
    ui.painter().rect_filled(rect, rounding(8.0), bg);
    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(18.0, 18.0)), icon, p.muted.lerp_to_gamma(p.text, hov), bg);
    focus_ring(ui, rect, 8.0, &resp);
    named(&resp, Role::Button, true, tip);
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}

// ---------------------------------------------------------------------------
// Switch, checkbox, segmented control
// ---------------------------------------------------------------------------

pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let p = theme::pal(ui);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time(resp.id.with("t"), *on, 0.16);
    let track = p.border_strong.lerp_to_gamma(p.accent, t);
    ui.painter().rect_filled(rect, rounding(11.0), track);
    let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
    ui.painter().circle_filled(pos2(x, rect.center().y + 0.5), 9.0, Color32::from_black_alpha(30));
    ui.painter().circle_filled(pos2(x, rect.center().y), 9.0, Color32::WHITE);
    focus_ring(ui, rect, 11.0, &resp);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Label and hint on the left, switch on the right.
pub fn switch_row(ui: &mut Ui, label: &str, hint: &str, on: &mut bool) -> bool {
    let p = theme::pal(ui);
    let mut changed = false;
    ui.horizontal(|ui| {
        // keep a long hint from running under the switch
        let text_w = (ui.available_width() - 64.0).max(120.0);
        ui.vertical(|ui| {
            ui.set_max_width(text_w);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(label).font(theme::font_sb(14.0)).color(p.text));
            if !hint.is_empty() {
                ui.label(RichText::new(hint).size(12.5).color(p.muted));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let r = toggle(ui, on);
            ticked(&r, *on, label);
            changed = r.changed();
        });
    });
    changed
}

/// One of several things to choose from, with an icon, a name and a line about it. True when it was clicked.
pub fn radio_row(ui: &mut Ui, on: bool, enabled: bool, icon: Icon, title: &str, text: &str) -> bool {
    let p = theme::pal(ui);
    let w = ui.available_width();
    let small = |s: &str| ui.painter().layout(s.to_string(), theme::font(12.5), p.muted, (w - 92.0).max(80.0));
    let (t, s) = (ui.painter().layout(title.to_string(), theme::font_sb(14.0), if enabled { p.text } else { p.muted }, (w - 92.0).max(80.0)), small(text));
    let (rect, resp) = ui.allocate_exact_size(vec2(w, t.size().y + s.size().y + 18.0), if enabled { Sense::click() } else { Sense::hover() });
    let hov = ui.ctx().animate_bool_with_time(resp.id.with("hover"), enabled && resp.hovered(), 0.12);
    let bg = if on { p.accent_soft } else { p.card.lerp_to_gamma(p.hover, hov) };
    ui.painter().rect(rect, rounding(10.0), bg, Stroke::new(1.0, if on { p.accent } else { p.border }), StrokeKind::Inside);
    let c = pos2(rect.left() + 20.0, rect.center().y);
    ui.painter().circle(c, 8.0, p.input, Stroke::new(1.5, if on { p.accent } else { p.border_strong }));
    if on {
        ui.painter().circle_filled(c, 4.5, p.accent);
    }
    icons::paint(ui.painter(), Rect::from_center_size(pos2(rect.left() + 50.0, rect.center().y), vec2(20.0, 20.0)), icon, p.muted, bg);
    let top = pos2(rect.left() + 72.0, rect.top() + 9.0);
    let line = t.size().y;
    ui.painter().galley(top, t, p.text);
    ui.painter().galley(top + vec2(0.0, line), s, p.muted);
    focus_ring(ui, rect, 10.0, &resp);
    resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, on, format!("{title}. {text}")));
    let clicked = resp.clicked();
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    clicked
}

/// A tick box with its text, which can be clicked too.
pub fn checkbox_l(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let p = theme::pal(ui);
    let mut r = checkbox(ui, on);
    if ui.add(egui::Label::new(RichText::new(label).color(p.text)).sense(Sense::click())).on_hover_cursor(CursorIcon::PointingHand).clicked() {
        *on = !*on;
        r.mark_changed();
    }
    ticked(&r, *on, label);
    r
}

/// What a screen reader says about something that is drawn by hand.
pub fn named(r: &Response, kind: Role, enabled: bool, label: &str) {
    r.widget_info(|| WidgetInfo::labeled(kind, enabled, label));
}

pub fn ticked(r: &Response, on: bool, label: &str) {
    r.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, label));
}

/// `partly`: something inside is ticked, but not everything. Drawn as a dash.
pub fn checkbox_part(ui: &mut Ui, on: &mut bool, partly: bool) -> Response {
    let r = checkbox(ui, on);
    if partly && !*on {
        let p = theme::pal(ui);
        ui.painter().rect_filled(Rect::from_center_size(r.rect.center(), vec2(9.0, 2.5)), rounding(1.0), p.accent);
    }
    r
}

pub fn checkbox(ui: &mut Ui, on: &mut bool) -> Response {
    let p = theme::pal(ui);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time(resp.id.with("t"), *on, 0.12);
    let r = Rect::from_center_size(rect.center(), vec2(18.0, 18.0));
    ui.painter().rect(r, rounding(5.0), p.input.lerp_to_gamma(p.accent, t), Stroke::new(1.5, p.border_strong.lerp_to_gamma(p.accent, t)), StrokeKind::Inside);
    if t > 0.01 {
        icons::paint(ui.painter(), Rect::from_center_size(r.center(), vec2(14.0, 14.0)), Icon::Check, Color32::WHITE.gamma_multiply(t), p.accent);
    }
    focus_ring(ui, r, 5.0, &resp);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// A pill-style choice between a few options. Returns true when the selection changed.
pub fn segmented<T: Copy + PartialEq>(ui: &mut Ui, cur: &mut T, items: &[(T, &str)]) -> bool {
    let p = theme::pal(ui);
    let font = theme::font_sb(13.0);
    let galleys: Vec<_> = items.iter().map(|(_, l)| ui.painter().layout_no_wrap((*l).to_string(), font.clone(), Color32::PLACEHOLDER)).collect();
    // tighter in a narrow window, rather than running out of the card
    let text: f32 = galleys.iter().map(|g| g.size().x).sum();
    let (pad, h) = (((ui.available_width() - 8.0 - text) / (2.0 * items.len().max(1) as f32)).clamp(6.0, 16.0), 34.0);
    let total: f32 = galleys.iter().map(|g| g.size().x + 2.0 * pad).sum::<f32>() + 8.0;
    let (rect, base) = ui.allocate_exact_size(vec2(total, h), Sense::hover());
    ui.painter().rect(rect, rounding(10.0), p.hover, Stroke::new(1.0, p.border), StrokeKind::Inside);
    let mut changed = false;
    let mut x = rect.left() + 4.0;
    let mut cells = Vec::new();
    let mut focus = Vec::new();
    for (i, ((v, label), g)) in items.iter().zip(&galleys).enumerate() {
        let w = g.size().x + 2.0 * pad;
        let r = Rect::from_min_size(pos2(x, rect.top() + 4.0), vec2(w, h - 8.0));
        let resp = ui.interact(r, base.id.with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() && *cur != *v {
            *cur = *v;
            changed = true;
        }
        resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, *v == *cur, *label));
        focus.push((r, resp));
        cells.push((r, *v == *cur));
        x += w;
    }
    if let Some((sel, _)) = cells.iter().find(|(_, s)| *s) {
        let x0 = ui.ctx().animate_value_with_time(base.id.with("x0"), sel.left(), 0.16);
        let x1 = ui.ctx().animate_value_with_time(base.id.with("x1"), sel.right(), 0.16);
        let pill = Rect::from_min_max(pos2(x0, sel.top()), pos2(x1, sel.bottom()));
        ui.painter().rect(pill, rounding(7.0), p.card, Stroke::new(1.0, p.border_strong), StrokeKind::Inside);
    }
    for ((r, selected), g) in cells.iter().zip(galleys) {
        let c = if *selected { p.text } else { p.muted };
        ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, c);
    }
    for (r, resp) in &focus {
        focus_ring(ui, *r, 7.0, resp);
    }
    changed
}

// ---------------------------------------------------------------------------
// Badges, chips, progress
// ---------------------------------------------------------------------------

pub fn badge(ui: &mut Ui, text: &str, t: Tone) -> Response {
    let p = theme::pal(ui);
    let (fg, soft) = tone(p, t);
    let g = ui.painter().layout_no_wrap(text.to_string(), theme::font_sb(11.5), Color32::PLACEHOLDER);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 16.0, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, rounding(10.0), soft);
    ui.painter().galley(pos2(rect.left() + 8.0, rect.center().y - g.size().y / 2.0), g, fg);
    resp
}

pub fn badge_i(ui: &mut Ui, icon: Icon, text: &str, t: Tone) -> Response {
    let p = theme::pal(ui);
    let (fg, soft) = tone(p, t);
    let g = ui.painter().layout_no_wrap(text.to_string(), theme::font_sb(11.5), Color32::PLACEHOLDER);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 32.0, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, rounding(10.0), soft);
    icons::paint(ui.painter(), Rect::from_center_size(pos2(rect.left() + 13.0, rect.center().y), vec2(12.0, 12.0)), icon, fg, soft);
    ui.painter().galley(pos2(rect.left() + 22.0, rect.center().y - g.size().y / 2.0), g, fg);
    resp
}

/// Rounded progress bar. `None` = indeterminate, and only that one moves.
pub fn progress_bar(ui: &mut Ui, frac: Option<f32>, height: f32) {
    let p = theme::pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let r = rounding(height / 2.0);
    ui.painter().rect_filled(rect, r, p.hover);
    ui.painter().rect_stroke(rect, r, Stroke::new(1.0, p.border), StrokeKind::Inside);
    let time = ui.input(|i| i.time) as f32;
    match frac {
        Some(f) => {
            let f = f.clamp(0.0, 1.0);
            let w = (rect.width() * f).max(if f > 0.0 { height } else { 0.0 });
            if w > 0.0 {
                // The bar is already saying how far along it is. A highlight sweeping over it says
                // nothing more, and it would keep the screen repainting for the length of a backup.
                ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(w, height)), r, p.accent);
            }
        }
        None => {
            let band_w = rect.width() * 0.3;
            let x = rect.left() - band_w + (rect.width() + band_w) * ((time * 0.7) % 1.0);
            let band = Rect::from_min_size(pos2(x, rect.top()), vec2(band_w, height));
            ui.painter().with_clip_rect(rect.shrink2(vec2(height / 2.0, 0.0))).rect_filled(band, r, p.accent);
            // only the indeterminate bar has anything to redraw
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}

pub fn spinner(ui: &mut Ui) {
    let p = theme::pal(ui);
    ui.add(egui::Spinner::new().color(p.accent).size(16.0));
}

/// A small coloured strength meter: four segments.
pub fn strength_meter(ui: &mut Ui, level: u8) {
    let p = theme::pal(ui);
    let colour = match level {
        0 => p.err,
        1 => p.warn,
        2 => p.warn,
        _ => p.ok,
    };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().min(260.0), 6.0), Sense::hover());
    let seg = (rect.width() - 9.0) / 4.0;
    for i in 0..4u8 {
        let r = Rect::from_min_size(pos2(rect.left() + i as f32 * (seg + 3.0), rect.top()), vec2(seg, 6.0));
        let on = ui.ctx().animate_bool_with_time(ui.scope_id().with(("str", i)), i <= level.min(3), 0.15);
        ui.painter().rect_filled(r, rounding(3.0), p.border.lerp_to_gamma(colour, on));
    }
}

pub fn text_input(ui: &mut Ui, s: &mut String, hint: &str, password: bool) -> Response {
    let w = ui.available_width().min(420.0);
    text_input_w(ui, s, hint, password, w)
}

/// Text field with an explicit width (never infinite, so it can't stretch the page).
pub fn text_input_w(ui: &mut Ui, s: &mut String, hint: &str, password: bool, width: f32) -> Response {
    ui.add(egui::TextEdit::singleline(s).hint_text(hint).password(password).desired_width(width.max(80.0)).margin(Margin::symmetric(10, 8)))
}

