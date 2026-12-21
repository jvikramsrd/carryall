#![cfg_attr(all(windows, not(debug_assertions), feature = "gui"), windows_subsystem = "windows")]

// Several engine items exist only for the GUI; the CLI-only build (used for Linux containers) doesn't read them.
#![cfg_attr(not(feature = "gui"), allow(dead_code))]

mod apps;
mod auto;
mod catalog;
mod cli;
mod core;
mod crypto;
mod device;
mod notify;
mod plan;
mod schedule;
mod secrets;
mod settings;
mod shell;
#[cfg(feature = "gui")]
mod ui;

use clap::Parser;

fn main() {
    if std::env::args().len() > 1 {
        #[cfg(all(windows, feature = "gui", not(debug_assertions)))]
        attach_console();
        if let Err(e) = cli::run(cli::Cli::parse()) {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(feature = "gui")]
    if let Err(e) = ui::run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
    #[cfg(not(feature = "gui"))]
    {
        use clap::CommandFactory;
        let _ = cli::Cli::command().print_help();
    }
}

/// The release GUI build has no console; reattach to the parent's so CLI output is visible.
#[cfg(all(windows, feature = "gui", not(debug_assertions)))]
fn attach_console() {
    unsafe extern "system" {
        fn AttachConsole(pid: u32) -> i32;
    }
    unsafe {
        AttachConsole(u32::MAX); // ATTACH_PARENT_PROCESS
    }
}
