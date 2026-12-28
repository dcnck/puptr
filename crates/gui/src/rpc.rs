//! Логика RPC-обработчиков для Windows 11 GUI-настроек (`puptr-gui`).
//!
//! Все правки конфига сохраняются через `save_merged_to`, чтобы не затирать
//! параллельные изменения из трея или быстрых пикеров языка. Ключи API и токены
//! никогда не отправляются в WebView — наружу уходит только флаг `has_secret`.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Result, bail};
use puptr_core::config::{self, AuthMethod, Config, DesktopSection, LlmConnection, Wire};
use puptr_core::credentials;
use puptr_core::engine::stardict;
use puptr_core::lang;
use puptr_core::langpacks::{self, PackStatus};
use puptr_core::secrets;
use puptr_platform::windows::{
    SingleInstanceGuard, autostart_enabled, build_autostart_command, find_goldendict,
    is_system_light_theme, open_file_in_editor, parse_hotkey, probe_hotkey_available,
    resolve_ui_language, set_autostart, system_ui_language,
};
use puptr_platform::windows_ocr;
use serde::{Deserialize, Serialize};

pub const STYLES: &[(&str, &str, &str)] = &[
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

#[derive(Debug, Serialize)]
pub struct UiState {
    pub version: String,
    pub config_path: String,
    pub langpacks_dir: String,
    pub ocr_languages: Vec<String>,
    pub system_light: bool,
    pub system_ui_lang: String,
    pub resolved_ui_lang: String,
    pub autostart: bool,
    pub desktop_running: bool,
    pub general: GeneralDto,
    pub desktop: DesktopDto,
    pub engine: EngineDto,
    pub offline: OfflineDto,
    pub languages: Vec<LangOption>,
    pub themes: Vec<ThemeOption>,
    pub engines: Vec<EngineOption>,
    pub providers: Vec<ProviderOption>,
    pub styles: Vec<StyleOption>,
    pub hotkeys: Vec<HotkeyItem>,
}

#[derive(Debug, Serialize)]
pub struct GeneralDto {
    pub native_lang: String,
    pub compose_lang: String,
    pub read_lang: String,
    pub theme: String,
    pub hints: bool,
    pub enabled_languages: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct DesktopDto {
    pub hotkey: String,
    pub clipboard_hotkey: String,
    pub ocr_hotkey: String,
    pub pick_compose_hotkey: String,
    pub pick_read_hotkey: String,
    pub tui_hotkey: String,
    pub auto_insert: bool,
    pub selection_icon: bool,
    pub circle_gesture: bool,
    pub ui_lang: String,
}

#[derive(Debug, Serialize)]
pub struct EngineDto {
    pub default: String,
    pub fallback: String,
    pub active_llm: String,
    pub prompt: String,
    pub style_id: String,
    pub temperature: f64,
    pub max_tokens: u32,
    pub connections: Vec<ConnectionDto>,
}

#[derive(Debug, Serialize)]
pub struct ConnectionDto {
    pub id: String,
    pub label: String,
    pub provider: String,
    pub base_url: String,
    pub wire: String,
    pub model: String,
    pub auth: String,
    pub api_key_env: String,
    pub account: String,
    pub has_secret: bool,
    pub supports_temperature: bool,
    pub supports_max_tokens: bool,
    pub supports_model_discovery: bool,
    pub supports_oauth: bool,
}

#[derive(Debug, Serialize)]
pub struct OfflineDto {
    pub libretranslate_url: String,
    pub libretranslate_api_key_env: String,
    pub libretranslate_has_key: bool,
    pub stardict_dirs: String,
    pub stardict_default_dir: String,
    pub stardict_count: usize,
    pub stardict_names: Vec<String>,
    pub goldendict_path: String,
    pub goldendict_detected: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct OfflinePatch {
    pub libretranslate_url: String,
    pub libretranslate_api_key: Option<String>,
    pub stardict_dirs: String,
    pub goldendict_path: String,
}

#[derive(Debug, Serialize)]
pub struct LangOption {
    pub code: String,
    pub name: String,
    pub name_ru: String,
    pub name_en: String,
    pub name_uk: String,
    pub aliases: String,
    pub pack_status: String,
    pub pack_bytes: u64,
    pub pack_removable: bool,
}

#[derive(Debug, Serialize)]
pub struct ThemeOption {
    pub id: String,
    pub label: String,
    pub description: String,
    pub builtin: bool,
}

#[derive(Debug, Serialize)]
pub struct EngineOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Serialize)]
pub struct ProviderOption {
    pub id: String,
    pub label: String,
    pub base_url: String,
    pub default_model: String,
    pub api_key_env: String,
    pub wire: String,
    pub supports_oauth: bool,
    pub supports_temperature: bool,
    pub supports_max_tokens: bool,
}

#[derive(Debug, Serialize)]
pub struct StyleOption {
    pub id: String,
    pub label: String,
    pub prompt: String,
}

#[derive(Debug, Serialize)]
pub struct HotkeyItem {
    pub id: String,
    pub label: String,
    pub description: String,
    pub combo: String,
    pub default_combo: String,
    pub status: String,
    pub status_code: String,
    pub status_kind: String,
    pub required: bool,
}

#[derive(Debug, Deserialize)]
pub struct GeneralBase {
    pub native_lang: String,
    pub compose_lang: String,
    pub read_lang: String,
    pub theme: String,
    pub hints: bool,
    pub enabled_languages: Vec<String>,
    pub auto_insert: bool,
    #[serde(default)]
    pub selection_icon: bool,
    #[serde(default)]
    pub circle_gesture: bool,
    #[serde(default = "default_ui_lang")]
    pub ui_lang: String,
}

#[derive(Debug, Deserialize)]
pub struct GeneralPatch {
    pub native_lang: String,
    pub compose_lang: String,
    pub read_lang: String,
    pub theme: String,
    pub hints: bool,
    pub enabled_languages: Vec<String>,
    pub auto_insert: bool,
    #[serde(default)]
    pub selection_icon: bool,
    #[serde(default)]
    pub circle_gesture: bool,
    #[serde(default = "default_ui_lang")]
    pub ui_lang: String,
    #[serde(default)]
    pub base: Option<GeneralBase>,
}

fn default_ui_lang() -> String {
    "auto".into()
}

#[derive(Debug, Deserialize)]
pub struct EnginePatch {
    pub default: String,
    pub fallback: String,
    pub active_llm: String,
    pub prompt: String,
    pub temperature: f64,
    pub max_tokens: u32,
}

#[derive(Debug, Deserialize)]
pub struct ConnectionUpsert {
    pub id: Option<String>,
    pub label: String,
    pub provider: String,
    pub base_url: String,
    pub wire: String,
    pub model: String,
    pub auth: String,
    pub api_key_env: String,
    /// Новый ключ API; пустая строка означает «не менять сохранённый».
    pub api_key: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ProbeResult {
    pub valid: bool,
    pub formatted: String,
    pub status: String,
    pub kind: String,
}

pub fn build_state() -> Result<UiState> {
    build_state_from(&config::config_path())
}

pub fn build_state_from(path: &Path) -> Result<UiState> {
    let cfg = Config::load_from(path).unwrap_or_default();
    let desktop_running = SingleInstanceGuard::is_already_running();

    let fallback = cfg
        .engine
        .order
        .iter()
        .find(|id| id.as_str() != cfg.engine.default)
        .cloned()
        .unwrap_or_default();

    let style_id = STYLES
        .iter()
        .find(|(id, _, prompt)| *id != "custom" && *prompt == cfg.engine.llm.prompt.trim())
        .map_or("custom", |(id, _, _)| *id)
        .to_string();

    let connections = cfg
        .engine
        .llm
        .connections
        .iter()
        .map(|(id, conn)| connection_to_dto(id, conn))
        .collect();

    let themes = config::available_themes()
        .into_iter()
        .map(|id| {
            let (label, description, builtin) = match id.as_str() {
                "fluent" => (
                    "Системная (авто)",
                    "Автоматически подстраивается под светлую и тёмную тему системы",
                    true,
                ),
                "fluent-dark" => (
                    "Fluent тёмная",
                    "Строгая тёмная панель с мягкой тенью и синим акцентом",
                    true,
                ),
                "fluent-light" => (
                    "Fluent светлая",
                    "Светлая панель в стиле Fluent для светлых приложений",
                    true,
                ),
                "anime" => (
                    "Fantasy",
                    "Фирменная тёмная панель с неоновым контуром и звёздочкой",
                    true,
                ),
                "plain" => ("Минимализм", "Лаконичная тёмная панель без украшений", true),
                _ => ("Пользовательская тема", "Из каталога themes", false),
            };
            ThemeOption {
                id,
                label: label.into(),
                description: description.into(),
                builtin,
            }
        })
        .collect();

    let providers = config::PROVIDERS
        .iter()
        .map(|preset| ProviderOption {
            id: preset.id.into(),
            label: preset.label.into(),
            base_url: preset.base_url.into(),
            default_model: preset.default_model.into(),
            api_key_env: preset.api_key_env.into(),
            wire: wire_str(preset.wire).into(),
            supports_oauth: preset.capabilities.oauth,
            supports_temperature: preset.capabilities.temperature,
            supports_max_tokens: preset.capabilities.max_tokens,
        })
        .collect();

    let styles = STYLES
        .iter()
        .map(|(id, label, prompt)| StyleOption {
            id: (*id).into(),
            label: (*label).into(),
            prompt: (*prompt).into(),
        })
        .collect();

    let hotkeys = build_hotkey_items(&cfg.desktop, desktop_running);
    let system_ui_lang = system_ui_language().to_string();
    let resolved_ui_lang = resolve_ui_language(&cfg.desktop.ui_lang).to_string();
    let dicts = stardict::discover_dictionaries(&cfg.engine.stardict.dirs);
    let lt_key_env = cfg.engine.libretranslate.api_key_env.trim();
    let lt_has_key = !lt_key_env.is_empty()
        && (std::env::var(lt_key_env)
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
            || secrets::has(lt_key_env));
    let goldendict_detected =
        find_goldendict(&cfg.desktop.goldendict_path).map(|p| p.display().to_string());

    let ocr_languages: Vec<String> = windows_ocr::available_ocr_languages()
        .into_iter()
        .map(|l| format!("{} ({})", l.display_name, l.tag))
        .collect();

    Ok(UiState {
        version: env!("CARGO_PKG_VERSION").into(),
        config_path: path.display().to_string(),
        langpacks_dir: langpacks::langpacks_dir().display().to_string(),
        ocr_languages,
        system_light: is_system_light_theme(),
        system_ui_lang,
        resolved_ui_lang,
        autostart: autostart_enabled(),
        desktop_running,
        general: GeneralDto {
            native_lang: cfg.general.native_lang,
            compose_lang: cfg.general.compose_lang,
            read_lang: cfg.general.read_lang,
            theme: cfg.general.theme,
            hints: cfg.general.hints,
            enabled_languages: cfg.general.enabled_languages,
        },
        desktop: DesktopDto {
            hotkey: cfg.desktop.hotkey,
            clipboard_hotkey: cfg.desktop.clipboard_hotkey,
            ocr_hotkey: cfg.desktop.ocr_hotkey,
            pick_compose_hotkey: cfg.desktop.pick_compose_hotkey,
            pick_read_hotkey: cfg.desktop.pick_read_hotkey,
            tui_hotkey: cfg.desktop.tui_hotkey,
            auto_insert: cfg.desktop.auto_insert,
            selection_icon: cfg.desktop.selection_icon,
            circle_gesture: cfg.desktop.circle_gesture,
            ui_lang: cfg.desktop.ui_lang,
        },
        engine: EngineDto {
            default: cfg.engine.default,
            fallback,
            active_llm: cfg.engine.llm.active,
            prompt: cfg.engine.llm.prompt,
            style_id,
            temperature: cfg.engine.llm.temperature,
            max_tokens: cfg.engine.llm.max_tokens,
            connections,
        },
        offline: OfflineDto {
            libretranslate_url: cfg.engine.libretranslate.base_url,
            libretranslate_api_key_env: cfg.engine.libretranslate.api_key_env,
            libretranslate_has_key: lt_has_key,
            stardict_dirs: cfg.engine.stardict.dirs.join("; "),
            stardict_default_dir: stardict::default_dicts_dir().display().to_string(),
            stardict_count: dicts.len(),
            stardict_names: dicts.into_iter().take(6).map(|d| d.name).collect(),
            goldendict_path: cfg.desktop.goldendict_path,
            goldendict_detected,
        },
        languages: lang::language_catalog()
            .iter()
            .map(|info| {
                let st = langpacks::pack_status(info.code);
                let removable = matches!(
                    st,
                    PackStatus::Installed {
                        removable: true,
                        ..
                    }
                );
                LangOption {
                    code: info.code.into(),
                    name: info.native_name.into(),
                    name_ru: info.name_ru.into(),
                    name_en: info.name_en.into(),
                    name_uk: info.name_uk.into(),
                    aliases: info.aliases.into(),
                    pack_status: st.code_str().into(),
                    pack_bytes: st.bytes(),
                    pack_removable: removable,
                }
            })
            .collect(),
        themes,
        engines: vec![
            EngineOption {
                id: "mozhi".into(),
                label: "Mozhi (бесплатно)".into(),
            },
            EngineOption {
                id: "google".into(),
                label: "Google Translate (бесплатно)".into(),
            },
            EngineOption {
                id: "libretranslate".into(),
                label: "LibreTranslate (локальный сервер)".into(),
            },
            EngineOption {
                id: "stardict".into(),
                label: "StarDict (офлайн-словари)".into(),
            },
            EngineOption {
                id: "llm".into(),
                label: "Нейросеть (LLM)".into(),
            },
        ],
        providers,
        styles,
        hotkeys,
    })
}

fn connection_to_dto(id: &str, conn: &LlmConnection) -> ConnectionDto {
    let caps = conn.capabilities();
    let has_secret = match conn.auth {
        AuthMethod::None => true,
        AuthMethod::OAuth => {
            !conn.api_key_env.trim().is_empty() && secrets::has(conn.api_key_env.trim())
        }
        AuthMethod::Environment => {
            !conn.api_key_env.trim().is_empty()
                && std::env::var(conn.api_key_env.trim())
                    .ok()
                    .is_some_and(|v| !v.trim().is_empty())
        }
        AuthMethod::ApiKey => {
            credentials::is_local(&conn.base_url)
                || (!conn.api_key_env.trim().is_empty()
                    && (std::env::var(conn.api_key_env.trim())
                        .ok()
                        .is_some_and(|v| !v.trim().is_empty())
                        || secrets::has(conn.api_key_env.trim())))
        }
    };

    ConnectionDto {
        id: id.into(),
        label: if conn.label.trim().is_empty() {
            id.into()
        } else {
            conn.label.clone()
        },
        provider: conn.provider.clone(),
        base_url: conn.base_url.clone(),
        wire: wire_str(conn.wire).into(),
        model: conn.model.clone(),
        auth: auth_str(conn.auth).into(),
        api_key_env: conn.api_key_env.clone(),
        account: conn.account.clone(),
        has_secret,
        supports_temperature: caps.temperature,
        supports_max_tokens: caps.max_tokens,
        supports_model_discovery: caps.model_discovery,
        supports_oauth: caps.oauth,
    }
}

fn wire_str(wire: Wire) -> &'static str {
    match wire {
        Wire::Chat => "chat",
        Wire::Responses => "responses",
    }
}

fn parse_wire(s: &str) -> Wire {
    match s {
        "responses" => Wire::Responses,
        _ => Wire::Chat,
    }
}

fn auth_str(auth: AuthMethod) -> &'static str {
    match auth {
        AuthMethod::ApiKey => "api_key",
        AuthMethod::Environment => "environment",
        AuthMethod::OAuth => "oauth",
        AuthMethod::None => "none",
    }
}

