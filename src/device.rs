//! What kind of computer this is, and the steps that usually follow a restore on it.
//!
//! Detection only reads system files, and asks Windows one question about its power supply.
//! The steps are advice. Carryall never runs them: every command is printed for you to read and
//! run yourself, and a command that changes this computer is marked as such.
//!
//! The advice comes from the post-install guides collected in `docs/research/post-install-notes.md`.

use crate::apps::{self, Distro, Os};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

/// Which family of package manager this computer uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Windows,
    Apt,
    Dnf,
    Pacman,
    Zypper,
    Other,
}

/// What Carryall can tell about this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub windows: bool,
    pub distro_id: String,
    pub distro_name: String,
    pub family: Family,
    /// Linux running inside WSL.
    pub wsl: bool,
    /// A battery is present.
    pub laptop: bool,
    /// Linux: an NVIDIA graphics card is on the PCI bus.
    pub nvidia: bool,
    /// Linux: a Windows partition is here (EFI boot files for Windows, or an NTFS volume is mounted).
    pub windows_partitions: bool,
}

/// One step on the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub title: String,
    pub detail: String,
    /// A command for you to read and run. Carryall does not run it.
    pub command: Option<String>,
    /// Running `command` changes this computer: packages, settings, boot or disk state.
    pub changes: bool,
    /// Where the advice comes from.
    pub source: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub title: &'static str,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checklist {
    pub profile: Profile,
    pub groups: Vec<Group>,
}

impl Step {
    fn new(title: &str, detail: &str) -> Self {
        Step { title: title.into(), detail: detail.into(), command: None, changes: false, source: None }
    }
    fn run(mut self, command: &str) -> Self {
        self.command = Some(command.into());
        self
    }
    fn modifies(mut self) -> Self {
        self.changes = true;
        self
    }
    fn see(mut self, url: &'static str) -> Self {
        self.source = Some(url);
        self
    }
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// What this computer is like. Reads files only; the one Windows call only reads the power status.
pub fn detect() -> Profile {
    let d = apps::distro();
    let windows = apps::this_os() == Os::Windows;
    let wsl = apps::in_wsl();
    // Inside WSL the hardware belongs to Windows: WSL shows the host's battery, and the graphics driver is
    // Windows'. So only Windows' own steps apply to the hardware, and the Linux hardware checks are skipped.
    let linux_hardware = !windows && !wsl;
    Profile {
        windows,
        distro_name: if d.name.is_empty() { std::env::consts::OS.to_string() } else { d.name.clone() },
        family: family_of(&d, windows),
        distro_id: d.id,
        wsl,
        laptop: if windows { windows_has_battery() } else { linux_hardware && linux_has_battery() },
        nvidia: linux_hardware && linux_has_nvidia(),
        windows_partitions: linux_hardware && (Path::new("/boot/efi/EFI/Microsoft").is_dir() || has_ntfs_mount(&fs::read_to_string("/proc/mounts").unwrap_or_default())),
    }
}

/// The detected profile and its checklist, worked out once per run.
pub fn this_computer() -> &'static Checklist {
    static THIS: OnceLock<Checklist> = OnceLock::new();
    THIS.get_or_init(|| {
        let profile = detect();
        let groups = checklist(&profile);
        Checklist { profile, groups }
    })
}

pub fn family_of(d: &Distro, windows: bool) -> Family {
    if windows {
        return Family::Windows;
    }
    let is = |name: &str| d.id == name || d.id_like.iter().any(|l| l == name);
    if is("debian") || is("ubuntu") {
        Family::Apt
    } else if is("fedora") || is("rhel") {
        Family::Dnf
    } else if is("arch") {
        Family::Pacman
    } else if is("suse") || d.id.starts_with("opensuse") || d.id == "sles" {
        Family::Zypper
    } else {
        Family::Other
    }
}

/// Windows reports BatteryFlag 128 for "no system battery" and 255 for "unknown".
// Only the Windows power check calls this outside tests, so other builds would warn that it is unused.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn battery_flag_means_battery(flag: u8) -> bool {
    flag & 128 == 0 && flag != 255
}

