//! A second copy of a backup somewhere else (SFTP, S3, WebDAV, Google Drive and about seventy others).
//!
//! The transfer is done by `rclone`, which people set up themselves (`rclone config`); Carryall never sees those logins.
//! Only encrypted backups leave the computer. Copies are added and never changed or deleted.

use crate::core::{self, Job};
use anyhow::{Context, Result, anyhow, bail};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// `name:folder`, where `name` was set up in rclone. One letter would be a Windows drive, and rclone's inline
/// connection strings (`:sftp,host=…:`) are refused: a login would end up in the schedule.
pub fn valid(dest: &str) -> bool {
    let Some((name, path)) = dest.split_once(':') else { return false };
    name.chars().count() >= 2
        && !name.starts_with(['-', ' '])
        && name.chars().all(|c| c.is_alphanumeric() || "_-.+@ ".contains(c))
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|p| p == "..")
}

fn check(dest: &str) -> Result<()> {
    if !valid(dest) {
        bail!("\"{dest}\" is not an rclone destination. It looks like name:folder, where name is one that `rclone listremotes` shows.");
    }
    Ok(())
}

fn join(dest: &str, file: &str) -> String {
    let d = dest.trim_end_matches('/');
    if d.ends_with(':') { format!("{d}{file}") } else { format!("{d}/{file}") }
}

fn rclone(args: &[&str]) -> Command {
    let mut c = crate::host::command("rclone");
    c.args(["--ask-password=false", "--retries", "3"]).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Run rclone until it ends or the job is cancelled. Uploads take as long as they take.
fn run(args: &[&str], job: &Job) -> Result<(Option<i32>, String, String)> {
    let mut child = rclone(args).spawn().context("This needs rclone (https://rclone.org), which could not be started")?;
    let read = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut b);
            }
            String::from_utf8_lossy(&b).into_owned()
        })
    };
    let out = read(child.stdout.take().map(|x| Box::new(x) as _));
    let err = read(child.stderr.take().map(|x| Box::new(x) as _));
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if let Err(e) = job.check() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if crate::host::missing(status.code()) {
        bail!("This needs rclone (https://rclone.org), which is not installed on this computer");
    }
    Ok((status.code(), out.join().unwrap_or_default(), err.join().unwrap_or_default()))
}

fn last_line(s: &str) -> &str {
    s.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no message").trim()
}

/// Names and sizes of the files at `dest`.
fn listing(dest: &str, job: &Job) -> Result<HashMap<String, u64>> {
    #[derive(serde::Deserialize)]
    struct Item {
        #[serde(rename = "Name")]
        name: String,
        #[serde(rename = "Size")]
        size: i64,
    }
    let (code, out, err) = run(&["lsjson", "--files-only", "--no-modtime", "--no-mimetype", "--", dest], job)?;
    match code {
        Some(0) => Ok(serde_json::from_str::<Vec<Item>>(&out).context("rclone's list could not be read")?.into_iter().map(|i| (i.name, u64::try_from(i.size).unwrap_or(0))).collect()),
        Some(3) => Ok(HashMap::new()), // the folder is not there yet; copying creates it
        _ => bail!("rclone could not list {dest}: {}", last_line(&err)),
    }
}

/// An online account or server that was set up in rclone.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub name: String,
    /// What people call the service: "Google Drive".
    pub service: String,
    /// Kept by a company somewhere else. A server of one's own may be in the next room, so that is not assumed.
    pub far: bool,
}

