//! Colors, typography and global egui styling.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Theme, Visuals,
};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Pal {
    pub bg: Color32,
    pub sidebar: Color32,
    pub card: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub input: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_soft: Color32,
    pub accent_text: Color32,
    pub ok: Color32,
    pub ok_soft: Color32,
    pub warn: Color32,
    pub warn_soft: Color32,
    pub err: Color32,
    pub err_soft: Color32,
    pub dark: bool,
}

pub const LIGHT: Pal = Pal {
    bg: Color32::from_rgb(245, 247, 242),
    sidebar: Color32::from_rgb(255, 255, 255),
    card: Color32::from_rgb(255, 255, 255),
    raised: Color32::from_rgb(249, 250, 247),
    hover: Color32::from_rgb(240, 243, 236),
    border: Color32::from_rgb(226, 231, 220),
    border_strong: Color32::from_rgb(203, 211, 197),
    input: Color32::from_rgb(255, 255, 255),
    text: Color32::from_rgb(29, 36, 29),
    muted: Color32::from_rgb(92, 102, 90),
    faint: Color32::from_rgb(100, 110, 97),
    accent: Color32::from_rgb(92, 122, 90),
    accent_hover: Color32::from_rgb(78, 106, 77),
    accent_soft: Color32::from_rgb(232, 239, 229),
    accent_text: Color32::from_rgb(73, 100, 72),
    ok: Color32::from_rgb(34, 112, 70),
    ok_soft: Color32::from_rgb(228, 241, 230),
    warn: Color32::from_rgb(154, 82, 0),
    warn_soft: Color32::from_rgb(252, 241, 222),
    err: Color32::from_rgb(186, 32, 54),
    err_soft: Color32::from_rgb(253, 235, 238),
    dark: false,
};

/// Pitch dark: true black behind everything (good on OLED screens), with cards only a shade lighter and told apart by
/// their borders. Text keeps at least a 4.5:1 contrast against the black.
pub const DARK: Pal = Pal {
    bg: Color32::from_rgb(0, 0, 0),
    sidebar: Color32::from_rgb(0, 0, 0),
    card: Color32::from_rgb(10, 13, 10),
    raised: Color32::from_rgb(18, 22, 18),
    hover: Color32::from_rgb(27, 33, 27),
    border: Color32::from_rgb(34, 42, 34),
    border_strong: Color32::from_rgb(60, 72, 59),
    input: Color32::from_rgb(0, 0, 0),
    text: Color32::from_rgb(236, 241, 233),
    muted: Color32::from_rgb(153, 166, 149),
    faint: Color32::from_rgb(118, 130, 115),
    accent: Color32::from_rgb(86, 119, 84),
    accent_hover: Color32::from_rgb(93, 126, 91),
    accent_soft: Color32::from_rgb(24, 36, 24),
    accent_text: Color32::from_rgb(169, 196, 162),
    ok: Color32::from_rgb(52, 199, 123),
    ok_soft: Color32::from_rgb(8, 36, 24),
    warn: Color32::from_rgb(245, 166, 35),
    warn_soft: Color32::from_rgb(42, 29, 8),
    err: Color32::from_rgb(255, 92, 108),
    err_soft: Color32::from_rgb(48, 14, 21),
    dark: true,
};

pub fn pal(ui: &egui::Ui) -> &'static Pal {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

pub fn pal_ctx(ctx: &egui::Context) -> &'static Pal {
    if ctx.global_style().visuals.dark_mode { &DARK } else { &LIGHT }
}

