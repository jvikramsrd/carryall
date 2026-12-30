//! Inventory of installed applications, across every package manager we know.
//!
//! Each scanner returns the packages the *user* chose to install where the
//! manager records that (apt-mark, dnf userinstalled, pacman -Qe, apk world…),
//! so the list is apps, not thousands of dependencies.

use crate::shell;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
    Other,
}

pub fn this_os() -> Os {
    match std::env::consts::OS {
        "windows" => Os::Windows,
        "linux" => Os::Linux,
        _ => Os::Other,
    }
}

pub struct ManagerDef {
    pub key: &'static str,
    pub name: &'static str,
    pub os: Os,
    /// Program used to detect and drive it.
    pub bin: &'static str,
    pub probe: &'static [&'static str],
}

pub const MANAGERS: &[ManagerDef] = &[
    ManagerDef { key: "winget", name: "winget", os: Os::Windows, bin: "winget", probe: &["--version"] },
    ManagerDef { key: "choco", name: "Chocolatey", os: Os::Windows, bin: "choco", probe: &["--version"] },
    ManagerDef { key: "scoop", name: "Scoop", os: Os::Windows, bin: "scoop", probe: &["--version"] },
    ManagerDef { key: "apt", name: "APT (Debian, Ubuntu, Mint…)", os: Os::Linux, bin: "apt-get", probe: &["--version"] },
    ManagerDef { key: "dnf", name: "DNF (Fedora, RHEL, Alma, Rocky)", os: Os::Linux, bin: "dnf", probe: &["--version"] },
    ManagerDef { key: "yum", name: "YUM (older RHEL/CentOS)", os: Os::Linux, bin: "yum", probe: &["--version"] },
    ManagerDef { key: "pacman", name: "pacman (Arch, Manjaro, EndeavourOS)", os: Os::Linux, bin: "pacman", probe: &["--version"] },
    ManagerDef { key: "aur", name: "AUR (Arch User Repository, via yay or paru)", os: Os::Linux, bin: "pacman", probe: &["--version"] },
    ManagerDef { key: "zypper", name: "zypper (openSUSE, SLE)", os: Os::Linux, bin: "zypper", probe: &["--version"] },
    ManagerDef { key: "apk", name: "apk (Alpine, postmarketOS)", os: Os::Linux, bin: "apk", probe: &["--version"] },
    ManagerDef { key: "xbps", name: "XBPS (Void)", os: Os::Linux, bin: "xbps-install", probe: &["--version"] },
    ManagerDef { key: "portage", name: "Portage (Gentoo)", os: Os::Linux, bin: "emerge", probe: &["--version"] },
    ManagerDef { key: "nix", name: "Nix", os: Os::Linux, bin: "nix-env", probe: &["--version"] },
    ManagerDef { key: "flatpak", name: "Flatpak", os: Os::Linux, bin: "flatpak", probe: &["--version"] },
    ManagerDef { key: "snap", name: "Snap", os: Os::Linux, bin: "snap", probe: &["--version"] },
    ManagerDef { key: "brew", name: "Homebrew", os: Os::Other, bin: "brew", probe: &["--version"] },
];

pub fn manager(key: &str) -> Option<&'static ManagerDef> {
    MANAGERS.iter().find(|m| m.key == key)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct InstalledApp {
    pub name: String,
    pub id: String,
    pub version: String,
    /// Manager key ("winget", "apt", "registry"…).
    pub source: String,
    /// Chosen by the user (vs pulled in as a dependency). Unknown counts as true.
    pub manual: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Inventory {
    pub version: u32,
    pub created_unix: u64,
    pub os: String,
    pub distro: String,
    pub distro_id: String,
    pub hostname: String,
    pub wsl: bool,
    pub managers: Vec<String>,
    pub apps: Vec<InstalledApp>,
}

fn app(name: &str, id: &str, version: &str, source: &str, manual: bool) -> InstalledApp {
    InstalledApp { name: name.into(), id: id.into(), version: version.trim().into(), source: source.into(), manual }
}

// ---------------------------------------------------------------------------
// Environment
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Distro {
    pub id: String,
    pub id_like: Vec<String>,
    pub name: String,
}

pub fn parse_os_release(text: &str) -> Distro {
    let mut d = Distro::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim().trim_matches('"').trim_matches('\'').to_string();
        match k {
            "ID" => d.id = v.to_lowercase(),
            "ID_LIKE" => d.id_like = v.split_whitespace().map(|s| s.to_lowercase()).collect(),
            "PRETTY_NAME" => d.name = v,
            _ => {}
        }
    }
    d
}

