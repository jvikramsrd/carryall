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
    faint: Color32::from_rgb(120, 130, 117),
    accent: Color32::from_rgb(92, 122, 90),
    accent_hover: Color32::from_rgb(78, 106, 77),
    accent_soft: Color32::from_rgb(232, 239, 229),
    accent_text: Color32::from_rgb(73, 100, 72),
    ok: Color32::from_rgb(22, 163, 94),
    ok_soft: Color32::from_rgb(230, 247, 238),
    warn: Color32::from_rgb(217, 119, 6),
    warn_soft: Color32::from_rgb(254, 243, 226),
    err: Color32::from_rgb(220, 50, 70),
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
    accent: Color32::from_rgb(101, 134, 99),
    accent_hover: Color32::from_rgb(119, 153, 116),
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
    let candidates: &[(&str, &[&str])] = &[
        (
            "regular",
            &[
                "C:/Windows/Fonts/segoeui.ttf",
                "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
                "/usr/share/fonts/noto/NotoSans-Regular.ttf",
                "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
                "/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf",
                "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
                "/usr/share/fonts/ubuntu/Ubuntu-R.ttf",
                "/usr/share/fonts/cantarell/Cantarell-Regular.otf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ],
        ),
        (
            "semibold",
            &[
                "C:/Windows/Fonts/seguisb.ttf",
                "/usr/share/fonts/truetype/noto/NotoSans-SemiBold.ttf",
                "/usr/share/fonts/noto/NotoSans-SemiBold.ttf",
                "/usr/share/fonts/google-noto/NotoSans-SemiBold.ttf",
                "/usr/share/fonts/truetype/ubuntu/Ubuntu-M.ttf",
                "/usr/share/fonts/ubuntu/Ubuntu-M.ttf",
                "/usr/share/fonts/cantarell/Cantarell-Bold.otf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            ],
        ),
        (
            "heading",
            &[
                "C:/Windows/Fonts/segoeuib.ttf",
                "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
                "/usr/share/fonts/noto/NotoSans-Bold.ttf",
                "/usr/share/fonts/google-noto/NotoSans-Bold.ttf",
                "/usr/share/fonts/truetype/ubuntu/Ubuntu-B.ttf",
                "/usr/share/fonts/ubuntu/Ubuntu-B.ttf",
                "/usr/share/fonts/cantarell/Cantarell-Bold.otf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
                "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            ],
        ),
    ];
    let mut fonts = FontDefinitions::default();
    let defaults = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut loaded = Vec::new();
    for (name, paths) in candidates {
        if let Some(bytes) = paths.iter().find_map(|p| std::fs::read(p).ok()) {
            fonts.font_data.insert(name.to_string(), Arc::new(FontData::from_owned(bytes)));
            loaded.push(*name);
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
