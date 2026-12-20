//! Settings page.

use super::icons::Icon;
use super::widgets::{self, Btn};
use super::{App, theme, util};
use crate::core::{self, Conflict};
use crate::settings::{Compression, Settings, ThemePref};
use eframe::egui::{Align, Context, Layout, RichText, Ui};

#[derive(Default)]
pub struct State {
    new_pattern: String,
    confirm_clear: bool,
}

impl App {
    pub(super) fn settings_ui(&mut self, ui: &mut Ui, _ctx: &Context) {
        let p = theme::pal(ui);
        widgets::page_header(ui, "Settings", "Changes are saved as you make them.");
        let mut dirty = false;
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
