//! Нативное окно настроек `puptr` для Windows 11 (Fluent UI на системном WebView2).
//!
//! На не-Windows платформах модуль остаётся пустой заглушкой, чтобы
//! `cargo clippy --workspace` и `cargo test --workspace` на Linux не тянули GUI-стек.

#[cfg(not(windows))]
pub fn run() -> Result<(), &'static str> {
    Ok(())
}

#[cfg(windows)]
mod rpc;

#[cfg(windows)]
pub fn run() -> anyhow::Result<()> {
    win_app::run()
}

#[cfg(windows)]
mod win_app {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::{null, null_mut};
    use std::thread;

    use anyhow::{Context, Result};
    use puptr_core::config::{self, AuthMethod, Config, LlmConnection, Wire};
    use puptr_core::engine::{self, Engine, Request};
    use puptr_core::lang::Lang;
    use puptr_platform::windows::{
        is_system_light_theme, open_folder_in_explorer, resolve_ui_language,
    };
    use serde::Deserialize;
    use serde_json::{Value, json};
    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
    use tao::platform::windows::WindowExtWindows;
    use tao::window::{Icon, WindowBuilder};
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::CreateSolidBrush;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GCLP_HBRBACKGROUND, SW_RESTORE, SetClassLongPtrW, SetForegroundWindow,
        ShowWindow,
    };
    use wry::{WebContext, WebViewBuilder};

    use crate::rpc;

    const GUI_MUTEX_NAME: &str = "Local\\puptr-gui-instance";

    enum UserEvent {
        Eval(String),
        SetTitle(String),
        ShowWindow,
        Exit,
    }

    fn localized_title(ui_lang: &str) -> &'static str {
        match resolve_ui_language(ui_lang) {
            "en" => "puptr — Settings",
            "uk" => "puptr — Налаштування",
            _ => "puptr — Настройки",
        }
    }

    #[derive(Deserialize)]
    struct RpcMessage {
        id: u64,
        method: String,
        #[serde(default)]
        payload: Value,
    }

    struct GuiInstanceGuard(*mut c_void);

    impl Drop for GuiInstanceGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: дескриптор создан этим процессом через CreateMutexW.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn utf16_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn try_acquire_or_focus_existing() -> Option<GuiInstanceGuard> {
        let name = utf16_nul(GUI_MUTEX_NAME);
        // SAFETY: именованный mutex текущей сессии Windows.
        let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Some(GuiInstanceGuard(null_mut()));
        }
        // SAFETY: проверяем, существовал ли уже другой экземпляр окна настроек.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
                for candidate in [
                    "puptr — Настройки",
                    "puptr — Settings",
                    "puptr — Налаштування",
                ] {
                    let title = utf16_nul(candidate);
                    let existing = FindWindowW(null(), title.as_ptr());
                    if !existing.is_null() {
                        ShowWindow(existing, SW_RESTORE);
                        SetForegroundWindow(existing);
                        break;
                    }
                }
            }
            return None;
        }
        Some(GuiInstanceGuard(handle))
    }

    fn build_window_icon() -> Option<Icon> {
        let rgba = puptr_platform::windows::app_icon_rgba(2);
        Icon::from_rgba(rgba, 64, 64).ok()
    }

    fn apply_dwm_theme(hwnd: HWND, light: bool) {
        let dark: i32 = i32::from(!light);
        // Кисть фона самого Win32-окна в цвет темы (COLORREF = 0x00BBGGRR),
        // чтобы при инициализации/ресайзе/закрытии WebView2 никогда не мелькал белый фон.
        let colorref: u32 = if light { 0x00F3_F3F3 } else { 0x0020_2020 };
        // SAFETY: стандартный DWM-атрибут и системная кисть фона для нашего окна.
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&raw const dark).cast::<c_void>(),
                size_of::<i32>() as u32,
            );
            let brush = CreateSolidBrush(colorref);
            if !brush.is_null() {
                SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush as isize);
            }
        }
    }

    fn is_trusted_webview_uri(uri: &str) -> bool {
        let u = uri.trim();
        u == "about:blank" || u.starts_with("data:text/html")
    }

    fn resolve_script(id: u64, ok: bool, payload: &Value) -> String {
        let encoded = serde_json::to_string(payload).unwrap_or_else(|_| "null".into());
        format!("window.__puptrResolve({id}, {ok}, {encoded});")
    }

    fn open_browser(url: &str) -> std::result::Result<(), String> {
        puptr_platform::windows::open_url_in_browser(url).map_err(|err| err.to_string())
    }

    fn dispatch_rpc(msg: RpcMessage, proxy: EventLoopProxy<UserEvent>) {
        thread::spawn(move || {
            let outcome = handle_rpc(&msg.method, msg.payload, &proxy);
            let script = match outcome {
                Ok(val) => resolve_script(msg.id, true, &val),
                Err(err) => resolve_script(msg.id, false, &Value::String(err.to_string())),
            };
            let _ = proxy.send_event(UserEvent::Eval(script));
        });
    }

    fn handle_rpc(
        method: &str,
        payload: Value,
        proxy: &EventLoopProxy<UserEvent>,
    ) -> Result<Value> {
        let cfg_path = config::config_path();
        match method {
            "ui_ready" => {
                let _ = proxy.send_event(UserEvent::ShowWindow);
                Ok(json!({ "ok": true }))
            }
            "load_state" => Ok(serde_json::to_value(rpc::build_state()?)?),
            "save_general" => {
                let patch: rpc::GeneralPatch = serde_json::from_value(payload)?;
                let title = localized_title(&patch.ui_lang).to_string();
                rpc::save_general_to(&cfg_path, patch)?;
                let _ = proxy.send_event(UserEvent::SetTitle(title));
                Ok(json!({ "ok": true }))
            }
            "set_autostart" => {
                let enabled = payload
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                rpc::set_autostart_from_gui(enabled)?;
                Ok(json!({ "ok": true }))
            }
            "save_engine" => {
                let patch: rpc::EnginePatch = serde_json::from_value(payload)?;
                rpc::save_engine_to(&cfg_path, patch)?;
                Ok(json!({ "ok": true }))
            }
            "upsert_connection" => {
                let req: rpc::ConnectionUpsert = serde_json::from_value(payload)?;
                let id = rpc::upsert_connection_to(&cfg_path, req)?;
                Ok(json!({ "id": id }))
            }
            "delete_connection" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .context("отсутствует id подключения")?;
                rpc::delete_connection_from(&cfg_path, id)?;
                Ok(json!({ "ok": true }))
            }
            "probe_hotkey" => {
                let id = payload.get("id").and_then(Value::as_str).unwrap_or("");
                let combo = payload.get("combo").and_then(Value::as_str).unwrap_or("");
                Ok(serde_json::to_value(rpc::probe_hotkey_for_action(
                    &cfg_path, id, combo,
                ))?)
            }
            "save_hotkey" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .context("отсутствует id хоткея")?;
                let combo = payload.get("combo").and_then(Value::as_str).unwrap_or("");
                let formatted = rpc::save_hotkey_to(&cfg_path, id, combo)?;
                Ok(json!({ "combo": formatted }))
            }
            "reset_hotkeys" => {
                rpc::reset_hotkeys_to(&cfg_path)?;
                Ok(json!({ "ok": true }))
            }
            "test_connection" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .context("отсутствует id подключения")?;
                let mut cfg = Config::load_from(&cfg_path)?;
                if !cfg.engine.llm.connections.contains_key(id) {
                    anyhow::bail!("подключение «{id}» не найдено");
                }
                cfg.engine.llm.active = id.to_string();
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let llm = engine::llm::Llm::new(engine::http_client(), cfg.engine.llm.clone());
                let req = Request::new("Hello, how are you?", Lang::new("en"), Lang::new("ru"));
                let started = std::time::Instant::now();
                let translated = rt.block_on(llm.translate(&req))?;
                let ms = started.elapsed().as_millis() as u64;
                Ok(json!({
                    "translated": translated,
                    "ms": ms,
                }))
            }
            "open_config" => {
                rpc::open_config_in_editor()?;
                Ok(json!({ "ok": true }))
            }
            "open_url" => {
                let url = payload
                    .get("url")
                    .and_then(Value::as_str)
                    .context("отсутствует URL")?;
                if !puptr_core::update::is_trusted_repo_page_url(url) {
                    anyhow::bail!("разрешены только ссылки на репозиторий dcnck/puptr");
                }
                open_browser(url).map_err(anyhow::Error::msg)?;
                Ok(json!({ "ok": true }))
            }
            "check_update" => {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let info = rt
                    .block_on(puptr_core::update::check_latest(&engine::http_client()))
                    .map_err(anyhow::Error::msg)?;
                let mode = match puptr_platform::windows_update::detect_install_kind() {
                    Ok(puptr_platform::windows_update::InstallKind::InnoInstaller(_)) => {
                        "installer"
                    }
                    _ => "portable",
                };
                let can_auto_update = info.has_update
                    && info.checksums_asset.is_some()
                    && (info.setup_asset.is_some() || info.portable_asset.is_some());
                Ok(json!({
                    "info": info,
                    "mode": mode,
                    "can_auto_update": can_auto_update,
                }))
            }
            "apply_update" => {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let client = engine::http_client();
                let info = rt
                    .block_on(puptr_core::update::check_latest(&client))
                    .map_err(anyhow::Error::msg)?;
                if !info.has_update {
                    anyhow::bail!(
                        "уже установлена последняя версия ({})",
                        info.current_version
                    );
                }
                let checksums = info
                    .checksums_asset
                    .as_ref()
                    .context("в релизе отсутствует SHA256SUMS.txt — автообновление отменено")?;

                let install_kind = puptr_platform::windows_update::detect_install_kind()?;
                let stage_dir = puptr_platform::windows_update::update_staging_dir();

                let mode = match install_kind {
                    puptr_platform::windows_update::InstallKind::InnoInstaller(_)
                        if info.setup_asset.is_some() =>
                    {
                        let asset = info.setup_asset.as_ref().expect("проверено выше");
                        let dest = stage_dir.join(&asset.name);
                        rt.block_on(puptr_core::update::download_verified(
                            &client, asset, checksums, &dest,
                        ))
                        .map_err(anyhow::Error::msg)?;
                        puptr_platform::windows_update::launch_silent_setup(&dest)?;
                        "installer"
                    }
                    puptr_platform::windows_update::InstallKind::Portable(dir)
                        if info.portable_asset.is_some() =>
                    {
                        let asset = info.portable_asset.as_ref().expect("проверено выше");
                        let dest = stage_dir.join(&asset.name);
                        rt.block_on(puptr_core::update::download_verified(
                            &client, asset, checksums, &dest,
                        ))
                        .map_err(anyhow::Error::msg)?;
                        puptr_platform::windows_update::launch_portable_swap(&dest, &dir)?;
                        "portable"
                    }
                    _ => {
                        if let Some(asset) = info.setup_asset.as_ref() {
                            let dest = stage_dir.join(&asset.name);
                            rt.block_on(puptr_core::update::download_verified(
                                &client, asset, checksums, &dest,
                            ))
                            .map_err(anyhow::Error::msg)?;
                            puptr_platform::windows_update::launch_silent_setup(&dest)?;
                            "installer"
                        } else {
                            anyhow::bail!(
                                "в релизе v{} нет подходящего файла для Windows x64",
                                info.latest_version
                            );
                        }
                    }
                };

                // Даём интерфейсу мгновение показать статус, затем закрываем окно настроек,
                // чтобы установщик/скрипт без задержки заменил puptr-gui.exe.
                let exit_proxy = proxy.clone();
                thread::spawn(move || {
                    thread::sleep(std::time::Duration::from_millis(600));
                    let _ = exit_proxy.send_event(UserEvent::Exit);
                });

                Ok(json!({
                    "ok": true,
                    "version": info.latest_version,
                    "mode": mode,
                }))
            }
            "copy_text" => {
                let text = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .context("отсутствует текст для копирования")?;
                let platform = puptr_platform::Windows::new();
                puptr_platform::Platform::clipboard_set(&platform, text)?;
                Ok(json!({ "ok": true }))
            }
            "save_offline" => {
                let patch: rpc::OfflinePatch = serde_json::from_value(payload)?;
                rpc::save_offline_to(&cfg_path, patch)?;
                Ok(json!({ "ok": true }))
            }
            "test_libretranslate" => {
                let url = payload
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let api_key = payload
                    .get("api_key")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let mut cfg = Config::load_from(&cfg_path)?;
                let saved_url = cfg.engine.libretranslate.base_url.clone();
                if let Some(u) = url {
                    // Не отправляем сохранённый ключ из keyring на другой origin.
                    if api_key.is_some() || !puptr_core::credentials::same_origin(&saved_url, &u) {
                        cfg.engine.libretranslate.api_key_env.clear();
                    }
                    cfg.engine.libretranslate.base_url = u;
                } else if api_key.is_some() {
                    cfg.engine.libretranslate.api_key_env.clear();
                }
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let lt = engine::libretranslate::LibreTranslate::new(
                    engine::http_client(),
                    cfg.engine.libretranslate.clone(),
                )
                .with_api_key_override(api_key);
                let req = Request::new("Hello, how are you?", Lang::new("en"), Lang::new("ru"));
                let started = std::time::Instant::now();
                let translated = rt.block_on(lt.translate(&req))?;
                let ms = started.elapsed().as_millis() as u64;
                Ok(json!({
                    "translated": translated,
                    "ms": ms,
                }))
            }
            "open_dicts_folder" => {
                let cfg = Config::load_from(&cfg_path)?;
                let target = engine::stardict::effective_dirs(&cfg.engine.stardict.dirs)
                    .into_iter()
                    .next()
                    .unwrap_or_else(engine::stardict::default_dicts_dir);
                open_folder_in_explorer(&target)?;
                Ok(json!({ "ok": true }))
            }
            "open_langpacks_folder" => {
                let dir = puptr_core::langpacks::langpacks_dir();
                open_folder_in_explorer(&dir)?;
                Ok(json!({ "ok": true }))
            }
            "install_lang_pack" => {
                let code = payload
                    .get("code")
                    .and_then(Value::as_str)
                    .context("отсутствует код языка")?
                    .trim()
                    .to_lowercase();
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let status = rt
                    .block_on(puptr_core::langpacks::install_pack(&code))
                    .map_err(anyhow::Error::msg)?;
                rpc::enable_language_in_config(&cfg_path, &code)?;
                Ok(json!({
                    "code": code,
                    "status": status.code_str(),
                    "bytes": status.bytes(),
                }))
            }
            "remove_lang_pack" => {
                let code = payload
                    .get("code")
                    .and_then(Value::as_str)
                    .context("отсутствует код языка")?
                    .trim()
                    .to_lowercase();
                rpc::ensure_pack_removable(&cfg_path, &code)?;
                puptr_core::langpacks::remove_pack(&code).map_err(anyhow::Error::msg)?;
                rpc::disable_language_in_config(&cfg_path, &code)?;
                Ok(json!({ "ok": true, "code": code }))
            }
            "install_popular_lang_packs" => {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let mut installed = 0usize;
                for &code in puptr_core::langpacks::POPULAR_CODES {
                    if puptr_core::langpacks::pack_status(code).is_ready() {
                        continue;
                    }
                    rt.block_on(puptr_core::langpacks::install_pack(code))
                        .map_err(anyhow::Error::msg)?;
                    rpc::enable_language_in_config(&cfg_path, code)?;
                    installed += 1;
                }
                Ok(json!({ "installed": installed }))
            }
            "fetch_models" => {
                let conn_id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let provider = payload
                    .get("provider")
                    .and_then(Value::as_str)
                    .unwrap_or("openai");
                let base_url = payload
                    .get("base_url")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let api_key_env = payload
                    .get("api_key_env")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let inline_key = payload
                    .get("api_key")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let is_oauth = payload.get("auth").and_then(Value::as_str) == Some("oauth");

                let conn = LlmConnection {
                    label: provider.into(),
                    provider: provider.into(),
                    base_url: base_url.into(),
                    wire: if is_oauth {
                        Wire::Responses
                    } else {
                        Wire::Chat
                    },
                    model: String::new(),
                    auth: if is_oauth {
                        AuthMethod::OAuth
                    } else {
                        AuthMethod::ApiKey
                    },
                    api_key_env: api_key_env.into(),
                    account: String::new(),
                };

                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let models = if is_oauth {
                    let token = rt.block_on(puptr_core::chatgpt::access_token(&conn))?;
                    rt.block_on(puptr_core::chatgpt::models(&token))?
                } else {
                    let key = match inline_key {
                        Some(k) => Some(k),
                        None => {
                            // Подставляем сохранённый ключ из keyring только если origin совпадает
                            // с сохранённым подключением или официальным пресетом провайдера.
                            let cfg = Config::load_from(&cfg_path).unwrap_or_default();
                            let trusted_origin = if let Some(id) = conn_id {
                                cfg.engine.llm.connections.get(id).is_some_and(|saved| {
                                    puptr_core::credentials::same_origin(
                                        &saved.base_url,
                                        &conn.base_url,
                                    )
                                })
                            } else {
                                config::provider_preset(provider).is_some_and(|preset| {
                                    !preset.base_url.is_empty()
                                        && puptr_core::credentials::same_origin(
                                            preset.base_url,
                                            &conn.base_url,
                                        )
                                })
                            };
                            if trusted_origin {
                                puptr_core::credentials::resolve_key(&conn)?
                            } else {
                                None
                            }
                        }
                    };
                    rt.block_on(puptr_core::models::fetch(&conn, key.as_deref()))?
                };
                let list: Vec<Value> = models
                    .into_iter()
                    .map(|m| json!({ "id": m.id, "label": m.label() }))
                    .collect();
                Ok(Value::Array(list))
            }
            "chatgpt_login" => {
                let existing_id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let base = Config::load_from(&cfg_path)?;
                let mut edited = base.clone();

                let id = existing_id.unwrap_or("chatgpt").to_string();
                let key_env = edited
                    .engine
                    .llm
                    .connections
                    .get(&id)
                    .map(|c| c.api_key_env.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "PUPTR_CHATGPT_TOKENS".into());
                let prev_client = puptr_core::chatgpt::load_tokens(&key_env)
                    .ok()
                    .map(|t| t.client_id);

                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let tokens = rt.block_on(puptr_core::chatgpt::login(prev_client, open_browser))?;
                let email = tokens.email.clone();
                puptr_core::chatgpt::save_tokens(&key_env, &tokens)?;

                let entry = edited
                    .engine
                    .llm
                    .connections
                    .entry(id.clone())
                    .or_insert_with(|| {
                        let preset = config::provider_preset("chatgpt")
                            .expect("пресет chatgpt должен существовать");
                        LlmConnection::from_preset(preset)
                    });
                entry.auth = AuthMethod::OAuth;
                entry.wire = Wire::Responses;
                entry.api_key_env = key_env;
                entry.account = email.clone();
                edited.engine.llm.active = id.clone();
                edited.save_merged_to(&base, &cfg_path)?;

                Ok(json!({ "id": id, "email": email }))
            }
            other => anyhow::bail!("неизвестная команда GUI: {other}"),
        }
    }

    pub fn run() -> Result<()> {
        let Some(_guard) = try_acquire_or_focus_existing() else {
            return Ok(());
        };

        let light = is_system_light_theme();
        let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
        let proxy = event_loop.create_proxy();

        let initial_cfg = Config::load().unwrap_or_default();
        let initial_title = localized_title(&initial_cfg.desktop.ui_lang);
        let window = WindowBuilder::new()
            .with_title(initial_title)
            .with_window_icon(build_window_icon())
            .with_inner_size(LogicalSize::new(920.0, 660.0))
            .with_min_inner_size(LogicalSize::new(720.0, 520.0))
            // Показываем окно только после первого кадра WebView2 (rpc `ui_ready`),
            // чтобы убрать белую вспышку при открытии.
            .with_visible(false)
            .build(&event_loop)
            .context("не удалось создать окно настроек")?;

        apply_dwm_theme(window.hwnd() as HWND, light);

        // Страховка: если WebView2/JS замешкается, всё равно покажем окно через 1.2 с.
        let fallback_proxy = proxy.clone();
        thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(1200));
            let _ = fallback_proxy.send_event(UserEvent::ShowWindow);
        });

        let webview_dir = config::config_dir().join("webview2");
        let _ = std::fs::create_dir_all(&webview_dir);
        let mut web_context = WebContext::new(Some(webview_dir));

        let bg = if light {
            (243, 243, 243, 255)
        } else {
            (32, 32, 32, 255)
        };

        let ipc_proxy = proxy.clone();
        let webview = WebViewBuilder::new_with_web_context(&mut web_context)
            .with_background_color(bg)
            .with_html(include_str!("ui.html"))
            .with_devtools(cfg!(debug_assertions))
            // Блокируем drop файлов, переходы наружу и скачивания внутри окна настроек,
            // чтобы сторонняя или локальная HTML-страница не получила доступ к RPC.
            .with_drag_drop_handler(|_| true)
            .with_navigation_handler(|url| is_trusted_webview_uri(&url))
            .with_download_started_handler(|_, _| false)
            .with_ipc_handler(move |req| {
                if !is_trusted_webview_uri(&req.uri().to_string()) {
                    return;
                }
                if let Ok(msg) = serde_json::from_str::<RpcMessage>(req.body()) {
                    dispatch_rpc(msg, ipc_proxy.clone());
                }
            })
            .build(&window)
            .context(
                "не удалось инициализировать WebView2 (проверьте Microsoft Edge WebView2 Runtime)",
            )?;

        let mut shown = false;
        event_loop.run(move |event, _, control_flow| {
            *control_flow = ControlFlow::Wait;
            match event {
                Event::UserEvent(UserEvent::Eval(script)) => {
                    let _ = webview.evaluate_script(&script);
                }
                Event::UserEvent(UserEvent::SetTitle(title)) => {
                    window.set_title(&title);
                }
                Event::UserEvent(UserEvent::ShowWindow) => {
                    if !shown {
                        shown = true;
                        window.set_visible(true);
                        window.set_focus();
                    }
                }
                Event::UserEvent(UserEvent::Exit) => {
                    // Мгновенно скрываем окно до освобождения WebView2, чтобы не мелькал белый фон.
                    window.set_visible(false);
                    *control_flow = ControlFlow::Exit;
                }
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                } => {
                    window.set_visible(false);
                    *control_flow = ControlFlow::Exit;
                }
                _ => {}
            }
        });
    }
}
