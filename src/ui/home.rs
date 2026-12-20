//! Home dashboard.

use super::icons::Icon;
use super::widgets::{self, Btn, Tone};
use super::{App, Page, theme, util};
use crate::core;
use eframe::egui::{Align, Context, Layout, RichText, Ui};

impl App {
    pub(super) fn home_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        let hist = &self.settings.history;
        let latest = hist.first().cloned();
        let greeting = if latest.is_some() { "Welcome back" } else { "Welcome to Carryall" };
        widgets::page_header(ui, greeting, "Your files and your app list, ready to move between Windows and Linux.");

        let mut go: Option<Page> = None;

        // Status banner
        match &latest {
            None => {
                widgets::banner(ui, Tone::Accent, Icon::Shield, "You haven't made a backup yet", "It takes a minute: pick folders, press the button, done.", |ui| {
                    ui.add_space(4.0);
                    if widgets::button_i(ui, "Create your first backup", Btn::Primary, true, Some(Icon::Backup)).clicked() {
                        go = Some(Page::Backup);
                    }
                });
            }
            Some(r) => {
                let days = core::now_unix().saturating_sub(r.created_unix) / 86400;
                let (tone, icon, title) = if r.verify_ok == Some(false) {
                    (Tone::Err, Icon::Alert, "Your latest backup failed its check".to_string())
                } else if days >= 14 {
                    (Tone::Warn, Icon::Alert, format!("Your last backup is {days} days old"))
                } else {
                    (Tone::Ok, Icon::ShieldCheck, "Your files are protected".to_string())
                };
                let msg = format!("Last backup {} · {} files · {}", util::ago(r.created_unix), core::fmt_int(r.files), core::human(r.archive_bytes));
                widgets::banner(ui, tone, icon, &title, &msg, |ui| {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if widgets::button_i(ui, "Back up now", Btn::Primary, true, Some(Icon::Backup)).clicked() {
                            go = Some(Page::Backup);
                        }
                        if widgets::button_i(ui, "Restore", Btn::Secondary, true, Some(Icon::Restore)).clicked() {
                            go = Some(Page::Restore);
                        }
                    });
                });
            }
        }

        // Stats
        let total_files: u64 = hist.iter().map(|h| h.files).sum();
        let stored: u64 = hist.iter().map(|h| h.archive_bytes).sum();
        let verified = hist.iter().filter(|h| h.verify_ok == Some(true)).count();
        ui.columns(3, |c| {
            widgets::stat_card(&mut c[0], Icon::Archive, "Backups", &hist.len().to_string(), &format!("{} stored", core::human(stored)), Tone::Accent);
            widgets::stat_card(&mut c[1], Icon::Folder, "Files protected", &core::fmt_int(latest.as_ref().map(|l| l.files).unwrap_or(0)), &format!("{} across all backups", core::fmt_int(total_files)), Tone::Ok);
            widgets::stat_card(&mut c[2], Icon::ShieldCheck, "Verified", &format!("{verified} of {}", hist.len()), if verified == hist.len() && !hist.is_empty() { "All checked and healthy" } else { "Check them on the Verify page" }, if verified > 0 { Tone::Ok } else { Tone::Neutral });
        });

        // Quick actions
        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Moving to another system?", Some("Carryall keeps a list of the apps on your old computer, so you always know what you had. Installing them on the new one is optional."));
            ui.horizontal_wrapped(|ui| {
                if widgets::button_i(ui, "See my apps", Btn::Secondary, true, Some(Icon::Archive)).clicked() {
                    go = Some(Page::Apps);
                }
                if widgets::button_i(ui, "Verify a backup", Btn::Secondary, true, Some(Icon::ShieldCheck)).clicked() {
                    go = Some(Page::Verify);
                }
            });
        });

        // Recent
        if !hist.is_empty() {
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Recent backups").font(theme::font_sb(15.0)).color(p.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::button(ui, "See all", Btn::Ghost, true).clicked() {
                            go = Some(Page::History);
                        }
                    });
                });
                for (i, h) in hist.iter().take(4).enumerate() {
                    if i > 0 {
                        widgets::divider(ui);
                    }
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(util::date(h.created_unix)).font(theme::font_sb(14.0)).color(p.text));
                            ui.label(RichText::new(format!("{} · {} files · {}", h.labels.join(", "), core::fmt_int(h.files), core::human(h.archive_bytes))).size(12.5).color(p.muted));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            match h.verify_ok {
                                Some(true) => widgets::badge_i(ui, Icon::Check, "Verified", Tone::Ok),
                                Some(false) => widgets::badge_i(ui, Icon::Alert, "Damaged", Tone::Err),
                                None => widgets::badge(ui, "Not checked", Tone::Neutral),
                            };
                            if h.encrypted {
                                widgets::badge_i(ui, Icon::Lock, "Encrypted", Tone::Neutral);
                            }
                        });
                    });
                }
            });
        }
        if let Some(pg) = go {
            self.go(ctx, pg);
        }
    }
}