/// Quiet colours that tell the usual folders apart: the picture, and the square behind it.
pub fn folder_colours(p: &Pal, icon: super::icons::Icon) -> (Color32, Color32) {
    use super::icons::Icon;
    let c = Color32::from_rgb;
    match (icon, p.dark) {
        (Icon::Doc, false) => (c(48, 94, 148), c(229, 238, 248)),
        (Icon::Doc, true) => (c(134, 178, 226), c(18, 30, 44)),
        (Icon::Image, false) => (c(122, 76, 138), c(243, 234, 247)),
        (Icon::Image, true) => (c(204, 162, 218), c(37, 24, 42)),
        (Icon::Music, false) => (c(164, 68, 50), c(251, 235, 230)),
        (Icon::Music, true) => (c(234, 154, 134), c(45, 24, 19)),
        (Icon::Video, false) => (c(22, 108, 116), c(224, 243, 244)),
        (Icon::Video, true) => (c(116, 200, 208), c(12, 36, 39)),
        (Icon::Key, _) => (p.warn, p.warn_soft),
        _ => (p.accent_text, p.accent_soft),
    }
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Bold, for titles only: it sets headings apart from the interface text.
pub fn font_h(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("heading".into()))
}

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn font_sb(size: f32) -> FontId {
    FontId::new(size, semibold())
}

/// Use the platform's UI font when available (Segoe UI on Windows, common
/// sans fonts on Linux). Falls back to egui's bundled font otherwise.
fn load_fonts(ctx: &egui::Context) {
    // Regular, semibold and bold always come from one family: a bold from another one looks like a mistake.
    let noto = |d: &str| [format!("{d}/NotoSans-Regular.ttf"), format!("{d}/NotoSans-SemiBold.ttf"), format!("{d}/NotoSans-Bold.ttf")];
    let same = |f: &str| [f.to_string(), f.to_string(), f.to_string()];
    let families: Vec<[String; 3]> = vec![
        ["segoeui", "seguisb", "segoeuib"].map(|f| format!("C:/Windows/Fonts/{f}.ttf")),
        noto("/usr/share/fonts/truetype/noto"),
        noto("/usr/share/fonts/noto"),
        noto("/usr/share/fonts/google-noto"),
        same("/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf"),
        ["R", "M", "B"].map(|f| format!("/usr/share/fonts/truetype/ubuntu/Ubuntu-{f}.ttf")),
        ["R", "M", "B"].map(|f| format!("/usr/share/fonts/ubuntu/Ubuntu-{f}.ttf")),
        ["Regular", "Bold", "Bold"].map(|f| format!("/usr/share/fonts/cantarell/Cantarell-{f}.otf")),
        ["Sans", "Sans-Bold", "Sans-Bold"].map(|f| format!("/usr/share/fonts/truetype/dejavu/DejaVu{f}.ttf")),
        ["Sans", "Sans-Bold", "Sans-Bold"].map(|f| format!("/usr/share/fonts/TTF/DejaVu{f}.ttf")),
        ["Sans", "Sans-Bold", "Sans-Bold"].map(|f| format!("/usr/share/fonts/dejavu/DejaVu{f}.ttf")),
    ];
    // a Flatpak sees the computer's own fonts here
    let host = families.iter().map(|f| f.clone().map(|p| p.replace("/usr/share/fonts/", "/run/host/fonts/")));
    let families: Vec<[String; 3]> = if crate::host::flatpak() { host.chain(families.clone()).collect() } else { families };
    let mut fonts = FontDefinitions::default();
    let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut loaded = Vec::new();
    // the first family with all its weights, or else the first one that is there at all
    let there = |f: &str| std::path::Path::new(f).is_file();
    if let Some([regular, semibold, bold]) = families.iter().find(|f| there(&f[0]) && (there(&f[1]) || there(&f[2]))).or_else(|| families.iter().find(|f| there(&f[0]))) {
        for (name, paths, weight) in [("regular", [regular, regular], 400.0), ("semibold", [semibold, bold], 600.0), ("heading", [bold, semibold], 700.0)] {
            if let Some(bytes) = paths.iter().find_map(|p| std::fs::read(p).ok()) {
                let mut data = FontData::from_owned(bytes);
                if regular.contains("[wght]") {
                    data.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight)]);
                }
                fonts.font_data.insert(name.to_string(), Arc::new(data));
                loaded.push(name);
            }
        }
    }
    let regular_first: Vec<String> = loaded.contains(&"regular").then(|| "regular".to_string()).into_iter().chain(defaults.clone()).collect();
    fonts.families.insert(FontFamily::Proportional, regular_first.clone());
    let sb: Vec<String> = if loaded.contains(&"semibold") {
        std::iter::once("semibold".to_string()).chain(regular_first).collect()
    } else {
        regular_first
    };
    // without a bold face on this computer, titles use the semibold one
    let heading = if loaded.contains(&"heading") { std::iter::once("heading".to_string()).chain(sb.clone()).collect() } else { sb.clone() };
    fonts.families.insert(FontFamily::Name("heading".into()), heading);
    fonts.families.insert(semibold(), sb);
    ctx.set_fonts(fonts);
}

