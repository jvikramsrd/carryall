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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Family {
    Windows,
    Apt,
    Dnf,
    Pacman,
    Zypper,
    #[default]
    Other,
}

/// What Carryall can tell about this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    /// Linux: a Windows partition is here (a partition only Windows makes, its boot files, or a mounted NTFS volume).
    pub windows_partitions: bool,
    /// Based on Ubuntu (Mint, Pop!_OS, Zorin and others), or Ubuntu itself.
    pub ubuntu_based: bool,
    /// Arch with the Omarchy desktop, which updates itself in its own way.
    pub omarchy: bool,
    /// One read-only image: Fedora Silverblue, Kinoite, Bazzite and others.
    pub image_based: bool,
    pub systemd: bool,
    pub uefi: bool,
    pub selinux: bool,
    pub has_fwupd: bool,
    // what is already set up, so nobody is told to do it again
    pub has_flatpak: bool,
    pub has_flathub: bool,
    pub has_rpmfusion: bool,
    pub has_epel: bool,
    pub has_aur_helper: bool,
    pub has_multilib: bool,
    pub nvidia_works: bool,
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
    let text = |p: &str| fs::read_to_string(p).unwrap_or_default();
    let there = |p: &str| Path::new(p).exists();
    let on_path = |program: &str| std::env::var_os("PATH").is_some_and(|v| std::env::split_paths(&v).any(|d| d.join(program).is_file()));
    Profile {
        ubuntu_based: d.id == "ubuntu" || d.id_like.iter().any(|l| l == "ubuntu"),
        omarchy: d.name.contains("Omarchy"),
        image_based: !windows && apps::image_based(),
        systemd: there("/run/systemd/system"),
        uefi: linux_hardware && there("/sys/firmware/efi"),
        selinux: !windows && there("/sys/fs/selinux/enforce"),
        has_fwupd: linux_hardware && on_path("fwupdmgr"),
        has_flatpak: !windows && on_path("flatpak"),
        has_flathub: !windows && (has_flathub(&text("/var/lib/flatpak/repo/config")) || dirs::data_dir().is_some_and(|h| has_flathub(&fs::read_to_string(h.join("flatpak/repo/config")).unwrap_or_default()))),
        has_rpmfusion: there("/etc/yum.repos.d/rpmfusion-free.repo"),
        has_epel: there("/etc/yum.repos.d/epel.repo") || fs::read_dir("/etc/yum.repos.d").is_ok_and(|d| d.flatten().any(|f| f.file_name().to_string_lossy().starts_with("oracle-epel"))),
        has_aur_helper: !windows && (on_path("yay") || on_path("paru")),
        has_multilib: has_multilib(&text("/etc/pacman.conf")),
        nvidia_works: linux_hardware && there("/proc/driver/nvidia/version"),
        windows,
        distro_name: if d.name.is_empty() { std::env::consts::OS.to_string() } else { d.name.clone() },
        family: family_of(&d, windows),
        distro_id: d.id,
        wsl,
        laptop: if windows { windows_has_battery() } else { linux_hardware && linux_has_battery() },
        nvidia: linux_hardware && linux_has_nvidia(),
        windows_partitions: linux_hardware && linux_has_windows(),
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

/// Several distros (Fedora among them) let only root look into the EFI partition, so its files alone would miss Windows.
/// The names of partitions are readable by everyone, and only Windows Setup makes one with this name.
fn linux_has_windows() -> bool {
    fs::read_dir("/dev/disk/by-partlabel").into_iter().flatten().flatten().any(|e| is_windows_partition(&e.file_name().to_string_lossy()))
        || ["/boot/efi", "/efi", "/boot"].iter().any(|d| Path::new(d).join("EFI/Microsoft").is_dir())
        || has_ntfs_mount(&fs::read_to_string("/proc/mounts").unwrap_or_default())
}

/// udev writes a space in a partition name as `\x20`.
pub fn is_windows_partition(label: &str) -> bool {
    label.replace("\\x20", " ") == "Microsoft reserved partition"
}

pub fn has_flathub(repo_config: &str) -> bool {
    repo_config.lines().any(|l| l.trim() == "[remote \"flathub\"]")
}

pub fn has_multilib(pacman_conf: &str) -> bool {
    pacman_conf.lines().any(|l| l.trim() == "[multilib]")
}

/// Lines of /proc/mounts are "device mountpoint fstype options dump pass".
pub fn has_ntfs_mount(mounts: &str) -> bool {
    mounts.lines().any(|l| matches!(l.split_whitespace().nth(2), Some("ntfs" | "ntfs3")))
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
        groups.push(Group { title: "Laptop", steps: laptop_steps(p) });
    }
    if p.nvidia {
        groups.push(Group { title: "NVIDIA graphics", steps: nvidia_steps(p) });
    }
    if !p.windows && p.windows_partitions {
        groups.push(Group { title: "Dual boot", steps: dual_boot_steps(p) });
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

/// The command that installs a package here, for the families where it is certain.
fn install(p: &Profile, package: &str) -> Option<String> {
    Some(match p.family {
        _ if p.image_based => return None,
        Family::Apt => format!("sudo apt install {package}"),
        Family::Dnf => format!("sudo dnf install {package}"),
        Family::Pacman => format!("sudo pacman -S --needed {package}"),
        Family::Zypper => format!("sudo zypper install {package}"),
        Family::Windows | Family::Other => match p.distro_id.as_str() {
            "alpine" => format!("doas apk add {package}"),
            "void" => format!("sudo xbps-install -S {package}"),
            "solus" => format!("sudo eopkg install {package}"),
            _ => return None,
        },
    })
}

fn update_step(p: &Profile) -> Option<Step> {
    let step = |detail: &str, cmd: &str| Some(Step::new("Update the system", detail).run(cmd).modifies());
    if p.image_based {
        return step("Downloads the newest system image. It is used after the next restart, and the old one stays available in the boot menu.", "rpm-ostree upgrade");
    }
    if p.omarchy {
        return Some(
            Step::new("Update the system", "Use Update > Omarchy in the Omarchy menu (Super + Alt + Space). It also runs Omarchy's own migrations, which updating with pacman alone would skip.")
                .see("https://learn.omacom.io/2/the-omarchy-manual/68/updates"),
        );
    }
    match (p.family, p.distro_id.as_str()) {
        (Family::Apt, _) => step("Refreshes the package lists, then upgrades everything.", "sudo apt update && sudo apt full-upgrade"),
        (Family::Dnf, _) => step("Upgrades everything, refreshing the metadata first.", "sudo dnf upgrade --refresh"),
        (Family::Pacman, _) => step("Upgrades everything. Arch expects full upgrades, not partial ones.", "sudo pacman -Syu"),
        (Family::Zypper, "opensuse-tumbleweed" | "opensuse-slowroll") => step("This distro is upgraded as a whole, so dup (distribution upgrade) is the normal update.", "sudo zypper dup"),
        (Family::Zypper, _) => step("Refreshes the repositories and installs all updates.", "sudo zypper refresh && sudo zypper update"),
        (_, "alpine") => step("Refreshes the package index, then upgrades everything.", "doas apk upgrade --update-cache"),
        (_, "void") => step("Run it again if it only updated xbps itself the first time.", "sudo xbps-install -Su"),
        (_, "gentoo") => step("Fetches the newest package tree, then updates everything. This compiles, so it can take hours.", "sudo emaint --auto sync && sudo emerge --ask --update --deep --newuse @world"),
        (_, "nixos") => step("Fetches the newest channel and builds your configuration with it.", "sudo nixos-rebuild switch --upgrade"),
        (_, "solus") => step("Upgrades everything.", "sudo eopkg upgrade"),
        _ => None,
    }
}

const FLATHUB: &str = "flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo";

fn linux_steps(p: &Profile) -> Vec<Step> {
    let mut s: Vec<Step> = update_step(p).into_iter().collect();
    if p.has_fwupd {
        s.push(
            Step::new("Firmware updates", "Lists newer firmware for the mainboard, SSD and docks, if their makers offer it. Install it with fwupdmgr update, on mains power.")
                .run("fwupdmgr get-updates")
                .see("https://fwupd.org/"),
        );
    }
    if !p.has_flatpak {
        let detail = "Flatpak brings apps that the distro does not ship. Restart afterwards, so the apps show up in the menu.";
        match install(p, "flatpak") {
            Some(cmd) => s.push(Step::new("Install Flatpak", detail).run(&cmd).modifies().see("https://flathub.org/setup")),
            None => s.push(Step::new("Install Flatpak", detail).see("https://flathub.org/setup")),
        }
    }
    if !p.has_flathub {
        s.push(Step::new("Add Flathub", "Flathub is where most Flatpak apps are.").run(FLATHUB).modifies().see("https://flathub.org/setup"));
    }
    if p.selinux {
        s.push(
            Step::new(
                "SELinux labels of restored keys",
                "Only if you restored SSH keys and want to log in to this computer with them. It gives the files the labels the SSH server expects; without them it can refuse a key that is correct.",
            )
            .run("restorecon -Rv ~/.ssh")
            .modifies()
            .see("https://docs.fedoraproject.org/en-US/quick-docs/selinux-getting-started/"),
        );
    }
    if p.distro_id == "ubuntu" {
        s.push(
            Step::new("Firefox here is a snap", "Ubuntu's firefox package only installs a snap wrapper. The Flathub build is an alternative. This step is optional.")
                .run("flatpak install flathub org.mozilla.firefox")
                .modifies()
                .see("https://support.mozilla.org/en-US/kb/install-firefox-linux"),
        );
    }
    if p.distro_id == "debian" {
        s.push(
            Step::new(
                "Contrib and non-free for some apps",
                "Some apps (Lutris, torbrowser-launcher, Steam) and the NVIDIA driver are in Debian's contrib and non-free sections, which a stock install leaves off. Add contrib non-free next to main in your apt sources, then run sudo apt update.",
            )
            .see("https://wiki.debian.org/SourcesList"),
        );
    }
    if p.distro_id == "fedora" && !p.image_based {
        if !p.has_rpmfusion {
            s.push(
                Step::new("Turn on RPM Fusion", "Fedora leaves out some software, including NVIDIA drivers and extra codecs. This adds the RPM Fusion Free and Nonfree repositories.")
                    .run("sudo dnf install https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-$(rpm -E %fedora).noarch.rpm https://mirrors.rpmfusion.org/nonfree/fedora/rpmfusion-nonfree-release-$(rpm -E %fedora).noarch.rpm")
                    .modifies()
                    .see("https://rpmfusion.org/Configuration"),
            );
        }
        s.push(
            Step::new("Full ffmpeg", "Fedora's ffmpeg lacks some codecs, so many videos will not play. Once RPM Fusion is on, swap in the full build. The guide also has the packages for hardware video on AMD and Intel.")
                .run("sudo dnf swap ffmpeg-free ffmpeg --allowerasing")
                .modifies()
                .see("https://rpmfusion.org/Howto/Multimedia"),
        );
    } else if p.image_based {
        s.push(
            Step::new("Apps on this kind of system", "The system itself is read-only, so dnf install does not work here. Take apps from Flathub, use toolbox or distrobox for command-line tools, and rpm-ostree install only for what cannot run in either.")
                .see("https://docs.fedoraproject.org/en-US/fedora-silverblue/"),
        );
    } else if p.family == Family::Dnf && p.distro_id != "fedora" && !p.has_epel {
        let step = Step::new(
            "Turn on EPEL",
            if p.distro_id == "rhel" { "Red Hat Enterprise Linux carries far fewer apps than Fedora. EPEL adds many of them; on RHEL the CodeReady Builder repository has to be on first, as the guide shows." } else { "This distro carries far fewer apps than Fedora. EPEL is the standard extra repository, and it needs the CRB repository, which this also turns on." },
        )
        .see("https://docs.fedoraproject.org/en-US/epel/getting-started/");
        s.push(match p.distro_id.as_str() {
            "rhel" => step,
            // Oracle Linux has its own name for CRB
            "ol" => step.run("sudo dnf install epel-release dnf-plugins-core && sudo dnf config-manager --set-enabled \"ol$(rpm -E %rhel)_codeready_builder\"").modifies(),
            _ => step.run("sudo dnf install epel-release && sudo crb enable").modifies(),
        });
    }
    // Omarchy comes with yay, multilib and the build tools
    if p.family == Family::Pacman && !p.omarchy {
        if !p.has_aur_helper {
            s.push(
                Step::new("Tools for the AUR", "Needed before an AUR helper such as yay or paru. Install the helper from its own page.")
                    .run("sudo pacman -S --needed base-devel git")
                    .modifies()
                    .see("https://wiki.archlinux.org/title/Arch_User_Repository"),
            );
        }
        if !p.has_multilib {
            s.push(
                Step::new(
                    "Multilib for Steam",
                    "Steam and many game libraries are 32-bit and live in the multilib repository. In /etc/pacman.conf, uncomment the [multilib] section and the Include line under it. Then run the update above.",
                )
                .see("https://wiki.archlinux.org/title/Official_repositories"),
            );
        }
    }
    s
}

fn laptop_steps(p: &Profile) -> Vec<Step> {
    if p.windows {
        vec![Step::new(
            "Laptop software",
            "Install the laptop maker's power, touchpad and hotkey software from its support page, after the Windows updates.",
        )]
    } else {
        let mut s = Vec::new();
        if p.systemd {
            s.push(
                Step::new("One power manager", "TLP, power-profiles-daemon and tuned get in each other's way, so run only one of them. This prints one line for each, in that order. (tuned with tuned-ppd counts as one: that is what Fedora uses.)")
                    .run("systemctl is-active tlp power-profiles-daemon tuned")
                    .see("https://linrunner.de/tlp/faq/ppd.html"),
            );
        }
        s.push(
            Step::new("Fingerprint reader", "If the laptop has one, install fprintd from your distro first, then enroll a finger with this command. Desktop settings (Users) can do the same.")
                .run("fprintd-enroll")
                .modifies()
                .see("https://wiki.archlinux.org/title/Fprint"),
        );
        s
    }
}

fn nvidia_steps(p: &Profile) -> Vec<Step> {
    if p.nvidia_works {
        return vec![Step::new("The driver is already loaded", "Nothing to install. This prints the card and the driver version.").run("nvidia-smi")];
    }
    let mut s = Vec::new();
    if p.uefi {
        s.push(
            Step::new(
                "Check Secure Boot",
                "If it says enabled, the driver has to be signed. At restart a blue MOK screen may ask you to enroll a key: choose Enroll MOK and follow the prompts.",
            )
            .run("mokutil --sb-state")
            .see(if p.distro_id == "fedora" { "https://rpmfusion.org/Howto/Secure%20Boot" } else { "https://documentation.ubuntu.com/security/docs/security-features/platform-protections/secure-boot/" }),
        );
    }
    let title = "Install the driver";
    match p.distro_id.as_str() {
        "pop" => s.push(
            Step::new(title, "Pop!_OS has its own package for this. Restart afterwards.").run("sudo apt install system76-driver-nvidia").modifies().see("https://support.system76.com/articles/system76-driver/"),
        ),
        _ if p.ubuntu_based => {
            s.push(Step::new("List the drivers", "Shows the drivers recommended for this card. (Linux Mint has a window for this: Driver Manager.)").run("ubuntu-drivers devices"));
            s.push(Step::new(title, "Installs the recommended driver. Restart afterwards.").run("sudo ubuntu-drivers install").modifies());
        }
        "debian" => s.push(
            Step::new(title, "After contrib and non-free are on. The kernel headers are needed to build the driver. Old cards need another package: the guide lists them. Restart afterwards.")
                .run("sudo apt install linux-headers-$(uname -r) nvidia-kernel-dkms nvidia-driver")
                .modifies()
                .see("https://wiki.debian.org/NvidiaGraphicsDrivers"),
        ),
        _ if p.image_based => s.push(
            Step::new(title, "Bazzite, Bluefin and Aurora have a separate image with the driver built in: switch to it instead of installing one. On Silverblue and Kinoite, follow the guide.").see("https://rpmfusion.org/Howto/NVIDIA"),
        ),
        "fedora" => s.push(
            Step::new(title, "After RPM Fusion is on. This builds the driver for your kernel: wait about five minutes after it ends, then restart. Old cards need another package: the guide lists them.")
                .run("sudo dnf install akmod-nvidia")
                .modifies()
                .see("https://rpmfusion.org/Howto/NVIDIA"),
        ),
        "manjaro" => s.push(Step::new(title, "Manjaro's own tool picks the driver. Restart afterwards.").run("sudo mhwd -a pci nonfree 0300").modifies()),
        _ if p.family == Family::Pacman => s.push(
            Step::new(title, "For cards from about 2018 on (GTX 16 and RTX) with the standard kernel: nvidia-open. Other kernels and older cards need another package, listed in the guide.")
                .see("https://wiki.archlinux.org/title/NVIDIA"),
        ),
        _ if p.family == Family::Zypper => s.push(Step::new(title, "openSUSE has a repository for the driver. The guide shows the commands for your version.").see("https://en.opensuse.org/SDB:NVIDIA_drivers")),
        _ => s.push(Step::new(title, "Use your distro's NVIDIA driver package, and follow its documentation.")),
    }
    s.push(Step::new("Check the driver", "After the restart. If this prints your card and a driver version, the driver works.").run("nvidia-smi"));
    s
}

fn dual_boot_steps(p: &Profile) -> Vec<Step> {
    let clock = Step::new(
        "Clock",
        "Windows keeps the hardware clock in local time and Linux keeps it in UTC, so one of them shows the wrong time after you switch. If yours does, the command makes Linux use local time and leaves Windows alone. systemd warns about this setting because changes to summer time can go wrong with it; the guide shows how to set Windows to UTC instead. To undo it, run the same command with 0 in place of 1.",
    )
    .see("https://wiki.archlinux.org/title/System_time");
    vec![
        if p.systemd { clock.run("sudo timedatectl set-local-rtc 1 --adjust-system-clock").modifies() } else { clock },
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
            distro_id: id.into(),
            distro_name: id.into(),
            family,
            ubuntu_based: id == "ubuntu",
            systemd: true,
            uefi: true,
            ..Profile::default()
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
        let mut v = vec![windows, ubuntu_wsl, ubuntu_full, fedora, arch, debian, suse, other];
        let full = |p: Profile| Profile { laptop: true, nvidia: true, windows_partitions: true, selinux: true, has_fwupd: true, ..p };
        v.push(full(Profile { image_based: true, ..linux("bazzite", Family::Dnf) }));
        v.push(full(Profile { omarchy: true, ..linux("arch", Family::Pacman) }));
        v.push(full(Profile { ubuntu_based: true, has_flatpak: true, has_flathub: true, ..linux("linuxmint", Family::Apt) }));
        v.push(full(Profile { ubuntu_based: true, ..linux("pop", Family::Apt) }));
        for (id, f) in [("debian", Family::Apt), ("almalinux", Family::Dnf), ("rhel", Family::Dnf), ("manjaro", Family::Pacman), ("opensuse-leap", Family::Zypper), ("void", Family::Other), ("gentoo", Family::Other), ("nixos", Family::Other), ("solus", Family::Other)] {
            v.push(full(linux(id, f)));
        }
        v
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
        assert!(!has_ntfs_mount("/dev/sdb1 /mnt/usb fuseblk rw,relatime 0 0\n"), "generic fuseblk (e.g. exFAT) must not trigger dual-boot advice");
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

    fn commands_for(p: Profile) -> Vec<String> {
        all_commands(&checklist(&p))
    }

    #[test]
    fn a_read_only_system_is_never_told_to_use_dnf() {
        let cmds = commands_for(Profile { image_based: true, nvidia: true, ..linux("fedora", Family::Dnf) });
        assert!(cmds.iter().any(|c| c == "rpm-ostree upgrade"));
        assert!(!cmds.iter().any(|c| c.contains("dnf")), "{cmds:?}");
    }

    #[test]
    fn each_distro_gets_its_own_commands() {
        let has = |p: Profile, want: &str| {
            let c = commands_for(p);
            assert!(c.iter().any(|c| c == want), "{want} is not in {c:?}");
        };
        has(linux("opensuse-leap", Family::Zypper), "sudo zypper refresh && sudo zypper update");
        has(linux("opensuse-tumbleweed", Family::Zypper), "sudo zypper dup");
        has(linux("almalinux", Family::Dnf), "sudo dnf install epel-release && sudo crb enable");
        has(linux("ol", Family::Dnf), "sudo dnf install epel-release dnf-plugins-core && sudo dnf config-manager --set-enabled \"ol$(rpm -E %rhel)_codeready_builder\"");
        has(linux("alpine", Family::Other), "doas apk add flatpak");
        has(linux("nixos", Family::Other), "sudo nixos-rebuild switch --upgrade");
        has(Profile { nvidia: true, ubuntu_based: true, ..linux("linuxmint", Family::Apt) }, "sudo ubuntu-drivers install");
        has(Profile { nvidia: true, ubuntu_based: true, ..linux("pop", Family::Apt) }, "sudo apt install system76-driver-nvidia");
        has(Profile { nvidia: true, ..linux("debian", Family::Apt) }, "sudo apt install linux-headers-$(uname -r) nvidia-kernel-dkms nvidia-driver");
        // Fedora's extra repositories are not for its relatives, nor EPEL for Fedora
        assert!(!commands_for(linux("almalinux", Family::Dnf)).iter().any(|c| c.contains("rpmfusion") || c.contains("ffmpeg")));
        assert!(!commands_for(linux("fedora", Family::Dnf)).iter().any(|c| c.contains("epel")));
        // updating Omarchy with pacman alone would skip its migrations
        assert!(!commands_for(Profile { omarchy: true, ..linux("arch", Family::Pacman) }).iter().any(|c| c.contains("pacman -Syu") || c.contains("base-devel")));
        assert!(!commands_for(Profile { systemd: false, laptop: true, windows_partitions: true, ..linux("alpine", Family::Other) }).iter().any(|c| c.contains("systemctl") || c.contains("timedatectl")));
    }

    #[test]
    fn what_is_already_done_is_not_suggested_again() {
        let p = Profile { nvidia: true, nvidia_works: true, has_flatpak: true, has_flathub: true, has_rpmfusion: true, ..linux("fedora", Family::Dnf) };
        let cmds = commands_for(p);
        for done in ["flatpak remote-add", "flatpak install", "rpmfusion-free-release", "akmod", "mokutil"] {
            assert!(!cmds.iter().any(|c| c.contains(done)), "{done}: {cmds:?}");
        }
        let arch = commands_for(Profile { has_aur_helper: true, has_multilib: true, ..linux("arch", Family::Pacman) });
        assert!(!arch.iter().any(|c| c.contains("base-devel")));
    }

    #[test]
    fn finding_windows_flathub_and_multilib() {
        assert!(is_windows_partition("Microsoft\\x20reserved\\x20partition") && !is_windows_partition("EFI\\x20System\\x20Partition"));
        assert!(has_flathub("[core]\nrepo_version=1\n\n[remote \"flathub\"]\nurl=x\n") && !has_flathub("[remote \"fedora\"]\n"));
        assert!(has_multilib("[core]\n[multilib]\nInclude = x\n") && !has_multilib("#[multilib]\n#Include = x\n"));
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
                    || cmd.contains("doas ")
                    || cmd.contains("rpm-ostree")
                    || cmd.contains("restorecon")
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