fn parse_auth(s: &str) -> AuthMethod {
    match s {
        "environment" => AuthMethod::Environment,
        "oauth" => AuthMethod::OAuth,
        "none" => AuthMethod::None,
        _ => AuthMethod::ApiKey,
    }
}

fn desktop_slots(
    desktop: &DesktopSection,
) -> [(
    &'static str,
    &'static str,
    &'static str,
    &str,
    &'static str,
    bool,
); 6] {
    [
        (
            "smart",
            "Перевод выделения",
            "Умный перевод выделенного текста (с автовставкой родного)",
            desktop.hotkey.as_str(),
            "Alt+X",
            true,
        ),
        (
            "clipboard",
            "Перевод буфера обмена",
            "Для терминалов, окон без Ctrl+C и картинок в буфере",
            desktop.clipboard_hotkey.as_str(),
            "Ctrl+Alt+C",
            true,
        ),
        (
            "ocr",
            "Перевод области экрана (OCR)",
            "Выделить прямоугольник на экране и перевести текст с картинки офлайн",
            desktop.ocr_hotkey.as_str(),
            "Ctrl+Alt+Q",
            false,
        ),
        (
            "pick_compose",
            "Язык своего текста",
            "Быстрый выбор языка перевода с родного",
            desktop.pick_compose_hotkey.as_str(),
            "Ctrl+Alt+X",
            false,
        ),
        (
            "pick_read",
            "Язык чужого текста",
            "Быстрый выбор языка перевода чужого текста",
            desktop.pick_read_hotkey.as_str(),
            "Ctrl+Alt+Y",
            false,
        ),
        (
            "tui",
            "Открыть настройки",
            "Вызвать окно настроек из любого приложения",
            desktop.tui_hotkey.as_str(),
            "Ctrl+Alt+T",
            false,
        ),
    ]
}

