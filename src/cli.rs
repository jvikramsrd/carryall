//! Command-line interface. Running `carryall` with no arguments opens the GUI.

use crate::apps::{self, Inventory};
use crate::core::{self, BackupOptions, Conflict, Job, Msg, Progress, RestoreOptions, Source};
use crate::{catalog, plan};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;

#[derive(Parser)]
#[command(name = "carryall", version, about = "Back up and restore your files and app list across Windows and Linux", after_help = "Run without arguments to open the app.\nSet CARRYALL_PASSWORD to encrypt on backup or decrypt on restore, verify and info.")]
pub struct Cli {
    /// Read the password from the first line of this file (for backups that run without anyone there to type it).
    /// The file must be readable only by you.
    #[arg(long, global = true, value_name = "FILE")]
    pub password_file: Option<PathBuf>,
    #[command(subcommand)]
    pub cmd: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Back up folders into one archive
    Backup {
        out: PathBuf,
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
        /// Do not store the list of installed apps
        #[arg(long)]
        no_apps: bool,
        /// zstd level, 1 (fast) to 19 (small)
        #[arg(long, default_value_t = 3)]
        level: i32,
        /// Extra exclusion pattern (* and ? wildcards); repeatable
        #[arg(long = "exclude", short = 'x')]
        excludes: Vec<String>,
        /// Do not apply the default exclusions (node_modules, .git, *.tmp…)
        #[arg(long)]
        no_default_excludes: bool,
        /// Build on an earlier backup: only files that are new or changed since then are stored. Keep that backup
        /// where it is, because restoring needs it. The same password opens it.
        #[arg(long, value_name = "EARLIER_BACKUP")]
        incremental: Option<PathBuf>,
        /// With --incremental: make a new full backup instead once the chain is this many backups long
        #[arg(long, value_name = "N")]
        full_every: Option<u32>,
        /// Also back up the settings folders of apps found on this computer (see: carryall apps settings).
        /// They can hold saved logins or tokens, so encrypt the backup.
        #[arg(long)]
        app_settings: bool,
        /// Also back up keys and app data found on this computer (SSH, GPG, Claude, AWS, git and more). Needs a password.
        #[arg(long)]
        keys: bool,
    },
    /// Restore an archive
    Restore {
        archive: PathBuf,
        dest: PathBuf,
        /// Put Documents, Pictures… into this computer's own folders
        #[arg(long)]
        standard: bool,
        /// Only restore these folders (labels); repeatable
        #[arg(long = "only")]
        only: Vec<String>,
        /// What to do when a file already exists
        #[arg(long, value_parser = ["overwrite", "skip", "keep-both"], default_value = "overwrite")]
        conflict: String,
        /// Do not write "Apps from <computer>.md" (the list of apps on the old computer) next to the restored files
        #[arg(long)]
        no_app_list: bool,
        /// Where to find the earlier backups an incremental backup builds on, if not in its own folder (a folder,
        /// or one of the files); repeatable
        #[arg(long = "base", value_name = "FOLDER_OR_FILE")]
        bases: Vec<PathBuf>,
    },
    /// Check an archive's checksums without extracting
    Verify {
        archive: PathBuf,
        /// Where to find the earlier backups an incremental backup builds on (see restore --base)
        #[arg(long = "base", value_name = "FOLDER_OR_FILE")]
        bases: Vec<PathBuf>,
    },
    /// Show what is inside an archive
    Info { archive: PathBuf },
    /// Steps that usually follow a restore on this computer. Carryall never runs them: you read and run each one.
    Checklist,
    /// Installed apps and moving them between systems
    #[command(subcommand)]
    Apps(AppsCmd),
    /// Make one automatic backup into a folder (this is what a schedule runs)
    AutoBackup {
        /// The folder the backups are kept in
        #[arg(long)]
        dir: PathBuf,
        /// Name prefix of the backups
        #[arg(long, default_value = "backup")]
        name: String,
        /// Folders to back up
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
        /// Make a full backup every time instead of building on the last one
        #[arg(long)]
        no_incremental: bool,
        /// Make a new full backup once the chain is this many backups long (0 = never)
        #[arg(long, default_value_t = 7)]
        full_every: u32,
        #[arg(long, default_value_t = 3)]
        level: i32,
        /// Extra exclusion pattern; repeatable
        #[arg(long = "exclude", short = 'x')]
        excludes: Vec<String>,
        #[arg(long)]
        no_default_excludes: bool,
        /// Do not store the list of installed apps
        #[arg(long)]
        no_apps: bool,
    },
    /// Schedule, list and remove automatic backups
    #[command(subcommand)]
    Schedule(ScheduleCmd),
}

