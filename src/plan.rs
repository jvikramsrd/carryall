//! Turning an app inventory into an install plan for another machine, and the
//! install scripts for every package manager.
//!
//! Safety: generated scripts contain only package ids from the built-in catalog,
//! never names from the (possibly tampered-with) inventory file.

use crate::apps::{self, InstalledApp, Inventory, Os};
use crate::catalog::{self, Entry};
use crate::shell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

// ---------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub label: String,
    pub os: Os,
    /// Package managers to use, most preferred first.
    pub managers: Vec<String>,
}

pub struct Preset {
    pub key: &'static str,
    pub label: &'static str,
    pub managers: &'static [&'static str],
}

pub const PRESETS: &[Preset] = &[
    Preset { key: "windows", label: "Windows (winget, Chocolatey, Scoop)", managers: &["winget", "choco", "scoop"] },
    Preset { key: "apt", label: "Debian / Ubuntu / Mint (apt)", managers: &["apt", "flatpak", "snap"] },
    Preset { key: "dnf", label: "Fedora / RHEL / Alma / Rocky (dnf)", managers: &["dnf", "flatpak", "snap"] },
    Preset { key: "pacman", label: "Arch / Manjaro / EndeavourOS (pacman)", managers: &["pacman", "flatpak", "snap"] },
    Preset { key: "omarchy", label: "Omarchy / Arch with yay (pacman, AUR, Flatpak)", managers: &["pacman", "aur", "flatpak"] },
    Preset { key: "zypper", label: "openSUSE / SLE (zypper)", managers: &["zypper", "flatpak", "snap"] },
    Preset { key: "apk", label: "Alpine / postmarketOS (apk)", managers: &["apk", "flatpak"] },
    Preset { key: "xbps", label: "Void Linux (xbps)", managers: &["xbps", "flatpak"] },
    Preset { key: "portage", label: "Gentoo (portage)", managers: &["portage", "flatpak"] },
    Preset { key: "nix", label: "NixOS / Nix (nix)", managers: &["nix", "flatpak"] },
    Preset { key: "flatpak", label: "Any Linux (Flatpak + Snap only)", managers: &["flatpak", "snap"] },
];

pub fn preset_target(key: &str) -> Option<Target> {
    PRESETS.iter().find(|p| p.key == key).map(|p| Target {
        label: p.label.to_string(),
        os: apps::manager(p.managers[0]).map(|m| m.os).unwrap_or(Os::Linux),
        managers: p.managers.iter().map(|s| s.to_string()).collect(),
    })
}

/// The target that matches the machine we are running on.
pub fn local_target() -> Target {
    let mut managers = apps::detect_managers();
    // Installing from the AUR needs a helper (yay or paru); without one the AUR is not an option on this machine.
    if managers.iter().any(|m| m == "aur") && apps::aur_helper().is_none() {
        managers.retain(|m| m != "aur");
    }
    let d = apps::distro();
    Target {
        label: format!("This computer ({})", if d.name.is_empty() { "unknown OS" } else { &d.name }),
        os: apps::this_os(),
        managers,
    }
}

/// "local", a preset key, or a comma-separated list of manager keys ("apt,flatpak").
pub fn parse_target(s: &str) -> Result<Target, String> {
    if s == "local" {
        return Ok(local_target());
    }
    if let Some(t) = preset_target(s) {
        return Ok(t);
    }
    let keys: Vec<String> = s.split(',').map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect();
    if keys.is_empty() || keys.iter().any(|k| apps::manager(k).is_none()) {
        let presets: Vec<&str> = PRESETS.iter().map(|p| p.key).collect();
        return Err(format!("unknown target '{s}'. Use 'local', one of {}, or a list such as apt,flatpak", presets.join(", ")));
    }
    let os = apps::manager(&keys[0]).map(|m| m.os).unwrap_or(Os::Linux);
    Ok(Target { label: keys.join(" + "), os, managers: keys })
}

// ---------------------------------------------------------------------------
// Plan
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub manager: String,
    /// Package names to try, best first (usually one).
    pub candidates: Vec<String>,
    /// Which catalog entry this installs, and whether it is an alternative to the original app.
    pub entry_id: String,
    pub entry_name: String,
    pub is_alt: bool,
    /// `Some(true/false)` once checked against the target's repositories.
    pub available: Option<bool>,
    /// A package with the same name as the app has here, tried because the catalog does not know the app.
    /// It may be a different program that happens to share the name.
    pub guess: bool,
}

impl Choice {
    pub fn pkg(&self) -> &str {
        self.candidates.first().map(|s| s.as_str()).unwrap_or("")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The same app exists for the target.
    Same,
    /// Not available for the target; alternatives are offered.
    Alternative,
    /// Known app, but nothing installable on this target.
    Unavailable,
    /// Not in the catalog.
    Unknown,
}

#[derive(Clone, Debug)]
pub struct PlanItem {
    /// Names as they appear in the source inventory.
    pub installed_as: Vec<String>,
    pub entry_id: Option<String>,
    pub name: String,
    pub category: String,
    pub kind: Kind,
    pub choices: Vec<Choice>,
    /// Index into `choices`.
    pub selected: Option<usize>,
    pub include: bool,
    pub already_installed: bool,
    pub note: Option<String>,
    /// A licence or sign-in the app needs again after installing.
    pub licence: Option<String>,
}

impl PlanItem {
    pub fn chosen(&self) -> Option<&Choice> {
        self.selected.and_then(|i| self.choices.get(i))
    }
}

fn choices_for(e: &Entry, target: &Target, is_alt: bool) -> Vec<Choice> {
    target
        .managers
        .iter()
        .filter_map(|m| {
            let p = e.pkgs.get(m).or_else(|| (m == "yum").then(|| e.pkgs.get("dnf")).flatten())?;
            Some(Choice {
                manager: m.clone(),
                candidates: p.candidates(),
                entry_id: e.id.clone(),
                entry_name: e.name.clone(),
                is_alt,
                available: None,
                guess: false,
            })
        })
        .collect()
}

/// Is this app installed locally already? (planning on the target machine itself)
fn local_entries(local: Option<&Inventory>) -> HashSet<String> {
    let cat = catalog::get();
    local
        .map(|inv| inv.apps.iter().filter_map(|a| cat.lookup(a)).map(|e| e.id.clone()).collect())
        .unwrap_or_default()
}

/// Match every installed app against the catalog and decide what to install on `target`.
pub fn build_plan(inv: &Inventory, target: &Target, local: Option<&Inventory>) -> Vec<PlanItem> {
    let cat = catalog::get();
    let have = local_entries(local);
    let mut by_entry: HashMap<String, usize> = HashMap::new();
    let mut items: Vec<PlanItem> = Vec::new();
    let mut unknown: Vec<&InstalledApp> = Vec::new();

    for a in &inv.apps {
        match cat.lookup(a) {
            Some(e) => match by_entry.get(&e.id) {
                Some(&i) => {
                    if !items[i].installed_as.contains(&a.name) {
                        items[i].installed_as.push(a.name.clone());
                    }
                }
                None => {
                    by_entry.insert(e.id.clone(), items.len());
                    items.push(PlanItem {
                        installed_as: vec![a.name.clone()],
                        entry_id: Some(e.id.clone()),
                        name: e.name.clone(),
                        category: e.cat.clone(),
                        kind: Kind::Unavailable,
                        choices: Vec::new(),
                        selected: None,
                        include: false,
                        already_installed: have.contains(&e.id),
                        note: e.note.clone(),
                        licence: e.licence.clone(),
                    });
                }
            },
            None => {
                if a.manual && !is_probably_library(a) && a.source != "webapp" {
                    unknown.push(a);
                }
            }
        }
    }

    let wanted: HashSet<String> = items.iter().filter_map(|i| i.entry_id.clone()).collect();
    for it in &mut items {
        let e = cat.entry(it.entry_id.as_deref().unwrap_or("")).expect("entry exists");
        let mut choices = choices_for(e, target, false);
        let same = !choices.is_empty();
        for alt_id in &e.alt {
            // Do not suggest an alternative the user is already migrating as itself.
            if wanted.contains(alt_id) && !have.contains(alt_id) && alt_id != &e.id && items_has(&by_entry, alt_id) {
                continue;
            }
            if let Some(alt) = cat.entry(alt_id) {
                choices.extend(choices_for(alt, target, true));
            }
        }
        it.kind = if same {
            Kind::Same
        } else if !choices.is_empty() {
            Kind::Alternative
        } else {
            Kind::Unavailable
        };
        it.selected = if choices.is_empty() { None } else { Some(0) };
        it.include = it.selected.is_some() && !it.already_installed;
        it.choices = choices;
    }

    for a in unknown {
        let choices = guess_choices(a, target);
        items.push(PlanItem {
            installed_as: vec![a.name.clone()],
            entry_id: None,
            name: a.name.clone(),
            category: "Not in catalog".into(),
            kind: Kind::Unknown,
            selected: if choices.is_empty() { None } else { Some(0) },
            choices,
            // a guess is only ever installed when the person ticks it
            include: false,
            already_installed: false,
            note: None,
            licence: None,
        });
    }
    items.sort_by(|a, b| {
        let rank = |k: Kind| match k {
            Kind::Same | Kind::Alternative => 0,
            Kind::Unavailable => 1,
            Kind::Unknown => 2,
        };
        (rank(a.kind), a.category.to_lowercase(), a.name.to_lowercase()).cmp(&(rank(b.kind), b.category.to_lowercase(), b.name.to_lowercase()))
    });
    items
}

/// Package managers where an app's plain name is usually its package name (Flatpak and winget use ids like
/// `org.gimp.GIMP` or `Publisher.Name`, which cannot be guessed).
const GUESS_MANAGERS: &[&str] = &["apt", "dnf", "pacman", "zypper", "apk", "xbps", "snap", "choco", "scoop", "brew"];

/// Package names worth trying for an app the catalog does not know: the name it has on the old system.
pub fn guess_names(a: &InstalledApp) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if s.len() >= 3 && s.len() <= 60 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.' | '+')) && !s.starts_with(['-', '.']) && is_safe_pkg(&s) && !v.contains(&s) {
            v.push(s);
        }
    };
    // an id from a Linux package manager is usually the same on another distro
    if matches!(a.source.as_str(), "apt" | "dnf" | "yum" | "pacman" | "aur" | "zypper" | "apk" | "xbps" | "snap" | "brew") {
        push(a.id.trim_start_matches("cask:").to_lowercase());
    }
    // winget ids look like Publisher.Product
    if a.source == "winget"
        && let Some((_, product)) = a.id.rsplit_once('.')
    {
        push(product.to_lowercase());
    }
    let toks = catalog::exact_tokens(&a.name);
    if (1..=3).contains(&toks.len()) {
        push(toks.join("-"));
        if toks.len() > 1 {
            push(toks.join(""));
        }
    }
    v
}