fn build_hotkey_items(desktop: &DesktopSection, desktop_running: bool) -> Vec<HotkeyItem> {
    let slots = desktop_slots(desktop);
    let parsed: Vec<_> = slots
        .iter()
        .map(|(_, _, _, combo, _, _)| {
            if combo.trim().is_empty() {
                None
            } else {
                parse_hotkey(combo).ok()
            }
        })
        .collect();

    slots
        .iter()
        .enumerate()
        .map(
            |(idx, &(id, label, desc, combo, default_combo, required))| {
                let trimmed = combo.trim();
                let (status, status_code, status_kind) = if trimmed.is_empty() {
                    ("Отключён".into(), "disabled".into(), "muted".into())
                } else if let Some(hk) = &parsed[idx] {
                    let dup = parsed.iter().enumerate().any(|(j, other)| {
                        j != idx
                            && other
                                .as_ref()
                                .is_some_and(|o| o.mods == hk.mods && o.vk == hk.vk)
                    });
                    if dup {
                        (
                            "Конфликт внутри puptr".into(),
                            "duplicate".into(),
                            "error".into(),
                        )
                    } else if desktop_running {
                        ("Активен в puptr".into(), "active".into(), "ok".into())
                    } else if probe_hotkey_available(hk) {
                        ("Свободен".into(), "free".into(), "ok".into())
                    } else {
                        (
                            "Занят другой программой".into(),
                            "busy".into(),
                            "warn".into(),
                        )
                    }
                } else {
                    (
                        "Некорректный формат".into(),
                        "invalid".into(),
                        "error".into(),
                    )
                };

                HotkeyItem {
                    id: id.into(),
                    label: label.into(),
                    description: desc.into(),
                    combo: combo.into(),
                    default_combo: default_combo.into(),
                    status,
                    status_code,
                    status_kind,
                    required,
                }
            },
        )
        .collect()
}

