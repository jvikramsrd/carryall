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
        let greeting = if latest.is_some() { "Overview" } else { "Welcome to Carryall" };
        widgets::page_header(ui, greeting, "Your files and your app list, ready to move between Windows and Linux");

        let mut go: Option<Page> = None;

        let found = self.copies.found.clone();
        let auto = found.as_ref().and_then(|f| f.newest.clone()).filter(|_| latest.is_none());
        match &latest {
            None if auto.is_some() => widgets::hero(ui, Tone::Ok, Icon::ShieldCheck, "Your files are backed up", &format!("There is a backup from {} in your backup folder.", util::ago(auto.as_ref().map_or(0, |a| a.1))), |ui| {
                if widgets::button_i(ui, "Back up now", Btn::Primary, true, Some(Icon::Backup)).clicked() {
                    go = Some(Page::Backup);
                }
            }),
            None => widgets::hero(ui, Tone::Accent, Icon::Shield, "You haven't made a backup yet", "Pick folders, press the button, done.", |ui| {
                if widgets::button_i(ui, "Create a backup", Btn::Primary, true, Some(Icon::Backup)).clicked() {
                    go = Some(Page::Backup);
                }
            }),
            Some(r) => {
                let days = core::now_unix().saturating_sub(r.created_unix) / 86400;
                let (tone, icon, title) = if r.verify_ok == Some(false) {
                    (Tone::Err, Icon::Alert, "Your latest backup is damaged".to_string())
                } else if days >= 14 {
                    (Tone::Warn, Icon::Alert, format!("Your last backup is {days} days old"))
                } else {
                    (Tone::Ok, Icon::ShieldCheck, "Your files are backed up".to_string())
                };
                let msg = format!("Last {} {}: {}{}.", if r.automatic() { "automatic backup" } else { "backup" }, util::ago(r.created_unix), if r.files == 0 { core::human(r.archive_bytes) } else { format!("{}, {}", core::count_files(r.files), core::human(r.bytes)) }, if r.encrypted { ", encrypted" } else { "" });
                widgets::hero(ui, tone, icon, &title, &msg, |ui| {
                    if widgets::button_i(ui, "Back up now", Btn::Primary, true, Some(Icon::Backup)).clicked() {
                        go = Some(Page::Backup);
                    }
                    if widgets::button_i(ui, "Restore", Btn::Secondary, true, Some(Icon::Restore)).clicked() {
                        go = Some(Page::Restore);
                    }
                });
            }
        }

        let low = self.backup.low_space(&self.settings);
        match low.as_ref().and_then(|low| self.low_space_banner(ui, low, true)) {
            Some(Page::History) => self.open_cleanup(ctx),
            other => go = go.or(other),
        }
        let hist = &self.settings.history;

        // Would the newest backup survive a broken drive, or a fire?
        if let Some(f) = found.filter(|f| f.newest.is_some()) {
            let rule = f.rule(&self.settings);
            widgets::card(ui, |ui| {
                let met = rule.met();
                let title = |ui: &mut Ui| widgets::card_title(ui, if met { Icon::ShieldCheck } else { Icon::Shield }, if met { "Safe, even when things go really wrong" } else { "Make your backup safer" }, None);
                let button = |ui: &mut Ui| widgets::button_i(ui, if met { "See the copies" } else { "Add a safe copy" }, if met { Btn::Ghost } else { Btn::Primary }, true, Some(Icon::Disk)).clicked();
                // the button stands beside the heading, or last where there is no room for both
                let wide = ui.available_width() > 400.0;
                let mut open = false;
                if wide {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_max_width((ui.available_width() - 190.0).max(150.0));
                            title(ui);
                        });
                        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| open = button(ui));
                    });
                } else {
                    title(ui);
                }
                super::copies_page::rule_rows(ui, &rule, f.main.as_ref().is_some_and(|m| f.same_drive(m)));
                if !wide {
                    ui.add_space(4.0);
                    open = button(ui);
                }
                if open {
                    go = Some(Page::Copies);
                }
            });
        }

        // The three things that decide whether a backup will help one day
        let stored: u64 = hist.iter().map(|h| h.archive_bytes).sum();
        let checked = hist.iter().filter(|h| h.verify_ok == Some(true)).filter_map(|h| h.last_verified_unix).max();
        let healthy = hist.iter().filter(|h| h.verify_ok == Some(true)).count();
        let free = self.backup.free(&self.settings);
        let tight = low.is_some();
        ui.columns(3, |c| {
            widgets::stat_card(&mut c[0], Icon::Archive, "Backups", &hist.len().to_string(), &format!("{} in total", core::human(stored)), Tone::Neutral);
            widgets::stat_card(
                &mut c[1],
                Icon::ShieldCheck,
                "Last check",
                &checked.map(util::ago).unwrap_or_else(|| "Never".into()),
                &if hist.is_empty() { "Nothing to check yet".to_string() } else { format!("{healthy} of {} checked and healthy", hist.len()) },
                if checked.is_some() { Tone::Ok } else { Tone::Neutral },
            );
            widgets::stat_card(
                &mut c[2],
                Icon::Disk,
                "Free space",
                &free.map(core::human).unwrap_or_else(|| "Unknown".into()),
                if free.is_none() { "The backup folder can't be read now" } else if tight { "Getting low on the backup drive" } else { "On the backup drive" },
                // green here would mean nothing: free space is only worth a colour when it runs out
                if tight { Tone::Warn } else { Tone::Neutral },
            );
        });

        // Quick actions
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Monitor, "Moving to another system?", Some("Carryall keeps a list of the apps on your old computer, so you always know what you had. Installing them on the new one is optional."));
            ui.horizontal_wrapped(|ui| {
                if widgets::button_i(ui, "See my apps", Btn::Secondary, true, Some(Icon::Archive)).clicked() {
                    go = Some(Page::Apps);
                }
                if widgets::button_i(ui, "Check a backup", Btn::Secondary, true, Some(Icon::ShieldCheck)).clicked() {
                    go = Some(Page::Verify);
                }
            });
        });

        // Recent
        if !hist.is_empty() {
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    widgets::heading(ui, Icon::Clock, "Recent backups");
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
                            ui.set_max_width((ui.available_width() - 150.0).max(120.0)); // the one status badge
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(util::date(h.created_unix)).font(theme::font_sb(14.0)).color(p.text));
                            let mut meta = if h.files == 0 { format!("{} · {}", h.title(), core::human(h.archive_bytes)) } else { format!("{} · {} · {}", h.title(), core::count_files(h.files), core::human(h.archive_bytes)) };
                            if h.encrypted {
                                meta.push_str(" · Encrypted");
                            }
                            ui.label(RichText::new(meta).size(12.5).color(p.muted));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            match h.verify_ok {
                                Some(true) => widgets::badge_i(ui, Icon::Check, "Verified", Tone::Ok),
                                Some(false) => widgets::badge_i(ui, Icon::Alert, "Damaged", Tone::Err),
                                None => widgets::badge(ui, "Not checked", Tone::Neutral),
                            };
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