fn guess_choices(a: &InstalledApp, target: &Target) -> Vec<Choice> {
    let names = guess_names(a);
    if names.is_empty() {
        return Vec::new();
    }
    target
        .managers
        .iter()
        .filter(|m| GUESS_MANAGERS.contains(&m.as_str()))
        .map(|m| Choice { manager: m.clone(), candidates: names.clone(), entry_id: String::new(), entry_name: a.name.clone(), is_alt: false, available: None, guess: true })
        .collect()
}

fn items_has(by_entry: &HashMap<String, usize>, id: &str) -> bool {
    by_entry.contains_key(id)
}

fn is_probably_library(a: &InstalledApp) -> bool {
    let n = a.name.to_lowercase();
    const PREFIX: &[&str] = &["lib", "linux-", "python3-", "fonts-", "gir1.2-", "ubuntu-", "pop-", "system76-", "mint-", "task-", "microsoft visual c++", "microsoft .net", "microsoft windows", "windows ", "vs_", "msvc", "intel(r)", "nvidia ", "realtek", "amd chipset"];
    const PART: &[&str] = &["-dev", "redistributable", " runtime", " driver", " hotfix", " update for", " sdk", ".net native", "directx", "webview2"];
    PREFIX.iter().any(|p| n.starts_with(p)) || PART.iter().any(|p| n.contains(p)) || n.ends_with("-common") || n.ends_with("-data")
}

pub fn summary(items: &[PlanItem]) -> (usize, usize, usize, usize) {
    let c = |k: Kind| items.iter().filter(|i| i.kind == k).count();
    (c(Kind::Same), c(Kind::Alternative), c(Kind::Unavailable), c(Kind::Unknown))
}

// ---------------------------------------------------------------------------
// Availability checks (are these packages really in the target's repositories?)
// ---------------------------------------------------------------------------

fn any_out(program: &str, args: &[&str], secs: u64) -> Option<String> {
    // A command that exited non-zero with empty stdout failed to query the repo (offline, locked, missing DB):
    // treat that as "could not tell" (None) rather than marking every package missing.
    shell::run(program, args, std::time::Duration::from_secs(secs)).filter(|o| o.ok || !o.stdout.trim().is_empty()).map(|o| o.stdout)
}

fn found(program: &str, args: &[&str], secs: u64) -> Option<bool> {
    shell::run(program, args, std::time::Duration::from_secs(secs)).map(|o| o.ok)
}

pub fn base_name(pkg: &str) -> &str {
    pkg.split_whitespace().next().unwrap_or(pkg)
}

/// On Ubuntu, apt packages such as `firefox` and `chromium-browser` are transitional: their candidate is
/// a `1snap…` version that only installs a snap. Such a package is not an apt install, so the plan should
/// fall back to Flatpak or Snap rather than quietly installing a snap wrapper. Seen on Ubuntu 24.04:
/// `firefox` has the candidate `1:1snap1-0ubuntu5`.
pub fn is_snap_wrapper(candidate: &str) -> bool {
    candidate.contains("1snap")
}

/// Check which of `pkgs` exist for `manager` on this machine. Missing keys = could not tell.
pub fn check_manager(manager: &str, pkgs: &[String]) -> HashMap<String, bool> {
    let mut res = HashMap::new();
    if pkgs.is_empty() {
        return res;
    }
    let names: Vec<&str> = pkgs.iter().map(|p| base_name(p)).collect();
    match manager {
        "apt" => {
            let mut args = vec!["policy"];
            args.extend(&names);
            if let Some(text) = any_out("apt-cache", &args, 120) {
                let mut cur: Option<&str> = None;
                let mut ok: HashSet<&str> = HashSet::new();
                for l in text.lines() {
                    if !l.starts_with(' ') && l.ends_with(':') {
                        cur = Some(l.trim_end_matches(':'));
                    } else if let (Some(c), Some(v)) = (cur, l.trim().strip_prefix("Candidate:"))
                        && v.trim() != "(none)" && !is_snap_wrapper(v.trim()) {
                            ok.insert(c);
                        }
                }
                for n in &names {
                    res.insert(n.to_string(), ok.contains(n));
                }
            }
        }
        "dnf" | "yum" => {
            let mut args = vec!["-q", "repoquery", "--queryformat", "%{name}\n"];
            args.extend(&names);
            if let Some(text) = any_out(manager, &args, 300) {
                let got: HashSet<&str> = text.lines().map(|l| l.trim()).collect();
                for n in &names {
                    res.insert(n.to_string(), got.contains(n));
                }
                // dnf also installs by capability (wget is provided by wget2-wget), which an exact-name query misses.
                for n in &names {
                    if res.get(*n) == Some(&false) {
                        let args = ["-q", "repoquery", "--whatprovides", *n, "--queryformat", "%{name}\n"];
                        if any_out(manager, &args, 120).is_some_and(|t| t.lines().any(|l| !l.trim().is_empty())) {
                            res.insert(n.to_string(), true);
                        }
                    }
                }
            }
        }
        "pacman" => {
            let mut args = vec!["-Si"];
            args.extend(&names);
            if let Some(text) = any_out("pacman", &args, 120) {
                let got: HashSet<String> = text.lines().filter_map(|l| l.strip_prefix("Name")).filter_map(|l| l.split_once(':')).map(|(_, v)| v.trim().to_string()).collect();
                for n in &names {
                    res.insert(n.to_string(), got.contains(*n));
                }
            }
        }
        "aur" => {
            // `yay -Si` / `paru -Si` answer for the official repositories and the AUR alike.
            if let Some(helper) = apps::aur_helper() {
                let mut args = vec!["-Si"];
                args.extend(&names);
                if let Some(text) = any_out(helper, &args, 180) {
                    let got: HashSet<String> = text.lines().filter_map(|l| l.strip_prefix("Name")).filter_map(|l| l.split_once(':')).map(|(_, v)| v.trim().to_string()).collect();
                    for n in &names {
                        res.insert(n.to_string(), got.contains(*n));
                    }
                }
            }
        }
        "zypper" => {
            let mut args = vec!["--non-interactive", "--quiet", "search", "--match-exact", "--type", "package"];
            args.extend(&names);
            if let Some(text) = any_out("zypper", &args, 300) {
                let got: HashSet<String> = text.lines().filter(|l| l.contains('|')).filter_map(|l| l.split('|').nth(1)).map(|c| c.trim().to_string()).collect();
                for n in &names {
                    res.insert(n.to_string(), got.contains(*n));
                }
                // zypper also installs by capability (python3 is provided by python313), which an exact-name search misses.
                for n in &names {
                    if res.get(*n) == Some(&false) {
                        let args = ["--non-interactive", "--quiet", "search", "--provides", "--match-exact", "--type", "package", *n];
                        if let Some(t) = any_out("zypper", &args, 60)
                            && t.lines().filter(|l| l.contains('|')).filter_map(|l| l.split('|').nth(1)).any(|c| !c.trim().is_empty() && c.trim() != "Name") {
                                res.insert(n.to_string(), true);
                            }
                    }
                }
            }
        }
        "apk" => {
            let mut args = vec!["search", "-e"];
            args.extend(&names);
            if let Some(text) = any_out("apk", &args, 120) {
                let got: HashSet<String> = text.lines().map(|l| apps::split_name_version(l.trim()).0).collect();
                for n in &names {
                    res.insert(n.to_string(), got.contains(*n));
                }
            }
        }
        "xbps" => {
            for n in &names {
                if let Some(f) = found("xbps-query", &["-R", n], 60) {
                    res.insert(n.to_string(), f);
                }
            }
        }
        "portage" => {
            for n in &names {
                if let Some(f) = found("portageq", &["best_visible", "/", n], 60) {
                    res.insert(n.to_string(), f);
                }
            }
        }
        "nix" => {
            // `<nixpkgs>` works on NixOS (channel "nixos") and on other systems (channel "nixpkgs") alike, while
            // "nixpkgs.<name>" only works with a channel of that exact name. If `<nixpkgs>` cannot be found at all
            // (a flakes-only setup, for instance) that says nothing about the package: report "can't tell".
            if found("nix-instantiate", &["--find-file", "nixpkgs"], 30) == Some(true) {
                for n in &names {
                    if let Some(f) = found("nix-env", &["-f", "<nixpkgs>", "-qaA", n], 180) {
                        res.insert(n.to_string(), f);
                    }
                }
            }
        }
        "flatpak" => {
            // Without the Flathub remote every lookup fails; that means "can't tell", not "missing".
            let has_flathub = any_out("flatpak", &["remotes", "--columns=name"], 30).is_some_and(|t| t.lines().any(|l| l.trim() == "flathub"));
            if has_flathub {
                for n in &names {
                    if let Some(f) = found("flatpak", &["remote-info", "flathub", n], 60) {
                        res.insert(n.to_string(), f);
                    }
                }
            }
        }
        "snap" => {
            for n in &names {
                if let Some(f) = found("snap", &["info", n], 60) {
                    res.insert(n.to_string(), f);
                }
            }
        }
        "brew" => {
            for p in pkgs {
                let n = base_name(p);
                let r = match n.strip_prefix("cask:") {
                    Some(c) => found("brew", &["info", "--cask", c], 60),
                    None => found("brew", &["info", n], 60),
                };
                if let Some(f) = r {
                    res.insert(n.to_string(), f);
                }
            }
        }
        "winget" => {
            for n in &names {
                if let Some(f) = found("winget", &["show", "--id", n, "-e", "--accept-source-agreements", "--disable-interactivity"], 90) {
                    res.insert(n.to_string(), f);
                }
            }
        }
        "choco" => {
            for n in &names {
                if let Some(t) = any_out("choco", &["search", n, "--exact", "--limit-output"], 90) {
                    res.insert(n.to_string(), t.lines().any(|l| l.to_lowercase().starts_with(&format!("{}|", n.to_lowercase()))));
                }
            }
        }
        "scoop" => {
            for n in &names {
                if let Some(f) = found("scoop", &["info", n], 60) {
                    res.insert(n.to_string(), f);
                }
            }
        }
        _ => {}
    }
    res
}