pub fn save_general_to(path: &Path, patch: GeneralPatch) -> Result<()> {
    if patch.native_lang.trim().is_empty()
        || patch.compose_lang.trim().is_empty()
        || patch.read_lang.trim().is_empty()
    {
        bail!("языки перевода не могут быть пустыми");
    }
    let mut enabled: Vec<String> = patch
        .enabled_languages
        .into_iter()
        .filter(|code| lang::languages().any(|(known, _)| known == code))
        .collect();
    for required in [&patch.native_lang, &patch.compose_lang, &patch.read_lang] {
        if !enabled.iter().any(|item| item == required) {
            enabled.push(required.clone());
        }
    }

    let normalized_ui_lang = match patch.ui_lang.trim().to_ascii_lowercase().as_str() {
        "ru" => "ru",
        "en" => "en",
        "uk" | "ua" => "uk",
        _ => "auto",
    };

    let disk = Config::load_from(path)?;
    let mut base = disk.clone();
    if let Some(ui_base) = patch.base {
        let mut base_enabled: Vec<String> = ui_base
            .enabled_languages
            .into_iter()
            .filter(|code| lang::languages().any(|(known, _)| known == code))
            .collect();
        for required in [
            &ui_base.native_lang,
            &ui_base.compose_lang,
            &ui_base.read_lang,
        ] {
            if !base_enabled.iter().any(|item| item == required) {
                base_enabled.push(required.clone());
            }
        }
        let base_ui_lang = match ui_base.ui_lang.trim().to_ascii_lowercase().as_str() {
            "ru" => "ru",
            "en" => "en",
            "uk" | "ua" => "uk",
            _ => "auto",
        };
        base.general.native_lang = ui_base.native_lang;
        base.general.compose_lang = ui_base.compose_lang;
        base.general.read_lang = ui_base.read_lang;
        base.general.theme = ui_base.theme;
        base.general.hints = ui_base.hints;
        base.general.enabled_languages = base_enabled;
        base.desktop.auto_insert = ui_base.auto_insert;
        base.desktop.selection_icon = ui_base.selection_icon;
        base.desktop.circle_gesture = ui_base.circle_gesture;
        base.desktop.ui_lang = base_ui_lang.into();
    }
    let mut edited = base.clone();
    edited.general.native_lang = patch.native_lang;
    edited.general.compose_lang = patch.compose_lang;
    edited.general.read_lang = patch.read_lang;
    edited.general.theme = patch.theme;
    edited.general.hints = patch.hints;
    edited.general.enabled_languages = enabled;
    edited.desktop.auto_insert = patch.auto_insert;
    edited.desktop.selection_icon = patch.selection_icon;
    edited.desktop.circle_gesture = patch.circle_gesture;
    edited.desktop.ui_lang = normalized_ui_lang.into();
    edited.save_merged_to(&base, path)?;
    Ok(())
}