#[cfg(windows)]
fn windows_has_battery() -> bool {
    #[repr(C)]
    #[derive(Default)]
    #[allow(dead_code)] // the call fills every field; only the battery flag is read
    struct PowerStatus {
        ac_line: u8,
        battery_flag: u8,
        battery_percent: u8,
        reserved: u8,
        battery_life: u32,
        battery_full_life: u32,
    }
    unsafe extern "system" {
        fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
    }
    let mut s = PowerStatus::default();
    // SAFETY: the struct has the layout of SYSTEM_POWER_STATUS, and the call only writes into it.
    let ok = unsafe { GetSystemPowerStatus(&mut s) } != 0;
    ok && battery_flag_means_battery(s.battery_flag)
}

#[cfg(not(windows))]
fn windows_has_battery() -> bool {
    false
}

/// Each power-supply entry has a `type` file: "Battery", "Mains", "USB" and so on.
pub fn is_battery_type(s: &str) -> bool {
    s.trim() == "Battery"
}

fn linux_has_battery() -> bool {
    fs::read_dir("/sys/class/power_supply")
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| fs::read_to_string(e.path().join("type")).is_ok_and(|t| is_battery_type(&t)))
}

/// PCI vendor 0x10de is NVIDIA; class 0x03xx is a display controller (0x04xx is audio on the same card).
pub fn is_nvidia_display(vendor: &str, class: &str) -> bool {
    vendor.trim() == "0x10de" && class.trim().starts_with("0x03")
}

fn linux_has_nvidia() -> bool {
    fs::read_dir("/sys/bus/pci/devices").into_iter().flatten().flatten().any(|e| {
        let p = e.path();
        is_nvidia_display(&fs::read_to_string(p.join("vendor")).unwrap_or_default(), &fs::read_to_string(p.join("class")).unwrap_or_default())
    })
}

/// Lines of /proc/mounts are "device mountpoint fstype options dump pass".
pub fn has_ntfs_mount(mounts: &str) -> bool {
    mounts.lines().any(|l| matches!(l.split_whitespace().nth(2), Some("ntfs" | "ntfs3" | "fuseblk")))
}

// ---------------------------------------------------------------------------
// The checklist
// ---------------------------------------------------------------------------

pub fn checklist(p: &Profile) -> Vec<Group> {
    let mut groups = vec![Group { title: "Everyone", steps: everyone() }];
    if p.windows {
        groups.push(Group { title: "Windows", steps: windows_steps() });
    } else {
        groups.push(Group { title: "Linux", steps: linux_steps(p) });
    }
    if p.laptop {
        groups.push(Group { title: "Laptop", steps: laptop_steps(p.windows) });
    }
    if p.nvidia {
        groups.push(Group { title: "NVIDIA graphics", steps: nvidia_steps(p) });
    }
    if !p.windows && p.windows_partitions {
        groups.push(Group { title: "Dual boot", steps: dual_boot_steps() });
    }
    if p.wsl {
        groups.push(Group { title: "WSL", steps: wsl_steps() });
    }
    groups
}

fn everyone() -> Vec<Step> {
    vec![
        Step::new(
            "Check the backup file",
            "Checks the backup against its checksums before you rely on it. Restoring does not change the backup file.",
        )
        .run("carryall verify <backup file>"),
        Step::new(
            "See the apps from the old computer",
            "Lists the apps that were on the old computer, with the same app or an alternative for this one. It installs nothing by itself.",
        )
        .run("carryall apps plan --from <backup file> --check"),
    ]
}

fn windows_steps() -> Vec<Step> {
    vec![
        Step::new("Windows Update", "Settings > Windows Update. Restart, then check again until nothing new appears."),
        Step::new(
            "Drivers",
            "Device Manager (right-click Start) marks missing drivers with a yellow icon. Install the graphics and chipset drivers from the maker's website, not from a driver updater.",
        ),
        Step::new(
            "Sign-in and encryption",
            "Set up Windows Hello under Settings > Accounts > Sign-in options. Under Privacy & security > Device encryption, check that it is on and keep the recovery key somewhere safe.",
        ),
        Step::new(
            "WSL, for Linux tools here",
            "Installs WSL, with Ubuntu by default. Run it once in a terminal opened as administrator. Skip it if you do not need Linux tools on this PC.",
        )
        .run("wsl --install")
        .modifies()
        .see("https://learn.microsoft.com/windows/wsl/install"),
        Step::new(
            "Fast Startup (only if this PC also runs Linux)",
            "Fast Startup leaves the Windows disk hibernated, so Linux can only read it. This command turns Fast Startup off, and hibernation with it.",
        )
        .run("powercfg /h off")
        .modifies()
        .see("https://manpages.debian.org/man/8/ntfs-3g"),
    ]
}