pub fn distro() -> Distro {
    if this_os() == Os::Windows {
        return Distro { id: "windows".into(), id_like: vec![], name: "Windows".into() };
    }
    let mut d = fs::read_to_string("/etc/os-release").or_else(|_| fs::read_to_string("/usr/lib/os-release")).map(|t| parse_os_release(&t)).unwrap_or_default();
    // Omarchy is Arch Linux with a Hyprland desktop on top and keeps Arch's os-release, so recognise it by its own folder.
    if std::path::Path::new("/usr/share/omarchy").is_dir() && !d.name.to_lowercase().contains("omarchy") {
        d.name = if d.name.is_empty() { "Omarchy".into() } else { format!("{} (Omarchy)", d.name) };
    }
    d
}

/// The system is one read-only image (Fedora Silverblue, Kinoite, Bazzite…): apps come from Flatpak, and packages
/// are layered with rpm-ostree.
pub fn image_based() -> bool {
    std::path::Path::new("/run/ostree-booted").exists()
}

pub fn in_wsl() -> bool {
    fs::read_to_string("/proc/version").map(|v| v.to_lowercase().contains("microsoft")).unwrap_or(false)
}

/// Managers present on this machine, in the order they should be preferred.
pub fn detect_managers() -> Vec<String> {
    let os = this_os();
    let mut found: Vec<String> = MANAGERS
        .iter()
        .filter(|m| m.os == os || m.os == Os::Other)
        .filter(|m| shell::exists(m.bin, m.probe))
        .map(|m| m.key.to_string())
        .collect();
    // Prefer the distro's native manager, then the universal ones.
    let rank = |k: &str| match k {
        "flatpak" => 90,
        "snap" => 91,
        "brew" => 95,
        "yum" => 20,
        _ => 10,
    };
    found.sort_by_key(|k| rank(k));
    // Fedora Silverblue, Kinoite, Bazzite and the like have a dnf command that cannot install onto the read-only system
    if image_based() {
        found.retain(|k| k != "dnf" && k != "yum");
    }
    // yum is usually a dnf alias; keep only one.
    if found.iter().any(|k| k == "dnf") {
        found.retain(|k| k != "yum");
    }
    found
}

// ---------------------------------------------------------------------------
// Parsers (pure functions, unit-tested against real output formats)
// ---------------------------------------------------------------------------

/// `name<TAB>version` lines.
pub fn parse_tsv(text: &str, source: &str, manual: bool) -> Vec<InstalledApp> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.splitn(2, '\t');
            let n = it.next()?.trim();
            if n.is_empty() {
                return None;
            }
            Some(app(n, n, it.next().unwrap_or(""), source, manual))
        })
        .collect()
}

/// `name` per line (apt-mark showmanual, pacman -Qeq, world files…).
pub fn parse_names(text: &str, source: &str) -> Vec<InstalledApp> {
    text.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| app(l, l, "", source, true))
        .collect()
}

/// `pacman -Qen` → "name version".
pub fn parse_pacman(text: &str) -> Vec<InstalledApp> {
    parse_pacman_as(text, "pacman")
}

/// The same output for packages that did not come from the official repositories (`pacman -Qem`: the AUR,
/// or anything built locally with makepkg).
pub fn parse_pacman_as(text: &str, source: &str) -> Vec<InstalledApp> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let n = it.next()?;
            Some(app(n, n, it.next().unwrap_or(""), source, true))
        })
        .collect()
}

/// The AUR helper installed on this machine, if any. Installing from the AUR needs one.
pub fn aur_helper() -> Option<&'static str> {
    ["yay", "paru"].into_iter().find(|b| shell::exists(b, &["--version"]))
}

