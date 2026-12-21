//! Защита от отложенной вставки после переключения окна или изменения выделения.

#[cfg(unix)]
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
use crate::Platform;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowIdentity {
    #[cfg_attr(not(unix), allow(dead_code))]
    address: String,
    #[cfg_attr(not(unix), allow(dead_code))]
    pid: u64,
    #[cfg_attr(not(unix), allow(dead_code))]
    title: String,
    #[cfg_attr(not(unix), allow(dead_code))]
    stable_id: Option<String>,
}

impl WindowIdentity {
    #[cfg(windows)]
    pub fn new(address: String, pid: u64, title: String, stable_id: Option<String>) -> Self {
        Self {
            address,
            pid,
            title,
            stable_id,
        }
    }

    #[cfg(windows)]
    pub fn class_name(&self) -> Option<&str> {
        self.stable_id
            .as_deref()
            .and_then(|id| id.split_once('|').map(|(class, _)| class))
    }
}

#[cfg(unix)]
pub(crate) fn parse_active_window(bytes: &[u8]) -> Option<WindowIdentity> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if !value.get("mapped")?.as_bool()?
        || value
            .get("hidden")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        || value.get("acceptsInput").and_then(|v| v.as_bool()) == Some(false)
    {
        return None;
    }
    let address = value.get("address")?.as_str()?;
    let pid = value.get("pid")?.as_u64()?;
    if address.is_empty() || address == "0x0" || pid == 0 {
        return None;
    }
    Some(WindowIdentity {
        address: address.to_string(),
        pid,
        title: value.get("title")?.as_str()?.to_string(),
        stable_id: value
            .get("stableId")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    })
}

#[cfg(unix)]
pub struct SelectionSnapshot {
    pub text: String,
    window: Option<WindowIdentity>,
    watch: Option<FocusWatch>,
}

#[cfg(unix)]
impl SelectionSnapshot {
    pub fn capture(platform: &impl Platform) -> Option<Self> {
        // Подписываемся ДО снимка: проверка только конечного окна не заметит
        // уход в другой чат и возвращение обратно во время перевода.
        let mut watch = FocusWatch::connect().ok();
        let before = platform.active_window();
        let text = platform.selection()?;
        let after = platform.active_window();
        let window = before.filter(|window| {
            Some(window) == after.as_ref()
                && watch
                    .as_mut()
                    .is_some_and(|watch| watch.unchanged(&window.address))
        });
        Some(Self {
            text,
            window,
            watch,
        })
    }

    /// Адрес окна, в котором было сделано выделение.
    pub fn window_address(&self) -> Option<&str> {
        self.window.as_ref().map(|window| window.address.as_str())
    }

    pub fn still_current(&mut self, platform: &impl Platform) -> bool {
        let (Some(window), Some(watch)) = (&self.window, &mut self.watch) else {
            return false;
        };
        watch.unchanged(&window.address)
            && platform.active_window().as_ref() == Some(window)
            && platform.selection().as_deref() == Some(self.text.as_str())
            && platform.active_window().as_ref() == Some(window)
            && watch.unchanged(&window.address)
    }
}

#[cfg(unix)]
struct FocusWatch {
    stream: UnixStream,
    pending: Vec<u8>,
    changed: bool,
}

#[cfg(unix)]
impl FocusWatch {
    fn connect() -> io::Result<Self> {
        let missing = || io::Error::new(io::ErrorKind::NotFound, "нет контекста Hyprland");
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(missing)?;
        let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").ok_or_else(missing)?;
        let path = PathBuf::from(runtime)
            .join("hypr")
            .join(signature)
            .join(".socket2.sock");
        Self::from_stream(UnixStream::connect(path)?)
    }

    fn from_stream(stream: UnixStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            pending: Vec::new(),
            changed: false,
        })
    }

    fn unchanged(&mut self, address: &str) -> bool {
        if self.changed {
            return false;
        }
        let mut bytes = [0; 4096];
        loop {
            match self.stream.read(&mut bytes) {
                Ok(0) => {
                    self.changed = true;
                    break;
                }
                Ok(count) => {
                    self.pending.extend_from_slice(&bytes[..count]);
                    if self.pending.len() > 64 * 1024 {
                        self.changed = true;
                        break;
                    }
                    while let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
                        let line = String::from_utf8_lossy(&self.pending[..end]);
                        self.changed |= invalidates_context(&line, address);
                        self.pending.drain(..=end);
                    }
                    if self.changed {
                        break;
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.changed = true;
                    break;
                }
            }
        }
        // Незаконченный кадр может оказаться сменой фокуса: не рискуем.
        !self.changed && self.pending.is_empty()
    }
}

