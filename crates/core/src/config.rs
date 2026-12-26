//! Конфигурация: схема `config.toml`, загрузка и сохранение.
//!
//! Путь по умолчанию: `~/.config/puptranslate/config.toml` (XDG).
//! Если файла нет — работаем на значениях по умолчанию, ничего не падает.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::Result;

/// Корневой конфиг.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub engine: EngineSection,
    #[serde(default, skip_serializing_if = "DesktopSection::is_default")]
    pub desktop: DesktopSection,
}

/// Настройки настольного режима (используются на Windows).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopSection {
    /// Глобальный хоткей перевода выделенного текста (например, `Alt+X`).
    pub hotkey: String,
    /// Глобальный хоткей перевода буфера обмена без `Ctrl+C` (для терминалов и картинок).
    pub clipboard_hotkey: String,
    /// Глобальный хоткей распознавания и перевода области экрана (OCR, например `Ctrl+Alt+Q`).
    pub ocr_hotkey: String,
    /// Хоткей выбора языка перевода с родного.
    pub pick_compose_hotkey: String,
    /// Хоткей выбора языка перевода чужого текста.
    pub pick_read_hotkey: String,
    /// Глобальный хоткей открытия настроек (`puptr-gui` / `puptr-tui`).
    pub tui_hotkey: String,
    /// Автоматически вставлять перевод родного текста в активное поле ввода.
    pub auto_insert: bool,
    /// Показывать плавающий значок-облачко у курсора после выделения текста мышью.
    pub selection_icon: bool,
    /// Переводить выделенный текст после кругового жеста курсором мыши.
    pub circle_gesture: bool,
    /// Путь к `goldendict.exe` / `goldendict-ng.exe` (пусто = автопоиск).
    pub goldendict_path: String,
    /// Язык интерфейса Windows-настроек, трея и облачка (`auto`, `ru`, `en`, `uk`).
    pub ui_lang: String,
}

impl Default for DesktopSection {
    fn default() -> Self {
        Self {
            hotkey: "Alt+X".into(),
            clipboard_hotkey: "Ctrl+Alt+C".into(),
            ocr_hotkey: "Ctrl+Alt+Q".into(),
            pick_compose_hotkey: "Ctrl+Alt+X".into(),
            pick_read_hotkey: "Ctrl+Alt+Y".into(),
            tui_hotkey: "Ctrl+Alt+T".into(),
            auto_insert: true,
            selection_icon: false,
            circle_gesture: false,
            goldendict_path: String::new(),
            ui_lang: "auto".into(),
        }
    }
}

impl DesktopSection {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Общие настройки.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    /// Родной язык пользователя. По нему определяется направление перевода.
    pub native_lang: String,
    /// Куда переводить родной текст (вставка в строку ввода).
    pub compose_lang: String,
    /// На какой язык переводить чужой текст (облачко у курсора).
    pub read_lang: String,
    /// Тема оформления облачка (см. `puptr_popup::theme`).
    pub theme: String,
    /// Показывать в облачке подсказку про горячие клавиши.
    pub hints: bool,
    /// Включённые языки: видны в списках и участвуют в определении.
    ///
    /// Модели всех языков встроены в сборку; список управляет только тем,
    /// какие из них активны.
    pub enabled_languages: Vec<String>,
}

/// Настройки движков перевода.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineSection {
    /// Движок по умолчанию.
    pub default: String,
    /// Порядок движков для гонки/фолбэка.
    pub order: Vec<String>,
    /// Настройки нейросетевого движка (LLM).
    pub llm: LlmSection,
    /// Настройки локального / self-hosted сервера LibreTranslate (Argos Translate).
    #[serde(default, skip_serializing_if = "LibreTranslateSection::is_default")]
    pub libretranslate: LibreTranslateSection,
    /// Настройки офлайн-словарей StarDict (`.ifo` / `.idx` / `.dict.dz`).
    #[serde(default, skip_serializing_if = "StarDictSection::is_default")]
    pub stardict: StarDictSection,
}

/// Настройки локального или корпоративного сервера LibreTranslate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibreTranslateSection {
    /// Базовый адрес сервера (по умолчанию `http://127.0.0.1:5000`).
    pub base_url: String,
    /// Необязательное имя ключа API в окружении или системном сейфе.
    pub api_key_env: String,
}

impl Default for LibreTranslateSection {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:5000".into(),
            api_key_env: String::new(),
        }
    }
}

impl LibreTranslateSection {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Настройки офлайн-словарей StarDict (совместимых с GoldenDict).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StarDictSection {
    /// Каталоги поиска словарей (`.ifo`). Если пусто — сканируется `<config_dir>/dicts`.
    pub dirs: Vec<String>,
}

impl StarDictSection {
    pub fn is_default(&self) -> bool {
        self.dirs.is_empty()
    }
}

/// Настройки LLM-движка: выбранное подключение и «характер» перевода.
///
/// Подключение (адрес, модель, способ входа) отделено от стиля перевода
/// (инструкция, температура, лимит). Поэтому переключение сервиса не меняет
/// стиль, а несколько подключений могут жить рядом.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmSection {
    /// Идентификатор активного подключения из [`Self::connections`].
    pub active: String,
    /// Системная инструкция: задаёт стиль и подачу перевода.
    pub prompt: String,
    /// «Температура» — насколько вольным будет перевод.
    pub temperature: f64,
    /// Ограничение длины ответа в токенах.
    pub max_tokens: u32,
    /// Подключения по стабильному идентификатору.
    ///
    /// `BTreeMap` даёт предсказуемый порядок в TOML и не зависит от порядка
    /// добавления — так проще сравнивать снимки при сохранении.
    pub connections: BTreeMap<String, LlmConnection>,
}

