//! Описание полей настроек, разделов и стилей перевода для TUI.

use puptr_core::config::{self, Config, LlmConnection};

use crate::Ui;

/// Вкладка экрана настроек.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    Settings,
    Llm,
    Hotkeys,
}

/// Как поле редактируется.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Свободный текст.
    Text,
    /// Текст, который не показываем (ключ API).
    Secret,
    /// Да/нет или два-три значения.
    Toggle,
    /// Выбор из готового списка.
    Choice,
    /// Действие: Enter запускает его, значения у поля нет.
    Action,
    /// Только показать, редактировать нечего.
    Info,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    NativeLang,
    ComposeLang,
    ReadLang,
    Hints,
    Languages,
    Theme,
    EngineDefault,
    EngineFallback,
    LlmActive,
    LlmAdd,
    LlmDelete,
    LlmStatus,
    LlmModel,
    LlmRefresh,
    LlmStyle,
    LlmProvider,
    LlmBaseUrl,
    LlmApiKeyEnv,
    LlmApiKey,
    LlmPrompt,
    LlmTemperature,
    LlmMaxTokens,
    LlmAdvanced,
}

pub(crate) const FIELDS: &[Field] = &[
    Field::NativeLang,
    Field::ComposeLang,
    Field::ReadLang,
    Field::Hints,
    Field::Languages,
    Field::Theme,
    Field::EngineDefault,
    Field::EngineFallback,
];

/// Поля вкладки «Нейросеть», которые видны обычному пользователю.
pub(crate) const LLM_BASE_FIELDS: &[Field] = &[
    Field::LlmActive,
    Field::LlmAdd,
    Field::LlmDelete,
    Field::LlmStatus,
    Field::LlmModel,
    Field::LlmRefresh,
    Field::LlmStyle,
    Field::LlmPrompt,
    Field::LlmTemperature,
    Field::LlmMaxTokens,
    Field::LlmAdvanced,
];

/// Технические поля: показываются только по запросу или для своего сервера.
pub(crate) const LLM_ADVANCED_FIELDS: &[Field] = &[
    Field::LlmProvider,
    Field::LlmBaseUrl,
    Field::LlmApiKeyEnv,
    Field::LlmApiKey,
];

/// Готовые стили перевода: (id, подпись, инструкция).
pub(crate) const STYLES: &[(&str, &str, &str)] = &[
    (
        "exact",
        "Точный",
        "Переведи точно и близко к оригиналу, не добавляя деталей и не смягчая формулировки.",
    ),
    (
        "natural",
        "Естественный",
        "Переведи текст естественно, сохраняя смысл, тон и форматирование.",
    ),
    (
        "work",
        "Рабочая переписка",
        "Переведи в деловом стиле, уместном для рабочей переписки: ясно, нейтрально и без канцелярита.",
    ),
    (
        "casual",
        "Неформальный",
        "Переведи разговорно и живо, как в неформальной переписке, сохраняя смысл и тон.",
    ),
    ("custom", "Свой", ""),
];

/// Служебные значения списка моделей — не попадают в конфиг.
pub(crate) const MODEL_MANUAL: &str = "\u{0}manual";
pub(crate) const MODEL_REFRESH: &str = "\u{0}refresh";
pub(crate) const MODEL_DEFAULT: &str = "\u{0}default";

/// Активное подключение LLM.
pub(crate) fn connection(cfg: &Config) -> Option<&LlmConnection> {
    cfg.engine.llm.active_connection()
}

/// Активное подключение для правки.
pub(crate) fn connection_mut(cfg: &mut Config) -> Result<&mut LlmConnection, String> {
    cfg.engine
        .llm
        .active_connection_mut()
        .ok_or_else(|| "нет активного подключения LLM: проверьте [engine.llm] в конфиге".into())
}

/// Свободный идентификатор подключения.
pub(crate) fn unique_connection_id(cfg: &Config, base: &str) -> String {
    let base = if base.trim().is_empty() {
        "connection"
    } else {
        base.trim()
    };
    let mut number = 1;
    loop {
        let id = if number == 1 {
            base.to_string()
        } else {
            format!("{base}-{number}")
        };
        if !cfg.engine.llm.connections.contains_key(&id) {
            return id;
        }
        number += 1;
    }
}

