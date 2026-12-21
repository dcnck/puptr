//! # puptr-tui — экран настроек
//!
//! Терминальный интерфейс (ratatui + crossterm). Это **не горячий путь**:
//! открывается вручную (`puptr tui`), когда нужно что-то поменять.
//!
//! Главный принцип: **где есть конечный набор вариантов — выбираем из списка**,
//! а не вписываем текст руками. Так нельзя ввести несуществующий движок или
//! язык. Свободный ввод остался только там, где он и правда свободный
//! (модель, адрес API, промпт).
//!
//! Управление:
//! * `↑`/`↓` — выбор поля;
//! * `Enter` — изменить: у списков открывается выбор, у переключателей
//!   меняется значение, у текстовых — строка ввода;
//! * `s` — сохранить, `q`/`Esc` — выход.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind};
use ratatui::style::Color;

use puptr_core::chatgpt::Tokens;
use puptr_core::config::{self, Config};

mod fields;
mod hotkeys;
mod render;
mod wizard;

use fields::{
    FIELDS, Field, Kind, LLM_ADVANCED_FIELDS, LLM_BASE_FIELDS, MODEL_MANUAL, MODEL_REFRESH, Tab,
    connection,
};
use render::{STATUS_BUSY, STATUS_FREE, STATUS_WARN};
use wizard::{Background, ModelsState, Wizard};

/// Отложенная операция с keyring, которая применяется вместе с `s` (`save()`).
///
/// Так выход без сохранения не оставляет в системном сейфе осиротевшие
/// ключи/токены и не удаляет токены подключения, оставшегося в `config.toml`.
pub(crate) enum PendingSecretOp {
    SetApiKey { name: String, value: String },
    SetChatGptTokens { name: String, tokens: Tokens },
    DeleteChatGptTokens { name: String },
}

/// Открытый выбор из списка.
pub(crate) struct Picker {
    pub(crate) field: Field,
    pub(crate) options: Vec<(String, String)>,
    pub(crate) index: usize,
}

pub(crate) struct Ui {
    /// Счётчик кадров — для анимации огонька.
    pub(crate) tick: u64,
}

pub(crate) struct App {
    pub(crate) config: Config,
    /// Снимок на момент загрузки/последнего сохранения: при записи переносим
    /// только реально изменённые поля, не затирая правки другого окна.
    pub(crate) base: Config,
    pub(crate) selected: usize,
    /// Буфер редактирования текстового поля.
    pub(crate) editing: Option<String>,
    pub(crate) picker: Option<Picker>,
    pub(crate) status: String,
    pub(crate) dirty: bool,
    pub(crate) quit: bool,
    /// Повторное подтверждение выхода при несохранённых изменениях.
    pub(crate) confirm_quit: bool,
    /// Отложенные правки keyring (применяются только на `s`).
    pub(crate) pending_secret_ops: Vec<PendingSecretOp>,
    pub(crate) ui: Ui,
    /// Активная вкладка.
    pub(crate) tab: Tab,
    /// Выбранное действие на вкладке хоткеев.
    pub(crate) hotkey: usize,
    /// Выбранное поле на вкладке «Нейросеть».
    pub(crate) llm_selected: usize,
    /// Показывать технические поля подключения.
    pub(crate) advanced: bool,
    /// Открыт список управления языками.
    pub(crate) languages_open: bool,
    pub(crate) language_cursor: usize,
    /// Каталоги моделей по идентификатору подключения.
    pub(crate) models: HashMap<String, ModelsState>,
    /// Один фоновый запрос каталога за раз.
    pub(crate) background: Option<Background>,
    /// Мастер нового подключения.
    pub(crate) wizard: Option<Wizard>,
    /// Ждём подтверждения удаления подключения.
    pub(crate) confirm_delete: bool,
    /// Ждём нажатия комбинации.
    pub(crate) capturing: bool,
    /// Текущие комбинации наших действий.
    pub(crate) combos: HashMap<String, String>,
    /// Занятые системой комбинации (читаем при входе на вкладку).
    pub(crate) busy: HashMap<String, String>,
}

impl App {
    fn new(config: Config) -> Self {
        Self {
            base: config.clone(),
            config,
            selected: 0,
            editing: None,
            picker: None,
            status: "↑↓ выбор · Enter изменить · Tab вкладки · s сохранить · q выход".into(),
            dirty: false,
            quit: false,
            confirm_quit: false,
            pending_secret_ops: Vec::new(),
            ui: Ui { tick: 0 },
            tab: Tab::Settings,
            hotkey: 0,
            llm_selected: 0,
            advanced: false,
            languages_open: false,
            language_cursor: 0,
            models: HashMap::new(),
            background: None,
            wizard: None,
            confirm_delete: false,
            capturing: false,
            combos: hotkeys::current(),
            busy: HashMap::new(),
        }
    }

