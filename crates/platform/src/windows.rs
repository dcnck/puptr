//! Реализация платформенного слоя для Windows 11 (Win32 API).
//!
//! Этап 3: чтение/запись буфера обмена (`CF_UNICODETEXT` + приватные форматы
//! исключения из истории `Win+V` и облака), контекст активного окна и защита
//! терминалов, захват выделенного текста через `Ctrl+C` с проверкой счётчика
//! буфера и восстановлением прежнего текста, безопасная одиночная вставка `Ctrl+V`,
//! два глобальных хоткея и прозрачное окно поверх всех окон без захвата фокуса.

//! Этап 4: единичный экземпляр (named mutex), тихий фоновый запуск, системный
//! трей (`Shell_NotifyIconW`) с контекстным меню и автозапуск через реестр HKCU.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::{OsString, c_void};
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, GetLastError,
    GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateBitmap,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    GetMonitorInfoW, HBITMAP, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ReleaseDC,
    SelectObject,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_EXPAND_SZ, REG_SZ,
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentThreadId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetDoubleClickTime, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    MapVirtualKeyW, RegisterHotKey, SendInput, UnregisterHotKey, VK_BACK, VK_CONTROL, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F1, VK_HOME, VK_LBUTTON, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
    VK_MBUTTON, VK_MENU, VK_NEXT, VK_PRIOR, VK_RBUTTON, VK_RCONTROL, VK_RETURN, VK_RMENU,
    VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_UP, VK_XBUTTON1, VK_XBUTTON2,
};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallNextHookEx, CreateIconIndirect, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW,
    GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUITHREADINFO, GWL_EXSTYLE, GWLP_USERDATA,
    GetClassNameW, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetMessageW,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HICON, HMENU,
    HTCLIENT, HWND_TOPMOST, ICONINFO, IDC_ARROW, IDI_APPLICATION, IsWindow, IsWindowVisible,
    KillTimer, LLMHF_INJECTED, LoadCursorW, LoadIconW, MA_ACTIVATE, MA_NOACTIVATE, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PM_REMOVE,
    PeekMessageW, PostMessageW, PostQuitMessage, PostThreadMessageW, RegisterClassExW,
    RegisterWindowMessageW, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, SetWindowsHookExW, ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage, ULW_ALPHA, UnhookWindowsHookEx,
    UpdateLayeredWindow, WA_INACTIVE, WH_MOUSE_LL, WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLOSE,
    WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST,
    WM_NULL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WM_XBUTTONDOWN, WNDCLASSEXW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_OVERLAPPED, WS_POPUP,
};

use crate::{MonitorBounds, Platform, WindowIdentity};

const PRIMARY_HOTKEY_ID: i32 = 1;
const CLIPBOARD_HOTKEY_ID: i32 = 2;
const PICK_COMPOSE_HOTKEY_ID: i32 = 3;
const PICK_READ_HOTKEY_ID: i32 = 4;
const TUI_HOTKEY_ID: i32 = 5;
const OCR_HOTKEY_ID: i32 = 6;
const ESC_HOTKEY_ID: i32 = 100;
const HOTKEY_COUNT: usize = 6;
const TIMER_ID: usize = 1;
const CONFIG_TIMER_ID: usize = 2;
const COPIED_TIMER_ID: usize = 3;
const WM_APP_WAKE: u32 = WM_APP + 1;
const WM_APP_TRAY: u32 = WM_APP + 2;
const WM_APP_MOUSE_DOWN: u32 = WM_APP + 3;
const WM_APP_MOUSE_SELECT: u32 = WM_APP + 4;
const WM_APP_MOUSE_DISMISS: u32 = WM_APP + 5;
const WM_APP_MOUSE_MOVE: u32 = WM_APP + 6;
const MOUSE_DRAG_MIN_PX: i32 = 12;
const TRAY_ICON_ID: u32 = 1;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SINGLE_INSTANCE_MUTEX: &str = "Local\\puptr-desktop-instance";
const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const PERSONALIZE_SUBKEY: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
const RUN_VALUE_NAME: &str = "puptr";

const MENU_CMD_AUTO_INSERT: u32 = 1;
const MENU_CMD_AUTOSTART: u32 = 2;
const MENU_CMD_OPEN_CONFIG: u32 = 3;
const MENU_CMD_RELOAD_CONFIG: u32 = 4;
const MENU_CMD_QUIT: u32 = 5;
const MENU_CMD_OPEN_SETTINGS: u32 = 6;
const MENU_CMD_TRANSLATE_SCREEN: u32 = 7;

const CLIPBOARD_RETRIES: usize = 15;
const CLIPBOARD_RETRY_DELAY: Duration = Duration::from_millis(10);
const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;
const SELECTION_COPY_WAIT: Duration = Duration::from_millis(700);
const CLIPBOARD_SETTLE_WAIT: Duration = Duration::from_millis(100);
const CLIPBOARD_SETTLE_STEP: Duration = Duration::from_millis(10);
const SHORTCUT_STAGE_DELAY: Duration = Duration::from_millis(15);
const POLL_STEP: Duration = Duration::from_millis(5);

const TERMINAL_CLASSES: &[&str] = &[
    "consolewindowclass",
    "cascadia_hosting_window_class",
    "mintty",
    "virtualconsoleclass",
    "org.wezfurlong.wezterm",
    "alacritty",
    "kitty",
];

/// Результат захвата выделенного текста на Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectionCapture {
    Text {
        text: String,
        window: Option<WindowIdentity>,
    },
    Empty,
    TerminalWindow,
    Unavailable(String),
}

/// Опасен ли `Ctrl+C` для этого класса окна (риск отправить SIGINT в терминале).
pub fn is_terminal_window_class(class_name: &str) -> bool {
    let lower = class_name.trim().to_ascii_lowercase();
    TERMINAL_CLASSES.iter().any(|candidate| *candidate == lower)
}

/// Является ли активное окно терминалом.
pub fn is_terminal_window(window: &WindowIdentity) -> bool {
    window.class_name().is_some_and(is_terminal_window_class)
}

/// Снимок активного окна Windows (HWND, прямоугольник, класс и заголовок).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForegroundWindowInfo {
    pub hwnd: isize,
    pub rect: (i32, i32, i32, i32),
    pub class: String,
    pub title: String,
}

/// Реализация [`Platform`] для Windows 11.
#[derive(Default)]
pub struct Windows;

impl Windows {
    pub fn new() -> Self {
        Self
    }

    /// Записать текст в буфер с приватными флагами Windows 11 (не писать в Win+V и облако).
    pub fn clipboard_set_private(&self, text: &str) -> Result<()> {
        write_clipboard_text_private(text)
    }

    /// Прочитать точный текст `CF_UNICODETEXT` без отбрасывания пробельных строк.
    pub fn clipboard_raw(&self) -> Option<String> {
        read_clipboard_text_raw(Some(MAX_SNAPSHOT_BYTES))
    }

    /// Масштаб DPI монитора под указанной точкой (1.0 = 96 DPI, 1.5 = 150%, 2.0 = 200%).
    pub fn monitor_dpi_scale(&self, cursor: Option<(i32, i32)>) -> f32 {
        let (x, y) = cursor.or_else(|| self.cursor_position()).unwrap_or((0, 0));
        // SAFETY: MonitorFromPoint и GetDpiForMonitor читают эффективный DPI монитора.
        unsafe {
            let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            if monitor.is_null() {
                return 1.0;
            }
            let mut dpi_x = 96u32;
            let mut dpi_y = 96u32;
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0
                && dpi_x >= 72
            {
                (dpi_x as f32 / 96.0).clamp(1.0, 3.0)
            } else {
                1.0
            }
        }
    }

    /// Снимок активного окна: HWND, прямоугольник, класс и заголовок.
    /// Используется для защиты значка при выделении мышью от перетаскивания окон,
    /// рабочего стола, панели задач и терминалов.
    pub fn foreground_window_info(&self) -> Option<ForegroundWindowInfo> {
        // SAFETY: читаем метаданные активного окна через стандартные Win32-вызовы.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(hwnd, &mut rect) == 0 {
                return None;
            }
            let mut class_buf = [0u16; 256];
            let class_len = GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32);
            let class = if class_len > 0 {
                String::from_utf16_lossy(&class_buf[..class_len as usize])
            } else {
                String::new()
            };
            let mut title_buf = [0u16; 256];
            let title_len = GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32);
            let title = if title_len > 0 {
                String::from_utf16_lossy(&title_buf[..title_len as usize])
            } else {
                String::new()
            };
            Some(ForegroundWindowInfo {
                hwnd: hwnd as isize,
                rect: (rect.left, rect.top, rect.right, rect.bottom),
                class,
                title,
            })
        }
    }

    /// Текущий системный счётчик изменений буфера обмена.
    pub fn clipboard_sequence(&self) -> u32 {
        // SAFETY: потокобезопасное чтение глобального монотонного счётчика.
        unsafe { GetClipboardSequenceNumber() }
    }

    /// Безопасно захватить выделенный текст через `Ctrl+C` (кроме терминалов)
    /// и сразу восстановить прежний текстовый буфер обмена.
    pub fn capture_selection(&self) -> SelectionCapture {
        let Some(window_before) = self.active_window() else {
            return SelectionCapture::Unavailable(
                "Не удалось определить активное окно для чтения выделения".into(),
            );
        };
        if is_terminal_window(&window_before) {
            return SelectionCapture::TerminalWindow;
        }

        let previous_clipboard = snapshot_clipboard_text();
        // SAFETY: GetClipboardSequenceNumber читает глобальный монотонный счётчик буфера.
        let seq_before = unsafe { GetClipboardSequenceNumber() };

        if let Err(err) = send_ctrl_shortcut(b'C' as u16) {
            return SelectionCapture::Unavailable(format!(
                "Не удалось прочитать выделенный текст: {err}"
            ));
        }

        let deadline = Instant::now() + SELECTION_COPY_WAIT;
        let mut changed = false;
        let mut ticks = 0u32;
        while Instant::now() < deadline {
            // SAFETY: опрашиваем изменение счётчика буфера после Ctrl+C.
            if unsafe { GetClipboardSequenceNumber() } != seq_before {
                changed = true;
                break;
            }
            ticks += 1;
            if ticks % 10 == 0 && self.active_window().as_ref() != Some(&window_before) {
                return SelectionCapture::Empty;
            }
            std::thread::sleep(POLL_STEP);
        }

        if !changed {
            return SelectionCapture::Empty;
        }

        let mut captured = read_clipboard_text_raw(None);
        let mut focus_lost = false;
        if captured.is_none() {
            let settle_deadline = Instant::now() + CLIPBOARD_SETTLE_WAIT;
            while Instant::now() < settle_deadline {
                if self.active_window().as_ref() != Some(&window_before) {
                    focus_lost = true;
                    break;
                }
                std::thread::sleep(CLIPBOARD_SETTLE_STEP);
                captured = read_clipboard_text_raw(None);
                if captured.is_some() {
                    break;
                }
            }
        }
        if let Some(previous) = previous_clipboard {
            let _ = write_clipboard_text_private(&previous);
        }
        if focus_lost {
            return SelectionCapture::Empty;
        }

        let Some(text) = captured.filter(|value| !value.trim().is_empty()) else {
            return SelectionCapture::Empty;
        };

        let confirmed =
            (self.active_window().as_ref() == Some(&window_before)).then_some(window_before);
        SelectionCapture::Text {
            text,
            window: confirmed,
        }
    }
}

impl Platform for Windows {
    fn selection(&self) -> Option<String> {
        // На Windows нет primary selection; для чтения выделения используйте capture_selection.
        None
    }

    fn clipboard(&self) -> Option<String> {
        read_clipboard_text()
    }

    fn active_window(&self) -> Option<WindowIdentity> {
        // SAFETY: получаем дескриптор активного окна, его поток, класс, заголовок и GUI-состояние.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut pid = 0u32;
            let thread_id = GetWindowThreadProcessId(hwnd, &mut pid);
            if thread_id == 0 || pid == 0 {
                return None;
            }

            let mut gui = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..std::mem::zeroed()
            };
            if GetGUIThreadInfo(thread_id, &mut gui) == 0 {
                return None;
            }
            if gui.flags & (GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_INMOVESIZE) != 0 {
                return None;
            }

            let class_name = window_class_name(hwnd);
            if class_name == "PuptrOverlayWindowClass" {
                return None;
            }
            let title = window_title(hwnd);
            Some(WindowIdentity::new(
                format!("0x{:x}", hwnd as usize),
                pid as u64,
                title,
                Some(format!("{class_name}|0x{:x}", gui.hwndFocus as usize)),
            ))
        }
    }

    fn clipboard_set(&self, text: &str) -> Result<()> {
        write_clipboard_text(text)
    }

    fn paste(&self) -> Result<()> {
        send_ctrl_shortcut(b'V' as u16)
    }

    fn cursor_position(&self) -> Option<(i32, i32)> {
        let mut point = POINT { x: 0, y: 0 };
        // SAFETY: передаём валидный указатель на локальную структуру POINT.
        let ok = unsafe { GetCursorPos(&mut point) };
        (ok != 0).then_some((point.x, point.y))
    }

    fn monitor_size(&self) -> Option<(i32, i32)> {
        self.monitor_bounds(self.cursor_position())
            .map(|bounds| (bounds.width, bounds.height))
    }

    fn monitor_bounds(&self, cursor: Option<(i32, i32)>) -> Option<MonitorBounds> {
        let (x, y) = cursor.or_else(|| self.cursor_position()).unwrap_or((0, 0));
        // SAFETY: MonitorFromPoint и GetMonitorInfoW вызываются с валидным MONITORINFO.
        unsafe {
            let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
            if monitor.is_null() {
                return None;
            }
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                rcMonitor: RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                rcWork: RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                dwFlags: 0,
            };
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let work = info.rcWork;
            Some(MonitorBounds {
                x: work.left,
                y: work.top,
                width: (work.right - work.left).max(1),
                height: (work.bottom - work.top).max(1),
            })
        }
    }

    fn notify(&self, _title: &str, _body: &str) {}
}

fn open_clipboard_with_retry() -> Result<()> {
    for attempt in 0..CLIPBOARD_RETRIES {
        // SAFETY: OpenClipboard(null) открывает буфер обмена для текущего процесса.
        if unsafe { OpenClipboard(null_mut()) } != 0 {
            return Ok(());
        }
        if attempt + 1 < CLIPBOARD_RETRIES {
            std::thread::sleep(CLIPBOARD_RETRY_DELAY);
        }
    }
    // SAFETY: GetLastError читает код последней ошибки текущего потока.
    let err = unsafe { GetLastError() };
    bail!("не удалось открыть буфер обмена Windows (код {err})")
}

fn read_clipboard_text() -> Option<String> {
    read_clipboard_text_raw(None).filter(|text| !text.trim().is_empty())
}

fn snapshot_clipboard_text() -> Option<String> {
    // SAFETY: проверяем наличие CF_UNICODETEXT до открытия буфера.
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT as u32) } == 0 {
        return None;
    }
    read_clipboard_text_raw(Some(MAX_SNAPSHOT_BYTES))
}

