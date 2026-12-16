// SPDX-License-Identifier: GPL-3.0-or-later
//! The `wakeline` command: parse the command line and run the game.

// Release builds on Windows open no console window next to the game.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().map(String::as_str) == Some("--write-sounds") {
        args.next();
        let Some(dir) = args.next() else {
            eprintln!("--write-sounds needs a folder");
            std::process::exit(2);
        };
        if let Err(e) = client::write_sounds(std::path::Path::new(&dir)) {
            eprintln!("couldn't write the sounds: {e}");
            std::process::exit(1);
        }
        return;
    }
    match client::Launch::from_args(args) {
        Ok(launch) => client::run(launch),
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    }
}