fn linux_steps(p: &Profile) -> Vec<Step> {
    let mut s = Vec::new();
    match p.family {
        Family::Apt => s.push(
            Step::new("Update the system", "Refreshes the package lists, then upgrades everything.")
                .run("sudo apt update && sudo apt full-upgrade")
                .modifies(),
        ),
        Family::Dnf => s.push(
            Step::new("Update the system", "Upgrades everything, refreshing the metadata first.").run("sudo dnf upgrade --refresh").modifies(),
        ),
        Family::Pacman => s.push(
            Step::new("Update the system", "Upgrades everything. Arch expects full upgrades, not partial ones.").run("sudo pacman -Syu").modifies(),
        ),
        Family::Zypper => s.push(
            Step::new("Update the system", "On openSUSE Tumbleweed this upgrades the distribution. On Leap, use sudo zypper up instead.")
                .run("sudo zypper dup")
                .modifies(),
        ),
        Family::Windows | Family::Other => {}
    }
    s.push(
        Step::new(
            "Add Flathub",
            "Flathub has apps that the distro does not ship. It needs the flatpak package: sudo apt install flatpak (Debian, Ubuntu), sudo dnf install flatpak (Fedora), sudo pacman -S flatpak (Arch). Mint already has Flathub; check with flatpak remote-list.",
        )
        .run("flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo")
        .modifies()
        .see("https://flathub.org/setup"),
    );
    if p.distro_id == "ubuntu" {
        s.push(
            Step::new(
                "Firefox here is a snap",
                "Ubuntu's firefox package only installs a snap wrapper. The Flathub build is an alternative. This step is optional.",
            )
            .run("flatpak install flathub org.mozilla.firefox")
            .modifies()
            .see("https://en.ubunlog.com/things-to-do-after-installing-ubuntu-24-04-noble-numbat/"),
        );
    }
    if p.distro_id == "debian" {
        s.push(Step::new(
            "Contrib for some apps",
            "Lutris and torbrowser-launcher are in Debian's contrib section, which a stock install leaves off. Add contrib to your apt sources to install them with apt, or use Flatpak instead.",
        ));
    }
    if p.distro_id == "fedora" {
        s.push(
            Step::new(
                "Turn on RPM Fusion",
                "Fedora leaves out some software, including NVIDIA drivers and extra codecs. Follow the RPM Fusion instructions for Free and Nonfree.",
            )
            .see("https://rpmfusion.org/Configuration"),
        );
        s.push(
            Step::new(
                "Full ffmpeg",
                "Fedora's ffmpeg lacks some codecs, so many videos will not play. Once RPM Fusion is on, swap in the full build.",
            )
            .run("sudo dnf swap ffmpeg-free ffmpeg --allowerasing")
            .modifies()
            .see("https://debugpoint.com/10-things-to-do-fedora-44-after-install"),
        );
    }
    if p.family == Family::Pacman {
        s.push(
            Step::new(
                "Tools for the AUR",
                "Needed before an AUR helper such as yay or paru. Install the helper from its own page.",
            )
            .run("sudo pacman -S --needed base-devel git")
            .modifies()
            .see("https://wiki.archlinux.org/title/Arch_Handbook"),
        );
        s.push(
            Step::new(
                "Multilib for Steam",
                "Steam and many game libraries are 32-bit and live in the multilib repository. In /etc/pacman.conf, uncomment the [multilib] section, or add it with Include = /etc/pacman.d/mirrorlist. Then run the update above.",
            )
            .see("https://wiki.archlinux.org/title/Official_repositories"),
        );
    }
    s
}

