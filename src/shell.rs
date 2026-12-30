//! Running external tools (package managers) safely: no shell, no stdin, hard timeout.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[allow(dead_code)] // `code` and `stderr` are kept for diagnostics
pub struct Output {
    pub ok: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

fn spawn(program: &str, args: &[&str]) -> std::io::Result<std::process::Child> {
    let build = |prog: &str, a: &[&str]| {
        let mut c = Command::new(prog);
        c.args(a).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        {
            // Package manager parsers match English headers/labels (e.g. apt "Candidate:", pacman "Name").
            // Keep LC_CTYPE intact for UTF-8 package names while forcing English messages.
            c.env("LC_MESSAGES", "C").env("LANGUAGE", "C");
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        c
    };
    match build(program, args).spawn() {
        Ok(c) => Ok(c),
        // Windows shims such as scoop.cmd are not found by CreateProcess; go through cmd.exe.
        Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::NotFound => {
            // cmd.exe re-parses its command line, so refuse anything it would treat as an operator.
            if std::iter::once(&program).chain(args.iter()).any(|a| a.chars().any(|c| c.is_control() || "&|<>^%\"()!".contains(c))) {
                return Err(e);
            }
            let mut a = vec!["/D", "/C", program];
            a.extend_from_slice(args);
            let mut c = build("cmd", &a);
            // cmd.exe looks in the current folder before PATH: a scoop.cmd lying in a download folder must not run
            c.env("NoDefaultCurrentDirectoryInExePath", "1");
            c.spawn()
        }
        Err(e) => Err(e),
    }
}

/// Run `program args…`, capturing output. `None` if it cannot be started or times out.
pub fn run(program: &str, args: &[&str], timeout: Duration) -> Option<Output> {
    let mut child = spawn(program, args).ok()?;
    let mut so = child.stdout.take()?;
    let mut se = child.stderr.take()?;
    let (tx_out, rx_out) = std::sync::mpsc::channel();
    let (tx_err, rx_err) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = so.read_to_end(&mut b);
        let _ = tx_out.send(b);
    });
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = se.read_to_end(&mut b);
        let _ = tx_err.send(b);
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(_) => break None,
        }
    };
    let status = status?;
    // A grandchild that inherited the pipes can keep them open after the tool itself has finished or been
    // killed; waiting for end-of-file forever would hang the app, so give the readers a few seconds and move on.
    let grace = Duration::from_secs(3);
    let stdout = rx_out.recv_timeout(grace).unwrap_or_default();
    let stderr = rx_err.recv_timeout(grace).unwrap_or_default();
    Some(Output {
        ok: status.success(),
        code: status.code(),
        stdout: decode(&stdout),
        stderr: decode(&stderr),
    })
}

/// Tools sometimes emit UTF-16 (wsl.exe) or a BOM; normalise to a String.
pub fn decode(b: &[u8]) -> String {
    if b.len() >= 2 && ((b[0] == 0xFF && b[1] == 0xFE) || (b.len() > 3 && b[1] == 0 && b[3] == 0)) {
        let u: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&u).trim_start_matches('\u{feff}').to_string();
    }
    String::from_utf8_lossy(b).trim_start_matches('\u{feff}').to_string()
}

/// stdout of a successful run.
pub fn out(program: &str, args: &[&str], secs: u64) -> Option<String> {
    run(program, args, Duration::from_secs(secs)).filter(|o| o.ok).map(|o| o.stdout)
}

/// Does `program` start and respond to `--version`-style probing?
pub fn exists(program: &str, probe: &[&str]) -> bool {
    // A failed probe through the cmd.exe fallback means "not found", so require success.
    run(program, probe, Duration::from_secs(15)).is_some_and(|o| o.ok)
}
