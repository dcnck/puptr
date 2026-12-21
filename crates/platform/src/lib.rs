//! # puptr-platform — шов под операционную систему
//!
//! Единственное место, которое знает, что мы живём в конкретной ОС.
//! Весь остальной код (ядро, демон, клиент) работает через трейт
//! [`Platform`] и про ОС не знает.
//!
//! Сейчас реализован Linux/Wayland (`Linux`). Когда дойдём до Windows —
//! появится `Windows` с тем же трейтом, и ядро/демон не изменятся.
//!
//! Что здесь делается:
//! * [`Platform::selection`] — читаем выделенный текст (primary selection);
//! * [`Platform::clipboard_set`] — кладём перевод в буфер обмена (`wl-copy`);
//! * [`Platform::paste`] — отправляем Ctrl+V через Hyprland без смены keymap;
//! * [`Platform::cursor_position`] — позиция курсора (`hyprctl`) для облачка.

#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::process::{Child, Command, ExitStatus, Output, Stdio};
#[cfg(unix)]
use std::time::{Duration, Instant};

use anyhow::Result;
#[cfg(unix)]
use anyhow::{Context, anyhow};

pub mod hotkeys;
mod input;
#[cfg(unix)]
pub use input::SelectionSnapshot;
pub use input::WindowIdentity;

#[cfg(windows)]
pub mod windows;
#[cfg(windows)]
pub mod windows_ocr;
#[cfg(windows)]
pub mod windows_update;
#[cfg(windows)]
pub use windows::Windows;

/// Геометрия монитора в логических координатах рабочего стола.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Возможности рабочего окружения, нужные приложению.
pub trait Platform: Send + Sync {
    /// Прочитать выделенный текст. `None`, если ничего не выделено.
    ///
    /// Только primary selection: старый clipboard нельзя принимать за выделение.
    fn selection(&self) -> Option<String>;

    /// Обычный буфер читается явно, а не как скрытая замена выделения.
    fn clipboard(&self) -> Option<String>;

    /// Контекст ввода. Если определить его нельзя, автоматическая вставка запрещена.
    fn active_window(&self) -> Option<WindowIdentity>;

    /// Положить текст в буфер обмена.
    fn clipboard_set(&self, text: &str) -> Result<()>;

    /// Отправить в активное окно Ctrl+V (вставка из буфера).
    fn paste(&self) -> Result<()>;

    /// Оставлено для совместимости адаптеров. Автовставка не должна очищать
    /// primary: после dispatch там уже может находиться новое выделение.
    fn clear_selection(&self) {}

    /// Позиция курсора на экране (для позиционирования облачка).
    fn cursor_position(&self) -> Option<(i32, i32)>;

    /// Размер активного монитора в логических пикселях (с учётом масштаба).
    fn monitor_size(&self) -> Option<(i32, i32)>;

    /// Границы монитора, на котором находится курсор (или активного монитора).
    ///
    /// Нужны для пересчёта глобальных координат курсора в локальные координаты
    /// поверхности `layer-shell` на многомониторной конфигурации.
    fn monitor_bounds(&self, _cursor: Option<(i32, i32)>) -> Option<MonitorBounds> {
        self.monitor_size().map(|(width, height)| MonitorBounds {
            x: 0,
            y: 0,
            width,
            height,
        })
    }

    /// Показать уведомление. Нужно потому, что при запуске по хоткею
    /// stdout/stderr выбрасываются и пользователь иначе ничего не увидит.
    fn notify(&self, title: &str, body: &str);
}

/// Реализация для Linux/Wayland (Hyprland/wlroots).
#[cfg(unix)]
#[derive(Default)]
pub struct Linux;

#[cfg(unix)]
impl Linux {
    pub fn new() -> Self {
        Linux
    }
}

#[cfg(unix)]
impl Platform for Linux {
    fn selection(&self) -> Option<String> {
        read_clipboard(Clipboard::Primary)
    }

    fn clipboard(&self) -> Option<String> {
        read_clipboard(Clipboard::Regular)
    }