fn visuals(p: &Pal) -> Visuals {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    let r = CornerRadius::same(8);
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(14);
    v.window_shadow = Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(if p.dark { 140 } else { 40 }) };
    v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(if p.dark { 120 } else { 30 }) };
    v.menu_corner_radius = r;
    v.faint_bg_color = p.raised;
    v.extreme_bg_color = p.input;
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.hyperlink_color = p.accent_text;
    v.text_cursor.stroke = Stroke::new(2.0, p.accent);

    v.widgets.noninteractive.bg_fill = p.card;
    v.widgets.noninteractive.weak_bg_fill = p.card;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.noninteractive.corner_radius = r;

    v.widgets.inactive.bg_fill = p.raised;
    v.widgets.inactive.weak_bg_fill = p.raised;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.border_strong);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.inactive.corner_radius = r;

    v.widgets.hovered.bg_fill = p.hover;
    v.widgets.hovered.weak_bg_fill = p.hover;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.7));
    v.widgets.hovered.fg_stroke = Stroke::new(1.5, p.text);
    v.widgets.hovered.corner_radius = r;
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = p.accent_soft;
    v.widgets.active.weak_bg_fill = p.accent_soft;
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    v.widgets.active.fg_stroke = Stroke::new(1.5, p.text);
    v.widgets.active.corner_radius = r;
    v.widgets.active.expansion = 0.0;

    v.widgets.open = v.widgets.active;
    v
}

pub fn install(ctx: &egui::Context) {
    load_fonts(ctx);
    ctx.set_visuals_of(Theme::Light, visuals(&LIGHT));
    ctx.set_visuals_of(Theme::Dark, visuals(&DARK));
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, font(11.5)),
            (TextStyle::Body, font(14.0)),
            (TextStyle::Button, font(14.0)),
            (TextStyle::Heading, font_h(22.0)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(10.0, 8.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 32.0;
        s.spacing.window_margin = Margin::same(20);
        s.spacing.scroll.floating = true;
        s.spacing.scroll.bar_width = 8.0;
        s.animation_time = 0.16;
        s.interaction.tooltip_delay = 0.35;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contrast as WCAG 2 defines it.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let lum = |c: Color32| {
            let f = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn all_text_is_readable_in_both_themes() {
        for p in [&LIGHT, &DARK] {
            let pairs = [
                ("text", p.text, p.bg), ("muted", p.muted, p.bg), ("faint", p.faint, p.bg), ("faint on a card", p.faint, p.card), ("muted on hover", p.muted, p.hover),
                ("selected page", p.accent_text, p.accent_soft), ("button", Color32::WHITE, p.accent), ("button under the pointer", Color32::WHITE, p.accent_hover),
                ("good", p.ok, p.ok_soft), ("warning", p.warn, p.warn_soft), ("error", p.err, p.err_soft), ("warning on a card", p.warn, p.card), ("error on a card", p.err, p.card),
            ];
            for (what, fg, bg) in pairs {
                assert!(contrast(fg, bg) >= 4.5, "{what} (dark: {}): {:.2}", p.dark, contrast(fg, bg));
            }
            use crate::ui::icons::Icon;
            for icon in [Icon::Doc, Icon::Image, Icon::Music, Icon::Video, Icon::Key, Icon::Folder] {
                let (fg, bg) = folder_colours(p, icon);
                assert!(contrast(fg, bg) >= 4.5, "{icon:?} (dark: {}): {:.2}", p.dark, contrast(fg, bg));
            }
        }
    }
}