/// The accounts rclone knows. An error means rclone is not installed, or its settings are locked.
pub fn accounts() -> Result<Vec<Account>> {
    let out = rclone(&["listremotes", "--long"]).output().context("rclone is not installed")?;
    if crate::host::missing(out.status.code()) {
        bail!("rclone is not installed");
    }
    if !out.status.success() {
        bail!("rclone could not list its accounts: {}", last_line(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(parse_accounts(&String::from_utf8_lossy(&out.stdout)))
}

/// `gdrive:   drive` on each line; newer versions add a description.
fn parse_accounts(text: &str) -> Vec<Account> {
    text.lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let kind = rest.split_whitespace().next().unwrap_or("");
            let (service, far) = match kind {
                "drive" => ("Google Drive", true),
                "dropbox" => ("Dropbox", true),
                "onedrive" => ("OneDrive", true),
                "box" => ("Box", true),
                "pcloud" => ("pCloud", true),
                "mega" => ("MEGA", true),
                "protondrive" => ("Proton Drive", true),
                "iclouddrive" => ("iCloud Drive", true),
                "b2" => ("Backblaze B2", true),
                "jottacloud" => ("Jottacloud", true),
                // the S3 protocol is also spoken by servers at home
                "s3" => ("S3 storage", false),
                "sftp" | "smb" | "ftp" | "webdav" => ("Server", false),
                _ => ("Other", false),
            };
            valid(&format!("{name}:")).then(|| Account { name: name.to_string(), service: service.to_string(), far })
        })
        .collect()
}

/// Services rclone can sign in to with nothing but the browser. Google Drive is not one of them any more: rclone's own
/// registration with Google ends in 2026, and everyone needs their own.
pub const SIGN_IN: [(&str, &str); 2] = [("Dropbox", "dropbox"), ("OneDrive", "onedrive")];

/// Let rclone open the browser, where the person signs in. Carryall sees neither the password nor the key it gets.
pub fn connect(kind: &str, job: &Job) -> Result<String> {
    let have = accounts()?;
    let name = (1..).map(|n| if n == 1 { kind.to_string() } else { format!("{kind}{n}") }).find(|n| !have.iter().any(|a| &a.name == n)).unwrap_or_default();
    job.log("Waiting for you to sign in, in your browser".to_string());
    let done = run(&["config", "create", &name, kind], job).and_then(|(code, _, err)| match code {
        Some(0) => Ok(()),
        _ => bail!("The sign-in did not work: {}", last_line(&err)),
    });
    if let Err(e) = done {
        // rclone may have written the account down before the sign-in was finished
        let _ = rclone(&["config", "delete", &name]).output();
        return Err(e);
    }
    Ok(name)
}

/// Copy a backup, and every earlier backup it needs, to `dest`, and check that they arrived whole.
pub fn push(archive: &Path, password: Option<&str>, dest: &str, job: &Job) -> Result<String> {
    check(dest)?;
    let files = crate::copies::needed(archive, password)?;
    if let Some(f) = files.iter().find(|f| !core::is_encrypted(f)) {
        bail!("Only encrypted backups are copied to another place, and {} is not encrypted.", f.display());
    }
    job.progress.set_item(&format!("Copying to {dest}"));
    let there = listing(dest, job)?;
    let mut copied = 0;
    for f in &files {
        let name = f.file_name().and_then(|n| n.to_str()).ok_or_else(|| anyhow!("the file name {} cannot be used", f.display()))?;
        let size = std::fs::metadata(f)?.len();
        match there.get(name) {
            Some(s) if *s == size => continue,
            // rclone's --immutable does not cover copying a single file, so this is checked here
            Some(s) => bail!("{dest} already has a different file called {name} ({} there, {} here). It was left alone. If it is a copy that was cut off, delete it there and try again.", core::human(*s), core::human(size)),
            None => {}
        }
        job.log(format!("Copying {name} ({}) to {dest}", core::human(size)));
        let src = std::path::absolute(f)?;
        let src = src.to_str().ok_or_else(|| anyhow!("the path {} cannot be used", f.display()))?;
        let (code, _, err) = run(&["copyto", "--immutable", "--", src, &join(dest, name)], job)?;
        if code != Some(0) {
            bail!("rclone could not copy {name} to {dest}: {}", last_line(&err));
        }
        copied += 1;
    }
    let there = listing(dest, job)?;
    for f in &files {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if there.get(name) != Some(&std::fs::metadata(f)?.len()) {
            bail!("{name} did not arrive whole at {dest}");
        }
    }
    Ok(format!("{copied} file(s) copied to {dest}."))
}

/// Bring every encrypted backup at `dest` that is not here yet into `dir`.
pub fn pull(dest: &str, dir: &Path, job: &Job) -> Result<String> {
    check(dest)?;
    std::fs::create_dir_all(dir)?;
    let here = std::path::absolute(dir)?;
    let here = here.to_str().ok_or_else(|| anyhow!("the path {} cannot be used", dir.display()))?;
    let (code, _, err) = run(&["copy", "--immutable", "--max-depth", "1", "--include", "*.tar.zst.enc", "--", dest, here], job)?;
    if code != Some(0) {
        bail!("rclone could not copy from {dest}: {}", last_line(&err));
    }
    Ok(format!("The backups at {dest} are now in {}.", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_get_the_name_people_know() {
        let a = parse_accounts("gdrive:   drive\nmy nas:   sftp  At home\nbad,name: s3\n\n");
        assert_eq!(a, [Account { name: "gdrive".into(), service: "Google Drive".into(), far: true }, Account { name: "my nas".into(), service: "Server".into(), far: false }]);
    }

    #[test]
    fn destinations_name_a_remote_and_nothing_else() {
        for ok in ["nas:backups/laptop", "my drive:", "b2:bucket", "s3-eu:a b/c"] {
            assert!(valid(ok), "{ok}");
        }
        for bad in ["", "folder", "C:\\backups", "D:", ":sftp,host=x:dir", "nas,user=x:dir", "-v:x", "nas:../x", "nas:a\nb", "/tmp:x"] {
            assert!(!valid(bad), "{bad:?}");
        }
        assert_eq!(join("nas:", "a"), "nas:a");
        assert_eq!(join("nas:x/", "a"), "nas:x/a");
    }
}
