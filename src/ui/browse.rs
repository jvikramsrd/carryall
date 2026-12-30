//! The list of files inside a backup: look around in it and tick single files and folders to restore.

use super::icons::Icon;
use super::widgets::{self, Btn};
use super::{theme, util};
use crate::core::{self, Manifest};
use eframe::egui::{self, Align, Context, Layout, RichText, Sense, Ui, vec2};
use std::collections::{BTreeSet, HashMap};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

struct Node {
    name: String,
    /// The name as it stands in the archive, `Documents/Work/plan.docx`.
    path: String,
    parent: usize,
    children: Vec<usize>,
    dir: bool,
    files: u64,
    bytes: u64,
}

/// Every file and folder of a backup. Node 0 is the top.
pub struct Tree {
    nodes: Vec<Node>,
}

impl Tree {
    pub fn new(m: &Manifest) -> Tree {
        let top = Node { name: String::new(), path: String::new(), parent: 0, children: Vec::new(), dir: true, files: 0, bytes: 0 };
        let mut nodes = vec![top];
        let mut dirs: HashMap<String, usize> = HashMap::new();
        for e in &m.entries {
            let mut at = 0;
            nodes[0].files = nodes[0].files.saturating_add(1);
            nodes[0].bytes = nodes[0].bytes.saturating_add(e.size);
            for (end, _) in e.path.match_indices('/') {
                let path = &e.path[..end];
                at = match dirs.get(path) {
                    Some(&i) => i,
                    None => {
                        let i = nodes.len();
                        nodes.push(Node { name: path.rsplit('/').next().unwrap_or(path).into(), path: path.into(), parent: at, children: Vec::new(), dir: true, files: 0, bytes: 0 });
                        nodes[at].children.push(i);
                        dirs.insert(path.into(), i);
                        i
                    }
                };
                nodes[at].files = nodes[at].files.saturating_add(1);
                nodes[at].bytes = nodes[at].bytes.saturating_add(e.size);
            }
            let i = nodes.len();
            nodes.push(Node { name: e.path.rsplit('/').next().unwrap_or(&e.path).into(), path: e.path.clone(), parent: at, children: Vec::new(), dir: false, files: 1, bytes: e.size });
            nodes[at].children.push(i);
        }
        for i in 0..nodes.len() {
            let mut c = std::mem::take(&mut nodes[i].children);
            c.sort_by_cached_key(|&j| (!nodes[j].dir, nodes[j].name.to_lowercase()));
            nodes[i].children = c;
        }
        Tree { nodes }
    }

    /// The node itself and the folders it is in, without the top.
    fn up(&self, mut i: usize) -> Vec<usize> {
        let mut v = Vec::new();
        while i != 0 {
            v.push(i);
            i = self.nodes[i].parent;
        }
        v
    }
}

/// What is ticked: a set of nodes, never one that is inside another.
#[derive(Default)]
pub struct Ticks(BTreeSet<usize>);

impl Ticks {
    fn on(&self, t: &Tree, i: usize) -> bool {
        t.up(i).iter().any(|n| self.0.contains(n))
    }

    /// Something inside this folder is ticked, but not all of it.
    fn partly(&self, t: &Tree, i: usize) -> bool {
        !self.on(t, i) && self.0.iter().any(|&n| t.up(n).contains(&i))
    }

    fn toggle(&mut self, t: &Tree, i: usize) {
        let up = t.up(i);
        match up.iter().position(|n| self.0.contains(n)) {
            // unticking one thing in a ticked folder leaves everything else in it ticked
            Some(at) => {
                self.0.remove(&up[at]);
                for w in up[..=at].windows(2) {
                    self.0.extend(t.nodes[w[1]].children.iter().filter(|&&c| c != w[0]));
                }
            }
            None => {
                self.0.retain(|&n| !t.up(n).contains(&i));
                self.0.insert(i);
            }
        }
    }

    fn totals(&self, t: &Tree) -> (u64, u64) {
        self.0.iter().fold((0u64, 0u64), |a, &i| (a.0.saturating_add(t.nodes[i].files), a.1.saturating_add(t.nodes[i].bytes)))
    }
}

