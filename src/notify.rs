//! A desktop notification when an automatic backup fails, or its drive is almost full. Nobody reads a log file, and some failures (the backup drive
//! is not connected) cannot be logged at all.
//!
//! Best effort and never an error: Windows uses a toast through the PowerShell that ships with Windows, Linux uses
//! `notify-send` when it is installed. Set `CARRYALL_NO_NOTIFY=1` to turn it off.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn show(title: &str, body: &str) {
    if cfg!(test) || std::env::var_os("CARRYALL_NO_NOTIFY").is_some() {
        return;
    }
    let body: String = body.chars().take(300).collect();
    send(title, &body);
}

/// Start `c` and wait for it, but never longer than `secs` (a missing notification service can make a client hang).
fn run_limited(mut c: Command, secs: u64) {
    let Ok(mut child) = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return };
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

/// The text goes in through the environment, so no quoting of it is needed in the script.
#[cfg(windows)]
fn send(title: &str, body: &str) {
    use std::os::windows::process::CommandExt;
    const SCRIPT: &str = "$ErrorActionPreference='Stop';\
        [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null;\
        $x = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02);\
        $t = $x.GetElementsByTagName('text');\
        $t.Item(0).AppendChild($x.CreateTextNode($env:CARRYALL_NOTE_TITLE)) | Out-Null;\
        $t.Item(1).AppendChild($x.CreateTextNode($env:CARRYALL_NOTE_BODY)) | Out-Null;\
        $n = [Windows.UI.Notifications.ToastNotification]::new($x);\
        [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\WindowsPowerShell\\v1.0\\powershell.exe').Show($n)";
    let mut c = Command::new("powershell.exe");
    c.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", SCRIPT]).env("CARRYALL_NOTE_TITLE", title).env("CARRYALL_NOTE_BODY", body);
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: a scheduled run must not flash a console
    run_limited(c, 20);
}

#[cfg(all(unix, not(target_os = "macos")))]
fn send(title: &str, body: &str) {
    let mut c = crate::host::command("notify-send");
    c.args(["--app-name=Carryall", "--urgency=critical", "--", title, body]);
    session_bus(&mut c);
    run_limited(c, 8);
}

/// A systemd or cron job does not always have the desktop's message bus in its environment.
#[cfg(unix)]
pub fn session_bus(c: &mut Command) {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        let runtime = std::env::var("XDG_RUNTIME_DIR").ok().or_else(|| {
            let id = Command::new("id").arg("-u").output().ok()?;
            Some(format!("/run/user/{}", String::from_utf8_lossy(&id.stdout).trim()))
        });
        if let Some(r) = runtime.filter(|r| std::path::Path::new(&format!("{r}/bus")).exists()) {
            c.env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={r}/bus"));
        }
    }
}

#[cfg(target_os = "macos")]
fn send(_title: &str, _body: &str) {}