fn laptop_steps(windows: bool) -> Vec<Step> {
    if windows {
        vec![Step::new(
            "Laptop software",
            "Install the laptop maker's power, touchpad and hotkey software from its support page, after the Windows updates.",
        )]
    } else {
        vec![
            Step::new(
                "One power manager",
                "TLP and power-profiles-daemon conflict, so run only one of them. This command shows which one is running.",
            )
            .run("systemctl is-active tlp power-profiles-daemon")
            .see("https://linrunner.de/tlp/faq/ppd.html"),
            Step::new(
                "Fingerprint reader",
                "If the laptop has one, install fprintd from your distro first, then enroll a finger with this command.",
            )
            .run("fprintd-enroll")
            .modifies()
            .see("https://linuxjunkies.org/guides/linux-laptop-setup-checklist"),
        ]
    }
}

fn nvidia_steps(p: &Profile) -> Vec<Step> {
    let mut s = vec![
        Step::new(
            "Check Secure Boot",
            "If it says enabled, the driver has to be signed. At restart a blue MOK screen may ask you to enroll a key: choose Enroll MOK and follow the prompts.",
        )
        .run("mokutil --sb-state")
        .see("https://documentation.ubuntu.com/security/docs/security-features/platform-protections/secure-boot/"),
    ];
    match p.distro_id.as_str() {
        "ubuntu" => {
            s.push(Step::new("List the drivers", "Shows the drivers Ubuntu recommends for this card.").run("ubuntu-drivers devices"));
            s.push(
                Step::new("Install the driver", "Installs the recommended driver. Restart afterwards.")
                    .run("sudo ubuntu-drivers install")
                    .modifies(),
            );
        }
        "fedora" => s.push(
            Step::new(
                "Install the driver",
                "After RPM Fusion is on. This builds the driver for your kernel, which can take a few minutes. Restart afterwards.",
            )
            .run("sudo dnf install akmod-nvidia")
            .modifies()
            .see("https://github.com/fady-saied/Nvidia-Fedora-Guide"),
        ),
        _ if p.family == Family::Pacman => s.push(
            Step::new(
                "Install the driver",
                "Use the NVIDIA package that matches your kernel. The ArchWiki NVIDIA page lists them.",
            )
            .see("https://wiki.archlinux.org/title/NVIDIA"),
        ),
        _ => s.push(Step::new("Install the driver", "Use your distro's NVIDIA driver package, and follow its documentation.")),
    }
    s.push(
        Step::new("Check the driver", "After the restart. If this prints your card and a driver version, the driver works.").run("nvidia-smi"),
    );
    s
}

fn dual_boot_steps() -> Vec<Step> {
    vec![
        Step::new(
            "Clock",
            "Windows keeps the hardware clock in local time and Linux keeps it in UTC, so one of them shows the wrong time after you switch. If Windows shows the wrong time, run the command. Check first with plain timedatectl: it says whether the clock is local. The command makes Linux use local time and leaves Windows alone. To undo it, run the same command with 0 in place of 1.",
        )
        .run("sudo timedatectl set-local-rtc 1 --adjust-system-clock")
        .modifies()
        .see("https://itsfoss.com/wrong-time-dual-boot/"),
        Step::new(
            "Windows drives",
            "Before you write to a Windows drive, shut Windows down fully, not a restart with Fast Startup, so the drive is not left hibernated. If Linux refuses to write to it, do not force it: run chkdsk in Windows.",
        )
        .see("https://docs.kernel.org/6.12/filesystems/ntfs3.html"),
    ]
}

fn wsl_steps() -> Vec<Step> {
    vec![
        Step::new(
            "systemd",
            "Current Ubuntu on WSL starts systemd by default. If this does not say running, add [boot] and systemd=true to /etc/wsl.conf, then run wsl --shutdown in Windows.",
        )
        .run("systemctl is-system-running")
        .see("https://learn.microsoft.com/windows/wsl/systemd"),
        Step::new(
            "Export the distro before big changes",
            "Run this in Windows, not inside WSL. Restore the file later with wsl --import. wsl --unregister deletes the distro and everything in it, so do not run it casually.",
        )
        .run("wsl --export <distro> <file.tar>")
        .see("https://learn.microsoft.com/windows/wsl/basic-commands"),
    ]
}

// ---------------------------------------------------------------------------
// Text for the command line
// ---------------------------------------------------------------------------