/// Web apps: user-level launchers that open one web address in a browser window of its own. Omarchy creates them
/// with `omarchy-launch-webapp "<address>"`; Chromium-based browsers use `--app=<address>`. They are not
/// packages, so no package manager lists them.
pub fn parse_webapp_desktop(text: &str) -> Option<InstalledApp> {
    let (mut name, mut exec, mut hidden, mut in_entry) = (None::<String>, None::<String>, false, false);
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_entry = l == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(v) = l.strip_prefix("Name=") {
            name.get_or_insert_with(|| v.trim().to_string());
        } else if let Some(v) = l.strip_prefix("Exec=") {
            exec.get_or_insert_with(|| v.to_string());
        } else if l == "Hidden=true" || l == "NoDisplay=true" {
            hidden = true;
        }
    }
    let exec = exec?;
    if hidden || !(exec.contains("omarchy-launch-webapp") || exec.contains("--app=")) {
        return None;
    }
    let start = ["https://", "http://"].iter().filter_map(|p| exec.find(p)).min()?;
    let rest = &exec[start..];
    let end = rest.find(|c: char| c.is_whitespace() || c == '"' || c == '\'').unwrap_or(rest.len());
    let url = rest[..end].replace("%%", "%");
    if url.len() > 2048 || url.chars().any(|c| c.is_control()) || url.split_once("://").is_none_or(|(_, h)| h.is_empty()) {
        return None;
    }
    let name: String = name.filter(|n| !n.is_empty()).unwrap_or_else(|| url.clone()).replace("\\s", " ").chars().filter(|c| !c.is_control()).take(100).collect();
    Some(app(&name, &url, "", "webapp", true))
}

/// Web-app launchers in the user's applications folder.
fn scan_webapps() -> Vec<InstalledApp> {
    let mut out: Vec<InstalledApp> = Vec::new();
    let Some(dir) = dirs::data_dir().map(|d| d.join("applications")) else { return out };
    let Ok(rd) = fs::read_dir(dir) else { return out };
    for e in rd.flatten().take(5000) {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "desktop") || e.metadata().map(|m| !m.is_file() || m.len() > 64 * 1024).unwrap_or(true) {
            continue;
        }
        if let Some(a) = fs::read_to_string(&path).ok().and_then(|t| parse_webapp_desktop(&t))
            && !out.iter().any(|o| o.id == a.id) {
                out.push(a);
            }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Split "name-1.2.3-r0" / "name-1.2.3_1" into (name, version) at the last "-<digit>".
pub fn split_name_version(s: &str) -> (String, String) {
    let b = s.as_bytes();
    // For apk the release suffix ("-r0") is itself "-<letter>", so look for the
    // version start by walking dashes from the right and stopping on "-<digit>"
    // whose preceding part is still a plausible name.
    let mut idx = None;
    for (i, &c) in b.iter().enumerate().rev() {
        if c == b'-' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
            idx = Some(i);
            break;
        }
    }
    match idx {
        Some(i) => (s[..i].to_string(), s[i + 1..].to_string()),
        None => (s.to_string(), String::new()),
    }
}

/// `apk list -I`: "bash-5.2.15-r0 x86_64 {bash} (GPL-3.0) [installed]"
pub fn parse_apk_list(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.split_whitespace().next())
        .map(|tok| {
            // strip the trailing "-r<N>" release, then split at last "-<digit>"
            let (name, ver) = split_name_version(tok);
            if name.is_empty() { (tok.to_string(), String::new()) } else { (name, ver) }
        })
        .collect()
}

/// `/etc/apk/world`: "name", "name>=1.0", "!conflict", "@tag name".
pub fn parse_apk_world(text: &str) -> Vec<String> {
    text.split_whitespace()
        .filter(|t| !t.starts_with('!') && !t.starts_with('@'))
        .map(|t| t.split(['>', '<', '=', '~']).next().unwrap_or(t).to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

/// `xbps-query -m`: "bash-5.2.15_1"
pub fn parse_xbps(text: &str) -> Vec<InstalledApp> {
    text.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (n, v) = match l.rsplit_once('-') {
                Some((n, v)) if v.chars().next().is_some_and(|c| c.is_ascii_digit()) => (n.to_string(), v.to_string()),
                _ => (l.to_string(), String::new()),
            };
            app(&n, &n, &v, "xbps", true)
        })
        .collect()
}

