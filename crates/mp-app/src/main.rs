//! plasmlogic: with no arguments opens the GUI, otherwise runs a CLI command.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod crash;
mod expander;
mod gui;
mod homing;
mod machine;
mod thc;
mod usblog;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `plasmlogic a.dxf b.dxf` (or files dropped on the exe) opens them in the
    // GUI as parts of one job.
    let open: Vec<std::path::PathBuf> = if args.iter().all(|a| std::path::Path::new(a).is_file()) {
        args.iter().map(std::path::PathBuf::from).collect()
    } else {
        return cli::main(&args);
    };
    match gui::run(open) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("GUI error: {e}");
            ExitCode::FAILURE
        }
    }
}