    /// Поля вкладки «Нейросеть» с учётом свёрнутых технических настроек.
    pub(crate) fn llm_fields(&self) -> Vec<Field> {
        let active = connection(&self.config);
        let capabilities = active.map(|connection| connection.capabilities());
        let oauth = active
            .map(|connection| connection.auth == puptr_core::config::AuthMethod::OAuth)
            .unwrap_or(false);
        let custom = active
            .map(|connection| connection.provider == "custom")
            .unwrap_or(false);
        let mut fields: Vec<Field> = LLM_BASE_FIELDS
            .iter()
            .copied()
            .filter(|field| match field {
                // Пока подключения нет, показываем только «Добавить».
                Field::LlmActive | Field::LlmDelete => active.is_some(),
                // У ChatGPT нет ключа API, у своего сервера поля видны сразу.
                Field::LlmAdvanced => active.is_some() && !oauth && !custom,
                Field::LlmTemperature => capabilities.map(|caps| caps.temperature).unwrap_or(true),
                Field::LlmMaxTokens => capabilities.map(|caps| caps.max_tokens).unwrap_or(true),
                _ => true,
            })
            .collect();
        if active.is_some() && !oauth && (self.advanced || custom) {
            fields.extend_from_slice(LLM_ADVANCED_FIELDS);
        }
        fields
    }

    fn current(&self) -> Field {
        match self.tab {
            Tab::Llm => {
                let fields = self.llm_fields();
                fields[self.llm_selected.min(fields.len() - 1)]
            }
            _ => FIELDS[self.selected.min(FIELDS.len() - 1)],
        }
    }

    pub(crate) fn active_id(&self) -> Option<String> {
        let id = &self.config.engine.llm.active;
        self.config
            .engine
            .llm
            .connections
            .contains_key(id)
            .then(|| id.clone())
    }

    fn flush_pending_secrets(&mut self) -> std::result::Result<(), String> {
        let ops = std::mem::take(&mut self.pending_secret_ops);
        for (index, op) in ops.iter().enumerate() {
            let result = match op {
                PendingSecretOp::SetApiKey { name, value } => puptr_core::secrets::set(name, value)
                    .map_err(|err| format!("не удалось сохранить ключ: {err}")),
                PendingSecretOp::SetChatGptTokens { name, tokens } => {
                    puptr_core::chatgpt::save_tokens(name, tokens)
                        .map_err(|err| format!("не удалось сохранить вход: {err}"))
                }
                PendingSecretOp::DeleteChatGptTokens { name } => {
                    // Отзываем только локальную копию; удалённое разрешение
                    // пользователь может отозвать в настройках ChatGPT.
                    let _ = puptr_core::chatgpt::delete_tokens(name);
                    Ok(())
                }
            };
            if let Err(err) = result {
                // Оставшиеся операции сохраняем для повторной попытки.
                self.pending_secret_ops = ops.into_iter().skip(index).collect();
                return Err(err);
            }
        }
        Ok(())
    }

    fn save(&mut self) {
        self.confirm_quit = false;
        if let Err(err) = self.flush_pending_secrets() {
            self.status = format!("не удалось сохранить: {err}");
            return;
        }
        match self.config.save_merged(&self.base) {
            Ok(()) => {
                self.base = self.config.clone();
                self.dirty = false;
                self.status = format!("сохранено в {}", config::config_path().display());
            }
            Err(err) => self.status = format!("не удалось сохранить: {err}"),
        }
    }

