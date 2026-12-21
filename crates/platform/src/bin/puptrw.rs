//! Тихий GUI-запускатель `puptr.exe desktop` для Windows 11 без мигания окна консоли.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, ExitCode, Stdio};

    // CREATE_NO_WINDOW: запускаем CLI-бинарник в фоне без создания консольного окна.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let Ok(self_exe) = std::env::current_exe() else {
        return ExitCode::FAILURE;
    };
    let Some(dir) = self_exe.parent() else {
        return ExitCode::FAILURE;
    };
    let target = dir.join("puptr.exe");

    match Command::new(&target)
        .arg("desktop")
        .args(std::env::args_os().skip(1))
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(not(windows))]
fn main() {}
