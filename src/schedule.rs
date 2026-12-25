//! Scheduled backups: registers `carryall auto-backup …` with the system's own scheduler.
//!
//! * Linux: a systemd *user* timer (runs missed backups after the computer was off: `Persistent=true`), or a cron
//!   line where systemd user units are not available.
//! * Windows: a Task Scheduler task that runs as you, while you are signed in, also on battery power, and that
//!   runs a missed backup as soon as it can (the computer was off or asleep at that time).
//!
//! Nothing here runs a backup itself, and nothing is changed except the one task named `carryall-<name>`
//! (`Carryall\<name>` on Windows). Every value that ends up in a unit file, crontab line or task is quoted for
//! that scheduler, and values that cannot be quoted safely are refused.

use crate::host;
use anyhow::{Context, Result, anyhow, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

const MARK: &str = "# Created by Carryall. Remove it with: carryall schedule remove";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Every {
    Hourly,
    Daily,
    /// 0 = Monday … 6 = Sunday
    Weekly(u8),
}

/// The day names of a Task Scheduler XML file, Monday first.
const DAY_ELEMENTS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

const DAYS: [(&str, &str, &str); 7] = [("mon", "Mon", "MON"), ("tue", "Tue", "TUE"), ("wed", "Wed", "WED"), ("thu", "Thu", "THU"), ("fri", "Fri", "FRI"), ("sat", "Sat", "SAT"), ("sun", "Sun", "SUN")];

pub fn parse_every(s: &str) -> Result<Every> {
    let l = s.trim().to_lowercase();
    match l.as_str() {
        "hourly" => Ok(Every::Hourly),
        "daily" => Ok(Every::Daily),
        _ => {
            const FULL: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];
            DAYS.iter().zip(FULL).position(|(d, full)| d.0 == l || full == l).map(|i| Every::Weekly(i as u8)).ok_or_else(|| anyhow!("--every must be hourly, daily, or a weekday (mon … sun)"))
        }
    }
}

/// "HH:MM" (24 hours).
pub fn parse_time(s: &str) -> Result<(u32, u32)> {
    let (h, m) = s.trim().split_once(':').ok_or_else(|| anyhow!("The time must look like 02:30 (24 hours)."))?;
    let (h, m): (u32, u32) = (h.parse().map_err(|_| anyhow!("The hour is not a number."))?, m.parse().map_err(|_| anyhow!("The minute is not a number."))?);
    if h > 23 || m > 59 {
        bail!("The time must look like 02:30 (24 hours).");
    }
    Ok((h, m))
}

/// The `--at` value of a schedule. It is "HH:MM"; for an hourly schedule a bare minute ("30") is accepted too, since
/// only the minute counts there.
pub fn parse_at(every: Every, s: &str) -> Result<(u32, u32)> {
    if every == Every::Hourly && !s.contains(':') {
        let m: u32 = s.trim().parse().map_err(|_| anyhow!("For an hourly schedule, --at is the minute past each hour, for example 30."))?;
        if m > 59 {
            bail!("For an hourly schedule, --at is the minute past each hour, from 0 to 59.");
        }
        return Ok((0, m));
    }
    parse_time(s)
}

pub fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 40 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub name: String,
    pub every: Every,
    pub hour: u32,
    pub minute: u32,
    pub exe: PathBuf,
    /// Everything after the program: `auto-backup --dir … `.
    pub args: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Systemd,
    Cron,
    Schtasks,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::Systemd => "a systemd user timer",
            Backend::Cron => "a cron entry",
            Backend::Schtasks => "a Windows Task Scheduler task",
        }
    }
}

fn clean(arg: &str) -> Result<&str> {
    if arg.chars().any(|c| c.is_control()) {
        bail!("A value contains a line break or control character, which cannot be passed to a scheduler.");
    }
    Ok(arg)
}

// ---------------------------------------------------------------------------
// Quoting
// ---------------------------------------------------------------------------

/// A systemd `ExecStart=` word: double-quoted, with `\`, `"`, `%` (specifiers) and `$` (variables) made literal.
pub fn systemd_quote(arg: &str) -> Result<String> {
    let mut o = String::from("\"");
    for c in clean(arg)?.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '%' => o.push_str("%%"),
            '$' => o.push_str("$$"),
            c => o.push(c),
        }
    }
    o.push('"');
    Ok(o)
}

/// A word for `/bin/sh` inside a crontab line: single-quoted, so nothing in it is interpreted. (`%` is handled for
/// the whole line by `cron_line`.)
pub fn sh_quote(arg: &str) -> Result<String> {
    Ok(format!("'{}'", clean(arg)?.replace('\'', "'\\''")))
}

/// A Windows command-line word for a Task Scheduler action. `"` and `%` cannot be represented safely there.
pub fn win_quote(arg: &str) -> Result<String> {
    let a = clean(arg)?;
    if a.contains('"') || a.contains('%') {
        bail!("Windows tasks cannot contain \" or % in a path or value: {a}");
    }
    if a.is_empty() || a.contains([' ', '\t', '&', '|', '<', '>', '^', '(', ')']) {
        // a trailing backslash would escape the closing quote
        let trimmed = a.trim_end_matches('\\');
        let slashes = a.len() - trimmed.len();
        return Ok(format!("\"{trimmed}{}\"", "\\".repeat(slashes * 2)));
    }
    Ok(a.to_string())
}

