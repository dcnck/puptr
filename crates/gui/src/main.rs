//! Тонкая обёртка для отдельной сборки `puptr-gui` (на Windows GUI встроен в `puptr.exe`).
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    if let Err(err) = puptr_gui::run() {
        eprintln!("puptr-gui: {err:#}");
        std::process::exit(1);
    }
}