/// Check every choice of the plan that targets a manager installed on this machine,
/// then re-rank so available choices come first. Returns how many choices were checked.
pub fn check_plan(items: &mut [PlanItem], progress: &mut dyn FnMut(&str, usize, usize)) -> usize {
    let mut by_mgr: HashMap<String, Vec<String>> = HashMap::new();
    for it in items.iter() {
        for c in &it.choices {
            by_mgr.entry(c.manager.clone()).or_default().extend(c.candidates.iter().cloned());
        }
    }
    let mut results: HashMap<(String, String), bool> = HashMap::new();
    let total = by_mgr.len();
    for (i, (m, mut pkgs)) in by_mgr.into_iter().enumerate() {
        pkgs.sort();
        pkgs.dedup();
        progress(&m, i, total);
        for (p, ok) in check_manager(&m, &pkgs) {
            results.insert((m.clone(), p), ok);
        }
    }
    apply_availability(items, &results);
    results.len()
}

/// Record check results and prefer choices that were found.
pub fn apply_availability(items: &mut [PlanItem], results: &HashMap<(String, String), bool>) {
    for it in items.iter_mut() {
        for c in &mut it.choices {
            let verdicts: Vec<Option<bool>> = c.candidates.iter().map(|p| results.get(&(c.manager.clone(), base_name(p).to_string())).copied()).collect();
            if verdicts.contains(&Some(true)) {
                // put the first available candidate first
                let idx = verdicts.iter().position(|v| *v == Some(true)).unwrap_or(0);
                c.candidates.swap(0, idx);
                c.available = Some(true);
            } else if !verdicts.is_empty() && verdicts.iter().all(|v| *v == Some(false)) {
                c.available = Some(false);
            }
        }
        // Stable re-rank: same-app before alternatives, available before unknown before missing.
        let key = |c: &Choice| (c.is_alt, match c.available { Some(true) => 0, None => 1, Some(false) => 2 });
        it.choices.sort_by_key(key);
        let usable = it.choices.iter().position(|c| c.available != Some(false));
        it.selected = usable;
        let same_ok = it.choices.iter().any(|c| !c.is_alt && c.available != Some(false));
        let alt_ok = it.choices.iter().any(|c| c.is_alt && c.available != Some(false));
        it.kind = match (it.entry_id.is_some(), same_ok, alt_ok) {
            (true, true, _) => Kind::Same,
            (true, false, true) => Kind::Alternative,
            (true, false, false) => Kind::Unavailable,
            _ => it.kind,
        };
        // A same-name guess is never ticked for the person: it may be a different program.
        it.include = it.selected.is_some() && !it.already_installed && it.kind != Kind::Unknown;
    }
}

// ---------------------------------------------------------------------------
// Scripts
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shell {
    Sh,
    PowerShell,
}

#[derive(Clone, Debug)]
pub struct ScriptOpts {
    pub dry_run: bool,
    /// Refresh package indexes first (apt-get update, a full pacman -Syu…). Ignored for pacman in a dry run.
    pub refresh: bool,
    /// When availability was last checked against the target's repositories (Unix time), if it was.
    pub checked_unix: Option<u64>,
}

impl Default for ScriptOpts {
    fn default() -> Self {
        ScriptOpts { dry_run: false, refresh: true, checked_unix: None }
    }
}

/// What installing the selected packages asks of the person: one line per package manager.
#[derive(Clone, Debug, PartialEq)]
pub struct Privilege {
    pub manager: String,
    pub count: usize,
    /// Runs with administrator (root) rights, or asks for them.
    pub admin: bool,
    pub how: &'static str,
}

fn privilege_of(manager: &str) -> (bool, &'static str) {
    match manager {
        "apt" | "dnf" | "yum" | "pacman" | "zypper" | "apk" | "xbps" | "portage" | "snap" => (true, "runs with administrator rights, through sudo or doas (or as root)"),
        "flatpak" => (true, "installs system-wide and asks for your password"),
        "aur" => (true, "is built as you, then your AUR helper asks for sudo to install it"),
        "choco" => (true, "needs PowerShell started as administrator"),
        "winget" => (false, "some installers ask Windows for permission (UAC)"),
        "nix" | "brew" | "scoop" => (false, "needs no extra rights"),
        _ => (false, ""),
    }
}

/// The package managers a script made from `items` would run, how many packages each installs, and what rights
/// that takes. Empty when nothing is selected.
pub fn privileges(items: &[PlanItem]) -> Vec<Privilege> {
    let mut v: Vec<Privilege> = Vec::new();
    for i in selected(items) {
        let m = &i.choice.manager;
        match v.iter_mut().find(|p| &p.manager == m) {
            Some(p) => p.count += 1,
            None => {
                let (admin, how) = privilege_of(m);
                v.push(Privilege { manager: m.clone(), count: 1, admin, how });
            }
        }
    }
    v
}

fn utc_text(unix: u64) -> String {
    let sec = unix % 86_400;
    format!("{} {:02}:{:02} UTC", ymd(unix), sec / 3600, sec % 3600 / 60)
}

/// Header lines (already commented) about rights and about how fresh the availability check is.
fn script_notes(items: &[PlanItem], opts: &ScriptOpts, comment: &str) -> String {
    let mut s = String::new();
    let pv = privileges(items);
    if !pv.is_empty() {
        let _ = writeln!(s, "{comment} This script runs package managers with YOUR privileges. Read it before you run it:");
        for p in &pv {
            let _ = writeln!(s, "{comment}   - {} package{} with {}: {}", p.count, if p.count == 1 { "" } else { "s" }, comment_safe(apps::manager(&p.manager).map(|d| d.name).unwrap_or(&p.manager)), p.how);
        }
    }
    let inst = selected(items);
    let (found, total) = (inst.iter().filter(|i| i.choice.available == Some(true)).count(), inst.len());
    match opts.checked_unix {
        Some(t) => {
            let _ = writeln!(s, "{comment} Availability was checked on {}: {found} of {total} selected packages were found in the repositories. Packages come and go, so check again if this is more than a day old.", utc_text(t));
        }
        None if total > 0 => {
            let _ = writeln!(s, "{comment} Availability was NOT checked: some of these packages may not exist in the target's repositories. Check first (carryall apps plan --check, or the Check availability button).");
        }
        None => {}
    }
    s
}

/// Package ids are interpolated into shell commands, so only a strict alphabet is allowed.
pub fn is_safe_pkg(p: &str) -> bool {
    let mut parts = p.split(' ');
    let name = parts.next().unwrap_or("");
    let flag = parts.next();
    let flag_ok = flag.is_none_or(|f| f == "--classic") && parts.next().is_none();
    !name.is_empty()
        && !name.starts_with(['-', '@'])
        && flag_ok
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | ':' | '@' | '/' | '-'))
}

/// Manager-aware package check: `--classic` is only valid for Snap.
pub fn is_safe_pkg_for(manager: &str, p: &str) -> bool {
    is_safe_pkg(p) && (manager == "snap" || !p.contains(' '))
}

fn comment_safe(s: &str) -> String {
    s.replace('…', "...")
        .chars().map(|c| if c.is_alphanumeric() || " .,+()_-/".contains(c) { c } else { '?' }).take(80).collect()
}

struct Install<'a> {
    choice: &'a Choice,
    for_name: String,
}

fn selected<'a>(items: &'a [PlanItem]) -> Vec<Install<'a>> {
    let mut seen: HashSet<(String, String)> = HashSet::new();
    items
        .iter()
        .filter(|i| i.include)
        .filter_map(|i| {
            let c = i.chosen()?;
            if !c.candidates.iter().all(|p| is_safe_pkg_for(&c.manager, p)) || !seen.insert((c.manager.clone(), c.pkg().to_string())) {
                return None;
            }
            let for_name = if c.guess {
                format!("{} (package with the same name, not checked to be the same program)", i.name)
            } else if c.is_alt {
                format!("{} (instead of {})", c.entry_name, i.name)
            } else {
                c.entry_name.clone()
            };
            Some(Install { choice: c, for_name })
        })
        .collect()
}

pub fn shell_for(target: &Target) -> Shell {
    if target.os == Os::Windows { Shell::PowerShell } else { Shell::Sh }
}

pub fn script(items: &[PlanItem], target: &Target, opts: &ScriptOpts) -> String {
    match shell_for(target) {
        Shell::Sh => script_sh(items, target, opts),
        Shell::PowerShell => script_ps1(items, target, opts),
    }
}

/// Command (as shell words) that installs `pkg` with `manager`. `sudo` is a shell variable.
fn sh_install(manager: &str, pkg: &str, dry: bool) -> String {
    let (name, flags) = match pkg.split_once(' ') {
        Some((n, f)) => (n, f),
        None => (pkg, ""),
    };
    match manager {
        "apt" => if dry { format!("apt-get install -s -y {name}") } else { format!("$SUDO apt-get install -y {name}") },
        "dnf" | "yum" => if dry { format!("{manager} install --assumeno {name}") } else { format!("$SUDO {manager} install -y {name}") },
        "pacman" => if dry { format!("pacman -Sp --needed --noconfirm {name}") } else { format!("$SUDO pacman -S --needed --noconfirm {name}") },
        // $AUR is set (and checked) at the top of the AUR section of the script; it never runs as root.
        "aur" => if dry { format!("\"$AUR\" -Si {name}") } else { format!("\"$AUR\" -S --needed --noconfirm {name}") },
        "zypper" => if dry { format!("zypper --non-interactive install --dry-run {name}") } else { format!("$SUDO zypper --non-interactive install --auto-agree-with-licenses {name}") },
        "apk" => if dry { format!("apk add --simulate {name}") } else { format!("$SUDO apk add {name}") },
        "xbps" => if dry { format!("xbps-install -Sn {name}") } else { format!("$SUDO xbps-install -Sy {name}") },
        "portage" => if dry { format!("emerge -p --noreplace {name}") } else { format!("$SUDO emerge --noreplace {name}") },
        "nix" => if dry { format!("nix-env -f '<nixpkgs>' -iA {name} --dry-run") } else { format!("nix-env -f '<nixpkgs>' -iA {name}") },
        "flatpak" => if dry { format!("flatpak remote-info flathub {name}") } else { format!("flatpak install -y --noninteractive flathub {name}") },
        "snap" => if dry { format!("snap info {name}") } else { format!("$SUDO snap install {name} {flags}").trim_end().to_string() },
        "brew" => match name.strip_prefix("cask:") {
            Some(c) => if dry { format!("brew info --cask {c}") } else { format!("brew install --cask {c}") },
            None => if dry { format!("brew info {name}") } else { format!("brew install {name}") },
        },
        _ => format!("echo 'unsupported manager {manager}'"),
    }
}

