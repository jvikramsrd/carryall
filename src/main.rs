#![cfg_attr(all(windows, not(debug_assertions), feature = "gui"), windows_subsystem = "windows")]

// Several engine items exist only for the GUI; the CLI-only build (used for Linux containers) doesn't read them.
#![cfg_attr(not(feature = "gui"), allow(dead_code))]

mod apps;
mod auto;
mod catalog;
mod cleanup;
mod cli;
mod copies;
mod core;
mod crypto;
mod device;
mod drives;
mod found;
mod host;
mod keyring;
mod notify;
mod plan;
mod remote;
mod schedule;
mod secrets;
mod settings;
mod shell;
mod space;
#[cfg(feature = "gui")]
mod ui;

use clap::Parser;

fn main() {
    host::use_real_folders();
    if std::env::args().len() > 1 {
        #[cfg(all(windows, feature = "gui", not(debug_assertions)))]
        attach_console();
        if let Err(e) = cli::run(cli::Cli::parse()) {
            eprintln!("error: {}", cli::printable(&format!("{e:#}")));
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

/// Carryall's own licence and those of the libraries inside it. They are part of the program, because the Windows
/// program and the static one are single files with nothing beside them.
pub fn licenses() -> &'static str {
    concat!(
        "Carryall is free software under the GNU General Public License, version 3 or any later version.\n",
        "Source code: https://github.com/jvikramsrd/carryall\n\n",
        include_str!("../LICENSE"),
        "\n\n",
        include_str!("../THIRD-PARTY-LICENSES.txt")
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_program_carries_every_licence_it_needs() {
        let t = super::licenses();
        for want in ["GNU GENERAL PUBLIC LICENSE", "Mozilla Public License", "Apache License", "SIL OPEN FONT LICENSE", "option-ext"] {
            assert!(t.contains(want), "{want} is missing");
        }
    }
}
