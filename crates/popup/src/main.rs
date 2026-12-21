//! # puptr-popup — облачко у курсора
//!
//! Отдельный процесс. Показывает переведённый текст компактным облачком
//! поверх окон, чуть выше курсора (если курсор у самого верха экрана —
//! ниже). Клавиатуру не перехватывает и сам исчезает через несколько секунд.
//!
//! Умеет **языковой чип**: маленький квадратик с кодом языка. Клик по нему
//! открывает список языков; выбор меняет язык перевода и переводит заново
//! через демон в фоне. Это разовая смена, конфиг она не меняет.
//!
//! Разделение обязанностей:
//! * [`puptr_popup::render`] — «нарисовать картинку» и посчитать геометрию;
//! * [`puptr_popup::theme`] — цвета и украшения;
//! * этот файл — Wayland: поверхность, события указателя, отправка буфера.

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_dispatch2, delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, channel,
            timer::{TimeoutAction, Timer},
        },
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
};

use puptr_core::config::Config;
use puptr_platform::{Linux, Platform};
use puptr_popup::hints;
use puptr_popup::render::{Layout, Panel, Renderer, View};
use puptr_popup::theme::Theme;

mod translation;
use translation::{TranslationWorker, Update};

/// Сколько секунд облачко висит само по себе.
const LIFETIME: Duration = Duration::from_secs(20);
/// Зазор между курсором и облачком.
const GAP: i32 = 18;
/// Облачко не вылезает за края: минимальный отступ.
const EDGE_MARGIN: i32 = 8;
/// Сколько пунктов списка языков показываем одновременно (остальное — прокрутка).
const MAX_VISIBLE_ITEMS: usize = 10;

/// Подсказка на экране выбора языка.
const PICK_HINT: &str = "↑↓ · буквы · Enter · Esc";

/// «Живость» облачка: пока с ним взаимодействуют, оно не закрывается.
///
/// Зачем так, а не «спящий поток на 20 секунд»: если пользователь листает
/// список языков, облачко не должно исчезнуть у него из-под курсора.
/// Любое событие мыши или клавиатуры продлевает срок.
struct Liveness {
    last: Instant,
    lifetime: Duration,
}

impl Liveness {
    fn new(lifetime: Duration) -> Self {
        Self {
            last: Instant::now(),
            lifetime,
        }
    }

    /// Отметить активность.
    fn touch(&mut self) {
        self.last = Instant::now();
    }

    /// Пора закрываться?
    fn remaining(&self) -> Duration {
        self.lifetime.saturating_sub(self.last.elapsed())
    }

    fn next_timeout(&self, translating: bool) -> Option<Duration> {
        if translating {
            return Some(self.lifetime);
        }
        let remaining = self.remaining();
        (!remaining.is_zero()).then_some(remaining)
    }
}

/// Шаг анимации появления (1.0 — полностью видно).
const ANIMATION_STEP: f32 = 0.18;
/// Начальная «прозрачность»: совсем невидимым появляться некрасиво.
const ANIMATION_START: f32 = 0.15;

/// С какой позиции показывать список, чтобы текущий язык был виден.
fn scroll_for(mark: Option<usize>, total: usize, visible: usize) -> usize {
    match mark {
        Some(index) if index >= visible => (index + 1)
            .saturating_sub(visible)
            .min(total.saturating_sub(visible)),
        _ => 0,
    }
}

/// Прокрутить список ровно настолько, чтобы пункт `index` стал виден.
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

/// Найти язык по набранному префиксу: сначала по коду (`ja`), затем по названию
/// («日本語», «рус» — регистр не важен).
fn find_language(languages: &[(String, String)], needle: &str) -> Option<usize> {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return None;
    }
    languages.iter().position(|(code, name)| {
        code.to_lowercase().starts_with(&needle) || name.to_lowercase().starts_with(&needle)
    })
}

/// Зачем запущено облачко.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Показать перевод.
    Translate,
    /// Выбрать язык и запомнить его (без перевода).
    Pick(PickField),
}

/// Какое поле настроек меняет выбор языка.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PickField {
    /// Язык, на который переводим родной текст.
    Compose,
    /// Язык, на который переводим чужой текст.
    Read,
}

impl PickField {
    fn config_value(self, config: &Config) -> String {
        match self {
            PickField::Compose => config.general.compose_lang.clone(),
            PickField::Read => config.general.read_lang.clone(),
        }
    }

    fn set(self, config: &mut Config, code: &str) {
        match self {
            PickField::Compose => config.general.compose_lang = code.to_string(),
            PickField::Read => config.general.read_lang = code.to_string(),
        }
    }

    fn title(self) -> &'static str {
        match self {
            PickField::Compose => "Куда переводить с родного языка:",
            PickField::Read => "На какой язык переводить чужой текст:",
        }
    }
}

