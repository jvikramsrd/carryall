# Carryall

*Carry your files and your apps from Windows to Linux, or back.*

Carryall is free and open source. If it saved you time, you can [support it on Ko-fi](https://ko-fi.com/jvikramsrd).

Back up your files **and the list of apps you use** into one archive, then restore on **Windows or Linux**.
The list of apps comes back as a readable file, so you always know what was on the old computer.

If you want help setting those apps up again, Carryall can also suggest an equivalent when one doesn't exist on the
new system (Microsoft Office → ONLYOFFICE or LibreOffice, WinRAR → 7-Zip, Notion → Obsidian…) and write the install
script for whichever package manager the new machine has. **That part is optional, and Carryall never installs
anything by itself.**

- **Files**: Documents, Pictures, Music, Videos, Desktop, Downloads and any folder you add. One portable `.tar.zst` file.
- **Incremental and automatic**: save only what changed since the last backup, and run backups on a schedule with the
  scheduler your computer already has (systemd, cron or Windows Task Scheduler).
- **Apps**: records what's installed (winget, the Windows app list, apt, dnf, pacman and the AUR, zypper, apk, xbps,
  portage, nix, flatpak, snap, Homebrew, Chocolatey, Scoop) and keeps it as a readable list, with a note where an app
  needs a licence or sign-in again and where its settings live. Planning an install elsewhere is optional.
- **Careful**: preview a restore before anything is written, or bring back a single file. Free space is checked first.
- **Private**: optional password encryption (Argon2id + XChaCha20-Poly1305). A schedule can keep its password in the
  system's own password store.