fn read_clipboard_text_raw(max_bytes: Option<usize>) -> Option<String> {
    open_clipboard_with_retry().ok()?;
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: парный вызов для успешно открытого OpenClipboard.
            unsafe {
                CloseClipboard();
            }
        }
    }
    let _guard = Guard;

    // SAFETY: читаем CF_UNICODETEXT под открытым OpenClipboard и сразу копируем данные.
    unsafe {
        let handle = GetClipboardData(CF_UNICODETEXT as u32);
        if handle.is_null() {
            return None;
        }
        let byte_size = GlobalSize(handle as HGLOBAL);
        if byte_size < 2 || max_bytes.is_some_and(|limit| byte_size > limit) {
            return None;
        }
        let max_u16s = byte_size / std::mem::size_of::<u16>();
        let ptr = GlobalLock(handle as HGLOBAL) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while len < max_u16s && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let text = decode_utf16_nul(slice);
        GlobalUnlock(handle as HGLOBAL);
        Some(text)
    }
}

fn write_clipboard_text(text: &str) -> Result<()> {
    write_clipboard_inner(text, false)
}

fn write_clipboard_text_private(text: &str) -> Result<()> {
    write_clipboard_inner(text, true)
}

fn write_clipboard_inner(text: &str, private: bool) -> Result<()> {
    let encoded = encode_utf16_nul(text);
    let byte_len = encoded
        .len()
        .checked_mul(size_of::<u16>())
        .context("текст слишком велик для буфера обмена")?;

    open_clipboard_with_retry()?;
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: парный вызов для успешно открытого OpenClipboard.
            unsafe {
                CloseClipboard();
            }
        }
    }
    let _guard = Guard;

    // SAFETY: выделяем GMEM_MOVEABLE буфер под UTF-16LE и передаём владение системе через SetClipboardData.
    unsafe {
        if EmptyClipboard() == 0 {
            bail!("не удалось очистить буфер обмена (код {})", GetLastError());
        }
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            bail!("не удалось выделить память для буфера обмена");
        }
        let dst = GlobalLock(hmem) as *mut u16;
        if dst.is_null() {
            GlobalFree(hmem);
            bail!("не удалось заблокировать память буфера обмена");
        }
        std::ptr::copy_nonoverlapping(encoded.as_ptr(), dst, encoded.len());
        GlobalUnlock(hmem);
        if SetClipboardData(CF_UNICODETEXT as u32, hmem).is_null() {
            let err = GetLastError();
            GlobalFree(hmem);
            bail!("не удалось записать текст в буфер обмена (код {err})");
        }

        if private {
            mark_clipboard_private();
        }
    }
    Ok(())
}

/// Пометить временные данные буфера так, чтобы они не попадали в историю Win+V и облако.
unsafe fn mark_clipboard_private() {
    static EXCLUDE_MONITOR: OnceLock<u32> = OnceLock::new();
    static EXCLUDE_HISTORY: OnceLock<u32> = OnceLock::new();
    static EXCLUDE_CLOUD: OnceLock<u32> = OnceLock::new();

    for (cell, name) in [
        (
            &EXCLUDE_MONITOR,
            "ExcludeClipboardContentFromMonitorProcessing",
        ),
        (&EXCLUDE_HISTORY, "CanIncludeInClipboardHistory"),
        (&EXCLUDE_CLOUD, "CanUploadClipboardDataToCloud"),
    ] {
        let format = *cell.get_or_init(|| {
            let wide = encode_utf16_nul(name);
            // SAFETY: wide завершается нулём.
            unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
        });
        if format == 0 {
            continue;
        }
        // SAFETY: выделяем 4 байта (DWORD = 0) под открытым OpenClipboard.
        unsafe {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>());
            if hmem.is_null() {
                continue;
            }
            let dst = GlobalLock(hmem) as *mut u32;
            if dst.is_null() {
                GlobalFree(hmem);
                continue;
            }
            *dst = 0;
            GlobalUnlock(hmem);
            if SetClipboardData(format, hmem).is_null() {
                GlobalFree(hmem);
            }
        }
    }
}

unsafe fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: передаём валидный буфер на 256 символов UTF-16.
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

unsafe fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: передаём валидный буфер на 512 символов UTF-16.
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn is_key_down(vk: u16) -> bool {
    // SAFETY: старший бит GetAsyncKeyState показывает текущее физическое нажатие клавиши.
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

/// Проверить, зажаты ли сейчас кнопки мыши или клавиши-модификаторы
/// (`Ctrl`, `Alt`, `Shift`, `Win`). Используется перед захватом по жесту,
/// чтобы не вмешиваться в ввод пользователя.
pub fn any_input_button_or_modifier_down() -> bool {
    const CHECKED_VKS: &[u16] = &[
        VK_LBUTTON,
        VK_RBUTTON,
        VK_MBUTTON,
        VK_XBUTTON1,
        VK_XBUTTON2,
        VK_CONTROL,
        VK_LCONTROL,
        VK_RCONTROL,
        VK_MENU,
        VK_LMENU,
        VK_RMENU,
        VK_SHIFT,
        VK_LSHIFT,
        VK_RSHIFT,
        VK_LWIN,
        VK_RWIN,
    ];
    CHECKED_VKS.iter().copied().any(is_key_down)
}

const NON_CTRL_MODIFIERS: &[u16] = &[VK_LMENU, VK_RMENU, VK_LSHIFT, VK_RSHIFT, VK_LWIN, VK_RWIN];

fn keyboard_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub(crate) fn build_ctrl_shortcut_stages(
    vk: u16,
    scan: u16,
    ctrl_scan: u16,
    held_non_ctrl_mods: &[(u16, u16)],
    ctrl_already_down: bool,
) -> [Vec<INPUT>; 3] {
    // Этап 0: сначала зажимаем Ctrl, и только потом отпускаем Alt/Shift/Win,
    // чтобы одиночный отпуск Alt не активировал меню окна и не снял выделение.
    let mut stage0 = Vec::with_capacity(held_non_ctrl_mods.len() + 1);
    if !ctrl_already_down {
        stage0.push(keyboard_input(VK_CONTROL, ctrl_scan, 0));
    }
    for &(modifier, mod_scan) in held_non_ctrl_mods {
        stage0.push(keyboard_input(modifier, mod_scan, KEYEVENTF_KEYUP));
    }

    // Этап 1: нажатие целевой клавиши по виртуальному коду и скан-коду.
    let stage1 = vec![keyboard_input(vk, scan, 0)];

    // Этап 2: отпускание целевой клавиши и затем Ctrl.
    let mut stage2 = Vec::with_capacity(2);
    stage2.push(keyboard_input(vk, scan, KEYEVENTF_KEYUP));
    if !ctrl_already_down {
        stage2.push(keyboard_input(VK_CONTROL, ctrl_scan, KEYEVENTF_KEYUP));
    }

    [stage0, stage1, stage2]
}

fn send_input_batch(inputs: &[INPUT]) -> Result<()> {
    if inputs.is_empty() {
        return Ok(());
    }
    // SAFETY: передаём валидный срез структур INPUT и их размер.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if sent as usize != inputs.len() {
        let err = unsafe { GetLastError() };
        bail!(
            "SendInput отправил {sent} из {} событий (код {err})",
            inputs.len()
        );
    }
    Ok(())
}

fn send_ctrl_shortcut(vk: u16) -> Result<()> {
    // Не ждём отпускания Alt: пока он нажат, нажатие Ctrl маскирует Alt
    // и не даёт целевому окну активировать меню и сбросить выделение.
    let mut held_vks: Vec<u16> = NON_CTRL_MODIFIERS
        .iter()
        .copied()
        .filter(|&m| is_key_down(m))
        .collect();
    if is_key_down(VK_MENU) && !held_vks.contains(&VK_LMENU) && !held_vks.contains(&VK_RMENU) {
        held_vks.push(VK_MENU);
    }
    let ctrl_down = is_key_down(VK_CONTROL);

    // SAFETY: MapVirtualKeyW переводит виртуальную клавишу в скан-код текущей раскладки.
    let (scan, ctrl_scan, held) = unsafe {
        let scan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16;
        let ctrl_scan = MapVirtualKeyW(VK_CONTROL as u32, MAPVK_VK_TO_VSC) as u16;
        let held: Vec<(u16, u16)> = held_vks
            .into_iter()
            .map(|m| (m, MapVirtualKeyW(m as u32, MAPVK_VK_TO_VSC) as u16))
            .collect();
        (scan, ctrl_scan, held)
    };

    let [stage0, stage1, stage2] =
        build_ctrl_shortcut_stages(vk, scan, ctrl_scan, &held, ctrl_down);

    if !stage0.is_empty() {
        send_input_batch(&stage0)?;
        std::thread::sleep(SHORTCUT_STAGE_DELAY);
    }
    send_input_batch(&stage1)?;
    std::thread::sleep(SHORTCUT_STAGE_DELAY);
    send_input_batch(&stage2)?;
    Ok(())
}

/// Кодирование UTF-8 строки в UTF-16 с завершающим нулём для `CF_UNICODETEXT`.
pub(crate) fn encode_utf16_nul(text: &str) -> Vec<u16> {
    let mut out: Vec<u16> = text.encode_utf16().collect();
    out.push(0);
    out
}

/// Декодирование UTF-16 буфера до первого нуля.
pub(crate) fn decode_utf16_nul(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// Разобранный глобальный хоткей для `RegisterHotKey`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
    pub display: String,
}

/// Разобрать строку вида `Alt+X`, `Ctrl+Alt+T`, `Win+Shift+F9` для `RegisterHotKey`.
pub fn parse_hotkey(spec: &str) -> Result<Hotkey> {
    let mut mods = MOD_NOREPEAT;
    let mut has_mod = false;
    let mut has_alt = false;
    let mut has_ctrl = false;
    let mut has_shift = false;
    let mut has_win = false;
    let mut key: Option<(u32, String)> = None;

    for raw in spec.split('+') {
        let part = raw.trim();
        if part.is_empty() {
            bail!("некорректный хоткей «{spec}»: пустая часть");
        }
        match part.to_ascii_lowercase().as_str() {
            "alt" => {
                mods |= MOD_ALT;
                has_mod = true;
                has_alt = true;
            }
            "ctrl" | "control" => {
                mods |= MOD_CONTROL;
                has_mod = true;
                has_ctrl = true;
            }
            "shift" => {
                mods |= MOD_SHIFT;
                has_mod = true;
                has_shift = true;
            }
            "win" | "super" => {
                mods |= MOD_WIN;
                has_mod = true;
                has_win = true;
            }
            other => {
                if key.is_some() {
                    bail!("в хоткее «{spec}» должна быть только одна основная клавиша");
                }
                key = Some(parse_vk(other).ok_or_else(|| {
                    anyhow!(
                        "неподдерживаемая клавиша «{part}» в хоткее «{spec}» \
                         (поддерживаются A-Z, 0-9, F1-F12, Space)"
                    )
                })?);
            }
        }
    }

    if !has_mod {
        bail!(
            "хоткей «{spec}» должен содержать хотя бы один модификатор (Alt, Ctrl, Shift или Win)"
        );
    }
    let Some((vk, key_label)) = key else {
        bail!("в хоткее «{spec}» не указана основная клавиша");
    };

    let mut display_parts = Vec::new();
    if has_win {
        display_parts.push("Win".to_string());
    }
    if has_ctrl {
        display_parts.push("Ctrl".to_string());
    }
    if has_alt {
        display_parts.push("Alt".to_string());
    }
    if has_shift {
        display_parts.push("Shift".to_string());
    }
    display_parts.push(key_label);

    Ok(Hotkey {
        mods,
        vk,
        display: display_parts.join("+"),
    })
}

fn parse_vk(lower: &str) -> Option<(u32, String)> {
    if lower == "space" {
        return Some((VK_SPACE as u32, "Space".to_string()));
    }
    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(num) = rest.parse::<u32>() {
            if (1..=12).contains(&num) {
                return Some((VK_F1 as u32 + num - 1, format!("F{num}")));
            }
        }
    }
    let mut chars = lower.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if ch.is_ascii_alphabetic() {
        let upper = ch.to_ascii_uppercase();
        return Some((upper as u32, upper.to_string()));
    }
    if ch.is_ascii_digit() {
        return Some((ch as u32, ch.to_string()));
    }
    None
}

/// Ограничение единичного экземпляра `puptr desktop` через именованный Win32 mutex.
///
/// Второй процесс сразу видит `ERROR_ALREADY_EXISTS` и не конфликтует за хоткеи.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    pub fn try_acquire() -> Result<Option<Self>> {
        Self::try_acquire_named(SINGLE_INSTANCE_MUTEX)
    }

    pub fn is_already_running() -> bool {
        matches!(Self::try_acquire(), Ok(None))
    }

    fn try_acquire_named(name: &str) -> Result<Option<Self>> {
        let wide = encode_utf16_nul(name);
        // SAFETY: CreateMutexW создаёт или открывает именованный mutex текущей сессии.
        let handle = unsafe { CreateMutexW(null(), 0, wide.as_ptr()) };
        if handle.is_null() {
            let err = unsafe { GetLastError() };
            bail!("не удалось создать mutex единичного экземпляра (код {err})");
        }
        // SAFETY: GetLastError читает код сразу после CreateMutexW.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
            }
            return Ok(None);
        }
        Ok(Some(Self { handle }))
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: дескриптор принадлежит этому guard и освобождается при выходе.
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

const SETTINGS_WINDOW_TITLES: &[&str] = &[
    "puptr — Настройки",
    "puptr — Settings",
    "puptr — Налаштування",
];

fn is_puptr_exe_path(candidate: &Path, current_exe: Option<&Path>) -> bool {
    if let Some(cur) = current_exe {
        if candidate
            .to_string_lossy()
            .eq_ignore_ascii_case(&cur.to_string_lossy())
        {
            return true;
        }
    }
    candidate
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("puptr.exe") || name.eq_ignore_ascii_case("puptr-gui.exe")
        })
}

fn is_puptr_process(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: открываем процесс с минимальным правом только для чтения пути к исполняемому файлу.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return false;
    }
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: передаём валидный буфер и размер.
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) };
    // SAFETY: закрываем дескриптор процесса.
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 || len == 0 {
        return false;
    }
    let exe_str = String::from_utf16_lossy(&buf[..len as usize]);
    let current = std::env::current_exe().ok();
    is_puptr_exe_path(Path::new(&exe_str), current.as_deref())
}

/// Мягко закрыть открытое окно настроек `puptr.exe settings` при выходе из трея.
pub fn close_settings_window() {
    for title in SETTINGS_WINDOW_TITLES {
        let wide = encode_utf16_nul(title);
        // SAFETY: FindWindowW безопасен для чтения по заголовку.
        let hwnd = unsafe { FindWindowW(null(), wide.as_ptr()) };
        if hwnd.is_null() {
            continue;
        }
        let mut pid = 0u32;
        // SAFETY: получаем PID владельца найденного окна.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
        }
        if is_puptr_process(pid) {
            // SAFETY: PostMessageW потокобезопасно отправляет WM_CLOSE окну настроек.
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }
}

/// Запустить `puptr.exe` в фоне без создания консольного окна.
pub fn spawn_background(exe: &Path, args: &[OsString]) -> Result<()> {
    Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("не удалось запустить в фоне {}", exe.display()))?;
    Ok(())
}

