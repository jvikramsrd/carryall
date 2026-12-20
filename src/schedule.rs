//! Scheduled backups: registers `carryall auto-backup …` with the system's own scheduler.
//!
//! * Linux: a systemd *user* timer (runs missed backups after the computer was off: `Persistent=true`), or a cron
//!   line where systemd user units are not available.
//! * Windows: a Task Scheduler task that runs as you, while you are signed in.
//!
//! Nothing here runs a backup itself, and nothing is changed except the one task named `carryall-<name>`
//! (`Carryall\<name>` on Windows). Every value that ends up in a unit file, crontab line or task is quoted for
//! that scheduler, and values that cannot be quoted safely are refused.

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

/// A Windows command-line word for the Task Scheduler's `/TR`. `"` and `%` cannot be represented safely there.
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
    let mut cmd = sh_quote(&s.exe.to_string_lossy())?;
    for a in &s.args {
        cmd.push(' ');
        cmd.push_str(&sh_quote(a)?);
    }
    // cron turns every unescaped % into a line break
    Ok(format!("{when} {} # carryall:{}", cmd.replace('%', "\\%"), s.name))
}

/// The arguments for `schtasks /Create`.
pub fn schtasks_create_args(s: &Spec) -> Result<Vec<String>> {
    if !valid_name(&s.name) {
        bail!("The schedule name may only contain letters, digits, '-' and '_'.");
    }
    let mut tr = win_quote(&s.exe.to_string_lossy())?;
    for a in &s.args {
        tr.push(' ');
        tr.push_str(&win_quote(a)?);
    }
    if tr.chars().count() > 261 {
        bail!("The command is {} characters long, but Windows Task Scheduler accepts at most 261. Use shorter folder paths.", tr.chars().count());
    }
    let mut v: Vec<String> = vec!["/Create".into(), "/TN".into(), format!("Carryall\\{}", s.name), "/TR".into(), tr];
    let at = format!("{:02}:{:02}", s.hour, s.minute);
    match s.every {
        Every::Hourly => v.extend(["/SC", "HOURLY", "/MO", "1", "/ST"].map(String::from).into_iter().chain([format!("00:{:02}", s.minute)])),
        Every::Daily => v.extend(["/SC", "DAILY", "/ST"].map(String::from).into_iter().chain([at])),
        Every::Weekly(d) => v.extend(["/SC", "WEEKLY", "/D"].map(String::from).into_iter().chain([DAYS[d as usize % 7].2.to_string(), "/ST".to_string(), at])),
    }
    v.push("/F".into());
    Ok(v)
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
    if ok(Command::new("systemctl").args(["--user", "show-environment"])) {
        return Ok(Backend::Systemd);
    }
    // `crontab -l` fails with a status of 1 when the user has no crontab yet, but it must at least start
    if Command::new("crontab").arg("-l").output().is_ok() {
        return Ok(Backend::Cron);
    }
    bail!("Neither systemd user timers nor cron are available on this computer, so there is nothing to schedule with.")
}

fn unit_dir() -> Result<PathBuf> {
    Ok(dirs::config_dir().ok_or_else(|| anyhow!("no configuration folder"))?.join("systemd").join("user"))
}

fn read_crontab() -> Result<String> {
    let o = Command::new("crontab").arg("-l").output().context("running crontab")?;
    // no crontab yet is an empty one
    Ok(if o.status.success() { String::from_utf8_lossy(&o.stdout).into_owned() } else { String::new() })
}