fn sh_refresh(manager: &str, dry_run: bool) -> Option<&'static str> {
    if dry_run {
        return None;
    }
    Some(match manager {
        "apt" => "$SUDO apt-get update",
        // Arch does not support installing after only refreshing the package database (a partial
        // upgrade can break the system), so the supported refresh is a full update.
        "pacman" => "# Arch only supports installing packages on an up-to-date system, so update it first (use --no-refresh to skip)\n$SUDO pacman -Syu --noconfirm",
        "zypper" => "$SUDO zypper --non-interactive refresh",
        "apk" => "$SUDO apk update",
        "xbps" => "$SUDO xbps-install -S",
        _ => return None,
    })
}

/// Shell test: does the repository know package $1?
fn sh_exists(manager: &str) -> Option<&'static str> {
    Some(match manager {
        "apt" => "apt-cache policy \"$1\" 2>/dev/null | awk '/Candidate:/ { exit ($2 == \"(none)\" || $2 ~ /1snap/) }'",
        "dnf" => "dnf -q repoquery \"$1\" 2>/dev/null | grep -q .",
        "yum" => "yum -q repoquery \"$1\" 2>/dev/null | grep -q .",
        "pacman" => "pacman -Si \"$1\" >/dev/null 2>&1",
        "aur" => "\"$AUR\" -Si \"$1\" >/dev/null 2>&1",
        "zypper" => "zypper --non-interactive --quiet search --match-exact -t package \"$1\" 2>/dev/null | grep -q '|'",
        "apk" => "apk search -e \"$1\" 2>/dev/null | grep -q .",
        "xbps" => "xbps-query -R \"$1\" >/dev/null 2>&1",
        _ => return None,
    })
}

fn script_sh(items: &[PlanItem], target: &Target, opts: &ScriptOpts) -> String {
    let inst = selected(items);
    let mut s = String::new();
    s.push_str("#!/bin/sh\n# Generated by Carryall. Review it, then run:  sh install-apps.sh\n");
    let _ = writeln!(s, "# Target: {}", comment_safe(&target.label));
    s.push_str(&script_notes(items, opts, "#"));
    s.push_str("set -u\nexport LC_MESSAGES=C LANGUAGE=C\nSUDO=\"\"\nif [ \"$(id -u)\" -ne 0 ]; then\n  if command -v sudo >/dev/null 2>&1; then SUDO=\"sudo\"; elif command -v doas >/dev/null 2>&1; then SUDO=\"doas\"; fi\nfi\n");
    if target.managers.iter().any(|m| m == "apt") {
        s.push_str("export DEBIAN_FRONTEND=noninteractive\n");
    }
    s.push_str("OK=0; FAIL=0; SKIP=0\nFAILED=\"\"\n");
    s.push_str("run() { name=\"$1\"; shift; echo \"==> $name\"; if \"$@\"; then OK=$((OK+1)); else FAIL=$((FAIL+1)); FAILED=\"$FAILED\\n  - $name\"; fi; }\n");
    s.push_str("# dnf --assumeno exits 1 after resolving; count that as success in dry-run mode\n");
    s.push_str("dry_dnf() { name=\"$1\"; shift; echo \"==> $name\"; out=$(\"$@\" 2>&1); rc=$?; echo \"$out\" | tail -n 3; if [ $rc -eq 0 ] || echo \"$out\" | grep -qi 'operation aborted'; then OK=$((OK+1)); else FAIL=$((FAIL+1)); FAILED=\"$FAILED\\n  - $name\"; fi; }\n\n");

    let managers: Vec<&String> = target.managers.iter().filter(|m| inst.iter().any(|i| &i.choice.manager == *m)).collect();
    if managers.is_empty() {
        s.push_str("echo 'Nothing selected to install.'\nexit 0\n");
        return s;
    }
    let native = target.managers.iter().find(|m| !matches!(m.as_str(), "flatpak" | "snap" | "brew" | "aur")).cloned().unwrap_or_default();

    for m in managers {
        let list: Vec<&Install> = inst.iter().filter(|i| &i.choice.manager == m).collect();
        let label = apps::manager(m).map(|d| d.name).unwrap_or(m);
        let _ = writeln!(s, "# ---- {} ({} package{})", comment_safe(label), list.len(), if list.len() == 1 { "" } else { "s" });
        match m.as_str() {
            "flatpak" => {
                let boot = match native.as_str() {
                    "apt" => "$SUDO apt-get install -y flatpak",
                    "dnf" => "$SUDO dnf install -y flatpak",
                    "yum" => "$SUDO yum install -y flatpak",
                    "pacman" => "$SUDO pacman -S --needed --noconfirm flatpak",
                    "zypper" => "$SUDO zypper --non-interactive install flatpak",
                    "apk" => "$SUDO apk add flatpak",
                    "xbps" => "$SUDO xbps-install -Sy flatpak",
                    "portage" => "$SUDO emerge --noreplace sys-apps/flatpak",
                    _ => "echo 'Install flatpak with your package manager first'",
                };
                if opts.dry_run {
                    s.push_str("command -v flatpak >/dev/null 2>&1 || { echo 'flatpak is not installed'; }\n");
                    s.push_str("command -v flatpak >/dev/null 2>&1 && { flatpak remotes --columns=name 2>/dev/null | grep -qx flathub || echo 'Dry run: the flathub remote would be added first'; }\n");
                } else {
                    let _ = writeln!(s, "command -v flatpak >/dev/null 2>&1 || {boot}");
                    s.push_str("flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo\n");
                }
            }
            "dnf" | "yum" => {
                // AlmaLinux, Rocky and CentOS Stream carry far fewer apps than Fedora; EPEL is their standard extra repository.
                s.push_str("# AlmaLinux, Rocky Linux and CentOS Stream carry far fewer apps than Fedora. EPEL is their standard extra repository.\n");
                s.push_str("case \"$(. /etc/os-release 2>/dev/null; echo \"${ID:-}\")\" in\n  almalinux|rocky|centos|ol)\n");
                if opts.dry_run {
                    s.push_str("    echo 'Dry run: the EPEL repository would be enabled first, so apps that only EPEL provides may be reported as failed';;\n");
                } else {
                    let _ = writeln!(
                        s,
                        "    if ! rpm -q --whatprovides epel-release >/dev/null 2>&1; then\n      echo '==> Enabling the EPEL repository'; $SUDO {m} install -y epel-release\n      # EPEL needs the CodeReady Builder repository; Oracle Linux has its own name for it\n      if command -v crb >/dev/null 2>&1; then $SUDO crb enable\n      elif [ \"$(. /etc/os-release; echo \"$ID\")\" = ol ]; then $SUDO {m} install -y dnf-plugins-core; $SUDO {m} config-manager --set-enabled \"ol$(rpm -E %rhel)_codeready_builder\"; fi\n    fi;;"
                    );
                }
                s.push_str("esac\n");
            }
            "aur" => {
                let n = list.len();
                s.push_str("# AUR packages are built on this machine from recipes (PKGBUILDs) written by volunteers and not reviewed by Arch.\n# Read a recipe first if you want to:  yay -G <package>   (or: paru -G <package>)\n");
                s.push_str("AUR=\"$(command -v yay || command -v paru || true)\"\n");
                let _ = writeln!(s, "if [ -z \"$AUR\" ]; then echo 'No AUR helper (yay or paru) is installed; skipping AUR packages'; SKIPAUR=1; SKIP=$((SKIP+{n}))");
                let _ = writeln!(s, "elif [ \"$(id -u)\" -eq 0 ]; then echo 'AUR packages cannot be built as root. Run this script as your normal user to install them; skipping AUR packages'; SKIPAUR=1; SKIP=$((SKIP+{n}))\nfi");
            }
            "snap" => {
                let n = list.len();
                let _ = writeln!(s, "command -v snap >/dev/null 2>&1 || {{ echo 'snapd is not installed; skipping Snap packages'; SKIPSNAP=1; SKIP=$((SKIP+{n})); }}");
            }
            "brew" => {
                let n = list.len();
                let _ = writeln!(s, "command -v brew >/dev/null 2>&1 || {{ echo 'Homebrew is not installed; skipping'; SKIPBREW=1; SKIP=$((SKIP+{n})); }}");
            }
            "nix" => {
                let n = list.len();
                s.push_str("# On NixOS you may prefer to add these to environment.systemPackages instead of installing them into your profile.\n# Some apps (Discord, Steam, Visual Studio Code...) are proprietary (\"unfree\") in nixpkgs; this allows them for this script only.\nexport NIXPKGS_ALLOW_UNFREE=1\n");
                let _ = writeln!(s, "nix-instantiate --find-file nixpkgs >/dev/null 2>&1 || {{ echo 'nixpkgs was not found in NIX_PATH (no channel set up?); skipping Nix packages'; SKIPNIX=1; SKIP=$((SKIP+{n})); }}");
            }
            _ => {
                if opts.refresh
                    && let Some(r) = sh_refresh(m, opts.dry_run) {
                        let _ = writeln!(s, "{r}");
                    }
            }
        }
        for i in list {
            let cands = &i.choice.candidates;
            let label = comment_safe(&i.for_name);
            let call = if opts.dry_run && matches!(m.as_str(), "dnf" | "yum") { "dry_dnf" } else { "run" };
            let skip = match m.as_str() {
                "snap" => "[ \"${SKIPSNAP:-0}\" = 1 ] || ",
                "aur" => "[ \"${SKIPAUR:-0}\" = 1 ] || ",
                "brew" => "[ \"${SKIPBREW:-0}\" = 1 ] || ",
                "nix" => "[ \"${SKIPNIX:-0}\" = 1 ] || ",
                _ => "",
            };
            if cands.len() > 1 && sh_exists(m).is_some() {
                // Several possible package names (distros differ): pick the first the repo knows.
                let test = sh_exists(m).unwrap_or("false");
                let words = cands.join(" ");
                let install = sh_install(m, "$PKG", opts.dry_run);
                if skip.is_empty() {
                    let _ = writeln!(s, "PKG=\"\"; for c in {words}; do set -- \"$c\"; if {test}; then PKG=\"$c\"; break; fi; done");
                    let _ = writeln!(s, "if [ -n \"$PKG\" ]; then {call} '{label}' {install}; else echo \"==> {label}: not found in repositories\"; SKIP=$((SKIP+1)); fi");
                } else {
                    let _ = writeln!(s, "{skip}{{ PKG=\"\"; for c in {words}; do set -- \"$c\"; if {test}; then PKG=\"$c\"; break; fi; done; if [ -n \"$PKG\" ]; then {call} '{label}' {install}; else echo \"==> {label}: not found in repositories\"; SKIP=$((SKIP+1)); fi; }}");
                }
            } else {
                let _ = writeln!(s, "{skip}{call} '{label}' {}", sh_install(m, i.choice.pkg(), opts.dry_run));
            }
        }
        s.push('\n');
    }
    s.push_str("echo\necho \"Done: $OK installed, $FAIL failed, $SKIP skipped.\"\n[ \"$FAIL\" -eq 0 ] || { printf 'Failed:%b\\n' \"$FAILED\"; exit 1; }\n");
    s
}

