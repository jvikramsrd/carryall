# Post-restore notes: what was researched, what was checked, what the app does

Collected 2026-12-20. These notes back the steps printed by `carryall checklist` (see `src/device.rs`) and the
package-name checks in `data/catalog.json`.

Each item has one of these statuses:

- **Checked here**: run on a test distro or on this PC while this work was done.
- **Official page**: taken from the vendor's or project's own documentation. Read as a search result; the page itself was not opened.
- **Guide**: taken from a blog, forum or tutorial. Read as a search result, not verified. Treat as a hint.
- **Not verified**: stated from general knowledge or a single weak source. Check before relying on it.

Carryall never runs any of these steps. It prints the commands, and marks each one that changes the computer.

## Windows (any PC)

- Run Windows Update until nothing new appears, then restart. ([Windows Central](https://www.windowscentral.com/software-apps/windows-11/6-key-setup-steps-i-usually-find-users-miss-after-installing-windows-11), [ComputingForGeeks](https://computingforgeeks.com/things-to-do-after-installing-windows-11/)). **Guide**.
- Device Manager shows missing drivers with a yellow icon. Install graphics and chipset drivers from the maker's site. **Guide**.
- Windows Hello, and the device-encryption or BitLocker recovery key kept somewhere safe. **Guide**, one source. Not verified.
- Winget can export and import an app list: `winget export -o file.json` and `winget import -i file.json` ([export](https://learn.microsoft.com/windows/package-manager/winget/export), [import](https://learn.microsoft.com/windows/package-manager/winget/import)). **Official page**, snippet only. The unattended import flags were not checked. Carryall does not use winget import; it writes its own install script.
- `wsl --install` installs WSL with Ubuntu by default ([WSL install](https://learn.microsoft.com/windows/wsl/install)). **Official page**, snippet only.
- Fast Startup leaves the Windows disk hibernated, so Linux can only read it. `powercfg /h off` turns off Fast Startup and hibernation together. ([ntfs-3g man page](https://manpages.debian.org/man/8/ntfs-3g)). **Official page**, snippet only.

## Ubuntu 24.04

- Skipping "Extended selection" at install leaves many apps out. **Guide** ([UbuntuHandbook](https://ubuntuhandbook.org/index.php/2024/04/top-things-to-do-ubuntu-24-04/)).
- Firefox is a snap wrapper on 24.04. **Checked here**: `apt-cache policy firefox` on Ubuntu-24.04 (WSL) gives the candidate `1:1snap1-0ubuntu5`. Also Chromium and Thunderbird. Carryall now treats such candidates as not an apt install, so the plan falls back to Flatpak or Snap. Flathub's Firefox is offered as an optional step. ([Ubunlog](https://en.ubunlog.com/things-to-do-after-installing-ubuntu-24-04-noble-numbat/)) **Guide** for the general claim.
- NVIDIA with Secure Boot: enroll the signing key at the blue MOK screen; verify with `nvidia-smi`. Some reports say `ubuntu-drivers` does not enroll the key. ([Ubuntu Secure Boot](https://documentation.ubuntu.com/security/docs/security-features/platform-protections/secure-boot/)) **Official page**. ([NVIDIA forum](https://forums.developer.nvidia.com/t/nvidia-drivers-not-working-while-secure-boot-is-enabled-after-updating-to-ubuntu-24-04/305351)) **Guide**, one report.

## Fedora 44

- Enable RPM Fusion Free and Nonfree before NVIDIA drivers and extra codecs ([RPM Fusion configuration](https://rpmfusion.org/Configuration)). **Official page**, not opened.
- Fedora's ffmpeg lacks some codecs; swapping in the full build fixes most playback: `sudo dnf swap ffmpeg-free ffmpeg --allowerasing` ([Debugpoint](https://debugpoint.com/10-things-to-do-fedora-44-after-install)). **Guide**.
- NVIDIA driver: `akmod-nvidia` from RPM Fusion. Older cards need the 470xx or 390xx branches ([NVIDIA Fedora guide](https://github.com/fady-saied/Nvidia-Fedora-Guide)). **Guide**.
- Live: `dnf` in Fedora 44 finds neither `handbrake` nor `telegram-desktop` in the base repositories. **Checked here**. Both fall back to Flatpak in the catalog.

## Arch (and derivatives)

- `base-devel` and `git` before an AUR helper ([Arch Handbook](https://wiki.archlinux.org/title/Arch_Handbook)). **Official page**, not opened.
- Steam lives in the `multilib` repository. **Checked here**: with a `[multilib]` section added to the Arch test distro, `pacman -Si steam` finds it; without it, nothing is found. The checklist tells you how to enable it. ([Official repositories](https://wiki.archlinux.org/title/Official_repositories)) **Official page**, not opened.
- Arch expects full upgrades (`pacman -Syu`), not partial ones. **Official page**, general knowledge; not opened.

## Debian 13

- Flatpak needs its package first, then Flathub ([Flathub setup for Debian](https://flathub.org/setup/Debian)). **Official page**, not opened.
- Stock Debian enables only `main`. **Checked here**: with `contrib` added, `lutris` and `torbrowser-launcher` are found; with `main` only, they are not. The checklist says so.
- Live: `pinta` and `virtualbox` are not in Debian 13's main or contrib. They fall back.

## Linux laptops

- TLP and power-profiles-daemon conflict; run only one ([TLP FAQ](https://linrunner.de/tlp/faq/ppd.html)). **Official page**, not opened.
- Fingerprint readers: `fprintd` and `libfprint`; some Goodix readers need firmware through `fwupd` ([Linux laptop checklist](https://linuxjunkies.org/guides/linux-laptop-setup-checklist)). **Guide**.
- Battery detection: a power-supply entry with `type` = `Battery`. **Checked here**: inside WSL the host's battery appears as `BAT1`, so Carryall skips laptop checks there. On a real Linux laptop: not tested.

## NVIDIA graphics (Linux)

- Detection: PCI vendor `0x10de` and a display class (`0x03xx`). **Checked here** only with unit tests on the parsing. The sysfs read was not run on real NVIDIA hardware.
- After the driver and a restart, `nvidia-smi` should print the card. **Guide**.

## Dual boot and NTFS

- Windows keeps local time in the hardware clock, Linux keeps UTC. Fix one side. Carryall offers Linux local time: `sudo timedatectl set-local-rtc 1 --adjust-system-clock`, undone with `0`. ([It's FOSS](https://itsfoss.com/wrong-time-dual-boot/)) **Guide**. Windows-side registry change (`RealTimeIsUniversal`) has downsides ([Microsoft thread](https://techcommunity.microsoft.com/discussions/windows11/downsides-of-using-utc-time-by-setting-realtimeisuniversal/4484355)); not offered.
- A hibernated NTFS volume mounts read-only. The `ntfs3` kernel driver does not recommend forcing a dirty volume ([kernel docs](https://docs.kernel.org/6.12/filesystems/ntfs3.html)). **Official page**, not opened. Carryall says: do not force it; run `chkdsk` in Windows.
- Carryall does not suggest `ntfsfix --clear-dirty` or deleting the hibernation file. The research found these in one case; the risk is too high for a printed default.

## WSL

- systemd: `[boot]` with `systemd=true` in `/etc/wsl.conf`, then `wsl --shutdown`. Current Ubuntu runs systemd by default ([Microsoft](https://learn.microsoft.com/windows/wsl/systemd), [Canonical](https://ubuntu.com/blog/ubuntu-wsl-enable-systemd)). **Official page**, not opened. The checklist prints `systemctl is-system-running` as a check; it was not run in this work.
- Export and import: `wsl --export <distro> <file.tar>` and `wsl --import` ([basic commands](https://learn.microsoft.com/windows/wsl/basic-commands)). **Official page**, not opened. `wsl --unregister` deletes everything in the distro; Carryall never suggests it.
- Ubuntu 24.04 cloud-init can create a default `ubuntu` user that confuses WSLg ([Ubuntu docs](https://documentation.ubuntu.com/wsl/stable/howto/cloud-init), [bug](https://launchpad.net/bugs/2065349)). **Official page** and a bug report. Not in the checklist.
- WSL shows the Windows host's hardware (battery). Carryall treats the hardware as Windows'.

## OneDrive from Windows to Linux

- No official OneDrive client on Linux; rclone works ([It's FOSS](https://itsfoss.com/use-onedrive-linux-rclone)). **Guide**. Not in the checklist.
- Names that differ only by case collide on OneDrive; Windows-forbidden characters get remapped; rclone deletes go to the OneDrive recycle bin. **Guide**.

## Live package-name check (2026-12-20)

`carryall apps check --manager <name>` ran inside each test distro, using a CLI built from this source on AlmaLinux 9 (glibc 2.34) so one binary runs everywhere. Catalog names checked: 52 for apt, 51 for dnf, 59 for pacman, 51 for zypper.

| Distro | Manager | Found | Missing, and what the plan does |
|---|---|---|---|
| Debian 13 (main only) | apt | 45 of 52 | tor-browser, pinta, virtualbox, lutris. Falls back to Flatpak or an alternative. With contrib, lutris and torbrowser-launcher are found. |
| Ubuntu 24.04 | apt | 44 of 52 (47 before the fix) | firefox, chromium, thunderbird are snap wrappers and now fall back to Flatpak or Snap. pinta and telegram-desktop are not in apt. |
| Fedora 44 | dnf | 46 of 51 | handbrake, telegram-desktop, VirtualBox, steam. Fall back. |
| Arch (multilib off) | pacman | 57 of 59 | steam. Found once multilib is enabled. |
| openSUSE Tumbleweed | zypper | 48 of 51 | handbrake. Falls back. |

No catalog name was wrong. Every miss is a package that the distro does not ship, a repository that is off by default, or a
snap wrapper. The catalog did not change. The Ubuntu fix is in the plan's apt check (`is_snap_wrapper` in `src/plan.rs`).

Not checked: apk (Alpine), xbps (Void), nix, portage (Gentoo), and the AUR (needs yay or paru). Those need test machines
this environment does not have.

Test-distro changes made during the checks, all reverted: contrib was enabled in Debian and multilib was added to Arch, only for the probes above.

## Known gaps

- Most sources were read as search results, not opened. Items marked **Guide** or **Not verified** need a real check before a change depends on them.
- Not run on real hardware: NVIDIA detection, Secure Boot, laptops other than this PC, dual boot.
- The checklist only prints. Nothing runs without you.