/// Одно подключение к LLM: сервис, адрес, модель и способ входа.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConnection {
    /// Понятное человеку название подключения («OpenAI», «Рабочий ключ»).
    pub label: String,
    /// Идентификатор пресета из [`PROVIDERS`].
    pub provider: String,
    /// Адрес API без хвостового `/chat/completions`.
    pub base_url: String,
    /// Какой протокол использует подключение.
    pub wire: Wire,
    /// Имя модели у провайдера.
    pub model: String,
    /// Откуда берётся доступ.
    pub auth: AuthMethod,
    /// Имя **переменной окружения** с ключом API или записи в сейфе.
    /// Ключ и токены не хранятся в файле.
    pub api_key_env: String,
    /// Подпись аккаунта для OAuth: email из проверенного ID-токена.
    /// Не секрет и нужен только для показа в интерфейсе.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
}

/// Протокол запроса к провайдеру.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wire {
    /// OpenAI-совместимый `/chat/completions`.
    #[default]
    Chat,
    /// OpenAI `/responses` (нужен для входа по подписке ChatGPT).
    Responses,
}

/// Способ авторизации подключения.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    /// Ключ API: переменная окружения, затем системное хранилище секретов.
    #[default]
    ApiKey,
    /// Только переменная окружения — удобно для CI и разовых запусков.
    Environment,
    /// Вход по подписке (OAuth). Появится на следующем этапе.
    #[serde(rename = "oauth")]
    OAuth,
    /// Без авторизации: локальный сервер или анонимный совместимый API.
    None,
}

/// Что реально умеет провайдер.
///
/// Интерфейс скрывает неработающие переключатели вместо того, чтобы
/// показывать их и молча игнорировать.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// Принимает ли `temperature`.
    pub temperature: bool,
    /// Принимает ли ограничение длины ответа.
    pub max_tokens: bool,
    /// Можно ли получить список моделей у провайдера.
    pub model_discovery: bool,
    /// Поддерживает ли вход по подписке (OAuth).
    pub oauth: bool,
    /// Умеет ли протокол `/responses`.
    pub responses: bool,
}

/// Готовое описание известного сервиса.
///
/// TUI и движок берут отсюда адрес, модель по умолчанию и возможности —
/// список провайдеров больше не дублируется в интерфейсе.
pub struct ProviderPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    pub default_model: &'static str,
    pub api_key_env: &'static str,
    pub wire: Wire,
    pub capabilities: Capabilities,
}

/// Пресеты, которые действительно поддержаны кодом.
pub const PROVIDERS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "chatgpt",
        label: "ChatGPT — по подписке",
        base_url: "https://api.openai.com/v1",
        default_model: "",
        api_key_env: "",
        wire: Wire::Responses,
        capabilities: Capabilities {
            temperature: false,
            max_tokens: false,
            model_discovery: true,
            oauth: true,
            responses: true,
        },
    },
    ProviderPreset {
        id: "openai",
        label: "OpenAI API — по ключу",
        base_url: "https://api.openai.com/v1",
        default_model: "gpt-4o-mini",
        api_key_env: "OPENAI_API_KEY",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: true,
            responses: true,
        },
    },
    ProviderPreset {
        id: "opencode",
        label: "OpenCode Console",
        base_url: "https://opencode.ai/inference/openai/v1",
        default_model: "deepseek-v4.1-flash",
        api_key_env: "OPENCODE_API_KEY",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: true,
        },
    },
    ProviderPreset {
        id: "opencode-go",
        label: "OpenCode Go — по подписке",
        base_url: "https://opencode.ai/zen/go/v1",
        default_model: "deepseek-v4.1-flash",
        api_key_env: "OPENCODE_API_KEY",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: true,
        },
    },
    ProviderPreset {
        id: "openrouter",
        label: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        default_model: "openrouter/auto",
        api_key_env: "OPENROUTER_API_KEY",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: false,
        },
    },
    ProviderPreset {
        id: "groq",
        label: "Groq",
        base_url: "https://api.groq.com/openai/v1",
        default_model: "llama-3.3-70b-versatile",
        api_key_env: "GROQ_API_KEY",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: false,
        },
    },
    ProviderPreset {
        id: "mistral",
        label: "Mistral",
        base_url: "https://api.mistral.ai/v1",
        default_model: "mistral-small-latest",
        api_key_env: "MISTRAL_API_KEY",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: false,
        },
    },
    ProviderPreset {
        id: "deepseek",
        label: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        default_model: "deepseek-chat",
        api_key_env: "DEEPSEEK_API_KEY",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: false,
        },
    },
    ProviderPreset {
        id: "xai",
        label: "xAI (Grok)",
        base_url: "https://api.x.ai/v1",
        default_model: "grok-4",
        api_key_env: "XAI_API_KEY",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: false,
        },
    },
    ProviderPreset {
        id: "gemini",
        label: "Google Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai",
        default_model: "gemini-3.8-flash",
        api_key_env: "GEMINI_API_KEY",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: false,
        },
    },
    ProviderPreset {
        id: "ollama",
        label: "Ollama (локально, бесплатно)",
        base_url: "http://localhost:11434/v1",
        default_model: "qwen2.5",
        api_key_env: "OLLAMA_API_KEY",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: false,
        },
    },
    ProviderPreset {
        id: "lmstudio",
        label: "LM Studio (локально)",
        base_url: "http://127.0.0.1:1234/v1",
        default_model: "",
        api_key_env: "",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: false,
        },
    },
    ProviderPreset {
        id: "llamacpp",
        label: "llama.cpp (локально)",
        base_url: "http://127.0.0.1:8080/v1",
        default_model: "",
        api_key_env: "",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: false,
        },
    },
    ProviderPreset {
        id: "vllm",
        label: "vLLM (локальный сервер)",
        base_url: "http://127.0.0.1:8000/v1",
        default_model: "",
        api_key_env: "",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: true,
            oauth: false,
            responses: false,
        },
    },
    ProviderPreset {
        id: "custom",
        label: "Свой адрес",
        base_url: "",
        default_model: "",
        api_key_env: "",
        wire: Wire::Chat,
        capabilities: Capabilities {
            temperature: true,
            max_tokens: true,
            model_discovery: false,
            oauth: false,
            responses: false,
        },
    },
];