/// Запустить консольную программу (например, `puptr-tui.exe`) в отдельном окне терминала.
pub fn launch_in_terminal(exe: &Path) -> Result<()> {
    // Используем ShellExecuteW вместо Command::spawn: при запуске из puptrw.exe stdio
    // перенаправлены в NUL, и унаследованные handle ломают GetConsoleMode в crossterm/ratatui.
    let op = encode_utf16_nul("open");
    let target = encode_utf16_nul(&exe.to_string_lossy());
    let work_dir = exe.parent().map(|p| encode_utf16_nul(&p.to_string_lossy()));
    let work_dir_ptr = work_dir.as_ref().map_or(null(), |v| v.as_ptr());
    // SAFETY: ShellExecuteW открывает консольный бинарник с новым терминалом и чистыми stdio.
    let res = unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            null(),
            work_dir_ptr,
            SW_SHOWNORMAL,
        )
    };
    if (res as usize) <= 32 {
        bail!(
            "не удалось открыть {} в терминале (код {})",
            exe.display(),
            res as usize
        );
    }
    Ok(())
}

/// Открыть HTTP(S)-ссылку в системном браузере напрямую через Win32 `ShellExecuteW`
/// без запуска `cmd.exe` (исключает шелл-инъекцию через `&`, `|`, `%`, `^`).
pub fn open_url_in_browser(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        bail!("разрешены только http(s)-ссылки");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("ссылка содержит недопустимые управляющие символы");
    }
    let op = encode_utf16_nul("open");
    let target = encode_utf16_nul(trimmed);
    // SAFETY: ShellExecuteW напрямую передаёт URL обработчику схемы без интерпретации cmd.exe.
    let res = unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if (res as usize) <= 32 {
        bail!("не удалось открыть браузер (код {})", res as usize);
    }
    Ok(())
}

/// Открыть файл в штатном редакторе Windows (с откатом на Блокнот для `.toml`).
pub fn open_file_in_editor(path: &Path) -> Result<()> {
    let op = encode_utf16_nul("open");
    let target = encode_utf16_nul(&path.to_string_lossy());
    // SAFETY: ShellExecuteW открывает файл штатным обработчиком Windows; при ошибке <= 32 откатываемся.
    let res = unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if (res as usize) <= 32 {
        Command::new("notepad.exe")
            .arg(path)
            .spawn()
            .with_context(|| format!("не удалось открыть {}", path.display()))?;
    }
    Ok(())
}

/// Собрать команду для автозапуска в реестре.
///
/// Единый `puptr.exe` собран с `windows_subsystem = "windows"`, поэтому запускается
/// напрямую без окна консоли и без отдельного лаунчера `puptrw.exe`.
pub fn build_autostart_command(
    current_exe: &Path,
    hotkey: &str,
    clipboard_hotkey: &str,
    no_auto_insert: bool,
) -> String {
    let mut parts = vec![format!("\"{}\"", current_exe.display())];
    let has_overrides = hotkey != "Alt+X" || clipboard_hotkey != "Ctrl+Alt+C" || no_auto_insert;
    if has_overrides {
        parts.push("desktop".to_string());
    }

    if hotkey != "Alt+X" {
        parts.push("--hotkey".to_string());
        parts.push(hotkey.to_string());
    }
    if clipboard_hotkey != "Ctrl+Alt+C" {
        parts.push("--clipboard-hotkey".to_string());
        parts.push(clipboard_hotkey.to_string());
    }
    if no_auto_insert {
        parts.push("--no-auto-insert".to_string());
    }

    parts.join(" ")
}

/// Найти исполняемый файл GoldenDict / GoldenDict-ng по явному пути, `PATH`
/// или стандартным каталогам установки Windows.
pub fn find_goldendict(configured: &str) -> Option<PathBuf> {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        let explicit = PathBuf::from(trimmed);
        return explicit.is_file().then_some(explicit);
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for bin in ["goldendict-ng.exe", "goldendict.exe", "GoldenDict.exe"] {
                let candidate = dir.join(bin);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    let mut roots: Vec<PathBuf> = Vec::new();
    for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(val) = std::env::var_os(env_key) {
            let base = PathBuf::from(val);
            if env_key == "LOCALAPPDATA" {
                roots.push(base.join("Programs"));
            } else {
                roots.push(base);
            }
        }
    }
    for root in roots {
        for folder in ["GoldenDict-ng", "GoldenDict"] {
            for bin in ["goldendict.exe", "GoldenDict.exe", "goldendict-ng.exe"] {
                let candidate = root.join(folder).join(bin);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// Открыть слово или фразу в установленном GoldenDict / GoldenDict-ng.
pub fn open_in_goldendict(configured: &str, text: &str) -> Result<()> {
    let query = text.trim();
    if query.is_empty() {
        bail!("пустой текст для GoldenDict");
    }
    let Some(exe) = find_goldendict(configured) else {
        bail!("GoldenDict не найден: укажите путь к goldendict.exe в настройках");
    };
    Command::new(&exe)
        .arg(query)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("не удалось запустить {}", exe.display()))?;
    Ok(())
}

/// Открыть каталог в Проводнике Windows (создаёт каталог, если его ещё нет).
pub fn open_folder_in_explorer(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("не удалось создать каталог {}", dir.display()))?;
    let op = encode_utf16_nul("open");
    let target = encode_utf16_nul(&dir.to_string_lossy());
    // SAFETY: ShellExecuteW открывает существующий каталог в Проводнике.
    let res = unsafe {
        ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if (res as usize) <= 32 {
        bail!(
            "не удалось открыть каталог {} (код {})",
            dir.display(),
            res as usize
        );
    }
    Ok(())
}

/// Язык интерфейса Windows текущего пользователя (`ru`, `uk` или `en`).
pub fn system_ui_language() -> &'static str {
    // SAFETY: GetUserDefaultUILanguage возвращает LANGID языка интерфейса пользователя.
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    match lang_id & 0x03FF {
        0x19 => "ru", // LANG_RUSSIAN
        0x22 => "uk", // LANG_UKRAINIAN
        _ => "en",
    }
}

/// Разрешить настройку языка интерфейса (`auto`, `ru`, `en`, `uk`) в конкретный код.
pub fn resolve_ui_language(configured: &str) -> &'static str {
    match configured.trim().to_ascii_lowercase().as_str() {
        "ru" => "ru",
        "en" => "en",
        "uk" | "ua" => "uk",
        _ => system_ui_language(),
    }
}

/// Включена ли светлая тема приложений в Windows 11 (`AppsUseLightTheme == 1`).
pub fn is_system_light_theme() -> bool {
    let subkey = encode_utf16_nul(PERSONALIZE_SUBKEY);
    let value_name = encode_utf16_nul("AppsUseLightTheme");
    let mut hkey: HKEY = null_mut();
    // SAFETY: читаем пользовательский ключ оформления Windows без записи.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if status != ERROR_SUCCESS {
        return false;
    }
    let mut kind = 0u32;
    let mut value = 0u32;
    let mut len = size_of::<u32>() as u32;
    // SAFETY: буфер `value` ровно 4 байта (DWORD).
    let query = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null(),
            &mut kind,
            (&raw mut value).cast::<u8>(),
            &mut len,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    query == ERROR_SUCCESS && kind == REG_DWORD && value != 0
}

/// Проверить, свободно ли сочетание клавиш в системе Windows прямо сейчас.
pub fn probe_hotkey_available(hotkey: &Hotkey) -> bool {
    const PROBE_ID: i32 = 0x5055;
    // SAFETY: пробуем зарегистрировать хоткей без окна (на текущий поток) и сразу снимаем его.
    unsafe {
        let ok = RegisterHotKey(null_mut(), PROBE_ID, hotkey.mods, hotkey.vk);
        if ok != 0 {
            UnregisterHotKey(null_mut(), PROBE_ID);
            true
        } else {
            false
        }
    }
}

/// Прочитать текущую команду автозапуска `puptr` из `HKCU\...\Run`.
fn read_autostart_command() -> Option<String> {
    let subkey = encode_utf16_nul(RUN_SUBKEY);
    let value_name = encode_utf16_nul(RUN_VALUE_NAME);
    let mut hkey: HKEY = null_mut();
    // SAFETY: открываем пользовательскую ветку Run только на чтение.
    let open_status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if open_status != ERROR_SUCCESS {
        return None;
    }

    let mut kind = 0u32;
    let mut bytes_len = 0u32;
    // SAFETY: запрашиваем тип и размер значения без выделения буфера.
    let query_status = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null(),
            &mut kind,
            null_mut(),
            &mut bytes_len,
        )
    };
    if query_status != ERROR_SUCCESS || !(kind == REG_SZ || kind == REG_EXPAND_SZ) || bytes_len <= 2
    {
        unsafe {
            RegCloseKey(hkey);
        }
        return None;
    }

    let word_count = (bytes_len as usize).div_ceil(size_of::<u16>());
    let mut buf = vec![0u16; word_count];
    let mut read_len = bytes_len;
    // SAFETY: читаем строку в выделенный UTF-16 буфер.
    let read_status = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null(),
            &mut kind,
            buf.as_mut_ptr().cast::<u8>(),
            &mut read_len,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    if read_status != ERROR_SUCCESS {
        return None;
    }
    let val = decode_utf16_nul(&buf);
    (!val.trim().is_empty()).then_some(val)
}

fn split_windows_command_exe(command: &str) -> Option<(&str, &str)> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_quote) = trimmed.strip_prefix('"') {
        let end = after_quote.find('"')?;
        Some((&after_quote[..end], &after_quote[end + 1..]))
    } else if let Some(idx) = trimmed.find(char::is_whitespace) {
        Some((&trimmed[..idx], &trimmed[idx..]))
    } else {
        Some((trimmed, ""))
    }
}

/// Переписать старую команду автозапуска с `puptrw.exe` на единый `puptr.exe`, сохраняя аргументы.
pub fn rewrite_legacy_autostart_command(existing: &str, target_exe: &Path) -> Option<String> {
    let (exe_token, tail) = split_windows_command_exe(existing)?;
    let file_name = Path::new(exe_token).file_name().and_then(|n| n.to_str())?;
    if !file_name.eq_ignore_ascii_case("puptrw.exe") {
        return None;
    }
    Some(format!("\"{}\"{tail}", target_exe.display()))
}

/// Мигрировать устаревшую запись автозапуска `HKCU\...\Run\puptr` с `puptrw.exe` на `puptr.exe`.
pub fn migrate_legacy_autostart() -> Result<bool> {
    let Some(existing) = read_autostart_command() else {
        return Ok(false);
    };
    let Some((exe_token, _)) = split_windows_command_exe(&existing) else {
        return Ok(false);
    };
    let is_legacy = Path::new(exe_token)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("puptrw.exe"));
    if !is_legacy {
        return Ok(false);
    }
    let target_exe = Path::new(exe_token)
        .parent()
        .map(|dir| dir.join("puptr.exe"))
        .filter(|candidate| candidate.is_file())
        .map(Ok)
        .unwrap_or_else(std::env::current_exe)?;
    let Some(rewritten) = rewrite_legacy_autostart_command(&existing, &target_exe) else {
        return Ok(false);
    };
    set_autostart(true, &rewritten)?;
    Ok(true)
}

/// Проверить, включён ли автозапуск `puptr` в `HKCU\...\Run`.
pub fn autostart_enabled() -> bool {
    read_autostart_command().is_some()
}

/// Включить или отключить автозапуск `puptr` в `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn set_autostart(enabled: bool, command: &str) -> Result<()> {
    let subkey = encode_utf16_nul(RUN_SUBKEY);
    let value_name = encode_utf16_nul(RUN_VALUE_NAME);
    let mut hkey: HKEY = null_mut();
    // SAFETY: открываем ветку автозапуска текущего пользователя без прав администратора.
    let open_status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if open_status != ERROR_SUCCESS {
        bail!("не удалось открыть раздел автозапуска в реестре (код {open_status})");
    }

    let status = if enabled {
        let wide = encode_utf16_nul(command);
        let bytes = (wide.len() * size_of::<u16>()) as u32;
        // SAFETY: wide NUL-завершена, длина указана в байтах.
        unsafe {
            RegSetValueExW(
                hkey,
                value_name.as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr().cast::<u8>(),
                bytes,
            )
        }
    } else {
        // SAFETY: удаляем только значение `puptr`.
        let status = unsafe { RegDeleteValueW(hkey, value_name.as_ptr()) };
        if status == ERROR_FILE_NOT_FOUND {
            ERROR_SUCCESS
        } else {
            status
        }
    };

    unsafe {
        RegCloseKey(hkey);
    }

    if status != ERROR_SUCCESS {
        bail!("не удалось обновить автозапуск в реестре (код {status})");
    }
    Ok(())
}

/// Пиксельный буфер для прозрачного окна (premultiplied BGRA, top-down).
pub struct LayeredFrame<'a> {
    pub width: u32,
    pub height: u32,
    pub bgra_premultiplied: &'a [u8],
}

/// Состояние для построения контекстного меню в системном трее.
pub struct TrayMenuState<'a> {
    pub header: &'a str,
    pub translate_screen_label: &'a str,
    pub auto_insert: bool,
    pub autostart: bool,
    pub auto_insert_label: &'a str,
    pub autostart_label: &'a str,
    pub settings_label: &'a str,
    pub open_config_label: &'a str,
    pub reload_config_label: &'a str,
    pub quit_label: &'a str,
}

/// Команда, выбранная пользователем в меню системного трея.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    TranslateScreen,
    ToggleAutoInsert,
    ToggleAutostart,
    OpenSettings,
    OpenConfig,
    ReloadConfig,
    Quit,
}

/// Полный набор глобальных хоткеев для Windows desktop-режима.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopHotkeys {
    pub primary: Option<Hotkey>,
    pub clipboard: Option<Hotkey>,
    pub pick_compose: Option<Hotkey>,
    pub pick_read: Option<Hotkey>,
    pub tui: Option<Hotkey>,
    pub ocr: Option<Hotkey>,
}

impl DesktopHotkeys {
    fn as_array(&self) -> [Option<Hotkey>; HOTKEY_COUNT] {
        [
            self.primary.clone(),
            self.clipboard.clone(),
            self.pick_compose.clone(),
            self.pick_read.clone(),
            self.tui.clone(),
            self.ocr.clone(),
        ]
    }
}

/// Клавиши навигации, которые обрабатывает активное облачко (пикер языка или меню).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Escape,
    Backspace,
}

/// События нативного окна облачка и иконки в трее.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayEvent {
    Hotkey,
    ClipboardHotkey,
    PickComposeHotkey,
    PickReadHotkey,
    TuiHotkey,
    OcrHotkey,
    TrayClick { right: bool },
    Click { x: i32, y: i32, right: bool },
    Move { x: i32, y: i32 },
    Wheel { delta: i32 },
    KeyDown(OverlayKey),
    Char(char),
    Deactivated,
    Timer,
    CopiedReset,
    ConfigPoll,
    UserSignal,
    MouseDown { x: i32, y: i32 },
    MouseSelect { x: i32, y: i32, time: u32 },
    MouseMove { x: i32, y: i32, time: u32 },
    MouseDismiss,
}

/// Потокобезопасный сигнал для пробуждения или завершения Win32-цикла.
#[derive(Clone, Copy)]
pub struct WakeHandle {
    hwnd: isize,
}