pub fn set_autostart_from_gui(enabled: bool) -> Result<()> {
    let exe = std::env::current_exe()?;
    let puptr_exe = exe
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("puptr.exe");
    let target = if puptr_exe.is_file() { puptr_exe } else { exe };
    let cmd = build_autostart_command(&target, "Alt+X", "Ctrl+Alt+C", false);
    set_autostart(enabled, &cmd)
}

pub fn save_engine_to(path: &Path, patch: EnginePatch) -> Result<()> {
    if !config::ENGINE_IDS.contains(&patch.default.as_str()) {
        bail!("неизвестный движок «{}»", patch.default);
    }
    if !(0.0..=2.0).contains(&patch.temperature) || !patch.temperature.is_finite() {
        bail!("температура должна быть от 0.0 до 2.0");
    }
    if patch.max_tokens < 64 || patch.max_tokens > 32768 {
        bail!("лимит токенов должен быть от 64 до 32768");
    }

    let base = Config::load_from(path)?;
    let mut order = vec![patch.default.clone()];
    if !patch.fallback.is_empty()
        && patch.fallback != patch.default
        && config::ENGINE_IDS.contains(&patch.fallback.as_str())
    {
        order.push(patch.fallback);
    }
    // Сохраняем дополнительные движки (индекс >= 2) из ручного engine.order,
    // чтобы правка инструкции модели или температуры не теряла 3-й и последующие сервисы.
    for extra in base.engine.order.iter().skip(2) {
        if !order.contains(extra) {
            order.push(extra.clone());
        }
    }

    let mut edited = base.clone();
    edited.engine.default = patch.default;
    edited.engine.order = order;
    if !patch.active_llm.is_empty()
        && edited
            .engine
            .llm
            .connections
            .contains_key(&patch.active_llm)
    {
        edited.engine.llm.active = patch.active_llm;
    }
    edited.engine.llm.prompt = patch.prompt;
    edited.engine.llm.temperature = patch.temperature;
    edited.engine.llm.max_tokens = patch.max_tokens;
    edited.save_merged_to(&base, path)?;
    Ok(())
}

pub fn upsert_connection_to(path: &Path, req: ConnectionUpsert) -> Result<String> {
    let base = Config::load_from(path)?;
    let mut edited = base.clone();

    let id = match req.id.filter(|s| !s.trim().is_empty()) {
        Some(existing) => existing,
        None => unique_id(&edited.engine.llm.connections, &req.provider),
    };

    let existing_account = edited
        .engine
        .llm
        .connections
        .get(&id)
        .map(|c| c.account.clone())
        .unwrap_or_default();

    let auth = parse_auth(&req.auth);
    let api_key_env = if req.api_key_env.trim().is_empty() && auth == AuthMethod::ApiKey {
        format!("{}_API_KEY", id.to_ascii_uppercase().replace('-', "_"))
    } else {
        req.api_key_env.trim().to_string()
    };

    if let Some(secret) = req
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if api_key_env.is_empty() {
            bail!("укажите имя ключа для сохранения в системном хранилище");
        }
        secrets::set(&api_key_env, secret)?;
    }

    let conn = LlmConnection {
        label: if req.label.trim().is_empty() {
            id.clone()
        } else {
            req.label.trim().to_string()
        },
        provider: req.provider.trim().to_string(),
        base_url: req.base_url.trim().to_string(),
        wire: parse_wire(&req.wire),
        model: req.model.trim().to_string(),
        auth,
        api_key_env,
        account: existing_account,
    };

    edited.engine.llm.connections.insert(id.clone(), conn);
    edited.engine.llm.active = id.clone();
    edited.save_merged_to(&base, path)?;
    Ok(id)
}

pub fn delete_connection_from(path: &Path, id: &str) -> Result<()> {
    let base = Config::load_from(path)?;
    let mut edited = base.clone();
    let Some(removed) = edited.engine.llm.connections.remove(id) else {
        bail!("подключение «{id}» не найдено");
    };
    if removed.auth == AuthMethod::OAuth && !removed.api_key_env.trim().is_empty() {
        let _ = puptr_core::chatgpt::delete_tokens(removed.api_key_env.trim());
    }
    if edited.engine.llm.active == id {
        edited.engine.llm.active = edited
            .engine
            .llm
            .connections
            .keys()
            .next()
            .cloned()
            .unwrap_or_default();
    }
    edited.save_merged_to(&base, path)?;
    Ok(())
}