// ---------------------------------------------------------------------------
// What each scheduler gets
// ---------------------------------------------------------------------------

fn systemd_calendar(s: &Spec) -> String {
    match s.every {
        Every::Hourly => format!("*-*-* *:{:02}:00", s.minute),
        Every::Daily => format!("*-*-* {:02}:{:02}:00", s.hour, s.minute),
        Every::Weekly(d) => format!("{} *-*-* {:02}:{:02}:00", DAYS[d as usize % 7].1, s.hour, s.minute),
    }
}

/// The two unit files: (service, timer).
pub fn systemd_units(s: &Spec) -> Result<(String, String)> {
    if !valid_name(&s.name) {
        bail!("The schedule name may only contain letters, digits, '-' and '_'.");
    }
    let mut exec = systemd_quote(&s.exe.to_string_lossy())?;
    for a in &s.args {
        exec.push(' ');
        exec.push_str(&systemd_quote(a)?);
    }
    let service = format!(
        "{MARK}\n[Unit]\nDescription=Carryall backup ({name})\n\n[Service]\nType=oneshot\nExecStart={exec}\nNice=10\nIOSchedulingClass=idle\n",
        name = s.name
    );
    let timer = format!(
        "{MARK}\n[Unit]\nDescription=Carryall backup timer ({name})\n\n[Timer]\nOnCalendar={cal}\n# run a missed backup when the computer is next on\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n",
        name = s.name,
        cal = systemd_calendar(s)
    );
    Ok((service, timer))
}

const CRON_BUS: &str = "XDG_RUNTIME_DIR=/run/user/$(id -u) ";

/// One crontab line, tagged so it can be found again.
pub fn cron_line(s: &Spec) -> Result<String> {
    if !valid_name(&s.name) {
        bail!("The schedule name may only contain letters, digits, '-' and '_'.");
    }
    let when = match s.every {
        Every::Hourly => format!("{} * * * *", s.minute),
        Every::Daily => format!("{} {} * * *", s.minute, s.hour),
        Every::Weekly(d) => format!("{} {} * * {}", s.minute, s.hour, d as u32 % 7 + 1),
    };
    // Flatpak finds the message bus through this, and cron does not set it. Without the bus Carryall could not leave the
    // sandbox to read the app list, use the password store or show a notice.
    let bus = if s.args.get(1).is_some_and(|a| a == host::APP_ID) { CRON_BUS } else { "" };
    let mut cmd = format!("{bus}{}", sh_quote(&s.exe.to_string_lossy())?);
    for a in &s.args {
        cmd.push(' ');
        cmd.push_str(&sh_quote(a)?);
    }
    // cron turns every unescaped % into a line break
    Ok(format!("{when} {} # carryall:{}", cmd.replace('%', "\\%"), s.name))
}

/// The day a Task Scheduler trigger "starts". It is long past on purpose: the trigger's time of day and weekday decide
/// when it runs, and a start in the past works the same in every time zone.
const TASK_START_DATE: &str = "2000-01-01";

/// Text for an XML element: `&`, `<` and `>` made literal.
fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The Task Scheduler definition (an XML document) of a schedule, for `schtasks /Create /XML`.
///
/// `schtasks /Create` with command-line switches cannot change a task's *conditions*, and its defaults are wrong for
/// a backup: do not start on battery power, stop when the computer switches to battery, and do not run a start that
/// was missed. On a laptop that means no backups while unplugged. So the task is written out in full, with those
/// three switched off. `start_date` is the day the schedule begins, as `YYYY-MM-DD`.
///
/// A run may take up to 30 days (`ExecutionTimeLimit`). A very large backup to a slow drive can take many hours, and
/// Task Scheduler stops a task at its limit, which would cut the archive off in the middle.
pub fn task_xml(s: &Spec, start_date: &str) -> Result<String> {
    if !valid_name(&s.name) {
        bail!("The schedule name may only contain letters, digits, '-' and '_'.");
    }
    if start_date.len() != 10 || !start_date.chars().all(|c| c.is_ascii_digit() || c == '-') {
        bail!("Internal error: the start date {start_date:?} is not YYYY-MM-DD.");
    }
    let command = win_quote(&s.exe.to_string_lossy())?;
    let args = s.args.iter().map(|a| win_quote(a)).collect::<Result<Vec<_>>>()?.join(" ");
    if command.chars().count() > 260 {
        bail!("The path of the program is {} characters long, but Windows Task Scheduler accepts at most 260. Move Carryall to a shorter folder.", command.chars().count());
    }
    if args.chars().count() > 30_000 {
        bail!("The folders and options are too long for Windows Task Scheduler. Use fewer or shorter folder paths.");
    }
    let by_day = "<ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>".to_string();
    let (hour, repetition, calendar) = match s.every {
        // every hour, from 00:MM until the end of the day; the trigger starts again the next day
        Every::Hourly => (0, "<Repetition><Interval>PT1H</Interval><Duration>P1D</Duration></Repetition>", by_day),
        Every::Daily => (s.hour, "", by_day),
        Every::Weekly(d) => (s.hour, "", format!("<ScheduleByWeek><DaysOfWeek><{} /></DaysOfWeek><WeeksInterval>1</WeeksInterval></ScheduleByWeek>", DAY_ELEMENTS[d as usize % 7])),
    };
    let start = format!("{start_date}T{hour:02}:{:02}:00", s.minute);
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Carryall automatic backup {name}. Created by Carryall; remove it with: carryall schedule remove {name}</Description>
  </RegistrationInfo>
  <Triggers>
    <CalendarTrigger>
      {repetition}
      <StartBoundary>{start}</StartBoundary>
      <Enabled>true</Enabled>
      {calendar}
    </CalendarTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT720H</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{args}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        name = s.name,
        command = xml_text(&command),
        args = xml_text(&args),
    ))
}