fn script_ps1(items: &[PlanItem], target: &Target, opts: &ScriptOpts) -> String {
    let inst = selected(items);
    let mut s = String::new();
    s.push_str("# Generated by Carryall. Review it, then run in PowerShell:  powershell -ExecutionPolicy Bypass -File install-apps.ps1\n");
    let _ = writeln!(s, "# Target: {}", comment_safe(&target.label));
    s.push_str(&script_notes(items, opts, "#"));
    s.push_str("$ErrorActionPreference = 'Stop'\n$ok = 0; $skip = 0; $fail = @()\n");
    s.push_str("# Runs one install step. A missing tool is skipped; a failing command (or a command that can't be found) counts as failed.\n");
    s.push_str("function Run($name, $tool, [scriptblock]$cmd) {\n");
    s.push_str("  if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { Write-Host \"==> $name (skipped: $tool is not installed)\"; $script:skip++; return }\n");
    s.push_str("  Write-Host \"==> $name\"\n  $global:LASTEXITCODE = $null\n  $good = $false\n");
    s.push_str("  try { & $cmd; $good = ($? -and ($null -eq $global:LASTEXITCODE -or $global:LASTEXITCODE -eq 0)) } catch { Write-Host $_.Exception.Message }\n");
    s.push_str("  if ($good) { $script:ok++ } else { $script:fail += $name }\n}\n\n");
    let mut buckets: Vec<String> = Vec::new();
    for m in &target.managers {
        let list: Vec<&Install> = inst.iter().filter(|i| &i.choice.manager == m).collect();
        if list.is_empty() {
            continue;
        }
        let _ = writeln!(s, "# ---- {}", apps::manager(m).map(|d| d.name).unwrap_or(m));
        for i in list {
            let pkg = i.choice.pkg();
            let label = comment_safe(&i.for_name);
            let dry = opts.dry_run;
            let (tool, cmd) = match m.as_str() {
                "winget" if dry => ("winget", format!("winget show --id {pkg} -e --accept-source-agreements | Out-Null")),
                "winget" => ("winget", format!("winget install --id {pkg} -e --silent --accept-package-agreements --accept-source-agreements")),
                "choco" if dry => ("choco", format!("choco install {pkg} --noop")),
                "choco" => ("choco", format!("choco install {pkg} -y")),
                "scoop" => {
                    if !dry
                        && let Some((bucket, _)) = pkg.split_once('/')
                        && !buckets.iter().any(|b| b == bucket)
                    {
                        buckets.push(bucket.to_string());
                        let _ = writeln!(
                            s,
                            "if (Get-Command scoop -ErrorAction SilentlyContinue) {{ $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'; try {{ scoop bucket add {bucket} 2>&1 | Out-Null }} catch {{}} finally {{ $ErrorActionPreference = $prev }} }}"
                        );
                    }
                    ("scoop", if dry { format!("scoop info {pkg} | Out-Null") } else { format!("scoop install {pkg}") })
                }
                _ => ("echo", format!("Write-Host 'unsupported manager {m}'")),
            };
            let _ = writeln!(s, "Run '{label}' '{tool}' {{ {cmd} }}");
        }
        s.push('\n');
    }
    s.push_str("Write-Host \"`nDone: $ok succeeded, $($fail.Count) failed, $skip skipped.\"\nif ($fail.Count) { Write-Host (\"Failed: \" + ($fail -join ', ')); exit 1 }\n");
    s
}

/// One line of the "apps on the old computer" list.
#[derive(Clone, Debug)]
pub struct Listed {
    pub name: String,
    pub version: String,
    pub source: String,
    pub id: String,
    /// Catalog category, or "Other" for apps the catalog doesn't know.
    pub category: String,
    /// A licence or sign-in the app needs again on a new computer.
    pub licence: Option<String>,
    /// Where the app keeps its settings on the old computer (to back that folder up by hand).
    pub settings: Option<String>,
}

/// `{config}/Code/User` as it would be written on the old computer's system.
fn settings_hint(e: &Entry, os: &str) -> Option<String> {
    let c = e.config.iter().find(|c| c.os == os)?;
    let win = os == "windows";
    let (base, rest) = c.path.split_once('/')?;
    let base = match (base, win) {
        ("{config}", true) | ("{data}", true) => "%APPDATA%",
        ("{config}", false) => "~/.config",
        ("{local}", true) => "%LOCALAPPDATA%",
        ("{local}", false) | ("{data}", false) => "~/.local/share",
        ("{home}", true) => "%USERPROFILE%",
        ("{home}", false) => "~",
        _ => return None,
    };
    let p = format!("{base}/{rest}");
    Some(if win { p.replace('/', "\\") } else { p })
}

/// The apps on the old computer, for people to read (not for installing). Everything Carryall
/// recognises, plus what the user chose to install; libraries, drivers and runtimes only with `all`.
/// One line per app: the same app seen by two package managers (the Windows app list and winget, or apt and
/// flatpak) is merged and shows every source.
pub fn listed_apps(inv: &Inventory, all: bool) -> Vec<Listed> {
    let cat = catalog::get();
    let norm = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect::<String>();
    // `winget export` only gives identifiers such as "Mozilla.Firefox", with no display name or version.
    let id_only = |a: &InstalledApp| a.source == "winget" && a.name == a.id;
    let mut out: Vec<Listed> = Vec::new();
    let mut sources: Vec<Vec<String>> = Vec::new();
    let mut named: Vec<bool> = Vec::new();
    let mut by_key: HashMap<String, usize> = HashMap::new();
    // Real names first, bare identifiers second, so an identifier can fold into the entry that has a real name.
    for a in inv.apps.iter().filter(|a| !id_only(a)).chain(inv.apps.iter().filter(|a| id_only(a))) {
        let entry = cat.lookup(a);
        if !all && entry.is_none() && !(a.manual && !is_probably_library(a)) {
            continue;
        }
        let key = entry.map(|e| format!("catalog:{}", e.id)).unwrap_or_else(|| format!("name:{}", norm(&a.name)));
        let mut idx = by_key.get(&key).copied();
        if idx.is_none() && id_only(a) {
            let product = norm(a.id.split_once('.').map(|(_, p)| p).unwrap_or(&a.id));
            if product.len() >= 3 {
                idx = out.iter().enumerate().position(|(i, l)| {
                    named[i] && {
                        let n = norm(&l.name);
                        n == product || (product.len() >= 4 && n.contains(&product))
                    }
                });
            }
        }
        match idx {
            Some(i) => {
                if !sources[i].contains(&a.source) {
                    sources[i].push(a.source.clone());
                }
                if out[i].version.is_empty() {
                    out[i].version = a.version.clone();
                }
            }
            None => {
                by_key.insert(key, out.len());
                sources.push(vec![a.source.clone()]);
                named.push(!id_only(a));
                out.push(Listed {
                    name: a.name.clone(),
                    // A web app has no version; its address (shortened for display) is what identifies it.
                    version: if a.source == "webapp" { shown_url(&a.id).unwrap_or_default() } else { a.version.clone() },
                    source: String::new(),
                    id: a.id.clone(),
                    category: if a.source == "webapp" { "Web apps".into() } else { entry.map(|e| e.cat.clone()).unwrap_or_else(|| "Other".into()) },
                    licence: entry.and_then(|e| e.licence.clone()),
                    settings: entry.and_then(|e| settings_hint(e, &inv.os)),
                });
            }
        }
    }
    for (l, s) in out.iter_mut().zip(sources) {
        l.source = s.join(", ");
    }
    out.sort_by_key(|l| (l.category == "Other", l.category.to_lowercase(), l.name.to_lowercase()));
    out
}