pub fn probe_hotkey_for_action(path: &Path, action_id: &str, combo: &str) -> ProbeResult {
    let trimmed = combo.trim();
    if trimmed.is_empty() {
        let required = matches!(action_id, "smart" | "clipboard");
        return ProbeResult {
            valid: !required,
            formatted: String::new(),
            status: if required {
                "Это действие нельзя оставить без хоткея".into()
            } else {
                "Отключён".into()
            },
            kind: if required { "error" } else { "muted" }.into(),
        };
    }
    let parsed = match parse_hotkey(trimmed) {
        Ok(hk) => hk,
        Err(err) => {
            return ProbeResult {
                valid: false,
                formatted: trimmed.into(),
                status: err.to_string(),
                kind: "error".into(),
            };
        }
    };

    let cfg = Config::load_from(path).unwrap_or_default();
    let slots = desktop_slots(&cfg.desktop);
    for (id, label, _, existing, _, _) in slots {
        if id == action_id {
            if let Ok(cur) = parse_hotkey(existing) {
                if cur.mods == parsed.mods && cur.vk == parsed.vk {
                    return ProbeResult {
                        valid: true,
                        formatted: parsed.display,
                        status: "Текущий хоткей этого действия".into(),
                        kind: "ok".into(),
                    };
                }
            }
            continue;
        }
        if let Ok(other) = parse_hotkey(existing) {
            if other.mods == parsed.mods && other.vk == parsed.vk {
                return ProbeResult {
                    valid: false,
                    formatted: parsed.display,
                    status: format!("Уже используется для «{label}»"),
                    kind: "error".into(),
                };
            }
        }
    }

    if !probe_hotkey_available(&parsed) {
        return ProbeResult {
            valid: true,
            formatted: parsed.display,
            status: "Занято другой программой в Windows — может не сработать".into(),
            kind: "warn".into(),
        };
    }

    ProbeResult {
        valid: true,
        formatted: parsed.display,
        status: "Свободно в системе".into(),
        kind: "ok".into(),
    }
}

pub fn save_hotkey_to(path: &Path, action_id: &str, combo: &str) -> Result<String> {
    let trimmed = combo.trim();
    let required = matches!(action_id, "smart" | "clipboard");
    let formatted = if trimmed.is_empty() {
        if required {
            bail!("для этого действия хоткей обязателен");
        }
        String::new()
    } else {
        parse_hotkey(trimmed)?.display
    };

    let base = Config::load_from(path)?;
    let mut edited = base.clone();
    match action_id {
        "smart" => edited.desktop.hotkey = formatted.clone(),
        "clipboard" => edited.desktop.clipboard_hotkey = formatted.clone(),
        "ocr" => edited.desktop.ocr_hotkey = formatted.clone(),
        "pick_compose" => edited.desktop.pick_compose_hotkey = formatted.clone(),
        "pick_read" => edited.desktop.pick_read_hotkey = formatted.clone(),
        "tui" => edited.desktop.tui_hotkey = formatted.clone(),
        _ => bail!("неизвестное действие хоткея: {action_id}"),
    }

    // Проверяем коллизии среди всех 6 слотов.
    let slots = desktop_slots(&edited.desktop);
    let mut seen = Vec::new();
    for (id, label, _, spec, _, _) in slots {
        if spec.trim().is_empty() {
            continue;
        }
        let hk = parse_hotkey(spec)?;
        if let Some((_, other_label, _, _)) = seen
            .iter()
            .find(|(oid, _, mods, vk)| *oid != id && *mods == hk.mods && *vk == hk.vk)
        {
            bail!("сочетание «{}» конфликтует с «{other_label}»", hk.display);
        }
        seen.push((id, label, hk.mods, hk.vk));
    }

    edited.save_merged_to(&base, path)?;
    Ok(formatted)
}

pub fn reset_hotkeys_to(path: &Path) -> Result<()> {
    let base = Config::load_from(path)?;
    let mut edited = base.clone();
    let defaults = DesktopSection::default();
    edited.desktop.hotkey = defaults.hotkey;
    edited.desktop.clipboard_hotkey = defaults.clipboard_hotkey;
    edited.desktop.ocr_hotkey = defaults.ocr_hotkey;
    edited.desktop.pick_compose_hotkey = defaults.pick_compose_hotkey;
    edited.desktop.pick_read_hotkey = defaults.pick_read_hotkey;
    edited.desktop.tui_hotkey = defaults.tui_hotkey;
    edited.save_merged_to(&base, path)?;
    Ok(())
}

pub fn open_config_in_editor() -> Result<()> {
    let path = config::config_path();
    if !path.exists() {
        let _ = Config::default().save_to(&path);
    }
    open_file_in_editor(&path)
}

pub fn save_offline_to(path: &Path, patch: OfflinePatch) -> Result<()> {
    let base = Config::load_from(path)?;
    let mut edited = base.clone();

    let url = patch.libretranslate_url.trim();
    edited.engine.libretranslate.base_url = if url.is_empty() {
        "http://127.0.0.1:5000".into()
    } else {
        url.to_string()
    };
    if let Some(secret) = patch.libretranslate_api_key.as_deref() {
        let trimmed = secret.trim();
        if !trimmed.is_empty() {
            let env_name = if edited.engine.libretranslate.api_key_env.trim().is_empty() {
                "LIBRETRANSLATE_API_KEY".to_string()
            } else {
                edited.engine.libretranslate.api_key_env.trim().to_string()
            };
            secrets::set(&env_name, trimmed)?;
            edited.engine.libretranslate.api_key_env = env_name;
        }
    }

    edited.engine.stardict.dirs = patch
        .stardict_dirs
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    edited.desktop.goldendict_path = patch.goldendict_path.trim().to_string();

    edited.save_merged_to(&base, path)?;
    Ok(())
}

/// Убедиться, что установленный язык включён в `enabled_languages`, и сохранить конфиг,
/// чтобы запущенный `puptr` мгновенно перечитал детектор.
pub fn enable_language_in_config(path: &Path, code: &str) -> Result<()> {
    let lower = code.to_lowercase();
    if !lang::is_supported_language(&lower) {
        bail!("неподдерживаемый язык: {lower}");
    }
    let base = Config::load_from(path).unwrap_or_default();
    let mut next = base.clone();
    if !next.general.enabled_languages.iter().any(|c| c == &lower) {
        next.general.enabled_languages.push(lower);
    }
    // Всегда обновляем конфиг (даже если язык уже был в списке), чтобы mtime
    // файла изменился и фоновый `puptr` подхватил новый `.lp`-пакет без перезапуска.
    next.save_merged_to(&base, path)?;
    Ok(())
}

