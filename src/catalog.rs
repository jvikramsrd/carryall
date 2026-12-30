//! The built-in catalog: well-known apps, their package ids in every manager,
//! and alternatives to suggest when an app does not exist on the target platform.
//! The data lives in `data/catalog.json` and is compiled into the binary.

use crate::apps::InstalledApp;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum Pkg {
    One(String),
    Many(Vec<String>),
}

impl Pkg {
    /// Package names to try, best first.
    pub fn candidates(&self) -> Vec<String> {
        match self {
            Pkg::One(s) => vec![s.clone()],
            Pkg::Many(v) => v.clone(),
        }
    }
}

/// Where an app keeps its settings. `path` starts with `{config}` (%APPDATA% or ~/.config), `{local}`
/// (%LOCALAPPDATA% or ~/.local/share), `{data}` or `{home}`.
#[derive(Deserialize, Clone, Debug)]
pub struct ConfigDir {
    pub os: String,
    pub path: String,
    /// File and folder names inside it that are left out (caches, logs…).
    #[serde(default)]
    pub skip: Vec<String>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub cat: String,
    #[serde(rename = "match")]
    pub matches: Vec<String>,
    pub pkgs: BTreeMap<String, Pkg>,
    #[serde(default)]
    pub alt: Vec<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// What to do about the licence or sign-in after installing it elsewhere.
    #[serde(default)]
    pub licence: Option<String>,
    #[serde(default)]
    pub config: Vec<ConfigDir>,
}

#[derive(Deserialize)]
struct File {
    apps: Vec<Entry>,
}

pub struct Catalog {
    pub entries: Vec<Entry>,
    by_id: HashMap<String, usize>,
    /// (manager, lowercase package id) -> entry index
    by_pkg: HashMap<(String, String), usize>,
    /// winget id family ("python.python") -> entry index
    by_family: HashMap<String, usize>,
    /// Pre-tokenised keywords: (exact?, tokens, entry index)
    keywords: Vec<(bool, Vec<String>, usize)>,
}

const BUILT_IN: &str = include_str!("../data/catalog.json");
const USER_FILE: &str = "catalog.user.json";
const USER_MAX_BYTES: u64 = 1 << 20;

struct Loaded {
    catalog: Catalog,
    /// Problems found in the user's own catalog file (an entry that was skipped, and why).
    warnings: Vec<String>,
    file: Option<PathBuf>,
    user_entries: usize,
}

fn loaded() -> &'static Loaded {
    static C: OnceLock<Loaded> = OnceLock::new();
    C.get_or_init(|| {
        // Tests must not depend on whatever file happens to be in the developer's own config folder.
        let file = if cfg!(test) { None } else { crate::settings::Settings::dir().map(|d| d.join(USER_FILE)) };
        let mut user_text = None;
        let mut warnings = Vec::new();
        if let Some(f) = &file {
            match std::fs::metadata(f) {
                Ok(m) if m.len() > USER_MAX_BYTES => warnings.push(format!("{} is larger than 1 MB and was ignored.", f.display())),
                Ok(_) => match std::fs::read_to_string(f) {
                    Ok(t) => user_text = Some(t),
                    Err(e) => warnings.push(format!("Could not read {}: {e}", f.display())),
                },
                Err(_) => {}
            }
        }
        let (catalog, w, n) = Catalog::load_merged(BUILT_IN, user_text.as_deref());
        warnings.extend(w);
        Loaded { catalog, warnings, file: file.filter(|f| f.exists()), user_entries: n }
    })
}

pub fn get() -> &'static Catalog {
    &loaded().catalog
}

/// Problems with the user's own `catalog.user.json` (entries that were skipped), if any.
pub fn user_warnings() -> &'static [String] {
    &loaded().warnings
}

/// The user's own catalog file, if there is one, and how many apps it added or replaced.
pub fn user_catalog() -> Option<(&'static Path, usize)> {
    let l = loaded();
    l.file.as_deref().map(|f| (f, l.user_entries))
}

/// "Python.Python.3.13" -> "python.python"
fn family(id: &str) -> String {
    let mut parts: Vec<&str> = id.split('.').collect();
    while parts.len() > 2 && parts.last().is_some_and(|p| p.chars().all(|c| c.is_ascii_digit())) {
        parts.pop();
    }
    parts.join(".").to_lowercase()
}

fn is_version_token(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || c == '.')
}

const NOISE: &[&str] = &["x64", "x86", "amd64", "arm64", "64", "32", "bit", "64bit", "32bit", "en", "us", "en-us", "x86_64", "i386", "version", "edition"];

