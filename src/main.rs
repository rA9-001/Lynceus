#![windows_subsystem = "windows"]

mod associations;
mod clipboard;
#[cfg(test)]
mod corpus;
mod decode;
mod event;
mod folder;
mod format;
mod gfx;
mod loader;
mod loc;
mod memory;
mod player;
mod registry;
mod scale;
mod settings;
mod shell;
mod theme;
mod ui;
mod view;

use std::path::PathBuf;

fn main() {
    let settings = settings::Settings::load();
    loc::set_language(settings.language);
    let argument = std::env::args_os().nth(1).unwrap_or_default();
    match argument.to_str() {
        // Without a window, for setting up a PC with a script. The menu does the same.
        Some("--set-default") => std::process::exit(associations::turn_on().is_err() as i32),
        Some("--remove") => return associations::remove(),
        _ => {}
    }
    let path = (!argument.is_empty()).then(|| PathBuf::from(argument));
    // Otherwise, there would be no folder to look around in.
    let path = path.map(|path| std::path::absolute(&path).unwrap_or(path));
    ui::run(path, settings);
}