    /// Клавиши списка языков.
    fn on_languages_key(&mut self, key: KeyEvent) {
        let codes: Vec<&'static str> = puptr_core::lang::languages()
            .map(|(code, _)| code)
            .collect();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'й') => {
                self.languages_open = false;
                self.status = "языки: изменения вступят после s".into();
            }
            KeyCode::Char('s' | 'ы') => {
                self.languages_open = false;
                self.save();
            }
            KeyCode::Up | KeyCode::Char('k' | 'л') => {
                self.language_cursor = self.language_cursor.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j' | 'о') => {
                self.language_cursor =
                    (self.language_cursor + 1).min(codes.len().saturating_sub(1));
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                let Some(code) = codes.get(self.language_cursor).copied() else {
                    return;
                };
                if code == self.config.general.native_lang {
                    self.status = "родной язык отключить нельзя".into();
                    return;
                }
                if self.config.general.language_enabled(code) {
                    if code == self.config.general.compose_lang
                        || code == self.config.general.read_lang
                    {
                        self.status = "этот язык выбран для перевода — сначала смените его".into();
                        return;
                    }
                    self.config
                        .general
                        .enabled_languages
                        .retain(|candidate| candidate != code);
                    self.status = format!("язык {code} выключен");
                } else {
                    self.config.general.enabled_languages.push(code.to_string());
                    self.status = format!("язык {code} включён");
                }
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn on_key(&mut self, key: KeyEvent) {
        // Ждём нажатия комбинации — обрабатываем его отдельно.
        if self.capturing {
            self.capture(key);
            return;
        }

        // ── мастер подключения ────────────────────────────────────
        if self.wizard.is_some() {
            self.on_wizard_key(key);
            return;
        }

        // ── подтверждение удаления ────────────────────────────────
        if self.confirm_delete {
            match key.code {
                KeyCode::Enter => self.delete_active(),
                KeyCode::Esc => {
                    self.confirm_delete = false;
                    self.status = "удаление отменено".into();
                }
                _ => {}
            }
            return;
        }

        // ── управление языками ────────────────────────────────────
        if self.languages_open {
            self.on_languages_key(key);
            return;
        }

        // ── открыт выбор из списка ────────────────────────────────
        if self.picker.is_some() {
            self.on_picker_key(key);
            return;
        }

        // ── режим правки текста ───────────────────────────────────
        if let Some(buffer) = self.editing.as_mut() {
            match key.code {
                KeyCode::Enter => {
                    let input = buffer.clone();
                    let field = self.current();
                    match field.apply(&mut self.config, &input) {
                        Ok(()) => {
                            self.after_field_change(field);
                            self.status = if field.kind() == Kind::Secret {
                                format!("{}: сохранено", field.label())
                            } else {
                                self.dirty = true;
                                format!("{}: {input}", field.label())
                            };
                        }
                        Err(message) => self.status = format!("ошибка: {message}"),
                    }
                    self.editing = None;
                }
                KeyCode::Esc => {
                    self.editing = None;
                    self.status = "правка отменена".into();
                }
                KeyCode::Char(ch) => buffer.push(ch),
                KeyCode::Backspace => {
                    buffer.pop();
                }
                _ => {}
            }
            return;
        }

        // ── обычный режим ─────────────────────────────────────────
        // Латинские и кириллические клавиши: в русской раскладке приходит
        // «й»/«ы»/«о»/«л», а не q/s/j/k — обрабатываем оба варианта.
        match key.code {
            KeyCode::Char('q' | 'й') | KeyCode::Esc => {
                if self.dirty && !self.confirm_quit {
                    self.confirm_quit = true;
                    self.status =
                        "Есть несохранённые изменения: s — сохранить, q/Esc ещё раз — выйти без сохранения"
                            .into();
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Tab => {
                self.confirm_quit = false;
                self.switch_tab();
            }
            KeyCode::Char('s' | 'ы') if self.tab != Tab::Hotkeys => self.save(),
            KeyCode::Up | KeyCode::Char('k' | 'л') => {
                self.confirm_quit = false;
                self.move_selection(-1);
            }
            KeyCode::Down | KeyCode::Char('j' | 'о') => {
                self.confirm_quit = false;
                self.move_selection(1);
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                self.confirm_quit = false;
                match self.tab {
                    Tab::Settings | Tab::Llm => self.activate(),
                    Tab::Hotkeys => self.start_capture(),
                }
            }
            _ => {
                self.confirm_quit = false;
            }
        }
    }

    fn switch_tab(&mut self) {
        self.tab = match self.tab {
            Tab::Settings => Tab::Llm,
            Tab::Llm => Tab::Hotkeys,
            Tab::Hotkeys => Tab::Settings,
        };
        self.editing = None;
        self.picker = None;
        if self.tab == Tab::Hotkeys {
            // Список занятых комбинаций читаем при входе на вкладку,
            // а не на каждой отрисовке.
            self.busy = hotkeys::busy();
        }
        if self.tab == Tab::Llm {
            if self.active_id().is_none() {
                self.llm_selected = self
                    .llm_fields()
                    .iter()
                    .position(|field| *field == Field::LlmAdd)
                    .unwrap_or(0);
            }
            self.ensure_models_loaded();
        }
        self.status = match self.tab {
            Tab::Settings => "↑↓ выбор · Enter изменить · s сохранить · q выход",
            Tab::Llm => "↑↓ выбор · Enter изменить · Tab вкладки · s сохранить · q выход",
            Tab::Hotkeys => "↑↓ выбор · Enter назначить · q выход",
        }
        .into();
    }

    fn move_selection(&mut self, delta: i32) {
        let llm_fields = self.llm_fields();
        let len = match self.tab {
            Tab::Settings => FIELDS.len(),
            Tab::Llm => llm_fields.len(),
            Tab::Hotkeys => hotkeys::ACTIONS.len(),
        } as i32;
        let current = match self.tab {
            Tab::Settings => self.selected,
            Tab::Llm => self.llm_selected,
            Tab::Hotkeys => self.hotkey,
        } as i32;
        let next = (current + delta).clamp(0, len - 1) as usize;
        match self.tab {
            Tab::Settings => self.selected = next,
            Tab::Llm => self.llm_selected = next,
            Tab::Hotkeys => self.hotkey = next,
        }
    }

    fn start_capture(&mut self) {
        let action = &hotkeys::ACTIONS[self.hotkey.min(hotkeys::ACTIONS.len() - 1)];
        self.capturing = true;
        self.status = format!("{}: нажмите сочетание · Esc — отмена", action.label);
    }

    /// Назначение комбинации: проверяем занятость и сохраняем.
    fn capture(&mut self, key: KeyEvent) {
        // На Windows нажатие Alt/Ctrl/Shift само по себе приходит как KeyCode::Modifier;
        // ждём основную клавишу, не сбрасывая режим записи хоткея.
        if matches!(key.code, KeyCode::Modifier(_)) {
            return;
        }

        self.capturing = false;

        if key.code == KeyCode::Esc {
            self.status = "назначение отменено".into();
            return;
        }

        let Some(combo) = hotkeys::combo_from_key(&key) else {
            self.status = "эту клавишу назначить нельзя — попробуйте другую".into();
            return;
        };
        let action = &hotkeys::ACTIONS[self.hotkey.min(hotkeys::ACTIONS.len() - 1)];

        if let Some(reason) = hotkeys::warning(&combo) {
            self.status = format!("{}: {reason}", hotkeys::display_combo(&combo));
            return;
        }
        if let Some(who) = hotkeys::occupied_by(&combo, Some(action.id)) {
            self.status = format!("{} занята: {who}", hotkeys::display_combo(&combo));
            return;
        }

        let result = hotkeys::set_binding(action, &combo);
        // Файл мог сохраниться, даже если Hyprland не смог его применить.
        self.combos = hotkeys::current();
        self.busy = hotkeys::busy();
        match result {
            Ok(()) => {
                self.status = format!(
                    "{} → {} · сохранено",
                    action.label,
                    hotkeys::display_combo(&combo)
                );
            }
            Err(err) => self.status = format!("ошибка: {err}"),
        }
    }

    /// Статус комбинации для показа в списке.
    pub(crate) fn combo_status(&self, action: &hotkeys::Action, combo: &str) -> (String, Color) {
        if combo.is_empty() {
            return ("не назначено".into(), STATUS_WARN);
        }
        if hotkeys::warning(combo).is_some() {
            // Коротко: полностью объясняем в подвале.
            return ("! не сработает".into(), STATUS_WARN);
        }
        for other in hotkeys::ACTIONS {
            if other.id == action.id {
                continue;
            }
            let other_combo = self.combos.get(other.id).map(String::as_str).unwrap_or("");
            if !other_combo.is_empty() && hotkeys::same_combo(combo, other_combo) {
                return ("занята другим действием".into(), STATUS_BUSY);
            }
        }
        match self.busy.get(&hotkeys::normalized_key(combo)) {
            Some(who) => (format!("занята: {who}"), STATUS_BUSY),
            None => ("свободна".into(), STATUS_FREE),
        }
    }

    /// Enter: у списка — открыть выбор, у переключателя — поменять,
    /// у текста — строку ввода, у секрета — ввод ключа.
    fn activate(&mut self) {
        let field = self.current();
        match field.kind() {
            Kind::Choice => {
                if field == Field::LlmModel && connection(&self.config).is_none() {
                    self.status = "сначала добавьте подключение".into();
                    return;
                }
                let options = if field == Field::LlmModel {
                    self.model_options()
                } else {
                    field.options(&self.config, &self.ui)
                };
                if options.is_empty() {
                    self.status = "нет доступных вариантов".into();
                    return;
                }
                let current = field.raw_value(&self.config);
                let index = options
                    .iter()
                    .position(|(value, _)| *value == current)
                    .unwrap_or(0);
                self.picker = Some(Picker {
                    field,
                    options,
                    index,
                });
            }
            Kind::Action => match field {
                Field::LlmAdd => self.open_wizard(),
                Field::LlmDelete => self.request_delete(),
                Field::LlmRefresh => self.refresh_models(),
                Field::LlmAdvanced => {
                    self.advanced = !self.advanced;
                    self.status = if self.advanced {
                        "технические поля показаны".into()
                    } else {
                        "технические поля скрыты".into()
                    };
                }
                Field::Languages => {
                    self.languages_open = true;
                    self.language_cursor = 0;
                    self.status = "Space — включить/выключить · Esc — закрыть".into();
                }
                _ => {}
            },
            Kind::Info => {}
            Kind::Toggle => {
                if field == Field::Hints {
                    self.config.general.hints = !self.config.general.hints;
                }
                self.dirty = true;
                self.status = format!("{}: {}", field.label(), field.value(&self.config));
            }
            Kind::Text | Kind::Secret => {
                self.editing = Some(if field.kind() == Kind::Secret {
                    String::new()
                } else {
                    field.value(&self.config)
                });
            }
        }
    }

    fn on_picker_key(&mut self, key: KeyEvent) {
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k' | 'л') => {
                picker.index = picker.index.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j' | 'о') => {
                picker.index = (picker.index + 1).min(picker.options.len() - 1);
            }
            KeyCode::Char(ch) => {
                // Поиск по первым буквам.
                let needle = ch.to_lowercase().next().unwrap_or(ch);
                if let Some(pos) = picker.options.iter().position(|(value, label)| {
                    value.to_lowercase().starts_with(needle)
                        || label.to_lowercase().starts_with(needle)
                }) {
                    picker.index = pos;
                }
            }
            KeyCode::Enter => {
                let field = picker.field;
                let Some((value, label)) = picker.options.get(picker.index).cloned() else {
                    self.picker = None;
                    return;
                };

                if field == Field::LlmModel {
                    match value.as_str() {
                        MODEL_MANUAL => {
                            self.picker = None;
                            self.editing = Some(
                                connection(&self.config)
                                    .map(|item| item.model.clone())
                                    .unwrap_or_default(),
                            );
                            self.status = "введите имя модели вручную".into();
                            return;
                        }
                        MODEL_REFRESH => {
                            self.picker = None;
                            self.refresh_models();
                            return;
                        }
                        _ => {}
                    }
                }

                match field.apply(&mut self.config, &value) {
                    Ok(()) => {
                        self.after_field_change(field);
                        self.dirty = true;
                        self.status = format!("{}: {label}", field.label());
                    }
                    Err(message) => self.status = format!("ошибка: {message}"),
                }
                self.picker = None;
            }
            KeyCode::Esc => self.picker = None,
            _ => {}
        }
    }

    /// Пояснение для нижней панели — зависит от вкладки.
    pub(crate) fn current_help(&self) -> String {
        match self.tab {
            Tab::Settings | Tab::Llm => self.current().help().to_string(),
            Tab::Hotkeys => {
                let action = &hotkeys::ACTIONS[self.hotkey.min(hotkeys::ACTIONS.len() - 1)];
                let combo = self.combos.get(action.id).map(String::as_str).unwrap_or("");

                if self.capturing {
                    #[cfg(unix)]
                    return "Нажмите сочетание · Esc — отмена. Занятые хоткеи перехватывает Hyprland.".into();
                    #[cfg(not(unix))]
                    return "Нажмите сочетание · Esc — отмена. Системные сочетания могут перехватываться Windows.".into();
                }
                if combo.is_empty() {
                    return format!(
                        "Enter — назначить. Пример: {}. Сохранение сразу, в любой раскладке.",
                        hotkeys::display_combo(action.default_combo)
                    );
                }

                // Если с текущей комбинацией беда — объясняем именно её,
                // иначе подсказываем, как назначить новую.
                if let Some(reason) = hotkeys::warning(combo) {
                    return format!("{}: {reason}", hotkeys::display_combo(combo));
                }
                let (status, _) = self.combo_status(action, combo);
                if status.starts_with("занята") {
                    return format!(
                        "{} — {status}. Enter — выбрать другую.",
                        hotkeys::display_combo(combo)
                    );
                }

                "Enter — изменить · сохранение сразу · раскладка не важна".into()
            }
        }
    }
}

fn main() -> Result<()> {
    let config = Config::load()?;

    // `--dump` рисует экран в память и печатает текстом — удобно смотреть
    // вёрстку без запуска в терминале.
    if std::env::args().any(|arg| arg == "--dump") {
        return dump(config);
    }

    let mut app = App::new(config);

    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &mut app);
    ratatui::restore();
    result
}