- **Elsewhere too**: copy encrypted backups to SFTP, S3, WebDAV or a cloud drive through [rclone](https://rclone.org).
- **Trustworthy**: every file is SHA-256 checksummed; verify and restore detect corruption.
- **Pleasant**: a native GUI with progress, speed and time remaining, drag-and-drop, light and pitch-dark themes.
- **Scriptable**: the same engine runs headless from the command line, including a GUI-free static Linux build.

| Home | Back up |
|---|---|
| ![Home](docs/screenshots/01-home.png) | ![Back up](docs/screenshots/02-backup.png) |
| **Progress** | **Restore** |
| ![Progress](docs/screenshots/03-progress.png) | ![Restore](docs/screenshots/04-restore.png) |
| **Restore an incremental backup** | **History** |
| ![Restore an incremental backup](docs/screenshots/10-restore-incremental.png) | ![History](docs/screenshots/07-history.png) |
| **Apps: the list from your old computer** | **Apps: the optional install plan** |
| ![Apps](docs/screenshots/05-apps.png) | ![Optional install plan](docs/screenshots/06-apps-install.png) |
| **Settings, with automatic backups** | **Dark theme** |
| ![Settings](docs/screenshots/08-settings.png) | ![Dark theme](docs/screenshots/09-home-dark.png) |
| **Restore single files** | **Preview a restore** |
| ![Restore single files](docs/screenshots/11-restore-files.png) | ![Preview](docs/screenshots/12-restore-preview.png) |
| **Remove old backups** | **The first start** |
| ![Remove old backups](docs/screenshots/13-clean-up.png) | ![First start](docs/screenshots/16-welcome.png) |

*Screens rendered by the app itself with sample data (see [Development](#development)).*

## Install

Download from the [latest release](https://github.com/jvikramsrd/carryall/releases/latest), and check the file against
`SHA256SUMS`:

| System | File | Notes |
|---|---|---|
| Windows 10/11 (64-bit) | `carryall-<version>-windows-x86_64.exe` | A single portable program, nothing to install. It is not code-signed, so Windows SmartScreen may warn the first time: choose *More info*, then *Run anyway* |
| Debian, Ubuntu, Pop!_OS, Mint and relatives | `carryall_<version>_amd64.deb` | `sudo apt install ./carryall_<version>_amd64.deb` |
| Fedora, RHEL, AlmaLinux, Rocky, openSUSE | `carryall-<version>-1.el9.x86_64.rpm` | `sudo dnf install ./carryall-<version>-1.el9.x86_64.rpm`, or on openSUSE `sudo zypper --no-gpg-checks install ./carryall-<version>-1.el9.x86_64.rpm` (the packages are unsigned) |
| Arch, Omarchy, Manjaro, EndeavourOS | build the package from this repository | `git clone https://github.com/jvikramsrd/carryall && cd carryall/packaging/arch && makepkg -si` (needs `base-devel`; `makepkg -s` installs Rust for you) |
| Any Linux with [Flatpak](https://flatpak.org/setup/) | `carryall-<version>-x86_64.flatpak` | `flatpak install --user ./carryall-<version>-x86_64.flatpak`, see [The Flatpak](#the-flatpak). From 0.1.8 |
| NixOS, Nix | not packaged yet | use the static command-line build below, or `cargo build --release` |

Releases after 0.1.3 are built by GitHub from the tagged source (`.github/workflows/release.yml`), and GitHub signs a
record of that. With the [GitHub CLI](https://cli.github.com) you can check that a file really came from there:

```sh
gh attestation verify carryall_<version>_amd64.deb --repo jvikramsrd/carryall
```

### The Flatpak

It is for systems without a package above, and for read-only ones such as Fedora Silverblue and Bazzite. The first
install also fetches the runtime from Flathub. Start it from the app menu, or use the command line like this:

```sh
flatpak run io.github.jvikramsrd.carryall --help
```

- **It is not shut in.** Carryall has to read your files, list this computer's packages, and use its scheduler, `rclone`
  and password store. So the Flatpak may read and write your files and run programs outside its sandbox. Trust it as
  much as you would the `.deb`.
- It uses the same settings as the other packages, and shows the same schedules. A schedule starts the version it was
  made with, so make it again after you switch.
- It cannot save to, or back up, system folders such as `/etc` and `/var`, and says so.
- Environment variables such as `RCLONE_CONFIG` do not reach the programs it starts outside.
- A drive that was connected after Carryall was started may not be reachable until you start Carryall again.
- It is not on Flathub, so it does not update itself: install the new file over the old one.

**Which version has what.** This page describes the source on the `main` branch. A release file's name tells you its
version; `carryall --version` prints it. **v0.1.0 does not have incremental or automatic backups, and it has a restore
vulnerability: see [SECURITY.md](SECURITY.md) before you restore an archive you did not make yourself.**

The Linux packages contain the same program as the Windows one: the app menu entry opens the GUI, and `carryall --help`
is the command line. They are built against glibc 2.34, so they run on Debian 12+, Ubuntu 22.04+, RHEL 9+ and Fedora.
File dialogs use your desktop's `xdg-desktop-portal` (installed on nearly every GNOME and KDE system; on Hyprland and
Omarchy install `xdg-desktop-portal-gtk`); without one, `zenity` is used if present. These are *recommended* packages,
so install them if the Choose buttons do nothing. The window toolkit also loads a few small libraries when it starts
(Wayland, xkbcommon and, for an X11 session, `libxkbcommon-x11` and the X11 client libraries); the packages recommend
them, so a normal install pulls them in. If you installed with recommended packages switched off and the program
stops at start-up on X11 with "libxkbcommon-x11.so could not be loaded", install that library.

### Build from source

You need the [Rust toolchain](https://rustup.rs). On Windows you also need the Visual Studio Build Tools
("Desktop development with C++" workload); on Linux a C compiler (`build-essential` or the equivalent) is enough, as
no GTK, X11 or Wayland development packages are needed.

```sh
git clone https://github.com/jvikramsrd/carryall
cd carryall
cargo build --release          # target/release/carryall (carryall.exe on Windows)
./packaging/linux/install.sh   # Linux, optional: app-menu entry and icon without root; undo with uninstall.sh
```

The GUI needs a desktop session (X11 or Wayland) on Linux.

**Command line only, any distribution** (servers, containers, WSL): a static binary with no dependencies.

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --no-default-features --target x86_64-unknown-linux-musl
```

**Build the `.deb` and `.rpm`** from a release binary (build the binary on the oldest distribution you want to
support, for example AlmaLinux 9, which has glibc 2.34):

```sh
packaging/deb/build-deb.sh target/release/carryall dist 0.1.8     # needs dpkg-deb
packaging/rpm/build-rpm.sh target/release/carryall dist 0.1.8     # needs rpmbuild
packaging/flatpak/build-flatpak.sh target/release/carryall dist 0.1.8     # needs flatpak and appstreamcli
```

## Moving to another system, step by step

1. **On the old computer**: *Back up*, keep **Include the list of installed apps** ticked, and set a password if the
   file will travel on a USB stick or cloud drive. Copy the single archive file across.
2. **On the new computer**: open Carryall, then use **Check a backup** on the archive and **Restore** your files. Restore also
   saves **Apps from \<old computer\>.md** next to them (untick *Save the list of apps with my files* to skip it): a plain
   list of what was installed, grouped by kind, that you can open in any text editor.
3. **Optional, only if you want help installing**: on the *Apps* page choose *A backup*, pick the same archive, then
   press **Plan an install** and choose the system you are installing on (it detects this computer's package managers
   by default). Review the plan, untick anything you don't want, and **Save script**. Read it, then run it.

If the backup is an incremental one, copy the earlier backups it builds on as well (see the next section).

## Incremental and automatic backups

A normal backup stores everything. An **incremental** backup stores only the files that are new or changed since an
earlier backup, so a daily backup of a large folder takes seconds and a few kilobytes instead of gigabytes. Every
backup still *describes* the whole folder, so verify and restore always see the complete picture.

```sh
carryall backup week1.tar.zst.enc ~/Documents                                   # full
carryall backup week2.tar.zst.enc ~/Documents --incremental week1.tar.zst.enc   # only what changed
carryall backup week3.tar.zst.enc ~/Documents --incremental week2.tar.zst.enc --full-every 7
carryall info    week3.tar.zst.enc            # shows the chain and whether each earlier backup was found
carryall verify  week3.tar.zst.enc            # checks this backup and every backup it builds on
carryall restore week3.tar.zst.enc ~/restored # restores the whole folder, taking files from the right backup
```

In the app, switch on **Only save what changed since the last backup** on the *Back up* page. Carryall picks the newest
earlier backup in the same folder with the same kind of encryption, and starts a new full backup once a chain reaches 7.

How it works, and what to know:

- **A chain, not a single file.** To restore week 3 you need week 3, week 2 and week 1. Carryall looks for the earlier
  backups next to the file you give it; if they are somewhere else, point at them with `--base FOLDER` (or *Look in
  another folder…* in the app). If one is missing, restore stops *before writing anything* and names the missing file.
  **Keep the files of a chain together, and do not delete or rename an earlier backup that a later one needs.**
- **Nothing is deleted unless you ask.** See [Removing old backups](#removing-old-backups).
- **Encrypted chains** use one password for every backup in the chain. Verify and restore check the whole chain, and
  damage in an earlier backup is reported (and stops a restore) like damage in the newest one.
- **How "changed" is decided.** A file counts as unchanged when its size and its modification time (to the second) are
  the same as in the earlier backup, the way `rsync` does by default. It is fast because it does not read unchanged
  files. The trade-off: a file edited in a way that keeps both its size and its timestamp is not noticed until the next
  full backup. Files you deleted are not restored from an incremental backup.
- **Backups made with v0.1.0 cannot be used as a base**, because they have no identity to refer to. Start a new full
  backup first.

### Automatic backups

Carryall uses the scheduler your computer already has instead of running a background service of its own:

| System | Used | Notes |
|---|---|---|
| Linux with systemd | a systemd *user* timer | `Persistent=true`: a backup missed while the computer was off runs when it is next on |
| Linux without systemd | your user crontab | one line tagged `# carryall:<name>`; cron does not catch up on missed runs |
| Windows | Task Scheduler, under `Carryall\<name>` | runs as you while you are signed in, **also on battery power**; the setting for a backup missed while the PC was off or asleep is on, but a real sleep test has not been run (see *What has not been run*) |

```sh
carryall schedule add docs --dir ~/Backups --every daily --at 02:00 --password-file ~/.carryall-pw ~/Documents ~/Pictures
carryall schedule add docs --dir ~/Backups --print ~/Documents   # show exactly what would be set up, change nothing
carryall schedule list
carryall schedule remove docs
```

*History* and *Home* in the app list these backups with your others. No password is needed for that: an encrypted
backup does not tell which folders it holds, so the number of files, the size and the last check come from the log.

Or use **Settings → Automatic backups** in the app. Each run is `carryall auto-backup`, which makes an incremental
backup on top of the newest earlier one (a full one when there is none, and a new full one every 7 backups; change it
with `--full-every N`, or `--no-incremental` for a full backup every time), names it
`<name>-<UTC time>.tar.zst[.enc]`, writes a short log (`carryall-auto.log`, kept small) next to the backups and uses a
lock file so two runs never overlap.

What to know:

- **Encryption without anyone to type a password.** Easiest is the system's password store (GNOME Keyring, KWallet or
  Windows Credential Manager): choose *With a password* in Settings, or add `-p` to `schedule add` and type it. On Linux
  this needs `secret-tool` (package `libsecret-tools` or `libsecret`), and the store is only open while you are signed
  in. Keep the password somewhere else as well: a new computer does not have that store.
- **Or a password file**, which also works while nobody is signed in: a text file whose first line is the password,
  readable only by you (`chmod 600`; on Linux Carryall refuses a file that others can read). Carryall stores the file's
  *path* in the schedule, never the password. Anyone who can read that file can open those backups, so keep it in your
  home folder. A schedule is refused when `CARRYALL_PASSWORD` is set but neither of the two was given, and a schedule
  without a password says plainly that its backups will **not** be encrypted.
- **Failures are logged and shown.** Every run, including one that cannot start (a missing source folder or unplugged
  drive, a missing backup drive, an unreadable password file), leaves a line in `carryall-auto.log`, a failure also
  shows a desktop notice (Windows toast, or `notify-send` on Linux; at most once per 12 hours for the same backup
  folder), and **Settings → Automatic backups** shows how the newest run went. A source folder that is missing or empty
  is a failure, never an "empty" backup, and a backup folder whose parent is missing is not created. `schedule list`
  warns when the program a schedule starts has been moved or deleted. A run killed by a power cut cannot block the next
  one (the lock is held by the operating system, not a file with a timeout). Set `CARRYALL_NO_NOTIFY=1` for no notices.
- **A drive that fills up is reported before it is full.** When less than 10% of the backup drive is free, or the
  next full backup may not fit, *Home* and *Back up* say so and offer the ways out: save to an external drive or an
  online folder, or remove old backups. After an automatic backup the same goes into the log (`LOWSPACE`) and a desktop
  notice, at most once in three days. Choose 5%, 10%, 20% or never under **Settings → Backup defaults**.
- The computer has to be on at the scheduled time (except for the systemd catch-up above).
- **Windows tasks made by v0.1.1 or earlier do not run on battery power and never catch up a missed run.** They were
  registered with Windows' defaults (*don't start on battery*, *stop on battery*, *don't run a missed start*), which on a
  laptop means no backups while unplugged. This is fixed in v0.1.2 and later: run `carryall schedule
  add` again with the same name (or save the schedule again in Settings) and the old task is replaced.
- **A Windows task can run for up to 30 days.** Windows stops a task when it reaches its time limit, and the earlier
  limit of 24 hours would have cut a very large backup off on a slow drive. A task made by an earlier build keeps the
  24-hour limit until `schedule add` is run again.
- On Windows the task runs only while you are signed in. `schedule remove` also removes the empty `Carryall` folder in
  Task Scheduler once the last task is gone.

### Checked, copied and cleaned up after each run

All three are off on the command line until you ask for them. The form in Settings suggests a weekly check.

```sh
carryall schedule add docs --dir ~/Backups -p --verify-days 7 --copy-to nas:backups --keep 5 ~/Documents
```

- `--verify-days 7` reads the newest backup (and those it builds on) again when the last check is 7 days old. If a
  backup has gone bad you get a notice, and the next run makes a new full backup instead of building on the bad one.
- `--copy-to nas:backups` copies each new backup, and those it needs, with `rclone`. Set the destination up yourself with
  `rclone config`; Carryall never sees that login. `--copy-to /run/media/me/STICK/backups` copies to another drive, and you
  can give several. A drive that is not connected is skipped; you get a notice when that has lasted two weeks. **Only
  encrypted backups are copied online**, and a file that is already
  there is never changed or deleted. `carryall push` and `carryall pull` do the same by hand.
- `--keep 5` removes older sets, but only after the backup, the copy and the check all went well.

### Removing old backups

A *set* is a full backup and the incremental ones built on it. Carryall keeps or removes whole sets, so what stays can
always be restored. If it cannot read one of the backups it stops and deletes nothing.

```sh
carryall clean ~/Backups --name docs --keep 5         # shows what would go, deletes nothing
carryall clean ~/Backups --name docs --keep 5 --yes   # deletes it, for good
```

In the app: **History → Remove old backups**. Copies made with `--copy-to` are never removed for you; `carryall clean`
also works on the folder of a copy.

## Safe copies: the 3-2-1 rule

One backup on the drive it protects is lost with that drive. The [3-2-1 rule](https://www.cisa.gov/back-business-data) is
the usual advice: **3** copies of your files (the originals count), on **2** kinds of storage, with **1** of them
somewhere else. *Home* and *Safe copies* show how your newest backup stands, and what is still missing.

![Safe copies](docs/screenshots/14-safe-copies.png)

- **USB drives, memory cards, other disks and network folders** appear by themselves when they are connected. Press *Keep
  a copy here*, and every new backup is also copied to a folder `Carryall backups` on it. Each copy is read back and
  compared. A drive that is not connected is skipped, and never "found" as an empty folder on this computer's own drive.
- **Google Drive, OneDrive, Dropbox and Nextcloud folders** appear when their own program is set up on this computer. That
  is the easiest way to get a copy out of the house. Carryall puts the file there; the other program uploads it, and
  Carryall cannot see when that is finished.
- **Online accounts without such a program** (Google Drive on Linux, for example) work through
  [rclone](https://rclone.org). *Sign in to Dropbox* and *Sign in to OneDrive* open your browser. Google Drive needs
  [your own client ID](https://rclone.org/drive/#making-your-own-client-id) first, because rclone's shared one stops
  working during 2026. Carryall never sees any of these logins.
- **Only encrypted backups go online**, to online folders as well as to accounts.
- **What counts:** two copies on one physical disk count as one, also when they are on different partitions. A server or
  a drive counts as "somewhere else" only when you say so, because it may be in the next room. When the system does not
  say what a folder is on, it is not counted as other storage.

```sh
carryall drives                                       # what was found, and what is on the same drive as your files
carryall push backup.tar.zst "/run/media/me/STICK/Carryall backups"
```

## Restoring one file, and looking first

```sh
carryall list    backup.tar.zst.enc --find budget                              # what is in there
carryall restore backup.tar.zst.enc ~/restored --path "Documents/Budget.xlsx"  # one file, or a folder
carryall restore backup.tar.zst.enc ~ --standard --preview                     # new, replaced, unchanged; writes nothing
```

In the app: *Restore → Single files*, and the **Preview** button. A restore that would not fit on the drive stops
before it writes anything (`--ignore-space` overrides that).

## Keys and app data

SSH keys, GPG, Claude (`~/.claude`, `~/.claude.json`, the desktop app's MCP settings), Codex, AWS, Kubernetes,
GitHub CLI, git settings and credentials, npm and Docker logins can travel with a backup. Tick them under
**Keys and app data** on the Back up page, or use `carryall backup … --keys`.

- Nothing is ticked for you, and a backup containing any of them **must be encrypted**. Scheduled backups need a password file.
- Restoring with "this computer's own folders" (`--standard`) puts each one back where its program looks for it.
- On Linux they are restored readable only by you (600, new folders 700), so ssh accepts keys that came from Windows.
- A different key or login already there is never replaced: the backed-up one is saved beside it, as `id_ed25519 (1)`.
- Keys found in an *unencrypted* archive (which Carryall never makes) go to the destination folder, not their real places.
- An unencrypted backup of a larger folder that contains keys, such as your whole home folder, is made with a warning.
- Logins that an app keeps in the system's own password store (Windows Credential Manager, GNOME Keyring) are not
  files, so they are not included. Sign in again for those.

## Your list of apps, with or without installing

Whatever you decide about installing, you keep a copy of what the old computer had:

- **On restore**: `Apps from <old computer>.md` is written to your restored files (to *Documents* when you restore to
  this computer's own folders). It follows your *If a file already exists* choice: *Replace it* updates an older list,
  *Keep mine* leaves it alone and *Keep both* saves the new one under a new name. Turn it off with *Save the list of apps with my files* or `--no-app-list`.
- **In the Apps page**: browse the list, filter it, then **Save list…**, **Copy list**, or **Save for later (.json)**.
- **From the command line**: `carryall apps list --from ARCHIVE [--format md|csv|json] [-o FILE]`.

Apps Carryall recognises, plus anything you installed yourself, are listed. Libraries, drivers and runtimes are
summarised as a count (tick *Include libraries and system components*, or use `--all`, to see them). Names in the file
come from the old computer, so they are written as plain text and can't turn into formatting.

**Licences and settings.** An installed app does not expose its licence key or sign-in, so Carryall cannot copy them.
What it does instead: for apps it knows need one (Microsoft 365, the Adobe apps, Spotify, Zoom, Slack, Discord, Docker
Desktop, Steam and others, 32 in all) the list says so, with a *Sign-in or licence* badge in the app and a "Licence or sign-in" line in the saved list, so
you remember to look up the key or log in again. For about 16 well-known apps (VS Code, VLC, OBS Studio, Neovim,
KeePassXC, GIMP, Inkscape, qBittorrent, Audacity, Blender, Notepad++ and others) the list also shows the folder where the app keeps
its settings.

### Settings of your apps (optional)

On the *Back up* page, **Settings of your apps** lists those settings folders that exist on this computer (caches and
logs are left out). **Add to backup** puts one into the backup as an extra folder called `Settings - <app>`; from the
command line use `carryall backup … --app-settings` (and `carryall apps settings` to see the list first). Restoring
brings the folder back like any other; copying the files into place for the new system is up to you, because the same
app can keep different things in different places on Windows and Linux. Settings can contain saved logins and tokens,
so encrypt a backup that includes them. Apps outside this short list, and anything an app keeps in the Windows registry,
are not found automatically: use *Add a folder…* for those.

### What the plan shows (optional)

| Section | Meaning |
|---|---|
| Ready to install | The same app is available for the target system |
| Alternative | The app doesn't exist there; here is the closest equivalent (you can switch to another candidate) |
| No equivalent | Nothing suitable in the catalog (for example, tied to one platform) |
| Not recognised | Apps Carryall has no mapping for. A package with the same name is offered, **unticked**, where one may exist |

**Check availability** asks the target's package managers whether each package really exists in its repositories right
now, and re-ranks the choices (for example, picks the Flatpak when the distro's own repository lacks the package).
Packages come and go, so the app shows *when* the check was made ("Checked 3 minutes ago", a warning when it is more
than an hour old, "Not checked yet"), and the script's header carries the same information. Check again just before you
install, on the computer you will install on. Libraries, drivers, runtimes and redistributables are left out of the plan
automatically.

**Apps the catalog does not know.** For those, Carryall tries the name the app had on the old system as a package name
(for apt, dnf, pacman, zypper, apk, xbps, snap, Chocolatey, Scoop and Homebrew; never for Flatpak or winget, whose ids
cannot be guessed). A same-name package may be a *different program*, so these are never ticked for you and are marked
**Same-name guess**. With `--guesses` on the command line (which needs `--check`), only guesses that were found in the
target's repositories are included, and the script says they are guesses.

**What the script will do to your computer.** The scripts run your package managers as you, so they can ask for
administrator rights. The *Install* card, the script's first lines and the saved report list this per package manager,
for example "15 packages with DNF: runs with administrator rights, through sudo", "6 with Flatpak: installs system-wide
and asks for your password", "AUR packages are built as you, then your helper asks for sudo", "Chocolatey needs
PowerShell started as administrator". Read the script before you run it; it is plain text.

The scripts are plain `sh` (Linux targets) or PowerShell (Windows targets). They only contain package names taken
from the built-in catalog (or the checked same-name guesses above), never text from the app list, and they have a
**dry-run** variant that shows what would be installed without installing anything. A step whose package manager is
missing is skipped and counted, not hidden.

The catalog (`data/catalog.json`, 93 apps across browsers, office, media, graphics, development tools, chat, utilities
and security) is a plain JSON file compiled into the program. **You can add your own apps without rebuilding**: put a
`catalog.user.json` in Carryall's settings folder (`%APPDATA%\Carryall` on Windows, `~/.config/Carryall` on Linux)
with the same shape as the built-in file:

```json
{ "apps": [ {
  "id": "my-editor", "name": "My Editor", "cat": "Development",
  "match": ["my editor"],
  "pkgs": { "winget": "Acme.MyEditor", "apt": "my-editor", "flatpak": "org.acme.MyEditor" },
  "licence": "Sign in with your Acme account after installing."
} ] }
```

Your entries are checked: ids use `a-z 0-9 - _`, package names cannot contain shell characters or start with `-`, and
settings folders must start with `{config}`, `{local}`, `{data}` or `{home}` and cannot climb out with `..`. An entry
with the id of a built-in app replaces it; an entry that fails the checks is skipped and reported (in the app and by
`carryall apps …`), and a broken file never removes the built-in catalog.

## Using the app

| Page | What it does |
|---|---|
| Home | Status of your latest backup, how safe it is (3-2-1), the last check, free space on the backup drive, and shortcuts |
| Back up | Pick folders (live size estimates), settings of your apps, destination, password, compression, app list, incremental |
| Restore | Choose which folders or single files to bring back, preview what would happen, where to put them, what to do with existing files (overwrite, skip, keep both), and whether to save the list of apps from the old computer |
| Safe copies | The 3-2-1 rule for your newest backup, the drives and online folders found here, and the places that get a copy of every backup |
| Apps | See the apps from this computer, a backup or a saved list, and save or copy the list. An optional section plans and scripts installing them elsewhere |
| Check a backup | Check an archive end to end without extracting it |
| History | Every backup in your backup folders, automatic ones too, with Restore, Check, Show in folder and Remove from list, and *Remove old backups* |
| Settings | Theme, text size, backup defaults, automatic backups, skipped files, the default restore behaviour, and your stored data (history) |

Shortcuts: `Ctrl+1`…`Ctrl+8` switch pages, `F1` shows all shortcuts, `Esc` closes dialogs. Drop a folder on the
window to back it up, an archive to restore or verify it, or an app list `.json` to plan from it.

Backups skip `node_modules`, `.git`, `__pycache__`, `.cache`, temporary files and similar by default; change that in
Settings or with `--exclude`.

## Command line

```sh
carryall backup  OUT.tar.zst DIR [DIR…] [--no-apps] [--level 1-19] [-x PATTERN] [--no-default-excludes]
                 [--incremental EARLIER_BACKUP [--full-every N]] [--app-settings] [--keys]
carryall restore ARCHIVE DEST [--standard] [--only LABEL] [--conflict overwrite|skip|keep-both] [--no-app-list] [--base FOLDER]
                 [--path FILE_OR_FOLDER] [--preview] [--ignore-space]
carryall list    ARCHIVE [--find TEXT]        # every file in a backup
carryall verify  ARCHIVE [--base FOLDER]
carryall info    ARCHIVE                      # what is inside: folders, size, source OS, app list, earlier backups needed
carryall licenses                             # Carryall's licence and those of the libraries inside it
carryall checklist                            # steps that usually follow a restore on this computer (Carryall never runs them)

carryall auto-backup --dir BACKUPS [--name NAME] [--no-incremental] [--full-every N] DIR [DIR…]     # one automatic backup (what a schedule runs)
                 [--keep N] [--verify-days N] [--copy-to FOLDER|REMOTE:FOLDER]…                             # also for schedule add
carryall schedule add NAME --dir BACKUPS [--every hourly|daily|mon…sun] [--at HH:MM] [--password-file FILE] DIR [DIR…]
carryall schedule list | remove NAME
carryall clean   BACKUPS --name NAME --keep N [--yes]   # remove old sets; without --yes it only shows them
carryall drives                               # drives and online folders a backup could be kept on
carryall push    ARCHIVE FOLDER|REMOTE:FOLDER # copy a backup, and those it needs, to another drive or online
carryall pull    REMOTE:FOLDER BACKUPS        # bring the backups back
carryall password set|check|remove NAME       # a password in the system's password store, used with --keyring NAME

carryall apps managers                        # package managers found on this computer
carryall apps scan   [-o apps.json] [--all]   # list installed apps
carryall apps list   [--from local|apps.json|ARCHIVE] [--format md|csv|json] [--all] [-o FILE]   # just show the list
carryall apps settings                        # settings folders of known apps on this computer
carryall apps plan   [--from local|apps.json|ARCHIVE] [--target local|PRESET|apt,flatpak] [--check] [--guesses] [--json]
carryall apps script [--from …] [--target …] [-o install.sh|install.ps1] [--dry-run] [--no-refresh] [--check] [--guesses]
carryall apps check  --manager apt            # does every catalog package exist in this distro's repositories?
```

Target presets: `windows`, `apt`, `dnf`, `pacman`, `omarchy` (pacman, the AUR through `yay` or `paru`, and Flatpak),
`zypper`, `apk`, `xbps`, `portage`, `nix`, `flatpak`.
**Passwords.** In a terminal Carryall asks when an archive needs one; add `-p` to `backup` to type a new one. For
scripts use `--keyring NAME`, `--password-file FILE` (a file only you can read) or `CARRYALL_PASSWORD`.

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
Does **not**: permissions and ownership on Windows, ACLs, application settings stored in the Windows registry, and
**symbolic links** (links are not followed or stored; the backup log and result name how many were skipped).
Dotfiles and config folders are only included if you add them (or add an app's settings folder, above). Don't blindly
restore `~/.ssh` or browser profiles from one OS onto another.

Names Windows cannot store (`a:b.txt`, `CON`, trailing dots) are renamed on restore to Windows, and the result message
says how many. Two names that differ only by case can collide on Windows.

## Archive format

`.tar.zst` (tar compressed with zstd, multithreaded). Entries, in order:

1. `carryall.json`: version, source OS, host, user, folders, counts. An incremental backup (version 3) also carries its
   own id, its position in the chain and the id, name and date of every earlier backup it needs
2. `apps.json` (optional): the installed-app list
3. `<Label>/<relative/path>`: your files, `/` separators (an incremental backup holds only new or changed files)
4. `manifest.json`: path, size, SHA-256 and which backup holds the content of every file in the *whole* current state

An unencrypted archive can be opened with standard tools (`tar --zstd -xf`); an incremental one only contains its own
changed files. Restore checks every entry name and stops with an error at the first one that tries to leave the
destination folder; see [SECURITY.md](SECURITY.md).

### Encryption format (`.enc`)

```
"PBENC1" | salt (16) | stream nonce (19) | chunks…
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
| Unit tests | Encryption edge cases, archive round-trip, incremental chains, restore path safety, scheduler command and unit-file generation, package-manager output parsers, catalog and user-catalog checks, plan and script safety | `cargo test` |
| GUI self-test | The real GUI code path: encrypted backup → verify → restore (including the saved app list) → byte-for-byte comparison | `CARRYALL_SELFTEST=<empty dir> carryall` |
| Linux distributions | In a throwaway machine per distro: package-manager detection, scanning real installed packages, the catalog against that distro's live repositories, dry-run and real installs from generated scripts, same-name guesses, backup/verify/restore, wrong password and truncated archive | `tests/linux/run-wsl.ps1` (WSL) or `tests/linux/run-docker.sh` (Docker) |
| Incremental and automatic | Encrypted full → incremental → incremental chain, restore (also with a deleted file and a missing earlier backup), `--base`, damage in an earlier backup, `--full-every`, the password-file rules, four automatic runs, generated systemd units checked with `systemd-analyze verify`, a real crontab add/list/replace/remove | `tests/linux/incremental-test.sh <binary>` |
| Preview, single files, clean-up, copies, passwords | The command line as a person uses it, with small stand-ins for `rclone` and `secret-tool` so nothing real is touched | `tests/linux/features-test.sh <binary>` |
| Read once | Counts with `strace` how many bytes of a 64 MiB file are read during a backup (it must be 64 MiB, once) | `tests/linux/read-once-test.sh <binary>` |
| Windows ⇄ Linux | An encrypted archive made on Windows restored on Linux and the reverse, checksums compared (needs the console build of the Windows exe, see [Command line](#command-line)) | `tests/linux/cross-os.ps1` |
| Linux packaging | `install.sh` and `uninstall.sh` in a throwaway home | `tests/linux/packaging-test.sh` |
| `.deb` / `.rpm` / Arch package | Install the package, check its files, use it from the command line (backup, verify, restore, wrong password), verify the package, remove it and check nothing is left | `tests/linux/package-install-test.sh <package>` |
| Flatpak | The installed Flatpak with its real runtime: that it sees this computer and not its sandbox, backup and restore, refusing folders only the sandbox has, a cron job, `rclone`, the GUI self-test | `tests/linux/flatpak-test.sh` |
| Nix | Real `nix-env` availability checks and installs from a generated script | `tests/linux/nix-test.sh <binary> <fixtures>` |

`tests/linux/distro-test.sh` is the one script behind the distribution tests. It installs packages as root, so run it
only in disposable machines. `tests/fixtures/known-gaps.txt` lists apps a distribution truly doesn't offer, so a new gap
fails the test while old ones don't. The GitHub Actions workflow (`.github/workflows/ci.yml`) builds and tests on Ubuntu
and Windows, runs the incremental, schedule and read-once tests on the static build, and runs the distribution test in
containers (Debian, Ubuntu, Fedora, AlmaLinux, Arch, openSUSE Tumbleweed and Alpine). Alpine is allowed to fail.

### What has been run

**For 0.1.8** (25 December 2026, on Ubuntu 24.04): the unit tests, `features-test.sh`, `incremental-test.sh`,
`keys-test.sh` and `read-once-test.sh`. `flatpak-test.sh` runs on GitHub for each release, with the runtime from Flathub.
The Flatpak was not tried on a real desktop: not its file dialogs, a USB stick, or the desktop's password store.

**For 0.1.4** (22 December 2026, on a Fedora 45 laptop, everything in throwaway containers):

- `distro-test.sh`, no failures: Debian 13 (38 checks), Ubuntu 24.04 (38), Fedora 45 (37), AlmaLinux 9 (39), Arch (38),
  Manjaro (38), openSUSE Tumbleweed (38) and Leap 15.6 (38), Alpine (37) and Void (38). On Gentoo only the package
  manager detection, the app scan and `carryall checklist` were run.
- Unit tests on Linux and, for the Windows build, under Wine (not on a real Windows PC); the GUI self-test on a virtual
  X11 screen; `features-test.sh`, `incremental-test.sh`, `keys-test.sh`, `read-once-test.sh`, `packaging-test.sh`.
  `schedule-limits-test.sh` without its systemd part.
- Copies with the real `rclone` over SFTP and WebDAV to a server on the same machine, passwords in a real GNOME Keyring,
  and the password prompts on a real terminal.
- Not run on this version: S3 and cloud drives, KWallet, the `.deb`, `.rpm` and Arch packages, the release workflow on
  GitHub, and anything on a real Windows PC.

**The 0.1.2 release files.** Last full run: 21 December 2026, on version 0.1.2 (the release files in `dist/release-0.1.2`), on a Windows 11 PC with
each distribution in its own WSL2 instance (real package managers, real network; the instances were reused from
earlier runs, not recreated). Everything below was run on the 0.1.2 files. Where a result was run on an earlier build
instead, the text says so.

**Distribution test** (`tests/linux/run-wsl.ps1`, the static command-line build):

| Distribution | Package manager | Checks passed |
|---|---|---|
| Debian 13 | apt | 36 / 36 |
| Ubuntu 24.04 | apt | 36 / 36 |
| Fedora 44 | dnf | 36 / 36 |
| AlmaLinux 9 (with EPEL) | dnf | 37 / 37 |
| Arch Linux | pacman | 36 / 36 |
| openSUSE Tumbleweed | zypper | 36 / 36 |

**Also passing**

- *Unit tests*: 74 on Windows with the GUI build and 73 with the command-line-only build, and 77 in the Linux check step
  of the Arch package (the GUI build, release). Some tests only run on Unix, for file permissions.
- *Windows ⇄ Linux* (`tests/linux/cross-os.ps1`, the Windows console build) on all six distributions: encrypted archives
  restored on the other system byte for byte (accents, CJK, spaces, CRLF, empty and binary files), and names Windows
  can't store renamed rather than dropped.
- *Packages* (`tests/linux/package-install-test.sh`): the `.deb` on Debian 13 (17 / 17 checks), the `.rpm` on AlmaLinux 9
  (16 / 16) and the Arch package on Arch Linux (16 / 16). Each was installed, checked with `dpkg -V`, `rpm -V` or
  `pacman -Qkk`, used for an encrypted backup, verify and restore, and removed without leftovers. The Arch package is
  built with `makepkg`, which runs the unit tests first. Installing with recommended packages switched on, as a desktop
  does, pulls in the libraries the GUI loads for Wayland and for X11; the GUI self-test below runs that way.
- *Incremental and automatic backups* (`tests/linux/incremental-test.sh`): 37 / 37 on Debian 13 with the installed `.deb`
  (encrypted full → incremental → incremental chain, restore identical with a deleted file, a missing earlier backup
  named and nothing written, `--base`, damage in an earlier backup detected, `--full-every`, four automatic runs, log and
  lock behaviour, generated systemd units accepted by `systemd-analyze verify`, a real crontab add, list, replace and
  remove). `tests/linux/schedule-limits-test.sh`: 32 / 32 on Debian 13 (failures are logged and say why, a full disk
  keeps the earlier backup and leaves no half-written file, a second run waits for the lock, desktop notices, a
  missing program is reported, and cron fires a scheduled backup by itself).
- *Each file is read once*: with `strace`, a 64 MiB file is read exactly 64 MiB (67,108,864 bytes) during a backup. A
  unit test checks that the progress bar passes at least four positions inside one 48 MiB file.
- *Speed and memory* (Debian 13 in WSL, the installed `.deb`; the memory is the largest peak `/usr/bin/time` reported):
  - 150,003 ordinary files (529 MB): a full backup 4.0 s and 162 MiB; verify 1.4 s and 82 MiB; the first automatic backup
    3.6 s and 162 MiB; an automatic backup with nothing changed 2.2 s and 187 MiB; verifying a chain 1.6 s and 116 MiB;
    restore 10.4 s and 95 MiB. The restored files match the source.
  - 1,000,000 files (477 MB): backup 31 s and 477 MiB; verify 3.2 s; restore 70 s and 582 MiB. Every file matches.
  - 1,800,000 files with paths of about 495 characters (858 MB): backup 7 min and 3.8 GiB; verify passes; restore 3 min
    37 s and 4.2 GiB. Every file matches.
  - 2,200,000 files with paths of 194 characters (1.0 GB), encrypted, on the final build: backup 8 min 12 s and 2.2 GiB;
    verify 12 s and 2.1 GiB; restore 4 min 15 s and 2.7 GiB. Every file matches (`diff -r`). The restore also writes the
    app list next to the restored folder, which is why it reports one more file than the backup held.
  - One 9.0 GB file: backup 32 s and 107 MiB; verify 17 s and 71 MiB; restore 30 s and 71 MiB. The restored file has the
    same SHA-256 as the source.
- *Speed and memory on Windows* (this PC, Windows 11, the final console build; 150,000 files of random data, 537 MB;
  peak memory sampled while each step ran): a full backup 16 to 17 s and 170 MiB; verify 1.0 s and 93 MiB; the first
  automatic backup 18 to 25 s and 170 MiB; an automatic backup with nothing changed 1.3 s and 163 MiB. Restore took
  143 to 177 s and 113 MiB, about fifteen times the Linux time for the same files. The cause was not established; a
  likely one is the antivirus scanning each new file, which was not tested. In one rerun the backup took 646 s; the
  same backup run alone took 17 s, and that difference was not explained. Every file restored byte for byte.
- *Valgrind* (`--error-exitcode=99`): eight steps on 2,000 files (backup, info, verify, restore, two automatic backups,
  verifying and restoring a chain) report no leaks and no invalid memory accesses.
- *FAT32* (a loop-mounted FAT32 image, not a USB stick): a backup of a 4.2 GiB file fails with the plain message, names
  exFAT and NTFS, and leaves no partial file; a 95 MB backup to the same volume is written and verifies. Restoring a
  4.5 GB file onto the volume fails with the same message and leaves no partial file (folders the restore had started
  to create remain); a 100 MB file restores to the same volume byte for byte.
- *Nix*: a real Nix 2.35.6 (installed from Fedora's own repository): availability checks and a real install of
  packages from a generated script (19 / 19).
- *Omarchy*: an Arch machine set up to look like Omarchy (its `os-release`, web-app launchers in
  `~/.local/share/applications`) is recognised, its web apps are listed with their address, and the `omarchy` target
  plans pacman, AUR and Flatpak steps (the AUR step against a stand-in `yay`, see below).
- *GUI self-test* (`CARRYALL_SELFTEST`: backup → verify → restore, then a byte-for-byte check of 40 files), each package
  installed with its recommended libraries, under WSLg, in a Wayland session and in an X11 session: passed ten of ten on
  Debian 13 and Ubuntu 24.04 (`.deb`), Fedora 44 and openSUSE Tumbleweed (`.rpm`), and Arch Linux (package, with its
  optional libraries). The Windows release exe passed too. That is software rendering inside WSL, not a native desktop.
- *Windows*: `schedule add --print` prints the task definition it would register, and the final build's task settings are
  listed in *Windows scheduled task* below. The generated PowerShell script for a Linux app list was dry-run against the
  real winget catalog (10 of 10) on 0.1.1.
- *Windows scheduled task*, on the development PC (Windows 11, running on battery for part of the test), with the 0.1.2
  release exe before the 30-day change: a daily task made by `schedule add` fired on its own at the set time and made an
  encrypted incremental backup on top of an earlier one, and that chain verified and restored byte for byte. Hourly and
  weekly tasks were accepted by Windows with the right triggers and next run times, and `schedule remove` removed all of
  them. The first attempt found the battery bug described under *Automatic backups*: the task was skipped while on
  battery and stayed "Queued"; with the settings changed, the same task ran. On the final build, a daily task made by
  `schedule add` fired at its set time (06:48:01 on 21 December 2026, on AC power), wrote a backup that verified (15 of
  15 files) and restored byte for byte, and `schedule remove` removed the task. Task Scheduler reports the time limit as
  30 days (`P30D`). The battery path was not retested on the final build.
- *Security*: an archive with an entry named `../.bashrc-test` is refused and nothing is written outside the destination;
  `cargo audit` reports no known vulnerabilities (see [SECURITY.md](SECURITY.md)).
- *CI*: the GitHub Actions workflow runs on every push (build and tests on Windows and Linux, the static build, the
  incremental and read-once tests, and the distribution test in a container per distribution; Alpine is allowed to
  fail). Its openSUSE Tumbleweed job failed in two runs for a reason that is in the container image, not in Carryall:
  the image's `busybox-gawk` conflicts with the real `gawk` that Firefox and Kate need, so zypper refused those
  installs (Carryall listed them as failed and printed zypper's message, as it should). The test now swaps in `gawk`
  first. That was reproduced and checked in a WSL openSUSE set up the same way (34 passed with the conflict, 36 of 36
  after the swap).

**Changed in 0.1.2 after testing.** Running every test again on the final build found the problems below; each is fixed
and was rerun:

- *Windows tasks can run for 30 days, not 24 hours.* Windows' default limit of 24 hours would cut a very large backup to a
  slow drive off partway through. A new task has a 30-day limit. Tasks made by an earlier build keep the 24-hour limit
  until `schedule add` is run again.
- *Very large backups.* A backup of 1.8 million files with paths of about 500 characters was written by the earlier 0.1.2
  build, but its verify and restore refused the checksum list as "not plausible", because the list was over the 1 GiB
  limit. The limit is now 16 GiB, and the list is written more compactly. Verify and restore pass on that backup now.
- *Less memory per file.* A file's name was copied once more than it needed to be. On 1.8 million files with long paths,
  the backup's peak memory fell from 5.1 GiB to 3.8 GiB.
- *A drive that cannot hold a large file.* A file over 4 GB on a FAT32 drive gets a plain explanation that names exFAT and
  NTFS, instead of only "File too large (os error 27)".
- *Singular wording.* "1 file", "1 package found" and "The file matches its checksum." Earlier builds printed "1 files".
- *Arch package, X11.* Its optional dependencies now include four X11 libraries (`libxcursor`, `libxi`, `libxrandr`,
  `libxkbcommon-x11`); without them an X11 session stopped at start-up.
- *Packages and recommended libraries.* An earlier build did not list every library the GUI loads, so the program stopped
  at start-up on openSUSE under X11 and on Fedora under Wayland until a library was installed by hand. The packages list
  them now.
- *Compiler warning.* A Windows-only function was reported as unused on Linux; the warning is gone.

The winget script dry run (10 of 10 against the real catalog) was run on 0.1.1 and is not repeated for this release.

### What has **not** been run

- **The real AUR.** The Omarchy and AUR route was only run against a stand-in `yay` that records what it is asked. The
  safety checks of the tool used to build this project blocked building the real `yay` from the AUR (it means
  running someone else's build recipe), so installing from the real AUR with a real helper has **not** been tested.
- **Real Omarchy and Hyprland.** Omarchy was simulated on Arch (see above), not run. The GUI has not been tried on a
  Hyprland desktop.
- **Pop!_OS.** The `.deb` was tested on Debian 13 and Ubuntu 24.04, which Pop!_OS is built on, but not on Pop!_OS itself.
  **NixOS** as an operating system was not tested either: Nix was tested as a package manager on Fedora, and Carryall
  itself has no Nix package.
- **The steps after a restore** (`carryall checklist`) were read on the distributions listed above, but the commands they
  suggest were not run. Fedora Silverblue, Bazzite, RHEL, Mint, Pop!_OS, Omarchy, NixOS and Solus were only simulated in
  unit tests.
- **Gentoo installs (portage), Snap, Homebrew, Chocolatey and Scoop** have never been run on a real system. Their code is
  covered by parser unit tests and syntax checks of the generated scripts, nothing more. Alpine and Void were run in
  containers, not on installed systems.
- **Real installs through winget and Flatpak.** Dry runs and availability checks were run; installing dozens of large
  apps was not.
- **A missed run being caught up on Windows.** The catch-up setting is registered and read back, but the PC was not
  switched off or put to sleep over a scheduled time to see the backup run afterwards. (On Linux it was tested: a
  systemd timer fired by itself, and after the distro was stopped with its timer stamp two days old, the missed run
  happened at start-up. That was a stopped WSL distro, not a power cut.) One attempt on Windows registered a time that had
  already passed; Task Scheduler then schedules the next occurrence rather than a missed run, so that attempt showed
  nothing either way.
- **Speed and memory on Windows** were measured for one tree of 150,000 files on this PC only. Restore there is about
  fifteen times slower than on Linux, and its cause is not established.
- **Restoring a file over 4 GB onto a FAT32 drive** was tested on a loop-mounted FAT32 image in WSL, not on a USB stick.
- **Backups beyond 2.2 million files.** A run of 3 million files on the final build was stopped part way when this PC ran
  out of memory, and was not finished. 3 million files passed on an earlier build, before the last memory change.
- **CI on this version.** Nothing has been pushed, so the GitHub Actions workflow has not run on it.
- **Wayland in WSLg.** In earlier 0.1.2 runs the Wayland session sometimes failed with "Connection reset by peer" (on
  openSUSE and Arch). In the final runs all ten Wayland runs passed. The cause of the earlier failures is not known.
- **Clicking through the schedule form with a mouse** and the native file dialog for the password file. The GUI's
  add, list and remove path was run by the self-test (`CARRYALL_SELFTEST_SCHEDULE=1`) on Windows and under WSLg on
  Debian, and the form's validation has unit tests, but nobody clicked the buttons.
- **Settings folder paths** for the 16 known apps come from each app's documented location. Apart from qBittorrent and
  VLC on the Windows PC used for development they were never checked against a real installation (a folder that does
  not exist is simply not offered).
- **A same-name guess that really exists** was covered by unit tests with simulated availability, and by `--check` on
  six distributions where the guess in the test data did not exist (so it was correctly left out); a guess that is found
  and then really installed was not run.
- **The GUI on a native Linux desktop** (GNOME, KDE, hardware-accelerated rendering) and the **native file dialogs**
  (`xdg-desktop-portal`). The GUI has only run under WSLg. The packages were not tried on Debian 12 or Ubuntu 22.04
  (they should work: the binary needs glibc 2.34 or newer).
- **The Windows exe on other machines.** It was built and run on one Windows 11 PC, and is not code-signed.
- **Real USB sticks, memory cards, network shares and synced online folders.** How they are recognised is tested with a
  pretend `/sys` and pretend settings files, and on one laptop with one internal drive. On Windows it ran only under Wine.
- **Signing in to Dropbox, OneDrive or Google Drive**, and the signing steps of the release workflow on GitHub.
- **A screen reader.** Every control now tells its name and state to one, but nobody has listened to it yet.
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
your real settings or reads this computer's app settings folders):

```powershell
$env:CARRYALL_SCREENSHOTS = "docs\screenshots"; cargo run
$env:CARRYALL_SCREENSHOT_THEME = "dark"     # optional: render every screen in the dark theme to check it
$env:CARRYALL_SCREENSHOT_TEXT = "145"       # optional: render every screen with larger text to check it
```

Layout:

| Path | Purpose |
|---|---|
| `src/core.rs` | Backup, restore and verify engine, including incremental chains |
| `src/crypto.rs` | Streaming encryption |
| `src/auto.rs`, `src/schedule.rs` | Automatic backups and the systemd, cron and Task Scheduler glue |
| `src/cleanup.rs`, `src/remote.rs`, `src/keyring.rs` | Removing old sets, copies through rclone, the system's password store |
| `src/host.rs` | Reading system files and running programs of the computer, also from inside the Flatpak |
| `src/device.rs` | The steps that usually follow a restore, for this computer |
| `src/apps.rs` | Reads installed apps from each package manager |
| `src/catalog.rs`, `data/catalog.json` | App catalog: identifiers per package manager, alternatives, licence notes, settings folders, your own entries |
| `src/plan.rs` | Readable app list, migration plan, same-name guesses, availability checks, script generation |
| `src/cli.rs`, `src/main.rs` | Command line and entry point |
| `src/ui/` | The egui interface |
| `tests/linux/`, `tests/fixtures/` | Distribution test harness |
| `packaging/` | Desktop entry and icon, install scripts, `.deb`, `.rpm`, Flatpak and Arch `PKGBUILD` |

## Limits that remain

Some earlier limitations are gone; the ones below are real and are not something a program can remove.

- **Backups of the same folder.** Incremental backups tell a file changed by its size and modification time, not by
  reading it, so an edit that keeps both unchanged is missed until the next full backup. A chain has to be kept
  together.
- **Automatic backups** need the computer to be on (systemd and Windows catch up on a missed run, cron does not), run on
  Windows only while you are signed in, and need the program to stay where it was when the schedule was made. A password
  in the system's store is only there while you are signed in; a password file can be used by anyone who can read it.
- **Old backups pile up** unless you set how many to keep. When a folder is empty in the newest backup, the last
  set that still has its files is kept on top, in case its drive was only unplugged. Copies elsewhere are never removed for you.
- **The Windows program is not code-signed, and the packages have no GPG signature.** The release workflow can add both
  once the owner has set up an account and a key: see [docs/SIGNING.md](docs/SIGNING.md).
- **The app catalog covers 93 popular apps** (plus the ones you add yourself). For anything else Carryall can only
  offer a same-name package that may be a different program, or leave it for you under "Not recognised".
- **Memory grows with the number of files.** Carryall keeps a record for each file until the archive is written, so a
  backup or a restore needs about 0.5 KB of memory per file for ordinary names and about 2.2 KB per file for paths of
  500 characters. Measured: 1,000,000 ordinary files peaked at 0.5 GB during a backup, and 1,800,000 files with
  500-character paths at 3.8 GB during a backup and 4.2 GB during a restore; 2,200,000 files with 194-character paths at
  2.2 GiB during a backup and 2.7 GiB during a restore. A run of 3 million files on the final build was not finished
  (the PC ran out of memory), so a backup of several million files needs proportionally more memory; split a larger
  tree into several backups.
- **FAT32 drives** (common on USB sticks) cannot hold a file over 4 GB. Carryall says so plainly and leaves no partial
  file behind; use an exFAT or NTFS drive for such a backup.
- **Licences and sign-ins cannot be read from an app**, so they cannot be moved. Carryall tells you which apps need
  them. Settings are only found for about 16 apps, are not applied on the new system for you, and anything kept in
  the Windows registry is out of reach.
- **Package availability changes.** A check is only true for the moment it was made and for the repositories on the
  computer that made it; the app and the script say when that was.
- **Installing system packages needs administrator rights.** The scripts run your package managers as you (with `sudo`
  where needed); Carryall lists exactly what will run, and you should read the script before running it.

Fixed since v0.1.0, from the earlier list of limitations: every file is read once while it is hashed and archived
(measured: a 64 MiB file is read exactly 64 MiB during a backup), and the progress bar moves with the bytes read, so a
single very large file no longer looks paused.

## License

Copyright (C) 2026 Jyothi Vikrama Simha Reddy Dirisinapu. See [AUTHORS.md](AUTHORS.md).

Carryall is free software under the GNU General Public License, version 3 or (at your option) any later version: see
[LICENSE](LICENSE). You may use, change and share it. If you share a changed version, you must share its source code under
the same licence and keep the copyright notices. It comes with no warranty.

Version 0.1.4 and earlier were released under the MIT licence, and those versions stay under it.

The libraries inside Carryall keep their own licences: see [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt),
`carryall licenses`, or **Settings → About → Licences**. After changing dependencies, run
`python3 packaging/third-party-licenses.py`.