struct Popup {
    registry_state: RegistryState,
    output_state: OutputState,
    seat_state: SeatState,
    shm: Shm,
    pool: SlotPool,
    layer: LayerSurface,

    /// Исходный (выделенный) текст — нужен для повторного перевода.
    original: String,
    /// Текущий перевод.
    translated: String,
    /// Текущий язык перевода (код).
    target: String,
    /// Определённый язык-источник (код) — показываем значком.
    source_code: Option<String>,
    /// Движок, который реально ответил; пусто, пока ответа нет.
    engine: String,
    /// Режим работы.
    mode: Mode,
    /// Заголовок в режиме выбора языка.
    title: String,
    theme: Theme,
    config: Config,
    /// Снимок для слияния: изменения TUI, сделанные после запуска, не теряем.
    config_base: Config,
    /// Список языков для чипа: (код, название).
    languages: Vec<(String, String)>,

    /// Открыт ли список языков.
    menu_open: bool,
    /// Пункт под курсором (индекс языка).
    hover: Option<usize>,
    /// Первый видимый пункт списка.
    menu_scroll: usize,
    /// Набранный префикс для поиска языка (например, «ja»).
    search: String,
    /// Удерживаем ли сейчас клавиатуру.
    grabbed: bool,
    /// Прогресс анимации появления: 0.0 → 1.0.
    animation: f32,
    /// Пока с облачком взаимодействуют, оно не закрывается.
    liveness: Liveness,
    /// Канал результатов для ленивого запуска потока перевода.
    results_tx: channel::Sender<Update>,
    translator: Option<TranslationWorker>,
    pending_translation: Option<u64>,
    /// Отрисовщик с долгоживущим `FontSystem`.
    renderer: Renderer,
    /// Показывать ли подсказку про горячие клавиши.
    hints: bool,
    translation_hint: String,
    /// Позиция курсора и размер экрана — чтобы переставлять облачко.
    cursor: (i32, i32),
    screen: (i32, i32),

    panel: Panel,
    layout: Layout,
    /// Размер поверхности, о котором знает компоновщик.
    surface_size: (u32, u32),
    configured: bool,
    exit: bool,
}

/// Подпись в шапке: фактический движок и язык-источник.
///
/// Движок и язык хранятся отдельно: так ошибка перевода не оставляет
/// старую подпись, а новый ответ всегда приносит свой движок.
fn source_label(engine: &str, code: Option<&str>) -> Option<String> {
    let engine = engine.trim();
    match (engine.is_empty(), code) {
        (true, None) => None,
        (true, Some(code)) => Some(code.to_string()),
        (false, None) => Some(engine.to_string()),
        (false, Some(code)) => Some(format!("{engine} · {code}")),
    }
}

impl Popup {
    /// Максимальная высота облачка с учётом отступов от краёв экрана.
    fn max_panel_height(&self) -> f32 {
        (self.screen.1 - EDGE_MARGIN * 2).max(160) as f32
    }

    /// Подсказка под текстом при открытом поиске языка.
    fn search_hint(&self) -> Option<String> {
        if self.menu_open && !self.search.is_empty() {
            let suffix = if find_language(&self.languages, &self.search).is_some() {
                "Esc — сброс"
            } else {
                "нет совпадений · Esc — сброс"
            };
            Some(format!("Поиск: {}  ({suffix})", self.search))
        } else {
            None
        }
    }

    /// Собрать описание того, что рисуем.
    fn view(&self) -> View {
        let search_hint = self.search_hint();
        let max_height = Some(self.max_panel_height());
        match self.mode {
            Mode::Translate => View {
                text: self.translated.clone(),
                source: source_label(&self.engine, self.source_code.as_deref()),
                chip: Some(self.target.clone()),
                menu: if self.menu_open {
                    Some(self.languages.clone())
                } else {
                    None
                },
                // При вводе фильтра показываем набранный текст, иначе подсказку
                // при закрытом списке.
                hint: search_hint.or_else(|| {
                    if self.hints && !self.menu_open {
                        Some(self.translation_hint.clone())
                    } else {
                        None
                    }
                }),
                hover: self.hover,
                mark: self.current_mark(),
                scroll: self.menu_scroll,
                visible: self.visible_items(),
                max_height,
                ..View::new("")
            },
            // В режиме выбора языка показываем только заголовок и список.
            Mode::Pick(_) => View {
                text: self.title.clone(),
                source: None,
                chip: None,
                menu: Some(self.languages.clone()),
                hint: search_hint.or_else(|| {
                    if self.hints {
                        Some(PICK_HINT.to_string())
                    } else {
                        None
                    }
                }),
                hover: self.hover,
                mark: self.current_mark(),
                scroll: self.menu_scroll,
                visible: self.visible_items(),
                max_height,
                ..View::new("")
            },
        }
    }

