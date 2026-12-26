//! Настольный режим для Windows 11: захват выделения, безопасная автовставка
//! родного текста и не перехватывающее фокус облачко для чужого языка.
//!
//! Для обычных окон `Alt+X` читает выделение (через безопасный `Ctrl+C` с
//! проверкой `GetClipboardSequenceNumber` и восстановлением прежнего буфера),
//! а для терминалов защищает от случайного `SIGINT`, предлагая `Ctrl+Alt+X`.

use std::collections::VecDeque;
use std::f64::consts::PI;
use std::ffi::OsString;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, bail};
use puptr_core::config::{self, Config};
use puptr_core::engine::{self, Registry, Request, stardict};
use puptr_core::lang::{self, Detector, Lang};
use puptr_platform::windows::{
    DesktopHotkeys, Hotkey, LayeredFrame, OverlayEvent, OverlayKey, OverlayWindow,
    SelectionCapture, SingleInstanceGuard, TrayAction, TrayMenuState, WakeHandle, app_icon_rgba,
    autostart_enabled, build_autostart_command, find_goldendict, is_ignored_selection_target,
    is_system_light_theme, open_file_in_editor, open_in_goldendict, parse_hotkey,
    resolve_ui_language, set_autostart, spawn_background,
};
use puptr_platform::windows_ocr::{
    self, CapturedImage, OcrOutput, capture_screen_region, read_clipboard_image,
};
use puptr_platform::{MonitorBounds, Platform, WindowIdentity, Windows, can_paste_text};
use puptr_popup::render::{Layout, Renderer, View, ViewTone};
use puptr_popup::theme::Theme;

const LIFETIME_MS: u32 = 20_000;
const BADGE_LIFETIME_MS: u32 = 3_500;
const NOTICE_MS: u32 = 4_000;
const GESTURE_ARM_TTL: Duration = Duration::from_secs(6);
const GESTURE_STROKE_WINDOW: Duration = Duration::from_millis(2_200);
const GESTURE_MAX_POINTS: usize = 180;
const GESTURE_MIN_STEP_SQ: i64 = 36; // >= 6 px

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CircleOutcome {
    Idle,
    Expired,
    Triggered,
}

#[derive(Clone, Copy, Debug)]
struct GesturePoint {
    x: i32,
    y: i32,
    at: Instant,
}

#[derive(Default)]
struct CircleGestureTracker {
    armed_at: Option<Instant>,
    armed_hwnd: isize,
    points: VecDeque<GesturePoint>,
}

fn wrap_pi(mut angle: f64) -> f64 {
    while angle > PI {
        angle -= 2.0 * PI;
    }
    while angle < -PI {
        angle += 2.0 * PI;
    }
    angle
}

impl CircleGestureTracker {
    fn arm(&mut self, hwnd: isize, start: (i32, i32), now: Instant) {
        self.armed_at = Some(now);
        self.armed_hwnd = hwnd;
        self.points.clear();
        self.points.push_back(GesturePoint {
            x: start.0,
            y: start.1,
            at: now,
        });
    }

    fn disarm(&mut self) {
        self.armed_at = None;
        self.armed_hwnd = 0;
        self.points.clear();
    }

    fn armed_hwnd(&self) -> isize {
        self.armed_hwnd
    }

    fn push_point(&mut self, x: i32, y: i32, now: Instant) -> CircleOutcome {
        let Some(armed_at) = self.armed_at else {
            return CircleOutcome::Idle;
        };
        if now.duration_since(armed_at) > GESTURE_ARM_TTL {
            self.disarm();
            return CircleOutcome::Expired;
        }

        while let Some(front) = self.points.front() {
            if now.duration_since(front.at) > GESTURE_STROKE_WINDOW {
                self.points.pop_front();
            } else {
                break;
            }
        }

        if let Some(last) = self.points.back() {
            let dx = x - last.x;
            let dy = y - last.y;
            if (dx as i64 * dx as i64 + dy as i64 * dy as i64) < GESTURE_MIN_STEP_SQ {
                return CircleOutcome::Idle;
            }
        }

        if self.points.len() >= GESTURE_MAX_POINTS {
            self.points.pop_front();
        }
        self.points.push_back(GesturePoint { x, y, at: now });

        if self.detect_circle() {
            return CircleOutcome::Triggered;
        }
        CircleOutcome::Idle
    }

    fn detect_circle(&self) -> bool {
        let len = self.points.len();
        if len < 10 {
            return false;
        }
        // Перебираем хвосты траектории, чтобы прямой подвод от выделенного текста
        // не мешал распознать нарисованный следом круг или овал.
        let max_start = len - 10;
        for start in (0..=max_start).step_by(2) {
            if self.matches_circle_slice(start) {
                return true;
            }
        }
        if max_start % 2 == 1 && self.matches_circle_slice(max_start) {
            return true;
        }
        false
    }

    fn matches_circle_slice(&self, start: usize) -> bool {
        let count = self.points.len() - start;
        if count < 10 {
            return false;
        }

        let first = self.points[start];
        let last = self.points[self.points.len() - 1];
        let mut min_x = first.x as f64;
        let mut max_x = first.x as f64;
        let mut min_y = first.y as f64;
        let mut max_y = first.y as f64;
        let mut path_len = 0.0f64;

        let mut prev = first;
        for i in (start + 1)..self.points.len() {
            let p = self.points[i];
            let px = p.x as f64;
            let py = p.y as f64;
            min_x = min_x.min(px);
            max_x = max_x.max(px);
            min_y = min_y.min(py);
            max_y = max_y.max(py);
            path_len += (px - prev.x as f64).hypot(py - prev.y as f64);
            prev = p;
        }

        let bw = max_x - min_x;
        let bh = max_y - min_y;
        if !(28.0..=420.0).contains(&bw) || !(28.0..=420.0).contains(&bh) {
            return false;
        }
        let min_dim = bw.min(bh);
        let max_dim = bw.max(bh);
        if min_dim / max_dim < 0.30 || path_len < 95.0 {
            return false;
        }

        let cx = (min_x + max_x) * 0.5;
        let cy = (min_y + max_y) * 0.5;
        let min_radius = 0.22 * min_dim;
        let mut outside_count = 0usize;
        let mut net_angle = 0.0f64;
        let mut abs_angle = 0.0f64;
        let mut prev_theta: Option<f64> = None;

        for i in start..self.points.len() {
            let p = self.points[i];
            let rx = p.x as f64 - cx;
            let ry = p.y as f64 - cy;
            if rx.hypot(ry) >= min_radius {
                outside_count += 1;
            }
            let theta = ry.atan2(rx);
            if let Some(prev_t) = prev_theta {
                let dtheta = wrap_pi(theta - prev_t);
                net_angle += dtheta;
                abs_angle += dtheta.abs();
            }
            prev_theta = Some(theta);
        }

        if outside_count * 4 < count * 3 {
            return false;
        }
        if abs_angle <= f64::EPSILON {
            return false;
        }
        let net_abs = net_angle.abs();
        if net_abs < 5.15 || net_abs / abs_angle < 0.72 {
            return false;
        }

        let closure = (last.x as f64 - first.x as f64).hypot(last.y as f64 - first.y as f64);
        closure <= 0.78 * max_dim
    }
}
const EMPTY_MS: u32 = 3_000;
const COPIED_BADGE_MS: u32 = 1_300;
const CONFIG_POLL_MS: u32 = 1_500;
const GAP: i32 = 18;
const EDGE_MARGIN: i32 = 8;
const MAX_VISIBLE_ITEMS: usize = 10;
const STALE_INSERT_DURATION: Duration = Duration::from_secs(8);
const PASTE_SETTLE_DELAY: Duration = Duration::from_millis(300);

struct Job {
    id: u64,
    text: String,
    target: String,
    config: Config,
    /// Принудительный движок при клике по бейджу в облачке (без изменения config.toml).
    engine_override: Option<String>,
}

enum WorkerCmd {
    Translate(Box<Job>),
    Shutdown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UiLang {
    Ru,
    En,
    Uk,
}

impl UiLang {
    fn from_config(spec: &str) -> Self {
        match resolve_ui_language(spec) {
            "en" => Self::En,
            "uk" => Self::Uk,
            _ => Self::Ru,
        }
    }

    fn tray_auto_insert(self) -> &'static str {
        match self {
            Self::Ru => "Автовставка родного текста",
            Self::En => "Auto-insert native text",
            Self::Uk => "Автовставка рідного тексту",
        }
    }

    fn tray_autostart(self) -> &'static str {
        match self {
            Self::Ru => "Автозапуск с Windows",
            Self::En => "Start with Windows",
            Self::Uk => "Автозапуск із Windows",
        }
    }

    fn tray_settings(self) -> &'static str {
        match self {
            Self::Ru => "Настройки...",
            Self::En => "Settings...",
            Self::Uk => "Налаштування...",
        }
    }

    fn tray_open_config(self) -> &'static str {
        match self {
            Self::Ru => "Открыть config.toml",
            Self::En => "Open config.toml",
            Self::Uk => "Відкрити config.toml",
        }
    }

    fn tray_reload_config(self) -> &'static str {
        match self {
            Self::Ru => "Перезагрузить конфиг",
            Self::En => "Reload config",
            Self::Uk => "Перезавантажити конфіг",
        }
    }

    fn tray_quit(self) -> &'static str {
        match self {
            Self::Ru => "Выход",
            Self::En => "Quit",
            Self::Uk => "Вихід",
        }
    }

    fn copy(self) -> &'static str {
        match self {
            Self::Ru => "Копировать",
            Self::En => "Copy",
            Self::Uk => "Копіювати",
        }
    }

    fn copied(self) -> &'static str {
        match self {
            Self::Ru => "Скопировано ✓",
            Self::En => "Copied ✓",
            Self::Uk => "Скопійовано ✓",
        }
    }

    fn translating(self) -> &'static str {
        match self {
            Self::Ru => "Перевод…",
            Self::En => "Translating…",
            Self::Uk => "Переклад…",
        }
    }

    fn no_selection(self) -> &'static str {
        match self {
            Self::Ru => "Нет выделенного текста",
            Self::En => "No selected text",
            Self::Uk => "Немає виділеного тексту",
        }
    }

    fn empty_clipboard(self) -> &'static str {
        match self {
            Self::Ru => "Буфер обмена пуст — скопируйте текст или картинку (Ctrl+C)",
            Self::En => "Clipboard is empty — copy text or an image first (Ctrl+C)",
            Self::Uk => "Буфер обміну порожній — скопіюйте текст або картинку (Ctrl+C)",
        }
    }

    fn tray_translate_screen(self, hotkey: &str) -> String {
        let hk = hotkey.trim();
        match (self, hk.is_empty()) {
            (Self::Ru, false) => format!("Перевести область экрана ({hk})"),
            (Self::Ru, true) => "Перевести область экрана".into(),
            (Self::En, false) => format!("Translate screen area ({hk})"),
            (Self::En, true) => "Translate screen area".into(),
            (Self::Uk, false) => format!("Перекласти область екрана ({hk})"),
            (Self::Uk, true) => "Перекласти область екрана".into(),
        }
    }

    fn ocr_snip_hint(self) -> &'static str {
        match self {
            Self::Ru => "Выделите область с текстом · Esc или ПКМ — отмена",
            Self::En => "Drag to select text area · Esc or Right-click to cancel",
            Self::Uk => "Виділіть область із текстом · Esc або ПКМ — скасувати",
        }
    }

    fn ocr_recognizing(self) -> &'static str {
        match self {
            Self::Ru => "Распознаю текст…",
            Self::En => "Recognizing text…",
            Self::Uk => "Розпізнаю текст…",
        }
    }

    fn ocr_no_text(self) -> &'static str {
        match self {
            Self::Ru => "Текст на изображении не найден",
            Self::En => "No text found in image",
            Self::Uk => "Текст на зображенні не знайдено",
        }
    }

    fn ocr_failed(self, err: &str) -> String {
        match self {
            Self::Ru => format!("Ошибка OCR: {err}"),
            Self::En => format!("OCR error: {err}"),
            Self::Uk => format!("Помилка OCR: {err}"),
        }
    }

    fn terminal_hint(self, hotkey: &str) -> String {
        match self {
            Self::Ru => format!("В терминале скопируйте текст вручную и нажмите {hotkey}"),
            Self::En => format!("In terminal, copy text manually and press {hotkey}"),
            Self::Uk => format!("У терміналі скопіюйте текст вручну та натисніть {hotkey}"),
        }
    }

    fn pick_compose_title(self) -> &'static str {
        match self {
            Self::Ru => "Куда переводить с родного языка:",
            Self::En => "Translate your native text to:",
            Self::Uk => "Куди перекладати з рідної мови:",
        }
    }

    fn pick_read_title(self) -> &'static str {
        match self {
            Self::Ru => "На какой язык переводить чужой текст:",
            Self::En => "Translate foreign text to:",
            Self::Uk => "Якою мовою перекладати чужий текст:",
        }
    }

    fn config_reloaded(self) -> &'static str {
        match self {
            Self::Ru => "Конфиг перезагружен",
            Self::En => "Config reloaded",
            Self::Uk => "Конфіг перезавантажено",
        }
    }

    fn pick_hint(self) -> &'static str {
        match self {
            Self::Ru => "↑↓ · буквы · Enter — выбрать · Esc — закрыть",
            Self::En => "↑↓ · type to search · Enter — select · Esc — close",
            Self::Uk => "↑↓ · літери · Enter — вибрати · Esc — закрити",
        }
    }

    fn menu_hint(self) -> &'static str {
        match self {
            Self::Ru => "↑↓ · буквы · Enter — выбрать · Esc — назад",
            Self::En => "↑↓ · type to search · Enter — select · Esc — back",
            Self::Uk => "↑↓ · літери · Enter — вибрати · Esc — назад",
        }
    }

    fn bubble_hint(self, hotkey: &str) -> String {
        match self {
            Self::Ru => format!("Клик по движку или языку — сменить · Esc или {hotkey} — закрыть"),
            Self::En => format!("Click engine or lang to switch · Esc or {hotkey} — close"),
            Self::Uk => format!("Клік по рушію або мові — змінити · Esc або {hotkey} — закрити"),
        }
    }

    fn search_hint(self, query: &str, found: bool) -> String {
        match (self, found) {
            (Self::Ru, true) => format!("Поиск: {query}  (Enter — выбрать · Esc — сброс)"),
            (Self::Ru, false) => format!("Поиск: {query}  (нет совпадений · Esc — сброс)"),
            (Self::En, true) => format!("Search: {query}  (Enter — select · Esc — clear)"),
            (Self::En, false) => format!("Search: {query}  (no matches · Esc — clear)"),
            (Self::Uk, true) => format!("Пошук: {query}  (Enter — вибрати · Esc — скинути)"),
            (Self::Uk, false) => format!("Пошук: {query}  (немає збігів · Esc — скинути)"),
        }
    }

    fn fallback_notice(self, primary: &str, reason: &str, used: &str) -> String {
        let short = short_error_summary(reason);
        match self {
            Self::Ru => format!("{primary} не ответил ({short}) → переведено через {used}"),
            Self::En => format!("{primary} failed ({short}) → fell back to {used}"),
            Self::Uk => format!("{primary} не відповів ({short}) → перекладено через {used}"),
        }
    }

    fn translate_error(self, message: &str) -> String {
        match self {
            Self::Ru => format!("Ошибка перевода: {message}"),
            Self::En => format!("Translation error: {message}"),
            Self::Uk => format!("Помилка перекладу: {message}"),
        }
    }

    fn auto_insert_declined(self, reason: &str, copied: bool) -> String {
        match self {
            Self::Ru => {
                let why = match reason {
                    "layout" => "изменилась структура строк",
                    "control_chars" => "найдены управляющие символы",
                    _ => "изменился фокус окна",
                };
                if copied {
                    format!("Автовставка пропущена ({why}) · скопировано в буфер")
                } else {
                    format!("Автовставка пропущена ({why})")
                }
            }
            Self::En => {
                let why = match reason {
                    "layout" => "line layout changed",
                    "control_chars" => "control characters found",
                    _ => "window focus changed",
                };
                if copied {
                    format!("Auto-insert skipped ({why}) · copied to clipboard")
                } else {
                    format!("Auto-insert skipped ({why})")
                }
            }
            Self::Uk => {
                let why = match reason {
                    "layout" => "змінилася структура рядків",
                    "control_chars" => "знайдено керуючі символи",
                    _ => "змінився фокус вікна",
                };
                if copied {
                    format!("Автовставку пропущено ({why}) · скопійовано в буфер")
                } else {
                    format!("Автовставку пропущено ({why})")
                }
            }
        }
    }
}

