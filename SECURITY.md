# Security

## Reporting a problem

Please report security problems privately. Use this repository's **Security** tab → **Report a vulnerability**. If
that button is not there, open an issue that says only that you have a security report (no details), and a private
channel will be arranged.

Only the latest release is supported.

## Known issues

### Restore could write outside the destination folder (v0.1.0)

A specially crafted archive could make `carryall restore` (and the Restore page) write a file one folder *above* the
destination, for example `../.bashrc`. The first path component of every entry, the folder label, was joined to the
destination without being checked. It needs a malicious archive that you choose to restore, and it creates or replaces
a file with the permissions your own account has.

It is fixed in version 0.1.1 and in the source on `main`: every entry name is now checked before its file is written,
restore stops at the first unsafe one, and there is a regression test for each way out that was tried. **Until you are
on 0.1.1 or later, do not restore archives you did not make yourself.** v0.1.0 archives you made yourself are not
affected and restore with later versions (they cannot be used as the base of an incremental backup).

### Fixed in 0.1.4

- **An unencrypted archive could put files in `~/.ssh` and similar places.** Restoring to "this computer's own folders"
  (`--standard`) trusted the folder names for keys, so a crafted archive could add a file that was not there yet, such
  as `~/.ssh/authorized_keys`. Carryall only saves keys encrypted, so keys in an unencrypted archive now go to the
  destination folder instead, and the result says so.
- **An encrypted backup could build on an unencrypted one.** Someone who can write to the backup drive could plant an
  unencrypted "earlier backup" with false checksums. The next encrypted incremental backup took them over for files of
  the same size and time, and so left out the real files. An encrypted backup now only builds on an encrypted one.
- **A very small archive could use up all memory**, through an oversized file-name record or checksum list.
- The saved list of apps was written through a link of the same name instead of replacing it. Names in an archive could
  send escape codes to the terminal. On Windows, a `scoop.cmd` in the current folder could run instead of the real one.

- Data is now flushed to the disk before a backup is reported as done, so a power cut right after cannot leave a "finished" backup empty; restored files are written to a unique temporary file and renamed atomically into place.

**Until you have these fixes, do not restore archives you did not make yourself.**

## What Carryall protects, and what it doesn't

**Protected**

- *Encrypted archives* (`.enc`): file names, sizes, contents and the saved app list are unreadable without the
  password, and any change, reordering or truncation is detected when you open the archive. The password is stretched
  with Argon2id (64 MiB, 3 passes), then used with XChaCha20-Poly1305.
- *Unencrypted archives* carry a SHA-256 manifest, so `verify` detects damage and accidental changes. That is **not**
  tamper protection: anyone who can edit the archive can edit the manifest too. Encrypt anything you don't fully trust
  the storage of.
- *Restoring*: each entry name is checked before its file is written, and restore stops at the first unsafe one (no
  `..`, no absolute or drive paths, no empty parts). Links, device files and other special entries are skipped, never created. Existing links at a target
  are replaced rather than written through. Files that collide are both kept. Sizes of the metadata entries are capped
  before they are read, and the checksum list may not be out of proportion to the archive (more than 100 times its size,
  above 256 MB). Keys in an unencrypted archive are never put in their real places.
- *Backing up*: the archive is written to a `.partial` file with owner-only permissions on Linux and moved into place
  when it is complete, so a failed or cancelled backup never destroys an earlier archive, and the archive is never
  backed up into itself. Linux file permissions (for example `0600` on SSH keys) are stored and restored.
- *Incremental backups*: each one records the id, name and date of every earlier backup it needs. Restore finds them
  by name, checks the id in each one's header, and stops *before writing anything* if one is missing or is a different
  backup. Every file read from an earlier backup is checked against the SHA-256 in the newest backup's manifest, so
  damage in an earlier backup is detected. (For an unencrypted chain this is not tamper protection, as above.)
- *Automatic backups*: the schedule stores the path of a password file or the name of a saved password, never the
  password; a schedule is refused if
  `CARRYALL_PASSWORD` is set without one; on Linux a password file that group or others can read is refused, with the
  command to fix it; two runs cannot overlap (lock file).
- *Removing old backups* is off unless you set how many to keep. Whole sets go, never a backup that a kept one needs, and
  nothing is deleted when a backup cannot be read or when the backup, copy or check before it failed.
- *Copies elsewhere* (`push`, `--copy-to`, *Safe copies*): only encrypted archives go online, which includes folders that a
  sync program uploads when Carryall recognises them. Your own drives also take unencrypted ones. A copy on a drive is
  read back and compared, a drive that is missing is never replaced by a folder on this computer, an existing file with the
  same name is never overwritten, and logins stay in rclone's own settings. Inline connection strings are refused, so a login
  cannot end up in a schedule.
- *Your own catalog file* (`catalog.user.json`): read with a size limit; each entry is validated (package names cannot
  contain shell characters or start with `-`, settings paths must start with a known base and cannot use `..`) and one
  that fails is skipped and reported.
- *Installing apps* is always optional. Carryall only writes a script; nothing is installed unless you run it. The
  package names in a script come from Carryall's built-in catalog and are checked (a name with shell metacharacters or
  a leading `-` is dropped). App names read from a backup appear only in comments, reduced to plain characters.

**Not protected**

- Malware or another user on the machine that makes the backup or restore. A process running as you can read your
  files, your password as you type it, and the `CARRYALL_PASSWORD` environment variable if you use it (other processes
  of the same user can read it through `/proc/<pid>/environ`). Prefer the password prompt.
- The password is held in ordinary memory while it is used and is not locked against swapping. The derived key is
  wiped when it is dropped; the password text is not guaranteed to be.
- A password in the system's password store can be read by any program running as you while you are signed in.
- Someone who controls the place your copies go to can delete them, or put back an older backup. They cannot read or change
  one without you noticing.
- A password file lets anyone who can read it open every backup made with it. Carryall can only check that it is
  private on Linux; on Windows keep it in your own profile folder.
- Unattended (scheduled) backups run with your account's rights. Another process running as you can change or remove the
  schedule, the password file or your catalog file; none of that is a boundary Carryall can defend.
- Settings folders added to a backup (*Settings of your apps*, `--app-settings`) can contain saved logins and tokens.
  Encrypt such a backup.
- Same-name package guesses for apps the catalog does not know may be a different program. They are never selected for
  you, are marked in the plan and the script, and the script is plain text for you to read.
- An encrypted archive from someone else is still someone else's: if they gave you the password, it can put keys and
  settings in their real places with `--standard`. Restore it to an empty folder and look first.
- The app asks for a password of at least 8 characters; the command line only warns about a shorter one.
- There is no password recovery and no key escrow.
- The archive format and the way the primitives are combined have not had an independent audit.
- Your backup contains everything you select. Passwords saved in browsers, SSH keys and cloud tokens in your home
  folder are included if you select those folders. Encrypt such archives. Carryall warns when an unencrypted backup
  contains keys it knows (SSH, GPG, cloud tools), but it does not know every place a secret can be.
- Restoring does not restore set-user-ID/set-group-ID bits, ownership or extended attributes.
- Generated install scripts run your package manager with your privileges, and AUR packages (Arch) are built from
  recipes written by volunteers. Read the script, and the recipe, first.

## Dependencies

`cargo audit` (RustSec database, 22 December 2026, run again after `rpassword` was added for the password prompt) reports no known vulnerabilities in the dependency tree. It
reports five crates as unmaintained: `chrono` (direct, used for local time formatting) and four indirect GUI crates
(`ttf-parser`, `zbus_names`, `zvariant`, `zvariant_derive`). None is a vulnerability.