    /// Сколько пунктов списка показываем одновременно.
    fn visible_items(&self) -> usize {
        MAX_VISIBLE_ITEMS.min(self.languages.len()).max(1)
    }

    /// Индекс языка, который сейчас выбран (чтобы подсветить его в списке).
    fn current_mark(&self) -> Option<usize> {
        let code = match self.mode {
            Mode::Translate => self.target.clone(),
            Mode::Pick(field) => field.config_value(&self.config),
        };
        self.languages.iter().position(|(item, _)| *item == code)
    }

    /// Пересчитать картинку и геометрию.
    fn rebuild(&mut self) {
        let view = self.view();
        let (panel, layout) = self.renderer.render_panel(&view, &self.theme);
        self.panel = panel;
        self.layout = layout;
    }

    /// Попросить компоновщик позвать нас после показа кадра —
    /// так идёт анимация появления.
    fn request_frame(&self, qh: &QueueHandle<Self>) {
        if self.animation < 1.0 {
            let surface = self.layer.wl_surface().clone();
            surface.frame(qh, FrameCallbackData(surface.clone()));
        }
    }

    /// Отправить нарисованную панель в компоновщик.
    fn draw(&mut self) {
        let stride = self.panel.width as i32 * 4;
        let (buffer, canvas) = match self.pool.create_buffer(
            self.panel.width as i32,
            self.panel.height as i32,
            stride,
            wl_shm::Format::Argb8888,
        ) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("не удалось создать буфер: {err}");
                self.exit = true;
                return;
            }
        };

        // Срез слота может быть длиннее картинки (пул выравнивает размеры).
        let needed = self.panel.pixels.len();
        if self.animation >= 1.0 {
            canvas[..needed].copy_from_slice(&self.panel.pixels);
        } else {
            // Появление: плавно «проявляем» картинку. Буфер premultiplied,
            // поэтому умножаем все четыре байта пикселя.
            let alpha = self.animation.clamp(0.0, 1.0);
            for (dst, src) in canvas[..needed]
                .chunks_exact_mut(4)
                .zip(self.panel.pixels.chunks_exact(4))
            {
                dst[0] = (src[0] as f32 * alpha) as u8;
                dst[1] = (src[1] as f32 * alpha) as u8;
                dst[2] = (src[2] as f32 * alpha) as u8;
                dst[3] = (src[3] as f32 * alpha) as u8;
            }
        }

        let surface = self.layer.wl_surface();
        surface.attach(Some(buffer.wl_buffer()), 0, 0);
        surface.damage_buffer(0, 0, self.panel.width as i32, self.panel.height as i32);
        self.layer.commit();
    }

    /// Перерисовать; при смене размера — сначала попросить у компоновщика
    /// новый размер (дальше придёт `configure` и мы нарисуем).
    fn apply_layout(&mut self) {
        self.rebuild();
        if !self.configured {
            return;
        }
        let size = (self.panel.width, self.panel.height);
        if size != self.surface_size {
            self.surface_size = size;
            self.layer.set_size(size.0, size.1);
            // Переставляем облачко, чтобы оно целиком помещалось на экране
            // (список языков заметно выше обычной панели).
            let (left, top) = place(self.cursor, size, self.screen);
            self.layer.set_margin(top, 0, 0, left);
            self.layer.commit();
        } else {
            self.draw();
        }
    }

    /// Прокрутить список языков (колесо мыши).
    fn scroll_menu(&mut self, steps: i32) {
        if steps == 0 || !self.menu_open {
            return;
        }
        let visible = self.visible_items();
        let max_scroll = self.languages.len().saturating_sub(visible);
        let next = (self.menu_scroll as i32 + steps).clamp(0, max_scroll as i32) as usize;
        if next != self.menu_scroll {
            self.menu_scroll = next;
            self.apply_layout();
        }
    }

    /// Открыть список языков (и перехватить клавиатуру, пока он открыт).
    fn open_menu(&mut self) {
        self.menu_open = true;
        self.search.clear();
        let mark = self.current_mark();
        self.menu_scroll = scroll_for(mark, self.languages.len(), self.visible_items());
        self.hover = mark.or(Some(0));
        self.set_keyboard_grab(true);
        self.apply_layout();
    }

    /// Закрыть список и вернуть клавиатуру приложению.
    fn close_menu(&mut self) {
        self.menu_open = false;
        self.search.clear();
        self.menu_scroll = 0;
        self.hover = None;
        self.set_keyboard_grab(false);
        self.apply_layout();
    }

    /// Перехватить клавиатуру ровно на время открытого списка.
    ///
    /// Так облачко не ворует ввод у приложения, пока список закрыт, — а
    /// стрелками и буквами можно пользоваться без мыши.
    fn set_keyboard_grab(&mut self, grab: bool) {
        if self.grabbed == grab {
            return;
        }
        self.grabbed = grab;
        self.layer.set_keyboard_interactivity(if grab {
            KeyboardInteractivity::Exclusive
        } else {
            KeyboardInteractivity::None
        });
        self.layer.commit();
    }

    /// Сдвинуть выделение по списку и показать его.
    fn move_selection(&mut self, delta: i32) {
        let total = self.languages.len();
        if total == 0 {
            return;
        }
        let current = self.hover.unwrap_or(0) as i32;
        let next = (current + delta).clamp(0, total as i32 - 1) as usize;
        self.select_index(next);
    }

    /// Выделить пункт по индексу, прокрутив список при необходимости.
    fn select_index(&mut self, index: usize) {
        let total = self.languages.len();
        if total == 0 {
            return;
        }
        let index = index.min(total - 1);
        self.hover = Some(index);
        self.menu_scroll = scroll_to_show(index, self.menu_scroll, self.visible_items(), total);
        self.apply_layout();
    }

    /// Подобрать язык по набранному префиксу и обновить строку поиска на экране.
    fn apply_search(&mut self) {
        if let Some(index) = find_language(&self.languages, &self.search) {
            self.select_index(index);
        } else {
            self.apply_layout();
        }
    }

    /// Сохранить выбранный язык, не затирая остальные свежие настройки.
    fn save_language(&mut self) {
        match self.config.save_merged(&self.config_base) {
            Ok(()) => self.config_base = self.config.clone(),
            Err(err) => eprintln!("не удалось сохранить язык: {err}"),
        }
    }

    /// Подтвердить текущее выделение (Enter).
    fn accept_selection(&mut self) {
        let Some(index) = self.hover else { return };
        let Some((code, _)) = self.languages.get(index).cloned() else {
            return;
        };

        match self.mode {
            Mode::Pick(field) => {
                field.set(&mut self.config, &code);
                self.save_language();
                self.exit = true;
            }
            Mode::Translate => {
                self.close_menu();
                self.retranslate(&code);
            }
        }
    }

    /// Нажатие клавиши.
    fn on_key(&mut self, event: &KeyEvent) {
        if !self.menu_open {
            // Список закрыт — не мешаем приложению, реагируем только на Esc.
            if event.keysym == Keysym::Escape {
                self.exit = true;
            }
            return;
        }

        match event.keysym {
            Keysym::Up => self.move_selection(-1),
            Keysym::Down => self.move_selection(1),
            Keysym::Page_Up => self.move_selection(-(self.visible_items() as i32)),
            Keysym::Page_Down => self.move_selection(self.visible_items() as i32),
            Keysym::Home => self.select_index(0),
            Keysym::End => self.select_index(self.languages.len().saturating_sub(1)),
            Keysym::Return | Keysym::KP_Enter => self.accept_selection(),
            Keysym::Escape => {
                // Сначала сбрасываем поиск, потом закрываем.
                if !self.search.is_empty() {
                    self.search.clear();
                    self.apply_layout();
                } else if matches!(self.mode, Mode::Pick(_)) {
                    // На экране выбора список всегда открыт: Esc закрывает
                    // сам экран, а не «список».
                    self.exit = true;
                } else {
                    self.close_menu();
                }
            }
            Keysym::BackSpace => {
                self.search.pop();
                self.apply_search();
            }
            _ => {
                if let Some(text) = event.utf8.as_deref() {
                    if text.chars().any(|ch| !ch.is_control()) {
                        self.search.push_str(text);
                        self.apply_search();
                    }
                }
            }
        }
    }

    /// Перевести исходный текст на другой язык — **только для этого облачка**.
    ///
    /// Ничего не сохраняем: это разовая смена (например, показать перевод
    /// коллеге на английском). Язык по умолчанию меняется отдельно —
    /// назначенным хоткеем выбора языка (`pick read`) или в настройках.
    fn retranslate(&mut self, code: &str) {
        self.target = code.to_string();
        if self.translator.is_none() {
            match TranslationWorker::new(self.results_tx.clone()) {
                Ok(worker) => self.translator = Some(worker),
                Err(err) => {
                    self.pending_translation = None;
                    self.translated = format!("не удалось: {err}");
                    self.liveness.touch();
                    self.apply_layout();
                    return;
                }
            }
        }
        let Some(translator) = self.translator.as_mut() else {
            return;
        };
        match translator.request(self.original.clone(), code.to_string()) {
            Ok(id) => {
                self.pending_translation = Some(id);
                self.translated = "Перевожу…".into();
                // Старый движок больше не описывает то, что на экране.
                self.engine.clear();
            }
            Err(err) => {
                self.pending_translation = None;
                self.translated = format!("не удалось: {err}");
            }
        }
        self.liveness.touch();
        self.apply_layout();
    }

    fn on_translation(&mut self, update: Update) {
        let Some(update) = translation::take_current(&mut self.pending_translation, update) else {
            return;
        };
        match update.result {
            Ok(text) => {
                // Обновляем буфер обмена, как при первоначальном показе,
                // в отдельном потоке, чтобы не задерживать цикл Wayland.
                let to_copy = text.clone();
                let _ = std::thread::Builder::new()
                    .name("puptr-clipboard".into())
                    .spawn(move || {
                        let _ = Linux::new().clipboard_set(&to_copy);
                    });
                self.translated = text;
                self.engine = update.engine;
            }
            Err(message) => {
                self.translated = format!("не удалось: {message}");
                self.engine.clear();
            }
        }
        self.liveness.touch();
        self.apply_layout();
    }

    /// Указатель ушёл с поверхности — снимаем подсветку.
    fn on_leave(&mut self) {
        let had_hover = self.hover.take().is_some();
        if had_hover && self.menu_open {
            self.apply_layout();
        }
    }

    /// Обработка клика в координатах поверхности.
    fn on_click(&mut self, x: f64, y: f64) {
        // ── режим выбора языка: клик по пункту запоминаем и закрываемся ──
        if let Mode::Pick(field) = self.mode {
            if let Some(row) = self
                .layout
                .items
                .iter()
                .position(|rect| rect.contains(x, y))
            {
                let index = self.menu_scroll + row;
                if let Some((code, _)) = self.languages.get(index).cloned() {
                    field.set(&mut self.config, &code);
                    self.save_language();
                }
            }
            self.exit = true;
            return;
        }

        // ── режим перевода ──────────────────────────────────────────────
        // Клик по чипу — открыть/закрыть список.
        if self.layout.chip.contains(x, y) {
            if self.menu_open {
                self.close_menu();
            } else {
                self.open_menu();
            }
            return;
        }

        // Клик по пункту списка — сменить язык (то же, что Enter).
        if self.menu_open {
            let hit = self
                .layout
                .items
                .iter()
                .position(|rect| rect.contains(x, y));
            if let Some(row) = hit {
                self.hover = Some(self.menu_scroll + row);
                self.accept_selection();
                return;
            }
        }

        // Клик мимо — закрыть облачко.
        self.exit = true;
    }
}

