//! History page: every backup this app has made, with quick actions.

use super::icons::Icon;
use super::widgets::{self, Btn, Tone};
use super::{App, Page, theme, util};
use crate::core;
use eframe::egui::{Align, Context, Layout, RichText, Ui};

impl App {
    pub(super) fn history_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        widgets::page_header(ui, "History", "Backups made with this app. Removing one here never deletes the file.");
        if self.settings.history.is_empty() {
            widgets::card(ui, |ui| {
                widgets::empty_state(ui, Icon::Clock, "No backups yet", "Backups you create will show up here.");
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
            let exists = h.path.exists() || self.demo.is_some();
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.label(RichText::new(util::date(h.created_unix)).font(theme::font_sb(15.0)).color(p.text));
                        ui.label(RichText::new(format!("{} · {}", util::ago(h.created_unix), h.labels.join(", "))).size(12.5).color(p.muted));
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
                        if h.encrypted {
                            widgets::badge_i(ui, Icon::Lock, "Encrypted", Tone::Neutral);
                        }
                        if h.incremental {
                            widgets::badge(ui, "Incremental", Tone::Accent);
                        }
                    });
                });
                ui.label(RichText::new(format!("{} files · {} stored ({} original)", core::fmt_int(h.files), core::human(h.archive_bytes), core::human(h.bytes))).color(p.text));
                ui.label(RichText::new(util::truncate_start(&util::short_path(&h.path), 80)).size(12.0).color(p.faint));
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    if widgets::button_i(ui, "Restore", Btn::Secondary, exists, Some(Icon::Restore)).clicked() {
                        act = Some(Act::Restore(i));
                    }
                    if widgets::button_i(ui, "Verify", Btn::Secondary, exists, Some(Icon::ShieldCheck)).clicked() {
                        act = Some(Act::Verify(i));
                    }
                    if widgets::button_i(ui, "Show in folder", Btn::Ghost, exists, Some(Icon::Reveal)).clicked() {
                        act = Some(Act::Reveal(i));
                    }
                    if widgets::button_i(ui, "Remove from list", Btn::Danger, true, Some(Icon::Trash)).clicked() {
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
                self.settings.history.remove(i);
                self.save();
            }
            None => {}
        }
        if let Some(pg) = self.pending_go.take() {
            self.go(ctx, pg);
        }
    }
}