/// Lowercase word tokens. Keeps `+` and `.` inside words ("notepad++", "paint.net").
pub fn tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '+' || c == '.'))
        .map(|t| t.trim_matches('.').to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

pub(crate) fn exact_tokens(s: &str) -> Vec<String> {
    tokens(s).into_iter().filter(|t| !is_version_token(t) && !NOISE.contains(&t.as_str())).collect()
}

fn contains_seq(hay: &[String], needle: &[String]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

impl Catalog {
    /// The built-in catalog plus the user's own entries. A user entry with the id of a built-in one replaces it.
    /// An entry that fails validation is skipped and reported; one bad entry never spoils the others, and the
    /// user's file can never stop the built-in catalog from loading. Returns (catalog, warnings, entries used).
    pub fn load_merged(built_in: &str, user: Option<&str>) -> (Catalog, Vec<String>, usize) {
        let mut entries: Vec<Entry> = serde_json::from_str::<File>(built_in).expect("built-in catalog is valid").apps;
        let mut warnings = Vec::new();
        let mut used = 0;
        if let Some(text) = user {
            match serde_json::from_str::<serde_json::Value>(text) {
                Ok(v) => match v.get("apps").and_then(|a| a.as_array()) {
                    Some(list) => {
                        for (i, raw) in list.iter().enumerate() {
                            let label = raw.get("id").and_then(|x| x.as_str()).map(str::to_string).unwrap_or_else(|| format!("entry {}", i + 1));
                            let e: Entry = match serde_json::from_value(raw.clone()) {
                                Ok(e) => e,
                                Err(err) => {
                                    warnings.push(format!("{label}: skipped ({err})"));
                                    continue;
                                }
                            };
                            if let Err(why) = validate_user_entry(&e) {
                                warnings.push(format!("{label}: skipped ({why})"));
                                continue;
                            }
                            match entries.iter().position(|x| x.id == e.id) {
                                Some(p) => entries[p] = e,
                                None => entries.push(e),
                            }
                            used += 1;
                        }
                    }
                    None => warnings.push("The file needs an \"apps\" list, like the built-in catalog.".into()),
                },
                Err(err) => warnings.push(format!("The file is not valid JSON ({err}); it was ignored.")),
            }
        }
        // alternatives must point at apps that exist
        let ids: std::collections::HashSet<String> = entries.iter().map(|e| e.id.clone()).collect();
        for e in &mut entries {
            let before = e.alt.len();
            e.alt.retain(|a| ids.contains(a));
            if e.alt.len() != before {
                warnings.push(format!("{}: alternatives that are not in the catalog were dropped", e.id));
            }
        }
        (Catalog::index(entries), warnings, used)
    }

    fn index(entries: Vec<Entry>) -> Catalog {
        let mut c = Catalog { entries, by_id: HashMap::new(), by_pkg: HashMap::new(), by_family: HashMap::new(), keywords: Vec::new() };
        for (i, e) in c.entries.iter().enumerate() {
            c.by_id.insert(e.id.clone(), i);
            for (m, p) in &e.pkgs {
                for cand in p.candidates() {
                    let base = cand.split_whitespace().next().unwrap_or("").to_lowercase();
                    c.by_pkg.entry((m.clone(), base.clone())).or_insert(i);
                    // Scoop entries often include a bucket prefix ("extras/vscode"); index the bare name too.
                    if m == "scoop"
                        && let Some((_, bare)) = base.split_once('/')
                    {
                        c.by_pkg.entry((m.clone(), bare.to_string())).or_insert(i);
                    }
                    if m == "winget" {
                        c.by_family.entry(family(&base)).or_insert(i);
                    }
                }
            }
            for k in &e.matches {
                if let Some(rest) = k.strip_prefix('=') {
                    c.keywords.push((true, exact_tokens(rest), i));
                } else {
                    c.keywords.push((false, tokens(k), i));
                }
            }
        }
        c
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.by_id.get(id).map(|&i| &self.entries[i])
    }

    /// Which catalog entry does this installed app correspond to?
    pub fn lookup(&self, a: &InstalledApp) -> Option<&Entry> {
        let id = a.id.to_lowercase();
        let src = a.source.as_str();
        if src == "webapp" {
            return None; // an address, not a program
        }
        if let Some(&i) = self.by_pkg.get(&(src.to_string(), id.clone())) {
            return Some(&self.entries[i]);
        }
        if src == "winget"
            && let Some(&i) = self.by_family.get(&family(&id)) {
                return Some(&self.entries[i]);
            }
        // A distro may name a package like another manager's (e.g. "firefox" in apt and snap).
        if !matches!(src, "winget" | "registry" | "choco" | "scoop") {
            for m in ["apt", "dnf", "pacman", "aur", "zypper", "apk", "xbps", "nix", "snap", "flatpak"] {
                if let Some(&i) = self.by_pkg.get(&(m.to_string(), id.clone())) {
                    return Some(&self.entries[i]);
                }
            }
        }
        let loose = tokens(&a.name);
        let exact = exact_tokens(&a.name);
        for (is_exact, kw, i) in &self.keywords {
            let hit = if *is_exact { !kw.is_empty() && &exact == kw } else { contains_seq(&loose, kw) };
            if hit {
                return Some(&self.entries[*i]);
            }
        }
        None
    }
}

/// Rules for an entry from the user's own file. Package names end up in install scripts, so they get exactly the
/// checks the built-in ones get in the tests.
fn validate_user_entry(e: &Entry) -> Result<(), String> {
    let simple = |s: &str| !s.is_empty() && s.len() <= 60 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !simple(&e.id) {
        return Err("the id may only use lowercase letters, digits, - and _".into());
    }
    if e.name.trim().is_empty() || e.name.chars().count() > 80 || e.name.chars().any(char::is_control) {
        return Err("the name is empty, too long, or has control characters".into());
    }
    if e.cat.trim().is_empty() || e.cat.chars().count() > 40 || e.cat.chars().any(char::is_control) {
        return Err("the category is empty, too long, or has control characters".into());
    }
    if e.matches.is_empty() || e.matches.iter().any(|m| m.trim().is_empty() || m.chars().count() > 80 || m.chars().any(char::is_control)) {
        return Err("\"match\" needs at least one name to look for (each up to 80 characters)".into());
    }
    if e.pkgs.is_empty() && e.alt.is_empty() {
        return Err("it has neither packages nor alternatives".into());
    }
    for (m, p) in &e.pkgs {
        if crate::apps::manager(m).is_none() {
            return Err(format!("\"{m}\" is not a package manager Carryall knows"));
        }
        let cands = p.candidates();
        if cands.is_empty() || cands.len() > 6 {
            return Err(format!("{m}: give between 1 and 6 package names"));
        }
        if let Some(bad) = cands.iter().find(|c| !crate::plan::is_safe_pkg_for(m, c)) {
            return Err(format!("{m}: {bad:?} is not a safe package name"));
        }
    }
    for a in &e.alt {
        if !simple(a) {
            return Err("an alternative is not a valid id".into());
        }
    }
    for note in e.note.iter().chain(e.licence.iter()) {
        if note.chars().count() > 300 || note.chars().any(char::is_control) {
            return Err("a note is too long or has control characters".into());
        }
    }
    for c in &e.config {
        if !matches!(c.os.as_str(), "windows" | "linux") {
            return Err(format!("config: the os must be windows or linux, not {:?}", c.os));
        }
        if expand_config(&c.path).is_none() {
            return Err(format!("config: {:?} must start with {{config}}, {{local}}, {{data}} or {{home}} and contain no ..", c.path));
        }
        if c.skip.iter().any(|s| s.is_empty() || s.contains(['/', '\\'])) {
            return Err("config: names to skip are plain file or folder names".into());
        }
    }
    Ok(())
}

/// `{config}/Code/User` -> this computer's folder, or None for a path that is not allowed.
pub fn expand_config(path: &str) -> Option<PathBuf> {
    let mut parts = path.split('/');
    let base = match parts.next()? {
        "{config}" => dirs::config_dir()?,
        "{local}" => dirs::data_local_dir()?,
        "{data}" => dirs::data_dir()?,
        "{home}" => dirs::home_dir()?,
        _ => return None,
    };
    let mut p = base;
    let mut any = false;
    for seg in parts {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains(['\\', ':', '`']) || seg.chars().any(char::is_control) {
            return None;
        }
        p.push(seg);
        any = true;
    }
    any.then_some(p)
}

/// An app's settings folder that exists on this computer.
#[derive(Clone, Debug)]
pub struct SettingsFolder {
    pub app: String,
    /// "Settings - VS Code": becomes the name of the folder in the backup.
    pub label: String,
    pub path: PathBuf,
    pub skip: Vec<String>,
}

/// Settings folders of catalog apps that exist on this computer (offered, never added automatically).
pub fn settings_folders() -> Vec<SettingsFolder> {
    let os = if cfg!(windows) { "windows" } else { "linux" };
    let mut v = Vec::new();
    for e in &get().entries {
        for c in e.config.iter().filter(|c| c.os == os) {
            if let Some(p) = expand_config(&c.path)
                && p.is_dir()
            {
                v.push(SettingsFolder { app: e.name.clone(), label: format!("Settings - {}", e.name), path: p, skip: c.skip.clone() });
                break;
            }
        }
    }
    v.sort_by_key(|f| f.app.to_lowercase());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(name: &str, id: &str, src: &str) -> InstalledApp {
        InstalledApp { name: name.into(), id: id.into(), version: String::new(), source: src.into(), manual: true }
    }

    #[test]
    fn catalog_is_consistent() {
        let c = get();
        assert!(c.entries.len() > 80);
        let mut seen = std::collections::HashSet::new();
        for e in &c.entries {
            assert!(seen.insert(&e.id), "duplicate id {}", e.id);
            for alt in &e.alt {
                assert!(c.entry(alt).is_some(), "{} lists unknown alternative {}", e.id, alt);
            }
            for (m, p) in &e.pkgs {
                assert!(crate::apps::manager(m).is_some(), "{}: unknown manager {m}", e.id);
                for cand in p.candidates() {
                    assert!(crate::plan::is_safe_pkg(&cand), "{}: unsafe package string {cand:?}", e.id);
                }
            }
            // every entry must be reachable on at least one platform, or have alternatives
            assert!(!e.pkgs.is_empty() || !e.alt.is_empty(), "{} has neither packages nor alternatives", e.id);
            // the same rules the user's own entries have to meet
            validate_user_entry(e).unwrap_or_else(|why| panic!("built-in entry {} breaks the rules for entries: {why}", e.id));
        }
    }

    #[test]
    fn user_entries_are_added_replaced_and_checked() {
        let (base, _, _) = Catalog::load_merged(BUILT_IN, None);
        let user = r#"{"apps":[
          {"id":"myapp","name":"My App","cat":"Other","match":["my app"],"pkgs":{"apt":"myapp","dnf":["myapp","my-app"]}},
          {"id":"firefox","name":"Firefox (mine)","cat":"Browsers","match":["firefox"],"pkgs":{"apt":"firefox-esr"}},
          {"id":"evil","name":"Evil","cat":"x","match":["evil"],"pkgs":{"apt":"foo; rm -rf /"}},
          {"id":"Bad Id","name":"x","cat":"x","match":["x"],"pkgs":{"apt":"x"}},
          {"id":"nomanager","name":"x","cat":"x","match":["x"],"pkgs":{"tomato":"x"}},
          {"id":"flags","name":"x","cat":"x","match":["x"],"pkgs":{"apt":"--help"}},
          {"id":"outside","name":"x","cat":"x","match":["x"],"pkgs":{"apt":"x"},"config":[{"os":"linux","path":"/etc"}]},
          {"id":"escape","name":"x","cat":"x","match":["x"],"pkgs":{"apt":"x"},"config":[{"os":"linux","path":"{home}/../x"}]},
          {"id":"notes","name":"x","cat":"x","match":["x"],"pkgs":{"apt":"x"},"licence":"line\nbreak"},
          {"id":"empty","name":"x","cat":"x","match":[],"pkgs":{"apt":"x"}},
          {"id":"altonly","name":"Alt only","cat":"c","match":["altonly"],"pkgs":{"apt":"a"},"alt":["nonexistent","firefox"]},
          {"name":"no id"}
        ]}"#;
        let (c, warnings, used) = Catalog::load_merged(BUILT_IN, Some(user));
        assert_eq!(used, 3, "myapp, firefox and altonly are valid: {warnings:?}");
        assert_eq!(c.entries.len(), base.entries.len() + 2, "two new apps; Firefox is replaced, not duplicated");
        assert_eq!(warnings.len(), 10, "nine skipped entries and one dropped alternative: {warnings:#?}");
        for bad in ["evil", "Bad Id", "nomanager", "flags", "outside", "escape", "notes", "empty", "entry 12"] {
            assert!(warnings.iter().any(|w| w.starts_with(bad)), "no warning for {bad}: {warnings:?}");
            assert!(c.entry(bad).is_none(), "{bad} must not be in the catalog");
        }
        assert_eq!(c.entry("firefox").unwrap().name, "Firefox (mine)");
        assert_eq!(c.entry("altonly").unwrap().alt, vec!["firefox".to_string()]);
        // the added app is found by its package and by its name
        assert_eq!(c.lookup(&a("My App 2.0", "x", "registry")).unwrap().id, "myapp");
        assert_eq!(c.lookup(&a("my-app", "my-app", "dnf")).unwrap().id, "myapp");
        // garbage never takes the built-in catalog away
        for junk in ["", "not json", "[]", "{\"apps\": 5}", "{\"apps\": [5, null, \"x\"]}"] {
            let (c, w, n) = Catalog::load_merged(BUILT_IN, Some(junk));
            assert_eq!(c.entries.len(), base.entries.len(), "{junk:?}");
            assert!(n == 0 && !w.is_empty(), "{junk:?} should be reported");
        }
    }

    #[test]
    fn settings_folders_are_expanded_safely() {
        assert!(expand_config("{config}/Code/User").is_some_and(|p| p.ends_with("Code/User") || p.ends_with("Code\\User")));
        assert!(expand_config("{home}/.vim").is_some());
        for bad in ["/etc", "C:/Users", "{home}", "{home}/../x", "{home}/a/../b", "{config}//x", "{unknown}/x", "{config}/a\\b", "{config}/c:d", "{config}/a`b", "{config}/a\nb", ""] {
            assert!(expand_config(bad).is_none(), "{bad:?}");
        }
        assert!(get().entries.iter().filter(|e| !e.config.is_empty()).count() >= 10);
        assert!(get().entries.iter().filter(|e| e.licence.is_some()).count() >= 20);
    }

    #[test]
    fn matches_windows_display_names() {
        let c = get();
        assert_eq!(c.lookup(&a("Mozilla Firefox (x64 en-US)", "Mozilla Firefox 121.0 (x64 en-US)", "registry")).unwrap().id, "firefox");
        assert_eq!(c.lookup(&a("Microsoft 365 - en-us", "O365", "registry")).unwrap().id, "msoffice");
        assert_eq!(c.lookup(&a("7-Zip 23.01 (x64)", "7-Zip", "registry")).unwrap().id, "7zip");
        assert_eq!(c.lookup(&a("Notepad++ (64-bit x64)", "Notepad++", "registry")).unwrap().id, "notepadpp");
        assert_eq!(c.lookup(&a("Python 3.12.1 (64-bit)", "x", "registry")).unwrap().id, "python");
        assert_eq!(c.lookup(&a("Git", "Git_is1", "registry")).unwrap().id, "git");
        assert_eq!(c.lookup(&a("Visual Studio Code", "x", "registry")).unwrap().id, "vscode");
        // must not over-match
        assert!(c.lookup(&a("Git Extensions", "x", "registry")).is_none());
        assert!(c.lookup(&a("Microsoft Visual C++ Redistributable", "x", "registry")).is_none());
        assert!(c.lookup(&a("Dockerfile Helper", "x", "registry")).is_none());
    }

    #[test]
    fn matches_package_ids() {
        let c = get();
        assert_eq!(c.lookup(&a("Mozilla.Firefox", "Mozilla.Firefox", "winget")).unwrap().id, "firefox");
        assert_eq!(c.lookup(&a("Python.Python.3.11", "Python.Python.3.11", "winget")).unwrap().id, "python");
        assert_eq!(c.lookup(&a("firefox-esr", "firefox-esr", "apt")).unwrap().id, "firefox");
        assert_eq!(c.lookup(&a("MozillaFirefox", "MozillaFirefox", "zypper")).unwrap().id, "firefox");
        assert_eq!(c.lookup(&a("Steam", "com.valvesoftware.Steam", "flatpak")).unwrap().id, "steam");
        assert_eq!(c.lookup(&a("wireshark-qt", "wireshark-qt", "pacman")).unwrap().id, "wireshark");
        assert_eq!(c.lookup(&a("vim-enhanced", "vim-enhanced", "dnf")).unwrap().id, "vim");
        assert_eq!(c.lookup(&a("visual-studio-code", "cask:visual-studio-code", "brew")).unwrap().id, "vscode");
        assert_eq!(c.lookup(&a("vscode", "extras/vscode", "scoop")).unwrap().id, "vscode");
        assert_eq!(c.lookup(&a("vscode", "vscode", "scoop")).unwrap().id, "vscode");
        assert!(c.lookup(&a("libfoo-dev", "libfoo-dev", "apt")).is_none());
    }
}