impl LayerShellHandler for Popup {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _layer: &LayerSurface) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _layer: &LayerSurface,
        _configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        // Компоновщик подтвердил размер — рисуем (и при первом показе,
        // и после смены размера при открытии списка языков).
        self.configured = true;
        self.surface_size = (self.panel.width, self.panel.height);
        // Запрос кадра — ДО коммита: запросы wl_surface уходят компоновщику
        // вместе с ближайшим commit, а draw() как раз его делает.
        self.request_frame(qh);
        self.draw();

        // Экран выбора языка — модальный: сразу забираем клавиатуру,
        // чтобы можно было выбирать стрелками и буквами без мыши.
        if matches!(self.mode, Mode::Pick(_)) {
            self.set_keyboard_grab(true);
        }
    }
}

impl ShmHandler for Popup {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl SeatHandler for Popup {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        match capability {
            // Указатель — для кликов мышью.
            Capability::Pointer => {
                if let Err(err) = self.seat_state.get_pointer(qh, &seat) {
                    eprintln!("не удалось получить указатель: {err}");
                }
            }
            // Клавиатура — для выбора языка стрелками и буквами.
            Capability::Keyboard => {
                if let Err(err) = self.seat_state.get_keyboard(qh, &seat, None) {
                    eprintln!("не удалось получить клавиатуру: {err}");
                }
            }
            _ => {}
        }
    }

