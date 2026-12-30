//! Keys, logins and tool data (SSH, GPG, Claude, cloud tools): things people lose when they change computer.
//!
//! They are never picked by default, a backup that contains any of them must be encrypted, and on restore they are
//! readable only by their owner and never replace a different file that is already there.

use std::path::{Path, PathBuf};

/// Where an item lives: below the home folder, or below the settings folder (`~/.config`, `%APPDATA%`).
#[derive(Clone, Copy)]
enum Base {
    Home,
    Config,
}

struct Item {
    /// Name of the folder inside the backup. Distinctive, so an ordinary folder is never taken for one of these.
    label: &'static str,
    windows: (Base, &'static str),
    linux: (Base, &'static str),
    /// A single file (stored as `label/filename`) rather than a folder.
    file: bool,
}

const fn both(label: &'static str, path: &'static str, file: bool) -> Item {
    Item { label, windows: (Base::Home, path), linux: (Base::Home, path), file }
}

const ITEMS: &[Item] = &[
    both("Keys - SSH", ".ssh", false),
    Item { label: "Keys - GPG", windows: (Base::Config, "gnupg"), linux: (Base::Home, ".gnupg"), file: false },
    both("Keys - Claude", ".claude", false),
    both("Keys - Claude account", ".claude.json", true),
    Item { label: "Keys - Claude desktop", windows: (Base::Config, "Claude/claude_desktop_config.json"), linux: (Base::Config, "Claude/claude_desktop_config.json"), file: true },
    both("Keys - Codex", ".codex", false),
    both("Keys - AWS", ".aws", false),
    both("Keys - Kubernetes", ".kube", false),
    Item { label: "Keys - GitHub CLI", windows: (Base::Config, "GitHub CLI"), linux: (Base::Config, "gh"), file: false },
    both("Keys - Git config", ".gitconfig", true),
    both("Keys - Git credentials", ".git-credentials", true),
    both("Keys - npm", ".npmrc", true),
    both("Keys - Docker", ".docker/config.json", true),
];

fn path_of(i: &Item) -> Option<PathBuf> {
    let (base, rel) = if cfg!(windows) { i.windows } else { i.linux };
    let mut p = match base {
        Base::Home => dirs::home_dir()?,
        Base::Config => dirs::config_dir()?,
    };
    p.extend(rel.split('/'));
    Some(p)
}

/// The items that exist on this computer, with their label and path.
pub fn found() -> Vec<(&'static str, PathBuf)> {
    ITEMS.iter().filter_map(|i| path_of(i).filter(|p| if i.file { p.is_file() } else { p.is_dir() }).map(|p| (i.label, p))).collect()
}

pub fn is_label(label: &str) -> bool {
    ITEMS.iter().any(|i| i.label == label)
}

/// The folder an item's entries are restored into (for a single file, the folder that holds it).
pub fn restore_dir(label: &str) -> Option<PathBuf> {
    let i = ITEMS.iter().find(|i| i.label == label)?;
    let p = path_of(i)?;
    if i.file { p.parent().map(Path::to_path_buf) } else { Some(p) }
}

/// For single-file items (stored in `$HOME` or `~/.config/...`), the exact file name allowed in the real place.
pub fn expected_file(label: &str) -> Option<&'static str> {
    let i = ITEMS.iter().find(|i| i.label == label && i.file)?;
    let (_, rel) = if cfg!(windows) { i.windows } else { i.linux };
    rel.rsplit('/').next()
}

/// The label of the item `path` is, or is inside of. Used when only a path is known (command line, schedules).
pub fn label_of(path: &Path) -> Option<&'static str> {
    let full = |p: &Path| std::fs::canonicalize(p).or_else(|_| std::path::absolute(p)).ok();
    let path = full(path)?;
    ITEMS.iter().find(|i| path_of(i).and_then(|p| full(&p)).is_some_and(|p| path.starts_with(p))).map(|i| i.label)
}

/// The items that lie somewhere below `root`, with their path as a walk of `root` will show it.
pub fn inside(root: &Path) -> Vec<(&'static str, PathBuf)> {
    let Ok(full) = std::fs::canonicalize(root) else { return Vec::new() };
    let below = |p: PathBuf| std::fs::canonicalize(p).ok()?.strip_prefix(&full).ok().map(|rel| root.join(rel));
    found().into_iter().filter_map(|(l, p)| below(p).map(|p| (l, p))).collect()
}

/// The label to store a folder given only by its path under: an item's own label when it is exactly that item.
pub fn exact_label(path: &Path) -> Option<&'static str> {
    let full = |p: &Path| std::fs::canonicalize(p).ok();
    let path = full(path)?;
    found().into_iter().find(|(_, p)| full(p).as_ref() == Some(&path)).map(|(l, _)| l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_are_distinct_and_map_back_to_their_places() {
        let mut seen = std::collections::HashSet::new();
        for i in ITEMS {
            assert!(seen.insert(i.label) && i.label.starts_with("Keys - "), "{}", i.label);
            let p = path_of(i).expect("a home folder");
            let dir = restore_dir(i.label).unwrap();
            assert_eq!(if i.file { dir.join(p.file_name().unwrap()) } else { dir }, p, "{}", i.label);
        }
        assert_eq!(label_of(&dirs::home_dir().unwrap().join(".ssh").join("id_ed25519")), Some("Keys - SSH"));
        assert_eq!(label_of(&std::env::temp_dir()), None);
        assert!(!is_label("Claude") && restore_dir("Documents").is_none());
    }
}