#[derive(Subcommand)]
pub enum ScheduleCmd {
    /// Run automatic backups on a schedule (systemd timer or cron on Linux, Task Scheduler on Windows)
    Add {
        /// A short name for this schedule (letters, digits, - and _)
        name: String,
        /// The folder the backups are kept in
        #[arg(long)]
        dir: PathBuf,
        /// Folders to back up
        #[arg(required = true)]
        dirs: Vec<PathBuf>,
        /// hourly, daily, or a weekday (mon … sun)
        #[arg(long, default_value = "daily")]
        every: String,
        /// Time of day, 24 hours, like 02:30 (for hourly: the minute past each hour, like 30)
        #[arg(long, default_value = "02:00")]
        at: String,
        #[arg(long)]
        no_incremental: bool,
        #[arg(long, default_value_t = 7)]
        full_every: u32,
        #[arg(long)]
        no_apps: bool,
        /// systemd, cron or schtasks (default: whatever this computer has)
        #[arg(long)]
        backend: Option<String>,
        /// Show what would be set up and change nothing
        #[arg(long)]
        print: bool,
    },
    /// List Carryall's scheduled backups
    List {
        #[arg(long)]
        backend: Option<String>,
    },
    /// Remove a schedule (the backups it made are left alone)
    Remove {
        name: String,
        #[arg(long)]
        backend: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum AppsCmd {
    /// Detect package managers on this computer
    Managers,
    /// Show the settings folders of known apps that exist on this computer
    Settings,
    /// List installed apps
    Scan {
        /// Save the inventory as JSON
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Print every package, not just those recognised
        #[arg(long)]
        all: bool,
    },
    /// Show the apps that were on a computer (from a backup or a saved list), without installing anything
    List {
        /// "local", an inventory .json, or a backup archive
        #[arg(long, default_value = "local")]
        from: String,
        /// Output format
        #[arg(long, value_parser = ["md", "csv", "json"], default_value = "md")]
        format: String,
        /// Include libraries, drivers and system components
        #[arg(long)]
        all: bool,
        /// Write to a file instead of the screen
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Show what would be installed on another system
    Plan(PlanArgs),
    /// Write an install script (sh for Linux targets, PowerShell for Windows)
    Script {
        #[command(flatten)]
        plan: PlanArgs,
        /// Output file (default: stdout)
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Generate commands that only simulate installing (for testing)
        #[arg(long)]
        dry_run: bool,
        /// Do not refresh package indexes first
        #[arg(long)]
        no_refresh: bool,
    },
    /// Check which catalog packages exist for a package manager on this computer
    Check {
        /// Package manager key (apt, dnf, pacman, zypper, apk, xbps, flatpak, snap, winget…)
        #[arg(long)]
        manager: String,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(clap::Args, Clone)]
pub struct PlanArgs {
    /// Where the app list comes from: "local", an inventory .json, or a backup archive
    #[arg(long, default_value = "local")]
    pub from: String,
    /// "local", a preset (windows, apt, dnf, pacman, omarchy, zypper, apk, xbps, portage, nix, flatpak) or managers like apt,flatpak
    #[arg(long, default_value = "local")]
    pub target: String,
    /// Verify each package exists in the target's repositories (needs those managers installed here)
    #[arg(long)]
    pub check: bool,
    /// Print JSON instead of a table
    #[arg(long)]
    pub json: bool,
    /// Also install apps that are not in the catalog from a package with the same name, when --check finds one
    /// in the target's repositories (it may be a different program)
    #[arg(long)]
    pub guesses: bool,
}

static PASSWORD_FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

fn password_checked() -> Result<Option<String>> {
    if let Some(f) = PASSWORD_FILE.get() {
        return crate::auto::read_password_file(f).map(Some);
    }
    Ok(std::env::var("CARRYALL_PASSWORD").ok().filter(|p| !p.is_empty()))
}

fn password() -> Option<String> {
    password_checked().unwrap_or_else(|e| {
        eprintln!("error: {e:#}");
        std::process::exit(2);
    })
}

struct Runner {
    job: Job,
    printer: std::thread::JoinHandle<()>,
    stop: Arc<AtomicBool>,
}

fn runner() -> Runner {
    let (tx, rx) = channel();
    let progress = Arc::new(Progress::default());
    let job = Job { tx, cancel: Arc::new(AtomicBool::new(false)), progress: progress.clone() };
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let tty = std::io::stderr().is_terminal();
    let printer = std::thread::spawn(move || {
        loop {
            while let Ok(m) = rx.try_recv() {
                if let Msg::Log(s) = m {
                    if tty {
                        eprint!("\r{:<100}\r", "");
                    }
                    eprintln!("{s}");
                }
            }
            if tty {
                let (d, t) = (progress.bytes_done.load(Ordering::Relaxed), progress.bytes_total.load(Ordering::Relaxed));
                if t > 0 {
                    eprint!("\r{:<14} {:>5.1}%  {} / {}   ", progress.phase().label(), d as f64 * 100.0 / t as f64, core::human(d), core::human(t));
                    let _ = std::io::stderr().flush();
                }
            }
            if stop2.load(Ordering::Relaxed) {
                while let Ok(m) = rx.try_recv() {
                    if let Msg::Log(s) = m {
                        eprintln!("{s}");
                    }
                }
                if tty {
                    eprint!("\r{:<100}\r", "");
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    });
    Runner { job, printer, stop }
}

impl Runner {
    fn finish(self) {
        self.stop.store(true, Ordering::Relaxed);
        drop(self.job);
        let _ = self.printer.join();
    }
}

fn load_inventory(from: &str) -> Result<Inventory> {
    if from == "local" {
        return Ok(apps::scan());
    }
    let p = Path::new(from);
    if from.to_lowercase().ends_with(".json") {
        let b = std::fs::read(p).with_context(|| format!("reading {from}"))?;
        return serde_json::from_slice(&b).context("not a Carryall app inventory");
    }
    core::read_apps(p, password().as_deref())?.ok_or_else(|| anyhow::anyhow!("This archive does not contain an app list (it was made without one)."))
}

fn build(args: &PlanArgs) -> Result<(Inventory, plan::Target, Vec<plan::PlanItem>, Option<u64>)> {
    let inv = load_inventory(&args.from)?;
    let target = plan::parse_target(&args.target).map_err(anyhow::Error::msg)?;
    // "Already installed" only makes sense when the target is this very computer.
    let local = (args.target == "local" && args.from != "local").then(apps::scan);
    let mut items = plan::build_plan(&inv, &target, local.as_ref());
    let mut checked = None;
    if args.check {
        let n = plan::check_plan(&mut items, &mut |m, i, t| eprintln!("Checking {m} ({}/{t})…", i + 1));
        eprintln!("Checked {n} package names.");
        checked = Some(core::now_unix());
    }
    if args.guesses {
        // Same-name guesses are only ever taken when they were found in the target's repositories.
        let mut n = 0;
        for it in items.iter_mut().filter(|i| i.kind == plan::Kind::Unknown && !i.already_installed) {
            if let Some(ix) = it.choices.iter().position(|c| c.guess && c.available == Some(true)) {
                it.selected = Some(ix);
                it.include = true;
                n += 1;
            }
        }
        if !args.check {
            eprintln!("--guesses only uses packages that were found in the repositories, so it needs --check (on the target computer).");
        } else {
            eprintln!("{n} app(s) that are not in the catalog will be installed from a package with the same name. That may be a different program: read the script.");
        }
    }
    Ok((inv, target, items, checked))
}

pub fn run(cli: Cli) -> Result<()> {
    if let Some(f) = &cli.password_file {
        let _ = PASSWORD_FILE.set(f.clone());
    }
    match cli.cmd {
        Command::Backup { out, dirs, no_apps, level, excludes, no_default_excludes, incremental, full_every, app_settings, keys } => {
            let mut sources: Vec<Source> = dirs
                .iter()
                .map(|p| Source { label: crate::secrets::exact_label(p).map(String::from).or_else(|| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "Folder".into()), path: p.clone(), excludes: Vec::new() })
                .collect();
            if keys {
                for (label, path) in crate::secrets::found() {
                    if !sources.iter().any(|s| s.label == label) {
                        eprintln!("Adding {label} ({})", path.display());
                        sources.push(Source { label: label.into(), path, excludes: Vec::new() });
                    }
                }
            }
            if app_settings {
                for f in catalog::settings_folders() {
                    eprintln!("Adding the settings of {} ({})", f.app, f.path.display());
                    sources.push(Source { label: f.label, path: f.path, excludes: f.skip });
                }
            }
            let mut ex = if no_default_excludes { Vec::new() } else { core::default_excludes() };
            ex.extend(excludes);
            let r = runner();
            let inv = (!no_apps).then(|| {
                eprintln!("Listing installed apps…");
                apps::scan()
            });
            let pw = password();
            // A chain that has grown long is restarted with a full backup.
            let base = match (&incremental, full_every) {
                (Some(b), Some(n)) if n > 0 => match core::read_header(b, pw.as_deref()) {
                    Ok(h) if h.depth >= n => {
                        eprintln!("The chain of incremental backups is {} long: making a new full backup.", h.depth);
                        None
                    }
                    _ => incremental.clone(),
                },
                _ => incremental.clone(),
            };
            let res = core::backup(&BackupOptions { sources, out, password: pw, level, excludes: ex, apps: inv, base }, &r.job);
            r.finish();
            println!("{}", res?.message);
        }
        Command::Restore { archive, dest, standard, only, conflict, no_app_list, bases } => {
            let conflict = match conflict.as_str() {
                "skip" => Conflict::Skip,
                "keep-both" => Conflict::KeepBoth,
                _ => Conflict::Overwrite,
            };
            let r = runner();
            let res = core::restore(
                &RestoreOptions { archive, dest, standard, password: password(), labels: (!only.is_empty()).then_some(only), conflict, save_app_list: !no_app_list, bases },
                &r.job,
            );
            r.finish();
            println!("{}", res?.message);
            println!("Next, the steps for this computer: carryall checklist");
        }
        Command::Verify { archive, bases } => {
            let r = runner();
            let res = core::verify_with(&archive, password().as_deref(), &bases, &r.job);
            r.finish();
            println!("{}", res?.message);
        }
        Command::Info { archive } => {
            let pw = password();
            let enc = core::is_encrypted(&archive);
            let h = core::read_header(&archive, pw.as_deref())?;
            println!("Created on {} ({}) by {}", h.hostname, h.source_os, h.user);
            println!("{}, {}{}{}", core::count_files(h.files), core::human(h.bytes), if enc { ", encrypted" } else { "" }, if h.has_apps { ", includes app list" } else { "" });
            for l in &h.labels {
                println!("  {:<16} {:>16}  {:>10}", l.name, core::count_files(l.files), core::human(l.bytes));
            }
            if !h.parents.is_empty() {
                println!("Incremental: {} ({}) stored here; the rest is in {} earlier backup(s):", core::count_files(h.stored_files), core::human(h.stored_bytes), h.parents.len());
                for s in core::find_parents(&archive, &h.parents, &[], pw.as_deref())? {
                    println!("  {:<44} {}", s.parent.name, if s.found.is_some() { "found next to this backup" } else { "NOT FOUND next to this backup" });
                }
            }
        }
        Command::Checklist => print!("{}", crate::device::text(crate::device::this_computer())),
        Command::Apps(a) => apps_cmd(a)?,
        Command::AutoBackup { dir, name, dirs, no_incremental, full_every, level, excludes, no_default_excludes, no_apps } => {
            let mut ex = if no_default_excludes { Vec::new() } else { core::default_excludes() };
            ex.extend(excludes);
            let r = runner();
            // nobody reads the screen of a scheduled run: a password file that cannot be read goes in the log too
            let pw = password_checked().unwrap_or_else(|e| {
                crate::auto::record_failure(&dir, &e);
                eprintln!("error: {e:#}");
                std::process::exit(2);
            });
            let o = crate::auto::AutoOptions { dir, name, dirs, incremental: !no_incremental, full_every, level, excludes: ex, apps: !no_apps };
            let res = crate::auto::run(&o, pw, &r.job);
            r.finish();
            println!("{}", res?.message);
        }
        Command::Schedule(c) => schedule_cmd(c, cli.password_file.as_deref())?,
    }
    Ok(())
}

fn backend_from(name: &Option<String>) -> Result<crate::schedule::Backend> {
    use crate::schedule::Backend;
    match name.as_deref() {
        None | Some("auto") => crate::schedule::detect_backend(),
        Some("systemd") if !cfg!(windows) => Ok(Backend::Systemd),
        Some("cron") if !cfg!(windows) => Ok(Backend::Cron),
        Some("schtasks") if cfg!(windows) => Ok(Backend::Schtasks),
        Some(other) => bail!("The scheduler \"{other}\" is not available on this computer."),
    }
}

fn schedule_cmd(cmd: ScheduleCmd, password_file: Option<&Path>) -> Result<()> {
    use crate::schedule;
    match cmd {
        ScheduleCmd::Add { name, dir, dirs, every, at, no_incremental, full_every, no_apps, backend, print } => {
            if !schedule::valid_name(&name) {
                bail!("The schedule name may only contain letters, digits, '-' and '_'.");
            }
            let every = schedule::parse_every(&every)?;
            let (hour, minute) = schedule::parse_at(every, &at)?;
            // A scheduled backup runs with nobody there to type a password.
            if password_file.is_none() && password().is_some() {
                bail!("CARRYALL_PASSWORD is set, but a scheduled backup cannot read your environment. Put the password in a file only you can read and pass --password-file <FILE>, or unset CARRYALL_PASSWORD to schedule unencrypted backups.");
            }
            let dir = std::path::absolute(&dir)?;
            let spec = schedule::make_spec(&schedule::NewSchedule { name, dir: dir.clone(), dirs, every, hour, minute, incremental: !no_incremental, full_every, apps: !no_apps, password_file: password_file.map(Path::to_path_buf) })?;
            let backend = backend_from(&backend)?;
            let msg = schedule::add(&spec, backend, print)?;
            println!("{msg}");
            if !print {
                if password_file.is_none() {
                    println!("These backups will NOT be encrypted. To encrypt them, schedule again with --password-file <FILE> (a file only you can read; anyone who can read it can open your backups).");
                }
                println!("Backups go to {} and are never deleted automatically. Remove old ones yourself, but keep the earlier backups that newer incremental ones build on.", dir.display());
            }
        }
        ScheduleCmd::List { backend } => {
            let items = schedule::list(backend_from(&backend)?)?;
            if items.is_empty() {
                println!("No Carryall schedules.");
            }
            for i in items {
                println!("{i}");
            }
        }
        ScheduleCmd::Remove { name, backend } => println!("{}", schedule::remove(&name, backend_from(&backend)?)?),
    }
    Ok(())
}

fn apps_cmd(cmd: AppsCmd) -> Result<()> {
    for w in catalog::user_warnings() {
        eprintln!("catalog.user.json: {w}");
    }
    match cmd {
        AppsCmd::Settings => {
            let found = catalog::settings_folders();
            if found.is_empty() {
                println!("No settings folders of known apps were found on this computer.");
            }
            for f in &found {
                println!("{:<24} {}{}", f.app, f.path.display(), if f.skip.is_empty() { String::new() } else { format!("   (leaves out: {})", f.skip.join(", ")) });
            }
            if !found.is_empty() {
                println!("\nAdd them to a backup with:  carryall backup <FILE> <FOLDERS…> --app-settings");
            }
        }
        AppsCmd::Managers => {
            let d = apps::distro();
            println!("{} ({}){}", if d.name.is_empty() { std::env::consts::OS } else { &d.name }, d.id, if apps::in_wsl() { " running under WSL" } else { "" });
            if let Some((f, n)) = catalog::user_catalog() {
                println!("Your own catalog: {} ({} app{} added or replaced)", f.display(), n, if n == 1 { "" } else { "s" });
            }
            let found = apps::detect_managers();
            if found.is_empty() {
                println!("No supported package manager found.");
            }
            for m in &found {
                let note = if m == "aur" && apps::aur_helper().is_none() { "  (no yay or paru found: AUR apps cannot be installed here)" } else { "" };
                println!("  {:<8} {}{}", m, apps::manager(m).map(|d| d.name).unwrap_or(""), note);
            }
        }
        AppsCmd::Scan { output, all } => {
            let inv = apps::scan();
            let cat = catalog::get();
            if let Some(o) = &output {
                std::fs::write(o, serde_json::to_vec_pretty(&inv)?)?;
                println!("Saved {} packages to {}", inv.apps.len(), o.display());
            }
            let mut shown = 0;
            for a in &inv.apps {
                let known = cat.lookup(a);
                if all || known.is_some() {
                    println!("{:<10} {:<40} {:<14} {}", a.source, trunc(&a.name, 40), trunc(&a.version, 14), known.map(|e| format!("= {}", e.name)).unwrap_or_default());
                    shown += 1;
                }
            }
            let recognised = inv.apps.iter().filter(|a| cat.lookup(a).is_some()).count();
            println!("{} packages found, {} recognised{}", inv.apps.len(), recognised, if all || shown == inv.apps.len() { "" } else { " (use --all to list everything)" });
        }
        AppsCmd::List { from, format, all, output } => {
            let inv = load_inventory(&from)?;
            let text = match format.as_str() {
                "json" => serde_json::to_string_pretty(&inv)?,
                "csv" => {
                    let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
                    let mut t = String::from("name,version,source,package,category,licence_or_sign_in,settings_folder\n");
                    for l in plan::listed_apps(&inv, all) {
                        t.push_str(&format!("{},{},{},{},{},{},{}\n", q(&l.name), q(&l.version), q(&l.source), q(&l.id), q(&l.category), q(l.licence.as_deref().unwrap_or("")), q(l.settings.as_deref().unwrap_or(""))));
                    }
                    t
                }
                _ if all => {
                    let mut t = plan::inventory_markdown(&inv);
                    t.push_str("\n## Everything, including libraries and system components\n\n");
                    for l in plan::listed_apps(&inv, true) {
                        t.push_str(&format!("- {} {} ({})\n", l.name, l.version, l.source));
                    }
                    t
                }
                _ => plan::inventory_markdown(&inv),
            };
            match output {
                Some(o) => {
                    std::fs::write(&o, text)?;
                    eprintln!("Wrote {}", o.display());
                }
                None => print!("{text}"),
            }
        }
        AppsCmd::Plan(args) => {
            let (inv, target, items, _) = build(&args)?;
            if args.json {
                let rows: Vec<_> = items.iter().map(plan_json).collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                print!("{}", plan::report_markdown(&inv, &target, &items));
            }
        }
        AppsCmd::Script { plan: args, output, dry_run, no_refresh } => {
            let (_, target, items, checked_unix) = build(&args)?;
            let s = plan::script(&items, &target, &plan::ScriptOpts { dry_run, refresh: !no_refresh, checked_unix });
            match output {
                Some(o) => {
                    std::fs::write(&o, s)?;
                    eprintln!("Wrote {}", o.display());
                }
                None => print!("{s}"),
            }
        }
        AppsCmd::Check { manager, json } => {
            if apps::manager(&manager).is_none() {
                bail!("unknown package manager '{manager}'");
            }
            let cat = catalog::get();
            let mut pkgs: Vec<String> = cat.entries.iter().filter_map(|e| e.pkgs.get(&manager)).flat_map(|p| p.candidates()).collect();
            pkgs.sort();
            pkgs.dedup();
            let res = plan::check_manager(&manager, &pkgs);
            if res.is_empty() {
                bail!("could not query {manager} on this computer (is it installed, and are its package lists up to date?)");
            }
            let mut ok: Vec<&String> = Vec::new();
            let mut missing: Vec<&String> = Vec::new();
            for p in &pkgs {
                match res.get(plan::base_name(p)) {
                    Some(true) => ok.push(p),
                    Some(false) => missing.push(p),
                    None => {}
                }
            }
            // An entry is fine if any of its candidates exists. One that is missing from this
            // manager's repositories is still installable when the catalog also maps it to
            // Flatpak or Snap, or lists an alternative app (the plan falls back to those), so report that separately.
            let mut entries_missing = Vec::new();
            let mut no_fallback = Vec::new();
            for e in &cat.entries {
                if let Some(p) = e.pkgs.get(&manager) {
                    let c = p.candidates();
                    if !c.iter().any(|n| res.get(plan::base_name(n)) == Some(&true)) {
                        let mut fallbacks: Vec<String> = ["flatpak", "snap"].into_iter().filter(|f| *f != manager && e.pkgs.contains_key(*f)).map(String::from).collect();
                        fallbacks.extend(e.alt.iter().filter(|a| cat.entry(a).is_some()).map(|a| format!("alternative {a}")));
                        let label = format!("{} ({})", e.id, c.join("|"));
                        if fallbacks.is_empty() {
                            no_fallback.push(label.clone());
                        }
                        entries_missing.push((label, fallbacks.join(", ")));
                    }
                }
            }
            if json {
                let missing: Vec<&String> = entries_missing.iter().map(|(l, _)| l).collect();
                println!("{}", serde_json::json!({ "manager": manager, "checked": pkgs.len(), "found": ok.len(), "entries_missing": missing, "entries_missing_without_fallback": no_fallback }));
            } else {
                println!("{manager}: {} of {} catalog package names found", ok.len(), pkgs.len());
                for (m, fb) in &entries_missing {
                    if fb.is_empty() {
                        println!("MISSING {m} -> no fallback");
                    } else {
                        println!("MISSING {m} -> falls back to {fb}");
                    }
                }
            }
        }
    }
    Ok(())
}

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
}

fn plan_json(i: &plan::PlanItem) -> serde_json::Value {
    let c = i.chosen();
    serde_json::json!({
        "name": i.name,
        "category": i.category,
        "kind": format!("{:?}", i.kind),
        "installed_as": i.installed_as,
        "already_installed": i.already_installed,
        "include": i.include,
        "manager": c.map(|c| c.manager.clone()),
        "package": c.map(|c| c.pkg().to_string()),
        "alternative_to_original": c.map(|c| c.is_alt),
        "available": c.and_then(|c| c.available),
        "guess": c.is_some_and(|c| c.guess),
        "licence": i.licence,
    })
}