    fn remove_capability(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _seat: wl_seat::WlSeat,
        _capability: Capability,
    ) {
    }

    fn remove_seat(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, _seat: wl_seat::WlSeat) {
    }
}

impl PointerHandler for Popup {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        let ours = self.layer.wl_surface().clone();
        let menu_open = self.menu_open;

        for event in events {
            if event.surface != ours {
                continue;
            }
            // Взаимодействие продлевает жизнь облачка.
            self.liveness.touch();
            let (x, y) = event.position;

            match event.kind {
                PointerEventKind::Press { .. } => self.on_click(x, y),

                PointerEventKind::Motion { .. } => {
                    // Подсвечиваем пункт списка под курсором.
                    let hover = if menu_open {
                        self.layout
                            .items
                            .iter()
                            .position(|rect| rect.contains(x, y))
                            .map(|row| self.menu_scroll + row)
                    } else {
                        None
                    };
                    if hover != self.hover {
                        self.hover = hover;
                        if menu_open {
                            self.apply_layout();
                        }
                    }
                }

                PointerEventKind::Axis { vertical, .. } => {
                    // Колесо мыши: value120 — «шаги», absolute — пиксели.
                    if !self.menu_open {
                        continue;
                    }
                    let steps = if vertical.value120 != 0 {
                        vertical.value120 / 120
                    } else {
                        (vertical.absolute / 40.0).round() as i32
                    };
                    self.scroll_menu(steps);
                }

                PointerEventKind::Leave { .. } => self.on_leave(),

                _ => {}
            }
        }
    }
}