fn short_error_summary(err: &str) -> String {
    if let Some(idx) = err.find('(') {
        if let Some(end) = err[idx + 1..].find(')') {
            return err[idx + 1..idx + 1 + end].trim().to_string();
        }
    }
    let clean = err.trim();
    if clean.chars().count() > 48 {
        let mut out: String = clean.chars().take(47).collect();
        out.push('…');
        out
    } else {
        clean.to_string()
    }
}

struct TranslationOutput {
    translated: String,
    engine: String,
    fallback_from: Option<(String, String)>,
}

struct Update {
    id: u64,
    result: std::result::Result<TranslationOutput, String>,
}

struct OcrUpdate {
    id: u64,
    anchor: (i32, i32),
    bounds: MonitorBounds,
    result: std::result::Result<OcrOutput, String>,
}

struct PendingJob {
    id: u64,
    auto_insert: bool,
    expected_window: Option<WindowIdentity>,
}

#[derive(Clone)]
struct LastInsert {
    window: WindowIdentity,
    text_hash: u64,
    at: Instant,
    translated: String,
    target: String,
    source: Option<String>,
    engine: String,
}

impl LastInsert {
    fn matches(&self, window: &WindowIdentity, hash: u64, now: Instant) -> bool {
        &self.window == window
            && self.text_hash == hash
            && now.saturating_duration_since(self.at) < STALE_INSERT_DURATION
    }
}

pub(crate) trait InsertBackend {
    fn active_window(&self) -> Option<WindowIdentity>;
    fn clipboard(&self) -> Option<String>;
    fn clipboard_set_private(&self, text: &str) -> Result<()>;
    fn paste_once(&self) -> Result<()>;
    fn restore_clipboard(&self, inserted: &str, previous: &str);
}

impl InsertBackend for Windows {
    fn active_window(&self) -> Option<WindowIdentity> {
        Platform::active_window(self)
    }

    fn clipboard(&self) -> Option<String> {
        self.clipboard_raw()
    }

    fn clipboard_set_private(&self, text: &str) -> Result<()> {
        Windows::clipboard_set_private(self, text)
    }

    fn paste_once(&self) -> Result<()> {
        Platform::paste(self)
    }