/// Найти пресет по идентификатору.
pub fn provider_preset(id: &str) -> Option<&'static ProviderPreset> {
    PROVIDERS.iter().find(|preset| preset.id == id)
}

impl LlmConnection {
    /// Создать подключение по пресету.
    pub fn from_preset(preset: &ProviderPreset) -> Self {
        Self {
            label: preset.label.to_string(),
            provider: preset.id.to_string(),
            base_url: preset.base_url.to_string(),
            wire: preset.wire,
            model: preset.default_model.to_string(),
            auth: if preset.id == "chatgpt" {
                AuthMethod::OAuth
            } else if preset.api_key_env.is_empty() {
                AuthMethod::None
            } else {
                AuthMethod::ApiKey
            },
            api_key_env: preset.api_key_env.to_string(),
            account: String::new(),
        }
    }

    /// Заполнить подключение пресетом, сохранив его идентификатор.
    pub fn apply_preset(&mut self, preset: &ProviderPreset) {
        *self = Self::from_preset(preset);
    }

    /// Возможности этого подключения.
    pub fn capabilities(&self) -> Capabilities {
        let mut capabilities = provider_preset(&self.provider).map_or(
            Capabilities {
                temperature: true,
                max_tokens: true,
                model_discovery: false,
                oauth: false,
                responses: false,
            },
            |preset| preset.capabilities,
        );
        capabilities.responses |= self.wire == Wire::Responses;
        capabilities
    }
}

impl LlmSection {
    /// Активное подключение, если оно существует.
    pub fn active_connection(&self) -> Option<&LlmConnection> {
        self.connections.get(&self.active)
    }

    /// Активное подключение для правки.
    pub fn active_connection_mut(&mut self) -> Option<&mut LlmConnection> {
        self.normalize();
        self.connections.get_mut(&self.active)
    }

    /// Если активное имя потерялось, а подключение одно — выбираем его.
    ///
    /// Несколько подключений без явного выбора не угадываем: иначе перевод
    /// мог бы уйти не в тот сервис.
    pub fn normalize(&mut self) {
        if self.connections.contains_key(&self.active) {
            return;
        }
        if self.connections.len() == 1 {
            if let Some(id) = self.connections.keys().next() {
                self.active = id.clone();
            }
        }
    }

    /// Переименовать подключение, не теряя его настроек и активности.
    ///
    /// Нужно интерфейсу: у автосозданного подключения идентификатор совпадает
    /// с пресетом, и после смены сервиса он должен стать осмысленным.
    pub fn rename_connection(&mut self, from: &str, to: &str) -> bool {
        if from == to || !self.connections.contains_key(from) || self.connections.contains_key(to) {
            return false;
        }
        let Some(connection) = self.connections.remove(from) else {
            return false;
        };
        self.connections.insert(to.to_string(), connection);
        if self.active == from {
            self.active = to.to_string();
        }
        true
    }

    /// Создать подключение OpenAI, если список пуст.
    ///
    /// Нужно только интерфейсу при первом выборе провайдера; загрузка конфига
    /// пустой список не «исправляет».
    pub fn ensure_default_connection(&mut self) -> &mut LlmConnection {
        if self.connections.is_empty() {
            let preset = provider_preset("openai").expect("пресет openai должен существовать");
            self.active = preset.id.to_string();
            self.connections
                .insert(preset.id.to_string(), LlmConnection::from_preset(preset));
        }
        self.normalize();
        self.connections
            .get_mut(&self.active)
            .expect("active указывает на существующее подключение")
    }
}

impl Default for General {
    fn default() -> Self {
        #[cfg(unix)]
        let theme = "anime".into();
        #[cfg(not(unix))]
        let theme = "fluent".into();
        Self {
            native_lang: "ru".into(),
            compose_lang: "en".into(),
            read_lang: "ru".into(),
            theme,
            hints: true,
            enabled_languages: crate::lang::DEFAULT_ENABLED
                .iter()
                .map(|code| (*code).to_string())
                .collect(),
        }
    }
}

impl General {
    /// Включён ли язык в списках и в определителе.
    pub fn language_enabled(&self, code: &str) -> bool {
        self.enabled_languages.iter().any(|item| item == code)
    }
}

impl Default for EngineSection {
    fn default() -> Self {
        Self {
            default: "mozhi".into(),
            order: vec!["mozhi".into(), "google".into()],
            llm: LlmSection::default(),
            libretranslate: LibreTranslateSection::default(),
            stardict: StarDictSection::default(),
        }
    }
}

impl Default for LlmConnection {
    fn default() -> Self {
        // Нейтральное значение для неполной ручной записи: не выдаём
        // отсутствующие поля за подключённый OpenAI.
        Self {
            label: String::new(),
            provider: "custom".into(),
            base_url: String::new(),
            wire: Wire::Chat,
            model: String::new(),
            auth: AuthMethod::None,
            api_key_env: String::new(),
            account: String::new(),
        }
    }
}

impl Default for LlmSection {
    fn default() -> Self {
        Self {
            active: String::new(),
            prompt: "Переведи текст естественно, сохраняя смысл, тон и форматирование.".into(),
            temperature: 0.2,
            max_tokens: 1024,
            connections: BTreeMap::new(),
        }
    }
}