fn dump(config: Config) -> Result<()> {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let width = 100u16;

    for tab in [Tab::Settings, Tab::Llm, Tab::Hotkeys] {
        let mut app = App::new(config.clone());
        app.tab = tab;
        if tab == Tab::Hotkeys {
            app.busy = hotkeys::busy();
        }

        let mut terminal = Terminal::new(TestBackend::new(width, 34))?;
        terminal.draw(|frame| app.draw(frame))?;

        let buffer = terminal.backend().buffer();
        let cells: Vec<String> = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol().to_string())
            .collect();
        for row in cells.chunks(width as usize) {
            println!("{}", row.concat().trim_end());
        }
        println!();
    }
    Ok(())
}

fn run(terminal: &mut ratatui::DefaultTerminal, app: &mut App) -> Result<()> {
    while !app.quit {
        // Результат каталога приходит по каналу и не блокирует Wayland-цикл
        // интерфейса: просто забираем его перед отрисовкой.
        app.poll_background();
        terminal.draw(|frame| app.draw(frame))?;

        // Пока ждём модели — просыпаемся чаще, иначе хватает 400 мс на
        // анимацию огонька.
        let timeout = if app.background.is_some() {
            Duration::from_millis(50)
        } else {
            Duration::from_millis(400)
        };
        if event::poll(timeout)? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    app.on_key(key);
                }
            }
        } else {
            app.ui.tick = app.ui.tick.wrapping_add(1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{style_id, unique_connection_id, unique_key_env, unique_label};
    use crate::wizard::WizardStep;
    use puptr_core::config::LlmConnection;
    use puptr_core::models::ModelInfo;

    fn config_with(preset_id: &str) -> Config {
        let mut config = Config::default();
        let preset = config::provider_preset(preset_id).expect("пресет существует");
        config
            .engine
            .llm
            .connections
            .insert(preset.id.to_string(), LlmConnection::from_preset(preset));
        config.engine.llm.active = preset.id.to_string();
        config
    }

    #[test]
    fn settings_do_not_offer_removed_insertion_modes() {
        for field in FIELDS {
            assert_ne!(field.label(), "Как вставлять перевод");
            assert!(!field.help().contains("type —"));
        }
        assert_eq!(
            FIELDS
                .iter()
                .filter(|field| field.kind() == Kind::Toggle)
                .count(),
            1
        );
    }

    #[test]
    fn language_pickers_only_offer_enabled_languages() {
        let mut config = Config::default();
        config.general.enabled_languages = vec!["ru".into(), "en".into()];
        let options = Field::ComposeLang.options(&config, &Ui { tick: 0 });
        let codes: Vec<&str> = options.iter().map(|(code, _)| code.as_str()).collect();
        assert_eq!(codes, vec!["en", "ru"]);
    }

    #[test]
    fn language_manager_adds_removes_and_protects_native() {
        use crossterm::event::KeyModifiers;

        let mut app = App::new(Config::default());
        app.tab = Tab::Settings;
        app.selected = FIELDS
            .iter()
            .position(|field| *field == Field::Languages)
            .unwrap();
        app.activate();
        assert!(app.languages_open);

        let japanese = puptr_core::lang::languages()
            .position(|(code, _)| code == "ja")
            .unwrap();
        app.language_cursor = japanese;
        app.on_languages_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert!(app.config.general.language_enabled("ja"));
        assert!(app.dirty);

        let russian = puptr_core::lang::languages()
            .position(|(code, _)| code == "ru")
            .unwrap();
        app.language_cursor = russian;
        app.on_languages_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert!(app.config.general.language_enabled("ru"));
        assert!(app.status.contains("родной"));
    }

    #[test]
    fn hotkeys_fit_narrow_and_regular_terminals_with_readable_combos() {
        use ratatui::{Terminal, backend::TestBackend};
        for width in [40, 58, 64, 80, 100] {
            let mut app = App::new(Config::default());
            app.tab = Tab::Hotkeys;
            app.combos = hotkeys::ACTIONS
                .iter()
                .map(|action| (action.id.to_string(), action.default_combo.to_string()))
                .collect();
            let mut terminal = Terminal::new(TestBackend::new(width, 30)).unwrap();
            terminal.draw(|frame| app.draw(frame)).unwrap();
            let screen: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            for action in hotkeys::ACTIONS {
                assert!(
                    screen.contains(action.label),
                    "width {width}: {} не помещается",
                    action.label
                );
                assert!(
                    screen.contains(&hotkeys::display_combo(action.default_combo)),
                    "width {width}: хоткей не помещается"
                );
            }
            assert_eq!(
                screen.matches("свободно").count(),
                hotkeys::ACTIONS.len(),
                "width {width}: статус обрезан"
            );
            assert!(!screen.contains("code:"));
        }
    }

    #[test]
    fn unassigned_hotkeys_are_not_reported_as_active_or_free() {
        let mut app = App::new(Config::default());
        app.tab = Tab::Hotkeys;
        app.combos.clear();
        assert_eq!(app.combo_status(&hotkeys::ACTIONS[0], "").0, "не назначено");
        assert!(app.current_help().contains("назначить"));
        assert!(app.current_help().contains("Alt+X"));
    }

    #[test]
    fn rejects_engine_that_does_not_exist() {
        let mut config = Config::default();
        let error = Field::EngineDefault
            .apply(&mut config, "deepl")
            .unwrap_err();
        assert!(error.contains("не реализован"), "{error}");
    }

    #[test]
    fn accepts_known_engines_and_keeps_order() {
        let mut config = Config::default();
        Field::EngineDefault.apply(&mut config, "google").unwrap();
        assert_eq!(config.engine.default, "google");
        Field::EngineFallback.apply(&mut config, "mozhi").unwrap();
        assert_eq!(config.engine.order, vec!["google", "mozhi"]);
        // Резервный не может совпадать с основным.
        assert!(Field::EngineFallback.apply(&mut config, "google").is_err());
    }

    #[test]
    fn provider_preset_fills_address_model_and_key_name() {
        let mut config = Config::default();
        Field::LlmProvider.apply(&mut config, "ollama").unwrap();
        assert_eq!(config.engine.llm.active, "ollama");
        let connection = config.engine.llm.active_connection().unwrap();
        assert_eq!(connection.base_url, "http://localhost:11434/v1");
        assert_eq!(connection.model, "qwen2.5");
        assert_eq!(connection.api_key_env, "OLLAMA_API_KEY");

        Field::LlmProvider.apply(&mut config, "opencode").unwrap();
        assert_eq!(config.engine.llm.active, "opencode");
        assert!(!config.engine.llm.connections.contains_key("ollama"));
        let connection = config.engine.llm.active_connection().unwrap();
        assert_eq!(
            connection.base_url,
            "https://opencode.ai/inference/openai/v1"
        );
        assert_eq!(connection.api_key_env, "OPENCODE_API_KEY");
    }

    #[test]
    fn validates_language_and_temperature() {
        let mut config = Config::default();
        assert!(Field::NativeLang.apply(&mut config, "xx").is_err());
        assert!(Field::NativeLang.apply(&mut config, "DE").is_ok());
        assert_eq!(config.general.native_lang, "de");

        assert!(Field::LlmTemperature.apply(&mut config, "abc").is_err());
        assert!(Field::LlmTemperature.apply(&mut config, "5").is_err());
        assert!(Field::LlmTemperature.apply(&mut config, "0.5").is_ok());
    }

    #[test]
    fn temperature_help_explains_the_effect_in_plain_words() {
        let help = Field::LlmTemperature.help();
        assert!(help.contains("0.0"), "{help}");
        assert!(help.contains("0.2–0.5"), "{help}");
        assert!(help.contains("вольностей"), "{help}");
    }

    #[test]
    fn picker_opens_for_choice_fields() {
        let mut app = App::new(Config::default());
        app.selected = FIELDS
            .iter()
            .position(|field| *field == Field::EngineDefault)
            .unwrap();
        app.activate();
        let picker = app.picker.as_ref().expect("должен открыться выбор");
        // Только реально существующие движки — без «deepl».
        let values: Vec<&str> = picker.options.iter().map(|(v, _)| v.as_str()).collect();
        assert!(values.contains(&"mozhi"));
        assert!(!values.contains(&"deepl"));
    }

    #[test]
    fn pickers_open_on_the_current_value_not_the_first_item() {
        let mut config = Config::default();
        config.general.compose_lang = "de".into();
        config.engine.default = "llm".into();
        config.engine.order = vec!["llm".into(), "google".into()];
        let mut app = App::new(config);

        for (field, expected) in [
            (Field::ComposeLang, "de"),
            (Field::EngineDefault, "llm"),
            (Field::EngineFallback, "google"),
        ] {
            app.selected = FIELDS.iter().position(|item| *item == field).unwrap();
            app.activate();
            let picker = app.picker.as_ref().expect("должен открыться список");
            assert_eq!(
                picker.options[picker.index].0,
                expected,
                "{} открылся не на текущем значении",
                field.label()
            );
            app.picker = None;
        }
    }

    #[test]
    fn text_and_secret_fields_open_editing() {
        let mut app = App::new(config_with("openai"));
        app.tab = Tab::Llm;
        app.llm_selected = app
            .llm_fields()
            .iter()
            .position(|field| *field == Field::LlmPrompt)
            .unwrap();
        app.activate();
        assert!(app.editing.is_some(), "текстовое поле открывает ввод");

        app.editing = None;
        app.advanced = true;
        app.llm_selected = app
            .llm_fields()
            .iter()
            .position(|field| *field == Field::LlmApiKey)
            .unwrap();
        app.activate();
        assert_eq!(app.editing.as_deref(), Some(""), "ключ вводится пустым");
    }

    #[test]
    fn style_presets_fill_the_instruction_and_custom_is_kept() {
        let mut config = Config::default();
        Field::LlmStyle.apply(&mut config, "work").unwrap();
        assert_eq!(style_id(&config.engine.llm.prompt), "work");
        assert!(config.engine.llm.prompt.contains("рабочей переписки"));

        config.engine.llm.prompt = "Мой собственный стиль.".into();
        assert_eq!(style_id(&config.engine.llm.prompt), "custom");
        Field::LlmStyle.apply(&mut config, "custom").unwrap();
        assert_eq!(
            config.engine.llm.prompt, "Мой собственный стиль.",
            "«Свой» не должен затирать инструкцию"
        );
    }

    #[test]
    fn max_tokens_is_validated() {
        let mut config = Config::default();
        assert!(Field::LlmMaxTokens.apply(&mut config, "0").is_err());
        assert!(Field::LlmMaxTokens.apply(&mut config, "500").is_ok());
        assert_eq!(config.engine.llm.max_tokens, 500);
    }

    #[test]
    fn new_connection_ids_labels_and_key_names_do_not_collide() {
        let config = config_with("openai");
        assert_eq!(unique_connection_id(&config, "openai"), "openai-2");
        assert_eq!(
            unique_label(&config, "OpenAI API — по ключу"),
            "OpenAI API — по ключу 2"
        );
        assert_eq!(
            unique_key_env(&config, "OPENAI_API_KEY"),
            "OPENAI_API_KEY_2"
        );
        assert_eq!(unique_key_env(&config, "CUSTOM_API_KEY"), "CUSTOM_API_KEY");
    }

    #[test]
    fn wizard_adds_an_ollama_connection_without_touching_keyring() {
        let mut app = App::new(Config::default());
        app.open_wizard();
        let index = config::PROVIDERS
            .iter()
            .position(|preset| preset.id == "ollama")
            .unwrap();
        app.wizard.as_mut().unwrap().provider_index = index;
        app.wizard_choose_provider();
        assert_eq!(
            app.wizard.as_ref().unwrap().step,
            WizardStep::Models,
            "локальному сервису ключ не нужен"
        );

        // Фоновый запрос не ждём: мастер может работать с готовым списком.
        app.background = None;
        app.wizard.as_mut().unwrap().models = ModelsState::Ready(Vec::new());
        app.finish_wizard("qwen2.5".into());

        let id = app.config.engine.llm.active.clone();
        assert!(id.starts_with("ollama"), "{id}");
        let connection = connection(&app.config).unwrap();
        assert_eq!(connection.model, "qwen2.5");
        assert_eq!(connection.provider, "ollama");
        assert!(app.dirty, "новое подключение нужно сохранить");
        assert!(app.wizard.is_none());
    }

    #[test]
    fn wizard_custom_without_key_sends_no_authorization_header() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(String::new()));
        let captured_clone = Arc::clone(&captured);
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            *captured_clone.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"data":[{"id":"local-chat"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        });

        let mut app = App::new(Config::default());
        app.open_wizard();
        let custom_idx = config::PROVIDERS
            .iter()
            .position(|preset| preset.id == "custom")
            .unwrap();
        app.wizard.as_mut().unwrap().provider_index = custom_idx;
        app.wizard_choose_provider();
        app.wizard.as_mut().unwrap().buffer = format!("http://{addr}/v1");
        app.wizard_enter_endpoint();
        // Оставляем ключ пустым.
        app.wizard_enter_key();

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while app.background.is_some() && std::time::Instant::now() < deadline {
            app.poll_background();
            std::thread::sleep(Duration::from_millis(10));
        }
        server.join().unwrap();

        let request = captured.lock().unwrap().to_lowercase();
        assert!(
            !request.contains("authorization:"),
            "без ключа заголовок Authorization не должен отправляться: {request}"
        );
    }

    #[test]
    fn unsaved_changes_require_confirmation_before_quit() {
        use crossterm::event::KeyModifiers;

        let mut app = App::new(Config::default());
        app.dirty = true;
        app.on_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(!app.quit, "первый q должен предупредить о потере изменений");
        assert!(app.confirm_quit);
        assert!(app.status.contains("несохранённые"));

        app.on_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(app.quit, "повторный q подтверждает выход без сохранения");
    }

    #[test]
    fn model_options_include_provider_models_manual_and_refresh() {
        let mut app = App::new(config_with("openai"));
        let id = app.config.engine.llm.active.clone();
        app.models.insert(
            id,
            ModelsState::Ready(vec![ModelInfo {
                id: "m1".into(),
                name: "Model One".into(),
            }]),
        );
        let options = app.model_options();
        assert!(options.iter().any(|(value, _)| value == "m1"));
        assert!(options.iter().any(|(value, _)| value == MODEL_MANUAL));
        assert!(options.iter().any(|(value, _)| value == MODEL_REFRESH));
    }

    #[test]
    fn the_last_connection_cannot_be_deleted() {
        let mut app = App::new(config_with("openai"));
        app.request_delete();
        assert!(!app.confirm_delete);
        assert!(app.status.contains("единственное"), "{}", app.status);
        assert_eq!(app.config.engine.llm.connections.len(), 1);
    }

    #[test]
    fn api_key_requires_a_provider_before_touching_the_store() {
        let mut config = config_with("openai");
        config
            .engine
            .llm
            .active_connection_mut()
            .unwrap()
            .api_key_env
            .clear();
        let error = Field::LlmApiKey.apply(&mut config, "sk-test").unwrap_err();
        assert!(error.contains("провайдера"), "{error}");
    }

    #[test]
    fn renders_without_a_real_terminal() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let backend = TestBackend::new(110, 32);
        let mut terminal = Terminal::new(backend).unwrap();
        let app = App::new(Config::default());
        terminal.draw(|frame| app.draw(frame)).unwrap();

        let buffer = terminal.backend().buffer();
        let screen: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(screen.contains("puptr"));
        assert!(screen.contains("Основной движок"));
        assert!(screen.contains("Нейросеть"));
    }

    #[test]
    fn small_terminal_scrolls_to_last_advanced_field_and_last_language() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        // Низкий терминал: 20 строк — без учёта заголовков секций последнее поле не влезало.
        let mut app = App::new(config_with("openai"));
        app.tab = Tab::Llm;
        app.advanced = true;
        app.llm_selected = app.llm_fields().len() - 1;
        let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            screen.contains("Ключ API"),
            "последнее техническое поле должно быть видно при прокрутке"
        );

        // Модалка «Языки» в 18-строчном терминале должна докручиваться до последнего языка.
        let last_code = puptr_core::lang::languages().last().unwrap().0;
        app.tab = Tab::Settings;
        app.languages_open = true;
        app.language_cursor = puptr_core::lang::languages().count() - 1;
        let mut terminal = Terminal::new(TestBackend::new(90, 18)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(
            screen.contains(&format!("{last_code} —")),
            "последний язык ({last_code}) должен быть виден при прокрутке"
        );
    }

    #[test]
    fn empty_state_does_not_invent_a_connection_or_model() {
        let app = App::new(Config::default());
        assert!(app.config.engine.llm.connections.is_empty());
        assert_eq!(Field::LlmModel.value(&app.config), "не выбрана");
        assert_eq!(Field::LlmActive.value(&app.config), "нет подключения");
        assert!(app.llm_status().contains("добавьте подключение"));
        let fields = app.llm_fields();
        assert!(!fields.contains(&Field::LlmActive));
        assert!(!fields.contains(&Field::LlmDelete));
        assert!(!fields.contains(&Field::LlmAdvanced));
    }

    #[test]
    fn chatgpt_connection_hides_unsupported_temperature_and_limit() {
        let app = App::new(config_with("chatgpt"));
        let fields = app.llm_fields();
        assert!(!fields.contains(&Field::LlmTemperature));
        assert!(!fields.contains(&Field::LlmMaxTokens));
        assert!(!fields.contains(&Field::LlmAdvanced));
        assert!(!fields.contains(&Field::LlmApiKey));
        assert!(fields.contains(&Field::LlmStyle));
        assert!(fields.contains(&Field::LlmPrompt));
    }

    #[test]
    fn advanced_fields_are_hidden_until_requested() {
        let mut app = App::new(config_with("openai"));
        assert!(!app.llm_fields().contains(&Field::LlmProvider));

        app.tab = Tab::Llm;
        app.llm_selected = app
            .llm_fields()
            .iter()
            .position(|field| *field == Field::LlmAdvanced)
            .unwrap();
        app.activate();
        assert!(app.advanced);
        assert!(app.llm_fields().contains(&Field::LlmProvider));
        assert!(app.llm_fields().contains(&Field::LlmApiKey));

        app.llm_selected = app
            .llm_fields()
            .iter()
            .position(|field| *field == Field::LlmAdvanced)
            .unwrap();
        app.activate();
        assert!(!app.advanced);
        assert!(!app.llm_fields().contains(&Field::LlmProvider));
    }

    #[test]
    fn llm_tab_shows_connection_model_and_style_fields() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut app = App::new(config_with("openai"));
        app.tab = Tab::Llm;
        let mut terminal = Terminal::new(TestBackend::new(110, 34)).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        for label in [
            "Активное подключение",
            "Добавить подключение",
            "Модель",
            "Стиль перевода",
            "Температура",
            "Дополнительно",
        ] {
            assert!(screen.contains(label), "{label} не отображается");
        }
    }

    #[test]
    fn modifier_keypress_alone_does_not_cancel_hotkey_capture() {
        use crossterm::event::{KeyModifiers, ModifierKeyCode};

        let mut app = App::new(Config::default());
        app.tab = Tab::Hotkeys;
        app.start_capture();
        assert!(app.capturing);

        app.capture(KeyEvent::new(
            KeyCode::Modifier(ModifierKeyCode::LeftAlt),
            KeyModifiers::ALT,
        ));
        assert!(app.capturing);
    }
}
