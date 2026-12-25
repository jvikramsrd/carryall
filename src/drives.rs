//! Which drives and online folders this computer has, and what kind of thing a folder is on.
//!
//! This decides whether a backup is really somewhere else than the files it protects. Everything here only looks; and
//! where the system does not say, the answer is "unknown", never a guess that sounds safe.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    /// Built into this computer.
    Internal,
    /// USB sticks and drives, memory cards, Thunderbolt drives.
    External,
    /// A folder of another computer or a NAS.
    Network,
    /// A folder that Dropbox, OneDrive, Google Drive and the like copy to the internet.
    Online,
    #[default]
    Unknown,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Internal => "Drive in this computer",
            Kind::External => "USB or other removable drive",
            Kind::Network => "Network drive",
            Kind::Online => "Online storage",
            Kind::Unknown => "Unknown kind of drive",
        }
    }
}

/// What a folder is on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Spot {
    pub kind: Kind,
    /// The physical disks behind it, by a name that stays the same when a drive is plugged in again. Empty = not known.
    #[serde(default)]
    pub disks: Vec<String>,
}

/// Somewhere a backup can be kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: PathBuf,
    pub name: String,
    pub spot: Spot,
    pub free: Option<u64>,
    /// Why it cannot be used now, in plain words.
    pub problem: Option<String>,
    /// Something worth knowing before choosing it.
    pub note: Option<&'static str>,
}

impl Place {
    /// The folder backups go into: one of their own, which is missing (and so noticed) when the drive is not there.
    pub fn folder(&self) -> PathBuf {
        self.path.join(FOLDER)
    }
}

pub const FOLDER: &str = "Carryall backups";
const FAT: &str = "Formatted as FAT32, which cannot hold a file over 4 GB.";

/// Folders that a sync program on this computer copies to the internet, with the name of the service.
pub fn online_folders() -> Vec<(String, PathBuf)> {
    let home = dirs::home_dir().unwrap_or_default();
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let mut v: Vec<(String, PathBuf)> = Vec::new();
    let config: Vec<PathBuf> = if cfg!(windows) { ["APPDATA", "LOCALAPPDATA"].iter().filter_map(|k| env(k)).collect() } else { vec![home.clone(), env("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"))] };
    for c in &config {
        for dir in ["Dropbox", ".dropbox"] {
            v.extend(dropbox(&read(c.join(dir).join("info.json"))));
        }
        for (name, file) in [("Nextcloud", "Nextcloud/nextcloud.cfg"), ("ownCloud", "ownCloud/owncloud.cfg")] {
            v.extend(nextcloud(&read(c.join(file))).into_iter().map(|p| (name.to_string(), p)));
        }
        // the OneDrive program for Linux
        if !cfg!(windows) && c.join("onedrive/refresh_token").is_file() {
            v.push(("OneDrive".into(), onedrive(&read(c.join("onedrive/config")), &home)));
        }
    }
    if cfg!(windows) {
        for (k, name) in [("OneDriveConsumer", "OneDrive"), ("OneDriveCommercial", "OneDrive (work)"), ("OneDrive", "OneDrive")] {
            v.extend(env(k).map(|p| (name.to_string(), p)));
        }
        v.push(("iCloud Drive".into(), home.join("iCloudDrive")));
        v.push(("Google Drive".into(), home.join("My Drive")));
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    v.retain(|(_, p)| {
        let new = p.is_absolute() && p.is_dir() && !seen.contains(p);
        seen.push(p.clone());
        new
    });
    v
}

/// Dropbox writes down where its folders are: `{"personal": {"path": "/home/ana/Dropbox", …}, "business": {…}}`
fn dropbox(json: &str) -> Vec<(String, PathBuf)> {
    let Ok(serde_json::Value::Object(m)) = serde_json::from_str(json) else { return Vec::new() };
    m.iter().filter_map(|(k, a)| Some((if k == "business" { "Dropbox (work)" } else { "Dropbox" }.to_string(), PathBuf::from(a.get("path")?.as_str()?)))).collect()
}

/// `0\Folders\1\localPath=/home/ana/Nextcloud/`
fn nextcloud(cfg: &str) -> Vec<PathBuf> {
    cfg.lines().filter_map(|l| l.split_once('=')).filter(|(k, _)| k.trim().ends_with("\\localPath")).map(|(_, p)| PathBuf::from(p.trim().trim_end_matches('/'))).collect()
}