    fn active_window(&self) -> Option<WindowIdentity> {
        let mut command = Command::new("hyprctl");
        command.args(["-j", "activewindow"]);
        let output = output_with_timeout(command, COMMAND_TIMEOUT).ok()?;
        if !output.status.success() {
            return None;
        }
        input::parse_active_window(&output.stdout)
    }

    fn clipboard_set(&self, text: &str) -> Result<()> {
        // Пишем через `wl-copy`, а не через wl-clipboard-rs.
        //
        // Почему: чтобы буфер жил после выхода процесса, надо оставить
        // фоновый «сервер», который отдаёт данные по запросу. `wl-copy`
        // демонизируется корректно, а wl-clipboard-rs в короткоживущем
        // процессе такой сервер не удерживает — буфер пропадает.
        // Чтение при этом делаем на чистом Rust (см. `selection`) — оно
        // работает и не тратит время на запуск процесса.
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let mut child = Command::new("wl-copy")
            .args(["--type", "text/plain;charset=utf-8"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("не удалось запустить wl-copy (не установлен?)")?;

        let result = (|| {
            let mut stdin = child.stdin.take().context("у wl-copy нет stdin")?;
            use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
            let flags = fcntl_getfl(&stdin)?;
            fcntl_setfl(&stdin, flags | OFlags::NONBLOCK)?;
            write_until(&mut stdin, text.as_bytes(), deadline)?;
            // EOF нужен wl-copy для публикации буфера. Оставшийся бюджет
            // общий с записью, а не ещё две секунды после неё.
            drop(stdin);
            let status = wait_until(&mut child, deadline)?;
            if !status.success() {
                return Err(anyhow!("wl-copy вернул ошибку ({status})"));
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }

    fn paste(&self) -> Result<()> {
        // wtype 0.4 загружает собственную keymap и выдаёт V с scan code
        // Escape. Успешный выход не означает, что приложение приняло вставку.
        // Hyprland отправляет обычную физическую V в текущей keymap; code:55
        // работает и в русской раскладке. Никаких Backspace/Delete/Enter.
        let mut command = Command::new("hyprctl");
        command.args([
            "dispatch",
            "hl.dsp.send_shortcut({ mods = 'CTRL', key = 'code:55', window = 'active' })",
        ]);
        let output = output_with_timeout(command, COMMAND_TIMEOUT)
            .context("не удалось отправить Ctrl+V через Hyprland")?;
        check_paste_reply(output.status.success(), &output.stdout, &output.stderr)
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        let mut command = Command::new("hyprctl");
        command.arg("cursorpos");
        let output = output_with_timeout(command, COMMAND_TIMEOUT).ok()?;
        if !output.status.success() {
            return None;
        }
        parse_cursorpos(&String::from_utf8_lossy(&output.stdout))
    }

    fn monitor_size(&self) -> Option<(i32, i32)> {
        self.monitor_bounds(None)
            .map(|bounds| (bounds.width, bounds.height))
    }

    fn monitor_bounds(&self, cursor: Option<(i32, i32)>) -> Option<MonitorBounds> {
        let mut command = Command::new("hyprctl");
        command.args(["monitors", "-j"]);
        let output = output_with_timeout(command, COMMAND_TIMEOUT).ok()?;
        if !output.status.success() {
            return None;
        }
        parse_monitor_bounds(&output.stdout, cursor)
    }

    fn notify(&self, title: &str, body: &str) {
        // Уведомление — вспомогательное: не получилось, так не получилось.
        let _ = Command::new("notify-send")
            .arg("-a")
            .arg("puptr")
            .arg(title)
            .arg(body)
            .spawn();
    }
}

/// Локальные команды должны отвечать быстро. Иначе зависший `wl-copy`
/// удержит `puptr-smart.lock` и следующие хоткеи будут игнорироваться.
#[cfg(unix)]
const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(unix)]
const CLIPBOARD_READ_TIMEOUT: Duration = Duration::from_millis(800);

#[cfg(unix)]
fn wait_timeout(child: &mut Child, timeout: Duration) -> Result<ExitStatus> {
    wait_until(child, Instant::now() + timeout)
}

#[cfg(unix)]
fn write_until(writer: &mut impl Write, mut bytes: &[u8], deadline: Instant) -> Result<()> {
    while !bytes.is_empty() {
        if Instant::now() >= deadline {
            return Err(anyhow!("истёк бюджет передачи текста в wl-copy"));
        }
        match writer.write(bytes) {
            Ok(0) => return Err(anyhow!("wl-copy закрыл stdin")),
            Ok(size) => bytes = &bytes[size..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(
                    Duration::from_millis(5)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            Err(error) => return Err(error).context("не удалось передать текст в wl-copy"),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn wait_until(child: &mut Child, deadline: Instant) -> Result<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow!("команда не завершилась: истёк общий бюджет"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Запустить команду с дедлайном. Вывод читаем после завершения: у hyprctl
/// он небольшой и не заполняет pipe.
#[cfg(unix)]
fn output_with_timeout(mut command: Command, timeout: Duration) -> Result<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("не удалось запустить команду")?;
    let status = wait_timeout(&mut child, timeout)?;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        pipe.read_to_end(&mut stdout)?;
    }
    if let Some(mut pipe) = child.stderr.take() {
        pipe.read_to_end(&mut stderr)?;
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(unix)]
fn check_paste_reply(success: bool, stdout: &[u8], stderr: &[u8]) -> Result<()> {
    // Некоторые версии hyprctl возвращают exit 0 даже при отказе диспетчера.
    let reply = String::from_utf8_lossy(stdout);
    if success && reply.trim() == "ok" {
        return Ok(());
    }
    Err(anyhow!(
        "Hyprland не подтвердил отправку Ctrl+V: {} {}",
        reply.trim(),
        String::from_utf8_lossy(stderr).trim()
    ))
}

/// Переносы и табуляция допустимы как данные буфера, прочие управляющие — нет.
pub fn can_paste_text(text: &str) -> bool {
    !text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
}

/// Какой буфер читать.
#[cfg(unix)]
#[derive(Clone, Copy)]
enum Clipboard {
    /// Выделение «прямо сейчас» (не затрагивает обычный буфер).
    Primary,
    /// Обычный буфер обмена.
    Regular,
}

#[cfg(unix)]
fn read_clipboard(kind: Clipboard) -> Option<String> {
    // Владелец буфера может не ответить (зависшее приложение). Читаем в
    // отдельном потоке, а горячий путь ждёт ограниченное время. Если поток
    // зависнет, он не помешает процессу завершиться после вставки.
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(read_clipboard_blocking(kind));
    });
    receiver.recv_timeout(CLIPBOARD_READ_TIMEOUT).ok().flatten()
}

#[cfg(unix)]
fn read_clipboard_blocking(kind: Clipboard) -> Option<String> {
    use wl_clipboard_rs::paste::{ClipboardType, Error, MimeType, Seat, get_contents};

    let clipboard = match kind {
        Clipboard::Primary => ClipboardType::Primary,
        Clipboard::Regular => ClipboardType::Regular,
    };

    match get_contents(clipboard, Seat::Unspecified, MimeType::Text) {
        Ok((mut pipe, _mime)) => {
            let mut buffer = String::new();
            pipe.read_to_string(&mut buffer).ok()?;
            if buffer.trim().is_empty() {
                None
            } else {
                // Пробелы тоже часть выделения: иначе проверка контекста
                // сочтёт разные фрагменты одинаковыми.
                Some(buffer)
            }
        }
        // Пустой буфер — это не ошибка, просто «нечего переводить».
        Err(Error::ClipboardEmpty | Error::NoSeats | Error::NoMimeType) => None,
        Err(_) => None,
    }
}

/// Разобрать вывод `hyprctl cursorpos` вида `917, 247`.
#[cfg(unix)]
fn parse_cursorpos(raw: &str) -> Option<(i32, i32)> {
    let (x, y) = raw.trim().split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// Выбрать монитор по позиции курсора (иначе активный) и вернуть его логические границы.
#[cfg(unix)]
fn parse_monitor_bounds(bytes: &[u8], cursor: Option<(i32, i32)>) -> Option<MonitorBounds> {
    let monitors: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let list = monitors.as_array()?;

    let parsed: Vec<(MonitorBounds, bool)> = list
        .iter()
        .filter_map(|monitor| {
            let x = monitor
                .get("x")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0) as i32;
            let y = monitor
                .get("y")
                .and_then(serde_json::Value::as_i64)
                .unwrap_or(0) as i32;
            let raw_width = monitor.get("width")?.as_f64()?;
            let raw_height = monitor.get("height")?.as_f64()?;
            let scale = monitor
                .get("scale")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(1.0)
                .max(0.1);
            // Нечётный transform в Hyprland (90°/270°) меняет ширину и высоту местами.
            let rotated = monitor
                .get("transform")
                .and_then(serde_json::Value::as_i64)
                .is_some_and(|transform| transform % 2 != 0);
            let (width, height) = if rotated {
                (
                    (raw_height / scale).round() as i32,
                    (raw_width / scale).round() as i32,
                )
            } else {
                (
                    (raw_width / scale).round() as i32,
                    (raw_height / scale).round() as i32,
                )
            };
            let focused = monitor
                .get("focused")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            Some((
                MonitorBounds {
                    x,
                    y,
                    width: width.max(1),
                    height: height.max(1),
                },
                focused,
            ))
        })
        .collect();

    if let Some((cx, cy)) = cursor {
        if let Some((bounds, _)) = parsed.iter().find(|(bounds, _)| {
            cx >= bounds.x
                && cx < bounds.x + bounds.width
                && cy >= bounds.y
                && cy < bounds.y + bounds.height
        }) {
            return Some(*bounds);
        }
    }

    parsed
        .iter()
        .find(|(_, focused)| *focused)
        .or_else(|| parsed.first())
        .map(|(bounds, _)| *bounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn paste_requires_explicit_dispatcher_acknowledgement() {
        assert!(check_paste_reply(true, b"ok\n", b"").is_ok());
        for (success, stdout) in [
            (false, &b"ok\n"[..]),
            (true, &b""[..]),
            (true, &b"sendshortcut: window not found\n"[..]),
            (true, &b"Invalid dispatcher\n"[..]),
        ] {
            assert!(check_paste_reply(success, stdout, b"").is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn hanging_local_command_is_killed_instead_of_holding_smart_lock() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 5"]);
        let started = Instant::now();
        let error = output_with_timeout(command, Duration::from_millis(100)).unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "ожидание не ограничено"
        );
        assert!(error.to_string().contains("не завершилась"), "{error}");
    }

    #[test]
    fn paste_allows_layout_but_not_terminal_controls() {
        assert!(can_paste_text("Paragraph\r\n\r\n* One\n\t* Two\n"));
        assert!(can_paste_text(
            "Hello, мир! 日本語 🙂\u{2028}line\u{2029}paragraph"
        ));
        for ch in (0..=0x9f)
            .filter_map(char::from_u32)
            .filter(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        {
            assert!(!can_paste_text(&format!("prefix{ch}suffix")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn parses_cursor_position() {
        assert_eq!(parse_cursorpos("917, 247\n"), Some((917, 247)));
        assert_eq!(parse_cursorpos("0,0"), Some((0, 0)));
        assert_eq!(parse_cursorpos("мусор"), None);
    }

    #[cfg(unix)]
    #[test]
    fn picks_monitor_under_cursor_with_offset_scale_and_rotation() {
        let json = br#"[
            {"x":0,"y":0,"width":1920,"height":1080,"scale":1.0,"transform":0,"focused":true},
            {"x":1920,"y":0,"width":2560,"height":1440,"scale":2.0,"transform":1,"focused":false}
        ]"#;
        let second = parse_monitor_bounds(json, Some((2100, 500))).unwrap();
        assert_eq!(
            second,
            MonitorBounds {
                x: 1920,
                y: 0,
                width: 720,
                height: 1280,
            }
        );
        let fallback = parse_monitor_bounds(json, None).unwrap();
        assert_eq!(
            fallback,
            MonitorBounds {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            }
        );
    }
}
