//! Ручная проверка буфера обмена.
//!
//! `cargo run -p puptr-platform --example clipboard`
//!
//! Ставит в буфер строку и читает её обратно. Полезно, чтобы убедиться,
//! что запись/чтение буфера работают в текущем сеансе Wayland.

#[cfg(unix)]
use puptr_platform::Linux as CurrentPlatform;
use puptr_platform::Platform;
#[cfg(windows)]
use puptr_platform::Windows as CurrentPlatform;

fn main() {
    let platform = CurrentPlatform::new();
    let probe = "PUPUTR-CLIPBOARD-PROBE";

    platform.clipboard_set(probe).expect("clipboard_set");
    println!("записано: {probe}");

    std::thread::sleep(std::time::Duration::from_millis(200));

    match platform.clipboard() {
        Some(text) => println!("прочитано: {text}"),
        None => println!("прочитано: <пусто>"),
    }
}