/// Имена доступных тем оформления: пользовательские, затем встроенные.
///
/// Живёт в ядре, чтобы экран настроек мог перебирать темы, не подтягивая
/// зависимости отрисовки.
pub fn available_themes() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(config_dir().join("themes")) {
        for entry in entries.flatten() {
            if entry.path().join("theme.toml").is_file() {
                if let Some(name) = entry.file_name().to_str() {
                    names.push(name.to_string());
                }
            }
        }
    }
    names.sort();
    for builtin in THEMES {
        if !names.iter().any(|name| name == builtin) {
            names.push((*builtin).to_string());
        }
    }
    names
}

/// Имена встроенных тем облачка (см. `puptr_popup::theme`).
///
/// Список живёт в ядре, а не в крейте облачка, чтобы экран настроек мог
/// перебирать темы, не подтягивая тяжёлые зависимости отрисовки.
pub const THEMES: &[&str] = &["fluent", "fluent-dark", "fluent-light", "anime", "plain"];

/// Движки, которые реально реализованы в коде.
///
/// Экран настроек показывает только их: вписать несуществующий `deepl`
/// нельзя — такого движка нет.
pub const ENGINE_IDS: &[&str] = &["mozhi", "google", "libretranslate", "stardict", "llm"];

/// Каталог конфигурации `~/.config/puptranslate` (или `PUPTR_CONFIG_DIR` в тестах).
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PUPTR_CONFIG_DIR").filter(|value| !value.is_empty()) {
        return PathBuf::from(dir);
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("puptranslate")
}

/// Файл конфигурации.
pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

impl Config {
    /// Загрузить конфиг из стандартного пути (или значения по умолчанию).
    pub fn load() -> Result<Self> {
        Self::load_from(&config_path())
    }

    /// Загрузить конфиг из конкретного пути. Отсутствие файла — не ошибка.
    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(path)?;
        // Старые плоские поля `[engine.llm]` превращаем в одно подключение
        // до разбора: иначе serde просто проигнорирует их и пользователь
        // потеряет адрес, модель и имя ключа.
        let mut value: toml::Value = toml::from_str(&text)?;
        migrate_legacy_llm(&mut value);
        let mut config: Self = value.try_into()?;
        config.engine.llm.normalize();
        if config.general.enabled_languages.is_empty() {
            config.general.enabled_languages = General::default().enabled_languages;
        }
        let native = config.general.native_lang.clone();
        if !config.general.language_enabled(&native) {
            config.general.enabled_languages.push(native);
        }
        Ok(config)
    }

    /// Сохранить в стандартный путь.
    pub fn save(&self) -> Result<()> {
        self.save_to(&config_path())
    }

    /// Сохранить в конкретный путь (каталоги создаются при необходимости).
    ///
    /// Запись атомарная: сначала временный файл рядом, затем `rename`.
    /// Оборванное сохранение не оставит половину конфига.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        atomic_write(path, self.to_toml()?.as_bytes())
    }

    /// Сохранить, не затирая поля, которые другой процесс изменил после
    /// снимка `base`. Так открытый TUI не отменяет язык, выбранный в облачке.
    pub fn save_merged(&self, base: &Self) -> Result<()> {
        self.save_merged_to(base, &config_path())
    }

    /// То же, но в конкретный путь — для регрессий без живого конфига.
    pub fn save_merged_to(&self, base: &Self, path: &Path) -> Result<()> {
        self.save_merged_returning(base, path).map(|_| ())
    }

    /// То же, но возвращает окончательно сохранённую конфигурацию (после слияния с диском).
    pub fn save_merged_returning(&self, base: &Self, path: &Path) -> Result<Self> {
        // Ошибку разбора не превращаем в значения по умолчанию: иначе
        // сохранение затрёт файл, который пользователь ещё правит. Если файла
        // нет (удалили при открытом окне), отправной точкой служит снимок.
        let mut merged = if path.exists() {
            Self::load_from(path)?
        } else {
            base.clone()
        };
        merged.merge_changes_from(self, base);
        merged.save_to(path)?;
        Ok(merged)
    }

    /// Перенести в `self` только поля, отличающиеся от `base`.
    fn merge_changes_from(&mut self, edited: &Self, base: &Self) {
        if edited.general.native_lang != base.general.native_lang {
            self.general.native_lang = edited.general.native_lang.clone();
        }
        if edited.general.compose_lang != base.general.compose_lang {
            self.general.compose_lang = edited.general.compose_lang.clone();
        }
        if edited.general.read_lang != base.general.read_lang {
            self.general.read_lang = edited.general.read_lang.clone();
        }
        if edited.general.theme != base.general.theme {
            self.general.theme = edited.general.theme.clone();
        }
        if edited.general.hints != base.general.hints {
            self.general.hints = edited.general.hints;
        }
        if edited.general.enabled_languages != base.general.enabled_languages {
            self.general.enabled_languages = edited.general.enabled_languages.clone();
        }

        if edited.engine.default != base.engine.default {
            self.engine.default = edited.engine.default.clone();
        }
        if edited.engine.order != base.engine.order {
            self.engine.order = edited.engine.order.clone();
        }

        let (edited_llm, base_llm) = (&edited.engine.llm, &base.engine.llm);
        let llm = &mut self.engine.llm;
        if edited_llm.active != base_llm.active {
            llm.active = edited_llm.active.clone();
        }
        if edited_llm.prompt != base_llm.prompt {
            llm.prompt = edited_llm.prompt.clone();
        }
        if edited_llm.temperature != base_llm.temperature {
            llm.temperature = edited_llm.temperature;
        }
        if edited_llm.max_tokens != base_llm.max_tokens {
            llm.max_tokens = edited_llm.max_tokens;
        }

        // Подключения сливаем по полям: правка модели в TUI не должна
        // отменять переименование, сделанное другим окном, и наоборот.
        for (id, connection) in &edited_llm.connections {
            if base_llm.connections.get(id) == Some(connection) {
                // В этом окне подключение не меняли — чужие правки важнее.
                continue;
            }
            match llm.connections.get_mut(id) {
                Some(saved) => merge_connection(saved, connection, base_llm.connections.get(id)),
                // Новое подключение добавляем. Если другое окно успело его
                // удалить, осознанная правка здесь возвращает его обратно.
                None => {
                    llm.connections.insert(id.clone(), connection.clone());
                }
            }
        }
        for id in base_llm.connections.keys() {
            if !edited_llm.connections.contains_key(id) {
                llm.connections.remove(id);
            }
        }
        self.engine.llm.normalize();

        if edited.engine.libretranslate.base_url != base.engine.libretranslate.base_url {
            self.engine.libretranslate.base_url = edited.engine.libretranslate.base_url.clone();
        }
        if edited.engine.libretranslate.api_key_env != base.engine.libretranslate.api_key_env {
            self.engine.libretranslate.api_key_env =
                edited.engine.libretranslate.api_key_env.clone();
        }
        if edited.engine.stardict.dirs != base.engine.stardict.dirs {
            self.engine.stardict.dirs = edited.engine.stardict.dirs.clone();
        }

        if edited.desktop.hotkey != base.desktop.hotkey {
            self.desktop.hotkey = edited.desktop.hotkey.clone();
        }
        if edited.desktop.clipboard_hotkey != base.desktop.clipboard_hotkey {
            self.desktop.clipboard_hotkey = edited.desktop.clipboard_hotkey.clone();
        }
        if edited.desktop.ocr_hotkey != base.desktop.ocr_hotkey {
            self.desktop.ocr_hotkey = edited.desktop.ocr_hotkey.clone();
        }
        if edited.desktop.pick_compose_hotkey != base.desktop.pick_compose_hotkey {
            self.desktop.pick_compose_hotkey = edited.desktop.pick_compose_hotkey.clone();
        }
        if edited.desktop.pick_read_hotkey != base.desktop.pick_read_hotkey {
            self.desktop.pick_read_hotkey = edited.desktop.pick_read_hotkey.clone();
        }
        if edited.desktop.tui_hotkey != base.desktop.tui_hotkey {
            self.desktop.tui_hotkey = edited.desktop.tui_hotkey.clone();
        }
        if edited.desktop.auto_insert != base.desktop.auto_insert {
            self.desktop.auto_insert = edited.desktop.auto_insert;
        }
        if edited.desktop.selection_icon != base.desktop.selection_icon {
            self.desktop.selection_icon = edited.desktop.selection_icon;
        }
        if edited.desktop.circle_gesture != base.desktop.circle_gesture {
            self.desktop.circle_gesture = edited.desktop.circle_gesture;
        }
        if edited.desktop.goldendict_path != base.desktop.goldendict_path {
            self.desktop.goldendict_path = edited.desktop.goldendict_path.clone();
        }
        if edited.desktop.ui_lang != base.desktop.ui_lang {
            self.desktop.ui_lang = edited.desktop.ui_lang.clone();
        }
    }

    /// Сериализовать в TOML (без записи на диск).
    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }
}

