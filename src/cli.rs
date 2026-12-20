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
    },
    /// Check an archive's checksums without extracting
    Verify { archive: PathBuf },
    /// Show what is inside an archive
    Info { archive: PathBuf },
    /// Installed apps and moving them between systems
    #[command(subcommand)]
    Apps(AppsCmd),
}

#[derive(Subcommand)]
pub enum AppsCmd {
    /// Detect package managers on this computer
    Managers,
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
    /// "local", a preset (windows, apt, dnf, pacman, zypper, apk, xbps, portage, nix, flatpak) or managers like apt,flatpak
    #[arg(long, default_value = "local")]
    pub target: String,
    /// Verify each package exists in the target's repositories (needs those managers installed here)
    #[arg(long)]
    pub check: bool,
    /// Print JSON instead of a table
    #[arg(long)]
    pub json: bool,
}

fn password() -> Option<String> {
    std::env::var("CARRYALL_PASSWORD").ok().filter(|p| !p.is_empty())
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

fn build(args: &PlanArgs) -> Result<(Inventory, plan::Target, Vec<plan::PlanItem>)> {
    let inv = load_inventory(&args.from)?;
    let target = plan::parse_target(&args.target).map_err(anyhow::Error::msg)?;
    // "Already installed" only makes sense when the target is this very computer.
    let local = (args.target == "local" && args.from != "local").then(apps::scan);
    let mut items = plan::build_plan(&inv, &target, local.as_ref());
    if args.check {
        let n = plan::check_plan(&mut items, &mut |m, i, t| eprintln!("Checking {m} ({}/{t})…", i + 1));
        eprintln!("Checked {n} package names.");
    }
    Ok((inv, target, items))
}

pub fn run(cli: Cli) -> Result<()> {
    match cli.cmd {
        Command::Backup { out, dirs, no_apps, level, excludes, no_default_excludes } => {
            let sources: Vec<Source> = dirs
                .iter()
                .map(|p| Source { label: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Folder".into()), path: p.clone() })
                .collect();
            let mut ex = if no_default_excludes { Vec::new() } else { core::default_excludes() };
            ex.extend(excludes);
            let r = runner();
            let inv = (!no_apps).then(|| {
                eprintln!("Listing installed apps…");
                apps::scan()
            });
            let res = core::backup(&BackupOptions { sources, out, password: password(), level, excludes: ex, apps: inv }, &r.job);
            r.finish();
            println!("{}", res?.message);
        }
        Command::Restore { archive, dest, standard, only, conflict, no_app_list } => {
            let conflict = match conflict.as_str() {
                "skip" => Conflict::Skip,
                "keep-both" => Conflict::KeepBoth,
                _ => Conflict::Overwrite,
            };
            let r = runner();
            let res = core::restore(
                &RestoreOptions { archive, dest, standard, password: password(), labels: (!only.is_empty()).then_some(only), conflict, save_app_list: !no_app_list },
                &r.job,
            );
            r.finish();
            println!("{}", res?.message);
        }
        Command::Verify { archive } => {
            let r = runner();
            let res = core::verify(&archive, password().as_deref(), &r.job);
            r.finish();
            println!("{}", res?.message);
        }
        Command::Info { archive } => {
            let pw = password();
            let enc = core::is_encrypted(&archive);
            let h = core::read_header(&archive, pw.as_deref())?;
            println!("Created on {} ({}) by {}", h.hostname, h.source_os, h.user);
            println!("{} files, {}{}{}", core::fmt_int(h.files), core::human(h.bytes), if enc { ", encrypted" } else { "" }, if h.has_apps { ", includes app list" } else { "" });
            for l in &h.labels {
                println!("  {:<16} {:>9} files  {:>10}", l.name, core::fmt_int(l.files), core::human(l.bytes));
            }
        }
        Command::Apps(a) => apps_cmd(a)?,
    }
    Ok(())
}

fn apps_cmd(cmd: AppsCmd) -> Result<()> {
    match cmd {
        AppsCmd::Managers => {
            let d = apps::distro();
            println!("{} ({}){}", if d.name.is_empty() { std::env::consts::OS } else { &d.name }, d.id, if apps::in_wsl() { " running under WSL" } else { "" });
            let found = apps::detect_managers();
            if found.is_empty() {
                println!("No supported package manager found.");
            }
            for m in &found {
                println!("  {:<8} {}", m, apps::manager(m).map(|d| d.name).unwrap_or(""));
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
                    let mut t = String::from("name,version,source,package,category\n");
                    for l in plan::listed_apps(&inv, all) {
                        t.push_str(&format!("{},{},{},{},{}\n", q(&l.name), q(&l.version), q(&l.source), q(&l.id), q(&l.category)));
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
            let (inv, target, items) = build(&args)?;
            if args.json {
                let rows: Vec<_> = items.iter().map(plan_json).collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                print!("{}", plan::report_markdown(&inv, &target, &items));
            }
        }
        AppsCmd::Script { plan: args, output, dry_run, no_refresh } => {
            let (_, target, items) = build(&args)?;
            let s = plan::script(&items, &target, &plan::ScriptOpts { dry_run, refresh: !no_refresh });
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
    })
}