/// `sync_dir = "~/OneDrive"`, which is also where it goes when nothing is set
fn onedrive(cfg: &str, home: &Path) -> PathBuf {
    let set = cfg.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == "sync_dir").map(|(_, v)| v.trim().trim_matches('"').to_string());
    match set.as_deref() {
        Some(d) if d.starts_with("~/") => home.join(&d[2..]),
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => home.join("OneDrive"),
    }
}

/// The name of the service when `path` is inside a folder that is copied to the internet.
fn online(path: &Path) -> Option<String> {
    online_folders().into_iter().find(|(_, p)| path.starts_with(p) || std::fs::canonicalize(p).is_ok_and(|c| path.starts_with(c))).map(|x| x.0)
}

/// A folder kept at someone else's: true for the big services, unknown (so false) for a server that may be at home.
fn is_far(name: &str) -> bool {
    !["Nextcloud", "ownCloud"].contains(&name)
}

/// Whether something saved at `path` ends up at a company somewhere else.
pub fn far(path: &Path) -> bool {
    let p = real(path);
    match online(&p) {
        Some(name) => is_far(&name),
        None => os::at(&p).kind == Kind::Online,
    }
}

fn real(path: &Path) -> PathBuf {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let there = full.ancestors().find(|p| p.exists()).unwrap_or(&full);
    std::fs::canonicalize(there).unwrap_or_else(|_| there.to_path_buf())
}

/// What `path` (or, when it does not exist yet, the folder it would be made in) is on.
pub fn at(path: &Path) -> Spot {
    let p = real(path);
    if online(&p).is_some() {
        return Spot { kind: Kind::Online, disks: Vec::new() };
    }
    os::at(&p)
}

pub use crate::space::free;

/// Every place a backup could go, the drive with the home folder first.
pub fn find() -> Vec<Place> {
    let mut v = Vec::new();
    if let Some(home) = dirs::home_dir().filter(|h| h.is_dir()) {
        v.push(Place { name: "This computer".into(), spot: os::at(&real(&home)), free: crate::space::free(&home), problem: None, note: None, path: home });
    }
    v.extend(os::find());
    for (name, path) in online_folders() {
        if !v.iter().any(|p| p.path == path) {
            v.push(Place { name, spot: Spot { kind: Kind::Online, disks: Vec::new() }, free: crate::space::free(&path), problem: None, note: None, path });
        }
    }
    v
}

/// Removable drives that are plugged in, but not opened, so nothing can be saved on them yet.
pub fn unopened() -> Vec<String> {
    os::unopened()
}

#[cfg(target_os = "linux")]
mod os {
    use super::*;
    use std::fs;

    #[derive(Debug, Clone, PartialEq)]
    pub struct Mount {
        pub dev: String,
        pub at: PathBuf,
        pub fs: String,
        pub source: String,
        pub read_only: bool,
    }