fn write_crontab(text: &str) -> Result<()> {
    use std::io::Write;
    let mut child = Command::new("crontab").arg("-").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn().context("running crontab")?;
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
            if !ok(Command::new("systemctl").args(["--user", "daemon-reload"])) || !ok(Command::new("systemctl").args(["--user", "enable", "--now", &format!("carryall-{}.timer", s.name)])) {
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
            let args = schtasks_create_args(s)?;
            if print_only {
                // as it would be typed in a command prompt: inner quotes are escaped with a backslash
                return Ok(format!("schtasks {}", args.iter().map(|a| if a.contains([' ', '"']) { format!("\"{}\"", a.replace('"', "\\\"")) } else { a.clone() }).collect::<Vec<_>>().join(" ")));
            }
            let out = Command::new("schtasks").args(&args).output().context("running schtasks")?;
            if !out.status.success() {
                bail!("Task Scheduler refused the task: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(format!("Scheduled with {} (Carryall\\{}). It runs as you while you are signed in.", backend.label(), s.name))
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
            let _ = Command::new("systemctl").args(["--user", "disable", "--now", &format!("carryall-{name}.timer")]).output();
            for ext in ["timer", "service"] {
                let p = dir.join(format!("carryall-{name}.{ext}"));
                if std::fs::read_to_string(&p).is_ok_and(|t| t.starts_with(MARK)) {
                    std::fs::remove_file(&p)?;
                }
            }
            let _ = Command::new("systemctl").args(["--user", "daemon-reload"]).output();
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
            let out = Command::new("schtasks").args(["/Delete", "/TN", &format!("Carryall\\{name}"), "/F"]).output().context("running schtasks")?;
            if !out.status.success() {
                bail!("Could not remove the task: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
            Ok(format!("Removed the schedule {name}. Backups already made were not touched."))
        }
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
                        v.push(format!("{name}  ({cal})"));
                    }
                }
            }
        }
        Backend::Cron => {
            for l in read_crontab()?.lines() {
                if let Some((job, name)) = l.rsplit_once("# carryall:") {
                    v.push(format!("{}  ({})", name.trim(), job.split_whitespace().take(5).collect::<Vec<_>>().join(" ")));
                }
            }
        }
        Backend::Schtasks => {
            let out = Command::new("schtasks").args(["/Query", "/FO", "CSV", "/NH"]).output().context("running schtasks")?;
            for l in String::from_utf8_lossy(&out.stdout).lines() {
                let mut f = l.trim_start_matches('"').split("\",\"");
                if let (Some(n), next) = (f.next(), f.next()) {
                    if let Some(name) = n.strip_prefix("\\Carryall\\") {
                        v.push(format!("{name}  (next run: {})", next.unwrap_or("?")));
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
}

pub fn make_spec(n: &NewSchedule) -> Result<Spec> {
    if !valid_name(&n.name) {
        bail!("The schedule name may only contain letters, digits, '-' and '_'.");
    }
    if n.dirs.is_empty() {
        bail!("Choose at least one folder to back up.");
    }
    let mut args: Vec<String> = Vec::new();
    if let Some(f) = &n.password_file {
        crate::auto::read_password_file(f)?; // fail now, not at 2 a.m.
        args.extend(["--password-file".to_string(), std::path::absolute(f)?.to_string_lossy().into_owned()]);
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
    args.extend(folders.iter().map(|f| plain(f)));
    Ok(Spec { name: n.name.clone(), every: n.every, hour: n.hour, minute: n.minute, exe: this_program()?, args })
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
    fn windows_tasks_are_quoted_and_limited() {
        let mut s = spec(&["auto-backup", "--dir", "D:\\My Backups\\", "--name", "docs"]);
        s.exe = PathBuf::from("C:\\Program Files\\Carryall\\carryall.exe");
        let a = schtasks_create_args(&s).unwrap();
        assert_eq!(&a[..3], ["/Create", "/TN", "Carryall\\docs"]);
        assert_eq!(a[4], "\"C:\\Program Files\\Carryall\\carryall.exe\" auto-backup --dir \"D:\\My Backups\\\\\" --name docs");
        assert!(a.windows(2).any(|w| w == ["/SC", "DAILY"]) && a.windows(2).any(|w| w == ["/ST", "02:30"]) && a.last().unwrap() == "/F");
        s.every = Every::Weekly(4);
        let a = schtasks_create_args(&s).unwrap();
        assert!(a.windows(2).any(|w| w == ["/SC", "WEEKLY"]) && a.windows(2).any(|w| w == ["/D", "FRI"]));
        s.every = Every::Hourly;
        assert!(schtasks_create_args(&s).unwrap().windows(2).any(|w| w == ["/ST", "00:30"]));
        for bad in ["a\"b", "100%", "a\nb"] {
            assert!(win_quote(bad).is_err(), "{bad:?}");
        }
        assert_eq!(win_quote("a&b").unwrap(), "\"a&b\"");
        let long = spec(&[&"x".repeat(300)]);
        assert!(schtasks_create_args(&long).unwrap_err().to_string().contains("261"));
    }

    #[test]
    fn a_new_schedule_becomes_one_exact_command() {
        let root = std::env::temp_dir().join(format!("pb-spec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let docs = root.join("My Docs");
        std::fs::create_dir_all(&docs).unwrap();
        let mut n = NewSchedule { name: "docs".into(), dir: root.join("backups"), dirs: vec![docs.clone()], every: Every::Daily, hour: 2, minute: 0, incremental: true, full_every: 7, apps: false, password_file: None };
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
}