/// Проверить, можно ли удалить пакет языка (нельзя удалять встроенные и активные в маршруте).
pub fn ensure_pack_removable(path: &Path, code: &str) -> Result<()> {
    let lower = code.to_lowercase();
    if langpacks::is_builtin(&lower) {
        bail!("язык {lower} встроен в программу и не удаляется");
    }
    let cfg = Config::load_from(path).unwrap_or_default();
    if cfg.general.native_lang == lower
        || cfg.general.compose_lang == lower
        || cfg.general.read_lang == lower
    {
        bail!("нельзя удалить язык {lower}, пока он выбран в основных настройках перевода");
    }
    Ok(())
}

/// Убрать удалённый язык из `enabled_languages` и обновить конфиг.
pub fn disable_language_in_config(path: &Path, code: &str) -> Result<()> {
    let lower = code.to_lowercase();
    let base = Config::load_from(path).unwrap_or_default();
    let mut next = base.clone();
    next.general.enabled_languages.retain(|c| c != &lower);
    next.save_merged_to(&base, path)?;
    Ok(())
}

fn unique_id(existing: &BTreeMap<String, LlmConnection>, base: &str) -> String {
    let stem: String = base
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches('-');
    let stem = if stem.is_empty() { "llm" } else { stem };
    if !existing.contains_key(stem) {
        return stem.into();
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{stem}-{n}");
        if !existing.contains_key(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cfg(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("puptr-gui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("config.toml");
        (dir, cfg)
    }

    #[test]
    fn save_general_persists_theme_languages_and_auto_insert() {
        let (dir, cfg) = temp_cfg("general");
        save_general_to(
            &cfg,
            GeneralPatch {
                native_lang: "ru".into(),
                compose_lang: "de".into(),
                read_lang: "ru".into(),
                theme: "fluent-light".into(),
                hints: false,
                enabled_languages: vec!["en".into(), "fr".into()],
                auto_insert: false,
                selection_icon: true,
                circle_gesture: true,
                ui_lang: "uk".into(),
                base: None,
            },
        )
        .unwrap();

        let loaded = Config::load_from(&cfg).unwrap();
        assert_eq!(loaded.general.compose_lang, "de");
        assert_eq!(loaded.general.theme, "fluent-light");
        assert!(!loaded.general.hints);
        assert!(!loaded.desktop.auto_insert);
        assert!(loaded.desktop.selection_icon);
        assert!(loaded.desktop.circle_gesture);
        assert_eq!(loaded.desktop.ui_lang, "uk");
        // Родной и целевой языки гарантированно добавляются в enabled_languages.
        assert!(loaded.general.language_enabled("ru"));
        assert!(loaded.general.language_enabled("de"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_general_with_base_preserves_concurrent_disk_edits() {
        let (dir, cfg) = temp_cfg("stale-base");
        let mut external = Config::default();
        external.general.native_lang = "ru".into();
        external.general.compose_lang = "en".into();
        external.general.read_lang = "fr".into();
        external.desktop.auto_insert = false;
        external.desktop.circle_gesture = true;
        external.save_to(&cfg).unwrap();

        let base_enabled = Config::default().general.enabled_languages;
        save_general_to(
            &cfg,
            GeneralPatch {
                native_lang: "ru".into(),
                compose_lang: "en".into(),
                read_lang: "ru".into(),
                theme: "fluent".into(),
                hints: true,
                enabled_languages: base_enabled.clone(),
                auto_insert: true,
                selection_icon: false,
                circle_gesture: false,
                ui_lang: "auto".into(),
                base: Some(GeneralBase {
                    native_lang: "ru".into(),
                    compose_lang: "en".into(),
                    read_lang: "ru".into(),
                    theme: "fluent".into(),
                    hints: true,
                    enabled_languages: base_enabled,
                    auto_insert: true,
                    selection_icon: false,
                    circle_gesture: true,
                    ui_lang: "auto".into(),
                }),
            },
        )
        .unwrap();

        let loaded = Config::load_from(&cfg).unwrap();
        assert!(
            !loaded.desktop.auto_insert,
            "внешний auto_insert=false должен сохраниться"
        );
        assert_eq!(
            loaded.general.read_lang, "fr",
            "внешний read_lang=fr должен сохраниться"
        );
        assert!(
            !loaded.desktop.circle_gesture,
            "правка из формы должна примениться"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_engine_preserves_third_fallback_engine() {
        let (dir, cfg) = temp_cfg("engine-order");
        let mut initial = Config::default();
        initial.engine.default = "mozhi".into();
        initial.engine.order = vec!["mozhi".into(), "google".into(), "libretranslate".into()];
        initial.save_to(&cfg).unwrap();

        save_engine_to(
            &cfg,
            EnginePatch {
                default: "mozhi".into(),
                fallback: "google".into(),
                active_llm: String::new(),
                prompt: "Translate concisely.".into(),
                temperature: 0.2,
                max_tokens: 1024,
            },
        )
        .unwrap();

        let loaded = Config::load_from(&cfg).unwrap();
        assert_eq!(
            loaded.engine.order,
            vec!["mozhi", "google", "libretranslate"]
        );
        assert_eq!(loaded.engine.llm.prompt, "Translate concisely.");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_offline_persists_libretranslate_stardict_and_goldendict() {
        let (dir, cfg) = temp_cfg("offline");
        save_offline_to(
            &cfg,
            OfflinePatch {
                libretranslate_url: "http://10.0.0.5:5000".into(),
                libretranslate_api_key: None,
                stardict_dirs: r"C:\Dicts\RuEn ; D:\CorpGlossary".into(),
                goldendict_path: r"C:\Program Files\GoldenDict-ng\goldendict.exe".into(),
            },
        )
        .unwrap();

        let loaded = Config::load_from(&cfg).unwrap();
        assert_eq!(
            loaded.engine.libretranslate.base_url,
            "http://10.0.0.5:5000"
        );
        assert_eq!(
            loaded.engine.stardict.dirs,
            vec![r"C:\Dicts\RuEn", r"D:\CorpGlossary"]
        );
        assert_eq!(
            loaded.desktop.goldendict_path,
            r"C:\Program Files\GoldenDict-ng\goldendict.exe"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_hotkey_validates_duplicates_and_optional_disable() {
        let (dir, cfg) = temp_cfg("hotkeys");
        assert!(save_hotkey_to(&cfg, "smart", "Ctrl+Alt+C").is_err());
        assert!(save_hotkey_to(&cfg, "smart", "").is_err());
        assert_eq!(
            save_hotkey_to(&cfg, "smart", "Ctrl+Alt+F9").unwrap(),
            "Ctrl+Alt+F9"
        );
        assert_eq!(save_hotkey_to(&cfg, "pick_read", "").unwrap(), "");

        let loaded = Config::load_from(&cfg).unwrap();
        assert_eq!(loaded.desktop.hotkey, "Ctrl+Alt+F9");
        assert_eq!(loaded.desktop.pick_read_hotkey, "");

        reset_hotkeys_to(&cfg).unwrap();
        let reset = Config::load_from(&cfg).unwrap();
        assert_eq!(reset.desktop.hotkey, "Alt+X");
        assert_eq!(reset.desktop.pick_read_hotkey, "Ctrl+Alt+Y");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upsert_and_delete_local_llm_connection_without_keyring() {
        let (dir, cfg) = temp_cfg("llm");
        let id = upsert_connection_to(
            &cfg,
            ConnectionUpsert {
                id: None,
                label: "Ollama Local".into(),
                provider: "ollama".into(),
                base_url: "http://localhost:11434/v1".into(),
                wire: "chat".into(),
                model: "qwen2.5".into(),
                auth: "none".into(),
                api_key_env: String::new(),
                api_key: None,
            },
        )
        .unwrap();
        assert_eq!(id, "ollama");
        let loaded = Config::load_from(&cfg).unwrap();
        assert_eq!(loaded.engine.llm.active, "ollama");
        assert_eq!(loaded.engine.llm.connections["ollama"].model, "qwen2.5");

        delete_connection_from(&cfg, "ollama").unwrap();
        let after = Config::load_from(&cfg).unwrap();
        assert!(after.engine.llm.connections.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn language_pack_config_helpers_guard_builtin_and_toggle_enabled() {
        let (dir, cfg) = temp_cfg("langpacks");
        assert!(ensure_pack_removable(&cfg, "ru").is_err());
        assert!(ensure_pack_removable(&cfg, "en").is_err());
        assert!(ensure_pack_removable(&cfg, "uk").is_err());
        assert!(ensure_pack_removable(&cfg, "ja").is_ok());

        enable_language_in_config(&cfg, "ja").unwrap();
        let loaded = Config::load_from(&cfg).unwrap();
        assert!(loaded.general.enabled_languages.iter().any(|c| c == "ja"));

        disable_language_in_config(&cfg, "ja").unwrap();
        let after = Config::load_from(&cfg).unwrap();
        assert!(!after.general.enabled_languages.iter().any(|c| c == "ja"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_general_applies_theme_and_enabled_languages_when_base_holds_previous_values() {
        let (dir, cfg) = temp_cfg("theme-and-langs");
        let initial = Config::load_from(&cfg).unwrap();
        let base = GeneralBase {
            native_lang: initial.general.native_lang.clone(),
            compose_lang: initial.general.compose_lang.clone(),
            read_lang: initial.general.read_lang.clone(),
            theme: initial.general.theme.clone(),
            hints: initial.general.hints,
            enabled_languages: initial.general.enabled_languages.clone(),
            auto_insert: initial.desktop.auto_insert,
            selection_icon: initial.desktop.selection_icon,
            circle_gesture: initial.desktop.circle_gesture,
            ui_lang: initial.desktop.ui_lang.clone(),
        };
        let mut next_langs = initial.general.enabled_languages.clone();
        next_langs.push("de".into());

        save_general_to(
            &cfg,
            GeneralPatch {
                native_lang: initial.general.native_lang,
                compose_lang: initial.general.compose_lang,
                read_lang: initial.general.read_lang,
                theme: "anime".into(),
                hints: initial.general.hints,
                enabled_languages: next_langs,
                auto_insert: initial.desktop.auto_insert,
                selection_icon: initial.desktop.selection_icon,
                circle_gesture: initial.desktop.circle_gesture,
                ui_lang: initial.desktop.ui_lang,
                base: Some(base),
            },
        )
        .unwrap();

        let saved = Config::load_from(&cfg).unwrap();
        assert_eq!(saved.general.theme, "anime");
        assert!(saved.general.enabled_languages.iter().any(|c| c == "de"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ui_html_uses_defined_css_vars_and_non_mutating_save_general() {
        let html = include_str!("ui.html");
        assert!(!html.contains("var(--bg-input)"));
        assert!(!html.contains("var(--fg)"));
        assert!(html.contains("saveGeneral({ theme: item.id })"));
        assert!(html.contains("saveGeneral({ enabled_languages: nextEnabled })"));
        assert!(html.contains("resolveConnAuth("));
    }
}