/// Перенести в сохранённое подключение только поля, изменённые в окне.
///
/// `base` — снимок, с которым окно начинало работу. Поле, не отличающееся от
/// снимка, не трогаем: его могли изменить в другом окне. Если снимка нет
/// (подключение появилось позже), заменяем целиком — угадывать нечего.
fn merge_connection(
    saved: &mut LlmConnection,
    edited: &LlmConnection,
    base: Option<&LlmConnection>,
) {
    let Some(base) = base else {
        *saved = edited.clone();
        return;
    };
    if edited.label != base.label {
        saved.label = edited.label.clone();
    }
    if edited.provider != base.provider {
        saved.provider = edited.provider.clone();
    }
    if edited.base_url != base.base_url {
        saved.base_url = edited.base_url.clone();
    }
    if edited.wire != base.wire {
        saved.wire = edited.wire;
    }
    if edited.model != base.model {
        saved.model = edited.model.clone();
    }
    if edited.auth != base.auth {
        saved.auth = edited.auth;
    }
    if edited.api_key_env != base.api_key_env {
        saved.api_key_env = edited.api_key_env.clone();
    }
    if edited.account != base.account {
        saved.account = edited.account.clone();
    }
}

/// Счётчик для уникальных временных имён в пределах процесса.
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Перенести старую плоскую секцию `[engine.llm]` в одно подключение.
///
/// Новый формат хранит адрес, модель и вид авторизации в
/// `[engine.llm.connections.<id>]`, а стиль остаётся в самой `[engine.llm]`.
/// Миграция идёт только при чтении файла: `Config::default()` уже новый.
fn migrate_legacy_llm(value: &mut toml::Value) {
    let Some(engine) = value.get_mut("engine").and_then(toml::Value::as_table_mut) else {
        return;
    };
    let Some(llm) = engine.get_mut("llm").and_then(toml::Value::as_table_mut) else {
        return;
    };
    // Если ключ уже есть, это новый формат — даже пустая карта подключений
    // означает осознанный выбор пользователя, а не старый конфиг.
    if llm.contains_key("connections") {
        return;
    }

    // Если остались только стиль и температура, подключать было нечего:
    // не создаём фиктивный OpenAI из одних лишь значений по умолчанию.
    let has_legacy_connection = ["provider", "base_url", "model", "api_key_env"]
        .iter()
        .any(|key| llm.contains_key(*key));
    if !has_legacy_connection {
        return;
    }

    let provider = llm
        .get("provider")
        .and_then(toml::Value::as_str)
        .unwrap_or("openai")
        .to_string();
    let preset = provider_preset(&provider);
    let id = connection_id(&provider);

    let mut connection = toml::value::Table::new();
    connection.insert(
        "label".into(),
        toml::Value::String(
            preset
                .map(|preset| preset.label.to_string())
                .unwrap_or_else(|| provider.clone()),
        ),
    );
    connection.insert("provider".into(), toml::Value::String(provider));
    connection.insert(
        "base_url".into(),
        toml::Value::String(
            llm.get("base_url")
                .and_then(toml::Value::as_str)
                .or_else(|| preset.map(|preset| preset.base_url))
                .unwrap_or_default()
                .to_string(),
        ),
    );
    connection.insert("wire".into(), toml::Value::String("chat".into()));
    connection.insert(
        "model".into(),
        toml::Value::String(
            llm.get("model")
                .and_then(toml::Value::as_str)
                .or_else(|| preset.map(|preset| preset.default_model))
                .unwrap_or_default()
                .to_string(),
        ),
    );
    let key_env = llm
        .get("api_key_env")
        .and_then(toml::Value::as_str)
        .or_else(|| preset.map(|preset| preset.api_key_env))
        .unwrap_or_default()
        .to_string();
    connection.insert(
        "auth".into(),
        toml::Value::String(
            if key_env.trim().is_empty() {
                "none"
            } else {
                "api_key"
            }
            .into(),
        ),
    );
    connection.insert("api_key_env".into(), toml::Value::String(key_env));

    let mut connections = toml::value::Table::new();
    connections.insert(id.clone(), toml::Value::Table(connection));
    llm.insert("connections".into(), toml::Value::Table(connections));
    llm.insert("active".into(), toml::Value::String(id));

    // Старые ключи больше не должны попадать в файл при следующем сохранении.
    for legacy in ["provider", "base_url", "model", "api_key_env"] {
        llm.remove(legacy);
    }
}