/// `/var/lib/portage/world`: "category/name" or "category/name:slot".
pub fn parse_portage_world(text: &str) -> Vec<InstalledApp> {
    text.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let atom = l.split(':').next().unwrap_or(l);
            let short = atom.rsplit('/').next().unwrap_or(atom);
            app(short, atom, "", "portage", true)
        })
        .collect()
}

/// `nix-env -q`: "firefox-120.0" (split at the first "-<digit>").
pub fn parse_nix_env(text: &str) -> Vec<InstalledApp> {
    text.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(|l| {
            let b = l.as_bytes();
            let i = (0..b.len().saturating_sub(1)).find(|&i| b[i] == b'-' && b[i + 1].is_ascii_digit());
            let (n, v) = match i {
                Some(i) => (&l[..i], &l[i + 1..]),
                None => (l, ""),
            };
            app(n, n, v, "nix", true)
        })
        .collect()
}

/// `flatpak list --app --columns=application,name,version`
pub fn parse_flatpak(text: &str) -> Vec<InstalledApp> {
    text.lines()
        .filter_map(|l| {
            let mut c = l.split('\t');
            let id = c.next()?.trim();
            if id.is_empty() || !id.contains('.') {
                return None;
            }
            let name = c.next().unwrap_or(id).trim();
            let ver = c.next().unwrap_or("");
            Some(app(if name.is_empty() { id } else { name }, id, ver, "flatpak", true))
        })
        .collect()
}

/// `snap list`: "Name Version Rev Tracking Publisher Notes"
pub fn parse_snap(text: &str) -> Vec<InstalledApp> {
    const BASES: &[&str] = &["snapd", "bare", "snapd-desktop-integration", "firmware-updater"];
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let mut c = l.split_whitespace();
            let n = c.next()?;
            let v = c.next().unwrap_or("");
            let skip = BASES.contains(&n)
                || n.starts_with("core")
                || n.starts_with("gnome-")
                || n.starts_with("gtk-")
                || n.starts_with("mesa-")
                || n.starts_with("kf5-")
                || n.starts_with("kf6-")
                || n.starts_with("qt-")
                || n.starts_with("ffmpeg-");
            (!skip).then(|| app(n, n, v, "snap", true))
        })
        .collect()
}

