# Carryall

*Carry your files and your apps from Windows to Linux, or back.*

Back up your files **and the list of apps you use** into one archive, then restore on **Windows or Linux**.
The list of apps comes back as a readable file, so you always know what was on the old computer.

If you want help setting those apps up again, Carryall can also suggest an equivalent when one doesn't exist on the
new system (Microsoft Office → ONLYOFFICE or LibreOffice, WinRAR → 7-Zip, Notion → Obsidian…) and write the install
script for whichever package manager the new machine has. **That part is optional, and Carryall never installs
anything by itself.**

- **Files**: Documents, Pictures, Music, Videos, Desktop, Downloads and any folder you add. One portable `.tar.zst` file.
- **Apps**: records what's installed (winget, the Windows app list, apt, dnf, pacman, zypper, apk, xbps, portage, nix,
  flatpak, snap, Homebrew, Chocolatey, Scoop) and keeps it as a readable list. Planning an install elsewhere is optional.
- **Private**: optional password encryption (Argon2id + XChaCha20-Poly1305).
- **Trustworthy**: every file is SHA-256 checksummed; verify and restore detect corruption.
- **Pleasant**: a native GUI with progress, speed and time remaining, drag-and-drop, light and dark themes.
- **Scriptable**: the same engine runs headless from the command line, including a GUI-free static Linux build.

| Home | Back up |
|---|---|
| ![Home](docs/screenshots/01-home.png) | ![Back up](docs/screenshots/02-backup.png) |
| **Progress** | **Restore** |
| ![Progress](docs/screenshots/03-progress.png) | ![Restore](docs/screenshots/04-restore.png) |
| **Apps: the list from your old computer** | **Apps: the optional install plan** |
| ![Apps](docs/screenshots/05-apps.png) | ![Optional install plan](docs/screenshots/06-apps-install.png) |
| **History** | **Settings** |
| ![History](docs/screenshots/07-history.png) | ![Settings](docs/screenshots/08-settings.png) |
| **Dark theme** | |
| ![Dark theme](docs/screenshots/09-home-dark.png) | |