#[cfg(unix)]
fn invalidates_context(line: &str, address: &str) -> bool {
    let Some((event, data)) = line.split_once(">>") else {
        return true;
    };
    match event {
        "activewindow" | "activewindowv2" | "focusedmon" | "workspace" | "workspacev2"
        | "openlayer" | "lockgroups" | "lockscreen" => true,
        "closewindow" | "windowtitle" | "windowtitlev2" => {
            let changed = data.split(',').next().unwrap_or_default();
            changed.trim_start_matches("0x") == address.trim_start_matches("0x")
        }
        _ => false,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;

    fn window() -> WindowIdentity {
        parse_active_window(
            br#"{"address":"0x123","pid":7,"title":"Chat","mapped":true,"stableId":"42"}"#,
        )
        .unwrap()
    }

    #[test]
    fn missing_or_hidden_window_is_not_an_input_target() {
        assert!(parse_active_window(b"{}").is_none());
        assert!(
            parse_active_window(br#"{"address":"0x0","pid":7,"title":"Chat","mapped":true}"#)
                .is_none()
        );
        assert!(
            parse_active_window(
                br#"{"address":"0x123","pid":7,"title":"Chat","mapped":true,"hidden":true}"#
            )
            .is_none()
        );
        let mut changed = window();
        changed.title = "Other chat".into();
        assert_ne!(window(), changed);
    }

    #[test]
    fn focus_change_is_remembered_even_after_returning() {
        let (reader, mut writer) = UnixStream::pair().unwrap();
        let mut watch = FocusWatch::from_stream(reader).unwrap();
        assert!(watch.unchanged("0x123"));
        writer
            .write_all(b"activewindowv2>>456\nactivewindowv2>>123\n")
            .unwrap();
        assert!(!watch.unchanged("0x123"));
        assert!(!watch.unchanged("0x123"));
    }

    #[test]
    fn unrelated_title_change_does_not_cancel_insertion() {
        assert!(!invalidates_context(
            "windowtitlev2>>456,Background",
            "0x123"
        ));
        assert!(invalidates_context(
            "windowtitlev2>>123,Other chat",
            "0x123"
        ));
        assert!(invalidates_context("closewindow>>123", "0x123"));
    }

    #[test]
    fn closed_monitor_and_partial_event_fail_closed() {
        let (reader, mut writer) = UnixStream::pair().unwrap();
        let mut watch = FocusWatch::from_stream(reader).unwrap();
        writer.write_all(b"activewin").unwrap();
        assert!(!watch.unchanged("0x123"));
        drop(writer);
        assert!(!watch.unchanged("0x123"));
    }

    struct FakePlatform {
        window: Option<WindowIdentity>,
        text: Option<String>,
    }

    impl Platform for FakePlatform {
        fn selection(&self) -> Option<String> {
            self.text.clone()
        }
        fn clipboard(&self) -> Option<String> {
            Some("old clipboard".into())
        }
        fn active_window(&self) -> Option<WindowIdentity> {
            self.window.clone()
        }
        fn clipboard_set(&self, _: &str) -> anyhow::Result<()> {
            panic!("read-only check")
        }
        fn paste(&self) -> anyhow::Result<()> {
            panic!("read-only check")
        }
        fn cursor_position(&self) -> Option<(i32, i32)> {
            None
        }
        fn monitor_size(&self) -> Option<(i32, i32)> {
            None
        }
        fn notify(&self, _: &str, _: &str) {}
    }

    #[test]
    fn only_original_window_and_exact_selection_are_accepted() {
        let (reader, _writer) = UnixStream::pair().unwrap();
        let mut snapshot = SelectionSnapshot {
            text: "hello ".into(),
            window: Some(window()),
            watch: Some(FocusWatch::from_stream(reader).unwrap()),
        };
        let mut platform = FakePlatform {
            window: Some(window()),
            text: Some("hello ".into()),
        };
        assert!(snapshot.still_current(&platform));
        platform.text = Some("hello".into());
        assert!(!snapshot.still_current(&platform));
        platform.text = Some("hello ".into());
        platform.window.as_mut().unwrap().pid += 1;
        assert!(!snapshot.still_current(&platform));
        platform.window = None;
        assert!(!snapshot.still_current(&platform));
    }

    #[test]
    fn no_selection_never_falls_back_to_clipboard() {
        let platform = FakePlatform {
            window: None,
            text: None,
        };
        assert!(SelectionSnapshot::capture(&platform).is_none());
    }
}