impl KeyboardHandler for Popup {
    fn enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _surface: &wl_surface::WlSurface,
        _serial: u32,
        _raw: &[u32],
        _keysyms: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _surface: &wl_surface::WlSurface,
        _serial: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        self.liveness.touch();
        self.on_key(&event);
    }

    fn repeat_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        // Удержание стрелки должно прокручивать список.
        self.liveness.touch();
        self.on_key(&event);
    }

    fn release_key(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        _event: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _keyboard: &wl_keyboard::WlKeyboard,
        _serial: u32,
        _modifiers: Modifiers,
        _raw_modifiers: RawModifiers,
        _layout: u32,
    ) {
    }
}

impl CompositorHandler for Popup {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_factor: i32,
    ) {
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        // Компоновщик показал кадр — делаем следующий шаг проявления.
        if self.animation >= 1.0 {
            return;
        }
        self.animation = (self.animation + ANIMATION_STEP).min(1.0);
        // Как и в configure: просим кадр до коммита.
        self.request_frame(qh);
        self.draw();
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for Popup {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }

    fn update_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
    }
}

impl ProvidesRegistryState for Popup {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }

    registry_handlers![OutputState, SeatState];
}

delegate_dispatch2!(Popup);
delegate_registry!(Popup);

/// Где поставить облачко: чуть выше курсора, а если он у верхнего края —
/// ниже. По горизонтали прижимаем к краям, чтобы не вылезти за экран.
fn place(cursor: (i32, i32), size: (u32, u32), screen: (i32, i32)) -> (i32, i32) {
    let (cx, cy) = cursor;
    let (w, h) = (size.0 as i32, size.1 as i32);
    let (sw, sh) = screen;

    let top = cy - h - GAP;
    let top = if top >= EDGE_MARGIN { top } else { cy + GAP };

    let left = cx - w / 2;
    let left = left.clamp(EDGE_MARGIN, (sw - w - EDGE_MARGIN).max(EDGE_MARGIN));

    let top = top.clamp(EDGE_MARGIN, (sh - h - EDGE_MARGIN).max(EDGE_MARGIN));
    (left, top)
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let first = args.next().unwrap_or_default();

    // Два режима: показать перевод или выбрать язык (без перевода).
    let mode = if first == "--pick" {
        match args.next().as_deref() {
            Some("read") => Mode::Pick(PickField::Read),
            _ => Mode::Pick(PickField::Compose),
        }
    } else {
        Mode::Translate
    };

    let config = Config::load().unwrap_or_default();
    let theme = Theme::load(&config.general.theme);
    let hints = config.general.hints;
    let languages: Vec<(String, String)> =
        puptr_core::lang::enabled_languages(&config.general.enabled_languages)
            .map(|(code, name)| (code.to_string(), name.to_string()))
            .collect();

    let mut original = String::new();
    let mut translated = String::new();
    let mut target = String::new();
    let mut source_code = None;
    let mut engine = String::new();
    let mut title = String::new();
    let mut menu_open = false;
    let mut needs_translation = false;

    match mode {
        // Аргументы: <оригинал> <перевод> <язык> [источник] [движок]
        Mode::Translate => {
            original = first;
            let given = args.next().unwrap_or_default();
            target = args
                .next()
                .unwrap_or_else(|| config.general.read_lang.clone());
            source_code = args.next().filter(|code| !code.is_empty());
            engine = args.next().unwrap_or_default();
            translated = if given.is_empty() {
                needs_translation = true;
                // Перевода ещё нет — показывать прежний движок нельзя.
                engine.clear();
                "Перевожу…".into()
            } else {
                given
            };
        }
        Mode::Pick(field) => {
            title = field.title().to_string();
            menu_open = true;
        }
    }

    let platform = Linux::new();
    let raw_cursor = platform.cursor_position();
    let bounds = platform.monitor_bounds(raw_cursor);
    let screen = bounds
        .map(|bounds| (bounds.width, bounds.height))
        .unwrap_or((1920, 1080));
    let cursor = match (raw_cursor, bounds) {
        (Some((cx, cy)), Some(bounds)) => (cx - bounds.x, cy - bounds.y),
        (Some(pos), None) => pos,
        (None, _) => (400, 400),
    };
    let max_height = Some((screen.1 - EDGE_MARGIN * 2).max(160) as f32);

    // Сколько пунктов видно и с какого начинать (для выбора языка —
    // сразу прокручиваем к текущему).
    let visible = MAX_VISIBLE_ITEMS.min(languages.len()).max(1);
    let mark_index = match mode {
        Mode::Translate => languages.iter().position(|(code, _)| *code == target),
        Mode::Pick(field) => languages
            .iter()
            .position(|(code, _)| *code == field.config_value(&config)),
    };
    let initial_scroll = match mode {
        Mode::Pick(_) => scroll_for(mark_index, languages.len(), visible),
        Mode::Translate => 0,
    };

    let translation_hint = hints::translation_hint(
        &puptr_platform::hotkeys::current(),
        source_code.as_deref() == Some(config.general.native_lang.as_str()),
    );
    let initial_view = match mode {
        Mode::Translate => View {
            text: translated.clone(),
            source: source_label(&engine, source_code.as_deref()),
            chip: Some(target.clone()),
            menu: None,
            hint: if hints {
                Some(translation_hint.clone())
            } else {
                None
            },
            hover: None,
            mark: None,
            scroll: 0,
            visible,
            max_height,
            ..View::new("")
        },
        Mode::Pick(_) => View {
            text: title.clone(),
            source: None,
            chip: None,
            menu: Some(languages.clone()),
            hint: if hints {
                Some(PICK_HINT.to_string())
            } else {
                None
            },
            hover: mark_index,
            mark: mark_index,
            scroll: initial_scroll,
            visible,
            max_height,
            ..View::new("")
        },
    };
    // Отрисовщик создаём один раз: внутри него живёт `FontSystem`, а его
    // создание (перечитывание системных шрифтов) дорогое.
    let mut renderer = Renderer::new();
    let (panel, layout) = renderer.render_panel(&initial_view, &theme);
    let (left, top) = place(cursor, (panel.width, panel.height), screen);

    let conn = Connection::connect_to_env().context("нет соединения с Wayland")?;
    let (globals, event_queue) =
        registry_queue_init(&conn).context("не удалось получить список глобальных объектов")?;
    let qh = event_queue.handle();

    let compositor = CompositorState::bind(&globals, &qh).context("нет wl_compositor")?;
    let layer_shell =
        LayerShell::bind(&globals, &qh).context("компоновщик не поддерживает layer-shell")?;
    let shm = Shm::bind(&globals, &qh).context("нет wl_shm")?;
    let pool = SlotPool::new(panel.pixels.len().max(64 * 1024), &shm)
        .context("не удалось создать пул памяти")?;

    let surface = compositor.create_surface(&qh);
    let layer = layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("puptr"), None);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    layer.set_anchor(Anchor::TOP | Anchor::LEFT);
    layer.set_margin(top, 0, 0, left);
    layer.set_size(panel.width, panel.height);
    layer.commit();

    let mut event_loop: EventLoop<Popup> = EventLoop::try_new().context("нет цикла событий")?;
    let handle = event_loop.handle();
    WaylandSource::new(conn, event_queue)
        .insert(handle.clone())
        .map_err(|err| anyhow::anyhow!("не удалось подключить Wayland к циклу событий: {err}"))?;
    let (results_tx, receiver) = channel::channel();
    handle
        .insert_source(receiver, |event, _, popup| match event {
            channel::Event::Msg(update) => popup.on_translation(update),
            channel::Event::Closed if popup.pending_translation.take().is_some() => {
                popup.translated = "не удалось: поток перевода завершился".into();
                popup.liveness.touch();
                popup.apply_layout();
            }
            channel::Event::Closed => {}
        })
        .map_err(|err| anyhow::anyhow!("не удалось подключить результаты перевода: {err}"))?;
    handle
        .insert_source(Timer::from_duration(LIFETIME), |_, _, popup| {
            match popup
                .liveness
                .next_timeout(popup.pending_translation.is_some())
            {
                Some(remaining) => TimeoutAction::ToDuration(remaining),
                None => {
                    popup.exit = true;
                    TimeoutAction::Drop
                }
            }
        })
        .map_err(|err| anyhow::anyhow!("не удалось подключить таймер облачка: {err}"))?;

    let initial_hover = match mode {
        Mode::Pick(_) => mark_index.or(Some(0)),
        Mode::Translate => None,
    };

    let mut popup = Popup {
        registry_state: RegistryState::new(&globals),
        output_state: OutputState::new(&globals, &qh),
        seat_state: SeatState::new(&globals, &qh),
        shm,
        pool,
        layer,
        original,
        translated,
        target,
        source_code,
        engine,
        mode,
        title,
        theme,
        config: config.clone(),
        config_base: config,
        languages,
        menu_open,
        hover: initial_hover,
        menu_scroll: initial_scroll,
        search: String::new(),
        grabbed: false,
        animation: ANIMATION_START,
        liveness: Liveness::new(LIFETIME),
        results_tx,
        translator: None,
        pending_translation: None,
        renderer,
        hints,
        translation_hint,
        cursor,
        screen,
        surface_size: (panel.width, panel.height),
        panel,
        layout,
        configured: false,
        exit: false,
    };

    if needs_translation {
        let target = popup.target.clone();
        popup.retranslate(&target);
    }

    while !popup.exit {
        // Сеть будит этот же цикл каналом; неподвижная мышь не задерживает ответ.
        event_loop
            .dispatch(None, &mut popup)
            .context("ошибка цикла событий Wayland")?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{find_language, place, scroll_for, scroll_to_show, source_label};

    fn langs() -> Vec<(String, String)> {
        vec![
            ("ru".into(), "Русский".into()),
            ("ja".into(), "日本語".into()),
            ("en".into(), "English".into()),
        ]
    }

    #[test]
    fn liveness_expires_and_is_reset_by_activity() {
        use super::Liveness;
        use std::time::Duration;

        let mut live = Liveness::new(Duration::from_secs(20));
        assert!(live.next_timeout(false).is_some());
        live.last = std::time::Instant::now() - Duration::from_secs(21);
        assert!(
            live.next_timeout(false).is_none(),
            "без активности срок выходит"
        );
        assert!(
            live.next_timeout(true).is_some(),
            "ожидание сети не скрывает облачко"
        );
        live.touch();
        assert!(
            live.next_timeout(false).is_some(),
            "активность продлевает срок"
        );
    }

    #[test]
    fn finds_language_by_code_or_name() {
        let langs = langs();
        assert_eq!(find_language(&langs, "ja"), Some(1), "по коду");
        assert_eq!(find_language(&langs, "EN"), Some(2), "регистр не важен");
        assert_eq!(find_language(&langs, "eng"), Some(2), "по началу названия");
        assert_eq!(
            find_language(&langs, "рус"),
            Some(0),
            "по названию кириллицей"
        );
        assert_eq!(find_language(&langs, "zz"), None);
        assert_eq!(find_language(&langs, "  "), None);
    }

    #[test]
    fn source_badge_combines_actual_engine_and_language() {
        assert_eq!(source_label("", None), None);
        assert_eq!(source_label("", Some("de")), Some("de".into()));
        assert_eq!(source_label("llm", None), Some("llm".into()));
        assert_eq!(
            source_label("llm", Some("de")),
            Some("llm · de".into()),
            "движок и язык должны быть видны вместе"
        );
        // Пустые пробелы не должны давать подпись из одного разделителя.
        assert_eq!(source_label("  ", Some("de")), Some("de".into()));
    }

    #[test]
    fn scroll_to_show_keeps_selection_visible() {
        // Внутри окна — не двигаем.
        assert_eq!(scroll_to_show(5, 0, 10, 20), 0);
        // Выше окна — поднимаем к нему.
        assert_eq!(scroll_to_show(2, 5, 10, 20), 2);
        // Ниже окна — опускаем ровно настолько, чтобы пункт стал виден.
        assert_eq!(scroll_to_show(12, 0, 10, 20), 3);
        // Не уезжаем за максимум.
        assert_eq!(scroll_to_show(19, 0, 10, 20), 10);
    }

    #[test]
    fn scroll_keeps_current_visible() {
        // Текущий в пределах окна — прокрутка не нужна.
        assert_eq!(scroll_for(Some(2), 20, 10), 0);
        // Текущий за окном — прокручиваем, чтобы он попал в конец окна.
        assert_eq!(scroll_for(Some(12), 20, 10), 3);
        // Ближе к концу списка — не уезжаем дальше максимума.
        assert_eq!(scroll_for(Some(19), 20, 10), 10);
        // Список короче окна — прокрутка не нужна.
        assert_eq!(scroll_for(Some(3), 5, 10), 0);
        assert_eq!(scroll_for(None, 20, 10), 0);
    }

    #[test]
    fn places_above_cursor_when_room() {
        let (left, top) = place((500, 600), (200, 80), (1920, 1080));
        assert_eq!(top, 600 - 80 - 18);
        assert_eq!(left, 400);
    }

    #[test]
    fn flips_below_near_top_edge() {
        let (_, top) = place((500, 10), (200, 80), (1920, 1080));
        assert_eq!(top, 10 + 18);
    }

    #[test]
    fn clamps_to_edges() {
        let (left, _) = place((5, 600), (300, 80), (1920, 1080));
        assert!(left >= 8);
        let (left2, _) = place((1915, 600), (300, 80), (1920, 1080));
        assert!(left2 + 300 <= 1920);
    }
}