/// The bytes of a task file: UTF-16 little endian with a byte order mark, which is what `schtasks /XML` reads.
fn utf16_file(xml: &str) -> Vec<u8> {
    let mut b = vec![0xFF, 0xFE];
    for u in xml.encode_utf16() {
        b.extend(u.to_le_bytes());
    }
    b
}

// ---------------------------------------------------------------------------
// Doing it
// ---------------------------------------------------------------------------

fn ok(cmd: &mut Command) -> bool {
    cmd.output().map(|o| o.status.success()).unwrap_or(false)
}

pub fn detect_backend() -> Result<Backend> {
    if cfg!(windows) {
        return Ok(Backend::Schtasks);
    }
    if ok(host::command("systemctl").args(["--user", "show-environment"])) {
        return Ok(Backend::Systemd);
    }
    // `crontab -l` fails with a status of 1 when the user has no crontab yet, but it must at least start
    if host::command("crontab").arg("-l").output().is_ok_and(|o| !host::missing(o.status.code())) {
        return Ok(Backend::Cron);
    }
    bail!("Neither systemd user timers nor cron are available on this computer, so there is nothing to schedule with.")
}

fn unit_dir() -> Result<PathBuf> {
    Ok(dirs::config_dir().ok_or_else(|| anyhow!("no configuration folder"))?.join("systemd").join("user"))
}

fn read_crontab() -> Result<String> {
    let o = host::command("crontab").arg("-l").output().context("running crontab")?;
    // no crontab yet is an empty one
    Ok(if o.status.success() { String::from_utf8_lossy(&o.stdout).into_owned() } else { String::new() })
}