/// Свободная подпись подключения.
pub(crate) fn unique_label(cfg: &Config, base: &str) -> String {
    let base = base.trim();
    let mut number = 1;
    loop {
        let label = if number == 1 {
            base.to_string()
        } else {
            format!("{base} {number}")
        };
        if !cfg
            .engine
            .llm
            .connections
            .values()
            .any(|connection| connection.label == label)
        {
            return label;
        }
        number += 1;
    }
}

/// Свободное имя ключа в системном хранилище.
pub(crate) fn unique_key_env(cfg: &Config, base: &str) -> String {
    let base = base.trim();
    if base.is_empty() {
        return String::new();
    }
    let mut number = 1;
    loop {
        let name = if number == 1 {
            base.to_string()
        } else {
            format!("{base}_{number}")
        };
        if !cfg
            .engine
            .llm
            .connections
            .values()
            .any(|connection| connection.api_key_env == name)
        {
            return name;
        }
        number += 1;
    }
}

impl Field {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Field::NativeLang => "Родной язык",
            Field::ComposeLang => "Переводить родной на",
            Field::ReadLang => "Чужой текст переводить на",
            Field::Hints => "Подсказки в облачке",
            Field::Languages => "Языки",
            Field::Theme => "Тема облачка",
            Field::EngineDefault => "Основной движок",
            Field::EngineFallback => "Если не ответил",
            Field::LlmActive => "Активное подключение",
            Field::LlmAdd => "Добавить подключение",
            Field::LlmDelete => "Удалить подключение",
            Field::LlmStatus => "Состояние",
            Field::LlmModel => "Модель",
            Field::LlmRefresh => "Обновить список моделей",
            Field::LlmStyle => "Стиль перевода",
            Field::LlmProvider => "Сервис",
            Field::LlmBaseUrl => "Адрес API",
            Field::LlmApiKeyEnv => "Имя ключа в системе",
            Field::LlmApiKey => "Ключ API",
            Field::LlmPrompt => "Инструкция",
            Field::LlmTemperature => "Температура",
            Field::LlmMaxTokens => "Лимит ответа, токенов",
            Field::LlmAdvanced => "Технические поля",
        }
    }

    /// Пояснение внизу экрана — что это и зачем.
    pub(crate) fn help(self) -> &'static str {
        match self {
            Field::NativeLang => {
                "Язык, на котором вы пишете. По нему облачко понимает направление перевода."
            }
            Field::ComposeLang => {
                "На этот язык переводится ваш родной текст — и вставляется прямо в строку."
            }
            Field::ReadLang => "На этот язык переводится чужой текст — и показывается облачком.",
            Field::Hints => "Показывать в облачке строку подсказки про горячие клавиши.",
            Field::Languages => {
                "Включённые языки видны в списках и участвуют в определении. \
                 Модели встроены в сборку; родной язык отключить нельзя."
            }
            Field::Theme => {
                "Оформление облачка: встроенные темы и ваши из ~/.config/puptranslate/themes."
            }
            Field::EngineDefault => {
                "Чем переводим по умолчанию. В списке только реально подключённые движки."
            }
            Field::EngineFallback => "Попробовать второй движок, если основной не ответил.",
            Field::LlmActive => {
                "Какое подключение использует перевод. Enter — переключить, не теряя настройки."
            }
            Field::LlmAdd => {
                "Мастер: сервис → вход → модель. Ключ сохраняется в системный сейф, не в файл."
            }
            Field::LlmDelete => "Удалить активное подключение. Последнее удалить нельзя.",
            Field::LlmStatus => {
                "Кратко: авторизация и каталог моделей. Ключ проверяется только при запросе."
            }
            Field::LlmModel => {
                "Модель, которая переводит. Список приходит от провайдера; можно ввести вручную."
            }
            Field::LlmRefresh => "Запросить у провайдера актуальный список моделей.",
            Field::LlmStyle => {
                "Готовые варианты подачи. «Свой» оставляет вашу инструкцию без изменений."
            }
            Field::LlmProvider => "Пресет сервиса: адрес, модель и имя ключа подставятся сами.",
            Field::LlmBaseUrl => "Адрес OpenAI-совместимого API, без /chat/completions в конце.",
            Field::LlmApiKeyEnv => {
                "Имя, под которым ключ лежит в системном хранилище. Задаётся пресетом."
            }
            Field::LlmApiKey => {
                "Ключ сохраняется в системном хранилище секретов (gnome-keyring), не в файле."
            }
            Field::LlmPrompt => "Инструкция модели: тон, стиль, подача. Влияет на каждый перевод.",
            Field::LlmTemperature => {
                "Вариативность формулировок: 0.0 — минимум вариантов, 0.2–0.5 — обычный \
                 живой перевод, выше 0.8 — больше вольностей. Точность задаёт инструкция, \
                 а не температура."
            }
            Field::LlmMaxTokens => {
                "Сколько токенов может занять ответ. Обрезанный ответ не вставляется."
            }
            Field::LlmAdvanced => {
                "Адрес сервера, протокол и источник ключа. Обычно менять не нужно."
            }
        }
    }

    pub(crate) fn kind(self) -> Kind {
        match self {
            Field::Hints => Kind::Toggle,
            Field::LlmAdd
            | Field::LlmDelete
            | Field::LlmRefresh
            | Field::LlmAdvanced
            | Field::Languages => Kind::Action,
            Field::LlmStatus => Kind::Info,
            Field::NativeLang
            | Field::ComposeLang
            | Field::ReadLang
            | Field::Theme
            | Field::EngineDefault
            | Field::EngineFallback
            | Field::LlmActive
            | Field::LlmModel
            | Field::LlmStyle
            | Field::LlmProvider => Kind::Choice,
            Field::LlmApiKey => Kind::Secret,
            _ => Kind::Text,
        }
    }

    pub(crate) fn section(self) -> &'static str {
        match self {
            Field::NativeLang
            | Field::ComposeLang
            | Field::ReadLang
            | Field::Hints
            | Field::Languages => "Общее",
            Field::Theme => "Оформление",
            Field::EngineDefault | Field::EngineFallback => "Движки",
            Field::LlmActive | Field::LlmAdd | Field::LlmDelete | Field::LlmStatus => "Подключение",
            Field::LlmModel | Field::LlmRefresh => "Модель",
            Field::LlmStyle | Field::LlmPrompt | Field::LlmTemperature | Field::LlmMaxTokens => {
                "Стиль перевода"
            }
            Field::LlmProvider
            | Field::LlmBaseUrl
            | Field::LlmApiKeyEnv
            | Field::LlmApiKey
            | Field::LlmAdvanced => "Дополнительно",
        }
    }

    /// Внутреннее значение поля — для поиска текущего пункта в списке.
    /// Нельзя сравнивать отображаемую подпись («en — English») с кодом `en`.
    pub(crate) fn raw_value(self, cfg: &Config) -> String {
        match self {
            Field::NativeLang => cfg.general.native_lang.clone(),
            Field::ComposeLang => cfg.general.compose_lang.clone(),
            Field::ReadLang => cfg.general.read_lang.clone(),
            Field::Theme => cfg.general.theme.clone(),
            Field::EngineDefault => cfg.engine.default.clone(),
            Field::EngineFallback => cfg.engine.order.get(1).cloned().unwrap_or_default(),
            Field::LlmActive => cfg.engine.llm.active.clone(),
            Field::LlmModel => connection(cfg)
                .map(|item| item.model.clone())
                .unwrap_or_default(),
            Field::LlmProvider => connection(cfg)
                .map(|item| item.provider.clone())
                .unwrap_or_default(),
            Field::LlmStyle => style_id(&cfg.engine.llm.prompt).to_string(),
            _ => String::new(),
        }
    }

    /// Текущее значение для показа в списке полей.
    pub(crate) fn value(self, cfg: &Config) -> String {
        match self {
            Field::NativeLang => lang_label(&cfg.general.native_lang),
            Field::ComposeLang => lang_label(&cfg.general.compose_lang),
            Field::ReadLang => lang_label(&cfg.general.read_lang),
            Field::Hints => yes_no(cfg.general.hints),
            Field::Languages => format!(
                "{} из {}",
                cfg.general.enabled_languages.len(),
                puptr_core::lang::languages().count()
            ),
            Field::Theme => cfg.general.theme.clone(),
            Field::EngineDefault => engine_label(&cfg.engine.default),
            Field::EngineFallback => cfg
                .engine
                .order
                .get(1)
                .map(|id| engine_label(id))
                .unwrap_or_else(|| "нет".into()),
            Field::LlmActive => connection(cfg)
                .map(|item| {
                    if item.model.trim().is_empty() {
                        item.label.clone()
                    } else {
                        format!("{} — {}", item.label, item.model)
                    }
                })
                .unwrap_or_else(|| "нет подключения".into()),
            Field::LlmAdd => "＋ добавить новое".into(),
            Field::LlmDelete => {
                if connection(cfg).is_some() {
                    "удалить активное".into()
                } else {
                    "нет подключения".into()
                }
            }
            Field::LlmStatus => "—".into(),
            Field::LlmModel => connection(cfg)
                .map(|item| item.model.clone())
                .filter(|model| !model.trim().is_empty())
                .unwrap_or_else(|| "не выбрана".into()),
            Field::LlmRefresh => "запросить у провайдера".into(),
            Field::LlmStyle => style_label(style_id(&cfg.engine.llm.prompt)).to_string(),
            Field::LlmProvider => connection(cfg)
                .map(|item| {
                    config::provider_preset(&item.provider)
                        .map(|preset| preset.label)
                        .unwrap_or(item.provider.as_str())
                        .to_string()
                })
                .unwrap_or_else(|| "не настроено".into()),
            Field::LlmBaseUrl => connection(cfg)
                .map(|item| item.base_url.clone())
                .unwrap_or_default(),
            Field::LlmApiKeyEnv => connection(cfg)
                .map(|item| item.api_key_env.clone())
                .unwrap_or_default(),
            // Не обращаемся к keyring при каждой отрисовке: сейф может
            // заблокироваться и подвесить интерфейс. Статус показывает
            // сообщение после сохранения, проверить можно `puptr key status`.
            Field::LlmApiKey => {
                let name = connection(cfg)
                    .map(|item| item.api_key_env.trim())
                    .unwrap_or("");
                if name.is_empty() {
                    "не требуется".into()
                } else {
                    format!("задать или заменить ({name})")
                }
            }
            Field::LlmPrompt => cfg.engine.llm.prompt.clone(),
            Field::LlmTemperature => format!("{:.2}", cfg.engine.llm.temperature),
            Field::LlmMaxTokens => cfg.engine.llm.max_tokens.to_string(),
            Field::LlmAdvanced => "—".into(),
        }
    }

    /// Варианты для полей-списков: (значение, как показать).
    pub(crate) fn options(self, cfg: &Config, ui: &Ui) -> Vec<(String, String)> {
        match self {
            Field::NativeLang | Field::ComposeLang | Field::ReadLang => languages(cfg),
            Field::Theme => config::available_themes()
                .into_iter()
                .map(|name| (name.clone(), name))
                .collect(),
            Field::EngineDefault => config::ENGINE_IDS
                .iter()
                .map(|id| ((*id).to_string(), engine_label(id)))
                .collect(),
            Field::EngineFallback => {
                let mut list = vec![(String::new(), "нет".to_string())];
                list.extend(
                    config::ENGINE_IDS
                        .iter()
                        .map(|id| ((*id).to_string(), engine_label(id))),
                );
                list
            }
            Field::LlmActive => cfg
                .engine
                .llm
                .connections
                .iter()
                .map(|(id, item)| {
                    let label = if item.model.trim().is_empty() {
                        item.label.clone()
                    } else {
                        format!("{} — {}", item.label, item.model)
                    };
                    (id.clone(), label)
                })
                .collect(),
            Field::LlmProvider => config::PROVIDERS
                .iter()
                .map(|preset| (preset.id.to_string(), preset.label.to_string()))
                .collect(),
            Field::LlmStyle => STYLES
                .iter()
                .map(|(id, label, _)| ((*id).to_string(), (*label).to_string()))
                .collect(),
            _ => {
                let _ = (cfg, ui);
                Vec::new()
            }
        }
    }

    /// Применить выбранное значение.
    pub(crate) fn apply(self, cfg: &mut Config, input: &str) -> Result<(), String> {
        let trimmed = input.trim();
        match self {
            Field::NativeLang => {
                let code = trimmed.to_lowercase();
                if !puptr_core::lang::is_supported_language(&code)
                    || !cfg.general.language_enabled(&code)
                {
                    return Err(format!("язык «{trimmed}» не включён"));
                }
                cfg.general.native_lang = code;
            }
            Field::ComposeLang => {
                let code = trimmed.to_lowercase();
                if !cfg.general.language_enabled(&code) {
                    return Err(format!("язык «{trimmed}» не включён"));
                }
                cfg.general.compose_lang = code;
            }
            Field::ReadLang => {
                let code = trimmed.to_lowercase();
                if !cfg.general.language_enabled(&code) {
                    return Err(format!("язык «{trimmed}» не включён"));
                }
                cfg.general.read_lang = code;
            }
            Field::LlmActive => {
                if !cfg.engine.llm.connections.contains_key(trimmed) {
                    return Err(format!("подключение «{trimmed}» не найдено"));
                }
                cfg.engine.llm.active = trimmed.to_string();
            }
            Field::LlmApiKey => {
                let name = connection(cfg)
                    .map(|item| item.api_key_env.trim().to_string())
                    .unwrap_or_default();
                if name.is_empty() {
                    return Err("сначала выберите провайдера: имя ключа пустое".into());
                }
                puptr_core::secrets::set(&name, trimmed)
                    .map_err(|err| format!("не удалось сохранить ключ: {err}"))?;
            }
            Field::Hints => {} // переключатель
            Field::Theme => cfg.general.theme = trimmed.to_string(),
            Field::EngineDefault => {
                if !config::ENGINE_IDS.contains(&trimmed) {
                    return Err(format!("движок «{trimmed}» не реализован"));
                }
                cfg.engine.default = trimmed.to_string();
                rebuild_order(cfg);
            }
            Field::EngineFallback => {
                if !trimmed.is_empty() && !config::ENGINE_IDS.contains(&trimmed) {
                    return Err(format!("движок «{trimmed}» не реализован"));
                }
                if trimmed == cfg.engine.default {
                    return Err("резервный движок совпадает с основным".into());
                }
                cfg.engine.order = if trimmed.is_empty() {
                    vec![cfg.engine.default.clone()]
                } else {
                    vec![cfg.engine.default.clone(), trimmed.to_string()]
                };
            }
            Field::LlmProvider => {
                let Some(preset) = config::provider_preset(trimmed) else {
                    return Err(format!("неизвестный провайдер «{trimmed}»"));
                };
                cfg.engine.llm.ensure_default_connection();
                let old_id = cfg.engine.llm.active.clone();
                let old_provider = connection(cfg)
                    .map(|item| item.provider.clone())
                    .unwrap_or_default();
                let item = connection_mut(cfg)?;
                item.provider = preset.id.to_string();
                item.label = preset.label.to_string();
                // «Свой адрес» оставляет адрес, модель и ключ как есть:
                // иначе выбранный вручную сервер обнулился бы.
                if preset.id != "custom" {
                    item.apply_preset(preset);
                }
                // У автосозданного подключения id совпадал с пресетом;
                // после смены сервиса даём ему новое осмысленное имя.
                if old_id == old_provider {
                    cfg.engine.llm.rename_connection(&old_id, preset.id);
                }
            }
            Field::LlmBaseUrl => {
                if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
                    return Err("адрес должен начинаться с http:// или https://".into());
                }
                connection_mut(cfg)?.base_url = trimmed.trim_end_matches('/').to_string();
            }
            Field::LlmModel => connection_mut(cfg)?.model = trimmed.to_string(),
            Field::LlmApiKeyEnv => connection_mut(cfg)?.api_key_env = trimmed.to_string(),
            Field::LlmStyle => {
                let Some((_, _, prompt)) = STYLES.iter().find(|(id, ..)| *id == trimmed) else {
                    return Err(format!("неизвестный стиль «{trimmed}»"));
                };
                if !prompt.is_empty() {
                    cfg.engine.llm.prompt = (*prompt).to_string();
                }
            }
            Field::LlmPrompt => cfg.engine.llm.prompt = input.to_string(),
            Field::LlmTemperature => {
                let t: f64 = trimmed
                    .parse()
                    .map_err(|_| format!("«{trimmed}» — не число"))?;
                if !(0.0..=2.0).contains(&t) {
                    return Err("температура должна быть 0.0–2.0".into());
                }
                cfg.engine.llm.temperature = t;
            }
            Field::LlmMaxTokens => {
                let tokens: u32 = trimmed
                    .parse()
                    .map_err(|_| format!("«{trimmed}» — не число"))?;
                if !(16..=100_000).contains(&tokens) {
                    return Err("лимит должен быть 16–100000 токенов".into());
                }
                cfg.engine.llm.max_tokens = tokens;
            }
            // Действия и информационная строка не хранят значение.
            Field::LlmAdd
            | Field::LlmDelete
            | Field::LlmRefresh
            | Field::LlmStatus
            | Field::LlmAdvanced
            | Field::Languages => {}
        }
        Ok(())
    }
}