*Screens rendered by the app itself with sample data (see [Development](#development)).*

## Install

### Windows

Build from source (needs the [Rust toolchain](https://rustup.rs) and the Visual Studio Build Tools "Desktop
development with C++" workload):

```powershell
git clone <this repo>
cd carryall
cargo build --release
.\target\release\carryall.exe
```

CI also publishes `carryall-windows-x86_64.zip` as a build artifact.

### Linux

```sh
# Debian/Ubuntu build dependencies for the GUI (the CLI needs none)
sudo apt install build-essential pkg-config libgtk-3-dev libxkbcommon-dev libwayland-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev

cargo build --release
./packaging/linux/install.sh     # adds an app-menu entry and icon, no root needed; undo with uninstall.sh
```

The GUI needs a desktop session (X11 or Wayland) and GTK 3 at runtime for the file pickers.

**CLI only, any distribution** (servers, containers, WSL): a static binary with no dependencies.

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --no-default-features --target x86_64-unknown-linux-musl
```

## Moving to another system, step by step

1. **On the old computer**: *Back up*, keep **Include the list of installed apps** ticked, and set a password if the
   file will travel on a USB stick or cloud drive. Copy the single archive file across.
2. **On the new computer**: open Carryall, then **Verify** the archive and **Restore** your files. Restore also
   saves **Apps from \<old computer\>.md** next to them (untick *Save the list of apps with my files* to skip it): a plain
   list of what was installed, grouped by kind, that you can open in any text editor.
3. **Optional, only if you want help installing**: on the *Apps* page choose *A backup*, pick the same archive, then
   press **Plan an install** and choose the system you are installing on (it detects this computer's package managers
   by default). Review the plan, untick anything you don't want, and **Save script**. Read it, then run it.

### Your list of apps, with or without installing

Whatever you decide about installing, you keep a copy of what the old computer had:

- **On restore**: `Apps from <old computer>.md` is written to your restored files (to *Documents* when you restore to
  this computer's own folders). It follows your *If a file already exists* choice: *Replace it* updates an older list,
  *Keep mine* leaves it alone and *Keep both* saves the new one under a new name. Turn it off with *Save the list of apps with my files* or `--no-app-list`.
- **In the Apps page**: browse the list, filter it, then **Save list…**, **Copy list**, or **Save for later (.json)**.
- **From the command line**: `carryall apps list --from ARCHIVE [--format md|csv|json] [-o FILE]`.

Apps Carryall recognises, plus anything you installed yourself, are listed. Libraries, drivers and runtimes are
summarised as a count (tick *Include libraries and system components*, or use `--all`, to see them). Names in the file
come from the old computer, so they are written as plain text and can't turn into formatting.

### What the plan shows (optional)

| Section | Meaning |
|---|---|
| Ready to install | The same app is available for the target system |
| Alternative | The app doesn't exist there; here is the closest equivalent (you can switch to another candidate) |
| No equivalent | Nothing suitable in the catalog (for example, tied to one platform) |
| Not recognised | Apps Carryall has no mapping for. They are listed so you can handle them by hand |

**Check availability** asks the target's package managers whether each package really exists in its repositories right
now, and re-ranks the choices (for example, picks the Flatpak when the distro's own repository lacks the package).
Libraries, drivers, runtimes and redistributables are left out of the plan automatically.

The scripts are plain `sh` (Linux targets) or PowerShell (Windows targets). They only contain package names taken
from the built-in catalog, never text from the app list, and they have a **dry-run** variant that shows what would be
installed without installing anything. A step whose package manager is missing is skipped and counted, not hidden.

The catalog (`data/catalog.json`, ~90 popular apps across browsers, office, media, graphics, development tools,
chat, utilities and security) is a plain JSON file: add a line to teach Carryall a new app.

## Using the app

| Page | What it does |
|---|---|
| Home | Status of your latest backup and shortcuts |
| Back up | Pick folders (live size estimates), destination, password, compression, app list |
| Restore | Choose which folders to bring back, where to put them, what to do with existing files (overwrite, skip, keep both), and whether to save the list of apps from the old computer |
| Apps | See the apps from this computer, a backup or a saved list, and save or copy the list. An optional section plans and scripts installing them elsewhere |
| Verify | Check an archive end to end without extracting it |
| History | Your backups, with Restore, Verify, Show in folder and Remove |
| Settings | Theme, backup defaults, skipped files, the default restore behaviour, and your stored data (history) |

Shortcuts: `Ctrl+1`…`Ctrl+7` switch pages, `F1` shows all shortcuts, `Esc` closes dialogs. Drop a folder on the
window to back it up, an archive to restore or verify it, or an app list `.json` to plan from it.

Backups skip `node_modules`, `.git`, `__pycache__`, `.cache`, temporary files and similar by default; change that in
Settings or with `--exclude`.

## Command line

```sh
carryall backup  OUT.tar.zst DIR [DIR…] [--no-apps] [--level 1-19] [-x PATTERN] [--no-default-excludes]
carryall restore ARCHIVE DEST [--standard] [--only LABEL] [--conflict overwrite|skip|keep-both] [--no-app-list]
carryall verify  ARCHIVE
carryall info    ARCHIVE                      # what is inside: folders, size, source OS, app list

carryall apps managers                        # package managers found on this computer
carryall apps scan   [-o apps.json] [--all]   # list installed apps
carryall apps list   [--from local|apps.json|ARCHIVE] [--format md|csv|json] [--all] [-o FILE]   # just show the list
carryall apps plan   [--from local|apps.json|ARCHIVE] [--target local|PRESET|apt,flatpak] [--check] [--json]
carryall apps script [--from …] [--target …] [-o install.sh|install.ps1] [--dry-run] [--no-refresh]
carryall apps check  --manager apt            # does every catalog package exist in this distro's repositories?
```

Target presets: `windows`, `apt`, `dnf`, `pacman`, `zypper`, `apk`, `xbps`, `portage`, `nix`, `flatpak`.
Set `CARRYALL_PASSWORD` to encrypt on backup or decrypt on restore, verify, info and apps.

```powershell
# Windows → Fedora, without touching either machine until you've read the script
$env:CARRYALL_PASSWORD = "a long passphrase"
.\carryall.exe backup D:\move.tar.zst.enc C:\Users\me\Documents C:\Users\me\Pictures | Out-Host
.\carryall.exe apps script --from D:\move.tar.zst.enc --target dnf -o install-apps.sh --dry-run | Out-Host
```

**Windows and PowerShell:** the Windows download is a GUI program, so PowerShell gives you the prompt back before a
command has finished and can't capture its output into a variable. Ending the line with `| Out-Host` (as above) makes
it wait. For scripts that need the output, or that run commands in sequence without `| Out-Host`, build the console
version instead: `cargo build --release --no-default-features` produces a `carryall.exe` that behaves like any
command-line tool (it has no window and no GUI).

## What carries over, and what doesn't

Carries over: file contents, names and modification times; the list of installed apps (as a readable file on restore).
Does **not**: permissions and ownership, ACLs, application settings stored in the Windows registry, and
**symbolic links** (links are not followed or stored; the backup log and result name how many were skipped).
Dotfiles and config folders are only included if you add them. Don't blindly restore `~/.ssh` or browser profiles from
one OS onto another.

Names Windows cannot store (`a:b.txt`, `CON`, trailing dots) are renamed on restore to Windows, and the result message
says how many. Two names that differ only by case can collide on Windows.

## Archive format

`.tar.zst` (tar compressed with zstd, multithreaded). Entries, in order:

1. `carryall.json`: version, source OS, host, user, folders, counts
2. `apps.json` (optional): the installed-app list
3. `<Label>/<relative/path>`: your files, `/` separators
4. `manifest.json`: path, size and SHA-256 of every file

An unencrypted archive can be opened with standard tools (`tar --zstd -xf`). Restore rejects entries that try to
escape the destination folder.

### Encryption format (`.enc`)

```
"CAENC1" | salt (16) | stream nonce (19) | chunks…
```

- Key: Argon2id (64 MiB, 3 passes, 1 lane) from the password and salt
- Data: XChaCha20-Poly1305 in the STREAM construction, 64 KiB chunks with a flagged final chunk, so tampering,
  reordering and truncation are detected
- Applied while writing, so an unencrypted copy never touches disk; file names, sizes and the app list are encrypted too

**There is no password recovery.** The format has not had an independent security audit. Keep a second copy of
anything irreplaceable.

## Testing

| Layer | What it covers | How to run |
|---|---|---|
| Unit tests | Encryption edge cases, archive round-trip, package-manager output parsers, catalog consistency, plan and script safety | `cargo test` |
| GUI self-test | The real GUI code path: encrypted backup → verify → restore (including the saved app list) → byte-for-byte comparison | `CARRYALL_SELFTEST=<empty dir> carryall` |
| Linux distributions | In a throwaway machine per distro: package-manager detection, scanning real installed packages, the catalog against that distro's live repositories, dry-run and real installs from generated scripts, backup/verify/restore, wrong password and truncated archive | `tests/linux/run-wsl.ps1` (WSL) or `tests/linux/run-docker.sh` (Docker) |
| Windows ⇄ Linux | An encrypted archive made on Windows restored on Linux and the reverse, checksums compared (needs the console build of the Windows exe, see [Command line](#command-line)) | `tests/linux/cross-os.ps1` |
| Linux packaging | `install.sh` and `uninstall.sh` in a throwaway home | `tests/linux/packaging-test.sh` |

`tests/linux/distro-test.sh` is the one script behind the distribution tests. It installs packages as root, so run it
only in disposable machines. `tests/fixtures/known-gaps.txt` lists apps a distribution truly doesn't offer, so a new gap fails the test while old ones don't. CI is set up to run it in containers for Debian, Ubuntu, Fedora, AlmaLinux, Arch, openSUSE and Alpine.

### What has been run

Last full run: 20 December 2026, on a Windows 11 PC with each distribution in its own WSL2 instance (real package
managers, real network; the instances were reused from earlier runs, not recreated).

| Distribution | Package manager | Checks passed |
|---|---|---|
| Debian 13 | apt | 35 / 35 |
| Ubuntu 24.04 | apt | 35 / 35 |
| Fedora 44 | dnf | 35 / 35 |
| AlmaLinux 9 (with EPEL) | dnf | 36 / 36 |
| Arch Linux | pacman | 35 / 35 |
| openSUSE Tumbleweed | zypper | 35 / 35 |

Also passing: `tests/linux/cross-os.ps1` on all six (Windows backup restored on Linux and the reverse, every file
byte-for-byte, names Windows can't store renamed rather than dropped), the 23 unit tests on Windows and on Linux, the GUI self-test (release build), and
a Windows dry run of the generated PowerShell script against the real winget catalog. `tests/linux/packaging-test.sh`
(install and uninstall) also passed on all six, but that run was made just before the app-list change and was not
repeated; the packaging files have not changed since.

### What has **not** been run

- **Alpine (apk), Void (xbps), Gentoo (portage), Nix, Snap, Homebrew, Chocolatey and Scoop** have never been run on a
  real system. Their code is covered by parser unit tests and syntax checks of the generated scripts, nothing more.
  The CI matrix includes Alpine, but it has not run yet and its job is allowed to fail.
- **Real installs through winget and Flatpak.** Dry runs and availability checks were run; installing dozens of large
  apps was not.
- **The GUI on Linux** (X11 and Wayland). Only the CLI was run on Linux. The GUI builds for Linux in CI, but has not been
  seen running there.
- ARM and macOS.
- Distribution versions other than the ones in the table. Package names change between releases, so run
  `carryall apps check --manager <name>` on yours.


## Development

```sh
cargo run                                   # open the GUI
cargo test                                  # unit tests
cargo build --no-default-features           # CLI only (no GUI libraries needed)
cargo run -- apps managers                  # headless mode
```

Regenerate the screenshots in this README (renders each screen with sample data, saves PNGs, exits; never touches
your real settings):

```powershell
$env:CARRYALL_SCREENSHOTS = "docs\screenshots"; cargo run
```

Layout:

| Path | Purpose |
|---|---|
| `src/core.rs` | Backup, restore and verify engine |
| `src/crypto.rs` | Streaming encryption |
| `src/apps.rs` | Reads installed apps from each package manager |
| `src/catalog.rs`, `data/catalog.json` | App catalog: identifiers per package manager and alternatives |
| `src/plan.rs` | Readable app list, migration plan, availability checks, script generation |
| `src/cli.rs`, `src/main.rs` | Command line and entry point |
| `src/ui/` | The egui interface |
| `tests/linux/`, `tests/fixtures/` | Distribution test harness |
| `packaging/linux/` | Desktop entry, icon, install and uninstall scripts |

## Limitations

- No incremental or scheduled backups; every run writes a full archive
- Files are hashed before they are archived, so each file is read twice during a backup
- The progress bar advances per file, so a single very large file looks paused until it finishes
- The app catalog covers popular apps. Anything else is listed under "Not recognised" for manual handling
- The readable app list shows app names, versions and package managers; it can't tell you your apps' settings or licences
- Package availability changes. Use **Check availability** just before you install
- Install scripts run package managers with your privileges (`sudo` for system packages on Linux). Read them first

## License

MIT, see [LICENSE](LICENSE).