    fn restore_clipboard(&self, inserted: &str, previous: &str) {
        let seq = self.clipboard_sequence();
        let inserted = inserted.to_string();
        let previous = previous.to_string();
        std::thread::spawn(move || {
            std::thread::sleep(PASTE_SETTLE_DELAY);
            let win = Windows::new();
            if win.clipboard_sequence() == seq
                && win.clipboard_raw().as_deref() == Some(inserted.as_str())
            {
                let _ = win.clipboard_set_private(&previous);
            }
        });
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InsertOutcome {
    Inserted,
    Declined(&'static str),
}

/// Безопасная одиночная автовставка: проверяет структуру текста, окно до и после
/// записи в буфер обмена и сам буфер перед `Ctrl+V`. При ошибке вставка не повторяется.
pub(crate) fn guarded_insert_reason(
    backend: &impl InsertBackend,
    original: &str,
    translated: &str,
    expected_window: &WindowIdentity,
) -> Result<InsertOutcome> {
    if translated.trim().is_empty() || !can_paste_text(translated) {
        return Ok(InsertOutcome::Declined("control_chars"));
    }
    if !crate::layout_matches(original, translated) {
        return Ok(InsertOutcome::Declined("layout"));
    }
    if backend.active_window().as_ref() != Some(expected_window) {
        return Ok(InsertOutcome::Declined("window_before"));
    }

    let previous = backend.clipboard();
    backend.clipboard_set_private(translated)?;

    if backend.clipboard().as_deref() != Some(translated) {
        return Ok(InsertOutcome::Declined("clipboard_mismatch"));
    }
    if backend.active_window().as_ref() != Some(expected_window) {
        if let Some(prev) = previous.as_deref() {
            backend.restore_clipboard(translated, prev);
        }
        return Ok(InsertOutcome::Declined("window_after"));
    }

    backend.paste_once()?;
    if let Some(prev) = previous.as_deref() {
        backend.restore_clipboard(translated, prev);
    }
    Ok(InsertOutcome::Inserted)
}

#[cfg(test)]
pub(crate) fn guarded_insert(
    backend: &impl InsertBackend,
    original: &str,
    translated: &str,
    expected_window: &WindowIdentity,
) -> Result<bool> {
    Ok(matches!(
        guarded_insert_reason(backend, original, translated, expected_window)?,
        InsertOutcome::Inserted
    ))
}

struct Worker {
    tx: tokio::sync::mpsc::UnboundedSender<WorkerCmd>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    fn start(wake: WakeHandle, updates: Sender<Update>) -> Self {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let thread = std::thread::Builder::new()
            .name("puptr-desktop-net".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async move {
                    let http = engine::http_client();
                    tokio::spawn(async move {
                        if tokio::signal::ctrl_c().await.is_ok() {
                            wake.quit();
                        }
                    });

                    let mut current: Option<tokio::task::JoinHandle<()>> = None;
                    while let Some(cmd) = rx.recv().await {
                        match cmd {
                            WorkerCmd::Translate(job) => {
                                if let Some(handle) = current.take() {
                                    handle.abort();
                                }
                                let Job {
                                    id,
                                    text,
                                    target,
                                    config,
                                    engine_override,
                                } = *job;
                                let registry = Registry::with_config(http.clone(), &config);
                                let order = match engine_override {
                                    Some(explicit) => vec![explicit],
                                    None => config.engine.order.clone(),
                                };
                                let updates = updates.clone();
                                current = Some(tokio::spawn(async move {
                                    let result =
                                        translate_once(&registry, &order, &text, &target).await;
                                    let _ = updates.send(Update { id, result });
                                    wake.wake();
                                }));
                            }
                            WorkerCmd::Shutdown => {
                                if let Some(handle) = current.take() {
                                    handle.abort();
                                }
                                break;
                            }
                        }
                    }
                });
            })
            .expect("не удалось запустить сетевой поток");

        Self {
            tx,
            thread: Some(thread),
        }
    }

    fn translate(&self, job: Job) {
        let _ = self.tx.send(WorkerCmd::Translate(Box::new(job)));
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.tx.send(WorkerCmd::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn translate_once(
    registry: &Registry,
    order: &[String],
    text: &str,
    target: &str,
) -> std::result::Result<TranslationOutput, String> {
    let request = Request::new(text, Lang::auto(), Lang::new(target));
    let budget = engine::TranslationBudget::default();
    let mut last_error = None;
    let mut primary_failure: Option<(String, String)> = None;

    for (idx, id) in order.iter().enumerate() {
        if budget.exhausted() {
            return Err("исчерпан общий бюджет перевода".into());
        }
        let Some(engine) = registry.get(id) else {
            let msg = format!("движок «{id}» не найден");
            if idx == 0 {
                primary_failure = Some((id.clone(), msg.clone()));
            }
            last_error = Some(msg);
            continue;
        };
        match budget.run(engine, &request).await {
            Ok(translated) => {
                return Ok(TranslationOutput {
                    translated,
                    engine: id.clone(),
                    fallback_from: if idx > 0 { primary_failure } else { None },
                });
            }
            Err(err) => {
                let msg = err.to_string();
                if idx == 0 {
                    primary_failure = Some((id.clone(), msg.clone()));
                }
                last_error = Some(msg);
            }
        }
    }

    Err(last_error.unwrap_or_else(|| "нет доступных движков".into()))
}

fn parse_optional_hotkey(spec: &str) -> Result<Option<Hotkey>> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some(parse_hotkey(trimmed)?))
}

fn resolve_desktop_hotkeys(
    config: &Config,
    hotkey_override: Option<&str>,
    clipboard_override: Option<&str>,
) -> Result<DesktopHotkeys> {
    let primary_spec = hotkey_override.unwrap_or(&config.desktop.hotkey);
    let clipboard_spec = clipboard_override.unwrap_or(&config.desktop.clipboard_hotkey);
    let primary = parse_hotkey(primary_spec)?;
    let clipboard = parse_hotkey(clipboard_spec)?;
    let pick_compose = parse_optional_hotkey(&config.desktop.pick_compose_hotkey)?;
    let pick_read = parse_optional_hotkey(&config.desktop.pick_read_hotkey)?;
    let tui = parse_optional_hotkey(&config.desktop.tui_hotkey)?;
    let ocr = parse_optional_hotkey(&config.desktop.ocr_hotkey)?;

    let entries: [(&str, Option<&Hotkey>); 6] = [
        ("выделения", Some(&primary)),
        ("буфера", Some(&clipboard)),
        ("языка своего текста", pick_compose.as_ref()),
        ("языка чужого текста", pick_read.as_ref()),
        ("настроек", tui.as_ref()),
        ("области экрана (OCR)", ocr.as_ref()),
    ];
    for i in 0..entries.len() {
        let Some(left) = entries[i].1 else {
            continue;
        };
        for &(right_name, right) in &entries[i + 1..] {
            let Some(right) = right else {
                continue;
            };
            if left.mods == right.mods && left.vk == right.vk {
                bail!(
                    "хоткей {} ({}) и хоткей {} ({}) не должны совпадать",
                    entries[i].0,
                    left.display,
                    right_name,
                    right.display
                );
            }
        }
    }

    Ok(DesktopHotkeys {
        primary: Some(primary),
        clipboard: Some(clipboard),
        pick_compose,
        pick_read,
        tui,
        ocr,
    })
}

pub fn run(
    hotkey_override: Option<&str>,
    clipboard_hotkey_override: Option<&str>,
    no_auto_insert: bool,
    background: bool,
    verbose: bool,
) -> Result<()> {
    let initial_config = Config::load().unwrap_or_default();
    let hotkeys =
        resolve_desktop_hotkeys(&initial_config, hotkey_override, clipboard_hotkey_override)?;
    let primary_display = hotkeys
        .primary
        .as_ref()
        .map_or_else(|| "Alt+X".into(), |h| h.display.clone());
    let clipboard_display = hotkeys
        .clipboard
        .as_ref()
        .map_or_else(|| "Ctrl+Alt+C".into(), |h| h.display.clone());

    if background {
        if SingleInstanceGuard::is_already_running() {
            println!("puptr desktop уже запущен.");
            return Ok(());
        }
        let mut args = vec![OsString::from("desktop")];
        if let Some(hotkey) = hotkey_override {
            args.push(OsString::from("--hotkey"));
            args.push(OsString::from(hotkey));
        }
        if let Some(clipboard_hotkey) = clipboard_hotkey_override {
            args.push(OsString::from("--clipboard-hotkey"));
            args.push(OsString::from(clipboard_hotkey));
        }
        if no_auto_insert {
            args.push(OsString::from("--no-auto-insert"));
        }
        spawn_background(&std::env::current_exe()?, &args)?;
        println!("puptr запущен в фоне (иконка в системном трее).");
        return Ok(());
    }

    let Some(_instance_guard) = SingleInstanceGuard::try_acquire()? else {
        println!("puptr desktop уже запущен.");
        return Ok(());
    };

    let (window, warnings) = OverlayWindow::with_hotkeys(&hotkeys)?;
    for warn in &warnings {
        if verbose {
            eprintln!("[puptr] hotkey: {warn}");
        }
    }
    let effective_no_auto_insert = no_auto_insert || !initial_config.desktop.auto_insert;
    let initial_ui_lang = UiLang::from_config(&initial_config.desktop.ui_lang);
    if let Err(err) = window.enable_tray(&tray_tooltip_localized(
        initial_ui_lang,
        &primary_display,
        effective_no_auto_insert,
    )) {
        if verbose {
            eprintln!("[puptr] tray: unavailable ({err})");
        }
    }
    window.set_config_poll_timer(CONFIG_POLL_MS);
    window.set_selection_watch(
        initial_config.desktop.selection_icon || initial_config.desktop.circle_gesture,
    );

    let (updates_tx, updates_rx) = mpsc::channel();
    let worker = Worker::start(window.wake_handle(), updates_tx);
    let mut app = DesktopApp::new(
        primary_display.clone(),
        clipboard_display.clone(),
        hotkey_override.is_some(),
        clipboard_hotkey_override.is_some(),
        no_auto_insert,
        verbose,
        worker,
        updates_rx,
    )?;

    println!(
        "puptr desktop запущен: {} — перевод выделенного{}, {} — перевод буфера обмена (терминалы). Ctrl+C в терминале — выход.",
        primary_display,
        if effective_no_auto_insert {
            " (только облачко)"
        } else {
            ""
        },
        clipboard_display
    );

    window.run(|win, event| app.on_event(win, event));
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OverlayMode {
    Translate,
    PickCompose,
    PickRead,
    SelectionBadge,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuKind {
    None,
    Languages,
    Engines,
}

struct DesktopApp {
    platform: Windows,
    renderer: Renderer,
    config: Config,
    config_mtime: Option<SystemTime>,
    detector: Option<Detector>,
    theme: Theme,
    system_light: bool,
    languages: Vec<(String, String)>,
    hotkey_display: String,
    clipboard_hotkey_display: String,
    hotkey_pinned: bool,
    clipboard_hotkey_pinned: bool,
    no_auto_insert: bool,
    cli_no_auto_insert: bool,
    verbose: bool,
    worker: Worker,
    updates_rx: Receiver<Update>,
    ocr_tx: Sender<OcrUpdate>,
    ocr_rx: Receiver<OcrUpdate>,
    pending_ocr: Option<u64>,

    mode: OverlayMode,
    tone: ViewTone,
    original: String,
    original_hash: u64,
    translated: String,
    target: String,
    source_code: Option<String>,
    engine: String,
    pending: Option<PendingJob>,
    next_id: u64,
    last_insert: Option<LastInsert>,
    menu: MenuKind,
    hover: Option<usize>,
    hover_chip: bool,
    hover_copy: bool,
    hover_source: bool,
    copy_enabled: bool,
    source_enabled: bool,
    copied_flash: bool,
    requested_engine: Option<String>,
    llm_connection_override: Option<String>,
    status_hint: Option<String>,
    menu_scroll: usize,
    text_scroll: usize,
    search: String,
    cursor: (i32, i32),
    bounds: MonitorBounds,
    dpi_scale: f32,
    layout: Layout,
    chip_enabled: bool,
    mouse_down_snapshot: Option<(isize, (i32, i32, i32, i32))>,
    badge_hovered: bool,
    circle_gesture: CircleGestureTracker,
}

impl DesktopApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        hotkey_display: String,
        clipboard_hotkey_display: String,
        hotkey_pinned: bool,
        clipboard_hotkey_pinned: bool,
        cli_no_auto_insert: bool,
        verbose: bool,
        worker: Worker,
        updates_rx: Receiver<Update>,
    ) -> Result<Self> {
        let path = config::config_path();
        let config_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let config = Config::load_from(&path)?;
        let detector = build_detector(&config);
        let system_light = is_system_light_theme();
        let theme = Theme::load_with_system(&config.general.theme, system_light);
        let languages = enabled_languages_list(&config);
        let no_auto_insert = cli_no_auto_insert || !config.desktop.auto_insert;

        let (ocr_tx, ocr_rx) = mpsc::channel();

        Ok(Self {
            platform: Windows::new(),
            renderer: Renderer::new(),
            config,
            config_mtime,
            detector,
            theme,
            system_light,
            languages,
            hotkey_display,
            clipboard_hotkey_display,
            hotkey_pinned,
            clipboard_hotkey_pinned,
            no_auto_insert,
            cli_no_auto_insert,
            verbose,
            worker,
            updates_rx,
            ocr_tx,
            ocr_rx,
            pending_ocr: None,
            mode: OverlayMode::Translate,
            tone: ViewTone::Normal,
            original: String::new(),
            original_hash: 0,
            translated: String::new(),
            target: String::new(),
            source_code: None,
            engine: String::new(),
            pending: None,
            next_id: 1,
            last_insert: None,
            menu: MenuKind::None,
            hover: None,
            hover_chip: false,
            hover_copy: false,
            hover_source: false,
            copy_enabled: false,
            source_enabled: false,
            copied_flash: false,
            requested_engine: None,
            llm_connection_override: None,
            status_hint: None,
            menu_scroll: 0,
            text_scroll: 0,
            search: String::new(),
            cursor: (0, 0),
            bounds: MonitorBounds {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            dpi_scale: 1.0,
            layout: Layout::default(),
            chip_enabled: false,
            mouse_down_snapshot: None,
            badge_hovered: false,
            circle_gesture: CircleGestureTracker::default(),
        })
    }

    fn ui_lang(&self) -> UiLang {
        UiLang::from_config(&self.config.desktop.ui_lang)
    }

    fn engine_display_label(&self, engine_id: &str) -> String {
        match engine_id {
            "llm" => {
                let conn = self
                    .llm_connection_override
                    .as_deref()
                    .and_then(|id| self.config.engine.llm.connections.get(id))
                    .or_else(|| self.config.engine.llm.active_connection());
                if let Some(conn) = conn {
                    if !conn.label.trim().is_empty() {
                        return conn.label.trim().to_string();
                    }
                    if !conn.provider.trim().is_empty() {
                        return conn.provider.trim().to_string();
                    }
                }
                "llm".to_string()
            }
            "libretranslate" => "LibreTranslate".to_string(),
            "stardict" => "StarDict".to_string(),
            other => other.to_string(),
        }
    }

    fn refresh_system_theme(&mut self) {
        let light = is_system_light_theme();
        if light != self.system_light {
            self.system_light = light;
            self.theme = Theme::load_with_system(&self.config.general.theme, self.system_light);
        }
    }

    fn refresh_config(&mut self, window: Option<&OverlayWindow>) {
        self.refresh_system_theme();
        let path = config::config_path();
        let current = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if current == self.config_mtime {
            return;
        }
        match self.reload_config_from(&path, window) {
            Ok(warnings) => {
                if let (Some(win), Some(first)) = (window, warnings.first()) {
                    let (cursor, bounds) = self.current_cursor_and_bounds();
                    self.show_notice(win, first.clone(), cursor, bounds, NOTICE_MS);
                }
            }
            Err(err) => {
                // Фиксируем mtime, чтобы не перечитывать битый конфиг каждые 1.5с.
                self.config_mtime = current;
                self.log_diag(&format!("config reload err: {err}"));
            }
        }
    }

    fn reload_config_explicit(&mut self, window: Option<&OverlayWindow>) -> Result<Vec<String>> {
        let path = config::config_path();
        self.reload_config_from(&path, window)
    }

    fn reload_config_from(
        &mut self,
        path: &Path,
        window: Option<&OverlayWindow>,
    ) -> Result<Vec<String>> {
        let current = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let new_config = Config::load_from(path)?;
        let mut warnings = Vec::new();

        if let Some(win) = window {
            let primary_override = self.hotkey_pinned.then_some(self.hotkey_display.as_str());
            let clipboard_override = self
                .clipboard_hotkey_pinned
                .then_some(self.clipboard_hotkey_display.as_str());
            let hotkeys =
                resolve_desktop_hotkeys(&new_config, primary_override, clipboard_override)?;
            warnings = win.update_hotkeys(&hotkeys)?;
            for warn in &warnings {
                self.log_diag(&format!("hotkey: {warn}"));
            }
            if let Some(primary) = hotkeys.primary {
                self.hotkey_display = primary.display;
            }
            if let Some(clipboard) = hotkeys.clipboard {
                self.clipboard_hotkey_display = clipboard.display;
            }
        }

        self.detector = build_detector(&new_config);
        self.system_light = is_system_light_theme();
        self.theme = Theme::load_with_system(&new_config.general.theme, self.system_light);
        self.languages = enabled_languages_list(&new_config);
        if !self.cli_no_auto_insert {
            self.no_auto_insert = !new_config.desktop.auto_insert;
        }
        if self.no_auto_insert {
            if let Some(pending) = self.pending.as_mut() {
                pending.auto_insert = false;
            }
        }
        let ui_lang = UiLang::from_config(&new_config.desktop.ui_lang);
        if let Some(win) = window {
            if self.no_auto_insert {
                win.set_pending_insert_watch(false);
            }
            win.set_tray_tooltip(&tray_tooltip_localized(
                ui_lang,
                &self.hotkey_display,
                self.no_auto_insert,
            ));
            win.set_selection_watch(
                new_config.desktop.selection_icon || new_config.desktop.circle_gesture,
            );
            if !new_config.desktop.selection_icon && self.mode == OverlayMode::SelectionBadge {
                self.hide_popup(win);
            }
            if !new_config.desktop.circle_gesture {
                self.disarm_circle_gesture(win);
            }
        }
        self.config = new_config;
        self.config_mtime = current;
        // При смене настроек кэш недавней вставки больше недействителен.
        self.last_insert = None;
        Ok(warnings)
    }

    fn current_cursor_and_bounds(&self) -> ((i32, i32), MonitorBounds) {
        let cursor = self.platform.cursor_position().unwrap_or((0, 0));
        let bounds = self
            .platform
            .monitor_bounds(Some(cursor))
            .unwrap_or(MonitorBounds {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            });
        (cursor, bounds)
    }

    fn disarm_circle_gesture(&mut self, window: &OverlayWindow) {
        self.circle_gesture.disarm();
        window.set_gesture_armed(false);
    }

    fn cancel_pending_auto_insert(&mut self, window: &OverlayWindow) {
        if let Some(pending) = self.pending.as_mut() {
            pending.auto_insert = false;
        }
        window.set_pending_insert_watch(false);
    }

    fn on_event(&mut self, window: &OverlayWindow, event: OverlayEvent) {
        match event {
            OverlayEvent::Hotkey => {
                self.disarm_circle_gesture(window);
                self.on_hotkey(window);
            }
            OverlayEvent::ClipboardHotkey => {
                self.disarm_circle_gesture(window);
                self.on_clipboard_hotkey(window);
            }
            OverlayEvent::PickComposeHotkey => {
                self.disarm_circle_gesture(window);
                self.on_pick_hotkey(window, OverlayMode::PickCompose);
            }
            OverlayEvent::PickReadHotkey => {
                self.disarm_circle_gesture(window);
                self.on_pick_hotkey(window, OverlayMode::PickRead);
            }
            OverlayEvent::TuiHotkey => {
                self.disarm_circle_gesture(window);
                self.open_settings(window);
            }
            OverlayEvent::OcrHotkey => {
                self.disarm_circle_gesture(window);
                self.on_ocr_hotkey(window);
            }
            OverlayEvent::TrayClick { right: false } => self.open_settings(window),
            OverlayEvent::TrayClick { right: true } => self.on_tray_click(window),
            OverlayEvent::UserSignal => self.on_user_signal(window),
            OverlayEvent::Click { x, y, right } => self.on_click(window, x, y, right),
            OverlayEvent::Move { x, y } => self.on_move(window, x, y),
            OverlayEvent::Wheel { delta } => self.on_wheel(window, delta),
            OverlayEvent::KeyDown(key) => {
                self.disarm_circle_gesture(window);
                self.on_key_down(window, key);
            }
            OverlayEvent::Char(ch) => self.on_char(window, ch),
            OverlayEvent::Deactivated => {
                if self.mode != OverlayMode::Translate || self.menu != MenuKind::None {
                    self.hide_popup(window);
                }
            }
            OverlayEvent::CopiedReset => {
                window.kill_copied_timer();
                if self.copied_flash {
                    self.copied_flash = false;
                    if window.is_visible() {
                        self.render_and_show(window);
                    }
                }
            }
            OverlayEvent::ConfigPoll => self.refresh_config(Some(window)),
            OverlayEvent::Timer => {
                if self.pending.is_none() && self.pending_ocr.is_none() {
                    self.hide_popup(window);
                } else {
                    window.set_timer(LIFETIME_MS);
                }
            }
            OverlayEvent::MouseDown { x, y } => self.on_mouse_down(window, x, y),
            OverlayEvent::MouseSelect { x, y } => self.on_mouse_select(window, x, y),
            OverlayEvent::MouseMove { x, y } => self.on_mouse_move(window, x, y),
            OverlayEvent::MouseDismiss => {
                self.disarm_circle_gesture(window);
                if self.mode == OverlayMode::SelectionBadge && window.is_visible() {
                    self.hide_popup(window);
                }
            }
        }
    }

    fn on_tray_click(&mut self, window: &OverlayWindow) {
        let lang = self.ui_lang();
        let header = format!(
            "puptr ({} / {})",
            self.hotkey_display, self.clipboard_hotkey_display
        );
        let translate_screen_label = lang.tray_translate_screen(&self.config.desktop.ocr_hotkey);
        let state = TrayMenuState {
            header: &header,
            translate_screen_label: &translate_screen_label,
            auto_insert: !self.no_auto_insert,
            autostart: autostart_enabled(),
            auto_insert_label: lang.tray_auto_insert(),
            autostart_label: lang.tray_autostart(),
            settings_label: lang.tray_settings(),
            open_config_label: lang.tray_open_config(),
            reload_config_label: lang.tray_reload_config(),
            quit_label: lang.tray_quit(),
        };
        let Some(action) = window.show_tray_menu(&state) else {
            return;
        };
        match action {
            TrayAction::TranslateScreen => self.on_ocr_hotkey(window),
            TrayAction::ToggleAutoInsert => {
                self.no_auto_insert = !self.no_auto_insert;
                let auto_insert = !self.no_auto_insert;
                let path = config::config_path();
                let base = self.config.clone();
                let mut edited = base.clone();
                edited.desktop.auto_insert = auto_insert;
                if let Ok(merged) = edited.save_merged_returning(&base, &path) {
                    self.detector = build_detector(&merged);
                    self.system_light = is_system_light_theme();
                    self.theme = Theme::load_with_system(&merged.general.theme, self.system_light);
                    self.languages = enabled_languages_list(&merged);
                    if !self.cli_no_auto_insert {
                        self.no_auto_insert = !merged.desktop.auto_insert;
                    }
                    self.config = merged;
                    self.config_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                }
                if self.no_auto_insert {
                    self.cancel_pending_auto_insert(window);
                }
                window.set_tray_tooltip(&tray_tooltip_localized(
                    self.ui_lang(),
                    &self.hotkey_display,
                    self.no_auto_insert,
                ));
                self.log_diag(&format!("tray: auto_insert={auto_insert}"));
            }
            TrayAction::ToggleAutostart => {
                let desired = !autostart_enabled();
                let hk = if self.hotkey_pinned {
                    self.hotkey_display.as_str()
                } else {
                    "Alt+X"
                };
                let chk = if self.clipboard_hotkey_pinned {
                    self.clipboard_hotkey_display.as_str()
                } else {
                    "Ctrl+Alt+C"
                };
                let res = std::env::current_exe()
                    .map_err(anyhow::Error::from)
                    .and_then(|exe| {
                        let cmd = build_autostart_command(&exe, hk, chk, self.no_auto_insert);
                        set_autostart(desired, &cmd)
                    });
                if let Err(err) = res {
                    let (cursor, bounds) = self.current_cursor_and_bounds();
                    self.show_notice(
                        window,
                        format!("Ошибка автозапуска: {err}"),
                        cursor,
                        bounds,
                        NOTICE_MS,
                    );
                }
            }
            TrayAction::OpenSettings => {
                self.open_settings(window);
            }
            TrayAction::OpenConfig => {
                let path = config::config_path();
                if !path.exists() {
                    let _ = Config::default().save_to(&path);
                }
                if let Err(err) = open_file_in_editor(&path) {
                    let (cursor, bounds) = self.current_cursor_and_bounds();
                    self.show_notice(
                        window,
                        format!("Не удалось открыть конфиг: {err}"),
                        cursor,
                        bounds,
                        NOTICE_MS,
                    );
                }
            }
            TrayAction::ReloadConfig => {
                let (cursor, bounds) = self.current_cursor_and_bounds();
                match self.reload_config_explicit(Some(window)) {
                    Ok(warnings) => {
                        let reloaded = self.ui_lang().config_reloaded().to_string();
                        let msg = warnings.into_iter().next().unwrap_or(reloaded);
                        self.show_notice(window, msg, cursor, bounds, NOTICE_MS);
                    }
                    Err(err) => {
                        self.show_notice(
                            window,
                            format!("Ошибка config.toml: {err}"),
                            cursor,
                            bounds,
                            NOTICE_MS,
                        );
                    }
                }
            }
            TrayAction::Quit => {
                window.wake_handle().quit();
            }
        }
    }

    fn open_settings(&mut self, window: &OverlayWindow) {
        // Запускаем настройки отдельным процессом `puptr.exe settings` (без окна консоли,
        // поскольку единый puptr.exe собран как GUI-подсистема), изолируя WebView2.
        let res = std::env::current_exe()
            .map_err(anyhow::Error::from)
            .and_then(|exe| {
                Command::new(exe)
                    .arg("settings")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()?;
                Ok(())
            });
        if let Err(err) = res {
            let (cursor, bounds) = self.current_cursor_and_bounds();
            self.show_notice_with_tone(
                window,
                format!("Не удалось открыть настройки: {err}"),
                ViewTone::Error,
                cursor,
                bounds,
                NOTICE_MS,
            );
        }
    }

    fn on_pick_hotkey(&mut self, window: &OverlayWindow, mode: OverlayMode) {
        self.refresh_config(Some(window));
        if window.is_visible() && self.mode == mode {
            self.hide_popup(window);
            return;
        }
        let (cursor, bounds) = self.current_cursor_and_bounds();
        self.mode = mode;
        self.tone = ViewTone::Normal;
        self.cursor = cursor;
        self.bounds = bounds;
        self.dpi_scale = self.platform.monitor_dpi_scale(Some(cursor));
        self.original.clear();
        self.original_hash = 0;
        let lang = self.ui_lang();
        self.translated = match mode {
            OverlayMode::PickCompose => lang.pick_compose_title().into(),
            OverlayMode::PickRead => lang.pick_read_title().into(),
            OverlayMode::Translate | OverlayMode::SelectionBadge => return,
        };
        self.target = match mode {
            OverlayMode::PickCompose => self.config.general.compose_lang.clone(),
            OverlayMode::PickRead => self.config.general.read_lang.clone(),
            OverlayMode::Translate | OverlayMode::SelectionBadge => return,
        };
        self.source_code = None;
        self.engine.clear();
        self.pending = None;
        self.chip_enabled = false;
        self.copy_enabled = false;
        self.source_enabled = false;
        self.copied_flash = false;
        self.hover_chip = false;
        self.hover_copy = false;
        self.hover_source = false;
        self.requested_engine = None;
        self.llm_connection_override = None;
        self.status_hint = None;
        self.text_scroll = 0;
        self.search.clear();
        self.menu = MenuKind::Languages;
        let mark = self.current_mark();
        let visible = self.visible_items();
        self.menu_scroll = scroll_for(mark, self.active_menu_items().len(), visible);
        self.hover = mark.or((!self.languages.is_empty()).then_some(0));
        window.set_interactive(true);
        self.render_and_show(window);
        window.set_timer(LIFETIME_MS);
    }

    fn apply_picked_language(&mut self, path: &Path, mode: OverlayMode, code: &str) -> Result<()> {
        let base = self.config.clone();
        let mut edited = base.clone();
        match mode {
            OverlayMode::PickCompose => edited.general.compose_lang = code.to_string(),
            OverlayMode::PickRead => edited.general.read_lang = code.to_string(),
            OverlayMode::Translate | OverlayMode::SelectionBadge => return Ok(()),
        }
        let merged = edited.save_merged_returning(&base, path)?;
        self.detector = build_detector(&merged);
        self.system_light = is_system_light_theme();
        self.theme = Theme::load_with_system(&merged.general.theme, self.system_light);
        self.languages = enabled_languages_list(&merged);
        if !self.cli_no_auto_insert {
            self.no_auto_insert = !merged.desktop.auto_insert;
        }
        if self.no_auto_insert {
            if let Some(pending) = self.pending.as_mut() {
                pending.auto_insert = false;
            }
        }
        self.config = merged;
        self.config_mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        self.last_insert = None;
        Ok(())
    }

    fn show_notice(
        &mut self,
        window: &OverlayWindow,
        message: impl Into<String>,
        cursor: (i32, i32),
        bounds: MonitorBounds,
        timeout_ms: u32,
    ) {
        self.show_notice_with_tone(
            window,
            message,
            ViewTone::Notice,
            cursor,
            bounds,
            timeout_ms,
        );
    }

    fn show_notice_with_tone(
        &mut self,
        window: &OverlayWindow,
        message: impl Into<String>,
        tone: ViewTone,
        cursor: (i32, i32),
        bounds: MonitorBounds,
        timeout_ms: u32,
    ) {
        window.set_interactive(false);
        self.mode = OverlayMode::Translate;
        self.tone = tone;
        self.cursor = cursor;
        self.bounds = bounds;
        self.dpi_scale = self.platform.monitor_dpi_scale(Some(cursor));
        self.original.clear();
        self.original_hash = 0;
        self.translated = message.into();
        self.target.clear();
        self.source_code = None;
        self.engine.clear();
        self.pending = None;
        self.pending_ocr = None;
        self.menu = MenuKind::None;
        window.set_pending_insert_watch(false);
        self.hover = None;
        self.hover_chip = false;
        self.hover_copy = false;
        self.hover_source = false;
        self.copy_enabled = false;
        self.source_enabled = false;
        self.copied_flash = false;
        self.requested_engine = None;
        self.llm_connection_override = None;
        self.status_hint = None;
        self.text_scroll = 0;
        self.search.clear();
        self.chip_enabled = false;
        self.render_and_show(window);
        window.set_timer(timeout_ms);
    }

    fn log_diag(&self, msg: &str) {
        if self.verbose {
            eprintln!("[puptr] {msg}");
        }
    }

    fn on_hotkey(&mut self, window: &OverlayWindow) {
        self.translate_selection(window, false);
    }

    fn translate_selection(&mut self, window: &OverlayWindow, force_bubble: bool) {
        self.refresh_config(Some(window));
        let (cursor, bounds) = self.current_cursor_and_bounds();

        match self.platform.capture_selection() {
            SelectionCapture::Empty => {
                if force_bubble {
                    return;
                }
                self.log_diag("capture: empty");
                let msg = self.ui_lang().no_selection();
                self.show_notice(window, msg, cursor, bounds, EMPTY_MS);
            }
            SelectionCapture::TerminalWindow => {
                if force_bubble {
                    return;
                }
                self.log_diag("capture: terminal_window");
                let message = self.ui_lang().terminal_hint(&self.clipboard_hotkey_display);
                self.show_notice(window, message, cursor, bounds, NOTICE_MS);
            }
            SelectionCapture::Unavailable(reason) => {
                if force_bubble {
                    return;
                }
                self.log_diag(&format!("capture: unavailable ({reason})"));
                self.show_notice(window, reason, cursor, bounds, NOTICE_MS);
            }
            SelectionCapture::Text {
                text,
                window: target_window,
            } => {
                self.log_diag(&format!(
                    "capture: chars={} window_confirmed={} force_bubble={force_bubble}",
                    text.chars().count(),
                    target_window.is_some()
                ));
                let hash = text_hash(&text);
                if !force_bubble
                    && window.is_visible()
                    && self.chip_enabled
                    && self.menu == MenuKind::None
                    && self.original_hash == hash
                {
                    self.hide_popup(window);
                    return;
                }

                if let (Some(win), Some(last)) = (&target_window, &self.last_insert) {
                    if last.matches(win, hash, Instant::now()) {
                        self.log_diag("recall: 8s_cache_hit");
                        window.set_interactive(false);
                        self.mode = OverlayMode::Translate;
                        self.tone = ViewTone::Normal;
                        self.original = text;
                        self.original_hash = hash;
                        self.translated = last.translated.clone();
                        self.target = last.target.clone();
                        self.source_code = last.source.clone();
                        self.engine = last.engine.clone();
                        self.pending = None;
                        self.pending_ocr = None;
                        self.menu = MenuKind::None;
                        self.hover = None;
                        self.hover_chip = false;
                        self.hover_copy = false;
                        self.hover_source = false;
                        self.copy_enabled = true;
                        self.source_enabled = engine_menu_items(&self.config).len() > 1;
                        self.copied_flash = false;
                        self.requested_engine = None;
                        self.llm_connection_override = None;
                        self.status_hint = None;
                        self.menu_scroll = 0;
                        self.text_scroll = 0;
                        self.search.clear();
                        self.cursor = cursor;
                        self.bounds = bounds;
                        self.dpi_scale = self.platform.monitor_dpi_scale(Some(cursor));
                        self.chip_enabled = true;
                        self.render_and_show(window);
                        window.set_timer(LIFETIME_MS);
                        return;
                    }
                }

                let (compose, auto_insert, source) = match self.detector.as_ref() {
                    Some(detector) => {
                        let assessment = detector.assess(&text);
                        let source = assessment
                            .confident
                            .then(|| {
                                assessment
                                    .language
                                    .as_ref()
                                    .map(|lang| lang.code().to_string())
                            })
                            .flatten();
                        self.log_diag(&format!(
                            "assess: lang={} confident={} compose={} auto_insert={}",
                            assessment
                                .language
                                .as_ref()
                                .map_or("none", |lang| lang.code()),
                            assessment.confident,
                            assessment.compose,
                            assessment.auto_insert,
                        ));
                        (assessment.compose, assessment.auto_insert, source)
                    }
                    None => (false, false, None),
                };
                let target = if compose {
                    self.config.general.compose_lang.clone()
                } else {
                    self.config.general.read_lang.clone()
                };
                let allow_auto =
                    !force_bubble && !self.no_auto_insert && auto_insert && target_window.is_some();

                self.start_translation(
                    window,
                    text,
                    hash,
                    target,
                    source,
                    cursor,
                    bounds,
                    allow_auto,
                    target_window,
                );
            }
        }
    }

    fn on_clipboard_hotkey(&mut self, window: &OverlayWindow) {
        self.refresh_config(Some(window));
        let (cursor, bounds) = self.current_cursor_and_bounds();

        let Some(text) = Platform::clipboard(&self.platform) else {
            if let Some(img) = read_clipboard_image() {
                self.start_ocr_image(window, img);
                return;
            }
            let msg = self.ui_lang().empty_clipboard();
            self.show_notice(window, msg, cursor, bounds, NOTICE_MS);
            return;
        };

        let hash = text_hash(&text);
        if window.is_visible()
            && self.chip_enabled
            && self.menu == MenuKind::None
            && self.original_hash == hash
        {
            self.hide_popup(window);
            return;
        }

        let (compose, source) = match self.detector.as_ref() {
            Some(detector) => {
                let assessment = detector.assess(&text);
                let source = assessment
                    .confident
                    .then_some(assessment.language.map(|lang| lang.code().to_string()))
                    .flatten();
                (assessment.compose, source)
            }
            None => (false, None),
        };
        let target = if compose {
            self.config.general.compose_lang.clone()
        } else {
            self.config.general.read_lang.clone()
        };

        self.start_translation(
            window, text, hash, target, source, cursor, bounds, false, None,
        );
    }

    fn on_ocr_hotkey(&mut self, window: &OverlayWindow) {
        self.refresh_config(Some(window));
        // Прячем собственное облачко до захвата экрана, чтобы оно не попало на снимок.
        if window.is_visible() {
            self.hide_popup(window);
            std::thread::sleep(Duration::from_millis(35));
        }
        let hint = self.ui_lang().ocr_snip_hint();
        match capture_screen_region(hint) {
            Ok(Some(img)) => self.start_ocr_image(window, img),
            Ok(None) => {}
            Err(err) => {
                let (cursor, bounds) = self.current_cursor_and_bounds();
                let msg = self.ui_lang().ocr_failed(&err.to_string());
                self.show_notice(window, msg, cursor, bounds, NOTICE_MS);
            }
        }
    }

    fn start_ocr_image(&mut self, window: &OverlayWindow, img: CapturedImage) {
        let anchor = (img.anchor_x, img.anchor_y);
        let bounds = self
            .platform
            .monitor_bounds(Some(anchor))
            .unwrap_or_else(|| self.current_cursor_and_bounds().1);
        let id = self.next_id;
        self.next_id += 1;
        self.pending = None;
        self.pending_ocr = Some(id);
        self.mode = OverlayMode::Translate;
        self.tone = ViewTone::Normal;
        self.menu = MenuKind::None;
        self.original.clear();
        self.original_hash = 0;
        self.translated = self.ui_lang().ocr_recognizing().to_string();
        self.engine = "OCR".into();
        self.source_code = None;
        self.copy_enabled = false;
        self.source_enabled = false;
        self.chip_enabled = false;
        self.status_hint = None;
        self.cursor = anchor;
        self.bounds = bounds;
        self.render_and_show(window);
        window.set_timer(LIFETIME_MS);

        let preferred = self.config.general.enabled_languages.clone();
        let tx = self.ocr_tx.clone();
        let wake = window.wake_handle();
        std::thread::spawn(move || {
            let result = windows_ocr::ocr_image(&img, &preferred).map_err(|e| e.to_string());
            let _ = tx.send(OcrUpdate {
                id,
                anchor,
                bounds,
                result,
            });
            wake.wake();
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn start_translation(
        &mut self,
        window: &OverlayWindow,
        text: String,
        hash: u64,
        target: String,
        source: Option<String>,
        cursor: (i32, i32),
        bounds: MonitorBounds,
        auto_insert: bool,
        expected_window: Option<WindowIdentity>,
    ) {
        self.start_translation_with_engine(
            window,
            text,
            hash,
            target,
            source,
            cursor,
            bounds,
            auto_insert,
            expected_window,
            None,
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn start_translation_with_engine(
        &mut self,
        window: &OverlayWindow,
        text: String,
        hash: u64,
        target: String,
        source: Option<String>,
        cursor: (i32, i32),
        bounds: MonitorBounds,
        auto_insert: bool,
        expected_window: Option<WindowIdentity>,
        engine_override: Option<String>,
        llm_connection_override: Option<String>,
    ) {
        self.mode = OverlayMode::Translate;
        self.tone = ViewTone::Loading;
        self.pending_ocr = None;
        self.original = text;
        self.original_hash = hash;
        self.translated = self.ui_lang().translating().into();
        self.target = target;
        self.source_code = source;
        self.requested_engine = engine_override.clone();
        self.llm_connection_override = llm_connection_override.clone();
        self.engine = engine_override
            .clone()
            .or_else(|| self.config.engine.order.first().cloned())
            .unwrap_or_default();
        self.menu = MenuKind::None;
        self.hover = None;
        self.hover_chip = false;
        self.hover_copy = false;
        self.hover_source = false;
        self.copy_enabled = false;
        self.source_enabled = engine_menu_items(&self.config).len() > 1;
        self.copied_flash = false;
        self.status_hint = None;
        self.menu_scroll = 0;
        self.text_scroll = 0;
        self.search.clear();
        self.cursor = cursor;
        self.bounds = bounds;
        self.dpi_scale = self.platform.monitor_dpi_scale(Some(cursor));
        self.chip_enabled = true;
        window.set_interactive(false);

        let id = self.next_id;
        self.next_id += 1;
        self.pending = Some(PendingJob {
            id,
            auto_insert,
            expected_window,
        });
        window.set_pending_insert_watch(auto_insert);

        if auto_insert {
            // При автовставке не показываем облачко «Перевод…», чтобы не перекрывать поле ввода.
            window.kill_timer();
            window.hide();
        } else {
            self.render_and_show(window);
            window.set_timer(LIFETIME_MS);
        }

        let mut job_config = self.config.clone();
        if let Some(conn_id) = llm_connection_override {
            if job_config.engine.llm.connections.contains_key(&conn_id) {
                job_config.engine.llm.active = conn_id;
            }
        }
        self.worker.translate(Job {
            id,
            text: self.original.clone(),
            target: self.target.clone(),
            config: job_config,
            engine_override,
        });
    }

    fn on_user_signal(&mut self, window: &OverlayWindow) {
        while let Ok(ocr_upd) = self.ocr_rx.try_recv() {
            if self.pending_ocr != Some(ocr_upd.id) {
                continue;
            }
            self.pending_ocr = None;
            match ocr_upd.result {
                Ok(out) => {
                    let text = out.text.trim().to_string();
                    if text.is_empty() {
                        let msg = self.ui_lang().ocr_no_text();
                        self.show_notice(window, msg, ocr_upd.anchor, ocr_upd.bounds, NOTICE_MS);
                        continue;
                    }
                    let ocr_primary = out
                        .lang_tag
                        .split(['-', '_'])
                        .next()
                        .map(str::to_lowercase)
                        .filter(|s| !s.is_empty());
                    let (compose, detected_source) = match self.detector.as_ref() {
                        Some(detector) => {
                            let assessment = detector.assess(&text);
                            let source = assessment
                                .confident
                                .then_some(assessment.language.map(|lang| lang.code().to_string()))
                                .flatten();
                            (assessment.compose, source)
                        }
                        None => (false, None),
                    };
                    let source = detected_source.or(ocr_primary);
                    let target = if compose {
                        self.config.general.compose_lang.clone()
                    } else {
                        self.config.general.read_lang.clone()
                    };
                    let hash = text_hash(&text);
                    self.start_translation(
                        window,
                        text,
                        hash,
                        target,
                        source,
                        ocr_upd.anchor,
                        ocr_upd.bounds,
                        false,
                        None,
                    );
                }
                Err(err) => {
                    let msg = self.ui_lang().ocr_failed(&err);
                    self.show_notice(window, msg, ocr_upd.anchor, ocr_upd.bounds, NOTICE_MS);
                }
            }
        }

        while let Ok(update) = self.updates_rx.try_recv() {
            let Some(pending) = self.pending.as_ref() else {
                continue;
            };
            if update.id != pending.id {
                continue;
            }
            let pending = self.pending.take().unwrap();
            window.set_pending_insert_watch(false);
            self.refresh_config(Some(window));

            match update.result {
                Ok(TranslationOutput {
                    translated,
                    engine,
                    fallback_from,
                }) => {
                    let lang = self.ui_lang();
                    let allow_auto = pending.auto_insert && !self.no_auto_insert;
                    self.log_diag(&format!(
                        "translate: ok engine={engine} out_chars={} auto_insert={allow_auto} fallback={}",
                        translated.chars().count(),
                        fallback_from.is_some()
                    ));
                    let mut fallback_notice: Option<String> = fallback_from
                        .as_ref()
                        .map(|(primary, reason)| lang.fallback_notice(primary, reason, &engine));
                    if allow_auto {
                        if let Some(expected_window) = pending.expected_window {
                            match guarded_insert_reason(
                                &self.platform,
                                &self.original,
                                &translated,
                                &expected_window,
                            ) {
                                Ok(InsertOutcome::Inserted) => {
                                    self.log_diag("insert: ok");
                                    self.last_insert = Some(LastInsert {
                                        window: expected_window,
                                        text_hash: self.original_hash,
                                        at: Instant::now(),
                                        translated,
                                        target: self.target.clone(),
                                        source: self.source_code.clone(),
                                        engine,
                                    });
                                    self.hide_popup(window);
                                    continue;
                                }
                                Ok(InsertOutcome::Declined(reason)) => {
                                    self.log_diag(&format!("insert: declined={reason}"));
                                    // Не перезаписываем буфер при отказе автовставки —
                                    // пользователь мог скопировать что-то важное параллельно.
                                    fallback_notice =
                                        Some(lang.auto_insert_declined(reason, false));
                                }
                                Err(err) => {
                                    self.log_diag(&format!("insert: paste_err={err}"));
                                    fallback_notice =
                                        Some(lang.auto_insert_declined("paste", false));
                                }
                            }
                        }
                    }
                    self.translated = translated;
                    self.engine = engine;
                    self.text_scroll = 0;
                    self.copy_enabled = true;
                    self.source_enabled =
                        !self.original.is_empty() && engine_menu_items(&self.config).len() > 1;
                    self.copied_flash = false;
                    self.tone = if fallback_notice.is_some() {
                        ViewTone::Notice
                    } else {
                        ViewTone::Normal
                    };
                    self.status_hint = fallback_notice;
                }
                Err(message) => {
                    self.log_diag(&format!("translate: err ({message})"));
                    self.translated = self.ui_lang().translate_error(&message);
                    if self.engine.is_empty() {
                        self.engine = self.requested_engine.clone().unwrap_or_default();
                    }
                    self.copy_enabled = false;
                    self.source_enabled =
                        !self.original.is_empty() && engine_menu_items(&self.config).len() > 1;
                    self.copied_flash = false;
                    self.tone = ViewTone::Error;
                    self.status_hint = None;
                }
            }
            self.render_and_show(window);
            window.set_timer(LIFETIME_MS);
        }
    }

    fn on_click(&mut self, window: &OverlayWindow, x: i32, y: i32, right: bool) {
        if self.mode == OverlayMode::SelectionBadge {
            self.hide_popup(window);
            if !right {
                self.on_hotkey(window);
            }
            return;
        }
        if right {
            self.hide_popup(window);
            return;
        }

        let (fx, fy) = (x as f64, y as f64);
        if self.source_enabled && !self.original.is_empty() && self.layout.source.contains(fx, fy) {
            self.toggle_menu(window, MenuKind::Engines);
            return;
        }

        if self.copy_enabled && self.layout.copy.contains(fx, fy) {
            if Platform::clipboard_set(&self.platform, &self.translated).is_ok() {
                self.copied_flash = true;
                self.render_and_show(window);
                window.set_copied_timer(COPIED_BADGE_MS);
                window.set_timer(LIFETIME_MS);
            }
            return;
        }

        if self.chip_enabled && self.layout.chip.contains(fx, fy) {
            self.toggle_menu(window, MenuKind::Languages);
            return;
        }

        if self.menu != MenuKind::None {
            if let Some(rel) = self
                .layout
                .items
                .iter()
                .position(|rect| rect.contains(fx, fy))
            {
                let index = self.menu_scroll + rel;
                self.accept_menu_index(window, index);
                return;
            }
        }

        self.hide_popup(window);
    }

    fn toggle_menu(&mut self, window: &OverlayWindow, kind: MenuKind) {
        self.search.clear();
        if self.menu == kind {
            self.menu = MenuKind::None;
            self.hover = None;
            self.menu_scroll = 0;
            window.set_interactive(false);
        } else {
            self.menu = kind;
            let items = self.active_menu_items();
            let mark = self.current_mark();
            let visible = self.visible_items();
            self.menu_scroll = scroll_for(mark, items.len(), visible);
            self.hover = mark.or((!items.is_empty()).then_some(0));
            window.set_interactive(true);
        }
        self.render_and_show(window);
        window.set_timer(LIFETIME_MS);
    }

    fn accept_menu_index(&mut self, window: &OverlayWindow, index: usize) {
        let menu_kind = self.menu;
        let items = self.active_menu_items();
        let Some((code, _)) = items.get(index).cloned() else {
            return;
        };
        self.menu = MenuKind::None;
        self.hover = None;
        self.menu_scroll = 0;
        self.search.clear();
        window.set_interactive(false);

        if menu_kind == MenuKind::Engines {
            if code == "action:goldendict" {
                let text = self.original.clone();
                let cursor = self.cursor;
                let bounds = self.bounds;
                match open_in_goldendict(&self.config.desktop.goldendict_path, &text) {
                    Ok(()) => self.hide_popup(window),
                    Err(err) => self.show_notice_with_tone(
                        window,
                        err.to_string(),
                        ViewTone::Error,
                        cursor,
                        bounds,
                        NOTICE_MS,
                    ),
                }
                return;
            }
            let text = self.original.clone();
            let hash = self.original_hash;
            let target = self.target.clone();
            let source = self.source_code.clone();
            let cursor = self.cursor;
            let bounds = self.bounds;
            let (engine_id, llm_conn) = if let Some(conn_id) = code.strip_prefix("llm:") {
                ("llm".to_string(), Some(conn_id.to_string()))
            } else {
                (code, None)
            };
            self.start_translation_with_engine(
                window,
                text,
                hash,
                target,
                source,
                cursor,
                bounds,
                false,
                None,
                Some(engine_id),
                llm_conn,
            );
            return;
        }

        if self.mode != OverlayMode::Translate {
            let picked_mode = self.mode;
            if let Err(err) = self.apply_picked_language(&config::config_path(), picked_mode, &code)
            {
                let (cursor, bounds) = self.current_cursor_and_bounds();
                self.show_notice_with_tone(
                    window,
                    format!("Не удалось сохранить язык: {err}"),
                    ViewTone::Error,
                    cursor,
                    bounds,
                    NOTICE_MS,
                );
            } else {
                self.hide_popup(window);
            }
            return;
        }
        if code != self.target {
            let text = self.original.clone();
            let hash = self.original_hash;
            let source = self.source_code.clone();
            let cursor = self.cursor;
            let bounds = self.bounds;
            let engine_override = self.requested_engine.clone();
            let llm_override = self.llm_connection_override.clone();
            self.start_translation_with_engine(
                window,
                text,
                hash,
                code,
                source,
                cursor,
                bounds,
                false,
                None,
                engine_override,
                llm_override,
            );
        } else {
            self.render_and_show(window);
            window.set_timer(LIFETIME_MS);
        }
    }

    fn select_menu_index(&mut self, window: &OverlayWindow, index: usize) {
        let total = self.active_menu_items().len();
        if total == 0 {
            return;
        }
        let index = index.min(total - 1);
        let visible = self.visible_items();
        self.hover = Some(index);
        self.menu_scroll = scroll_to_show(index, self.menu_scroll, visible, total);
        self.render_and_show(window);
        window.set_timer(LIFETIME_MS);
    }

    fn on_key_down(&mut self, window: &OverlayWindow, key: OverlayKey) {
        self.cancel_pending_auto_insert(window);
        if self.menu == MenuKind::None {
            if key == OverlayKey::Escape {
                self.hide_popup(window);
            }
            return;
        }

        let total = self.active_menu_items().len();
        match key {
            OverlayKey::Up if total > 0 => {
                let current = self.hover.unwrap_or(0);
                self.select_menu_index(window, current.saturating_sub(1));
            }
            OverlayKey::Down if total > 0 => {
                let current = self.hover.unwrap_or(0);
                self.select_menu_index(window, (current + 1).min(total - 1));
            }
            OverlayKey::PageUp if total > 0 => {
                let current = self.hover.unwrap_or(0);
                let step = self.visible_items();
                self.select_menu_index(window, current.saturating_sub(step));
            }
            OverlayKey::PageDown if total > 0 => {
                let current = self.hover.unwrap_or(0);
                let step = self.visible_items();
                self.select_menu_index(window, (current + step).min(total - 1));
            }
            OverlayKey::Home if total > 0 => self.select_menu_index(window, 0),
            OverlayKey::End if total > 0 => self.select_menu_index(window, total - 1),
            OverlayKey::Enter => {
                if let Some(idx) = self.hover {
                    self.accept_menu_index(window, idx);
                }
            }
            OverlayKey::Escape => {
                if !self.search.is_empty() {
                    self.search.clear();
                    self.render_and_show(window);
                    window.set_timer(LIFETIME_MS);
                } else if self.mode != OverlayMode::Translate {
                    self.hide_popup(window);
                } else {
                    self.menu = MenuKind::None;
                    self.hover = None;
                    self.menu_scroll = 0;
                    window.set_interactive(false);
                    self.render_and_show(window);
                    window.set_timer(LIFETIME_MS);
                }
            }
            OverlayKey::Backspace if self.search.pop().is_some() => {
                let items = self.active_menu_items();
                if let Some(idx) = find_language(&items, &self.search) {
                    self.select_menu_index(window, idx);
                } else {
                    self.render_and_show(window);
                    window.set_timer(LIFETIME_MS);
                }
            }
            _ => {}
        }
    }

    fn on_char(&mut self, window: &OverlayWindow, ch: char) {
        if self.menu == MenuKind::None || ch.is_control() {
            return;
        }
        self.search.push(ch);
        let items = self.active_menu_items();
        if let Some(idx) = find_language(&items, &self.search) {
            self.select_menu_index(window, idx);
        } else {
            self.render_and_show(window);
            window.set_timer(LIFETIME_MS);
        }
    }

    fn on_move(&mut self, window: &OverlayWindow, x: i32, y: i32) {
        if self.mode == OverlayMode::SelectionBadge {
            if !self.badge_hovered {
                self.badge_hovered = true;
                self.render_selection_badge_window(window);
            }
            window.set_timer(BADGE_LIFETIME_MS);
            return;
        }
        let (fx, fy) = (x as f64, y as f64);
        let next_chip = self.chip_enabled && self.layout.chip.contains(fx, fy);
        let next_copy = self.copy_enabled && self.layout.copy.contains(fx, fy);
        let next_source = self.source_enabled && self.layout.source.contains(fx, fy);
        let next_hover = if self.menu != MenuKind::None {
            self.layout
                .items
                .iter()
                .position(|rect| rect.contains(fx, fy))
                .map(|rel| self.menu_scroll + rel)
        } else {
            None
        };
        if next_chip != self.hover_chip
            || next_copy != self.hover_copy
            || next_source != self.hover_source
            || next_hover != self.hover
        {
            self.hover_chip = next_chip;
            self.hover_copy = next_copy;
            self.hover_source = next_source;
            self.hover = next_hover;
            self.render_and_show(window);
        }
        window.set_timer(LIFETIME_MS);
    }

    fn on_wheel(&mut self, window: &OverlayWindow, delta: i32) {
        if delta == 0 {
            return;
        }
        if self.menu != MenuKind::None {
            let steps = if delta > 0 { -1 } else { 1 };
            let visible = self.visible_items();
            let max_scroll = self.active_menu_items().len().saturating_sub(visible);
            let next = (self.menu_scroll as i32 + steps).clamp(0, max_scroll as i32) as usize;
            if next != self.menu_scroll {
                self.menu_scroll = next;
                self.render_and_show(window);
            }
            window.set_timer(LIFETIME_MS);
            return;
        }

        if self.layout.text_total_lines > self.layout.text_visible_lines {
            let steps = if delta > 0 { -3 } else { 3 };
            let max_scroll = self
                .layout
                .text_total_lines
                .saturating_sub(self.layout.text_visible_lines);
            let next = (self.text_scroll as i32 + steps).clamp(0, max_scroll as i32) as usize;
            if next != self.text_scroll {
                self.text_scroll = next;
                self.render_and_show(window);
            }
            window.set_timer(LIFETIME_MS);
        }
    }

    fn hide_popup(&mut self, window: &OverlayWindow) {
        self.mode = OverlayMode::Translate;
        self.tone = ViewTone::Normal;
        self.pending = None;
        self.pending_ocr = None;
        self.menu = MenuKind::None;
        self.hover = None;
        self.hover_chip = false;
        self.hover_copy = false;
        self.hover_source = false;
        self.source_enabled = false;
        self.copied_flash = false;
        self.badge_hovered = false;
        self.requested_engine = None;
        self.llm_connection_override = None;
        self.status_hint = None;
        self.text_scroll = 0;
        self.search.clear();
        window.set_pending_insert_watch(false);
        window.set_badge_visible(false);
        window.kill_timer();
        window.hide();
    }

    fn on_mouse_down(&mut self, window: &OverlayWindow, x: i32, y: i32) {
        self.disarm_circle_gesture(window);
        // Клик по нашему же окну облачка/значка не должен сбрасывать его до WM_LBUTTONUP.
        if window.contains_screen_point(x, y) {
            self.mouse_down_snapshot = None;
            return;
        }
        self.cancel_pending_auto_insert(window);
        if window.is_visible() {
            self.hide_popup(window);
        }
        if !self.config.desktop.selection_icon && !self.config.desktop.circle_gesture {
            return;
        }
        self.mouse_down_snapshot = self
            .platform
            .foreground_window_info()
            .map(|info| (info.hwnd, info.rect));
    }

    fn on_mouse_select(&mut self, window: &OverlayWindow, x: i32, y: i32) {
        self.cancel_pending_auto_insert(window);
        if !self.config.desktop.selection_icon && !self.config.desktop.circle_gesture {
            return;
        }
        // Не перебиваем открытое облачко перевода или пикер языка.
        if window.is_visible() && self.mode != OverlayMode::SelectionBadge {
            return;
        }
        let Some(info) = self.platform.foreground_window_info() else {
            return;
        };
        if is_ignored_selection_target(&info.class, &info.title) {
            return;
        }
        // Если окно сдвинулось или изменило размер за время зажатия — это перетаскивание окна,
        // а не выделение текста.
        if let Some((down_hwnd, down_rect)) = self.mouse_down_snapshot.take() {
            if down_hwnd == info.hwnd && down_rect != info.rect {
                return;
            }
        }
        // Курсор отпущен вне границ активного окна — пропускаем.
        if x < info.rect.0 || x > info.rect.2 || y < info.rect.1 || y > info.rect.3 {
            return;
        }

        if self.config.desktop.circle_gesture {
            self.circle_gesture.arm(info.hwnd, (x, y), Instant::now());
            window.set_gesture_armed(true);
        }
        if !self.config.desktop.selection_icon {
            return;
        }

        let bounds = self
            .platform
            .monitor_bounds(Some((x, y)))
            .unwrap_or(self.bounds);
        self.mode = OverlayMode::SelectionBadge;
        self.cursor = (x, y);
        self.bounds = bounds;
        self.dpi_scale = self.platform.monitor_dpi_scale(Some((x, y)));
        self.badge_hovered = false;
        self.pending = None;
        self.menu = MenuKind::None;
        window.set_interactive(false);
        window.set_badge_visible(true);
        self.render_selection_badge_window(window);
        window.set_timer(BADGE_LIFETIME_MS);
    }

    fn on_mouse_move(&mut self, window: &OverlayWindow, x: i32, y: i32) {
        if !self.config.desktop.circle_gesture {
            self.disarm_circle_gesture(window);
            return;
        }
        match self.circle_gesture.push_point(x, y, Instant::now()) {
            CircleOutcome::Idle => {}
            CircleOutcome::Expired => {
                window.set_gesture_armed(false);
            }
            CircleOutcome::Triggered => {
                let armed_hwnd = self.circle_gesture.armed_hwnd();
                self.disarm_circle_gesture(window);
                let Some(info) = self.platform.foreground_window_info() else {
                    return;
                };
                if info.hwnd != armed_hwnd {
                    return;
                }
                if self.mode == OverlayMode::SelectionBadge && window.is_visible() {
                    self.hide_popup(window);
                }
                self.log_diag("gesture: circle triggered");
                self.translate_selection(window, true);
            }
        }
    }

    fn render_selection_badge_window(&mut self, window: &OverlayWindow) {
        self.refresh_system_theme();
        let (w, h, pixels) =
            render_selection_badge(&self.theme, self.dpi_scale, self.badge_hovered);
        let offset_x = (14.0 * self.dpi_scale).round() as i32;
        let offset_y = (42.0 * self.dpi_scale).round() as i32;
        let min_x = self.bounds.x + EDGE_MARGIN;
        let max_x = (self.bounds.x + self.bounds.width - w as i32 - EDGE_MARGIN).max(min_x);
        let min_y = self.bounds.y + EDGE_MARGIN;
        let max_y = (self.bounds.y + self.bounds.height - h as i32 - EDGE_MARGIN).max(min_y);
        let left = (self.cursor.0 + offset_x).clamp(min_x, max_x);
        let top = if self.cursor.1 - offset_y >= min_y {
            self.cursor.1 - offset_y
        } else {
            (self.cursor.1 + offset_x).min(max_y)
        };
        let _ = window.show_frame(
            left,
            top,
            LayeredFrame {
                width: w,
                height: h,
                bgra_premultiplied: &pixels,
            },
        );
    }

    fn active_menu_items(&self) -> Vec<(String, String)> {
        match self.menu {
            MenuKind::None => Vec::new(),
            MenuKind::Languages => self.languages.clone(),
            MenuKind::Engines => engine_menu_items(&self.config),
        }
    }

    fn current_engine_menu_id(&self) -> String {
        let eng = if !self.engine.is_empty() {
            self.engine.as_str()
        } else {
            self.requested_engine.as_deref().unwrap_or("")
        };
        if eng == "llm" {
            let conn = self
                .llm_connection_override
                .as_deref()
                .filter(|id| self.config.engine.llm.connections.contains_key(*id))
                .unwrap_or(self.config.engine.llm.active.as_str());
            if !conn.is_empty() {
                return format!("llm:{conn}");
            }
        }
        eng.to_string()
    }

    fn current_mark(&self) -> Option<usize> {
        let items = self.active_menu_items();
        match self.menu {
            MenuKind::None => None,
            MenuKind::Languages => items.iter().position(|(code, _)| code == &self.target),
            MenuKind::Engines => {
                let current = self.current_engine_menu_id();
                items.iter().position(|(id, _)| id == &current)
            }
        }
    }

    fn visible_items(&self) -> usize {
        MAX_VISIBLE_ITEMS.min(self.active_menu_items().len().max(1))
    }

    fn search_hint(&self) -> Option<String> {
        if self.menu != MenuKind::None && !self.search.is_empty() {
            let items = self.active_menu_items();
            let found = find_language(&items, &self.search).is_some();
            Some(self.ui_lang().search_hint(&self.search, found))
        } else {
            None
        }
    }

    fn render_and_show(&mut self, window: &OverlayWindow) {
        self.refresh_system_theme();
        let lang = self.ui_lang();
        let copy_label = if self.copy_enabled {
            Some(if self.copied_flash {
                lang.copied().into()
            } else {
                lang.copy().into()
            })
        } else {
            None
        };
        let hint = self
            .search_hint()
            .or_else(|| self.status_hint.clone())
            .or_else(|| {
                if !self.config.general.hints {
                    None
                } else if self.mode != OverlayMode::Translate {
                    Some(lang.pick_hint().into())
                } else if self.menu != MenuKind::None {
                    Some(lang.menu_hint().into())
                } else if self.chip_enabled {
                    Some(lang.bubble_hint(&self.hotkey_display))
                } else {
                    None
                }
            });
        let margin = (EDGE_MARGIN as f32 * self.dpi_scale).round() as i32;
        let engine_label = self.engine_display_label(&self.engine);
        let menu_items = (self.menu != MenuKind::None).then(|| self.active_menu_items());
        let view = View {
            text: self.translated.clone(),
            source: source_label(&engine_label, self.source_code.as_deref()),
            chip: self.chip_enabled.then(|| self.target.clone()),
            copy: copy_label,
            copied: self.copied_flash,
            hover_chip: self.hover_chip,
            hover_copy: self.hover_copy,
            hover_source: self.hover_source,
            menu: menu_items,
            hint,
            hover: self.hover,
            mark: self.current_mark(),
            scroll: self.menu_scroll,
            visible: self.visible_items(),
            text_scroll: self.text_scroll,
            max_height: Some((self.bounds.height - margin * 2).max(160) as f32),
            scale: self.dpi_scale,
            tone: self.tone,
        };
        let (panel, layout) = self.renderer.render_panel(&view, &self.theme);
        self.layout = layout;
        let (x, y) = place_in_bounds(self.cursor, (panel.width, panel.height), self.bounds);
        let _ = window.show_frame(
            x,
            y,
            LayeredFrame {
                width: panel.width,
                height: panel.height,
                bgra_premultiplied: &panel.pixels,
            },
        );
    }
}

fn tray_tooltip_localized(lang: UiLang, hotkey: &str, no_auto_insert: bool) -> String {
    match (lang, no_auto_insert) {
        (UiLang::Ru, true) => format!("puptr · {hotkey} · только облачко"),
        (UiLang::Ru, false) => format!("puptr · {hotkey} · автовставка"),
        (UiLang::En, true) => format!("puptr · {hotkey} · bubble only"),
        (UiLang::En, false) => format!("puptr · {hotkey} · auto-insert"),
        (UiLang::Uk, true) => format!("puptr · {hotkey} · лише хмарка"),
        (UiLang::Uk, false) => format!("puptr · {hotkey} · автовставка"),
    }
}

#[cfg(test)]
fn tray_tooltip(hotkey: &str, no_auto_insert: bool) -> String {
    tray_tooltip_localized(UiLang::Ru, hotkey, no_auto_insert)
}

fn build_detector(config: &Config) -> Option<Detector> {
    Detector::with_languages(
        &config.general.native_lang,
        &config.general.enabled_languages,
    )
}

fn enabled_languages_list(config: &Config) -> Vec<(String, String)> {
    lang::enabled_languages(&config.general.enabled_languages)
        .map(|(code, name)| (code.to_string(), name.to_string()))
        .collect()
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn scroll_for(mark: Option<usize>, total: usize, visible: usize) -> usize {
    match mark {
        Some(index) if index >= visible => (index + 1)
            .saturating_sub(visible)
            .min(total.saturating_sub(visible)),
        _ => 0,
    }
}

fn scroll_to_show(index: usize, scroll: usize, visible: usize, total: usize) -> usize {
    let max_scroll = total.saturating_sub(visible);
    if index < scroll {
        index.min(max_scroll)
    } else if index >= scroll + visible {
        (index + 1 - visible).min(max_scroll)
    } else {
        scroll
    }
}

fn find_language(languages: &[(String, String)], needle: &str) -> Option<usize> {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return None;
    }
    languages.iter().position(|(code, name)| {
        code.to_lowercase().starts_with(&needle) || name.to_lowercase().starts_with(&needle)
    })
}

/// Отрендерить компактный плавающий значок-облачко (premultiplied BGRA) для перевода мышью.
fn render_selection_badge(theme: &Theme, dpi_scale: f32, hovered: bool) -> (u32, u32, Vec<u8>) {
    let scale = dpi_scale.clamp(1.0, 3.0);
    let icon_scale = if scale >= 1.75 { 2usize } else { 1usize };
    let icon_dim = 32 * icon_scale;
    let pad = (5.0 * scale).round() as usize;
    let margin = (4.0 * scale).round() as usize;
    let card_dim = icon_dim + pad * 2;
    let total = card_dim + margin * 2;
    let mut bgra = vec![0u8; total * total * 4];

    let card_x = margin as f32;
    let card_y = margin as f32;
    let half = card_dim as f32 * 0.5;
    let cx = card_x + half - 0.5;
    let cy = card_y + half - 0.5;
    let radius = (10.0 * scale).min(half);

    let bg = theme.bg;
    let border = if hovered && theme.accent.3 > 0 {
        theme.accent
    } else if theme.border_outer.3 > 0 {
        theme.border_outer
    } else {
        (255, 255, 255, 55)
    };

    let sdf_rrect = |px: f32, py: f32, cx: f32, cy: f32, hw: f32, r: f32| -> f32 {
        let qx = (px - cx).abs() - hw + r;
        let qy = (py - cy).abs() - hw + r;
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
    };

    for y in 0..total {
        for x in 0..total {
            let fx = x as f32;
            let fy = y as f32;
            let d = sdf_rrect(fx, fy, cx, cy, half, radius);
            let sd = sdf_rrect(fx, fy - 1.5 * scale, cx, cy, half, radius);

            let mut out_r = 0.0f32;
            let mut out_g = 0.0f32;
            let mut out_b = 0.0f32;
            let mut out_a = 0.0f32;

            // Мягкая тень под кнопкой.
            let shadow_spread = (margin as f32).max(2.0);
            if sd > -1.0 && sd < shadow_spread {
                let t = (1.0 - (sd.max(0.0) / shadow_spread)).clamp(0.0, 1.0);
                out_a = t * t * 0.32;
            }

            // Тело скруглённой кнопки и тонкая рамка.
            let fill_cov = (0.5 - d).clamp(0.0, 1.0);
            if fill_cov > 0.0 {
                let border_w = (1.25 * scale).max(1.0);
                let is_border = d > -border_w;
                let (sr, sg, sb, sa_u8) = if is_border {
                    border
                } else if hovered {
                    (
                        bg.0.saturating_add(10),
                        bg.1.saturating_add(10),
                        bg.2.saturating_add(14),
                        bg.3.max(242),
                    )
                } else {
                    (bg.0, bg.1, bg.2, bg.3.max(235))
                };
                let sa = (sa_u8 as f32 / 255.0) * fill_cov;
                let inv = 1.0 - sa;
                out_r = sr as f32 * sa + out_r * inv;
                out_g = sg as f32 * sa + out_g * inv;
                out_b = sb as f32 * sa + out_b * inv;
                out_a = sa + out_a * inv;
            }

            if out_a > 0.0 {
                let idx = (y * total + x) * 4;
                bgra[idx] = out_b.round().clamp(0.0, 255.0) as u8;
                bgra[idx + 1] = out_g.round().clamp(0.0, 255.0) as u8;
                bgra[idx + 2] = out_r.round().clamp(0.0, 255.0) as u8;
                bgra[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    // Поверх накладываем наш чёткий пиксель-арт спрайт облачка (1:1 без сглаживания).
    let sprite = app_icon_rgba(icon_scale);
    let ox = margin + pad;
    let oy = margin + pad;
    for sy in 0..icon_dim {
        for sx in 0..icon_dim {
            let sidx = (sy * icon_dim + sx) * 4;
            let sa = sprite[sidx + 3];
            if sa == 0 {
                continue;
            }
            let sr = sprite[sidx] as f32;
            let sg = sprite[sidx + 1] as f32;
            let sb = sprite[sidx + 2] as f32;
            let a = sa as f32 / 255.0;
            let didx = ((oy + sy) * total + (ox + sx)) * 4;
            let inv = 1.0 - a;
            bgra[didx] = (sb * a + bgra[didx] as f32 * inv).round().clamp(0.0, 255.0) as u8;
            bgra[didx + 1] = (sg * a + bgra[didx + 1] as f32 * inv)
                .round()
                .clamp(0.0, 255.0) as u8;
            bgra[didx + 2] = (sr * a + bgra[didx + 2] as f32 * inv)
                .round()
                .clamp(0.0, 255.0) as u8;
            bgra[didx + 3] = (a * 255.0 + bgra[didx + 3] as f32 * inv)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }

    (total as u32, total as u32, bgra)
}

/// Пункты выпадающего списка движков по клику на бейдж в шапке облачка.
///
/// Возвращает `(идентификатор, подпись)`. Для подключений нейросети используется
/// ключ вида `llm:<connection_id>`, чтобы можно было переключаться между
/// несколькими LLM-провайдерами (например, OpenCode Go, Ollama, OpenAI),
/// а также `mozhi` и `google`.
pub(crate) fn engine_menu_items(config: &Config) -> Vec<(String, String)> {
    let mut items: Vec<(String, String)> = Vec::new();
    let mut push_unique = |id: String, label: String| {
        if !items.iter().any(|(existing, _)| existing == &id) {
            items.push((id, label));
        }
    };

    let format_conn = |id: &str, conn: &config::LlmConnection| -> String {
        let name = if !conn.label.trim().is_empty() {
            conn.label.trim()
        } else if !conn.provider.trim().is_empty() {
            conn.provider.trim()
        } else {
            id
        };
        if conn.model.trim().is_empty() {
            name.to_string()
        } else {
            format!("{name} ({})", conn.model.trim())
        }
    };

    let has_stardict_dicts =
        !stardict::discover_dictionaries(&config.engine.stardict.dirs).is_empty();
    let include_libretranslate = config.engine.order.iter().any(|id| id == "libretranslate")
        || !config.engine.libretranslate.is_default();
    let include_stardict =
        config.engine.order.iter().any(|id| id == "stardict") || has_stardict_dicts;

    let mut push_engine = |id: &str| match id {
        "llm" => {
            // Активное подключение LLM ставим первым, остальные — следом.
            let active_id = config.engine.llm.active.as_str();
            if let Some(conn) = config.engine.llm.connections.get(active_id) {
                push_unique(format!("llm:{active_id}"), format_conn(active_id, conn));
            }
            for (conn_id, conn) in &config.engine.llm.connections {
                push_unique(format!("llm:{conn_id}"), format_conn(conn_id, conn));
            }
        }
        "mozhi" => push_unique("mozhi".into(), "Mozhi".into()),
        "google" => push_unique("google".into(), "Google Translate".into()),
        "libretranslate" if include_libretranslate => {
            push_unique("libretranslate".into(), "LibreTranslate".into());
        }
        "stardict" if include_stardict => {
            push_unique("stardict".into(), "StarDict".into());
        }
        _ => {}
    };

    for id in &config.engine.order {
        push_engine(id);
    }
    for &id in config::ENGINE_IDS {
        push_engine(id);
    }
    if find_goldendict(&config.desktop.goldendict_path).is_some() {
        push_unique("action:goldendict".into(), "GoldenDict ↗".into());
    }
    items
}

/// Подпись в шапке облачка: фактический движок и язык-источник.
pub(crate) fn source_label(engine: &str, source: Option<&str>) -> Option<String> {
    match (engine.trim(), source.filter(|code| !code.trim().is_empty())) {
        ("", None) => None,
        ("", Some(code)) => Some(code.to_string()),
        (engine, None) => Some(engine.to_string()),
        (engine, Some(code)) => Some(format!("{engine} · {code}")),
    }
}

/// Разместить облачко над курсором (или под ним у верхнего края) в границах монитора.
pub(crate) fn place_in_bounds(
    cursor: (i32, i32),
    size: (u32, u32),
    bounds: MonitorBounds,
) -> (i32, i32) {
    let width = size.0 as i32;
    let height = size.1 as i32;
    let min_x = bounds.x + EDGE_MARGIN;
    let max_x = (bounds.x + bounds.width - width - EDGE_MARGIN).max(min_x);
    let left = (cursor.0 - width / 2).clamp(min_x, max_x);

    let above = cursor.1 - height - GAP;
    let min_y = bounds.y + EDGE_MARGIN;
    let max_y = (bounds.y + bounds.height - height - EDGE_MARGIN).max(min_y);
    let top = if above >= min_y {
        above
    } else {
        (cursor.1 + GAP).min(max_y)
    };
    (left, top)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

    struct FakeInsertBackend {
        window: Mutex<Option<WindowIdentity>>,
        clipboard: Mutex<Option<String>>,
        calls: Mutex<Vec<&'static str>>,
        flip_window_after_set: bool,
        tamper_clipboard: bool,
        fail_paste: bool,
    }

    impl FakeInsertBackend {
        fn with(window: Option<WindowIdentity>, prev_clipboard: Option<&str>) -> Self {
            Self {
                window: Mutex::new(window),
                clipboard: Mutex::new(prev_clipboard.map(str::to_string)),
                calls: Mutex::new(Vec::new()),
                flip_window_after_set: false,
                tamper_clipboard: false,
                fail_paste: false,
            }
        }
    }

    impl InsertBackend for FakeInsertBackend {
        fn active_window(&self) -> Option<WindowIdentity> {
            self.window.lock().unwrap().clone()
        }

        fn clipboard(&self) -> Option<String> {
            self.clipboard.lock().unwrap().clone()
        }

        fn clipboard_set_private(&self, text: &str) -> Result<()> {
            self.calls.lock().unwrap().push("set");
            *self.clipboard.lock().unwrap() = if self.tamper_clipboard {
                Some("hijacked".into())
            } else {
                Some(text.to_string())
            };
            if self.flip_window_after_set {
                *self.window.lock().unwrap() = Some(WindowIdentity::new(
                    "0x999".into(),
                    2,
                    "Other".into(),
                    Some("Notepad|0x2".into()),
                ));
            }
            Ok(())
        }

        fn paste_once(&self) -> Result<()> {
            self.calls.lock().unwrap().push("paste");
            if self.fail_paste {
                bail!("simulated paste failure");
            }
            Ok(())
        }

        fn restore_clipboard(&self, inserted: &str, previous: &str) {
            self.calls.lock().unwrap().push("restore");
            let mut guard = self.clipboard.lock().unwrap();
            if guard.as_deref() == Some(inserted) {
                *guard = Some(previous.to_string());
            }
        }
    }

    fn sample_window() -> WindowIdentity {
        WindowIdentity::new(
            "0x123".into(),
            42,
            "Untitled - Notepad".into(),
            Some("Notepad|0x456".into()),
        )
    }

    #[test]
    fn guarded_insert_pastes_once_and_restores_previous_clipboard_when_context_matches() {
        let win = sample_window();
        let backend = FakeInsertBackend::with(Some(win.clone()), Some("old-clip"));
        assert!(guarded_insert(&backend, "Привет!", "Hello!", &win).unwrap());
        assert_eq!(
            *backend.calls.lock().unwrap(),
            vec!["set", "paste", "restore"]
        );
        assert_eq!(backend.clipboard().as_deref(), Some("old-clip"));
    }

    #[test]
    fn guarded_insert_cancels_when_window_or_focus_changes_before_or_after_clipboard() {
        let win = sample_window();
        let other = WindowIdentity::new(
            "0x123".into(),
            42,
            "Untitled - Notepad".into(),
            Some("Notepad|0x999".into()),
        );
        let backend_before = FakeInsertBackend::with(Some(other), Some("old"));
        assert!(!guarded_insert(&backend_before, "Привет!", "Hello!", &win).unwrap());
        assert!(backend_before.calls.lock().unwrap().is_empty());

        let mut backend_after = FakeInsertBackend::with(Some(win.clone()), Some("old"));
        backend_after.flip_window_after_set = true;
        assert!(!guarded_insert(&backend_after, "Привет!", "Hello!", &win).unwrap());
        assert_eq!(*backend_after.calls.lock().unwrap(), vec!["set", "restore"]);
        assert_eq!(backend_after.clipboard().as_deref(), Some("old"));
    }

    #[test]
    fn guarded_insert_cancels_on_damaged_layout_or_control_chars() {
        let win = sample_window();
        let backend = FakeInsertBackend::with(Some(win.clone()), Some("old"));
        assert!(!guarded_insert(&backend, "Абзац\n\n* Один", "Paragraph * One", &win).unwrap());
        assert!(!guarded_insert(&backend, "Привет", "bad\u{1b}text", &win).unwrap());
        assert!(backend.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn guarded_insert_cancels_on_clipboard_mismatch_and_never_retries_failed_paste() {
        let win = sample_window();
        let mut tampered = FakeInsertBackend::with(Some(win.clone()), Some("old"));
        tampered.tamper_clipboard = true;
        assert!(!guarded_insert(&tampered, "Привет", "Hello", &win).unwrap());
        assert_eq!(*tampered.calls.lock().unwrap(), vec!["set"]);

        let mut failed = FakeInsertBackend::with(Some(win.clone()), Some("old"));
        failed.fail_paste = true;
        assert!(guarded_insert(&failed, "Привет", "Hello", &win).is_err());
        assert_eq!(*failed.calls.lock().unwrap(), vec!["set", "paste"]);
    }

    #[test]
    fn stale_insert_cooldown_recalls_within_eight_seconds_only_for_same_window_and_text() {
        let win = sample_window();
        let other_win = WindowIdentity::new(
            "0x999".into(),
            42,
            "Other".into(),
            Some("Notepad|0x456".into()),
        );
        let now = Instant::now();
        let entry = LastInsert {
            window: win.clone(),
            text_hash: text_hash("Привет"),
            at: now,
            translated: "Hello".into(),
            target: "en".into(),
            source: Some("ru".into()),
            engine: "llm".into(),
        };

        assert!(entry.matches(&win, text_hash("Привет"), now + Duration::from_secs(3)));
        assert!(!entry.matches(&win, text_hash("Пока"), now + Duration::from_secs(3)));
        assert!(!entry.matches(
            &other_win,
            text_hash("Привет"),
            now + Duration::from_secs(3)
        ));
        assert!(!entry.matches(&win, text_hash("Привет"), now + STALE_INSERT_DURATION));
    }

    #[test]
    fn place_in_bounds_positions_above_flips_and_clamps_across_monitors() {
        let main = MonitorBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        assert_eq!(place_in_bounds((500, 600), (200, 80), main), (400, 502));
        assert_eq!(place_in_bounds((500, 10), (200, 80), main), (400, 28));

        // Второй монитор слева с отрицательными координатами.
        let left_monitor = MonitorBounds {
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let (x, _) = place_in_bounds((-1915, 600), (300, 80), left_monitor);
        assert!(x >= -1920 + EDGE_MARGIN);
        let (x2, _) = place_in_bounds((-5, 600), (300, 80), left_monitor);
        assert!(x2 + 300 <= 0);
    }

    #[test]
    fn source_label_combines_engine_and_language() {
        assert_eq!(source_label("", None), None);
        assert_eq!(source_label("", Some("de")), Some("de".into()));
        assert_eq!(source_label("llm", None), Some("llm".into()));
        assert_eq!(source_label("llm", Some("de")), Some("llm · de".into()));
    }

    #[test]
    fn desktop_route_translates_via_local_stub_and_renders_non_focus_overlay() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            let header_end = loop {
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            let headers = String::from_utf8_lossy(&buf[..header_end]);
            let content_len: usize = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().ok())
                        .flatten()
                })
                .unwrap();
            while buf.len() < header_end + content_len {
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&chunk[..n]);
            }
            let body = String::from_utf8_lossy(&buf[header_end..header_end + content_len]);
            assert!(body.contains("Привет, мир!"), "{body}");

            let resp_body =
                r#"{"choices":[{"message":{"content":"Hello, world!"},"finish_reason":"stop"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_body.len(),
                resp_body
            );
            stream.write_all(resp.as_bytes()).unwrap();
        });

        let mut config = Config::default();
        config.engine.default = "llm".into();
        config.engine.order = vec!["llm".into()];
        config.engine.llm.active = "local".into();
        config.engine.llm.connections.insert(
            "local".into(),
            puptr_core::config::LlmConnection {
                label: "Local Stub".into(),
                provider: "custom".into(),
                base_url: format!("http://127.0.0.1:{port}/v1"),
                wire: puptr_core::config::Wire::Chat,
                model: "test-model".into(),
                auth: puptr_core::config::AuthMethod::None,
                api_key_env: String::new(),
                account: String::new(),
            },
        );
        let registry = Registry::with_config(engine::http_client(), &config);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let TranslationOutput {
            translated,
            engine: used_engine,
            fallback_from,
        } = rt
            .block_on(translate_once(
                &registry,
                &config.engine.order,
                "Привет, мир!",
                "en",
            ))
            .unwrap();
        server.join().unwrap();

        assert_eq!(translated, "Hello, world!");
        assert_eq!(used_engine, "llm");
        assert!(fallback_from.is_none());

        let mut renderer = Renderer::new();
        let view = View::new(translated)
            .with_chip("en")
            .with_source("llm · ru");
        let (panel, _layout) = renderer.render_panel(&view, &Theme::default());
        assert!(panel.width > 0 && panel.height > 0);
        assert_eq!(
            panel.pixels.len(),
            panel.width as usize * panel.height as usize * 4
        );

        let window = OverlayWindow::new(None, None).unwrap();
        window
            .show_frame(
                40,
                40,
                LayeredFrame {
                    width: panel.width,
                    height: panel.height,
                    bgra_premultiplied: &panel.pixels,
                },
            )
            .unwrap();
        assert!(window.is_visible());
        assert!(!window.is_foreground(), "облачко не должно забирать фокус");
        window.hide();
        assert!(!window.is_visible());
    }

    #[test]
    fn tray_tooltip_reflects_auto_insert_mode() {
        assert_eq!(tray_tooltip("Alt+X", false), "puptr · Alt+X · автовставка");
        assert_eq!(
            tray_tooltip("Ctrl+Alt+T", true),
            "puptr · Ctrl+Alt+T · только облачко"
        );
    }

    #[test]
    fn explicit_reload_keeps_previous_config_on_broken_toml() {
        let dir = std::env::temp_dir().join(format!("puptr-reload-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");

        let mut initial = Config::default();
        initial.general.read_lang = "fr".into();
        initial.save_to(&cfg_path).unwrap();

        let (updates_tx, updates_rx) = mpsc::channel();
        let window = OverlayWindow::new(None, None).unwrap();
        let worker = Worker::start(window.wake_handle(), updates_tx);
        let mut app = DesktopApp::new(
            "Alt+X".into(),
            "Ctrl+Alt+X".into(),
            false,
            false,
            false,
            false,
            worker,
            updates_rx,
        )
        .unwrap();
        app.reload_config_from(&cfg_path, None).unwrap();
        assert_eq!(app.config.general.read_lang, "fr");

        std::fs::write(&cfg_path, "not valid = [toml").unwrap();
        assert!(app.reload_config_from(&cfg_path, None).is_err());
        assert_eq!(app.config.general.read_lang, "fr");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pick_language_persists_compose_and_read_without_clobbering_other_fields() {
        let dir = std::env::temp_dir().join(format!("puptr-pick-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");

        let mut initial = Config::default();
        initial.general.read_lang = "en".into();
        initial.general.compose_lang = "en".into();
        initial.save_to(&cfg_path).unwrap();

        let (updates_tx, updates_rx) = mpsc::channel();
        let window = OverlayWindow::new(None, None).unwrap();
        let worker = Worker::start(window.wake_handle(), updates_tx);
        let mut app = DesktopApp::new(
            "Alt+X".into(),
            "Ctrl+Alt+C".into(),
            false,
            false,
            false,
            false,
            worker,
            updates_rx,
        )
        .unwrap();
        app.reload_config_from(&cfg_path, None).unwrap();

        // Параллельная правка в config.toml не должна затираться быстрым выбором языка.
        let mut external = initial.clone();
        external.desktop.tui_hotkey = "Ctrl+Alt+F12".into();
        external.save_to(&cfg_path).unwrap();

        app.apply_picked_language(&cfg_path, OverlayMode::PickCompose, "de")
            .unwrap();
        app.apply_picked_language(&cfg_path, OverlayMode::PickRead, "fr")
            .unwrap();

        let saved = Config::load_from(&cfg_path).unwrap();
        assert_eq!(saved.general.compose_lang, "de");
        assert_eq!(saved.general.read_lang, "fr");
        assert_eq!(saved.desktop.tui_hotkey, "Ctrl+Alt+F12");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_desktop_hotkeys_rejects_any_duplicate_across_all_five_slots() {
        let mut cfg = Config::default();
        assert!(resolve_desktop_hotkeys(&cfg, None, None).is_ok());

        cfg.desktop.pick_compose_hotkey = "Ctrl+Alt+Y".into();
        assert!(resolve_desktop_hotkeys(&cfg, None, None).is_err());

        cfg = Config::default();
        cfg.desktop.tui_hotkey = "Alt+X".into();
        assert!(resolve_desktop_hotkeys(&cfg, None, None).is_err());

        // Пустой дополнительный хоткей отключает действие и не считается конфликтом.
        cfg = Config::default();
        cfg.desktop.pick_compose_hotkey.clear();
        cfg.desktop.pick_read_hotkey.clear();
        let resolved = resolve_desktop_hotkeys(&cfg, None, None).unwrap();
        assert!(resolved.pick_compose.is_none());
        assert!(resolved.pick_read.is_none());
    }

    #[test]
    fn engine_menu_lists_all_llm_connections_and_builtin_engines() {
        let mut cfg = Config::default();
        let ids: Vec<String> = engine_menu_items(&cfg)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, vec!["mozhi", "google"]);

        let go =
            config::LlmConnection::from_preset(config::provider_preset("opencode-go").unwrap());
        let ollama = config::LlmConnection::from_preset(config::provider_preset("ollama").unwrap());
        cfg.engine.llm.connections.insert("go".into(), go);
        cfg.engine.llm.connections.insert("ollama".into(), ollama);
        cfg.engine.llm.active = "go".into();
        cfg.engine.order = vec!["llm".into(), "mozhi".into()];

        let items = engine_menu_items(&cfg);
        let ids: Vec<&str> = items.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["llm:go", "llm:ollama", "mozhi", "google"]);
        assert!(items[0].1.contains("deepseek-v4.1-flash"));
    }

    #[test]
    fn selection_badge_renders_premultiplied_bgra_frame() {
        let theme = Theme::load_with_system("fluent", false);
        let (w, h, pixels) = render_selection_badge(&theme, 1.0, false);
        assert_eq!(w, h);
        assert!(w >= 40);
        assert_eq!(pixels.len(), (w * h * 4) as usize);
        assert!(pixels.chunks_exact(4).any(|px| px[3] > 200));
    }

    fn feed_circle_points(
        tracker: &mut CircleGestureTracker,
        pts: &[(i32, i32)],
        start_time: Instant,
        step_ms: u64,
    ) -> bool {
        for (i, &(x, y)) in pts.iter().enumerate() {
            let t = start_time + Duration::from_millis((i as u64 + 1) * step_ms);
            if tracker.push_point(x, y, t) == CircleOutcome::Triggered {
                return true;
            }
        }
        false
    }

    fn sample_ellipse(
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
        steps: usize,
        cw: bool,
    ) -> Vec<(i32, i32)> {
        let sign = if cw { 1.0 } else { -1.0 };
        (0..=steps)
            .map(|i| {
                let a = sign * (i as f64 / steps as f64) * 2.0 * PI;
                (
                    (cx + rx * a.cos()).round() as i32,
                    (cy + ry * a.sin()).round() as i32,
                )
            })
            .collect()
    }

    #[test]
    fn circle_gesture_triggers_on_clockwise_circle() {
        let t0 = Instant::now();
        let mut tracker = CircleGestureTracker::default();
        tracker.arm(42, (200, 200), t0);
        let pts = sample_ellipse(240.0, 200.0, 40.0, 40.0, 24, true);
        assert!(feed_circle_points(&mut tracker, &pts, t0, 30));
    }

    #[test]
    fn circle_gesture_triggers_on_counter_clockwise_oval() {
        let t0 = Instant::now();
        let mut tracker = CircleGestureTracker::default();
        tracker.arm(42, (300, 300), t0);
        let pts = sample_ellipse(300.0, 300.0, 65.0, 32.0, 28, false);
        assert!(feed_circle_points(&mut tracker, &pts, t0, 25));
    }

    #[test]
    fn circle_gesture_triggers_after_straight_lead_in() {
        let t0 = Instant::now();
        let mut tracker = CircleGestureTracker::default();
        tracker.arm(42, (100, 100), t0);
        let mut pts: Vec<(i32, i32)> = (0..12).map(|i| (100 + i * 15, 100)).collect();
        pts.extend(sample_ellipse(320.0, 100.0, 45.0, 38.0, 24, true));
        assert!(feed_circle_points(&mut tracker, &pts, t0, 25));
    }

    #[test]
    fn circle_gesture_ignores_straight_line() {
        let t0 = Instant::now();
        let mut tracker = CircleGestureTracker::default();
        tracker.arm(42, (100, 100), t0);
        let pts: Vec<(i32, i32)> = (1..=30).map(|i| (100 + i * 10, 100 + i * 4)).collect();
        assert!(!feed_circle_points(&mut tracker, &pts, t0, 20));
    }

    #[test]
    fn circle_gesture_ignores_back_and_forth_shake() {
        let t0 = Instant::now();
        let mut tracker = CircleGestureTracker::default();
        tracker.arm(42, (200, 200), t0);
        let mut pts = Vec::new();
        for cycle in 0..4 {
            let dir = if cycle % 2 == 0 { 1 } else { -1 };
            for s in 1..=8 {
                pts.push((200 + dir * s * 12, 200 + (s % 2) * 3));
            }
        }
        assert!(!feed_circle_points(&mut tracker, &pts, t0, 20));
    }

    #[test]
    fn circle_gesture_ignores_tiny_jitter_circle() {
        let t0 = Instant::now();
        let mut tracker = CircleGestureTracker::default();
        tracker.arm(42, (200, 200), t0);
        let pts = sample_ellipse(200.0, 200.0, 10.0, 10.0, 20, true);
        assert!(!feed_circle_points(&mut tracker, &pts, t0, 20));
    }

    #[test]
    fn circle_gesture_expires_after_six_seconds() {
        let t0 = Instant::now();
        let mut tracker = CircleGestureTracker::default();
        tracker.arm(42, (200, 200), t0);
        let late = t0 + Duration::from_secs(7);
        assert_eq!(tracker.push_point(240, 200, late), CircleOutcome::Expired);
        assert_eq!(tracker.armed_hwnd(), 0);
        let pts = sample_ellipse(240.0, 200.0, 40.0, 40.0, 24, true);
        assert!(!feed_circle_points(&mut tracker, &pts, late, 25));
    }

    #[test]
    fn apply_picked_language_preserves_concurrent_disk_edits_in_memory() {
        let dir = std::env::temp_dir().join(format!("puptr-merge-mem-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        let mut initial = Config::default();
        initial.general.compose_lang = "en".into();
        initial.general.read_lang = "ru".into();
        initial.desktop.auto_insert = true;
        initial.save_to(&path).unwrap();

        let (tx, rx) = mpsc::channel();
        let wake = OverlayWindow::new(None, None).unwrap();
        let worker = Worker::start(wake.wake_handle(), tx);
        let mut app = DesktopApp::new(
            "Alt+X".into(),
            "Ctrl+Alt+C".into(),
            false,
            false,
            false,
            false,
            worker,
            rx,
        )
        .unwrap();
        app.config = initial.clone();

        // Внешняя правка меняет auto_insert и read_lang на диске.
        let mut external = initial;
        external.desktop.auto_insert = false;
        external.general.read_lang = "fr".into();
        external.save_to(&path).unwrap();

        // В трее меняем только compose_lang = de.
        app.apply_picked_language(&path, OverlayMode::PickCompose, "de")
            .unwrap();

        assert_eq!(app.config.general.compose_lang, "de");
        assert_eq!(app.config.general.read_lang, "fr");
        assert!(!app.config.desktop.auto_insert);
        assert!(app.no_auto_insert);

        let disk = Config::load_from(&path).unwrap();
        assert_eq!(disk.general.compose_lang, "de");
        assert_eq!(disk.general.read_lang, "fr");
        assert!(!disk.desktop.auto_insert);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