fn write_crontab(text: &str) -> Result<()> {
    use std::io::Write;
    let mut child = host::command("crontab").arg("-").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn().context("running crontab")?;
    child.stdin.take().ok_or_else(|| anyhow!("crontab has no input"))?.write_all(text.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("crontab refused the new table: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

fn without_job(table: &str, name: &str) -> String {
    let tag = format!("# carryall:{name}");
    let mut out: String = table.lines().filter(|l| !l.trim_end().ends_with(&tag)).map(|l| format!("{l}\n")).collect();
    if out.trim().is_empty() {
        out.clear();
    }
    out
}

/// Register the schedule. With `print_only` nothing is changed: the text that would be installed is returned.
pub fn add(s: &Spec, backend: Backend, print_only: bool) -> Result<String> {
    match backend {
        Backend::Systemd => {
            let (service, timer) = systemd_units(s)?;
            if print_only {
                return Ok(format!("# carryall-{n}.service\n{service}\n# carryall-{n}.timer\n{timer}", n = s.name));
            }
            let dir = unit_dir()?;
            std::fs::create_dir_all(&dir)?;
            for (ext, text) in [("service", &service), ("timer", &timer)] {
                let path = dir.join(format!("carryall-{}.{ext}", s.name));
                if let Ok(old) = std::fs::read_to_string(&path) {
                    if !old.starts_with(MARK) {
                        bail!("{} exists and was not made by Carryall; choose another name.", path.display());
                    }
                }
                std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
            }
            if !ok(host::command("systemctl").args(["--user", "daemon-reload"])) || !ok(host::command("systemctl").args(["--user", "enable", "--now", &format!("carryall-{}.timer", s.name)])) {
                bail!("The unit files were written to {} but systemd did not accept them. Check: systemctl --user status carryall-{}.timer", dir.display(), s.name);
            }
            Ok(format!("Scheduled with {} (carryall-{}.timer). Missed backups run when the computer is next on, as long as you are signed in or lingering is enabled (loginctl enable-linger).", backend.label(), s.name))
        }
        Backend::Cron => {
            let line = cron_line(s)?;
            if print_only {
                return Ok(line);
            }
            let table = without_job(&read_crontab()?, &s.name);
            write_crontab(&format!("{table}{line}\n"))?;
            Ok(format!("Scheduled with {}. Cron only runs while the computer is on at that time; a missed backup is not repeated.", backend.label()))
        }
        Backend::Schtasks => {
            let xml = task_xml(s, TASK_START_DATE)?;
            let task = format!("Carryall\\{}", s.name);
            if print_only {
                return Ok(format!("schtasks /Create /TN {task} /XML task.xml /F\n\nwhere task.xml is:\n{xml}"));
            }
            let file = std::env::temp_dir().join(format!("carryall-task-{}-{}.xml", std::process::id(), s.name));
            std::fs::write(&file, utf16_file(&xml)).context("writing the task file")?;
            let out = host::command("schtasks").args(["/Create", "/TN", &task, "/XML"]).arg(&file).arg("/F").output();
            let _ = std::fs::remove_file(&file);
            let out = out.context("running schtasks")?;
            if !out.status.success() {
                bail!("Task Scheduler refused the task: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(format!("Scheduled with {} ({task}). It runs as you while you are signed in, also on battery power; if the computer was off at that time, it runs the backup as soon as it can.", backend.label()))
        }
    }
}

pub fn remove(name: &str, backend: Backend) -> Result<String> {
    if !valid_name(name) {
        bail!("The schedule name may only contain letters, digits, '-' and '_'.");
    }
    match backend {
        Backend::Systemd => {
            let dir = unit_dir()?;
            let timer = dir.join(format!("carryall-{name}.timer"));
            if !timer.exists() {
                bail!("There is no Carryall schedule called {name}.");
            }
            let _ = host::command("systemctl").args(["--user", "disable", "--now", &format!("carryall-{name}.timer")]).output();
            for ext in ["timer", "service"] {
                let p = dir.join(format!("carryall-{name}.{ext}"));
                if std::fs::read_to_string(&p).is_ok_and(|t| t.starts_with(MARK)) {
                    std::fs::remove_file(&p)?;
                }
            }
            let _ = host::command("systemctl").args(["--user", "daemon-reload"]).output();
            Ok(format!("Removed the schedule {name}. Backups already made were not touched."))
        }
        Backend::Cron => {
            let table = read_crontab()?;
            let new = without_job(&table, name);
            if new == table || !table.contains(&format!("# carryall:{name}")) {
                bail!("There is no Carryall schedule called {name}.");
            }
            write_crontab(&new)?;
            Ok(format!("Removed the schedule {name}. Backups already made were not touched."))
        }
        Backend::Schtasks => {
            let out = host::command("schtasks").args(["/Delete", "/TN", &format!("Carryall\\{name}"), "/F"]).output().context("running schtasks")?;
            if !out.status.success() {
                bail!("Could not remove the task: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
            // Tidy up: remove the now empty "Carryall" folder. Windows refuses ("The directory is not empty") while
            // another task is still in it, so this cannot remove anything else; a failure is of no interest.
            let _ = host::command("schtasks").args(["/Delete", "/TN", "\\Carryall", "/F"]).output();
            Ok(format!("Removed the schedule {name}. Backups already made were not touched."))
        }
    }
}

/// The program a systemd service file starts (the first word of `ExecStart=`).
pub fn systemd_program(service: &str) -> Option<String> {
    let rest = service.lines().find_map(|l| l.strip_prefix("ExecStart="))?;
    let Some(quoted) = rest.strip_prefix('"') else { return rest.split_whitespace().next().map(String::from) };
    let (mut out, mut chars) = (String::new(), quoted.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            '%' | '$' => {
                out.push(c);
                if chars.peek() == Some(&c) {
                    chars.next(); // %% and $$ stand for one
                }
            }
            _ => out.push(c),
        }
    }
    None
}

/// The program of a Carryall crontab line: `<5 time fields> 'program' 'argument'… # carryall:name`.
pub fn cron_program(line: &str) -> Option<String> {
    let mut rest = line;
    for _ in 0..5 {
        rest = rest.trim_start().split_once(char::is_whitespace)?.1;
    }
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(CRON_BUS).unwrap_or(rest).strip_prefix('\'')?;
    let end = rest.find('\'')?;
    if rest[end..].starts_with("'\\''") {
        return None; // a quote inside the path: not worth parsing
    }
    Some(rest[..end].replace("\\%", "%"))
}

/// The inverse of `xml_text`.
fn task_text(xml: &str) -> String {
    xml.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// The program a Task Scheduler task starts (its XML's `<Command>`), or `None` when it cannot be read with certainty.
pub fn task_program(xml: &str) -> Option<String> {
    let c = xml.split("<Command>").nth(1)?.split("</Command>").next()?;
    let c = task_text(c);
    let c = c.trim().trim_matches('"');
    (!c.is_empty() && !c.contains('\u{fffd}')).then(|| c.to_string())
}

/// The folder a schedule saves to: the word after `--dir` in the service file, crontab line or task XML.
pub fn saves_to(job: &str) -> Option<PathBuf> {
    let dir = if let Some((_, rest)) = job.split_once("\"--dir\" ") {
        systemd_program(&format!("ExecStart={rest}"))?
    } else if let Some((_, rest)) = job.split_once("'--dir' ") {
        cron_program(&format!("* * * * * {rest}"))?
    } else {
        let a = task_text(job.split("<Arguments>").nth(1)?.split("</Arguments>").next()?);
        let rest = a.split_once("--dir ")?.1;
        match rest.strip_prefix('"') {
            // backslashes before the closing quote are doubled
            Some(q) => {
                let q = q.split('"').next()?;
                let path = q.trim_end_matches('\\');
                format!("{path}{}", "\\".repeat((q.len() - path.len()) / 2))
            }
            None => rest.split_whitespace().next()?.to_string(),
        }
    };
    (!dir.is_empty() && !dir.contains('\u{fffd}')).then(|| PathBuf::from(dir))
}

/// The folders this computer's schedules save to. Empty when that cannot be found out.
pub fn backup_folders() -> Vec<PathBuf> {
    let jobs: Vec<String> = match detect_backend() {
        Ok(Backend::Systemd) => {
            let units = unit_dir().and_then(|d| Ok(std::fs::read_dir(d)?)).into_iter().flatten().flatten();
            let ours = units.filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("carryall-") && n.ends_with(".service")));
            ours.filter_map(|e| std::fs::read_to_string(e.path()).ok()).collect()
        }
        Ok(Backend::Cron) => read_crontab().unwrap_or_default().lines().filter(|l| l.contains("# carryall:")).map(String::from).collect(),
        Ok(Backend::Schtasks) => {
            let ask = |args: &[&str]| {
                let mut c = host::command("schtasks");
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                }
                c.args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
            };
            let all = ask(&["/Query", "/FO", "CSV", "/NH"]);
            let names = all.lines().filter_map(|l| l.trim_start_matches('"').split("\",\"").next()).filter(|n| n.starts_with("\\Carryall\\"));
            names.map(|n| ask(&["/Query", "/TN", n, "/XML"])).collect()
        }
        Err(_) => Vec::new(),
    };
    jobs.iter().filter_map(|j| saves_to(j)).collect()
}

/// Starts the warning `list` may add to a schedule's line (the GUI shows what follows it on a line of its own).
pub const WARNING: &str = "  - WARNING: ";

/// What `list` adds to a schedule's line when the program it would start is gone (moved, uninstalled, a new download
/// folder): the scheduler would fail every time and nobody would see it.
fn program_note(program: Option<String>) -> String {
    match program {
        Some(p) if !host::exists(&p) => format!("{WARNING}the program {p} is missing, so this will not run. Add the schedule again with the program you use now."),
        _ => String::new(),
    }
}

pub fn list(backend: Backend) -> Result<Vec<String>> {
    let mut v = Vec::new();
    match backend {
        Backend::Systemd => {
            if let Ok(rd) = std::fs::read_dir(unit_dir()?) {
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if let Some(name) = n.strip_prefix("carryall-").and_then(|r| r.strip_suffix(".timer")) {
                        let cal = std::fs::read_to_string(e.path()).ok().and_then(|t| t.lines().find_map(|l| l.strip_prefix("OnCalendar=").map(String::from))).unwrap_or_default();
                        let program = std::fs::read_to_string(e.path().with_extension("service")).ok().and_then(|t| systemd_program(&t));
                        v.push(format!("{name}  ({cal}){}", program_note(program)));
                    }
                }
            }
        }
        Backend::Cron => {
            for l in read_crontab()?.lines() {
                if let Some((job, name)) = l.rsplit_once("# carryall:") {
                    v.push(format!("{}  ({}){}", name.trim(), job.split_whitespace().take(5).collect::<Vec<_>>().join(" "), program_note(cron_program(l))));
                }
            }
        }
        Backend::Schtasks => {
            let out = host::command("schtasks").args(["/Query", "/FO", "CSV", "/NH"]).output().context("running schtasks")?;
            for l in String::from_utf8_lossy(&out.stdout).lines() {
                let mut f = l.trim_start_matches('"').split("\",\"");
                if let (Some(n), next) = (f.next(), f.next()) {
                    if let Some(name) = n.strip_prefix("\\Carryall\\") {
                        let xml = host::command("schtasks").args(["/Query", "/TN", n, "/XML"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
                        v.push(format!("{name}  (next run: {}){}", next.unwrap_or("?"), program_note(xml.and_then(|x| task_program(&x)))));
                    }
                }
            }
        }
    }
    v.sort();
    Ok(v)
}

/// What a person chooses; `make_spec` turns it into the exact command a scheduler will run.
#[derive(Clone, Debug)]
pub struct NewSchedule {
    pub name: String,
    pub dir: PathBuf,
    pub dirs: Vec<PathBuf>,
    pub every: Every,
    pub hour: u32,
    pub minute: u32,
    pub incremental: bool,
    pub full_every: u32,
    pub apps: bool,
    pub password_file: Option<PathBuf>,
    /// Name of a password in the system's password store (instead of a file).
    pub keyring: Option<String>,
    pub keep: u32,
    pub verify_days: u32,
    pub copy_to: Vec<String>,
}

pub fn make_spec(n: &NewSchedule) -> Result<Spec> {
    if !valid_name(&n.name) {
        bail!("The schedule name may only contain letters, digits, '-' and '_'.");
    }
    if n.dirs.is_empty() {
        bail!("Choose at least one folder to back up.");
    }
    let encrypted = n.password_file.is_some() || n.keyring.is_some();
    if !encrypted && n.copy_to.iter().any(|d| !crate::copies::is_folder(d) || crate::drives::at(Path::new(d)).kind == crate::drives::Kind::Online) {
        bail!("Only encrypted backups are copied to another place. Choose a password, or leave the copy out.");
    }
    if let Some(d) = n.copy_to.iter().find(|d| !crate::copies::valid(d)) {
        bail!("\"{d}\" is not a place for a copy. Give the full path of a folder, or name:folder, where name is one that `rclone listremotes` shows.");
    }
    if !encrypted && n.dirs.iter().any(|d| crate::secrets::label_of(d).is_some()) {
        bail!("Keys and app data are only backed up encrypted: choose a password (or a password file), or leave them out.");
    }
    // a scheduler works outside a Flatpak, where only `flatpak run` can start this program
    let (exe, mut args) = if host::flatpak() {
        let flatpak = host::find_program("flatpak").ok_or_else(|| anyhow!("The flatpak command was not found on this computer, so a schedule could not start Carryall."))?;
        (flatpak, vec!["run".to_string(), host::APP_ID.to_string()])
    } else {
        (this_program()?, Vec::new())
    };
    for d in n.dirs.iter().chain([&n.dir]) {
        host::check_reachable(d)?;
    }
    if let Some(f) = &n.password_file {
        crate::auto::read_password_file(f)?; // fail now, not at 2 a.m.
        args.extend(["--password-file".to_string(), std::path::absolute(f)?.to_string_lossy().into_owned()]);
    }
    if let Some(k) = n.keyring.as_ref().filter(|_| n.password_file.is_none()) {
        crate::keyring::get(k)?;
        args.extend(["--keyring".to_string(), k.clone()]);
    }
    let mut folders = Vec::new();
    for d in &n.dirs {
        folders.push(std::fs::canonicalize(d).with_context(|| format!("the folder {} does not exist", d.display()))?);
    }
    // canonical paths on Windows start with \\?\, which the Task Scheduler does not need
    let plain = |p: &Path| p.to_string_lossy().trim_start_matches("\\\\?\\").to_string();
    args.extend(["auto-backup".to_string(), "--dir".to_string(), plain(&std::path::absolute(&n.dir)?), "--name".to_string(), n.name.clone(), "--full-every".to_string(), n.full_every.to_string()]);
    if !n.incremental {
        args.push("--no-incremental".into());
    }
    if !n.apps {
        args.push("--no-apps".into());
    }
    for (flag, v) in [("--keep", n.keep), ("--verify-days", n.verify_days)] {
        if v > 0 {
            args.extend([flag.to_string(), v.to_string()]);
        }
    }
    for d in &n.copy_to {
        args.extend(["--copy-to".to_string(), d.clone()]);
    }
    args.extend(folders.iter().map(|f| plain(f)));
    Ok(Spec { name: n.name.clone(), every: n.every, hour: n.hour, minute: n.minute, exe, args })
}

/// Where the program that will be run lives (it is what the scheduler will start).
pub fn this_program() -> Result<PathBuf> {
    let p = std::env::current_exe().context("finding this program")?;
    Ok(Path::new(&p).to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(args: &[&str]) -> Spec {
        Spec { name: "docs".into(), every: Every::Daily, hour: 2, minute: 30, exe: PathBuf::from("/usr/bin/carryall"), args: args.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn times_and_days() {
        assert_eq!(parse_time("02:30").unwrap(), (2, 30));
        assert_eq!(parse_time("23:59").unwrap(), (23, 59));
        for bad in ["24:00", "12:60", "1230", "a:b", "", "-1:00"] {
            assert!(parse_time(bad).is_err(), "{bad}");
        }
        // hourly: only the minute counts, and it may be given alone
        assert_eq!(parse_at(Every::Hourly, "30").unwrap(), (0, 30));
        assert_eq!(parse_at(Every::Hourly, "05:45").unwrap(), (5, 45));
        for bad in ["60", "x", "-1", ""] {
            assert!(parse_at(Every::Hourly, bad).is_err(), "{bad}");
        }
        assert!(parse_at(Every::Daily, "30").is_err());
        assert_eq!(parse_every("Daily").unwrap(), Every::Daily);
        assert_eq!(parse_every("hourly").unwrap(), Every::Hourly);
        assert_eq!(parse_every("mon").unwrap(), Every::Weekly(0));
        assert_eq!(parse_every("Sunday").unwrap(), Every::Weekly(6));
        assert!(parse_every("monthly").is_err());
        assert!(valid_name("my-docs_2") && !valid_name("a b") && !valid_name("") && !valid_name("../x") && !valid_name(&"x".repeat(41)));
    }

    #[test]
    fn systemd_units_are_complete_and_quoted() {
        let s = spec(&["auto-backup", "--dir", "/home/me/My Backups", "--name", "a\"b%d$HOME\\"]);
        let (service, timer) = systemd_units(&s).unwrap();
        assert!(service.contains("ExecStart=\"/usr/bin/carryall\" \"auto-backup\" \"--dir\" \"/home/me/My Backups\" \"--name\" \"a\\\"b%%d$$HOME\\\\\""), "{service}");
        assert!(service.contains("Type=oneshot") && timer.contains("OnCalendar=*-*-* 02:30:00") && timer.contains("Persistent=true") && timer.contains("WantedBy=timers.target"), "{service}\n{timer}");
        let mut w = s.clone();
        w.every = Every::Weekly(2);
        assert!(systemd_units(&w).unwrap().1.contains("OnCalendar=Wed *-*-* 02:30:00"));
        w.every = Every::Hourly;
        assert!(systemd_units(&w).unwrap().1.contains("OnCalendar=*-*-* *:30:00"));
        assert!(systemd_quote("a\nb").is_err());
        assert!(systemd_units(&Spec { name: "bad name".into(), ..s }).is_err());
    }

    #[test]
    fn cron_lines_are_tagged_and_escape_percent() {
        let s = spec(&["auto-backup", "--name", "50%"]);
        let l = cron_line(&s).unwrap();
        assert_eq!(l, "30 2 * * * '/usr/bin/carryall' 'auto-backup' '--name' '50\\%' # carryall:docs");
        let mut w = s.clone();
        w.every = Every::Weekly(0);
        assert!(cron_line(&w).unwrap().starts_with("30 2 * * 1 "));
        w.every = Every::Hourly;
        assert!(cron_line(&w).unwrap().starts_with("30 * * * * "));
        assert!(cron_line(&spec(&["a\nb"])).is_err());
    }

    /// Whatever is in a name, the shell must hand it to the program as one inert argument.
    #[cfg(unix)]
    #[test]
    fn hostile_values_stay_data_when_cron_runs_the_line() {
        let dir = std::env::temp_dir().join(format!("pb-cron-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let evil = [format!("$(touch {}/pwned1)", dir.display()), format!("`touch {}/pwned2`", dir.display()), format!("'; touch {}/pwned3; '", dir.display()), "a b".to_string(), "it's".to_string(), format!("x; touch {}/pwned4", dir.display())];
        // printf prints "[value]" once per argument, so each value must arrive as exactly one argument
        let mut s = spec(&[]);
        s.exe = PathBuf::from("/usr/bin/printf");
        s.args = std::iter::once("[%s]".to_string()).chain(evil.iter().cloned()).collect();
        let line = cron_line(&s).unwrap();
        // what cron does with the line: drop the five time fields, turn \% back into %, hand the rest to sh
        let cmd = line.rsplit_once(" # carryall:").unwrap().0.splitn(6, ' ').nth(5).unwrap().replace("\\%", "%");
        let out = Command::new("sh").arg("-c").arg(&cmd).output().unwrap();
        let expected: String = evil.iter().map(|e| format!("[{e}]")).collect();
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
        for n in 1..=4 {
            assert!(!dir.join(format!("pwned{n}")).exists(), "pwned{n}: a value was run as a command");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_tasks_run_on_battery_catch_up_and_are_quoted() {
        let mut s = spec(&["auto-backup", "--dir", "D:\\My Backups\\", "--name", "docs"]);
        s.exe = PathBuf::from("C:\\Program Files\\Carryall\\carryall.exe");
        let x = task_xml(&s, "2026-12-20").unwrap();
        // the three defaults of `schtasks /Create` that would stop a laptop from backing up
        assert!(x.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(x.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(x.contains("<StartWhenAvailable>true</StartWhenAvailable>"));
        // a huge backup can run for many hours; Task Scheduler would stop it at a shorter limit
        assert!(x.contains("<ExecutionTimeLimit>PT720H</ExecutionTimeLimit>"));
        assert!(x.contains("<LogonType>InteractiveToken</LogonType>") && x.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(x.contains("<Command>\"C:\\Program Files\\Carryall\\carryall.exe\"</Command>"));
        assert!(x.contains("<Arguments>auto-backup --dir \"D:\\My Backups\\\\\" --name docs</Arguments>"));
        assert!(x.contains("<StartBoundary>2026-12-20T02:30:00</StartBoundary>") && x.contains("<DaysInterval>1</DaysInterval>") && !x.contains("<Repetition>"));
        s.every = Every::Weekly(4);
        let x = task_xml(&s, "2026-12-20").unwrap();
        assert!(x.contains("<DaysOfWeek><Friday /></DaysOfWeek>") && x.contains("T02:30:00</StartBoundary>"));
        s.every = Every::Hourly;
        let x = task_xml(&s, "2026-12-20").unwrap();
        assert!(x.contains("<Interval>PT1H</Interval>") && x.contains("<StartBoundary>2026-12-20T00:30:00</StartBoundary>"));
        // values that are special in XML or in a Windows command line
        for bad in ["a\"b", "100%", "a\nb"] {
            assert!(win_quote(bad).is_err(), "{bad:?}");
        }
        assert_eq!(win_quote("a&b").unwrap(), "\"a&b\"");
        let amp = task_xml(&spec(&["a&b<c>"]), "2026-12-20").unwrap();
        assert!(amp.contains("<Arguments>\"a&amp;b&lt;c&gt;\"</Arguments>"), "{amp}");
        let mut long = spec(&[]);
        long.exe = PathBuf::from(format!("C:\\{}", "x".repeat(300)));
        assert!(task_xml(&long, "2026-12-20").unwrap_err().to_string().contains("260"));
        assert!(task_xml(&s, "tomorrow").is_err());
        // the file the scheduler reads: UTF-16 little endian with a byte order mark
        assert_eq!(&utf16_file("<a>é")[..6], [0xFF, 0xFE, b'<', 0, b'a', 0]);
        assert!(utf16_file("é").ends_with(&[0xE9, 0x00]));
    }

    #[test]
    fn a_new_schedule_becomes_one_exact_command() {
        let root = std::env::temp_dir().join(format!("pb-spec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let docs = root.join("My Docs");
        std::fs::create_dir_all(&docs).unwrap();
        let mut n = NewSchedule { name: "docs".into(), dir: root.join("backups"), dirs: vec![docs.clone()], every: Every::Daily, hour: 2, minute: 0, incremental: true, full_every: 7, apps: false, password_file: None, keyring: None, keep: 0, verify_days: 0, copy_to: vec![] };
        let s = make_spec(&n).unwrap();
        assert_eq!(&s.args[..2], ["auto-backup", "--dir"]);
        assert!(s.args.contains(&"--no-apps".to_string()) && !s.args.contains(&"--no-incremental".to_string()) && !s.args.contains(&"--password-file".to_string()));
        assert!(s.args.last().unwrap().ends_with("My Docs") && !s.args.last().unwrap().starts_with("\\\\?"));
        n.incremental = false;
        assert!(make_spec(&n).unwrap().args.contains(&"--no-incremental".to_string()));
        n.dirs = vec![root.join("missing")];
        assert!(make_spec(&n).unwrap_err().to_string().contains("does not exist"));
        n.dirs = vec![];
        assert!(make_spec(&n).is_err());
        n.dirs = vec![docs.clone()];
        n.name = "bad name".into();
        assert!(make_spec(&n).is_err());
        n.name = "docs".into();
        // a password file must exist, not be empty, and (on Unix) be private
        n.password_file = Some(root.join("nope"));
        assert!(make_spec(&n).is_err());
        let pw = root.join("pw");
        std::fs::write(&pw, "").unwrap();
        #[cfg(unix)]
        {
            // private, so the emptiness is what is refused (a readable file is refused first)
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&pw, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        n.password_file = Some(pw.clone());
        assert!(make_spec(&n).unwrap_err().to_string().contains("empty"));
        std::fs::write(&pw, "correct horse battery staple\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&pw, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(make_spec(&n).unwrap_err().to_string().contains("chmod 600"));
            std::fs::set_permissions(&pw, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let s = make_spec(&n).unwrap();
        assert_eq!(s.args[0], "--password-file");
        assert!(!s.args.iter().any(|a| a.contains("correct horse")), "the password itself must never be part of the command");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn removing_a_cron_job_leaves_the_others() {
        let table = "MAILTO=me\n0 1 * * * /bin/true # carryall:a\n30 2 * * * /bin/false # other\n0 3 * * * 'x' # carryall:docs\n";
        assert_eq!(without_job(table, "docs"), "MAILTO=me\n0 1 * * * /bin/true # carryall:a\n30 2 * * * /bin/false # other\n");
        assert_eq!(without_job("0 3 * * * 'x' # carryall:docs\n", "docs"), "");
    }

    #[test]
    fn the_program_of_a_schedule_can_be_read_back_from_every_backend() {
        let mut sp = spec(&["auto-backup"]);
        for exe in ["/usr/bin/carryall", "/home/me/My Apps/carryall", "/opt/50%/it's here/carryall", "/opt/$HOME/\"q\"/carryall"] {
            sp.exe = PathBuf::from(exe);
            let (service, _) = systemd_units(&sp).unwrap();
            assert_eq!(systemd_program(&service).as_deref(), Some(exe), "systemd {exe}");
            let line = cron_line(&sp).unwrap();
            if exe.contains('\'') {
                assert_eq!(cron_program(&line), None, "a quote in the path is not guessed at");
            } else {
                assert_eq!(cron_program(&line).as_deref(), Some(exe), "cron {exe}");
            }
        }
        for dir in ["/home/me/My Backups", "/mnt/100% $safe", "/b/"] {
            let sp = spec(&["--keyring", "pc", "auto-backup", "--dir", dir, "--name", "pc", "/home/me/Docs"]);
            assert_eq!(saves_to(&systemd_units(&sp).unwrap().0), Some(PathBuf::from(dir)), "systemd {dir}");
            assert_eq!(saves_to(&cron_line(&sp).unwrap()), Some(PathBuf::from(dir)), "cron {dir}");
        }
        for dir in ["D:\\My Backups\\", "D:\\B", "D:\\R & D"] {
            let x = task_xml(&spec(&["auto-backup", "--dir", dir, "--name", "pc"]), "2000-01-01").unwrap();
            assert_eq!(saves_to(&x), Some(PathBuf::from(dir)), "task {dir}");
        }
        assert_eq!(saves_to("[Service]\nExecStart=/bin/true\n"), None);
        assert_eq!(systemd_program("[Service]\nExecStart=/bin/true --x\n").as_deref(), Some("/bin/true"));
        assert_eq!(systemd_program("[Service]\n"), None);
        assert_eq!(cron_program("# nothing"), None);
        let x = task_xml(&Spec { exe: PathBuf::from("C:\\Program Files\\Carry & all\\carryall.exe"), ..spec(&["auto-backup"]) }, "2000-01-01").unwrap();
        assert_eq!(task_program(&x).as_deref(), Some("C:\\Program Files\\Carry & all\\carryall.exe"));
        assert_eq!(task_program("<Command>C:\\caf\u{fffd}\\x.exe</Command>"), None, "text that was not read correctly is not judged");
        // the Flatpak is started by flatpak
        let f = Spec { exe: PathBuf::from("/usr/bin/flatpak"), ..spec(&["run", host::APP_ID, "auto-backup", "--dir", "/home/me/B", "--name", "pc"]) };
        let line = cron_line(&f).unwrap();
        assert!(line.contains("* * * XDG_RUNTIME_DIR=/run/user/$(id -u) '/usr/bin/flatpak' 'run' 'io.github.jvikramsrd.carryall' 'auto-backup'"), "{line}");
        assert_eq!(cron_program(&line).as_deref(), Some("/usr/bin/flatpak"));
        assert_eq!(saves_to(&line), Some(PathBuf::from("/home/me/B")));
        assert_eq!(systemd_program(&systemd_units(&f).unwrap().0).as_deref(), Some("/usr/bin/flatpak"));
        // the warning appears only for a program that is really gone
        assert!(program_note(Some("/definitely/not/here/carryall".into())).contains("is missing"));
        assert_eq!(program_note(None), "");
        let here = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        assert_eq!(program_note(Some(here)), "");
    }
}