impl WakeHandle {
    /// Разбудить цикл сообщений из фонового потока (например, после ответа сети).
    pub fn wake(&self) {
        // SAFETY: PostMessageW потокобезопасна; невалидный hwnd система безопасно отклоняет.
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_APP_WAKE, 0, 0);
        }
    }

    /// Корректно закрыть окно и завершить цикл сообщений.
    pub fn quit(&self) {
        // SAFETY: PostMessageW потокобезопасна.
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
        }
    }
}

struct TrayState {
    hicon: HICON,
    owns_icon: bool,
    tooltip: String,
}

struct MouseHookThread {
    thread_id: u32,
    handle: std::thread::JoinHandle<()>,
}

/// Нативное многослойное окно поверх всех окон без захвата фокуса.
pub struct OverlayWindow {
    hwnd: HWND,
    // Отдельное скрытое окно без WS_EX_NOACTIVATE для владения иконкой трея и TrackPopupMenuEx.
    tray_hwnd: HWND,
    registered_hotkeys: RefCell<[Option<Hotkey>; HOTKEY_COUNT]>,
    tray: RefCell<Option<TrayState>>,
    interactive: Cell<bool>,
    prev_foreground: Cell<HWND>,
    esc_registered: Cell<bool>,
    // WH_MOUSE_LL живёт на отдельном лёгком потоке, чтобы блокирующий Ctrl+C (до 700 мс)
    // на UI-потоке никогда не превышал LowLevelHooksTimeout (~300 мс) и Windows не снимала хук.
    mouse_hook_thread: RefCell<Option<MouseHookThread>>,
    selection_watch: Cell<bool>,
    popup_visible: Cell<bool>,
    pending_insert_watch: Cell<bool>,
}

static DPI_ONCE: Once = Once::new();
static CLASS_ONCE: Once = Once::new();
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);
static MOUSE_WATCH_HWND: AtomicIsize = AtomicIsize::new(0);
static MOUSE_SELECTION_WATCH: AtomicBool = AtomicBool::new(false);
static MOUSE_POPUP_VISIBLE: AtomicBool = AtomicBool::new(false);
static MOUSE_PENDING_INSERT: AtomicBool = AtomicBool::new(false);
static MOUSE_BADGE_VISIBLE: AtomicBool = AtomicBool::new(false);
static MOUSE_GESTURE_ARMED: AtomicBool = AtomicBool::new(false);
static MOUSE_LAST_MOVE_MS: AtomicU32 = AtomicU32::new(0);
static MOUSE_DOWN_X: AtomicI32 = AtomicI32::new(0);
static MOUSE_DOWN_Y: AtomicI32 = AtomicI32::new(0);
static MOUSE_DOWN_ACTIVE: AtomicBool = AtomicBool::new(false);
static MOUSE_DOWN_STREAK: AtomicU32 = AtomicU32::new(0);
static MOUSE_CLICK_STREAK: AtomicU32 = AtomicU32::new(0);
static MOUSE_LAST_UP_X: AtomicI32 = AtomicI32::new(0);
static MOUSE_LAST_UP_Y: AtomicI32 = AtomicI32::new(0);
static MOUSE_LAST_UP_MS: AtomicU32 = AtomicU32::new(0);
static MOUSE_DBL_TIME_MS: AtomicU32 = AtomicU32::new(500);
static MOUSE_HOOK_SUPPRESS_DEPTH: AtomicU32 = AtomicU32::new(0);

fn reset_mouse_hook_tracking() {
    MOUSE_LAST_MOVE_MS.store(0, Ordering::Relaxed);
    MOUSE_DOWN_ACTIVE.store(false, Ordering::Relaxed);
    MOUSE_DOWN_STREAK.store(0, Ordering::Relaxed);
    MOUSE_CLICK_STREAK.store(0, Ordering::Relaxed);
}

fn should_handle_mouse_hook_event(target: isize, suppress_depth: u32, flags: u32) -> bool {
    target != 0 && suppress_depth == 0 && (flags & LLMHF_INJECTED) == 0
}

fn is_mouse_hook_event(event: &OverlayEvent) -> bool {
    matches!(
        event,
        OverlayEvent::MouseDown { .. }
            | OverlayEvent::MouseSelect { .. }
            | OverlayEvent::MouseMove { .. }
            | OverlayEvent::MouseDismiss
    )
}

/// RAII-гард подавления глобального хука мыши на время вложенного модального цикла
/// (захват области экрана OCR, контекстное меню трея).
pub struct MouseHookSuppressGuard<'a> {
    window: &'a OverlayWindow,
}

impl Drop for MouseHookSuppressGuard<'_> {
    fn drop(&mut self) {
        self.window.discard_pending_mouse_events();
        reset_mouse_hook_tracking();
        MOUSE_HOOK_SUPPRESS_DEPTH.fetch_sub(1, Ordering::AcqRel);
    }
}
const CLASS_NAME: &[u16] = &[
    b'P' as u16,
    b'u' as u16,
    b'p' as u16,
    b't' as u16,
    b'r' as u16,
    b'O' as u16,
    b'v' as u16,
    b'e' as u16,
    b'r' as u16,
    b'l' as u16,
    b'a' as u16,
    b'y' as u16,
    b'W' as u16,
    b'i' as u16,
    b'n' as u16,
    b'd' as u16,
    b'o' as u16,
    b'w' as u16,
    b'C' as u16,
    b'l' as u16,
    b'a' as u16,
    b's' as u16,
    b's' as u16,
    0,
];
const TRAY_CLASS_NAME: &[u16] = &[
    b'P' as u16,
    b'u' as u16,
    b'p' as u16,
    b't' as u16,
    b'r' as u16,
    b'T' as u16,
    b'r' as u16,
    b'a' as u16,
    b'y' as u16,
    b'W' as u16,
    b'i' as u16,
    b'n' as u16,
    b'd' as u16,
    b'o' as u16,
    b'w' as u16,
    b'C' as u16,
    b'l' as u16,
    b'a' as u16,
    b's' as u16,
    b's' as u16,
    0,
];

fn ensure_dpi_and_class() -> Result<()> {
    DPI_ONCE.call_once(|| {
        // SAFETY: Per-Monitor v2 DPI awareness инициализируется один раз до создания окна.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let msg_name = encode_utf16_nul("TaskbarCreated");
        // SAFETY: регистрируем системное сообщение пересоздания панели задач (рестарт Explorer).
        let msg_id = unsafe { RegisterWindowMessageW(msg_name.as_ptr()) };
        TASKBAR_CREATED_MSG.store(msg_id, Ordering::Relaxed);
    });

    let mut reg_error = None;
    CLASS_ONCE.call_once(|| {
        // SAFETY: регистрируем оба класса окон с валидными wnd_proc и дескриптором текущего модуля.
        unsafe {
            let hinstance = GetModuleHandleW(null());
            let cursor = LoadCursorW(null_mut(), IDC_ARROW);
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: null_mut(),
                hCursor: cursor,
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: CLASS_NAME.as_ptr(),
                hIconSm: null_mut(),
            };
            if RegisterClassExW(&wc) == 0 {
                reg_error = Some(GetLastError());
                return;
            }
            let tray_wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(tray_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: null_mut(),
                hCursor: cursor,
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: TRAY_CLASS_NAME.as_ptr(),
                hIconSm: null_mut(),
            };
            if RegisterClassExW(&tray_wc) == 0 {
                reg_error = Some(GetLastError());
            }
        }
    });
    if let Some(err) = reg_error {
        bail!("не удалось зарегистрировать класс окна Windows (код {err})");
    }
    Ok(())
}

fn write_utf16_fixed<const N: usize>(dst: &mut [u16; N], text: &str) {
    dst.fill(0);
    if N == 0 {
        return;
    }
    for (slot, unit) in dst.iter_mut().take(N - 1).zip(text.encode_utf16()) {
        *slot = unit;
    }
}

/// Пиксель-арт спрайт логотипа `puptr` 32×32 (синхронизирован с `scripts/build-icon.py`).
const APP_ICON_SPRITE_32: [&str; 32] = [
    "................................",
    "................................",
    "................................",
    "................######..........",
    "..............##LWWWWL##........",
    ".............#LWWWWWWWWL#.......",
    "........####.#LWWWWWWWWWWL#.....",
    ".......#LWWW##WWWWWWWWWWWWL#....",
    "......#LWWWWLWWWWWWWWWWWWWW#....",
    ".....#LWWWWWWWWWWWWBWWWWWWWL#...",
    ".....#WWWWWWWWWWWWWBBWWWWWLS##..",
    "...###SLWWWWBBBBBBBBBBWWWWSSLL#.",
    "..#LWWWLWWWWBBBBBBBBBBWWWLWWWWL#",
    ".#LWWWWWWWWWWWWWWWWBBWWWWWWWWWW#",
    ".#WWWWWWWWWWWWWWWWWBWWWWWWWWWWW#",
    "#LWWWWWWWWWWWPWWWWWWWWWWWWWWWWL#",
    "#LWWWWWWWWWWPPWWWWWWWWWWWWWWWWL#",
    "#LLWWWWWWWWPPPPPPPPPPWWWWWWWWLL#",
    "#SLLWWWWWWWPPPPPPPPPPWWWWWWWLLS#",
    "#SLLLWWWLWWWPPWWWWWWWLWWWWLLLLS#",
    ".#SLLLLLLWWWWPWWWWWWLLLLLLLLLS#.",
    ".#SSSLLLLLWWWWWWWWWWLLLSLLLLSS#.",
    "..#SSSSSSLLLLLLLLLLLLLLSSSSSS#..",
    "...##SSSLLLLLLLLLLLLLLSSSSS##...",
    ".....###LLLSSSSSSSSSSS#####.....",
    ".......#LLL##SSSSSSSS#..........",
    ".......#LL#..########...........",
    "......#LL#......................",
    "......#L#.......................",
    "......##........................",
    "................................",
    "................................",
];

/// Отрендерить пиксель-арт иконку `puptr` в буфер RGBA размером `(32 * scale) × (32 * scale)`
/// ближайшим соседом (без размытия пиксельной сетки).
pub fn app_icon_rgba(scale: usize) -> Vec<u8> {
    let scale = scale.max(1);
    let dim = 32 * scale;
    let mut rgba = vec![0u8; dim * dim * 4];
    for (sy, row) in APP_ICON_SPRITE_32.iter().enumerate() {
        for (sx, ch) in row.bytes().enumerate() {
            let color = match ch {
                b'#' => [31, 36, 54, 255],
                b'W' => [255, 255, 255, 255],
                b'L' => [210, 235, 255, 255],
                b'S' => [145, 200, 254, 255],
                b'B' => [2, 119, 212, 255],
                b'P' => [255, 95, 169, 255],
                _ => continue,
            };
            for dy in 0..scale {
                let y = sy * scale + dy;
                for dx in 0..scale {
                    let x = sx * scale + dx;
                    let idx = (y * dim + x) * 4;
                    rgba[idx..idx + 4].copy_from_slice(&color);
                }
            }
        }
    }
    rgba
}

fn create_tray_icon() -> Option<HICON> {
    const SIZE_PX: usize = 32;
    let mut bgra = app_icon_rgba(1);
    // Win32 DIB ожидает порядок каналов BGRA.
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }

    // SAFETY: создаём цветной DIB 32x32 и маску, передаём в CreateIconIndirect и чистим HBITMAP.
    unsafe {
        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return None;
        }
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIZE_PX as i32,
            biHeight: -(SIZE_PX as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits: *mut c_void = null_mut();
        let color_bmp: HBITMAP =
            CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        ReleaseDC(null_mut(), screen_dc);
        if color_bmp.is_null() || bits.is_null() {
            if !color_bmp.is_null() {
                DeleteObject(color_bmp);
            }
            return None;
        }
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len());

        let mask_bmp: HBITMAP = CreateBitmap(SIZE_PX as i32, SIZE_PX as i32, 1, 1, null());
        if mask_bmp.is_null() {
            DeleteObject(color_bmp);
            return None;
        }
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let hicon = CreateIconIndirect(&icon_info);
        DeleteObject(mask_bmp);
        DeleteObject(color_bmp);
        (!hicon.is_null()).then_some(hicon)
    }
}

impl OverlayWindow {
    /// Создать скрытое окно облачка и зарегистрировать глобальные хоткеи (строгий режим для тестов).
    pub fn new(primary: Option<&Hotkey>, clipboard: Option<&Hotkey>) -> Result<Self> {
        let hotkeys = DesktopHotkeys {
            primary: primary.cloned(),
            clipboard: clipboard.cloned(),
            ..Default::default()
        };
        let (window, warnings) = Self::with_hotkeys_inner(&hotkeys, true)?;
        if let Some(first) = warnings.into_iter().next() {
            bail!("{first}");
        }
        Ok(window)
    }

    /// Создать скрытое окно облачка и зарегистрировать до 5 глобальных хоткеев.
    ///
    /// Основной хоткей (`primary`) обязателен; занятость дополнительных комбинаций
    /// другим приложением возвращается списком предупреждений без срыва запуска.
    pub fn with_hotkeys(hotkeys: &DesktopHotkeys) -> Result<(Self, Vec<String>)> {
        Self::with_hotkeys_inner(hotkeys, false)
    }