/// scoop export (JSON): {"apps":[{"Name":..,"Version":..,"Source":..}]}
pub fn parse_scoop_json(text: &str) -> Vec<InstalledApp> {
    let v: serde_json::Value = match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    v.get("apps")
        .and_then(|a| a.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let n = x.get("Name")?.as_str()?;
                    let ver = x.get("Version").and_then(|v| v.as_str()).unwrap_or("");
                    let src = x.get("Source").and_then(|s| s.as_str()).unwrap_or("");
                    let id = if !src.is_empty() && !src.eq_ignore_ascii_case("main") && !n.contains('/') { format!("{src}/{n}") } else { n.to_string() };
                    Some(app(n, &id, ver, "scoop", true))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `choco list -l -r`: "name|version"
pub fn parse_choco(text: &str) -> Vec<InstalledApp> {
    text.lines()
        .filter_map(|l| {
            let (n, v) = l.trim().split_once('|')?;
            let n = n.trim();
            let skip = n.eq_ignore_ascii_case("chocolatey") || n.starts_with("chocolatey-") || n.starts_with("chocolatey.") || n.starts_with("KB");
            (!n.is_empty() && !skip).then(|| app(n.trim_end_matches(".install"), n.trim_end_matches(".install"), v, "choco", true))
        })
        .collect()
}

/// `winget export` JSON.
pub fn parse_winget_export(text: &str) -> Vec<InstalledApp> {
    let v: serde_json::Value = match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for src in v.get("Sources").and_then(|s| s.as_array()).into_iter().flatten() {
        for p in src.get("Packages").and_then(|p| p.as_array()).into_iter().flatten() {
            if let Some(id) = p.get("PackageIdentifier").and_then(|i| i.as_str()) {
                let ver = p.get("Version").and_then(|v| v.as_str()).unwrap_or("");
                out.push(app(id, id, ver, "winget", true));
            }
        }
    }
    out
}

/// Names the Windows uninstall list contains that are not applications.
#[cfg_attr(not(windows), allow(dead_code))] // only the Windows registry scanner calls it
pub fn is_noise(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("update for")
        || n.starts_with("security update")
        || n.starts_with("hotfix")
        || n.contains("redistributable")
        || n.contains("visual c++")
        || n.starts_with("microsoft .net")
        || n.starts_with("microsoft asp.net")
        || n.starts_with("windows software development kit")
        || n.starts_with("microsoft edge webview2")
        || n.contains("windows driver package")
        || n.starts_with("vs_")
        || n.starts_with("kb")
}

// ---------------------------------------------------------------------------
// Scanners
// ---------------------------------------------------------------------------

fn merge_versions(mut names: Vec<InstalledApp>, versions: &[InstalledApp]) -> Vec<InstalledApp> {
    let map: std::collections::HashMap<&str, &str> = versions.iter().map(|a| (a.id.as_str(), a.version.as_str())).collect();
    for a in &mut names {
        if let Some(v) = map.get(a.id.as_str()) {
            a.version = (*v).to_string();
        }
    }
    names
}

pub fn scan_manager(key: &str) -> Vec<InstalledApp> {
    let rpm_all = || shell::out("rpm", &["-qa", "--qf", "%{NAME}\t%{VERSION}-%{RELEASE}\n"], 60).map(|t| parse_tsv(&t, key, true)).unwrap_or_default();
    match key {
        "apt" => {
            let manual = shell::out("apt-mark", &["showmanual"], 60).map(|t| parse_names(&t, "apt")).unwrap_or_default();
            let vers = shell::out("dpkg-query", &["-W", "-f", "${Package}\t${Version}\n"], 60).map(|t| parse_tsv(&t, "apt", true)).unwrap_or_default();
            merge_versions(manual, &vers)
        }
        "dnf" | "yum" => {
            let q = shell::out(key, &["-q", "repoquery", "--userinstalled", "--queryformat", "%{name}\t%{version}\n"], 120)
                .map(|t| parse_tsv(&t, key, true))
                .filter(|v| !v.is_empty());
            q.unwrap_or_else(rpm_all)
        }
        "pacman" => shell::out("pacman", &["-Qen"], 60).map(|t| parse_pacman(&t)).unwrap_or_default(),
        "aur" => shell::out("pacman", &["-Qem"], 60).map(|t| parse_pacman_as(&t, "aur")).unwrap_or_default(),
        "zypper" => {
            let auto: HashSet<String> = fs::read_to_string("/var/lib/zypp/AutoInstalled")
                .map(|t| t.lines().map(|l| l.trim().to_string()).collect())
                .unwrap_or_default();
            rpm_all().into_iter().filter(|a| !auto.contains(&a.id) && a.id != "gpg-pubkey").collect()
        }
        "apk" => {
            let world = fs::read_to_string("/etc/apk/world").map(|t| parse_apk_world(&t)).unwrap_or_default();
            let vers: Vec<(String, String)> = shell::out("apk", &["list", "-I"], 60).map(|t| parse_apk_list(&t)).unwrap_or_default();
            world
                .into_iter()
                .map(|n| {
                    let v = vers.iter().find(|(vn, _)| *vn == n).map(|(_, v)| v.as_str()).unwrap_or("");
                    app(&n, &n, v, "apk", true)
                })
                .collect()
        }
        "xbps" => shell::out("xbps-query", &["-m"], 60).map(|t| parse_xbps(&t)).unwrap_or_default(),
        "portage" => fs::read_to_string("/var/lib/portage/world").map(|t| parse_portage_world(&t)).unwrap_or_default(),
        "nix" => shell::out("nix-env", &["-q"], 90).map(|t| parse_nix_env(&t)).unwrap_or_default(),
        "flatpak" => shell::out("flatpak", &["list", "--app", "--columns=application,name,version"], 60).map(|t| parse_flatpak(&t)).unwrap_or_default(),
        "snap" => shell::out("snap", &["list"], 60).map(|t| parse_snap(&t)).unwrap_or_default(),
        "brew" => {
            let mut v: Vec<InstalledApp> = shell::out("brew", &["leaves"], 90).map(|t| parse_names(&t, "brew")).unwrap_or_default();
            if let Some(t) = shell::out("brew", &["list", "--cask", "-1"], 90) {
                v.extend(parse_names(&t, "brew").into_iter().map(|mut a| {
                    a.id = format!("cask:{}", a.id);
                    a
                }));
            }
            v
        }
        "winget" => {
            static WINGET_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = WINGET_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = std::env::temp_dir().join(format!("pb-winget-{}-{seq}.json", std::process::id()));
            let _ = fs::remove_file(&tmp);
            let tmp_s = tmp.to_string_lossy().into_owned();
            let ok = shell::run(
                "winget",
                &["export", "-o", &tmp_s, "--accept-source-agreements", "--disable-interactivity"],
                std::time::Duration::from_secs(120),
            )
            .is_some();
            let r = if ok { fs::read(&tmp).map(|b| parse_winget_export(&shell::decode(&b))).unwrap_or_default() } else { Vec::new() };
            let _ = fs::remove_file(&tmp);
            r
        }
        // Chocolatey v2.0+ removed `-l`; try `choco list -r` first, falling back to `-l -r` for v1.x.
        "choco" => shell::out("choco", &["list", "-r"], 60)
            .or_else(|| shell::out("choco", &["list", "-l", "-r"], 60))
            .map(|t| parse_choco(&t))
            .unwrap_or_default(),
        "scoop" => shell::out("scoop", &["export"], 60).map(|t| parse_scoop_json(&t)).unwrap_or_default(),
        _ => Vec::new(),
    }
}

#[cfg(windows)]
pub fn scan_registry() -> Vec<InstalledApp> {
    use winreg::RegKey;
    use winreg::enums::*;
    let mut out: Vec<InstalledApp> = Vec::new();
    let roots: [(isize, &str, u32); 3] = [
        (HKEY_LOCAL_MACHINE as isize, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", KEY_READ | KEY_WOW64_64KEY),
        (HKEY_LOCAL_MACHINE as isize, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", KEY_READ | KEY_WOW64_32KEY),
        (HKEY_CURRENT_USER as isize, r"Software\Microsoft\Windows\CurrentVersion\Uninstall", KEY_READ),
    ];
    for (hive, path, flags) in roots {
        let Ok(k) = RegKey::predef(hive as _).open_subkey_with_flags(path, flags) else { continue };
        for sub in k.enum_keys().flatten() {
            let Ok(sk) = k.open_subkey_with_flags(&sub, KEY_READ) else { continue };
            let Ok(name) = sk.get_value::<String, _>("DisplayName") else { continue };
            let name = name.trim().to_string();
            if name.is_empty() || sk.get_value::<u32, _>("SystemComponent").unwrap_or(0) == 1 || sk.get_value::<String, _>("ParentKeyName").is_ok() {
                continue;
            }
            if matches!(sk.get_value::<String, _>("ReleaseType").as_deref(), Ok("Update" | "Hotfix" | "Security Update" | "Service Pack")) {
                continue;
            }
            if is_noise(&name) {
                continue;
            }
            let ver = sk.get_value::<String, _>("DisplayVersion").unwrap_or_default();
            out.push(app(&name, &sub, &ver, "registry", true));
        }
    }
    let mut seen = HashSet::new();
    out.retain(|a| seen.insert(a.name.to_lowercase()));
    out
}

#[cfg(not(windows))]
pub fn scan_registry() -> Vec<InstalledApp> {
    Vec::new()
}

/// Scan every manager present on this machine.
pub fn scan() -> Inventory {
    let os = this_os();
    let d = distro();
    let managers = detect_managers();
    let mut apps: Vec<InstalledApp> = Vec::new();
    if os == Os::Windows {
        apps.extend(scan_registry());
    }
    for m in &managers {
        apps.extend(scan_manager(m));
    }
    if os == Os::Linux {
        apps.extend(scan_webapps());
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    Inventory {
        version: 1,
        created_unix: crate::core::now_unix(),
        os: std::env::consts::OS.to_string(),
        distro: d.name,
        distro_id: d.id,
        hostname: hostname::get().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default(),
        wsl: in_wsl(),
        managers,
        apps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_release() {
        let d = parse_os_release("NAME=\"Linux Mint\"\nID=linuxmint\nID_LIKE=\"ubuntu debian\"\nPRETTY_NAME=\"Linux Mint 21\"\n");
        assert_eq!(d.id, "linuxmint");
        assert_eq!(d.id_like, ["ubuntu", "debian"]);
        assert_eq!(d.name, "Linux Mint 21");
    }

    #[test]
    fn apt_and_dpkg() {
        let names = parse_names("git\nvim\n\n", "apt");
        assert_eq!(names.len(), 2);
        let tsv = parse_tsv("git\t1:2.43.0-1\nvim\t2:9.1\n", "apt", true);
        let merged = merge_versions(names, &tsv);
        assert_eq!(merged[0].version, "1:2.43.0-1");
    }

    #[test]
    fn pacman_explicit() {
        let a = parse_pacman("firefox 121.0-1\nvlc 3.0.20-2\n");
        assert_eq!(a[1].id, "vlc");
        assert_eq!(a[1].version, "3.0.20-2");
    }

    #[test]
    fn apk_world_and_list() {
        assert_eq!(parse_apk_world("alpine-base busybox>=1.36 !bad @edge foo=1.2\n"), ["alpine-base", "busybox", "foo"]);
        let l = parse_apk_list("bash-5.2.15-r0 x86_64 {bash} (GPL-3.0-or-later) [installed]\npy3-pip-23.1.2-r0 noarch {py3-pip} (MIT) [installed]\n");
        assert_eq!(l[0], ("bash".to_string(), "5.2.15-r0".to_string()));
        assert_eq!(l[1].0, "py3-pip");
    }

    #[test]
    fn xbps_portage_nix() {
        let x = parse_xbps("firefox-121.0_1\nbase-system-0.114_2\n");
        assert_eq!((x[0].id.as_str(), x[0].version.as_str()), ("firefox", "121.0_1"));
        let p = parse_portage_world("www-client/firefox\napp-editors/vim:0\n# c\n");
        assert_eq!(p[0].id, "www-client/firefox");
        assert_eq!(p[0].name, "firefox");
        assert_eq!(p[1].id, "app-editors/vim");
        let n = parse_nix_env("firefox-121.0\nlibreoffice-still-7.6.4.1\ngit-2.43.0\n");
        assert_eq!(n[0].id, "firefox");
        assert_eq!(n[1].id, "libreoffice-still");
        assert_eq!(n[1].version, "7.6.4.1");
    }

    #[test]
    fn flatpak_snap() {
        let f = parse_flatpak("org.mozilla.firefox\tFirefox\t121.0\ncom.valvesoftware.Steam\tSteam\t1.0.0\n");
        assert_eq!(f[0].id, "org.mozilla.firefox");
        assert_eq!(f[0].name, "Firefox");
        let s = parse_snap("Name Version Rev Tracking Publisher Notes\ncore22 20231123 1033 latest/stable canonical** base\nvlc 3.0.20 3777 latest/stable videolan** -\nobsidian 1.5.3 30 latest/stable obsidianmd classic\nsnapd 2.61 20671 latest/stable canonical** snapd\ngnome-42-2204 0+git 176 latest/stable canonical** -\n");
        assert_eq!(s.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["vlc", "obsidian"]);
    }

    #[test]
    fn windows_managers() {
        let w = parse_winget_export(r#"{"Sources":[{"Packages":[{"PackageIdentifier":"Mozilla.Firefox"},{"PackageIdentifier":"VideoLAN.VLC"}],"SourceDetails":{"Name":"winget"}}]}"#);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].id, "Mozilla.Firefox");
        let c = parse_choco("chocolatey|2.2.2\ngit.install|2.43.0\nvlc|3.0.20\nKB123|1\n");
        assert_eq!(c.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["git", "vlc"]);
        let s = parse_scoop_json(r#"{"apps":[{"Name":"7zip","Version":"23.01","Source":"main"},{"Name":"vscode","Version":"1.90","Source":"extras"}]}"#);
        assert_eq!(s[0].id, "7zip");
        assert_eq!(s[1].id, "extras/vscode");
        assert!(is_noise("Microsoft Visual C++ 2015-2022 Redistributable (x64)"));
        assert!(!is_noise("Mozilla Firefox"));
    }

    #[test]
    fn omarchy_web_app_launchers() {
        let omarchy = "[Desktop Entry]\nVersion=1.0\nName=HEY\nExec=omarchy-launch-webapp \"https://app.hey.com/my%%20inbox\"\nTerminal=false\nType=Application\nIcon=hey\nStartupNotify=true\n";
        let a = parse_webapp_desktop(omarchy).expect("an Omarchy web app");
        assert_eq!((a.name.as_str(), a.id.as_str(), a.source.as_str()), ("HEY", "https://app.hey.com/my%20inbox", "webapp"));
        let chromium = "[Desktop Entry]\nName=Calendar\nName[de]=Kalender\nExec=/usr/bin/chromium --app=https://calendar.example.org/ --class=cal\n";
        assert_eq!(parse_webapp_desktop(chromium).unwrap().id, "https://calendar.example.org/");
        // ordinary programs, hidden entries, other sections and unsafe addresses are not web apps
        assert!(parse_webapp_desktop("[Desktop Entry]\nName=Firefox\nExec=firefox %u\n").is_none());
        assert!(parse_webapp_desktop("[Desktop Entry]\nName=X\nNoDisplay=true\nExec=omarchy-launch-webapp \"https://x.test\"\n").is_none());
        assert!(parse_webapp_desktop("[Desktop Entry]\nName=X\nExec=omarchy-launch-webapp \"javascript:alert(1)\"\n").is_none());
        assert!(parse_webapp_desktop("[Desktop Action new]\nName=X\nExec=omarchy-launch-webapp \"https://x.test\"\n").is_none());
        assert!(parse_webapp_desktop("[Desktop Entry]\nName=X\nExec=omarchy-launch-webapp \"https://\"\n").is_none());
    }

    #[test]
    fn pacman_splits_official_and_foreign_packages() {
        let aur = parse_pacman_as("spotify 1:1.2.84-1\nyay 12.5.7-1\n", "aur");
        assert_eq!(aur.len(), 2);
        assert!(aur.iter().all(|a| a.source == "aur" && a.manual));
        assert_eq!(aur[0].version, "1:1.2.84-1");
        assert!(manager("aur").is_some());
    }

    #[test]
    fn parsers_survive_garbage() {
        // Package-manager output and app inventories come from other programs and from archive files, so every
        // parser must cope with anything: no panic, no hang.
        let alphabet: Vec<&str> = vec![
            "a", "Z", "0", " ", "  ", "\t", "\n", "\r\n", "-", "_", ".", "/", ":", "=", "|", ",", "\"", "'", "{", "}", "[", "]",
            "é", "日本", "\u{1F600}", "\0", "\\", "%", "$", "`", "Name", "Version", "installed", "[installed]", "Id", "---", "null", "true",
        ];
        let mut seed = 0x9E3779B97F4A7C15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..3000 {
            let len = (next() % 200) as usize;
            let mut text = String::new();
            for _ in 0..len {
                text.push_str(alphabet[(next() % alphabet.len() as u64) as usize]);
            }
            if round % 500 == 0 {
                text = text.repeat(200); // long inputs too
            }
            let _ = parse_os_release(&text);
            let _ = parse_tsv(&text, "x", true);
            let _ = parse_names(&text, "x");
            let _ = parse_pacman(&text);
            let _ = parse_apk_list(&text);
            let _ = parse_apk_world(&text);
            let _ = parse_xbps(&text);
            let _ = parse_portage_world(&text);
            let _ = parse_nix_env(&text);
            let _ = parse_flatpak(&text);
            let _ = parse_snap(&text);
            let _ = parse_scoop_json(&text);
            let _ = parse_choco(&text);
            let _ = parse_winget_export(&text);
            let _ = parse_webapp_desktop(&format!("[Desktop Entry]\nName={text}\nExec=omarchy-launch-webapp {text}\n"));
            let _ = parse_pacman_as(&text, "aur");
            let _ = serde_json::from_str::<Inventory>(&text);
        }
    }
}
