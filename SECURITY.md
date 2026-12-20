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
  before they are read, so a hostile archive cannot make the program allocate gigabytes.
- *Backing up*: the archive is written to a `.partial` file with owner-only permissions on Linux and moved into place
  when it is complete, so a failed or cancelled backup never destroys an earlier archive, and the archive is never
  backed up into itself. Linux file permissions (for example `0600` on SSH keys) are stored and restored.
- *Incremental backups*: each one records the id, name and date of every earlier backup it needs. Restore finds them
  by name, checks the id in each one's header, and stops *before writing anything* if one is missing or is a different
  backup. Every file read from an earlier backup is checked against the SHA-256 in the newest backup's manifest, so
  damage in an earlier backup is detected. (For an unencrypted chain this is not tamper protection, as above.)
- *Automatic backups*: the schedule stores the path of a password file, never the password; a schedule is refused if
  `CARRYALL_PASSWORD` is set without one; on Linux a password file that group or others can read is refused, with the
  command to fix it; backups are never deleted by Carryall; two runs cannot overlap (lock file).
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
- A password file lets anyone who can read it open every backup made with it. Carryall can only check that it is
  private on Linux; on Windows keep it in your own profile folder.
- Unattended (scheduled) backups run with your account's rights. Another process running as you can change or remove the
  schedule, the password file or your catalog file; none of that is a boundary Carryall can defend.
- Settings folders added to a backup (*Settings of your apps*, `--app-settings`) can contain saved logins and tokens.
  Encrypt such a backup.
- Same-name package guesses for apps the catalog does not know may be a different program. They are never selected for
  you, are marked in the plan and the script, and the script is plain text for you to read.
- There is no password recovery and no key escrow.
- The archive format and the way the primitives are combined have not had an independent audit.
- Your backup contains everything you select. Passwords saved in browsers, SSH keys and cloud tokens in your home
  folder are included if you select those folders. Encrypt such archives.
- Restoring does not restore set-user-ID/set-group-ID bits, ownership or extended attributes.
- Generated install scripts run your package manager with your privileges, and AUR packages (Arch) are built from
  recipes written by volunteers. Read the script, and the recipe, first.

## Dependencies

`cargo audit` (RustSec database, 20 December 2026, run again after the incremental, scheduling and catalog changes,
which added one small dependency, `zeroize`) reports no known vulnerabilities in the dependency tree. It
reports five crates as unmaintained: `chrono` (direct, used for local time formatting) and four indirect GUI crates
(`ttf-parser`, `zbus_names`, `zvariant`, `zvariant_derive`). None is a vulnerability.