    fn with_hotkeys_inner(
        hotkeys: &DesktopHotkeys,
        strict_secondary: bool,
    ) -> Result<(Self, Vec<String>)> {
        ensure_dpi_and_class()?;

        let title = encode_utf16_nul("puptr");
        // SAFETY: создаём скрытое WS_POPUP окно облачка без активации и скрытое активируемое
        // окно для иконки трея и контекстного меню.
        let (hwnd, tray_hwnd) = unsafe {
            let hinstance = GetModuleHandleW(null());
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS_NAME.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                hinstance,
                null_mut(),
            );
            if hwnd.is_null() {
                let err = GetLastError();
                bail!("не удалось создать окно облачка (код {err})");
            }
            let tray_hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                TRAY_CLASS_NAME.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinstance,
                null_mut(),
            );
            if tray_hwnd.is_null() {
                let err = GetLastError();
                DestroyWindow(hwnd);
                bail!("не удалось создать служебное окно трея (код {err})");
            }
            (hwnd, tray_hwnd)
        };

        let window = Self {
            hwnd,
            tray_hwnd,
            registered_hotkeys: RefCell::new([const { None }; HOTKEY_COUNT]),
            tray: RefCell::new(None),
            interactive: Cell::new(false),
            prev_foreground: Cell::new(null_mut()),
            esc_registered: Cell::new(false),
            mouse_hook_thread: RefCell::new(None),
            selection_watch: Cell::new(false),
            popup_visible: Cell::new(false),
            pending_insert_watch: Cell::new(false),
        };

        let mut warnings = Vec::new();
        let desired = hotkeys.as_array();
        let mut slots = [const { None }; HOTKEY_COUNT];
        for (idx, maybe_hotkey) in desired.into_iter().enumerate() {
            let Some(hotkey) = maybe_hotkey else {
                continue;
            };
            // SAFETY: регистрируем глобальный хоткей с ID = idx + 1 на созданное окно.
            let ok = unsafe { RegisterHotKey(hwnd, (idx + 1) as i32, hotkey.mods, hotkey.vk) };
            if ok != 0 {
                slots[idx] = Some(hotkey);
            } else {
                let err = unsafe { GetLastError() };
                let msg = format!(
                    "не удалось зарегистрировать хоткей {}: возможно, комбинация уже занята \
                     другим приложением (код {err})",
                    hotkey.display
                );
                if idx == 0 || strict_secondary {
                    *window.registered_hotkeys.borrow_mut() = slots;
                    bail!("{msg}");
                }
                warnings.push(msg);
            }
        }
        *window.registered_hotkeys.borrow_mut() = slots;
        Ok((window, warnings))
    }

    pub fn wake_handle(&self) -> WakeHandle {
        WakeHandle {
            hwnd: self.hwnd as isize,
        }
    }

    /// Добавить иконку `puptr` в область уведомлений Windows (системный трей).
    pub fn enable_tray(&self, tooltip: &str) -> Result<()> {
        let (hicon, owns_icon) = match create_tray_icon() {
            Some(icon) => (icon, true),
            // SAFETY: запасная стандартная системная иконка, её не нужно уничтожать через DestroyIcon.
            None => (unsafe { LoadIconW(null_mut(), IDI_APPLICATION) }, false),
        };

        // SAFETY: инициализируем структуру NOTIFYICONDATAW валидным tray_hwnd и иконкой.
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.tray_hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        nid.hIcon = hicon;
        write_utf16_fixed(&mut nid.szTip, tooltip);

        // SAFETY: регистрируем иконку в трее.
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        if added == 0 {
            if owns_icon && !hicon.is_null() {
                unsafe {
                    DestroyIcon(hicon);
                }
            }
            bail!("не удалось добавить иконку в системный трей");
        }

        *self.tray.borrow_mut() = Some(TrayState {
            hicon,
            owns_icon,
            tooltip: tooltip.to_string(),
        });
        Ok(())
    }

    /// Обновить всплывающую подсказку иконки в трее.
    pub fn set_tray_tooltip(&self, tooltip: &str) {
        let mut tray = self.tray.borrow_mut();
        let Some(state) = tray.as_mut() else {
            return;
        };
        state.tooltip = tooltip.to_string();

        // SAFETY: обновляем только подсказку уже созданной иконки трея.
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.tray_hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_TIP;
        write_utf16_fixed(&mut nid.szTip, tooltip);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn readd_tray_icon(&self) {
        let tray = self.tray.borrow();
        let Some(state) = tray.as_ref() else {
            return;
        };
        // SAFETY: после перезапуска Explorer повторно регистрируем сохранённую иконку трея.
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.tray_hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        nid.hIcon = state.hicon;
        write_utf16_fixed(&mut nid.szTip, &state.tooltip);
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }

    /// Показать контекстное меню системного трея у курсора и вернуть выбранное действие.
    pub fn show_tray_menu(&self, state: &TrayMenuState<'_>) -> Option<TrayAction> {
        let _suppress = self.suppress_mouse_hook();
        // SAFETY: создаём HMENU, отслеживаем выбор на активируемом tray_hwnd и уничтожаем меню.
        unsafe {
            let menu = build_tray_menu(state);
            if menu.is_null() {
                return None;
            }

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            // SetForegroundWindow + WM_NULL — обязательный паттерн Win32 на активируемом окне,
            // иначе меню не закрывается при клике мимо или не получает фокус.
            SetForegroundWindow(self.tray_hwnd);
            let cmd = TrackPopupMenuEx(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
                pt.x,
                pt.y,
                self.tray_hwnd,
                null(),
            ) as u32;
            PostMessageW(self.tray_hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);

            match cmd {
                MENU_CMD_TRANSLATE_SCREEN => Some(TrayAction::TranslateScreen),
                MENU_CMD_AUTO_INSERT => Some(TrayAction::ToggleAutoInsert),
                MENU_CMD_AUTOSTART => Some(TrayAction::ToggleAutostart),
                MENU_CMD_OPEN_SETTINGS => Some(TrayAction::OpenSettings),
                MENU_CMD_OPEN_CONFIG => Some(TrayAction::OpenConfig),
                MENU_CMD_RELOAD_CONFIG => Some(TrayAction::ReloadConfig),
                MENU_CMD_QUIT => Some(TrayAction::Quit),
                _ => None,
            }
        }
    }

    /// Обновить пиксели окна через `UpdateLayeredWindow` и показать его без захвата фокуса.
    pub fn show_frame(&self, x: i32, y: i32, frame: LayeredFrame<'_>) -> Result<()> {
        if frame.width == 0 || frame.height == 0 {
            bail!("пустой кадр для окна облачка");
        }
        let expected = (frame.width as usize)
            .checked_mul(frame.height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .context("слишком большой кадр для окна")?;
        if frame.bgra_premultiplied.len() != expected {
            bail!(
                "неверный размер буфера кадра: ожидалось {expected} байт, получено {}",
                frame.bgra_premultiplied.len()
            );
        }

        // SAFETY: создаём временный 32-битный top-down DIB, копируем BGRA-пиксели и отдаём в UpdateLayeredWindow.
        unsafe {
            let screen_dc = GetDC(null_mut());
            if screen_dc.is_null() {
                bail!("не удалось получить DC экрана");
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                ReleaseDC(null_mut(), screen_dc);
                bail!("не удалось создать совместимый DC");
            }

            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: frame.width as i32,
                // Отрицательная высота задаёт top-down порядок строк, как в tiny-skia.
                biHeight: -(frame.height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };

            let mut bits: *mut c_void = null_mut();
            let hbmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if hbmp.is_null() || bits.is_null() {
                if !hbmp.is_null() {
                    DeleteObject(hbmp);
                }
                DeleteDC(mem_dc);
                ReleaseDC(null_mut(), screen_dc);
                bail!("не удалось создать DIBSection для облачка");
            }

            std::ptr::copy_nonoverlapping(
                frame.bgra_premultiplied.as_ptr(),
                bits.cast::<u8>(),
                expected,
            );

            let old_bmp = SelectObject(mem_dc, hbmp);
            let dst = POINT { x, y };
            let size = SIZE {
                cx: frame.width as i32,
                cy: frame.height as i32,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };

            let updated = UpdateLayeredWindow(
                self.hwnd, screen_dc, &dst, &size, mem_dc, &src, 0, &blend, ULW_ALPHA,
            );
            let err = if updated == 0 { GetLastError() } else { 0 };

            SelectObject(mem_dc, old_bmp);
            DeleteObject(hbmp);
            DeleteDC(mem_dc);
            ReleaseDC(null_mut(), screen_dc);

            if updated == 0 {
                bail!("UpdateLayeredWindow завершился с ошибкой (код {err})");
            }

            if self.interactive.get() {
                ShowWindow(self.hwnd, SW_SHOW);
                SetForegroundWindow(self.hwnd);
            } else {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    frame.width as i32,
                    frame.height as i32,
                    SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE | SWP_SHOWWINDOW,
                );
                self.register_esc_hotkey();
            }
        }
        self.popup_visible.set(true);
        self.sync_mouse_hook();
        Ok(())
    }

    fn register_esc_hotkey(&self) {
        if self.esc_registered.get()
            || self.interactive.get()
            || MOUSE_BADGE_VISIBLE.load(Ordering::Relaxed)
        {
            return;
        }
        // SAFETY: временный Esc-хоткей регистрируется только пока облачко видимо, без хуков.
        if unsafe { RegisterHotKey(self.hwnd, ESC_HOTKEY_ID, MOD_NOREPEAT, VK_ESCAPE as u32) } != 0
        {
            self.esc_registered.set(true);
        }
    }

    fn unregister_esc_hotkey(&self) {
        if self.esc_registered.replace(false) {
            // SAFETY: снимаем ранее зарегистрированный временный Esc-хоткей.
            unsafe {
                UnregisterHotKey(self.hwnd, ESC_HOTKEY_ID);
            }
        }
    }

    /// Переключить режим интерактивного ввода с клавиатуры (для выбора языка).
    ///
    /// При включении запоминаем прошлое активное окно и временно снимаем `WS_EX_NOACTIVATE`,
    /// чтобы стрелки, буквы, `Enter`, `Esc` и клик мимо работали штатно без глобальных хуков.
    pub fn set_interactive(&self, interactive: bool) {
        if self.interactive.get() == interactive {
            return;
        }
        self.interactive.set(interactive);
        // SAFETY: меняем расширенный стиль собственного окна и управляем фокусом.
        unsafe {
            let mut ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            if interactive {
                self.unregister_esc_hotkey();
                let fg = GetForegroundWindow();
                if !fg.is_null() && fg != self.hwnd && fg != self.tray_hwnd {
                    self.prev_foreground.set(fg);
                }
                ex &= !(WS_EX_NOACTIVATE as isize);
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex);
                if IsWindowVisible(self.hwnd) != 0 {
                    ShowWindow(self.hwnd, SW_SHOW);
                    SetForegroundWindow(self.hwnd);
                }
            } else {
                ex |= WS_EX_NOACTIVATE as isize;
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex);
                let prev = self.prev_foreground.replace(null_mut());
                if !prev.is_null() && IsWindow(prev) != 0 && GetForegroundWindow() == self.hwnd {
                    SetForegroundWindow(prev);
                }
            }
        }
    }

    /// Скрыть окно, не разрушая его (хоткей продолжает работать).
    pub fn hide(&self) {
        self.unregister_esc_hotkey();
        self.popup_visible.set(false);
        MOUSE_BADGE_VISIBLE.store(false, Ordering::Relaxed);
        self.sync_mouse_hook();
        self.kill_copied_timer();
        self.set_interactive(false);
        // SAFETY: hwnd принадлежит этому окну.
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    pub fn set_copied_timer(&self, ms: u32) {
        // SAFETY: таймер сброса индикатора «Скопировано ✓».
        unsafe {
            SetTimer(self.hwnd, COPIED_TIMER_ID, ms.max(100), None);
        }
    }

    pub fn kill_copied_timer(&self) {
        // SAFETY: KillTimer безопасен, даже если таймер не активен.
        unsafe {
            KillTimer(self.hwnd, COPIED_TIMER_ID);
        }
    }

    pub fn is_visible(&self) -> bool {
        // SAFETY: hwnd принадлежит этому окну.
        unsafe { IsWindowVisible(self.hwnd) != 0 }
    }

    pub fn is_foreground(&self) -> bool {
        // SAFETY: GetForegroundWindow возвращает активное окно системы.
        unsafe { GetForegroundWindow() == self.hwnd }
    }

    pub fn set_timer(&self, ms: u32) {
        // SAFETY: SetTimer с тем же TIMER_ID заменяет предыдущий таймер.
        unsafe {
            SetTimer(self.hwnd, TIMER_ID, ms.max(1), None);
        }
    }

    pub fn kill_timer(&self) {
        // SAFETY: KillTimer безопасен, даже если таймер уже снят.
        unsafe {
            KillTimer(self.hwnd, TIMER_ID);
        }
    }

    pub fn set_config_poll_timer(&self, ms: u32) {
        // SAFETY: SetTimer с тем же CONFIG_TIMER_ID запускает периодический опрос конфига.
        unsafe {
            SetTimer(self.hwnd, CONFIG_TIMER_ID, ms.max(100), None);
        }
    }

    /// Включить или выключить лёгкий низкоуровневый хук мыши для значка при выделении.
    ///
    /// Когда настройка выключена и облачко скрыто, хук не устанавливается вовсе.
    pub fn set_selection_watch(&self, enabled: bool) {
        self.selection_watch.set(enabled);
        self.sync_mouse_hook();
    }

    /// Временно подавить обработку событий `WH_MOUSE_LL` и очистить накопившиеся
    /// события мыши при выходе из модального цикла (`capture_screen_region`, меню трея).
    pub fn suppress_mouse_hook(&self) -> MouseHookSuppressGuard<'_> {
        MOUSE_HOOK_SUPPRESS_DEPTH.fetch_add(1, Ordering::AcqRel);
        reset_mouse_hook_tracking();
        MouseHookSuppressGuard { window: self }
    }

    /// Удалить устаревшие сообщения хука мыши из очереди потока и `EventQueue`.
    pub fn discard_pending_mouse_events(&self) {
        // SAFETY: PeekMessageW читает только сообщения диапазона WM_APP_MOUSE_DOWN..=WM_APP_MOUSE_MOVE
        // собственного окна; WM_APP_WAKE и WM_APP_TRAY не затрагиваются.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(
                &mut msg,
                self.hwnd,
                WM_APP_MOUSE_DOWN,
                WM_APP_MOUSE_MOVE,
                PM_REMOVE,
            ) != 0
            {}
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA);
            if ptr != 0 {
                let queue = &*(ptr as *const EventQueue);
                if let Ok(mut events) = queue.events.try_borrow_mut() {
                    events.retain(|ev| !is_mouse_hook_event(ev));
                }
            }
        }
    }

    /// Включить или выключить отслеживание кликов мыши на время ожидания автовставки.
    pub fn set_pending_insert_watch(&self, active: bool) {
        self.pending_insert_watch.set(active);
        self.sync_mouse_hook();
    }

    fn sync_mouse_hook(&self) {
        let selection = self.selection_watch.get();
        let visible = self.popup_visible.get();
        let pending_insert = self.pending_insert_watch.get();
        MOUSE_SELECTION_WATCH.store(selection, Ordering::Relaxed);
        MOUSE_POPUP_VISIBLE.store(visible, Ordering::Relaxed);
        MOUSE_PENDING_INSERT.store(pending_insert, Ordering::Relaxed);
        if selection || visible || pending_insert {
            if self.mouse_hook_thread.borrow().is_some() {
                return;
            }
            // SAFETY: GetDoubleClickTime потокобезопасен; хук устанавливается в выделенном потоке
            // с собственным циклом GetMessageW.
            unsafe {
                let dbl = GetDoubleClickTime();
                MOUSE_DBL_TIME_MS.store(if dbl == 0 { 500 } else { dbl }, Ordering::Relaxed);
            }
            MOUSE_WATCH_HWND.store(self.hwnd as isize, Ordering::Release);
            let (tx, rx) = std::sync::mpsc::sync_channel::<Result<u32, u32>>(1);
            let spawn_res = std::thread::Builder::new()
                .name("puptr-mouse-hook".into())
                .spawn(move || {
                    // SAFETY: PeekMessageW гарантирует создание очереди сообщений потока до
                    // PostThreadMessageW(WM_QUIT), SetWindowsHookExW(WH_MOUSE_LL) обслуживается
                    // локальным GetMessageW этого же потока и снимается до его выхода.
                    unsafe {
                        let mut msg: MSG = std::mem::zeroed();
                        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                        let tid = GetCurrentThreadId();
                        let hook =
                            SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_ll_proc), null_mut(), 0);
                        if hook.is_null() {
                            let _ = tx.send(Err(GetLastError()));
                            return;
                        }
                        let _ = tx.send(Ok(tid));
                        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {}
                        UnhookWindowsHookEx(hook);
                    }
                });
            match spawn_res {
                Ok(handle) => match rx.recv() {
                    Ok(Ok(thread_id)) => {
                        *self.mouse_hook_thread.borrow_mut() =
                            Some(MouseHookThread { thread_id, handle });
                    }
                    _ => {
                        MOUSE_WATCH_HWND.store(0, Ordering::Release);
                        let _ = handle.join();
                    }
                },
                Err(_) => {
                    MOUSE_WATCH_HWND.store(0, Ordering::Release);
                }
            }
        } else if let Some(hook_thread) = self.mouse_hook_thread.borrow_mut().take() {
            MOUSE_WATCH_HWND.store(0, Ordering::Release);
            MOUSE_SELECTION_WATCH.store(false, Ordering::Relaxed);
            MOUSE_POPUP_VISIBLE.store(false, Ordering::Relaxed);
            MOUSE_PENDING_INSERT.store(false, Ordering::Relaxed);
            MOUSE_BADGE_VISIBLE.store(false, Ordering::Relaxed);
            MOUSE_GESTURE_ARMED.store(false, Ordering::Relaxed);
            reset_mouse_hook_tracking();
            // SAFETY: отправляем WM_QUIT собственному потоку хука и дожидаемся UnhookWindowsHookEx.
            unsafe {
                PostThreadMessageW(hook_thread.thread_id, WM_QUIT, 0, 0);
            }
            let _ = hook_thread.handle.join();
        }
    }

    /// Включить пересылку `WM_MOUSEMOVE` для распознавания кругового жеста,
    /// начиная отсчёт интервала от момента отпускания кнопки мыши.
    pub fn arm_gesture(&self, start_time: u32) {
        MOUSE_LAST_MOVE_MS.store(start_time, Ordering::Relaxed);
        MOUSE_GESTURE_ARMED.store(true, Ordering::Release);
    }

    /// Включить или выключить пересылку `WM_MOUSEMOVE` для распознавания кругового жеста.
    pub fn set_gesture_armed(&self, armed: bool) {
        MOUSE_GESTURE_ARMED.store(armed, Ordering::Release);
    }

    /// Сообщить хуку мыши, показан ли сейчас плавающий значок-облачко (чтобы
    /// лишний раз не слать события прокрутки/правого клика, когда значка нет).
    pub fn set_badge_visible(&self, visible: bool) {
        MOUSE_BADGE_VISIBLE.store(visible, Ordering::Relaxed);
        if visible {
            // Пока показан только плавающий значок, глобальный Esc не должен перехватываться у других приложений.
            self.unregister_esc_hotkey();
        }
    }

    /// Проверить, попадает ли экранная точка (x, y) внутрь видимого окна облачка.
    pub fn contains_screen_point(&self, x: i32, y: i32) -> bool {
        // SAFETY: проверяем видимость и прямоугольник собственного окна.
        unsafe {
            if IsWindowVisible(self.hwnd) == 0 {
                return false;
            }
            let mut rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetWindowRect(self.hwnd, &mut rect) == 0 {
                return false;
            }
            x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
        }
    }

    /// Перерегистрировать глобальные хоткеи при изменении `config.toml` на лету.
    pub fn update_hotkeys(&self, hotkeys: &DesktopHotkeys) -> Result<Vec<String>> {
        let desired = hotkeys.as_array();
        let prev = self.registered_hotkeys.borrow().clone();

        fn same_hotkey(a: &Option<Hotkey>, b: &Option<Hotkey>) -> bool {
            match (a, b) {
                (Some(x), Some(y)) => x.mods == y.mods && x.vk == y.vk,
                (None, None) => true,
                _ => false,
            }
        }

        let mut changed = [false; HOTKEY_COUNT];
        for idx in 0..HOTKEY_COUNT {
            changed[idx] = !same_hotkey(&prev[idx], &desired[idx]);
        }
        if !changed.iter().any(|&c| c) {
            return Ok(Vec::new());
        }

        let mut slots = prev.clone();
        // Сначала снимаем все изменившиеся слоты, чтобы обмен комбинациями между
        // действиями не конфликтовал сам с собой.
        // SAFETY: снимаем только реально зарегистрированные ранее хоткеи.
        unsafe {
            for idx in 0..HOTKEY_COUNT {
                if changed[idx] && slots[idx].take().is_some() {
                    UnregisterHotKey(self.hwnd, (idx + 1) as i32);
                }
            }
        }

        let mut warnings = Vec::new();
        for idx in 0..HOTKEY_COUNT {
            if !changed[idx] {
                continue;
            }
            let Some(hotkey) = &desired[idx] else {
                continue;
            };
            // SAFETY: регистрируем новый глобальный хоткей с ID = idx + 1.
            let ok = unsafe { RegisterHotKey(self.hwnd, (idx + 1) as i32, hotkey.mods, hotkey.vk) };
            if ok != 0 {
                slots[idx] = Some(hotkey.clone());
            } else {
                let err = unsafe { GetLastError() };
                if idx == 0 {
                    // Откатываем все изменившиеся слоты при провале основного хоткея.
                    // SAFETY: снимаем частично обновлённые слоты и восстанавливаем прежние.
                    unsafe {
                        for j in 0..HOTKEY_COUNT {
                            if changed[j] {
                                if slots[j].take().is_some() {
                                    UnregisterHotKey(self.hwnd, (j + 1) as i32);
                                }
                                if let Some(old) = &prev[j] {
                                    if RegisterHotKey(self.hwnd, (j + 1) as i32, old.mods, old.vk)
                                        != 0
                                    {
                                        slots[j] = Some(old.clone());
                                    }
                                }
                            }
                        }
                    }
                    *self.registered_hotkeys.borrow_mut() = slots;
                    bail!(
                        "не удалось зарегистрировать хоткей {} (код {err})",
                        hotkey.display
                    );
                }
                if let Some(old) = &prev[idx] {
                    // SAFETY: возвращаем прежний дополнительный хоткей, если новый занят.
                    unsafe {
                        if RegisterHotKey(self.hwnd, (idx + 1) as i32, old.mods, old.vk) != 0 {
                            slots[idx] = Some(old.clone());
                        }
                    }
                }
                warnings.push(format!(
                    "не удалось зарегистрировать хоткей {} (код {err})",
                    hotkey.display
                ));
            }
        }

        *self.registered_hotkeys.borrow_mut() = slots;
        Ok(warnings)
    }

    /// Запустить цикл сообщений окна до его закрытия.
    pub fn run<F>(self, mut handler: F)
    where
        F: FnMut(&OverlayWindow, OverlayEvent),
    {
        let mut queue = EventQueue {
            events: RefCell::new(VecDeque::new()),
            taskbar_recreated: Cell::new(false),
        };

        struct UserDataGuard {
            hwnd: HWND,
            tray_hwnd: HWND,
        }

        impl Drop for UserDataGuard {
            fn drop(&mut self) {
                // SAFETY: обнуляем GWLP_USERDATA до уничтожения локального EventQueue (в том числе при panic).
                unsafe {
                    if IsWindow(self.hwnd) != 0 {
                        SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                    }
                    if IsWindow(self.tray_hwnd) != 0 {
                        SetWindowLongPtrW(self.tray_hwnd, GWLP_USERDATA, 0);
                    }
                }
            }
        }

        // SAFETY: очередь EventQueue валидна на весь блокирующий GetMessageW-цикл;
        // wnd_proc и tray_wnd_proc только складывают события в очередь и будят GetMessageW,
        // не вызывая handler реентерабельно даже во время вложенного цикла TrackPopupMenuEx.
        unsafe {
            let queue_ptr = (&raw mut queue) as isize;
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, queue_ptr);
            SetWindowLongPtrW(self.tray_hwnd, GWLP_USERDATA, queue_ptr);
            let _user_data_guard = UserDataGuard {
                hwnd: self.hwnd,
                tray_hwnd: self.tray_hwnd,
            };
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
                loop {
                    if queue.taskbar_recreated.replace(false) {
                        self.readd_tray_icon();
                    }
                    let next = queue.events.borrow_mut().pop_front();
                    let Some(event) = next else {
                        break;
                    };
                    handler(&self, event);
                }
            }
        }
    }
}

