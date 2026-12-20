//! The built-in catalog: well-known apps, their package ids in every manager,
//! and alternatives to suggest when an app does not exist on the target platform.
//! The data lives in `data/catalog.json` and is compiled into the binary.

use crate::apps::InstalledApp;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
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

pub fn get() -> &'static Catalog {
    static C: OnceLock<Catalog> = OnceLock::new();
    C.get_or_init(|| Catalog::load(include_str!("../data/catalog.json")).expect("built-in catalog is valid"))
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

fn exact_tokens(s: &str) -> Vec<String> {
    tokens(s).into_iter().filter(|t| !is_version_token(t) && !NOISE.contains(&t.as_str())).collect()
}

fn contains_seq(hay: &[String], needle: &[String]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

impl Catalog {
    pub fn load(json: &str) -> Result<Catalog, serde_json::Error> {
        let f: File = serde_json::from_str(json)?;
        let mut c = Catalog { entries: f.apps, by_id: HashMap::new(), by_pkg: HashMap::new(), by_family: HashMap::new(), keywords: Vec::new() };
        for (i, e) in c.entries.iter().enumerate() {
            c.by_id.insert(e.id.clone(), i);
            for (m, p) in &e.pkgs {
                for cand in p.candidates() {
                    let base = cand.split_whitespace().next().unwrap_or("").to_lowercase();
                    c.by_pkg.entry((m.clone(), base.clone())).or_insert(i);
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
        Ok(c)
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.by_id.get(id).map(|&i| &self.entries[i])
    }

    /// Which catalog entry does this installed app correspond to?
    pub fn lookup(&self, a: &InstalledApp) -> Option<&Entry> {
        let id = a.id.to_lowercase();
        let src = a.source.as_str();
        if let Some(&i) = self.by_pkg.get(&(src.to_string(), id.clone())) {
            return Some(&self.entries[i]);
        }
        if src == "winget" {
            if let Some(&i) = self.by_family.get(&family(&id)) {
                return Some(&self.entries[i]);
            }
        }
        // A distro may name a package like another manager's (e.g. "firefox" in apt and snap).
        if !matches!(src, "winget" | "registry" | "choco" | "scoop") {
            for m in ["apt", "dnf", "pacman", "zypper", "apk", "xbps", "nix", "snap", "flatpak"] {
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
        }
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
        assert!(c.lookup(&a("libfoo-dev", "libfoo-dev", "apt")).is_none());
    }
}