pub(crate) fn style_id(prompt: &str) -> &'static str {
    let prompt = prompt.trim();
    STYLES
        .iter()
        .find(|(id, _, text)| *id != "custom" && *text == prompt)
        .map(|(id, ..)| *id)
        .unwrap_or("custom")
}

pub(crate) fn style_label(id: &str) -> &'static str {
    STYLES
        .iter()
        .find(|(candidate, ..)| *candidate == id)
        .map(|(_, label, _)| *label)
        .unwrap_or("Свой")
}

pub(crate) fn models_word(count: usize) -> &'static str {
    if count % 10 == 1 && count % 100 != 11 {
        "модель"
    } else if (2..=4).contains(&(count % 10)) && !(12..=14).contains(&(count % 100)) {
        "модели"
    } else {
        "моделей"
    }
}

pub(crate) fn yes_no(value: bool) -> String {
    if value { "вкл" } else { "выкл" }.to_string()
}

/// «ru — Русский» для читаемости.
pub(crate) fn lang_label(code: &str) -> String {
    puptr_core::lang::languages()
        .find(|(candidate, _)| *candidate == code)
        .map(|(candidate, name)| format!("{candidate} — {name}"))
        .unwrap_or_else(|| code.to_string())
}

pub(crate) fn engine_label(id: &str) -> String {
    match id {
        "mozhi" => "mozhi (бесплатно)".to_string(),
        "google" => "google (бесплатно)".to_string(),
        "libretranslate" => "libretranslate (локально)".to_string(),
        "stardict" => "stardict (офлайн-словари)".to_string(),
        "llm" => "llm (нейросеть)".to_string(),
        other => other.to_string(),
    }
}

pub(crate) fn languages(cfg: &Config) -> Vec<(String, String)> {
    puptr_core::lang::enabled_languages(&cfg.general.enabled_languages)
        .map(|(code, name)| (code.to_string(), format!("{code} — {name}")))
        .collect()
}

/// Порядок движков = основной + резервный (если задан).
pub(crate) fn rebuild_order(cfg: &mut Config) {
    let fallback = cfg.engine.order.get(1).cloned();
    cfg.engine.order = match fallback {
        Some(second) if second != cfg.engine.default => {
            vec![cfg.engine.default.clone(), second]
        }
        _ => vec![cfg.engine.default.clone()],
    };
}