unsafe fn build_tray_menu(state: &TrayMenuState<'_>) -> HMENU {
    // SAFETY: CreatePopupMenu и AppendMenuW работают с валидными UTF-16 NUL-строками.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return null_mut();
        }

        let header = encode_utf16_nul(state.header);
        let translate_screen = encode_utf16_nul(state.translate_screen_label);
        let auto_insert = encode_utf16_nul(state.auto_insert_label);
        let autostart = encode_utf16_nul(state.autostart_label);
        let open_settings = encode_utf16_nul(state.settings_label);
        let open_cfg = encode_utf16_nul(state.open_config_label);
        let reload_cfg = encode_utf16_nul(state.reload_config_label);
        let quit = encode_utf16_nul(state.quit_label);

        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, header.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_CMD_TRANSLATE_SCREEN as usize,
            translate_screen.as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(
            menu,
            MF_STRING
                | if state.auto_insert {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                },
            MENU_CMD_AUTO_INSERT as usize,
            auto_insert.as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING
                | if state.autostart {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                },
            MENU_CMD_AUTOSTART as usize,
            autostart.as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_CMD_OPEN_SETTINGS as usize,
            open_settings.as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_CMD_OPEN_CONFIG as usize,
            open_cfg.as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING,
            MENU_CMD_RELOAD_CONFIG as usize,
            reload_cfg.as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, MENU_CMD_QUIT as usize, quit.as_ptr());
        menu
    }
}

struct EventQueue {
    events: RefCell<VecDeque<OverlayEvent>>,
    taskbar_recreated: Cell<bool>,
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        self.selection_watch.set(false);
        self.popup_visible.set(false);
        self.pending_insert_watch.set(false);
        self.sync_mouse_hook();
        if let Some(state) = self.tray.borrow_mut().take() {
            // SAFETY: убираем иконку из области уведомлений до уничтожения tray_hwnd.
            unsafe {
                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = self.tray_hwnd;
                nid.uID = TRAY_ICON_ID;
                Shell_NotifyIconW(NIM_DELETE, &nid);
                if state.owns_icon && !state.hicon.is_null() {
                    DestroyIcon(state.hicon);
                }
            }
        }
        // SAFETY: освобождаем ресурсы обоих окон только если они ещё существуют.
        unsafe {
            for (idx, slot) in self.registered_hotkeys.borrow_mut().iter_mut().enumerate() {
                if slot.take().is_some() {
                    UnregisterHotKey(self.hwnd, (idx + 1) as i32);
                }
            }
            if IsWindow(self.tray_hwnd) != 0 {
                SetWindowLongPtrW(self.tray_hwnd, GWLP_USERDATA, 0);
                DestroyWindow(self.tray_hwnd);
            }
            if IsWindow(self.hwnd) != 0 {
                if self.esc_registered.replace(false) {
                    UnregisterHotKey(self.hwnd, ESC_HOTKEY_ID);
                }
                KillTimer(self.hwnd, TIMER_ID);
                KillTimer(self.hwnd, CONFIG_TIMER_ID);
                KillTimer(self.hwnd, COPIED_TIMER_ID);
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if taskbar_msg != 0 && msg == taskbar_msg {
        // SAFETY: доставляемые без очереди sent-сообщения не будящие GetMessageW
        // должны явно разбудить цикл через WM_NULL.
        unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
            if ptr != 0 {
                let queue = &*(ptr as *const EventQueue);
                queue.taskbar_recreated.set(true);
                PostMessageW(hwnd, WM_NULL, 0, 0);
            }
        }
        return 0;
    }

    match msg {
        WM_DESTROY => {
            // SAFETY: сбрасываем указатель пользователя (PostQuitMessage вызывается только основным hwnd).
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            0
        }
        WM_APP_TRAY => {
            let mouse_msg = (lparam as u32) & 0xFFFF;
            let event = match mouse_msg {
                WM_LBUTTONUP => Some(OverlayEvent::TrayClick { right: false }),
                WM_RBUTTONUP | WM_CONTEXTMENU => Some(OverlayEvent::TrayClick { right: true }),
                _ => None,
            };
            if let Some(event) = event {
                // SAFETY: Explorer шлёт WM_APP_TRAY через SendNotifyMessageW, не возвращая GetMessageW;
                // ставим событие в очередь (схлопывая подряд идущие WM_RBUTTONUP+WM_CONTEXTMENU)
                // и будим GetMessageW через WM_NULL.
                unsafe {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                    if ptr != 0 {
                        let queue = &*(ptr as *const EventQueue);
                        let mut events = queue.events.borrow_mut();
                        if !matches!(events.back(), Some(OverlayEvent::TrayClick { .. })) {
                            events.push_back(event);
                            PostMessageW(hwnd, WM_NULL, 0, 0);
                        }
                    }
                }
            }
            0
        }
        // SAFETY: стандартная обработка всех остальных сообщений окна трея.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => {
            // В интерактивном режиме (пикер языка) разрешаем активацию окна кликом.
            // SAFETY: читаем расширенный стиль собственного окна.
            let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
            if (ex & WS_EX_NOACTIVATE as isize) == 0 {
                MA_ACTIVATE as isize
            } else {
                MA_NOACTIVATE as isize
            }
        }
        WM_NCHITTEST => HTCLIENT as isize,
        WM_CLOSE => {
            // SAFETY: закрытие окна запускает WM_DESTROY → PostQuitMessage(0).
            unsafe {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            // SAFETY: завершаем GetMessageW-цикл и сбрасываем указатель пользователя.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
            }
            0
        }
        WM_ACTIVATE => {
            if (wparam as u32 & 0xFFFF) == WA_INACTIVE {
                // SAFETY: при потере фокуса в интерактивном режиме сообщаем обработчику.
                let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
                if (ex & WS_EX_NOACTIVATE as isize) == 0 {
                    unsafe {
                        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                        if ptr != 0 {
                            let queue = &*(ptr as *const EventQueue);
                            let mut events = queue.events.borrow_mut();
                            let was_empty = events.is_empty();
                            events.push_back(OverlayEvent::Deactivated);
                            if was_empty {
                                PostMessageW(hwnd, WM_NULL, 0, 0);
                            }
                        }
                    }
                }
            }
            0
        }
        WM_KEYDOWN => {
            let key = match wparam as u16 {
                VK_UP => Some(OverlayKey::Up),
                VK_DOWN => Some(OverlayKey::Down),
                VK_PRIOR => Some(OverlayKey::PageUp),
                VK_NEXT => Some(OverlayKey::PageDown),
                VK_HOME => Some(OverlayKey::Home),
                VK_END => Some(OverlayKey::End),
                VK_RETURN => Some(OverlayKey::Enter),
                VK_ESCAPE => Some(OverlayKey::Escape),
                VK_BACK => Some(OverlayKey::Backspace),
                _ => None,
            };
            if let Some(key) = key {
                // SAFETY: GWLP_USERDATA хранит *const EventQueue, валидный внутри OverlayWindow::run.
                unsafe {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                    if ptr != 0 {
                        let queue = &*(ptr as *const EventQueue);
                        let mut events = queue.events.borrow_mut();
                        let was_empty = events.is_empty();
                        events.push_back(OverlayEvent::KeyDown(key));
                        if was_empty {
                            PostMessageW(hwnd, WM_NULL, 0, 0);
                        }
                    }
                }
            }
            0
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam as u32) {
                if !ch.is_control() {
                    // SAFETY: GWLP_USERDATA хранит *const EventQueue, валидный внутри OverlayWindow::run.
                    unsafe {
                        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                        if ptr != 0 {
                            let queue = &*(ptr as *const EventQueue);
                            let mut events = queue.events.borrow_mut();
                            let was_empty = events.is_empty();
                            events.push_back(OverlayEvent::Char(ch));
                            if was_empty {
                                PostMessageW(hwnd, WM_NULL, 0, 0);
                            }
                        }
                    }
                }
            }
            0
        }
        WM_HOTKEY | WM_LBUTTONUP | WM_RBUTTONUP | WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_TIMER
        | WM_APP_WAKE | WM_APP_MOUSE_DOWN | WM_APP_MOUSE_SELECT | WM_APP_MOUSE_MOVE
        | WM_APP_MOUSE_DISMISS => {
            let event = match msg {
                WM_HOTKEY => match wparam as i32 {
                    PRIMARY_HOTKEY_ID => OverlayEvent::Hotkey,
                    CLIPBOARD_HOTKEY_ID => OverlayEvent::ClipboardHotkey,
                    PICK_COMPOSE_HOTKEY_ID => OverlayEvent::PickComposeHotkey,
                    PICK_READ_HOTKEY_ID => OverlayEvent::PickReadHotkey,
                    TUI_HOTKEY_ID => OverlayEvent::TuiHotkey,
                    OCR_HOTKEY_ID => OverlayEvent::OcrHotkey,
                    ESC_HOTKEY_ID => OverlayEvent::KeyDown(OverlayKey::Escape),
                    _ => return 0,
                },
                WM_LBUTTONUP => OverlayEvent::Click {
                    x: (lparam as i32 as i16) as i32,
                    y: ((lparam >> 16) as i32 as i16) as i32,
                    right: false,
                },
                WM_RBUTTONUP => OverlayEvent::Click {
                    x: (lparam as i32 as i16) as i32,
                    y: ((lparam >> 16) as i32 as i16) as i32,
                    right: true,
                },
                WM_MOUSEMOVE => OverlayEvent::Move {
                    x: (lparam as i32 as i16) as i32,
                    y: ((lparam >> 16) as i32 as i16) as i32,
                },
                WM_MOUSEWHEEL => OverlayEvent::Wheel {
                    delta: ((wparam >> 16) as i32 as i16) as i32,
                },
                WM_TIMER => match wparam {
                    CONFIG_TIMER_ID => OverlayEvent::ConfigPoll,
                    COPIED_TIMER_ID => OverlayEvent::CopiedReset,
                    _ => OverlayEvent::Timer,
                },
                WM_APP_WAKE => OverlayEvent::UserSignal,
                WM_APP_MOUSE_DOWN => OverlayEvent::MouseDown {
                    x: (lparam as i32 as i16) as i32,
                    y: ((lparam >> 16) as i32 as i16) as i32,
                },
                WM_APP_MOUSE_SELECT => OverlayEvent::MouseSelect {
                    x: (lparam as i32 as i16) as i32,
                    y: ((lparam >> 16) as i32 as i16) as i32,
                    time: wparam as u32,
                },
                WM_APP_MOUSE_MOVE => OverlayEvent::MouseMove {
                    x: (lparam as i32 as i16) as i32,
                    y: ((lparam >> 16) as i32 as i16) as i32,
                    time: wparam as u32,
                },
                WM_APP_MOUSE_DISMISS => OverlayEvent::MouseDismiss,
                _ => unreachable!(),
            };

            // SAFETY: GWLP_USERDATA хранит *const EventQueue, валидный внутри OverlayWindow::run.
            unsafe {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                if ptr != 0 {
                    let queue = &*(ptr as *const EventQueue);
                    let mut events = queue.events.borrow_mut();
                    let was_empty = events.is_empty();
                    events.push_back(event);
                    if was_empty {
                        PostMessageW(hwnd, WM_NULL, 0, 0);
                    }
                }
            }
            0
        }
        // SAFETY: стандартная обработка всех остальных сообщений окна.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Окна, в которых не показываем плавающий значок при выделении мышью:
/// рабочий стол, панель задач, защищённые терминалы и собственные окна `puptr`.
pub fn is_ignored_selection_target(class: &str, title: &str) -> bool {
    if is_terminal_window_class(class) {
        return true;
    }
    if matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "Windows.UI.Core.CoreWindow"
            | "PuptrOverlayWindowClass"
            | "PuptrTrayWindowClass"
            | "puptrSnipOverlay"
    ) {
        return true;
    }
    title.starts_with("puptr — ") || title == "puptr"
}

