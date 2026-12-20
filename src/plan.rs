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
    let managers = apps::detect_managers();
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
            let p = e.pkgs.get(m)?;
            Some(Choice {
                manager: m.clone(),
                candidates: p.candidates(),
                entry_id: e.id.clone(),
                entry_name: e.name.clone(),
                is_alt,
                available: None,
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
                    });
                }
            },
            None => {
                if a.manual && !is_probably_library(a) {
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
        items.push(PlanItem {
            installed_as: vec![a.name.clone()],
            entry_id: None,
            name: a.name.clone(),
            category: "Not in catalog".into(),
            kind: Kind::Unknown,
            choices: Vec::new(),
            selected: None,
            include: false,
            already_installed: false,
            note: None,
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

fn items_has(by_entry: &HashMap<String, usize>, id: &str) -> bool {
    by_entry.contains_key(id)
}

fn is_probably_library(a: &InstalledApp) -> bool {
    let n = a.name.to_lowercase();
    const PREFIX: &[&str] = &["lib", "linux-", "python3-", "fonts-", "gir1.2-", "microsoft visual c++", "microsoft .net", "microsoft windows", "windows ", "vs_", "msvc", "intel(r)", "nvidia ", "realtek", "amd chipset"];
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
    shell::run(program, args, std::time::Duration::from_secs(secs)).map(|o| o.stdout)
}

fn found(program: &str, args: &[&str], secs: u64) -> Option<bool> {
    shell::run(program, args, std::time::Duration::from_secs(secs)).map(|o| o.ok)
}

pub fn base_name(pkg: &str) -> &str {
    pkg.split_whitespace().next().unwrap_or(pkg)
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
                    } else if let (Some(c), Some(v)) = (cur, l.trim().strip_prefix("Candidate:")) {
                        if v.trim() != "(none)" {
                            ok.insert(c);
                        }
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
                        if let Some(t) = any_out("zypper", &args, 60) {
                            if t.lines().filter(|l| l.contains('|')).filter_map(|l| l.split('|').nth(1)).any(|c| !c.trim().is_empty() && c.trim() != "Name") {
                                res.insert(n.to_string(), true);
                            }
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
            for n in &names {
                if let Some(f) = found("nix-env", &["-qaA", &format!("nixpkgs.{n}")], 180) {
                    res.insert(n.to_string(), f);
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
            if verdicts.iter().any(|v| *v == Some(true)) {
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
        it.include = it.selected.is_some() && !it.already_installed;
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
}

impl Default for ScriptOpts {
    fn default() -> Self {
        ScriptOpts { dry_run: false, refresh: true }
    }
}

/// Package ids are interpolated into shell commands, so only a strict alphabet is allowed.
pub fn is_safe_pkg(p: &str) -> bool {
    let mut parts = p.split(' ');
    let name = parts.next().unwrap_or("");
    let flag_ok = parts.all(|f| f == "--classic");
    !name.is_empty() && flag_ok && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | ':' | '@' | '/' | '-'))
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
            if !c.candidates.iter().all(|p| is_safe_pkg(p)) || !seen.insert((c.manager.clone(), c.pkg().to_string())) {
                return None;
            }
            Some(Install { choice: c, for_name: if c.is_alt { format!("{} (instead of {})", c.entry_name, i.name) } else { c.entry_name.clone() } })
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
        "zypper" => if dry { format!("zypper --non-interactive install --dry-run {name}") } else { format!("$SUDO zypper --non-interactive install --auto-agree-with-licenses {name}") },
        "apk" => if dry { format!("apk add --simulate {name}") } else { format!("$SUDO apk add {name}") },
        "xbps" => if dry { format!("xbps-install -Sn {name}") } else { format!("$SUDO xbps-install -Sy {name}") },
        "portage" => if dry { format!("emerge -p --noreplace {name}") } else { format!("$SUDO emerge --noreplace {name}") },
        "nix" => if dry { format!("nix-env -iA nixpkgs.{name} --dry-run") } else { format!("nix-env -iA nixpkgs.{name}") },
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
    Some(match manager {
        "apt" => "$SUDO apt-get update",
        // Arch does not support installing after only refreshing the package database (a partial
        // upgrade can break the system), so the supported refresh is a full update. A dry run must
        // not change anything, so it skips the refresh and uses the database as it is.
        "pacman" if dry_run => return None,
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
        "apt" => "apt-cache policy \"$1\" 2>/dev/null | grep -q 'Candidate: [^(]'",
        "dnf" | "yum" => "dnf -q repoquery \"$1\" 2>/dev/null | grep -q .",
        "pacman" => "pacman -Si \"$1\" >/dev/null 2>&1",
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
    s.push_str("set -u\nSUDO=\"\"\nif [ \"$(id -u)\" -ne 0 ]; then\n  if command -v sudo >/dev/null 2>&1; then SUDO=\"sudo\"; elif command -v doas >/dev/null 2>&1; then SUDO=\"doas\"; fi\nfi\n");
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
    let native = target.managers.iter().find(|m| !matches!(m.as_str(), "flatpak" | "snap" | "brew")).cloned().unwrap_or_default();

    for m in managers {
        let list: Vec<&Install> = inst.iter().filter(|i| &i.choice.manager == m).collect();
        let label = apps::manager(m).map(|d| d.name).unwrap_or(m);
        let _ = writeln!(s, "# ---- {} ({} package{})", comment_safe(label), list.len(), if list.len() == 1 { "" } else { "s" });
        match m.as_str() {
            "flatpak" => {
                let boot = match native.as_str() {
                    "apt" => "$SUDO apt-get install -y flatpak",
                    "dnf" | "yum" => "$SUDO dnf install -y flatpak",
                    "pacman" => "$SUDO pacman -S --needed --noconfirm flatpak",
                    "zypper" => "$SUDO zypper --non-interactive install flatpak",
                    "apk" => "$SUDO apk add flatpak",
                    "xbps" => "$SUDO xbps-install -Sy flatpak",
                    _ => "echo 'Install flatpak with your package manager first'",
                };
                if opts.dry_run {
                    s.push_str("command -v flatpak >/dev/null 2>&1 || { echo 'flatpak is not installed'; }\n");
                } else {
                    let _ = writeln!(s, "command -v flatpak >/dev/null 2>&1 || {boot}");
                }
                if opts.dry_run {
                    s.push_str("command -v flatpak >/dev/null 2>&1 && flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo\n");
                } else {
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
                    s.push_str("    if ! rpm -q epel-release >/dev/null 2>&1; then echo '==> Enabling the EPEL repository'; $SUDO dnf install -y epel-release; command -v crb >/dev/null 2>&1 && $SUDO crb enable; fi;;\n");
                }
                s.push_str("esac\n");
            }
            "snap" => s.push_str("command -v snap >/dev/null 2>&1 || { echo 'snapd is not installed; skipping Snap packages'; SKIPSNAP=1; }\n"),
            "brew" => s.push_str("command -v brew >/dev/null 2>&1 || { echo 'Homebrew is not installed; skipping'; SKIPBREW=1; }\n"),
            _ => {
                if opts.refresh {
                    if let Some(r) = sh_refresh(m, opts.dry_run) {
                        let _ = writeln!(s, "{r}");
                    }
                }
            }
        }
        for i in list {
            let cands = &i.choice.candidates;
            let label = comment_safe(&i.for_name);
            let call = if opts.dry_run && matches!(m.as_str(), "dnf" | "yum") { "dry_dnf" } else { "run" };
            let skip = match m.as_str() {
                "snap" => "[ \"${SKIPSNAP:-0}\" = 1 ] || ",
                "brew" => "[ \"${SKIPBREW:-0}\" = 1 ] || ",
                _ => "",
            };
            if cands.len() > 1 && sh_exists(m).is_some() {
                // Several possible package names (distros differ): pick the first the repo knows.
                let test = sh_exists(m).unwrap_or("false");
                let words = cands.join(" ");
                let _ = writeln!(s, "PKG=\"\"; for c in {words}; do set -- \"$c\"; if {test}; then PKG=\"$c\"; break; fi; done");
                let _ = writeln!(s, "if [ -n \"$PKG\" ]; then {call} '{label}' {}; else echo \"==> {label}: not found in repositories\"; SKIP=$((SKIP+1)); fi", sh_install(m, "$PKG", opts.dry_run));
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
                    if let Some((bucket, _)) = pkg.split_once('/') {
                        if !buckets.iter().any(|b| b == bucket) {
                            buckets.push(bucket.to_string());
                            let _ = writeln!(s, "if (Get-Command scoop -ErrorAction SilentlyContinue) {{ scoop bucket add {bucket} 2>&1 | Out-Null }}");
                        }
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
                    version: a.version.clone(),
                    source: String::new(),
                    id: a.id.clone(),
                    category: entry.map(|e| e.cat.clone()).unwrap_or_else(|| "Other".into()),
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
    let _ = writeln!(s, "> A record of what was installed on the old computer, for your reference. Carryall never installs anything unless you ask it to: use the Apps page (or `carryall apps script`) if you want help installing these on another system.\n");
    let mut current = String::new();
    for l in &apps {
        if l.category != current {
            if !current.is_empty() {
                s.push('\n');
            }
            current = l.category.clone();
            let _ = writeln!(s, "## {}\n", md_clean(&current));
        }
        let ver = if l.version.is_empty() { String::new() } else { format!(" {}", md_clean(&l.version)) };
        let _ = writeln!(s, "- {}{} · {}", md_clean(&l.name), ver, md_clean(&l.source));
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
    let _ = writeln!(s, "From **{}** ({}) to **{}**\n", if inv.distro.is_empty() { &inv.os } else { &inv.distro }, inv.hostname, target.label);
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
            _ => {
                let _ = writeln!(s, "- [ ] {}: not in the catalog, install manually", comment_safe(&it.name));
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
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
        for key in ["apt", "dnf", "pacman", "zypper", "apk", "xbps", "portage", "nix", "flatpak", "windows"] {
            let t = preset_target(key).unwrap();
            let items = build_plan(&windows_inv(), &t, None);
            for dry in [false, true] {
                let s = script(&items, &t, &ScriptOpts { dry_run: dry, refresh: true });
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
        let dry = script(&items, &t, &ScriptOpts { dry_run: true, refresh: true });
        assert!(!dry.contains("pacman -Sy"), "a dry run must not refresh or upgrade:\n{dry}");
        // RHEL clones need EPEL: enabled by a real run, only mentioned by a dry run
        let t = preset_target("dnf").unwrap();
        let items = build_plan(&windows_inv(), &t, None);
        let real = script(&items, &t, &ScriptOpts::default());
        assert!(real.contains("almalinux|rocky|centos|ol") && real.contains("dnf install -y epel-release"), "{real}");
        let dry = script(&items, &t, &ScriptOpts { dry_run: true, refresh: true });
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
        assert!(!is_safe_pkg(""));
    }

    #[test]
    fn parse_targets() {
        assert_eq!(parse_target("apt,flatpak").unwrap().managers, ["apt", "flatpak"]);
        assert_eq!(parse_target("windows").unwrap().os, Os::Windows);
        assert!(parse_target("nope").is_err());
    }
}