/// Безопасный идентификатор подключения из имени пресета.
fn connection_id(provider: &str) -> String {
    let cleaned: String = provider
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "default".into()
    } else {
        trimmed.to_string()
    }
}

/// Путь, в который реально пишем: символическую ссылку не заменяем.
fn write_target(path: &Path) -> Result<PathBuf> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Ok(std::fs::canonicalize(path)?),
        _ => Ok(path.to_path_buf()),
    }
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let target = write_target(path)?;
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;

    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.toml");
    let temp = dir.join(format!(
        ".{name}.tmp.{}.{}",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));

    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, &target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_with(preset_id: &str) -> Config {
        let mut config = Config::default();
        let preset = provider_preset(preset_id).expect("пресет существует");
        config
            .engine
            .llm
            .connections
            .insert(preset.id.to_string(), LlmConnection::from_preset(preset));
        config.engine.llm.active = preset.id.to_string();
        config
    }

    #[test]
    fn defaults_are_sane_and_do_not_invent_a_connection() {
        let cfg = Config::default();
        assert_eq!(cfg.general.native_lang, "ru");
        assert_eq!(cfg.general.compose_lang, "en");
        assert_eq!(cfg.general.read_lang, "ru");
        assert_eq!(cfg.engine.default, "mozhi");
        assert!(cfg.engine.llm.connections.is_empty());
        assert!(cfg.engine.llm.active_connection().is_none());
        let enabled: Vec<&str> = cfg
            .general
            .enabled_languages
            .iter()
            .map(String::as_str)
            .collect();
        assert_eq!(
            enabled,
            [
                "en", "de", "it", "fr", "pl", "pt", "es", "uk", "ru", "ko", "vi"
            ]
        );
        assert!(cfg.general.language_enabled("ru"));
        assert!(!cfg.general.language_enabled("ja"));
    }

    #[test]
    fn old_config_without_language_list_gets_defaults() {
        let config: Config = toml::from_str("[general]\nnative_lang = \"ru\"\n").unwrap();
        assert!(config.general.language_enabled("en"));
        assert!(config.general.language_enabled("vi"));
        assert!(!config.general.language_enabled("ja"));
    }

    #[test]
    fn toml_roundtrip() {
        let cfg = Config::default();
        let text = cfg.to_toml().unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.general.native_lang, cfg.general.native_lang);
        assert_eq!(back.engine.order, cfg.engine.order);
        assert_eq!(back.engine.llm, cfg.engine.llm);
    }

    #[test]
    fn legacy_flat_llm_section_becomes_one_connection() {
        let dir = std::env::temp_dir().join(format!("puptr-config-legacy-{}", std::process::id()));
        let path = dir.join("config.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"
[engine.llm]
provider = "ollama"
base_url = "http://localhost:11434/v1"
model = "qwen2.5"
api_key_env = "OLLAMA_API_KEY"
prompt = "Сухой деловой стиль."
temperature = 0.4
max_tokens = 512
"#,
        )
        .unwrap();

        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg.engine.llm.active, "ollama");
        let connection = cfg.engine.llm.active_connection().unwrap();
        assert_eq!(connection.provider, "ollama");
        assert_eq!(connection.base_url, "http://localhost:11434/v1");
        assert_eq!(connection.model, "qwen2.5");
        assert_eq!(connection.api_key_env, "OLLAMA_API_KEY");
        assert_eq!(connection.auth, AuthMethod::ApiKey);
        // Стиль остаётся общим для всех подключений.
        assert_eq!(cfg.engine.llm.prompt, "Сухой деловой стиль.");
        assert_eq!(cfg.engine.llm.temperature, 0.4);
        assert_eq!(cfg.engine.llm.max_tokens, 512);

        // Повторное чтение уже нового формата не должно ничего менять.
        let text = cfg.to_toml().unwrap();
        assert!(text.contains("[engine.llm.connections.ollama]"), "{text}");
        let back = Config::load_from(&path).unwrap();
        assert_eq!(back, cfg);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn legacy_empty_key_name_becomes_no_auth() {
        let mut value: toml::Value = toml::from_str(
            "[engine.llm]\nprovider = \"custom\"\nbase_url = \"http://10.0.0.2:8080/v1\"\nmodel = \"local\"\napi_key_env = \"\"\n",
        )
        .unwrap();
        migrate_legacy_llm(&mut value);
        let config: Config = value.try_into().unwrap();
        let connection = config.engine.llm.active_connection().unwrap();
        assert_eq!(connection.auth, AuthMethod::None);
        assert_eq!(connection.provider, "custom");
    }

    #[test]
    fn new_format_with_empty_connections_is_not_migrated() {
        let mut value: toml::Value =
            toml::from_str("[engine.llm]\nactive = \"\"\nconnections = {}\n").unwrap();
        migrate_legacy_llm(&mut value);
        let config: Config = value.try_into().unwrap();
        assert!(config.engine.llm.connections.is_empty());
        assert!(config.engine.llm.active_connection().is_none());
    }

    #[test]
    fn new_format_reads_auth_wire_and_uses_active_not_first_alphabetical() {
        let config: Config = toml::from_str(
            r#"
[engine.llm]
active = "work"

[engine.llm.connections.alpha]
provider = "openai"
model = "first"

[engine.llm.connections.work]
provider = "custom"
base_url = "https://example.test/v1"
model = "second"
auth = "oauth"
wire = "responses"
"#,
        )
        .unwrap();

        let connection = config.engine.llm.active_connection().unwrap();
        assert_eq!(connection.model, "second");
        assert_eq!(connection.auth, AuthMethod::OAuth);
        assert_eq!(connection.wire, Wire::Responses);
    }

    #[test]
    fn chatgpt_preset_uses_oauth_and_responses_without_temperature() {
        let chatgpt = LlmConnection::from_preset(provider_preset("chatgpt").unwrap());
        assert_eq!(chatgpt.auth, AuthMethod::OAuth);
        assert_eq!(chatgpt.wire, Wire::Responses);
        assert_eq!(chatgpt.model, "");
        assert!(chatgpt.capabilities().oauth);
        assert!(!chatgpt.capabilities().temperature);
        assert!(!chatgpt.capabilities().max_tokens);
    }

    #[test]
    fn popular_openai_compatible_presets_have_endpoints_and_keys() {
        for (id, base_url, key) in [
            (
                "openrouter",
                "https://openrouter.ai/api/v1",
                "OPENROUTER_API_KEY",
            ),
            ("groq", "https://api.groq.com/openai/v1", "GROQ_API_KEY"),
            ("mistral", "https://api.mistral.ai/v1", "MISTRAL_API_KEY"),
            (
                "deepseek",
                "https://api.deepseek.com/v1",
                "DEEPSEEK_API_KEY",
            ),
            ("xai", "https://api.x.ai/v1", "XAI_API_KEY"),
            (
                "gemini",
                "https://generativelanguage.googleapis.com/v1beta/openai",
                "GEMINI_API_KEY",
            ),
        ] {
            let preset = provider_preset(id).unwrap_or_else(|| panic!("{id} отсутствует"));
            assert_eq!(preset.base_url, base_url);
            assert_eq!(preset.api_key_env, key);
            assert_eq!(preset.wire, Wire::Chat);
            assert!(preset.capabilities.model_discovery);
        }
    }

    #[test]
    fn provider_capabilities_describe_real_support() {
        let openai = LlmConnection::from_preset(provider_preset("openai").unwrap());
        assert!(openai.capabilities().oauth);
        assert!(openai.capabilities().model_discovery);

        let opencode = LlmConnection::from_preset(provider_preset("opencode").unwrap());
        assert!(!opencode.capabilities().oauth);

        let opencode_go = LlmConnection::from_preset(provider_preset("opencode-go").unwrap());
        assert_eq!(opencode_go.base_url, "https://opencode.ai/zen/go/v1");
        assert_eq!(opencode_go.api_key_env, "OPENCODE_API_KEY");
        assert!(!opencode_go.capabilities().oauth);

        let mut custom = LlmConnection::from_preset(provider_preset("custom").unwrap());
        assert!(!custom.capabilities().responses);
        custom.wire = Wire::Responses;
        assert!(custom.capabilities().responses);
    }

    #[test]
    fn renaming_an_auto_connection_keeps_settings_and_active() {
        let mut config = config_with("openai").engine.llm;
        config.active_connection_mut().unwrap().model = "custom-choice".into();

        assert!(config.rename_connection("openai", "work"));
        assert_eq!(config.active, "work");
        assert!(!config.connections.contains_key("openai"));
        assert_eq!(config.active_connection().unwrap().model, "custom-choice");

        // Занятое имя не перезаписываем.
        let mut second = LlmConnection::from_preset(provider_preset("ollama").unwrap());
        second.model = "llama3".into();
        config.connections.insert("ollama".into(), second);
        assert!(!config.rename_connection("work", "ollama"));
        assert_eq!(config.connections["ollama"].model, "llama3");
        assert_eq!(config.connections["work"].model, "custom-choice");
    }

    #[test]
    fn legacy_insert_modes_are_ignored_and_not_saved_again() {
        // Serde пропускает удалённое поле, поэтому старый конфиг не мешает
        // запуску и не может включить удалённый путь посимвольного ввода.
        for mode in ["type", "paste"] {
            let config: Config = toml::from_str(&format!(
                "[general]\ninsert_mode = \"{mode}\"\ncompose_lang = \"de\"\n"
            ))
            .unwrap();
            assert_eq!(config.general.compose_lang, "de");
            assert!(!config.to_toml().unwrap().contains("insert_mode"));
        }
    }

    #[test]
    fn missing_file_yields_defaults() {
        let cfg = Config::load_from(Path::new("/nonexistent/puptr/config.toml")).unwrap();
        assert_eq!(cfg.general.native_lang, "ru");
    }

    #[test]
    fn save_and_load_from_disk_leaves_no_temporary_files() {
        let dir = std::env::temp_dir().join(format!("puptr-config-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        let mut cfg = Config::default();
        cfg.general.compose_lang = "de".into();
        cfg.save_to(&path).unwrap();

        let back = Config::load_from(&path).unwrap();
        assert_eq!(back.general.compose_lang, "de");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .filter(|name| name.to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn merged_save_keeps_concurrent_changes_from_another_window() {
        let dir = std::env::temp_dir().join(format!("puptr-config-merge-{}", std::process::id()));
        let path = dir.join("config.toml");
        let base = Config::default();

        // Другой процесс уже поменял язык чтения.
        let mut on_disk = base.clone();
        on_disk.general.read_lang = "de".into();
        on_disk.save_to(&path).unwrap();

        // Наш снимок меняет только подсказки.
        let mut edited = base.clone();
        edited.general.hints = false;
        edited.save_merged_to(&base, &path).unwrap();

        let back = Config::load_from(&path).unwrap();
        assert_eq!(back.general.read_lang, "de", "чужое изменение потеряно");
        assert!(!back.general.hints, "своё изменение не сохранено");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn merged_save_keeps_concurrent_connection_added_elsewhere() {
        let dir = std::env::temp_dir().join(format!("puptr-config-conn-{}", std::process::id()));
        let path = dir.join("config.toml");
        let base = config_with("openai");

        let mut extra = LlmConnection::from_preset(provider_preset("ollama").unwrap());
        extra.model = "llama3".into();
        let mut on_disk = base.clone();
        on_disk
            .engine
            .llm
            .connections
            .insert("ollama".into(), extra.clone());
        on_disk.save_to(&path).unwrap();

        let mut edited = base.clone();
        edited.engine.llm.active_connection_mut().unwrap().model = "new-model".into();
        edited.save_merged_to(&base, &path).unwrap();

        let back = Config::load_from(&path).unwrap();
        assert_eq!(
            back.engine.llm.connections.get("ollama"),
            Some(&extra),
            "подключение из другого окна потеряно"
        );
        assert_eq!(
            back.engine.llm.active_connection().unwrap().model,
            "new-model"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn merged_save_keeps_independent_fields_of_the_same_connection() {
        let dir = std::env::temp_dir().join(format!("puptr-config-fields-{}", std::process::id()));
        let path = dir.join("config.toml");
        let base = config_with("openai");
        base.save_to(&path).unwrap();

        // Другое окно переименовало подключение.
        let mut on_disk = base.clone();
        on_disk.engine.llm.active_connection_mut().unwrap().label = "Рабочий ключ".into();
        on_disk.save_to(&path).unwrap();

        // Наш снимок меняет только модель и не должен отменить чужое имя.
        let mut edited = base.clone();
        edited.engine.llm.active_connection_mut().unwrap().model = "new-model".into();
        edited.save_merged_to(&base, &path).unwrap();

        let back = Config::load_from(&path).unwrap();
        let connection = back.engine.llm.active_connection().unwrap();
        assert_eq!(connection.model, "new-model", "своя модель не сохранена");
        assert_eq!(
            connection.label, "Рабочий ключ",
            "чужая правка другого поля потеряна"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn save_through_symlink_keeps_the_link_for_dotfiles() {
        use std::os::unix::fs::symlink;

        let dir = std::env::temp_dir().join(format!("puptr-config-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("dotfiles-config.toml");
        let link = dir.join("config.toml");
        Config::default().save_to(&target).unwrap();
        symlink(&target, &link).unwrap();

        let mut cfg = Config::default();
        cfg.general.hints = false;
        cfg.save_to(&link).unwrap();

        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "ссылка заменена обычным файлом"
        );
        assert!(!Config::load_from(&target).unwrap().general.hints);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn merged_save_refuses_to_overwrite_a_broken_file() {
        let dir = std::env::temp_dir().join(format!("puptr-config-broken-{}", std::process::id()));
        let path = dir.join("config.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "это не toml [").unwrap();

        let base = Config::default();
        let mut edited = base.clone();
        edited.general.hints = false;
        assert!(edited.save_merged_to(&base, &path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "это не toml [");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn desktop_hotkeys_omit_defaults_and_merge_independently() {
        let default_toml = Config::default().to_toml().unwrap();
        assert!(!default_toml.contains("[desktop]"), "{default_toml}");

        let dir = std::env::temp_dir().join(format!("puptr-config-desktop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        let base = Config::default();
        base.save_to(&path).unwrap();

        let mut win_a = base.clone();
        let mut win_b = base.clone();
        win_a.desktop.hotkey = "Ctrl+Alt+F9".into();
        win_a.desktop.pick_compose_hotkey = "Ctrl+Alt+F10".into();
        win_b.general.read_lang = "de".into();
        win_b.desktop.tui_hotkey = "Ctrl+Alt+F11".into();

        win_b.save_merged_to(&base, &path).unwrap();
        win_a.save_merged_to(&base, &path).unwrap();

        let saved = Config::load_from(&path).unwrap();
        assert_eq!(saved.desktop.hotkey, "Ctrl+Alt+F9");
        assert_eq!(saved.desktop.pick_compose_hotkey, "Ctrl+Alt+F10");
        assert_eq!(saved.desktop.tui_hotkey, "Ctrl+Alt+F11");
        assert_eq!(saved.desktop.pick_read_hotkey, "Ctrl+Alt+Y");
        assert_eq!(saved.desktop.clipboard_hotkey, "Ctrl+Alt+C");
        assert_eq!(saved.general.read_lang, "de");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
