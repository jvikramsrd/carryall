//! Verify page: re-read a backup and compare every file with its checksum.

use super::icons::Icon;
use super::pick::ArchivePick;
use super::widgets::{self, Btn};
use super::{App, theme};
use eframe::egui::{Align, Context, Layout, RichText, Ui};

#[derive(Default)]
pub struct State {
    pub pick: ArchivePick,
}

impl State {
    pub fn poll(&mut self) -> bool {
        self.pick.poll()
    }
}

impl App {
    pub(super) fn verify_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let p = theme::pal(ui);
        widgets::page_header(ui, "Check a backup", "Make sure a backup is complete and undamaged, before you need it");
        self.verify.pick.ui(ui, ctx, "Backup file", "Choose the file to check, or drop it on this window.");
        widgets::card(ui, |ui| {
            widgets::card_title(ui, Icon::Info, "What this does", None);
            ui.label(RichText::new("Every file inside the backup is read and compared with the checksum saved when the backup was made. Nothing is restored or changed. It takes about as long as reading the file once.").color(p.muted));
            ui.add_space(4.0);
            ui.label(RichText::new("A backup you have never verified is only a hope. Check important ones now and then.").size(12.5).color(p.faint));
        });
        let pick = &self.verify.pick;
        let ok = pick.path.is_some() && !pick.loading() && (!pick.encrypted || !pick.pw.is_empty()) && !pick.chain_blocking();
        let mut go = false;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::button_i(ui, "Check it", Btn::Primary, ok, Some(Icon::ShieldCheck)).clicked() {
                go = true;
            }
        });
        if go
            && let Some(path) = self.verify.pick.path.clone() {
                let (pw, bases) = (self.verify.pick.password(), self.verify.pick.bases.clone());
                self.verify.pick.clear_pw();
                self.start_verify(ctx, path, pw, bases);
            }
    }
}