    /// Mount points write spaces and the like as `\040`.
    fn unescape(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let code = (b[i] == b'\\').then(|| s.get(i + 1..i + 4)).flatten().and_then(|o| u8::from_str_radix(o, 8).ok());
            out.push(code.unwrap_or(b[i]));
            i += if code.is_some() { 4 } else { 1 };
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// `36 35 8:17 / /run/media/ana/STICK rw,nosuid shared:1 - vfat /dev/sdb1 rw`
    pub fn parse(mountinfo: &str) -> Vec<Mount> {
        mountinfo
            .lines()
            .filter_map(|l| {
                let (a, b) = l.split_once(" - ")?;
                let a: Vec<&str> = a.split(' ').collect();
                let b: Vec<&str> = b.split(' ').collect();
                let ro = |o: &str| o.split(',').any(|x| x == "ro");
                Some(Mount { dev: a.get(2)?.to_string(), at: PathBuf::from(unescape(a.get(4)?)), fs: b.first()?.to_string(), source: unescape(b.get(1)?), read_only: ro(a.get(5)?) || b.get(2).is_some_and(|o| ro(o)) })
            })
            .collect()
    }

    /// Inside a Flatpak the sandbox has mounts of its own, which look like drives, so there the computer is asked. The
    /// answer is kept for a moment: a page can ask for every backup in a list.
    fn mountinfo() -> String {
        static LAST: std::sync::Mutex<Option<(std::time::Instant, String)>> = std::sync::Mutex::new(None);
        let own = || fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        if !crate::host::flatpak() {
            return own();
        }
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match &*last {
            Some((at, text)) if at.elapsed() < std::time::Duration::from_secs(2) => text.clone(),
            _ => {
                let text = crate::host::read("/proc/self/mountinfo").unwrap_or_else(own);
                *last = Some((std::time::Instant::now(), text.clone()));
                text
            }
        }
    }

    fn mounts() -> Vec<Mount> {
        parse(&mountinfo())
    }

    /// The mount a path is on: the longest match, and of equal ones the last, which hides the others.
    pub fn mount_of<'a>(all: &'a [Mount], path: &Path) -> Option<&'a Mount> {
        all.iter().filter(|m| path.starts_with(&m.at)).max_by_key(|m| m.at.components().count())
    }

    fn is_network(fs: &str) -> bool {
        ["nfs", "nfs4", "cifs", "smb3", "smbfs", "ncpfs", "ceph", "glusterfs", "fuse.glusterfs", "afs", "davfs", "fuse.davfs2", "fuse.sshfs", "fuse.rclone", "fuse.curlftpfs", "fuse.gvfsd-fuse", "fuse.kio-fuse"].contains(&fs)
    }

    /// The names of the block devices a mount is on (several for a btrfs made of more than one).
    fn devices(sys: &Path, m: &Mount) -> Vec<String> {
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
        let mut v: Vec<String> = Vec::new();
        for s in m.source.split(':').filter(|s| s.starts_with("/dev/")) {
            v.extend(fs::canonicalize(s).ok().and_then(|p| name(&p)).or_else(|| name(Path::new(s))));
        }
        // /dev/mapper/luks-1234 is a link to dm-0, but a Flatpak does not see /dev/mapper
        for n in &mut v {
            if !sys.join("class/block").join(&*n).exists() {
                let mapped = fs::read_dir(sys.join("class/block")).into_iter().flatten().flatten().find(|e| line(e.path().join("dm/name")).as_ref() == Some(&*n));
                if let Some(e) = mapped {
                    *n = e.file_name().to_string_lossy().into_owned();
                }
            }
        }
        v.retain(|n| sys.join("class/block").join(n).exists());
        if v.is_empty() && !m.dev.starts_with("0:") {
            v.extend(fs::canonicalize(sys.join("dev/block").join(&m.dev)).ok().and_then(|p| name(&p)));
        }
        if m.fs == "btrfs" {
            for id in fs::read_dir(sys.join("fs/btrfs")).into_iter().flatten().flatten() {
                let all: Vec<String> = fs::read_dir(id.path().join("devices")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
                if all.iter().any(|d| v.contains(d)) {
                    v = all;
                    break;
                }
            }
        }
        v
    }

    /// Follow encryption, LVM and RAID down to the disks, as folders in /sys.
    fn disks(sys: &Path, dev: &str, depth: u8) -> Vec<PathBuf> {
        let Ok(dir) = fs::canonicalize(sys.join("class/block").join(dev)) else { return Vec::new() };
        let below: Vec<String> = fs::read_dir(dir.join("slaves")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        if !below.is_empty() && depth < 8 {
            return below.iter().flat_map(|d| disks(sys, d, depth + 1)).collect();
        }
        if dir.join("partition").exists() { dir.parent().map(Path::to_path_buf).into_iter().collect() } else { vec![dir] }
    }

    fn line(p: PathBuf) -> Option<String> {
        fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    pub fn is_external(disk: &Path) -> bool {
        // eMMC built into a laptop says MMC, a memory card says SD
        disk.components().any(|c| c.as_os_str().to_str().is_some_and(|c| c.strip_prefix("usb").is_some_and(|n| n.starts_with(|x: char| x.is_ascii_digit()))))
            || disk.ancestors().filter_map(|a| line(a.join("removable"))).any(|r| r == "1" || r == "removable")
            || line(disk.join("device/type")).is_some_and(|t| t == "SD")
    }

    /// sdb today can be sdc tomorrow, so a disk goes by its serial number where it has one.
    pub fn identity(disk: &Path) -> String {
        ["wwid", "device/wwid", "device/serial", "device/cid"]
            .iter()
            .find_map(|f| line(disk.join(f)))
            .or_else(|| disk.ancestors().find(|a| a.join("idVendor").exists()).and_then(|a| line(a.join("serial"))))
            .unwrap_or_else(|| disk.file_name().unwrap_or_default().to_string_lossy().into_owned())
    }

    pub fn spot(sys: &Path, m: &Mount) -> Spot {
        if is_network(&m.fs) {
            return Spot { kind: Kind::Network, disks: Vec::new() };
        }
        if m.fs.starts_with("fuse.pcloud") {
            return Spot { kind: Kind::Online, disks: Vec::new() };
        }
        let d: Vec<PathBuf> = devices(sys, m).iter().flat_map(|d| disks(sys, d, 0)).collect();
        let mut ids: Vec<String> = d.iter().map(|d| identity(d)).collect();
        ids.sort();
        ids.dedup();
        let kind = if d.is_empty() {
            Kind::Unknown
        } else if d.iter().any(|d| is_external(d)) {
            Kind::External
        } else {
            Kind::Internal
        };
        Spot { kind, disks: ids }
    }

    pub fn at(path: &Path) -> Spot {
        mount_of(&mounts(), path).map(|m| spot(Path::new("/sys"), m)).unwrap_or_default()
    }

    /// Where the system keeps its own things. Other drives in the computer are shown wherever they are mounted.
    pub fn is_system(at: &Path) -> bool {
        if at == Path::new("/") || at == Path::new("/home") || at.starts_with("/run") && !at.starts_with("/run/media") {
            return true;
        }
        ["/boot", "/efi", "/dev", "/proc", "/sys", "/usr", "/var", "/etc", "/tmp", "/nix", "/gnu", "/snap", "/sysroot", "/ostree", "/root", "/opt", "/lost+found", "/.snapshots", "/home/.snapshots"].iter().any(|s| at.starts_with(s))
    }

    fn writable(p: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        // SAFETY: the string is valid and ends in a zero.
        std::ffi::CString::new(p.as_os_str().as_bytes()).is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK | libc::X_OK) } == 0)
    }

    fn network_name(m: &Mount) -> String {
        let last = m.at.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let server = m.source.trim_start_matches('/').split(['/', ':']).next().unwrap_or("");
        if server.is_empty() || server == last { last } else { format!("{last} on {server}") }
    }

    /// Network folders opened in a GNOME or KDE file manager: `smb-share:server=nas,share=files`
    pub fn gvfs_name(dir: &str) -> Option<String> {
        let (scheme, rest) = dir.split_once(':')?;
        if !["smb-share", "sftp", "dav", "ftp", "nfs", "afp-volume"].contains(&scheme) {
            return None;
        }
        let get = |k: &str| rest.split(',').filter_map(|p| p.split_once('=')).find(|x| x.0 == k).map(|x| x.1.to_string());
        let host = get("server").or_else(|| get("host"))?;
        Some(match get("share").or_else(|| get("volume")) {
            Some(s) => format!("{s} on {host}"),
            None => host,
        })
    }

    pub fn find() -> Vec<Place> {
        let all = mounts();
        let home = dirs::home_dir().and_then(|h| fs::canonicalize(h).ok()).unwrap_or_default();
        let home_mount = mount_of(&all, &home).map(|m| m.at.clone());
        let mut out: Vec<Place> = Vec::new();
        let mut sources: Vec<&str> = Vec::new();
        for m in &all {
            if m.fs == "fuse.gvfsd-fuse" {
                for e in fs::read_dir(&m.at).into_iter().flatten().flatten() {
                    if let Some(name) = gvfs_name(&e.file_name().to_string_lossy()) {
                        let path = e.path();
                        out.push(Place { free: crate::space::free(&path), problem: None, note: None, name, spot: Spot { kind: Kind::Network, disks: Vec::new() }, path });
                    }
                }
                continue;
            }
            if is_system(&m.at) || Some(&m.at) == home_mount.as_ref() || !(m.source.starts_with("/dev/") || is_network(&m.fs) || m.fs == "zfs" || m.fs.starts_with("fuse.pcloud")) || m.source.starts_with("/dev/loop") || ["iso9660", "udf", "squashfs", "swap"].contains(&m.fs.as_str()) {
                continue;
            }
            // hidden by a later mount, or the same drive shown twice
            if mount_of(&all, &m.at).is_none_or(|top| !std::ptr::eq(top, m)) || sources.contains(&m.source.as_str()) || !m.at.is_dir() {
                continue;
            }
            sources.push(&m.source);
            let spot = spot(Path::new("/sys"), m);
            let last = m.at.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let problem = if m.read_only {
                Some("It can only be read, not written.".to_string())
            } else if !writable(&m.at) && !m.at.join(FOLDER).is_dir() {
                Some("You are not allowed to save files on it.".to_string())
            } else {
                None
            };
            out.push(Place { name: if spot.kind == Kind::Network { network_name(m) } else { last }, free: crate::space::free(&m.at), problem, note: ["vfat", "msdos"].contains(&m.fs.as_str()).then_some(FAT), spot, path: m.at.clone() });
        }
        out
    }

    pub fn unopened() -> Vec<String> {
        unopened_in(Path::new("/sys"), &mounts())
    }

    pub fn unopened_in(sys: &Path, mounts: &[Mount]) -> Vec<String> {
        let used: Vec<PathBuf> = mounts.iter().flat_map(|m| devices(sys, m)).flat_map(|d| disks(sys, &d, 0)).collect();
        let mut out = Vec::new();
        for e in fs::read_dir(sys.join("class/block")).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(dir) = fs::canonicalize(e.path()) else { continue };
            // a card reader without a card has the size 0
            let bytes = line(dir.join("size")).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0) * 512;
            if ["sr", "loop", "dm-", "md", "zram", "ram", "fd"].iter().any(|p| name.starts_with(p)) || dir.join("partition").exists() || bytes < 64 << 20 || !is_external(&dir) || used.contains(&dir) {
                continue;
            }
            let model = line(dir.join("device/model")).unwrap_or_else(|| "Drive".into());
            out.push(format!("{model} ({})", crate::core::human(bytes)));
        }
        out.sort();
        out
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetVolumeInformationW(root: *const u16, name: *mut u16, name_len: u32, serial: *mut u32, max: *mut u32, flags: *mut u32, fs: *mut u16, fs_len: u32) -> i32;
        fn CreateFileW(name: *const u16, access: u32, share: u32, security: *const c_void, disposition: u32, flags: u32, template: isize) -> isize;
        fn DeviceIoControl(h: isize, code: u32, input: *const c_void, in_len: u32, output: *mut c_void, out_len: u32, got: *mut u32, overlapped: *mut c_void) -> i32;
        fn CloseHandle(h: isize) -> i32;
        fn SetThreadErrorMode(mode: u32, old: *mut u32) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn text(b: &[u16]) -> String {
        String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
    }

    /// The label and the file system of a drive, when it can be read.
    fn volume(root: &str) -> Option<(String, String, bool)> {
        let (mut name, mut fs, mut flags) = ([0u16; 261], [0u16; 261], 0u32);
        // SAFETY: all buffers are valid for the lengths given; null is allowed for the two numbers not asked for.
        let ok = unsafe {
            SetThreadErrorMode(1, std::ptr::null_mut()); // no "insert a disk" window
            GetVolumeInformationW(wide(root).as_ptr(), name.as_mut_ptr(), 261, std::ptr::null_mut(), std::ptr::null_mut(), &mut flags, fs.as_mut_ptr(), 261)
        };
        (ok != 0).then(|| (text(&name), text(&fs), flags & 0x0008_0000 != 0))
    }

    /// How the disk is connected, whether it says it can be removed, and what to call it. Opened without any access
    /// rights to its contents, which needs no administrator.
    fn device(letter: char) -> Option<(u32, bool, String)> {
        // SAFETY: the name ends in a zero, the buffers are valid for the lengths given, and the handle is closed.
        unsafe {
            let h = CreateFileW(wide(&format!("\\\\.\\{letter}:")).as_ptr(), 0, 3, std::ptr::null(), 3, 0, 0);
            if h == -1 {
                return None;
            }
            let ask = |code: u32, input: &[u32], out: &mut [u32]| {
                let mut got = 0u32;
                DeviceIoControl(h, code, input.as_ptr().cast(), (input.len() * 4) as u32, out.as_mut_ptr().cast(), (out.len() * 4) as u32, &mut got, std::ptr::null_mut()) != 0
            };
            let (mut d, mut n) = ([0u32; 256], [0u32; 3]);
            let described = ask(0x002D_1400, &[0, 0, 0], &mut d); // IOCTL_STORAGE_QUERY_PROPERTY, the device itself
            let numbered = ask(0x002D_1080, &[], &mut n); // IOCTL_STORAGE_GET_DEVICE_NUMBER
            CloseHandle(h);
            if !described {
                return None;
            }
            let bytes: Vec<u8> = d.iter().flat_map(|w| w.to_ne_bytes()).collect();
            // STORAGE_DEVICE_DESCRIPTOR: removable at 10, offset of the serial number at 24, kind of bus at 28
            let serial: String = bytes.get(d[6] as usize..).filter(|_| d[6] != 0).map(|b| b.iter().take_while(|c| **c != 0).map(|c| *c as char).collect::<String>().trim().to_string()).unwrap_or_default();
            let id = if !serial.is_empty() {
                serial
            } else if numbered {
                format!("disk {}", n[1])
            } else {
                return None;
            };
            Some((d[7], bytes[10] != 0, id))
        }
    }

    fn letter_of(path: &Path) -> Option<char> {
        path.to_string_lossy().trim_start_matches("\\\\?\\").chars().next().filter(char::is_ascii_alphabetic).map(|c| c.to_ascii_uppercase())
    }

    fn online_label(label: &str) -> Option<&'static str> {
        [("Google Drive", "Google Drive"), ("pCloud", "pCloud")].iter().find(|x| label.starts_with(x.0)).map(|x| x.1)
    }

    pub fn at(path: &Path) -> Spot {
        let shown = path.to_string_lossy();
        if shown.starts_with("\\\\?\\UNC\\") || (shown.starts_with("\\\\") && !shown.starts_with("\\\\?\\")) {
            return Spot { kind: Kind::Network, disks: Vec::new() };
        }
        letter_of(path).map(spot).unwrap_or_default()
    }

    fn spot(letter: char) -> Spot {
        let root = format!("{letter}:\\");
        // SAFETY: the string ends in a zero.
        let kind = unsafe { GetDriveTypeW(wide(&root).as_ptr()) };
        if kind == 4 {
            return Spot { kind: Kind::Network, disks: Vec::new() };
        }
        if volume(&root).is_some_and(|v| online_label(&v.0).is_some()) {
            return Spot { kind: Kind::Online, disks: Vec::new() };
        }
        match device(letter) {
            // 4 FireWire, 7 USB, 12 and 13 memory cards
            Some((bus, removable, id)) => Spot { kind: if kind == 2 || removable || [4, 7, 12, 13].contains(&bus) { Kind::External } else { Kind::Internal }, disks: vec![id] },
            None if kind == 2 => Spot { kind: Kind::External, disks: Vec::new() },
            None => Spot::default(),
        }
    }

    pub fn find() -> Vec<Place> {
        let home = dirs::home_dir().and_then(|h| letter_of(&h));
        // SAFETY: takes nothing and returns a number.
        let have = unsafe { GetLogicalDrives() };
        let mut out = Vec::new();
        for (i, letter) in ('A'..='Z').enumerate() {
            let root = format!("{letter}:\\");
            // SAFETY: the string ends in a zero.
            if have & (1 << i) == 0 || Some(letter) == home || !matches!(unsafe { GetDriveTypeW(wide(&root).as_ptr()) }, 2..=4) {
                continue;
            }
            let Some((label, fs, read_only)) = volume(&root) else { continue }; // an empty card reader, a locked drive
            let spot = spot(letter);
            let mut path = PathBuf::from(&root);
            if let Some(service) = online_label(&label) {
                // nothing can be saved at the top of Google Drive, only in "My Drive" (its name depends on the language)
                if service == "Google Drive" {
                    let inside: Vec<PathBuf> = std::fs::read_dir(&path).into_iter().flatten().flatten().filter(|e| !e.file_name().to_string_lossy().starts_with(['.', '$'])).map(|e| e.path()).filter(|p| p.is_dir()).collect();
                    match inside.iter().find(|p| p.ends_with("My Drive")).or(inside.first()) {
                        Some(p) => path = p.clone(),
                        None => continue,
                    }
                }
                out.push(Place { name: service.into(), free: crate::space::free(&path), spot, problem: None, note: None, path });
                continue;
            }
            let name = if label.is_empty() { format!("{} ({letter}:)", if spot.kind == Kind::External { "USB drive" } else { "Drive" }) } else { format!("{label} ({letter}:)") };
            out.push(Place { name, free: crate::space::free(&path), problem: read_only.then(|| "It can only be read, not written.".to_string()), note: (fs == "FAT32").then_some(FAT), spot, path });
        }
        out
    }

    pub fn unopened() -> Vec<String> {
        Vec::new() // Windows opens drives by itself
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod os {
    use super::*;

    pub fn at(_path: &Path) -> Spot {
        Spot::default()
    }

    pub fn find() -> Vec<Place> {
        Vec::new()
    }

    pub fn unopened() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_programs_say_where_their_folders_are() {
        let d = dropbox(r#"{"personal":{"path":"/home/ana/Dropbox","host":1},"business":{"path":"/home/ana/Dropbox (Acme)"}}"#);
        assert!(d.contains(&("Dropbox".into(), "/home/ana/Dropbox".into())) && d.contains(&("Dropbox (work)".into(), "/home/ana/Dropbox (Acme)".into())));
        assert!(dropbox("").is_empty() && dropbox("[1]").is_empty());
        assert_eq!(nextcloud("[Accounts]\n0\\Folders\\1\\localPath=/home/ana/Nextcloud/\n0\\Folders\\1\\targetPath=/\n"), [PathBuf::from("/home/ana/Nextcloud")]);
        let home = Path::new("/home/ana");
        assert_eq!(onedrive("", home), home.join("OneDrive"));
        assert_eq!(onedrive("# x\nsync_dir = \"~/Cloud\"\n", home), home.join("Cloud"));
        assert_eq!(onedrive("sync_dir=\"/data/od\"", home), PathBuf::from("/data/od"));
    }

    #[test]
    fn this_computer_is_always_a_place() {
        let home = dirs::home_dir().filter(|h| h.is_dir());
        assert_eq!(find().first().map(|p| p.path.clone()), home);
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::super::os::*;
        use super::*;
        use std::fs;
        use std::os::unix::fs::symlink;

        const MOUNTS: &str = "22 1 0:35 /root / rw,relatime shared:1 - btrfs /dev/nvme0n1p3 rw,subvol=/root\n\
            40 22 0:35 /home /home rw shared:2 - btrfs /dev/nvme0n1p3 rw,subvol=/home\n\
            50 22 8:17 / /run/media/ana/My\\040Stick rw,nosuid shared:3 - vfat /dev/sdb1 rw\n\
            51 22 0:60 / /mnt/nas ro,relatime - cifs //nas/files rw\n\
            52 22 253:0 / /data rw - ext4 /dev/mapper/vg-data rw\n";

        /// A pretend /sys: an internal NVMe drive, a USB stick, a memory card, eMMC, and LVM on two disks.
        fn sys(name: &str) -> PathBuf {
            let r = std::env::temp_dir().join(format!("pb-sys-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&r);
            let put = |p: &str, text: &str| {
                let p = r.join(p);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, text).unwrap();
            };
            for d in ["class/block", "dev/block"] {
                fs::create_dir_all(r.join(d)).unwrap();
            }
            let usb = "devices/pci0/usb2/2-1/2-1:1.0/host6/block/sdb";
            let disks = [("devices/pci0/nvme/nvme0/nvme0n1", "nvme0n1", "nvme0n1p3"), (usb, "sdb", "sdb1"), ("devices/pci1/mmc0/mmc0:1/block/mmcblk0", "mmcblk0", "mmcblk0p1"), ("devices/pci2/mmc1/mmc1:1/block/mmcblk1", "mmcblk1", "mmcblk1p1"), ("devices/pci0/ata1/block/sda", "sda", "sda1"), ("devices/pci0/ata2/block/sdc", "sdc", "sdc1")];
            for (dir, disk, part) in disks {
                put(&format!("{dir}/size"), "31457280\n");
                put(&format!("{dir}/removable"), "0\n");
                put(&format!("{dir}/{part}/partition"), "1\n");
                symlink(r.join(dir), r.join("class/block").join(disk)).unwrap();
                symlink(r.join(dir).join(part), r.join("class/block").join(part)).unwrap();
            }
            put("devices/pci0/nvme/nvme0/nvme0n1/wwid", "eui.1234\n");
            put("devices/pci0/usb2/2-1/idVendor", "0781\n");
            put("devices/pci0/usb2/2-1/serial", "STICK99\n");
            put(&format!("{usb}/device/model"), "Ultra   \n");
            put("devices/pci1/mmc0/mmc0:1/block/mmcblk0/device/type", "MMC\n");
            put("devices/pci2/mmc1/mmc1:1/block/mmcblk1/device/type", "SD\n");
            put("devices/virtual/block/dm-0/size", "1\n");
            for d in ["sda1", "sdc1"] {
                put(&format!("devices/virtual/block/dm-0/slaves/{d}"), "");
            }
            symlink(r.join("devices/virtual/block/dm-0"), r.join("class/block/dm-0")).unwrap();
            symlink(r.join("devices/virtual/block/dm-0"), r.join("dev/block/253:0")).unwrap();
            r
        }

        #[test]
        fn a_folder_belongs_to_the_drive_it_is_really_on() {
            let (all, sys) = (parse(MOUNTS), sys("spot"));
            let on = |p: &str| spot(&sys, mount_of(&all, Path::new(p)).unwrap());
            assert_eq!(on("/home/ana/Documents"), Spot { kind: Kind::Internal, disks: vec!["eui.1234".into()] });
            assert_eq!(on("/etc"), on("/home/ana"), "two mounts of one drive");
            assert_eq!(on("/run/media/ana/My Stick/x"), Spot { kind: Kind::External, disks: vec!["STICK99".into()] });
            assert_eq!(on("/mnt/nas/x").kind, Kind::Network);
            assert!(mount_of(&all, Path::new("/mnt/nas")).unwrap().read_only);
            assert_eq!(on("/data"), Spot { kind: Kind::Internal, disks: vec!["sda".into(), "sdc".into()] }, "LVM on two disks");
            assert_eq!(on("/mnt/nasty").kind, Kind::Internal, "a name that only starts the same is another folder");
            let _ = fs::remove_dir_all(sys);
        }

        #[test]
        fn memory_cards_are_removable_and_built_in_flash_is_not() {
            let sys = sys("mmc");
            let disk = |n: &str| fs::canonicalize(sys.join("class/block").join(n)).unwrap();
            assert!(!is_external(&disk("mmcblk0")) && is_external(&disk("mmcblk1")));
            assert!(is_external(&disk("sdb")) && !is_external(&disk("sda")));
            let _ = fs::remove_dir_all(sys);
        }

        #[test]
        fn a_drive_that_is_plugged_in_but_not_opened_is_mentioned() {
            let sys = sys("closed");
            let all = parse(MOUNTS);
            assert_eq!(unopened_in(&sys, &all), ["Drive (15.0 GB)"], "the memory card; the stick is open");
            assert_eq!(unopened_in(&sys, &all[..2]).len(), 2);
            assert!(unopened_in(&sys, &all[..2])[1].starts_with("Ultra (15.0 GB)"));
            let _ = fs::remove_dir_all(sys);
        }

        #[test]
        fn system_folders_are_not_offered() {
            for s in ["/", "/home", "/boot/efi", "/run/user/1000/doc", "/var/lib/x", "/nix/store"] {
                assert!(is_system(Path::new(s)), "{s}");
            }
            for s in ["/run/media/ana/STICK", "/media/ana/STICK", "/mnt/backup", "/data", "/home/ana/nas"] {
                assert!(!is_system(Path::new(s)), "{s}");
            }
            assert_eq!(gvfs_name("smb-share:server=nas,share=files").as_deref(), Some("files on nas"));
            assert_eq!(gvfs_name("google-drive:host=gmail.com,user=ana"), None);
        }
    }
}
