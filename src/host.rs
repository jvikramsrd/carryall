//! The computer itself, also when Carryall runs as a Flatpak.
//!
//! A Flatpak app lives in a sandbox: `/usr`, `/etc` and `/var` belong to its runtime, not to this computer, and the
//! computer's programs are not there. Carryall is about the computer, so inside a Flatpak it reads those files and
//! runs those programs outside, through `flatpak-spawn --host` (the package asks for that permission). The person's
//! own files are at their usual paths. Everywhere else the functions here do the plain thing.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

/// The Flatpak's name. It must match `packaging/flatpak/`.
pub const APP_ID: &str = "io.github.jvikramsrd.carryall";

pub fn flatpak() -> bool {
    static F: OnceLock<bool> = OnceLock::new();
    *F.get_or_init(|| cfg!(target_os = "linux") && Path::new("/.flatpak-info").exists())
}

/// Flatpak points the XDG folders at the app's private ones. Settings of other apps, web-app launchers, systemd units
/// and Carryall's own settings are in the person's real ones. Call it first, before any other thread is started.
pub fn use_real_folders() {
    if !flatpak() {
        return;
    }
    for k in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"] {
        // SAFETY: nothing else runs yet, so nobody reads the environment at the same time.
        unsafe {
            match std::env::var_os(format!("HOST_{k}")).filter(|v| !v.is_empty()) {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }
}

fn outside(program: &str, stay: bool) -> Command {
    if !flatpak() {
        return Command::new(program);
    }
    let mut c = Command::new("flatpak-spawn");
    c.arg("--host");
    if !stay {
        c.arg("--watch-bus"); // it ends when we end it, or when we are gone
    }
    // env ends with 127 when there is no such program; flatpak-spawn itself does not tell that apart
    c.args(["env", program]);
    c
}

/// A program of this computer. Set nothing in its environment: that does not reach the other side.
pub fn command(program: &str) -> Command {
    outside(program, false)
}

#[cfg_attr(any(windows, not(feature = "gui")), allow(dead_code))]
/// The same, for something that may outlive Carryall (a file manager window).
pub fn command_that_stays(program: &str) -> Command {
    outside(program, true)
}

/// The program was not there. Outside a Flatpak, starting it fails instead.
pub fn missing(code: Option<i32>) -> bool {
    flatpak() && code == Some(127)
}

fn ask(program: &str, args: &[&str]) -> Option<Output> {
    command(program).args(args).stdin(std::process::Stdio::null()).output().ok().filter(|o| o.status.success())
}

/// A small text file of the system.
pub fn read(path: &str) -> Option<String> {
    if flatpak() {
        return ask("cat", &["--", path]).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    }
    std::fs::read_to_string(path).ok()
}

pub fn exists(path: &str) -> bool {
    if flatpak() { ask("test", &["-e", path]).is_some() } else { Path::new(path).exists() }
}

/// The names in a folder of the system.
pub fn names(dir: &str) -> Vec<String> {
    if flatpak() {
        return ask("ls", &["-1A", "--", dir]).map(|o| String::from_utf8_lossy(&o.stdout).lines().map(String::from).collect()).unwrap_or_default();
    }
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()
}

/// Where a program is on the search path.
pub fn find_program(program: &str) -> Option<PathBuf> {
    if flatpak() {
        let o = ask("sh", &["-c", "command -v \"$1\"", "sh", program])?;
        return Some(PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())).filter(|p| p.is_absolute());
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(program)).find(|p| p.is_file())
}

/// An error when `path` is not this computer's: a backup saved to the sandbox's own `/var` would be gone when the app
/// closes, and a backup of its `/etc` would be of the wrong files.
#[cfg(unix)]
pub fn check_reachable(path: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt;
    if !flatpak() {
        return Ok(());
    }
    let full = std::path::absolute(path)?;
    // files chosen through the desktop's file dialog can be passed in here, under numbers of their own
    if full.starts_with("/run/user") {
        return Ok(());
    }
    // the first folder above it that is there must be the same one on both sides
    let Some((at, here)) = full.ancestors().find_map(|p| Some((p, std::fs::metadata(p).ok()?))) else { return Ok(()) };
    let Some(there) = command("stat").args(["-L", "-c", "%d:%i", "--"]).arg(at).output().ok() else { return Ok(()) };
    if String::from_utf8_lossy(&there.stdout).trim() == format!("{}:{}", here.dev(), here.ino()) {
        return Ok(());
    }
    // no answer at all (no message bus, as in some cron jobs) proves nothing about ordinary places
    if !there.status.success() && ask("true", &[]).is_none() && ["/home", "/var/home", "/run/media", "/media", "/mnt", "/tmp"].iter().any(|d| at.starts_with(d)) {
        return Ok(());
    }
    anyhow::bail!("The Flatpak version of Carryall cannot reach {}. If it is on a drive that was connected after Carryall was started, close Carryall and start it again. System folders such as /etc and /var need one of the other packages.", path.display())
}

#[cfg(not(unix))]
pub fn check_reachable(_: &Path) -> anyhow::Result<()> {
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn outside_a_flatpak_everything_is_the_plain_thing() {
        if flatpak() {
            return;
        }
        assert_eq!(command("rclone").get_program(), "rclone");
        assert!(!missing(Some(127)), "a program may end with 127 by itself");
        assert!(exists("/proc/self") && !exists("/definitely/not/here"));
        assert!(names("/proc/self").iter().any(|n| n == "status"));
        assert!(find_program("sh").is_some_and(|p| p.is_absolute()) && find_program("no-such-program-here").is_none());
        assert!(check_reachable(Path::new("/etc")).is_ok());
    }

    #[test]
    fn the_package_has_the_same_name() {
        for f in ["build-flatpak.sh", &format!("{APP_ID}.metainfo.xml")] {
            let t = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/flatpak").join(f)).unwrap();
            assert!(t.contains(APP_ID), "{f}");
        }
    }
}