/// What was found, in a few words. Empty when nothing needs extra steps.
pub fn found_summary(p: &Profile) -> String {
    let mut v = Vec::new();
    if p.wsl {
        v.push("running under WSL, so Windows owns the hardware");
    }
    if p.laptop {
        v.push("a battery (laptop)");
    }
    if p.nvidia {
        v.push("NVIDIA graphics");
    }
    if p.windows_partitions {
        v.push("Windows on this disk");
    }
    v.join(", ")
}

pub fn text(c: &Checklist) -> String {
    let p = &c.profile;
    let found = found_summary(p);
    let mut out = format!("This computer: {}\n", p.distro_name);
    let found_text = if found.is_empty() { "nothing that needs extra steps" } else { found.as_str() };
    out.push_str(&format!("Found: {found_text}\n\n"));
    out.push_str("Carryall never runs these steps. Read each one, then run it yourself if it applies.\n");
    out.push_str("\"changes this computer\" marks a command that changes packages, settings or a disk.\n");
    for g in &c.groups {
        out.push_str(&format!("\n{}\n", g.title));
        for (i, s) in g.steps.iter().enumerate() {
            out.push_str(&format!("  {}. {}\n", i + 1, s.title));
            out.push_str(&format!("     {}\n", s.detail));
            if let Some(cmd) = &s.command {
                let mark = if s.changes { "   (changes this computer)" } else { "" };
                out.push_str(&format!("     run: {cmd}{mark}\n"));
            }
            if let Some(src) = s.source {
                out.push_str(&format!("     more: {src}\n"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distro(id: &str, like: &[&str]) -> Distro {
        Distro { id: id.into(), id_like: like.iter().map(|s| s.to_string()).collect(), name: id.into() }
    }

    fn linux(id: &str, family: Family) -> Profile {
        Profile {
            windows: false,
            distro_id: id.into(),
            distro_name: id.into(),
            family,
            wsl: false,
            laptop: false,
            nvidia: false,
            windows_partitions: false,
        }
    }

    fn all_commands(groups: &[Group]) -> Vec<String> {
        groups.iter().flat_map(|g| g.steps.iter()).filter_map(|s| s.command.clone()).collect()
    }

    fn titles(groups: &[Group]) -> Vec<&'static str> {
        groups.iter().map(|g| g.title).collect()
    }

    fn samples() -> Vec<Profile> {
        let windows = Profile { windows: true, distro_id: "windows".into(), distro_name: "Windows 11".into(), family: Family::Windows, laptop: true, ..linux("windows", Family::Windows) };
        let ubuntu_wsl = Profile { wsl: true, ..linux("ubuntu", Family::Apt) };
        let ubuntu_full = Profile { laptop: true, nvidia: true, windows_partitions: true, ..linux("ubuntu", Family::Apt) };
        let fedora = Profile { nvidia: true, ..linux("fedora", Family::Dnf) };
        let arch = linux("arch", Family::Pacman);
        let debian = linux("debian", Family::Apt);
        let suse = linux("opensuse-tumbleweed", Family::Zypper);
        let other = linux("alpine", Family::Other);
        vec![windows, ubuntu_wsl, ubuntu_full, fedora, arch, debian, suse, other]
    }

    #[test]
    fn families_from_os_release() {
        assert_eq!(family_of(&distro("ubuntu", &["debian"]), false), Family::Apt);
        assert_eq!(family_of(&distro("linuxmint", &["ubuntu", "debian"]), false), Family::Apt);
        assert_eq!(family_of(&distro("almalinux", &["rhel", "centos", "fedora"]), false), Family::Dnf);
        assert_eq!(family_of(&distro("fedora", &[]), false), Family::Dnf);
        assert_eq!(family_of(&distro("endeavouros", &["arch"]), false), Family::Pacman);
        assert_eq!(family_of(&distro("opensuse-tumbleweed", &["suse", "opensuse"]), false), Family::Zypper);
        assert_eq!(family_of(&distro("alpine", &[]), false), Family::Other);
        assert_eq!(family_of(&distro("windows", &[]), true), Family::Windows);
    }

    #[test]
    fn sysfs_and_mount_parsing() {
        assert!(is_battery_type("Battery\n"));
        assert!(!is_battery_type("Mains\n"));
        assert!(is_nvidia_display("0x10de\n", "0x030200\n"));
        assert!(!is_nvidia_display("0x10de\n", "0x040300\n"), "NVIDIA audio on the same card is not a graphics card");
        assert!(!is_nvidia_display("0x8086\n", "0x030000\n"));
        assert!(has_ntfs_mount("/dev/sda3 /mnt/windows ntfs3 rw,relatime 0 0\n"));
        assert!(!has_ntfs_mount("/dev/sda1 /boot/efi vfat rw 0 0\nC:/ /mnt/c 9p rw 0 0\n"));
    }

    #[test]
    fn windows_battery_flags() {
        assert!(battery_flag_means_battery(1), "high charge");
        assert!(battery_flag_means_battery(8), "charging");
        assert!(battery_flag_means_battery(0));
        assert!(!battery_flag_means_battery(128), "no system battery");
        assert!(!battery_flag_means_battery(255), "unknown");
    }

    #[test]
    fn laptop_with_nvidia_and_dual_boot_gets_its_groups() {
        let groups = checklist(&samples()[2]);
        assert_eq!(titles(&groups), ["Everyone", "Linux", "Laptop", "NVIDIA graphics", "Dual boot"]);
        let cmds = all_commands(&groups);
        assert!(cmds.iter().any(|c| c == "sudo timedatectl set-local-rtc 1 --adjust-system-clock"));
        assert!(cmds.iter().any(|c| c == "sudo ubuntu-drivers install"));
    }

    #[test]
    fn wsl_on_ubuntu_gets_systemd_and_firefox_advice() {
        let groups = checklist(&samples()[1]);
        assert_eq!(titles(&groups), ["Everyone", "Linux", "WSL"]);
        let linux = groups.iter().find(|g| g.title == "Linux").unwrap();
        assert!(linux.steps.iter().any(|s| s.title == "Firefox here is a snap"));
        assert!(all_commands(&groups).iter().any(|c| c == "systemctl is-system-running"));
    }

    #[test]
    fn windows_checklist_has_its_own_steps() {
        let groups = checklist(&samples()[0]);
        assert_eq!(titles(&groups), ["Everyone", "Windows", "Laptop"]);
        let fast = groups[1].steps.iter().find(|s| s.command.as_deref() == Some("powercfg /h off")).expect("Fast Startup step");
        assert!(fast.changes);
    }

    #[test]
    fn fedora_and_arch_specific_steps() {
        let fedora = checklist(&samples()[3]);
        assert!(all_commands(&fedora).iter().any(|c| c == "sudo dnf swap ffmpeg-free ffmpeg --allowerasing"));
        assert!(all_commands(&fedora).iter().any(|c| c == "sudo dnf install akmod-nvidia"));
        let arch = checklist(&samples()[4]);
        let linux = arch.iter().find(|g| g.title == "Linux").unwrap();
        assert!(linux.steps.iter().any(|s| s.title == "Multilib for Steam"));
        assert!(all_commands(&arch).iter().any(|c| c == "sudo pacman -Syu"));
    }

    #[test]
    fn commands_that_change_something_are_marked() {
        for p in samples() {
            for c in checklist(&p).iter().flat_map(|g| g.steps.iter()) {
                let Some(cmd) = &c.command else { continue };
                let changing = cmd.contains("sudo ")
                    || cmd.contains("install")
                    || cmd.contains("enroll")
                    || cmd.contains("remote-add")
                    || cmd.contains("powercfg /h off")
                    || cmd.contains("set-local-rtc 1");
                if changing {
                    assert!(c.changes, "not marked as changing this computer: {cmd}");
                }
            }
        }
    }

    #[test]
    fn no_step_suggests_something_destructive() {
        for p in samples() {
            for cmd in all_commands(&checklist(&p)) {
                for bad in ["unregister", "hiberfile", " rm ", "--remove", "mkfs", "--clear-dirty", "--force"] {
                    assert!(!cmd.contains(bad), "destructive command suggested: {cmd}");
                }
            }
        }
    }

    #[test]
    fn text_names_the_commands_and_the_rule() {
        let c = Checklist { profile: samples()[2].clone(), groups: checklist(&samples()[2]) };
        let t = text(&c);
        assert!(t.contains("Carryall never runs these steps"));
        assert!(t.contains("run: sudo timedatectl set-local-rtc 1 --adjust-system-clock   (changes this computer)"));
        assert!(t.contains("run: mokutil --sb-state\n"), "read-only commands are not marked");
    }
}