#[derive(Default)]
pub struct Browser {
    tree: Option<Tree>,
    error: Option<String>,
    rx: Option<Receiver<Result<Tree, String>>>,
    ticks: Ticks,
    /// The folder that is open.
    at: usize,
    find: String,
    /// The search text the results are for, and the results.
    found: (String, Vec<usize>),
}

const ROW: f32 = 34.0;
const FOUND_MAX: usize = 2000;

impl Browser {
    pub fn load(&mut self, ctx: &Context, path: std::path::PathBuf, password: Option<String>) {
        let password = password.map(zeroize::Zeroizing::new);
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let c = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(core::read_manifest(&path, password.as_deref().map(String::as_str)).map(|m| Tree::new(&m)).map_err(|e| format!("{e:#}")));
            c.request_repaint();
        });
    }

    pub fn started(&self) -> bool {
        self.tree.is_some() || self.rx.is_some() || self.error.is_some()
    }

    pub fn demo(&mut self, m: &Manifest) {
        let t = Tree::new(m);
        let first = t.nodes[0].children.first().copied().unwrap_or(0);
        self.at = first;
        if let Some(&c) = t.nodes[first].children.first() {
            self.ticks.toggle(&t, c);
        }
        if let Some(&c) = t.nodes[first].children.last() {
            self.ticks.toggle(&t, c);
        }
        self.tree = Some(t);
    }

    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        match rx.try_recv() {
            Ok(Ok(t)) => self.tree = Some(t),
            Ok(Err(e)) => self.error = Some(e),
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => self.error = Some("The list of files could not be read.".into()),
        }
        self.rx = None;
        true
    }

    /// The names of what is ticked, as `RestoreOptions::paths` wants them.
    pub fn chosen(&self) -> Vec<String> {
        self.tree.as_ref().map(|t| self.ticks.0.iter().map(|&i| t.nodes[i].path.clone()).collect()).unwrap_or_default()
    }

    /// Files and bytes that are ticked.
    pub fn totals(&self) -> (u64, u64) {
        self.tree.as_ref().map(|t| self.ticks.totals(t)).unwrap_or_default()
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let p = theme::pal(ui);
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(p.err));
            return;
        }
        let Some(t) = &self.tree else {
            ui.horizontal(|ui| {
                widgets::spinner(ui);
                ui.label(RichText::new("Reading the list of files… A big backup can take a while.").color(p.muted));
            });
            return;
        };
        widgets::text_input_w(ui, &mut self.find, "Find a file by name", false, (ui.available_width() - 22.0).max(120.0));
        let find = self.find.trim().to_lowercase();
        if self.found.0 != find {
            let hits = if find.is_empty() { Vec::new() } else { (1..t.nodes.len()).filter(|&i| t.nodes[i].name.to_lowercase().contains(&find)).take(FOUND_MAX).collect() };
            self.found = (find.clone(), hits);
        }
        let mut open = None;
        if find.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let mut trail = t.up(self.at);
                trail.push(0);
                for (n, &i) in trail.iter().rev().enumerate() {
                    if n > 0 {
                        ui.label(RichText::new("/").color(p.faint));
                    }
                    let name = if i == 0 { "Backup" } else { t.nodes[i].name.as_str() };
                    let text = RichText::new(util::truncate_end(&crate::cli::printable(name), 40)).font(theme::font_sb(13.0)).color(if i == self.at { p.text } else { p.accent_text });
                    if ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        open = Some(i);
                    }
                }
            });
        } else {
            let n = self.found.1.len();
            ui.label(RichText::new(if n >= FOUND_MAX { format!("The first {n} matches") } else { format!("{n} match{}", if n == 1 { "" } else { "es" }) }).size(12.5).color(p.muted));
        }
        widgets::divider(ui);
        let rows: &[usize] = if find.is_empty() { &t.nodes[self.at].children } else { &self.found.1 };
        let mut toggle = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().id_salt(("files", self.at, find.is_empty())).max_height(ROW * 9.0).auto_shrink([false, true]).show_rows(ui, ROW, rows.len(), |ui, range| {
                for &i in &rows[range] {
                    let n = &t.nodes[i];
                    ui.push_id(i, |ui| {
                        ui.allocate_ui(vec2(ui.available_width(), ROW), |ui| {
                            ui.horizontal_centered(|ui| {
                                let mut on = self.ticks.on(t, i);
                                let r = widgets::checkbox_part(ui, &mut on, self.ticks.partly(t, i));
                                widgets::ticked(&r, on, &n.name);
                                if r.changed() {
                                    toggle = Some(i);
                                }
                                let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                                super::icons::paint(ui.painter(), r, if n.dir { Icon::Folder } else { Icon::File }, if n.dir { p.accent_text } else { p.faint }, p.card);
                                let shown = if find.is_empty() { util::truncate_end(&n.name, 60) } else { util::truncate_start(&n.path, 64) };
                                let text = RichText::new(crate::cli::printable(&shown)).color(p.text);
                                if n.dir {
                                    if ui.add(egui::Label::new(text.font(theme::font_sb(14.0))).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open this folder").clicked() {
                                        open = Some(i);
                                    }
                                } else {
                                    ui.label(text);
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.add_space(12.0);
                                    if n.dir && widgets::icon_button(ui, Icon::ChevronRight, "Open this folder").clicked() {
                                        open = Some(i);
                                    }
                                    let info = if n.dir { format!("{} · {}", core::count_files(n.files), core::human(n.bytes)) } else { core::human(n.bytes) };
                                    ui.label(RichText::new(info).size(12.5).color(p.muted));
                                });
                            });
                        });
                    });
                }
            });
        });
        if let Some(i) = toggle {
            self.ticks.toggle(t, i);
        }
        if !self.ticks.0.is_empty() {
            widgets::divider(ui);
            let (files, bytes) = self.ticks.totals(t);
            let mut clear = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} ticked · {}", core::count_files(files), core::human(bytes))).size(12.5).color(p.muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| clear = widgets::button(ui, "Untick all", Btn::Ghost, true).clicked());
            });
            if clear {
                self.ticks = Ticks::default();
            }
        }
        if let Some(i) = open {
            self.at = i;
            self.find.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(paths: &[&str]) -> Tree {
        let entries: Vec<_> = paths.iter().map(|p| serde_json::json!({ "path": p, "size": 10, "sha256": "", "mtime": null })).collect();
        Tree::new(&serde_json::from_value(serde_json::json!({ "version": 2, "created_unix": 0, "source_os": "linux", "hostname": "", "user": "", "entries": entries })).unwrap())
    }

    #[test]
    fn ticking_and_unticking_inside_a_folder() {
        let t = tree(&["Docs/a.txt", "Docs/Work/b.txt", "Docs/Work/c.txt", "Pics/d.jpg"]);
        let id = |path: &str| t.nodes.iter().position(|n| n.path == path).unwrap();
        let names = |k: &Ticks| k.0.iter().map(|&i| t.nodes[i].path.clone()).collect::<BTreeSet<_>>();
        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        assert_eq!((t.nodes[id("Docs")].files, t.nodes[id("Docs")].bytes), (3, 30));
        assert_eq!(t.nodes[t.nodes[id("Docs")].children[0]].name, "Work", "folders come first");

        let mut k = Ticks::default();
        k.toggle(&t, id("Docs/Work/b.txt"));
        assert!(k.partly(&t, id("Docs")) && !k.on(&t, id("Docs")));
        k.toggle(&t, id("Docs"));
        assert_eq!(names(&k), set(&["Docs"]), "the folder takes over what was ticked in it");
        k.toggle(&t, id("Docs/Work/c.txt"));
        assert_eq!(names(&k), set(&["Docs/a.txt", "Docs/Work/b.txt"]));
        assert_eq!(k.totals(&t), (2, 20));
        assert!(!k.on(&t, id("Pics")));
    }
}