fn pack_point_lparam(x: i32, y: i32) -> LPARAM {
    let lx = (x.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16) as usize;
    let ly = (y.clamp(i16::MIN as i32, i16::MAX as i32) as i16 as u16) as usize;
    (lx | (ly << 16)) as LPARAM
}

fn resolve_click_down(
    prev_streak: u32,
    prev_ms: u32,
    prev: (i32, i32),
    dbl_ms: u32,
    time: u32,
    cur: (i32, i32),
) -> u32 {
    if prev_streak > 0
        && time.wrapping_sub(prev_ms) <= dbl_ms
        && (cur.0 - prev.0).abs() <= 5
        && (cur.1 - prev.1).abs() <= 5
    {
        prev_streak + 1
    } else {
        1
    }
}

/// Возвращает `(select_triggered, next_click_streak)`.
fn resolve_click_up(is_drag: bool, down_streak: u32) -> (bool, u32) {
    if is_drag {
        (true, 0)
    } else if down_streak >= 2 {
        (true, if down_streak == 2 { 2 } else { 0 })
    } else {
        (false, 1)
    }
}

unsafe extern "system" fn mouse_ll_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && lparam != 0 {
        let target = MOUSE_WATCH_HWND.load(Ordering::Acquire);
        let suppress_depth = MOUSE_HOOK_SUPPRESS_DEPTH.load(Ordering::Acquire);
        if target != 0 {
            // SAFETY: при code >= 0 lparam гарантированно указывает на MSLLHOOKSTRUCT.
            let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
            // Игнорируем синтетический ввод и события во время подавления (модальные циклы OCR/трея).
            if should_handle_mouse_hook_event(target, suppress_depth, info.flags) {
                let x = info.pt.x;
                let y = info.pt.y;
                let msg = wparam as u32;
                let selection_watch = MOUSE_SELECTION_WATCH.load(Ordering::Relaxed);
                let popup_visible = MOUSE_POPUP_VISIBLE.load(Ordering::Relaxed);
                let pending_insert = MOUSE_PENDING_INSERT.load(Ordering::Relaxed);
                let badge_visible = MOUSE_BADGE_VISIBLE.load(Ordering::Relaxed);
                let gesture_armed = MOUSE_GESTURE_ARMED.load(Ordering::Relaxed);
                match msg {
                    WM_MOUSEMOVE if gesture_armed => {
                        let prev_ms = MOUSE_LAST_MOVE_MS.load(Ordering::Relaxed);
                        if info.time.wrapping_sub(prev_ms) >= 8 {
                            MOUSE_LAST_MOVE_MS.store(info.time, Ordering::Relaxed);
                            // SAFETY: PostMessageW не блокирует хук.
                            unsafe {
                                PostMessageW(
                                    target as HWND,
                                    WM_APP_MOUSE_MOVE,
                                    info.time as WPARAM,
                                    pack_point_lparam(x, y),
                                );
                            }
                        }
                    }
                    WM_LBUTTONDOWN => {
                        if selection_watch {
                            let prev_streak = MOUSE_CLICK_STREAK.load(Ordering::Relaxed);
                            let prev_ms = MOUSE_LAST_UP_MS.load(Ordering::Relaxed);
                            let prev_x = MOUSE_LAST_UP_X.load(Ordering::Relaxed);
                            let prev_y = MOUSE_LAST_UP_Y.load(Ordering::Relaxed);
                            let dbl_ms = MOUSE_DBL_TIME_MS.load(Ordering::Relaxed);
                            let streak = resolve_click_down(
                                prev_streak,
                                prev_ms,
                                (prev_x, prev_y),
                                dbl_ms,
                                info.time,
                                (x, y),
                            );
                            MOUSE_DOWN_X.store(x, Ordering::Relaxed);
                            MOUSE_DOWN_Y.store(y, Ordering::Relaxed);
                            MOUSE_DOWN_STREAK.store(streak, Ordering::Relaxed);
                            MOUSE_DOWN_ACTIVE.store(true, Ordering::Relaxed);
                        }
                        if selection_watch || popup_visible || pending_insert || gesture_armed {
                            // SAFETY: PostMessageW не блокирует хук.
                            unsafe {
                                PostMessageW(
                                    target as HWND,
                                    WM_APP_MOUSE_DOWN,
                                    0,
                                    pack_point_lparam(x, y),
                                );
                            }
                        }
                    }
                    WM_LBUTTONUP => {
                        let was_down = MOUSE_DOWN_ACTIVE.swap(false, Ordering::Relaxed);
                        if was_down && selection_watch {
                            let dx = x - MOUSE_DOWN_X.load(Ordering::Relaxed);
                            let dy = y - MOUSE_DOWN_Y.load(Ordering::Relaxed);
                            let is_drag = (dx as i64 * dx as i64 + dy as i64 * dy as i64)
                                >= (MOUSE_DRAG_MIN_PX as i64 * MOUSE_DRAG_MIN_PX as i64);
                            let down_streak = MOUSE_DOWN_STREAK.swap(0, Ordering::Relaxed);
                            let (select, next_streak) = resolve_click_up(is_drag, down_streak);
                            MOUSE_CLICK_STREAK.store(next_streak, Ordering::Relaxed);
                            if !is_drag {
                                MOUSE_LAST_UP_X.store(x, Ordering::Relaxed);
                                MOUSE_LAST_UP_Y.store(y, Ordering::Relaxed);
                                MOUSE_LAST_UP_MS.store(info.time, Ordering::Relaxed);
                            }
                            if select {
                                MOUSE_LAST_MOVE_MS.store(info.time, Ordering::Relaxed);
                                // SAFETY: PostMessageW доставляет событие выделения в основной цикл.
                                unsafe {
                                    PostMessageW(
                                        target as HWND,
                                        WM_APP_MOUSE_SELECT,
                                        info.time as WPARAM,
                                        pack_point_lparam(x, y),
                                    );
                                }
                            }
                        }
                    }
                    WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
                        if popup_visible || badge_visible || gesture_armed || pending_insert =>
                    {
                        // SAFETY: PostMessageW позволяет закрыть облачко/значок или сбросить ожидание жеста.
                        unsafe {
                            PostMessageW(
                                target as HWND,
                                WM_APP_MOUSE_DOWN,
                                0,
                                pack_point_lparam(x, y),
                            );
                        }
                    }
                    WM_MOUSEWHEEL | WM_MOUSEHWHEEL if badge_visible || gesture_armed => {
                        // SAFETY: скрываем значок и сбрасываем ожидание жеста при прокрутке.
                        unsafe {
                            PostMessageW(target as HWND, WM_APP_MOUSE_DISMISS, 0, 0);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    // SAFETY: всегда передаём событие мыши дальше по цепочке хуков.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignored_selection_targets_exclude_shell_terminals_and_own_windows() {
        assert!(is_ignored_selection_target("Progman", ""));
        assert!(is_ignored_selection_target("Shell_TrayWnd", ""));
        assert!(is_ignored_selection_target(
            "CASCADIA_HOSTING_WINDOW_CLASS",
            "PowerShell"
        ));
        assert!(is_ignored_selection_target(
            "Chrome_WidgetWin_1",
            "puptr — Настройки"
        ));
        assert!(!is_ignored_selection_target("Chrome_WidgetWin_1", "GitHub"));
    }

    #[test]
    fn parses_supported_hotkeys_and_rejects_invalid_ones() {
        let alt_x = parse_hotkey("Alt+X").unwrap();
        assert_eq!(alt_x.mods, MOD_NOREPEAT | MOD_ALT);
        assert_eq!(alt_x.vk, b'X' as u32);
        assert_eq!(alt_x.display, "Alt+X");

        let combo = parse_hotkey("ctrl + alt + t").unwrap();
        assert_eq!(combo.mods, MOD_NOREPEAT | MOD_CONTROL | MOD_ALT);
        assert_eq!(combo.vk, b'T' as u32);
        assert_eq!(combo.display, "Ctrl+Alt+T");

        let win_f9 = parse_hotkey("Win+Shift+F9").unwrap();
        assert_eq!(win_f9.mods, MOD_NOREPEAT | MOD_WIN | MOD_SHIFT);
        assert_eq!(win_f9.vk, VK_F1 as u32 + 8);
        assert_eq!(win_f9.display, "Win+Shift+F9");

        let ctrl_space = parse_hotkey("Ctrl+Space").unwrap();
        assert_eq!(ctrl_space.mods, MOD_NOREPEAT | MOD_CONTROL);
        assert_eq!(ctrl_space.vk, VK_SPACE as u32);
        assert_eq!(ctrl_space.display, "Ctrl+Space");

        assert!(parse_hotkey("X").is_err());
        assert!(parse_hotkey("Alt").is_err());
        assert!(parse_hotkey("Alt+X+Y").is_err());
        assert!(parse_hotkey("Alt+UnknownKey").is_err());
    }

    #[test]
    fn utf16_roundtrip_preserves_cyrillic_emoji_and_crlf() {
        for sample in [
            "Привет, мир!",
            "  Заголовок\r\n\r\n* Первый\n\t* Второй 🙂🚀\r\n",
            "",
        ] {
            let encoded = encode_utf16_nul(sample);
            assert_eq!(encoded.last(), Some(&0));
            assert_eq!(decode_utf16_nul(&encoded), sample);
        }
    }

    #[test]
    fn overlay_window_shows_without_stealing_focus() {
        let window = OverlayWindow::new(None, None).unwrap();
        assert!(!window.is_visible());

        // Валидный premultiplied BGRA кадр 64x32.
        let mut pixels = vec![0u8; 64 * 32 * 4];
        for chunk in pixels.chunks_exact_mut(4) {
            chunk.copy_from_slice(&[30, 20, 40, 230]);
        }

        window
            .show_frame(
                40,
                40,
                LayeredFrame {
                    width: 64,
                    height: 32,
                    bgra_premultiplied: &pixels,
                },
            )
            .unwrap();
        assert!(window.is_visible());
        assert!(!window.is_foreground(), "облачко не должно забирать фокус");

        window.hide();
        assert!(!window.is_visible());
    }

    #[test]
    fn terminal_window_classes_are_protected_from_ctrl_c() {
        for class in [
            "ConsoleWindowClass",
            "CASCADIA_HOSTING_WINDOW_CLASS",
            "mintty",
            "VirtualConsoleClass",
            "org.wezfurlong.wezterm",
            "Alacritty",
            "kitty",
        ] {
            let identity = WindowIdentity::new(
                "0x1".into(),
                10,
                "Terminal".into(),
                Some(format!("{class}|0x2")),
            );
            assert!(is_terminal_window(&identity), "{class}");
        }
        for class in ["Notepad", "Chrome_WidgetWin_1", "Qt51515QWindowIcon"] {
            let identity = WindowIdentity::new(
                "0x1".into(),
                10,
                "Editor".into(),
                Some(format!("{class}|0x2")),
            );
            assert!(!is_terminal_window(&identity), "{class}");
        }
    }

    #[test]
    fn ctrl_shortcut_releases_held_modifiers_and_never_sends_enter_or_tab() {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            VK_BACK, VK_DELETE, VK_RETURN, VK_TAB,
        };

        let [stage0, stage1, stage2] =
            build_ctrl_shortcut_stages(b'C' as u16, 0x2E, 0x1D, &[(VK_LMENU, 0x38)], false);
        assert_eq!(stage0.len(), 2);
        assert_eq!(stage1.len(), 1);
        assert_eq!(stage2.len(), 2);

        // SAFETY: все элементы созданы с type == INPUT_KEYBOARD.
        unsafe {
            // Ctrl нажимается ДО отпускания Alt, и без KEYEVENTF_SCANCODE.
            assert_eq!(stage0[0].Anonymous.ki.wVk, VK_CONTROL);
            assert_eq!(stage0[0].Anonymous.ki.dwFlags, 0);
            assert_eq!(stage0[1].Anonymous.ki.wVk, VK_LMENU);
            assert_eq!(stage0[1].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);

            assert_eq!(stage1[0].Anonymous.ki.wVk, b'C' as u16);
            assert_eq!(stage1[0].Anonymous.ki.dwFlags, 0);

            assert_eq!(stage2[0].Anonymous.ki.wVk, b'C' as u16);
            assert_eq!(stage2[0].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);
            assert_eq!(stage2[1].Anonymous.ki.wVk, VK_CONTROL);
            assert_eq!(stage2[1].Anonymous.ki.dwFlags, KEYEVENTF_KEYUP);

            for input in stage0.iter().chain(stage1.iter()).chain(stage2.iter()) {
                assert!(!matches!(
                    input.Anonymous.ki.wVk,
                    VK_RETURN | VK_TAB | VK_BACK | VK_DELETE
                ));
            }
        }

        let [s0, s1, s2] = build_ctrl_shortcut_stages(b'V' as u16, 0x2F, 0x1D, &[], true);
        assert!(s0.is_empty());
        assert_eq!(s1.len(), 1);
        assert_eq!(s2.len(), 1);
    }

    #[test]
    fn single_instance_guard_blocks_second_holder_and_releases_on_drop() {
        let name = format!("Local\\puptr-test-instance-{}", std::process::id());
        let first = SingleInstanceGuard::try_acquire_named(&name).unwrap();
        assert!(first.is_some());

        let second = SingleInstanceGuard::try_acquire_named(&name).unwrap();
        assert!(second.is_none());

        drop(first);
        let third = SingleInstanceGuard::try_acquire_named(&name).unwrap();
        assert!(third.is_some());
    }

    #[test]
    fn autostart_command_runs_unified_puptr_exe_and_formats_flags() {
        let dir = std::env::temp_dir().join(format!("puptr-autostart-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let nested = dir.join("My App");
        std::fs::create_dir_all(&nested).unwrap();
        let puptr_exe = nested.join("puptr.exe");
        std::fs::write(&puptr_exe, b"").unwrap();

        let default_cmd = build_autostart_command(&puptr_exe, "Alt+X", "Ctrl+Alt+C", false);
        assert_eq!(default_cmd, format!("\"{}\"", puptr_exe.display()));

        let custom_cmd = build_autostart_command(&puptr_exe, "Ctrl+Alt+T", "Alt+C", true);
        assert_eq!(
            custom_cmd,
            format!(
                "\"{}\" desktop --hotkey Ctrl+Alt+T --clipboard-hotkey Alt+C --no-auto-insert",
                puptr_exe.display()
            )
        );

        let partial_cmd = build_autostart_command(&puptr_exe, "Alt+Q", "Ctrl+Alt+C", true);
        assert_eq!(
            partial_cmd,
            format!(
                "\"{}\" desktop --hotkey Alt+Q --no-auto-insert",
                puptr_exe.display()
            )
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tray_icon_creation_and_tooltip_truncation() {
        let rgba32 = app_icon_rgba(1);
        assert_eq!(rgba32.len(), 32 * 32 * 4);
        assert_eq!(rgba32[3], 0, "угол иконки должен оставаться прозрачным");
        assert!(
            rgba32.chunks_exact(4).any(|px| px == [2, 119, 212, 255])
                && rgba32.chunks_exact(4).any(|px| px == [255, 95, 169, 255]),
            "обе стрелки перевода должны присутствовать в спрайте"
        );
        assert_eq!(app_icon_rgba(2).len(), 64 * 64 * 4);

        let icon = create_tray_icon().expect("иконка для системного трея должна создаваться");
        // SAFETY: уничтожаем созданный в тесте HICON.
        assert_ne!(unsafe { DestroyIcon(icon) }, 0);

        let mut buf = [0u16; 128];
        write_utf16_fixed(&mut buf, "puptr · Alt+X · Привет 🚀");
        assert_eq!(buf[127], 0);
        assert!(decode_utf16_nul(&buf).starts_with("puptr · Alt+X · Привет"));

        let long = "Привет ".repeat(40);
        write_utf16_fixed(&mut buf, &long);
        assert_eq!(buf[127], 0);
        assert_eq!(buf.iter().position(|&c| c == 0), Some(127));
    }

    #[test]
    fn tray_menu_builds_all_items_and_tray_window_is_activatable() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetMenuItemCount};

        let state = TrayMenuState {
            header: "puptr (Alt+X / Ctrl+Alt+X)",
            translate_screen_label: "Перевести область экрана (Ctrl+Alt+Q)",
            auto_insert: true,
            autostart: false,
            auto_insert_label: "Автовставка родного текста",
            autostart_label: "Автозапуск с Windows",
            settings_label: "Настройки...",
            open_config_label: "Открыть config.toml",
            reload_config_label: "Перезагрузить конфиг",
            quit_label: "Выход",
        };
        // SAFETY: build_tray_menu создаёт HMENU, проверяем число пунктов и сразу уничтожаем.
        unsafe {
            let menu = build_tray_menu(&state);
            assert!(!menu.is_null());
            assert_eq!(GetMenuItemCount(menu), 12);
            DestroyMenu(menu);
        }

        assert_eq!(resolve_ui_language("en"), "en");
        assert_eq!(resolve_ui_language("uk"), "uk");
        assert_eq!(resolve_ui_language("ua"), "uk");
        assert_eq!(resolve_ui_language("ru"), "ru");
        assert!(matches!(resolve_ui_language("auto"), "ru" | "en" | "uk"));

        let window = OverlayWindow::new(None, None).unwrap();
        // SAFETY: окно трея не должно иметь WS_EX_NOACTIVATE, иначе меню не активируется.
        let ex_style = unsafe { GetWindowLongPtrW(window.tray_hwnd, GWL_EXSTYLE) as u32 };
        assert_eq!(ex_style & WS_EX_NOACTIVATE, 0);
    }

    #[test]
    fn sent_tray_message_wakes_event_loop_immediately() {
        use windows_sys::Win32::UI::WindowsAndMessaging::SendNotifyMessageW;

        let window = OverlayWindow::new(None, None).unwrap();
        let tray_hwnd_raw = window.tray_hwnd as isize;
        let wake = window.wake_handle();

        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            // SAFETY: имитируем доставку WM_APP_TRAY от Explorer через SendNotifyMessageW.
            unsafe {
                SendNotifyMessageW(
                    tray_hwnd_raw as HWND,
                    WM_APP_TRAY,
                    TRAY_ICON_ID as usize,
                    WM_RBUTTONUP as isize,
                );
            }
            std::thread::sleep(Duration::from_millis(500));
            wake.quit();
        });

        let mut got_tray_click = false;
        window.run(|win, event| {
            if matches!(event, OverlayEvent::TrayClick { right: true }) {
                got_tray_click = true;
                win.wake_handle().quit();
            }
        });
        assert!(
            got_tray_click,
            "WM_APP_TRAY через SendNotifyMessageW должен мгновенно будить цикл событий"
        );
    }

    #[test]
    fn is_puptr_exe_path_matches_current_or_puptr_names_only() {
        let cur = Path::new(r"C:\Apps\custom-puptr.exe");
        assert!(is_puptr_exe_path(
            Path::new(r"c:\apps\CUSTOM-PUPTR.EXE"),
            Some(cur)
        ));
        assert!(is_puptr_exe_path(
            Path::new(r"C:\Program Files\puptr\puptr.exe"),
            Some(cur)
        ));
        assert!(is_puptr_exe_path(
            Path::new(r"C:\Tools\puptr-gui.exe"),
            None
        ));
        assert!(!is_puptr_exe_path(
            Path::new(r"C:\Windows\System32\notepad.exe"),
            Some(cur)
        ));
    }

    #[test]
    fn click_streak_handles_single_double_triple_fourth_and_drag() {
        // 1st click: no select, streak becomes 1.
        let s1 = resolve_click_down(0, 0, (0, 0), 500, 1000, (100, 100));
        assert_eq!(s1, 1);
        assert_eq!(resolve_click_up(false, s1), (false, 1));

        // 2nd click within double-click window: select, streak stays 2 for triple-click.
        let s2 = resolve_click_down(1, 1000, (100, 100), 500, 1200, (102, 99));
        assert_eq!(s2, 2);
        assert_eq!(resolve_click_up(false, s2), (true, 2));

        // 3rd click (paragraph select): select, streak resets to 0.
        let s3 = resolve_click_down(2, 1200, (102, 99), 500, 1400, (101, 101));
        assert_eq!(s3, 3);
        assert_eq!(resolve_click_up(false, s3), (true, 0));

        // 4th click starts fresh: no select, streak 1.
        let s4 = resolve_click_down(0, 1400, (101, 101), 500, 1600, (101, 101));
        assert_eq!(s4, 1);
        assert_eq!(resolve_click_up(false, s4), (false, 1));

        // Drag triggers select and resets streak so following click is a fresh single click.
        assert_eq!(resolve_click_up(true, 1), (true, 0));
        assert_eq!(
            resolve_click_down(0, 1600, (101, 101), 500, 1700, (101, 101)),
            1
        );

        // Click elsewhere (> 5 px) resets streak.
        assert_eq!(
            resolve_click_down(2, 1200, (100, 100), 500, 1350, (120, 100)),
            1
        );
    }

    #[test]
    fn should_handle_mouse_hook_event_respects_target_suppression_and_injected_flag() {
        assert!(should_handle_mouse_hook_event(1, 0, 0));
        assert!(!should_handle_mouse_hook_event(0, 0, 0));
        assert!(!should_handle_mouse_hook_event(1, 1, 0));
        assert!(!should_handle_mouse_hook_event(1, 2, 0));
        assert!(!should_handle_mouse_hook_event(1, 0, LLMHF_INJECTED));
    }

    #[test]
    fn ignored_selection_targets_exclude_ocr_snip_overlay() {
        assert!(is_ignored_selection_target("puptrSnipOverlay", "puptr OCR"));
    }

    #[test]
    fn mouse_hook_suppression_purges_stale_mouse_events_and_keeps_wake() {
        let window = OverlayWindow::new(None, None).unwrap();
        let initial_hwnd = window.hwnd as isize;

        // Поставляем начальное событие, чтобы зайти внутрь обработчика run().
        // SAFETY: постим WM_APP_WAKE в собственное окно.
        unsafe {
            PostMessageW(initial_hwnd as HWND, WM_APP_WAKE, 0, 0);
        }

        let mut wake_count = 0usize;
        let mut saw_second_wake = false;
        let mut saw_any_mouse_event = false;
        let mut nested_depths = (0u32, 0u32, 0u32);

        window.run(|win, event| match event {
            OverlayEvent::UserSignal => {
                wake_count += 1;
                if wake_count == 1 {
                    let base = MOUSE_HOOK_SUPPRESS_DEPTH.load(Ordering::Acquire);
                    let outer = win.suppress_mouse_hook();
                    let d1 = MOUSE_HOOK_SUPPRESS_DEPTH.load(Ordering::Acquire);
                    let inner = win.suppress_mouse_hook();
                    let d2 = MOUSE_HOOK_SUPPRESS_DEPTH.load(Ordering::Acquire);

                    // Имитируем события мыши от вложенного модального цикла (одно успело
                    // пройти через DispatchMessageW в EventQueue, второе осталось в очереди Win32)
                    // и параллельный сигнал завершения фонового OCR (WM_APP_WAKE).
                    // SAFETY: сообщения адресованы собственному HWND в этом же потоке.
                    unsafe {
                        PostMessageW(win.hwnd, WM_APP_MOUSE_DOWN, 0, pack_point_lparam(120, 240));
                        PostMessageW(
                            win.hwnd,
                            WM_APP_MOUSE_SELECT,
                            1000,
                            pack_point_lparam(220, 340),
                        );
                        let mut msg: MSG = std::mem::zeroed();
                        assert_ne!(
                            PeekMessageW(
                                &mut msg,
                                win.hwnd,
                                WM_APP_MOUSE_DOWN,
                                WM_APP_MOUSE_DOWN,
                                PM_REMOVE,
                            ),
                            0
                        );
                        DispatchMessageW(&msg);
                        PostMessageW(win.hwnd, WM_APP_WAKE, 0, 0);
                    }

                    drop(inner);
                    let d3 = MOUSE_HOOK_SUPPRESS_DEPTH.load(Ordering::Acquire);
                    drop(outer);
                    nested_depths = (d1 - base, d2 - base, d3 - base);
                    assert_eq!(MOUSE_HOOK_SUPPRESS_DEPTH.load(Ordering::Acquire), base);
                } else {
                    saw_second_wake = true;
                    win.wake_handle().quit();
                }
            }
            ev if is_mouse_hook_event(&ev) => {
                saw_any_mouse_event = true;
            }
            _ => {}
        });

        assert_eq!(nested_depths, (1, 2, 1));
        assert!(
            saw_second_wake,
            "WM_APP_WAKE должен сохраняться при очистке событий мыши"
        );
        assert!(
            !saw_any_mouse_event,
            "устаревшие события мыши из EventQueue и Win32-очереди должны удаляться"
        );
    }

    #[test]
    fn mouse_hook_thread_starts_and_joins_cleanly_across_toggles() {
        let window = OverlayWindow::new(None, None).unwrap();
        assert!(window.mouse_hook_thread.borrow().is_none());

        for _ in 0..2 {
            window.set_selection_watch(true);
            assert!(
                window.mouse_hook_thread.borrow().is_some(),
                "поток хука мыши должен запуститься при включении selection_watch"
            );
            window.set_selection_watch(false);
            assert!(
                window.mouse_hook_thread.borrow().is_none(),
                "поток хука мыши должен корректно завершиться при выключении"
            );
        }
    }

    #[test]
    fn rewrite_legacy_autostart_command_migrates_only_puptrw() {
        let target = Path::new(r"C:\Apps\My Puptr\puptr.exe");
        assert_eq!(
            rewrite_legacy_autostart_command(
                r#""C:\Apps\My Puptr\puptrw.exe" --hotkey Ctrl+Alt+T"#,
                target
            ),
            Some(r#""C:\Apps\My Puptr\puptr.exe" --hotkey Ctrl+Alt+T"#.into())
        );
        assert_eq!(
            rewrite_legacy_autostart_command(r#""C:\Old\PUPTRW.EXE""#, target),
            Some(r#""C:\Apps\My Puptr\puptr.exe""#.into())
        );
        assert_eq!(
            rewrite_legacy_autostart_command(r"C:\Old\puptrw.exe --no-auto-insert", target),
            Some(r#""C:\Apps\My Puptr\puptr.exe" --no-auto-insert"#.into())
        );
        assert_eq!(
            rewrite_legacy_autostart_command(r#""C:\Apps\My Puptr\puptr.exe""#, target),
            None
        );
        assert_eq!(
            rewrite_legacy_autostart_command(r#""C:\Windows\notepad.exe""#, target),
            None
        );
    }
}