/// Days since 1970-01-01 to a calendar date (Howard Hinnant's algorithm), so no date crate is needed.
fn ymd(unix: u64) -> String {
    let z = (unix / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Plain text for a Markdown line: the names come from another computer, so strip anything that
/// could be formatting or markup.
/// A web app's address as it is shown in readable lists and reports: without a login name or password, query or
/// fragment (any of which can hold a secret token). The backup itself keeps the full address. None if what is left
/// is not a plain http(s) address that is safe inside a Markdown code span.
fn shown_url(u: &str) -> Option<String> {
    let (scheme, rest) = u.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let path = tail.split(['?', '#']).next().unwrap_or("");
    let shown = format!("{scheme}://{host}{path}");
    is_plain_url(&shown).then_some(shown)
}

/// An http(s) address that is safe to print inside a Markdown code span.
fn is_plain_url(u: &str) -> bool {
    (u.starts_with("https://") || u.starts_with("http://"))
        && u.len() <= 2048
        && u.chars().all(|c| c.is_ascii_alphanumeric() || "-._~:/?#@!$&()*+,;=%[]".contains(c))
}

fn md_clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() || "*`|<>[]\\_#".contains(c) { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect()
}

/// A readable record of the apps that were installed on the old computer. It is for reference:
/// nothing in it installs anything.
pub fn inventory_markdown(inv: &Inventory) -> String {
    let apps = listed_apps(inv, false);
    let hidden = listed_apps(inv, true).len().saturating_sub(apps.len());
    let host = md_clean(&inv.hostname);
    let system = md_clean(if inv.distro.is_empty() { &inv.os } else { &inv.distro });
    let mut s = String::new();
    let _ = writeln!(s, "# Apps on {}\n", if host.is_empty() { "the old computer".to_string() } else { host });
    let mut facts = vec![system];
    if inv.created_unix > 0 {
        facts.push(format!("listed {}", ymd(inv.created_unix)));
    }
    facts.push(format!("{} apps", apps.len()));
    let _ = writeln!(s, "{}\n", facts.join(" · "));
    let _ = writeln!(s, "> A record of what was installed on the old computer, for your reference. Licence keys and sign-ins cannot be read from an app, so where an app needs one this says so. Carryall never installs anything unless you ask it to: use the Apps page (or `carryall apps script`) if you want help installing these on another system.\n");
    let mut current = String::new();
    for l in &apps {
        if l.category != current {
            if !current.is_empty() {
                s.push('\n');
            }
            current = l.category.clone();
            let _ = writeln!(s, "## {}\n", md_clean(&current));
        }
        if l.category == "Web apps" {
            // Addresses keep their underscores and punctuation, so they go in a code span (shown_url checked them).
            let _ = if l.version.is_empty() { writeln!(s, "- {}", md_clean(&l.name)) } else { writeln!(s, "- {} · `{}`", md_clean(&l.name), l.version) };
            continue;
        }
        let ver = if l.version.is_empty() { String::new() } else { format!(" {}", md_clean(&l.version)) };
        let _ = writeln!(s, "- {}{} · {}", md_clean(&l.name), ver, md_clean(&l.source));
        if let Some(n) = &l.licence {
            let _ = writeln!(s, "  - Licence or sign-in: {}", md_clean(n));
        }
        if let Some(p) = &l.settings {
            // the catalog's own paths: letters, digits and a few separators, so safe in a code span
            let _ = writeln!(s, "  - Settings are kept in `{p}`. Carryall does not copy them unless you add that folder to a backup.");
        }
    }
    if hidden > 0 {
        let _ = writeln!(s, "\n---\n\n{hidden} more packages (libraries, drivers, runtimes and system components) were installed too. They are kept in the backup's app list.");
    }
    s
}

/// Human-readable migration report (Markdown).
pub fn report_markdown(inv: &Inventory, target: &Target, items: &[PlanItem]) -> String {
    let (same, alt, na, unk) = summary(items);
    let mut s = String::new();
    let _ = writeln!(s, "# App migration plan\n");
    let from = md_clean(if inv.distro.is_empty() { &inv.os } else { &inv.distro });
    let host = md_clean(&inv.hostname);
    let _ = writeln!(s, "From **{from}** ({host}) to **{}**\n", md_clean(&target.label));
    let _ = writeln!(s, "{same} available as-is, {alt} replaced by an alternative, {na} not available, {unk} not recognised.\n");
    for it in items {
        let mark = if it.include { "x" } else { " " };
        match (it.kind, it.chosen()) {
            (Kind::Same, Some(c)) => {
                let _ = writeln!(s, "- [{mark}] **{}**: `{}` via {}{}", it.name, c.pkg(), c.manager, if it.already_installed { " (already installed)" } else { "" });
            }
            (Kind::Alternative, Some(c)) => {
                let _ = writeln!(s, "- [{mark}] **{}** is not available. Alternative: **{}** (`{}` via {})", it.name, c.entry_name, c.pkg(), c.manager);
            }
            (Kind::Unavailable, _) => {
                let _ = writeln!(s, "- [ ] **{}**: no equivalent found.{}", it.name, it.note.as_ref().map(|n| format!(" {n}")).unwrap_or_default());
            }
            (Kind::Unknown, Some(c)) if c.guess => {
                let _ = writeln!(s, "- [{mark}] {}: not in the catalog. Possible same-name package `{}` via {} (a guess: it may be a different program){}", comment_safe(&it.name), c.pkg(), c.manager, match c.available { Some(true) => ", found in the repositories", Some(false) => ", not found", None => ", not checked" });
            }
            _ => {
                let _ = writeln!(s, "- [ ] {}: not in the catalog, install manually", comment_safe(&it.name));
            }
        }
        if let Some(n) = &it.licence {
            let _ = writeln!(s, "  - Licence or sign-in: {}", md_clean(n));
        }
    }
    let pv = privileges(items);
    if !pv.is_empty() {
        let _ = writeln!(s, "\n## What installing needs\n");
        for p in &pv {
            let _ = writeln!(s, "- {} package{} with {}: {}", p.count, if p.count == 1 { "" } else { "s" }, md_clean(apps::manager(&p.manager).map(|d| d.name).unwrap_or(&p.manager)), p.how);
        }
    }
    let web: Vec<&InstalledApp> = inv.apps.iter().filter(|a| a.source == "webapp").collect();
    if !web.is_empty() {
        let _ = writeln!(s, "\n## Web apps\n\nThese opened in a browser window of their own. They need no installing: open the address in any browser.\n");
        for a in web {
            let _ = match shown_url(&a.id) {
                Some(u) => writeln!(s, "- {} · `{}`", md_clean(&a.name), u),
                None => writeln!(s, "- {}", md_clean(&a.name)),
            };
        }
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn ubuntu_snap_transitional_candidates_are_not_apt_installs() {
        assert!(super::is_snap_wrapper("1:1snap1-0ubuntu5"), "Ubuntu 24.04 firefox");
        assert!(!super::is_snap_wrapper("2.63.1+24.04"), "snapd itself");
        assert!(!super::is_snap_wrapper("128.0-1~deb13u1"), "a real Debian package");
    }

    use super::*;

    fn inv(os: &str, apps: &[(&str, &str, &str)]) -> Inventory {
        Inventory {
            os: os.into(),
            apps: apps
                .iter()
                .map(|(n, i, s)| InstalledApp { name: n.to_string(), id: i.to_string(), version: String::new(), source: s.to_string(), manual: true })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn apps_the_catalog_does_not_know_get_same_name_guesses_that_are_never_ticked() {
        let linux = inv("linux", &[("htop", "htop", "apt"), ("Some Tool", "some-tool-git", "pacman"), ("Obscure Pro 2.1 (x64)", "x", "registry"), ("Weird Name!!", "x", "registry")]);
        let t = preset_target("dnf").unwrap();
        let items = build_plan(&linux, &t, None);
        let get = |n: &str| items.iter().find(|i| i.name == n).unwrap();
        let htop = get("htop");
        assert_eq!(htop.kind, Kind::Unknown);
        assert!(!htop.include, "a guess must never be ticked for the person");
        let c = htop.chosen().expect("a guess is offered");
        assert!(c.guess && c.manager == "dnf" && c.candidates.first().map(String::as_str) == Some("htop"));
        // flatpak ids cannot be guessed from a name, so no flatpak guess
        assert!(htop.choices.iter().all(|c| c.manager != "flatpak" && c.guess));
        // names from a Windows app list become package-style names
        assert_eq!(guess_names(&InstalledApp { name: "Obscure Pro 2.1 (x64)".into(), id: "x".into(), version: String::new(), source: "registry".into(), manual: true }), vec!["obscure-pro", "obscurepro"]);
        assert_eq!(guess_names(&InstalledApp { name: "x".into(), id: "Vendor.Product".into(), version: String::new(), source: "winget".into(), manual: true }), vec!["product"]);
        assert_eq!(guess_names(&InstalledApp { name: "ab".into(), id: "-rf".into(), version: String::new(), source: "apt".into(), manual: true }), Vec::<String>::new());
        assert!(get("Weird Name!!").choices.iter().all(|c| c.candidates.iter().all(|p| is_safe_pkg(p))));
        // after a repository check the found guess is selectable, still not ticked, and a missing one is not offered
        let mut items = items;
        let mut res = HashMap::new();
        res.insert(("dnf".to_string(), "htop".to_string()), true);
        res.insert(("dnf".to_string(), "some-tool-git".to_string()), false);
        apply_availability(&mut items, &res);
        let htop = items.iter().find(|i| i.name == "htop").unwrap();
        assert_eq!(htop.chosen().map(|c| c.available), Some(Some(true)));
        assert!(!htop.include);
        let st = items.iter().find(|i| i.name == "Some Tool").unwrap();
        assert!(st.chosen().is_none() || st.chosen().unwrap().available != Some(false));
        // ticking it adds a clearly worded line to the script, and the report says it is a guess
        items.iter_mut().find(|i| i.name == "htop").unwrap().include = true;
        let sh = script(&items, &t, &ScriptOpts::default());
        assert!(sh.contains("dnf install -y htop") && sh.contains("not checked to be the same program"), "{sh}");
        assert!(report_markdown(&linux, &t, &items).contains("a guess: it may be a different program"));
        // not ticked: not in the script
        items.iter_mut().for_each(|i| i.include = false);
        assert!(!script(&items, &t, &ScriptOpts::default()).contains("htop"));
    }

    #[test]
    fn scripts_say_what_runs_with_privileges_and_how_fresh_the_check_is() {
        let t = preset_target("apt").unwrap();
        let i = inv("windows", &[("Mozilla Firefox (x64 en-US)", "x", "registry"), ("VLC media player", "x", "registry"), ("Steam", "Valve.Steam", "winget")]);
        let mut items = build_plan(&i, &t, None);
        let pv = privileges(&items);
        assert!(!pv.is_empty() && pv.iter().all(|p| p.count >= 1));
        assert!(pv.iter().any(|p| p.manager == "apt" && p.admin), "{pv:?}");
        let s = script(&items, &t, &ScriptOpts::default());
        assert!(s.contains("runs package managers with YOUR privileges") && s.contains("through sudo"), "{s}");
        assert!(s.contains("Availability was NOT checked"), "an unchecked plan must say so: {s}");
        // 2024-01-02 03:04:05 UTC
        let checked = 1_704_164_645;
        for it in &mut items {
            for c in &mut it.choices {
                c.available = Some(true);
            }
        }
        let s = script(&items, &t, &ScriptOpts { checked_unix: Some(checked), ..Default::default() });
        assert!(s.contains("Availability was checked on 2024-01-02 03:04 UTC") && s.contains("were found in the repositories"), "{s}");
        // nothing selected: no notes about rights
        items.iter_mut().for_each(|i| i.include = false);
        assert!(privileges(&items).is_empty());
        assert!(!script(&items, &t, &ScriptOpts::default()).contains("YOUR privileges"));
        // Windows scripts carry the notes too, as PowerShell comments
        let w = preset_target("windows").unwrap();
        let wi = build_plan(&inv("linux", &[("firefox-esr", "firefox-esr", "apt")]), &w, None);
        let ps = script(&wi, &w, &ScriptOpts::default());
        assert!(ps.contains("# This script runs package managers with YOUR privileges") && ps.contains("UAC"), "{ps}");
    }

    #[test]
    fn the_readable_list_says_where_settings_live_and_what_needs_a_licence() {
        let win = inv("windows", &[("Visual Studio Code", "x", "registry"), ("Microsoft 365 - en-us", "O365", "registry"), ("7-Zip 23.01 (x64)", "7-Zip", "registry")]);
        let md = inventory_markdown(&win);
        assert!(md.contains("Settings are kept in `%APPDATA%\\Code\\User`"), "{md}");
        assert!(md.contains("Licence or sign-in: Needs a Microsoft 365 or Office licence"), "{md}");
        let lin = inv("linux", &[("code", "code", "pacman"), ("vlc", "vlc", "apt")]);
        let md = inventory_markdown(&lin);
        assert!(md.contains("`~/.config/Code/User`") && md.contains("`~/.config/vlc`"), "{md}");
        let listed = listed_apps(&win, false);
        assert!(listed.iter().any(|l| l.licence.is_some()) && listed.iter().any(|l| l.settings.is_some()));
        assert!(listed.iter().find(|l| l.name.starts_with("7-Zip")).is_some_and(|l| l.licence.is_none() && l.settings.is_none()));
    }

    fn windows_inv() -> Inventory {
        inv(
            "windows",
            &[
                ("Mozilla Firefox (x64 en-US)", "Mozilla Firefox 121 (x64 en-US)", "registry"),
                ("Microsoft 365 - en-us", "O365", "registry"),
                ("Notepad++ (64-bit x64)", "Notepad++", "registry"),
                ("VLC media player", "VLC media player", "registry"),
                ("Some Obscure Tool", "obscure", "registry"),
                ("Mozilla.Firefox", "Mozilla.Firefox", "winget"),
            ],
        )
    }

    #[test]
    fn omarchy_uses_the_aur_for_what_arch_does_not_ship() {
        let t = preset_target("omarchy").unwrap();
        assert_eq!(t.managers, vec!["pacman", "aur", "flatpak"]);
        let wanted = inv("windows", &[("Spotify", "Spotify.Spotify", "winget"), ("Discord", "Discord.Discord", "winget"), ("Mozilla Firefox", "Mozilla.Firefox", "winget")]);
        let items = build_plan(&wanted, &t, None);
        let find = |n: &str| items.iter().find(|i| i.name == n).unwrap_or_else(|| panic!("no item {n}"));
        // not in Arch's repositories: AUR first, Flatpak as the fallback
        let spotify = find("Spotify");
        assert_eq!(spotify.chosen().unwrap().manager, "aur");
        assert_eq!(spotify.chosen().unwrap().pkg(), "spotify");
        assert!(spotify.choices.iter().any(|c| c.manager == "flatpak"));
        // in Arch's repositories (extra): the official package, never the AUR
        assert_eq!(find("Discord").chosen().unwrap().manager, "pacman");
        assert_eq!(find("Discord").chosen().unwrap().pkg(), "discord");
        assert_eq!(find("Mozilla Firefox").chosen().unwrap().manager, "pacman");
        // plain Arch (no AUR in the preset) must not use it
        let arch = preset_target("pacman").unwrap();
        assert!(build_plan(&wanted, &arch, None).iter().all(|i| i.choices.iter().all(|c| c.manager != "aur")));

        let s = script(&items, &t, &ScriptOpts::default());
        assert!(s.contains("\"$AUR\" -S --needed --noconfirm spotify"), "{s}");
        assert!(!s.contains("$SUDO \"$AUR\"") && !s.contains("sudo yay"), "an AUR helper must never run through sudo:\n{s}");
        assert!(s.contains("cannot be built as root") && s.contains("SKIPAUR=1") && s.contains("[ \"${SKIPAUR:-0}\" = 1 ] || run"), "{s}");
        assert!(s.contains("yay -G"), "the script should say how to read a recipe first");
        let dry = script(&items, &t, &ScriptOpts { dry_run: true, refresh: true, ..Default::default() });
        assert!(dry.contains("\"$AUR\" -Si spotify") && !dry.contains("--noconfirm spotify"), "{dry}");
    }

    #[test]
    fn nix_scripts_work_with_any_channel_name_and_skip_when_there_is_none() {
        let t = preset_target("nix").unwrap();
        let items = build_plan(&windows_inv(), &t, None);
        let real = script(&items, &t, &ScriptOpts::default());
        assert!(real.contains("nix-env -f '<nixpkgs>' -iA firefox"), "{real}");
        assert!(!real.contains("nixpkgs.firefox"), "the channel must not be assumed to be called nixpkgs:\n{real}");
        assert!(real.contains("export NIXPKGS_ALLOW_UNFREE=1"), "proprietary apps need this to install with nix-env:\n{real}");
        assert!(real.contains("SKIPNIX=1") && real.contains("[ \"${SKIPNIX:-0}\" = 1 ] || run"), "{real}");
        let dry = script(&items, &t, &ScriptOpts { dry_run: true, refresh: true, ..Default::default() });
        assert!(dry.contains("-iA firefox --dry-run"), "{dry}");
    }

    #[test]
    fn web_apps_are_listed_with_their_address_and_never_planned() {
        let mut i = windows_inv();
        i.apps.push(InstalledApp { name: "HEY".into(), id: "https://me:hunter2@app.hey.com/my_inbox?token=SECRET#frag".into(), version: String::new(), source: "webapp".into(), manual: true });
        i.apps.push(InstalledApp { name: "Bad `name` [x](javascript:alert(1))".into(), id: "https://example.com/`evil`".into(), version: String::new(), source: "webapp".into(), manual: true });
        let md = inventory_markdown(&i);
        assert!(md.contains("## Web apps") && md.contains("- HEY · `https://app.hey.com/my_inbox`"), "{md}");
        assert!(!md.contains("SECRET") && !md.contains("hunter2") && !md.contains("frag"), "login names, tokens and fragments must not be shown:\n{md}");
        // the saved list keeps the real address
        assert!(i.apps.iter().any(|a| a.id.contains("token=SECRET")));
        assert!(!md.contains("`evil`") && !md.contains("](javascript"), "an address that is not plainly safe must not be written as a link:\n{md}");
        let t = preset_target("omarchy").unwrap();
        let items = build_plan(&i, &t, None);
        assert!(items.iter().all(|it| !it.installed_as.iter().any(|n| n == "HEY")), "a web app is not an installable program");
        let report = report_markdown(&i, &t, &items);
        assert!(report.contains("## Web apps") && report.contains("`https://app.hey.com/my_inbox`") && !report.contains("SECRET"), "{report}");
        assert_eq!(shown_url("http://localhost:8080?x=1").as_deref(), Some("http://localhost:8080"));
        assert_eq!(shown_url("javascript://x/%0aalert(1)"), None);
    }

    #[test]
    fn windows_to_fedora_uses_alternatives() {
        let t = preset_target("dnf").unwrap();
        let items = build_plan(&windows_inv(), &t, None);
        let find = |n: &str| items.iter().find(|i| i.name == n).unwrap_or_else(|| panic!("no item {n}"));

        let ff = find("Mozilla Firefox");
        assert_eq!(ff.kind, Kind::Same);
        assert_eq!(ff.installed_as.len(), 2, "registry and winget entries merge");
        assert_eq!(ff.chosen().unwrap().manager, "dnf");

        // Office does not exist on Linux: offered ONLYOFFICE (Flatpak) and LibreOffice (dnf)
        let office = find("Microsoft Office / 365");
        assert_eq!(office.kind, Kind::Alternative);
        let c = office.chosen().unwrap();
        assert!(c.is_alt);
        assert_eq!(c.entry_id, "onlyoffice");
        assert_eq!(c.manager, "flatpak");
        assert!(office.choices.iter().any(|c| c.entry_id == "libreoffice" && c.manager == "dnf"));

        assert_eq!(find("Notepad++").kind, Kind::Alternative);
        assert_eq!(items.last().unwrap().kind, Kind::Unknown);
    }

    #[test]
    fn linux_to_windows() {
        let l = inv("linux", &[("firefox", "firefox", "apt"), ("gimp", "gimp", "apt"), ("evolution", "evolution", "apt"), ("kate", "kate", "apt")]);
        let items = build_plan(&l, &preset_target("windows").unwrap(), None);
        let evo = items.iter().find(|i| i.name == "GNOME Evolution").unwrap();
        assert_eq!(evo.kind, Kind::Alternative);
        assert_eq!(evo.chosen().unwrap().entry_id, "thunderbird");
        assert_eq!(evo.chosen().unwrap().pkg(), "Mozilla.Thunderbird");
        assert_eq!(items.iter().find(|i| i.name == "GIMP").unwrap().chosen().unwrap().pkg(), "GIMP.GIMP.3");
    }

    #[test]
    fn already_installed_is_not_selected() {
        let t = preset_target("apt").unwrap();
        let local = inv("linux", &[("firefox", "firefox", "apt")]);
        let items = build_plan(&windows_inv(), &t, Some(&local));
        let ff = items.iter().find(|i| i.name == "Mozilla Firefox").unwrap();
        assert!(ff.already_installed && !ff.include);
    }

    #[test]
    fn availability_reranks_choices() {
        // On a distro without VLC in its repos the plan falls back to Flatpak.
        let mut items = build_plan(&inv("windows", &[("VLC media player", "x", "registry")]), &preset_target("dnf").unwrap(), None);
        assert_eq!(items[0].chosen().unwrap().manager, "dnf");
        let mut res = HashMap::new();
        res.insert(("dnf".to_string(), "vlc".to_string()), false);
        res.insert(("flatpak".to_string(), "org.videolan.VLC".to_string()), true);
        apply_availability(&mut items, &res);
        assert_eq!(items[0].kind, Kind::Same);
        assert_eq!(items[0].chosen().unwrap().manager, "flatpak");
    }

    #[test]
    fn scripts_are_well_formed_and_safe() {
        let evil = inv("windows", &[("Firefox'; rm -rf / #", "x", "registry"), ("Mozilla Firefox", "x2", "registry")]);
        for key in ["apt", "dnf", "pacman", "omarchy", "zypper", "apk", "xbps", "portage", "nix", "flatpak", "windows"] {
            let t = preset_target(key).unwrap();
            let items = build_plan(&windows_inv(), &t, None);
            for dry in [false, true] {
                let s = script(&items, &t, &ScriptOpts { dry_run: dry, refresh: true, ..Default::default() });
                assert!(!s.contains("rm -rf"), "{key}");
                assert!(s.lines().count() > 8, "{key} script too short:\n{s}");
            }
            let s = script(&build_plan(&evil, &t, None), &t, &ScriptOpts::default());
            assert!(!s.contains("rm -rf"), "inventory strings must never reach scripts ({key})");
        }
        let t = preset_target("apt").unwrap();
        let s = script(&build_plan(&windows_inv(), &t, None), &t, &ScriptOpts::default());
        assert!(s.contains("for c in firefox firefox-esr"), "multi-candidate packages are resolved at run time:\n{s}");
        assert!(s.contains("apt-get install -y"));
        // Arch only supports installing on an up-to-date system; a dry run must not change anything.
        let t = preset_target("pacman").unwrap();
        let items = build_plan(&windows_inv(), &t, None);
        let real = script(&items, &t, &ScriptOpts::default());
        assert!(real.contains("pacman -Syu --noconfirm") && !real.contains("pacman -Sy --noconfirm"), "{real}");
        let dry = script(&items, &t, &ScriptOpts { dry_run: true, refresh: true, ..Default::default() });
        assert!(!dry.contains("pacman -Sy"), "a dry run must not refresh or upgrade:\n{dry}");
        // RHEL clones need EPEL: enabled by a real run, only mentioned by a dry run
        let t = preset_target("dnf").unwrap();
        let items = build_plan(&windows_inv(), &t, None);
        let real = script(&items, &t, &ScriptOpts::default());
        assert!(real.contains("almalinux|rocky|centos|ol") && real.contains("dnf install -y epel-release") && real.contains("_codeready_builder"), "{real}");
        let dry = script(&items, &t, &ScriptOpts { dry_run: true, refresh: true, ..Default::default() });
        assert!(!dry.contains("dnf install -y epel-release"), "a dry run must not enable repositories");
        let w = preset_target("windows").unwrap();
        let ps = script(&build_plan(&inv("linux", &[("gimp", "gimp", "apt")]), &w, None), &w, &ScriptOpts::default());
        assert!(ps.contains("winget install --id GIMP.GIMP.3 -e --silent"));
        assert!(ps.contains("$ErrorActionPreference = 'Stop'") && ps.contains("is not installed"), "missing tools must be skipped, not counted as installed");
    }

    #[test]
    fn app_list_is_readable_and_safe() {
        let mut i = windows_inv();
        i.hostname = "DESKTOP-1".into();
        i.created_unix = 1_766_188_800; // 2025-12-20
        i.apps.push(InstalledApp { name: "Microsoft Visual C++ 2015-2022 Redistributable (x64)".into(), id: "x".into(), version: "14".into(), source: "registry".into(), manual: true });
        i.apps.push(InstalledApp { name: "Evil *[x](http://bad) `rm -rf /`\n# heading".into(), id: "e".into(), version: String::new(), source: "registry".into(), manual: true });
        let md = inventory_markdown(&i);
        assert!(md.starts_with("# Apps on DESKTOP-1"), "{md}");
        assert!(md.contains("listed 2025-12-20"), "{md}");
        assert!(md.contains("Mozilla Firefox"), "recognised apps are listed:\n{md}");
        assert!(!md.contains("Redistributable"), "libraries are summarised, not listed:\n{md}");
        assert!(md.contains("1 more packages"), "{md}");
        assert!(!md.contains("](") && !md.contains('`') || md.contains("`carryall apps script`"), "names must not become Markdown:\n{md}");
        assert!(!md.lines().any(|l| l.starts_with("# heading")), "a name must not start a heading:\n{md}");
        // The same app seen by the Windows app list and by winget is one line, not two.
        let mut dup = windows_inv();
        dup.apps.push(InstalledApp { name: "Mozilla.Firefox".into(), id: "Mozilla.Firefox".into(), version: String::new(), source: "winget".into(), manual: true });
        dup.apps.push(InstalledApp { name: "Some.UnknownTool".into(), id: "Some.UnknownTool".into(), version: String::new(), source: "winget".into(), manual: true });
        let md2 = inventory_markdown(&dup);
        assert_eq!(md2.lines().filter(|l| l.contains("Firefox")).count(), 1, "{md2}");
        assert!(md2.contains("registry, winget"), "{md2}");
        assert!(md2.contains("Some.UnknownTool"), "an app seen only by winget is still listed:\n{md2}");
        assert_eq!(ymd(0), "1970-01-01");
        assert_eq!(ymd(951_782_400), "2000-02-29");
        assert!(listed_apps(&i, true).len() > listed_apps(&i, false).len());
    }

    #[test]
    fn package_string_safety() {
        assert!(is_safe_pkg("org.mozilla.firefox"));
        assert!(is_safe_pkg("obsidian --classic"));
        assert!(is_safe_pkg("cask:visual-studio-code"));
        assert!(is_safe_pkg("extras/vlc"));
        assert!(!is_safe_pkg("vim; reboot"));
        assert!(!is_safe_pkg("a $(b)"));
        assert!(!is_safe_pkg("x --evil"));
        assert!(!is_safe_pkg("@splat"));
        assert!(!is_safe_pkg(""));
    }

    #[test]
    fn scripts_force_c_locale_keep_dry_run_read_only_and_handle_yum_and_scoop() {
        // Non-English Linux systems need LC_MESSAGES=C in generated scripts.
        let apt = preset_target("apt").unwrap();
        let items = build_plan(&windows_inv(), &apt, None);
        let sh = script(&items, &apt, &ScriptOpts::default());
        assert!(sh.contains("export LC_MESSAGES=C LANGUAGE=C"), "missing locale export:\n{sh}");
        assert!(sh.contains("1snap"), "apt multi-candidate check must ignore Ubuntu 1snap wrappers:\n{sh}");

        // Dry runs must not mutate repos or refresh indexes.
        for key in ["apt", "zypper", "apk", "xbps", "flatpak"] {
            let t = preset_target(key).unwrap();
            let items = build_plan(&windows_inv(), &t, None);
            let dry = script(&items, &t, &ScriptOpts { dry_run: true, refresh: true, ..Default::default() });
            assert!(!dry.contains("apt-get update"), "apt dry-run updated index:\n{dry}");
            assert!(!dry.contains("zypper --non-interactive refresh"), "zypper dry-run refreshed:\n{dry}");
            assert!(!dry.contains("apk update"), "apk dry-run updated:\n{dry}");
            assert!(!dry.contains("xbps-install -S\n"), "xbps dry-run synced:\n{dry}");
            assert!(!dry.contains("flatpak remote-add"), "flatpak dry-run modified remotes:\n{dry}");
        }

        // Skipped AUR/Snap/Nix steps increment SKIP so the summary is accurate.
        let om = preset_target("omarchy").unwrap();
        let om_items = build_plan(&inv("windows", &[("Spotify", "Spotify.Spotify", "winget")]), &om, None);
        let om_sh = script(&om_items, &om, &ScriptOpts::default());
        assert!(om_sh.contains("SKIP=$((SKIP+1))"), "skipped steps must increment SKIP:\n{om_sh}");

        // PowerShell scoop bucket add must be skipped in dry-run and guarded with try/catch otherwise.
        let scoop_target = parse_target("scoop").unwrap();
        let scoop_items = build_plan(&inv("linux", &[("firefox", "firefox", "apt")]), &scoop_target, None);
        let ps_dry = script(&scoop_items, &scoop_target, &ScriptOpts { dry_run: true, refresh: true, ..Default::default() });
        assert!(!ps_dry.contains("scoop bucket add"), "scoop dry-run mutated buckets:\n{ps_dry}");
        let ps_real = script(&scoop_items, &scoop_target, &ScriptOpts::default());
        assert!(ps_real.contains("try {") && ps_real.contains("scoop bucket add"), "scoop bucket add must be guarded against $ErrorActionPreference=Stop:\n{ps_real}");

        // yum target falls back to dnf packages and invokes yum, not hardcoded dnf.
        let yum = parse_target("yum").unwrap();
        let yum_items = build_plan(&windows_inv(), &yum, None);
        assert!(yum_items.iter().any(|i| i.kind == Kind::Same && i.chosen().is_some_and(|c| c.manager == "yum")), "yum should resolve dnf catalog packages");
        let yum_sh = script(&yum_items, &yum, &ScriptOpts::default());
        assert!(yum_sh.contains("yum install -y"), "yum script should call yum:\n{yum_sh}");
        assert!(!yum_sh.contains("dnf -q repoquery"), "yum script must not hardcode dnf:\n{yum_sh}");

        // report_markdown must sanitize untrusted distro & hostname.
        let mut hostile = windows_inv();
        hostile.hostname = "evil\x1b]0;pwn\x07`x`".into();
        hostile.distro = "Linux\n# Injected".into();
        let rep = report_markdown(&hostile, &apt, &items);
        assert!(!rep.contains('\x1b') && !rep.contains("# Injected"), "report_markdown did not sanitize header:\n{rep}");
    }

    #[test]
    fn parse_targets() {
        assert_eq!(parse_target("apt,flatpak").unwrap().managers, ["apt", "flatpak"]);
        assert_eq!(parse_target("windows").unwrap().os, Os::Windows);
        assert!(parse_target("nope").is_err());
    }
}
