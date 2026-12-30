//! Backup passwords in the system's own password store, so a schedule does not need one in a plain text file.
//!
//! Linux: the desktop keyring (GNOME Keyring, KWallet and others) through `secret-tool`. Windows: Credential Manager.
//! The store is unlocked by signing in, so a schedule that runs while nobody is signed in still needs a password file.

use anyhow::{Result, anyhow, bail};

pub fn valid_name(n: &str) -> bool {
    let mut chars = n.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric()) && n.len() <= 40 && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn check(name: &str) -> Result<()> {
    if !valid_name(name) {
        bail!("The name of a saved password may only contain letters, digits, '-' and '_'.");
    }
    Ok(())
}

pub fn set(name: &str, password: &str) -> Result<()> {
    check(name)?;
    if password.is_empty() || password.contains(['\n', '\r', '\0']) {
        bail!("The password is empty or contains a line break.");
    }
    imp::set(name, password)?;
    // a store that takes the password but does not give it back must be noticed now, not at 2 a.m.
    if get(name)? != password {
        bail!("The system's password store did not keep the password as it was.");
    }
    Ok(())
}

pub fn get(name: &str) -> Result<String> {
    check(name)?;
    imp::get(name)?.filter(|p| !p.is_empty()).ok_or_else(|| anyhow!("There is no password called {name} in the system's password store. Save it with: carryall password set {name}"))
}

/// False when there was none.
pub fn remove(name: &str) -> Result<bool> {
    check(name)?;
    imp::remove(name)
}

#[cfg(unix)]
mod imp {
    use anyhow::{Context, Result, bail};
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// Run secret-tool. A locked keyring may ask on screen, so wait a while, but not forever: a schedule may be alone.
    fn tool(args: &[&str], input: Option<&str>) -> Result<(bool, String, String)> {
        let mut c = Command::new("secret-tool");
        c.args(args).stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
        crate::notify::session_bus(&mut c);
        let mut child = c.spawn().context("The system's password store needs the program secret-tool (package libsecret or libsecret-tools)")?;
        if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
            // If secret-tool exits early (e.g., locked keyring or missing D-Bus), ignore EPIPE so we still reap the
            // child and surface its stderr message instead of "Broken pipe".
            if let Err(e) = stdin.write_all(text.as_bytes())
                && e.kind() != std::io::ErrorKind::BrokenPipe
            {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        }
        let end = Instant::now() + Duration::from_secs(90);
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break s;
            }
            if Instant::now() > end {
                let _ = child.kill();
                let _ = child.wait();
                bail!("The system's password store did not answer. Is it locked?");
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        // a password and an error message are far smaller than a pipe, so reading after the end cannot block the tool
        let (mut out, mut err) = (String::new(), String::new());
        child.stdout.take().context("no output")?.read_to_string(&mut out)?;
        child.stderr.take().context("no output")?.read_to_string(&mut err)?;
        Ok((status.success(), out, err.trim().to_string()))
    }

    pub fn set(name: &str, password: &str) -> Result<()> {
        let (ok, _, err) = tool(&["store", &format!("--label=Carryall backup password ({name})"), "--", "application", "carryall", "name", name], Some(password))?;
        if !ok {
            bail!("The system's password store refused the password: {err}");
        }
        Ok(())
    }

    pub fn get(name: &str) -> Result<Option<String>> {
        let (ok, out, err) = tool(&["lookup", "--", "application", "carryall", "name", name], None)?;
        if !ok && !err.is_empty() {
            bail!("The system's password store could not be read: {err}");
        }
        Ok(ok.then(|| out.trim_end_matches('\n').to_string()))
    }

    pub fn remove(name: &str) -> Result<bool> {
        if get(name)?.is_none() {
            return Ok(false);
        }
        let (ok, _, err) = tool(&["clear", "--", "application", "carryall", "name", name], None)?;
        if !ok {
            bail!("The system's password store could not remove the password: {err}");
        }
        Ok(true)
    }
}

#[cfg(windows)]
mod imp {
    use anyhow::{Result, bail};
    use std::ffi::c_void;
    use std::io::Error;

    #[repr(C)]
    struct Credential {
        flags: u32,
        kind: u32,
        target: *const u16,
        comment: *const u16,
        last_written: [u32; 2],
        blob_size: u32,
        blob: *const u8,
        persist: u32,
        attribute_count: u32,
        attributes: *const c_void,
        alias: *const u16,
        user: *const u16,
    }

    const GENERIC: u32 = 1;
    const LOCAL_MACHINE: u32 = 2; // kept on this computer, for this user only
    const NOT_FOUND: i32 = 1168;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn CredWriteW(c: *const Credential, flags: u32) -> i32;
        fn CredReadW(target: *const u16, kind: u32, flags: u32, out: *mut *mut Credential) -> i32;
        fn CredDeleteW(target: *const u16, kind: u32, flags: u32) -> i32;
        fn CredFree(p: *const c_void);
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn target(name: &str) -> Vec<u16> {
        wide(&format!("Carryall backup password ({name})"))
    }

    pub fn set(name: &str, password: &str) -> Result<()> {
        let (t, user) = (target(name), wide("carryall"));
        let c = Credential {
            flags: 0,
            kind: GENERIC,
            target: t.as_ptr(),
            comment: std::ptr::null(),
            last_written: [0; 2],
            blob_size: password.len() as u32,
            blob: password.as_ptr(),
            persist: LOCAL_MACHINE,
            attribute_count: 0,
            attributes: std::ptr::null(),
            alias: std::ptr::null(),
            user: user.as_ptr(),
        };
        // SAFETY: every pointer in `c` is null or points to data that lives until the end of this function.
        if unsafe { CredWriteW(&c, 0) } == 0 {
            bail!("Windows Credential Manager refused the password: {}", Error::last_os_error());
        }
        Ok(())
    }

    pub fn get(name: &str) -> Result<Option<String>> {
        let t = target(name);
        let mut p: *mut Credential = std::ptr::null_mut();
        // SAFETY: `t` ends in a zero and `p` is valid for writing.
        if unsafe { CredReadW(t.as_ptr(), GENERIC, 0, &mut p) } == 0 {
            let e = Error::last_os_error();
            if e.raw_os_error() == Some(NOT_FOUND) {
                return Ok(None);
            }
            bail!("Windows Credential Manager could not be read: {e}");
        }
        // SAFETY: the call succeeded, so `p` points to a credential whose blob has `blob_size` bytes, until CredFree.
        let bytes = unsafe {
            let c = &*p;
            let b = if c.blob.is_null() { Vec::new() } else { std::slice::from_raw_parts(c.blob, c.blob_size as usize).to_vec() };
            CredFree(p.cast_const().cast());
            b
        };
        Ok(String::from_utf8(bytes).ok())
    }

    pub fn remove(name: &str) -> Result<bool> {
        let t = target(name);
        // SAFETY: `t` ends in a zero.
        if unsafe { CredDeleteW(t.as_ptr(), GENERIC, 0) } == 0 {
            let e = Error::last_os_error();
            if e.raw_os_error() == Some(NOT_FOUND) {
                return Ok(false);
            }
            bail!("Windows Credential Manager could not remove the password: {e}");
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_start_with_a_dash() {
        assert!(valid_name("backup-1_a"));
        for bad in ["", "-daily", "--help", "a b", "a/b", &"x".repeat(41)] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }
}
