//! Мастер нового подключения LLM, фоновый каталог моделей и OAuth-вход ChatGPT.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use crossterm::event::{KeyCode, KeyEvent};
use puptr_core::chatgpt::Tokens;
use puptr_core::config::{self, LlmConnection};
use puptr_core::models::ModelInfo;

use crate::fields::{
    Field, MODEL_DEFAULT, MODEL_MANUAL, MODEL_REFRESH, connection, models_word,
    unique_connection_id, unique_key_env, unique_label,
};
use crate::{App, PendingSecretOp};

/// Состояние каталога моделей подключения.
#[derive(Clone)]
pub(crate) enum ModelsState {
    Loading,
    Ready(Vec<ModelInfo>),
    Failed(String),
}

/// Куда доставить результат фонового запроса.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum DiscoveryTarget {
    Connection(String),
    Wizard,
}

/// Откуда брать ключ для запроса каталога.
pub(crate) enum KeySource {
    /// Обычные правила: окружение → системный сейф.
    Stored,
    /// Ключ, введённый в мастере и ещё не сохранённый.
    Inline(Option<String>),
}

pub(crate) enum Background {
    Models {
        target: DiscoveryTarget,
        rx: Receiver<std::result::Result<Vec<ModelInfo>, String>>,
    },
    Login {
        rx: Receiver<std::result::Result<Tokens, String>>,
    },
}

/// Шаг мастера нового подключения.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WizardStep {
    Provider,
    Endpoint,
    Key,
    WaitingLogin,
    Models,
    ManualModel,
}

pub(crate) struct PendingConnection {
    pub(crate) id: String,
    pub(crate) connection: LlmConnection,
    pub(crate) key_required: bool,
}

pub(crate) struct Wizard {
    pub(crate) step: WizardStep,
    pub(crate) provider_index: usize,
    pub(crate) buffer: String,
    pub(crate) pending: Option<PendingConnection>,
    pub(crate) key: Option<String>,
    pub(crate) tokens: Option<Tokens>,
    pub(crate) models: ModelsState,
    pub(crate) model_index: usize,
    pub(crate) error: Option<String>,
}

impl Wizard {
    pub(crate) fn new() -> Self {
        Self {
            step: WizardStep::Provider,
            provider_index: 0,
            buffer: String::new(),
            pending: None,
            key: None,
            tokens: None,
            models: ModelsState::Ready(Vec::new()),
            model_index: 0,
            error: None,
        }
    }

    /// Варианты на шаге выбора модели.
    pub(crate) fn model_options(&self) -> Vec<(String, String)> {
        let mut options = Vec::new();
        if let Some(pending) = &self.pending {
            if !pending.connection.model.trim().is_empty() {
                options.push((
                    MODEL_DEFAULT.to_string(),
                    format!("Оставить {}", pending.connection.model),
                ));
            }
        }
        if let ModelsState::Ready(models) = &self.models {
            options.extend(models.iter().map(|model| (model.id.clone(), model.label())));
        }
        options.push((MODEL_MANUAL.to_string(), "Ввести вручную…".into()));
        options.push((MODEL_REFRESH.to_string(), "Обновить список".into()));
        options
    }

    pub(crate) fn selected_model(&self) -> Option<(String, String)> {
        self.model_options().get(self.model_index).cloned()
    }
}

/// Открыть системный браузер по URL для OAuth-входа.
fn open_browser(url: &str) -> std::result::Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        puptr_platform::windows::open_url_in_browser(url).map_err(|err| err.to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(target_os = "macos")]
        let mut cmd = {
            let mut c = std::process::Command::new("open");
            c.arg(url);
            c
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        let mut cmd = {
            let mut c = std::process::Command::new("xdg-open");
            c.arg(url);
            c
        };
        cmd.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|err| err.to_string())
    }
}

impl App {
    /// Отменить фоновый запрос, не оставляя вечный статус «загружаю…».
    pub(crate) fn cancel_background(&mut self) {
        if let Some(Background::Models {
            target: DiscoveryTarget::Connection(id),
            ..
        }) = self.background.take()
        {
            if matches!(self.models.get(&id), Some(ModelsState::Loading)) {
                self.models.remove(&id);
            }
        }
    }

    /// Найти ещё не сохранённый в keyring секрет для подключения (после мастера, до `s`).
    fn pending_inline_secret(&self, connection: &LlmConnection) -> Option<String> {
        let name = connection.api_key_env.trim();
        if name.is_empty() {
            return None;
        }
        for op in self.pending_secret_ops.iter().rev() {
            match op {
                PendingSecretOp::SetApiKey {
                    name: op_name,
                    value,
                } if op_name == name => return Some(value.clone()),
                PendingSecretOp::SetChatGptTokens {
                    name: op_name,
                    tokens,
                } if op_name == name => return Some(tokens.access_token.clone()),
                PendingSecretOp::DeleteChatGptTokens { name: op_name } if op_name == name => {
                    return None;
                }
                _ => {}
            }
        }
        None
    }

    /// Начать запрос каталога моделей в фоне.
    pub(crate) fn start_discovery(
        &mut self,
        target: DiscoveryTarget,
        connection: LlmConnection,
        keys: KeySource,
    ) {
        // Новый запрос отменяет предыдущий: иначе старый ответ мог бы
        // перезаписать более свежий.
        self.cancel_background();

        let keys = match keys {
            KeySource::Stored => match self.pending_inline_secret(&connection) {
                Some(secret) => KeySource::Inline(Some(secret)),
                None => KeySource::Stored,
            },
            inline => inline,
        };

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    let _ = tx.send(Err(format!("не удалось запустить запрос: {err}")));
                    return;
                }
            };

            let oauth = connection.auth == puptr_core::config::AuthMethod::OAuth;
            let key = match keys {
                KeySource::Stored if oauth => {
                    match runtime.block_on(puptr_core::chatgpt::access_token(&connection)) {
                        Ok(token) => Some(token),
                        Err(err) => {
                            let _ = tx.send(Err(err.to_string()));
                            return;
                        }
                    }
                }
                KeySource::Stored => match puptr_core::credentials::resolve_key(&connection) {
                    Ok(key) => key,
                    Err(err) => {
                        let _ = tx.send(Err(err.to_string()));
                        return;
                    }
                },
                KeySource::Inline(key) => key,
            };

            let result = if oauth {
                match key {
                    Some(token) => runtime
                        .block_on(puptr_core::chatgpt::models(&token))
                        .map_err(|err| err.to_string()),
                    None => Err("вход ChatGPT не завершён".into()),
                }
            } else {
                runtime
                    .block_on(puptr_core::models::fetch(&connection, key.as_deref()))
                    .map_err(|err| err.to_string())
            };
            let _ = tx.send(result);
        });
        self.background = Some(Background::Models { target, rx });
    }

    /// Загрузить каталог активного подключения, если его ещё нет.
    pub(crate) fn ensure_models_loaded(&mut self) {
        if self.background.is_some() || self.wizard.is_some() {
            return;
        }
        let Some(id) = self.active_id() else {
            return;
        };
        if matches!(
            self.models.get(&id),
            Some(ModelsState::Loading) | Some(ModelsState::Ready(_))
        ) {
            return;
        }
        let Some(connection) = connection(&self.config).cloned() else {
            return;
        };
        self.models.insert(id.clone(), ModelsState::Loading);
        self.start_discovery(
            DiscoveryTarget::Connection(id),
            connection,
            KeySource::Stored,
        );
    }

    /// Принудительно обновить каталог активного подключения.
    pub(crate) fn refresh_models(&mut self) {
        if self.background.is_some() {
            self.status = "список моделей уже загружается".into();
            return;
        }
        let Some(id) = self.active_id() else {
            self.status = "сначала добавьте подключение".into();
            return;
        };
        let Some(connection) = connection(&self.config).cloned() else {
            return;
        };
        self.models.insert(id.clone(), ModelsState::Loading);
        self.start_discovery(
            DiscoveryTarget::Connection(id),
            connection,
            KeySource::Stored,
        );
        self.status = "запрашиваю модели у провайдера…".into();
    }

    /// Сбросить кэш моделей после смены сервиса, адреса или ключа.
    pub(crate) fn invalidate_models(&mut self, field: Field) {
        if matches!(
            field,
            Field::LlmProvider | Field::LlmBaseUrl | Field::LlmApiKeyEnv | Field::LlmApiKey
        ) {
            if let Some(id) = self.active_id() {
                self.models.remove(&id);
            }
        }
    }

    /// После правки поля: сбросить устаревший каталог и, если сменился
    /// источник данных, сразу запросить новый — пользователю не нужно
    /// помнить про отдельную кнопку.
    pub(crate) fn after_field_change(&mut self, field: Field) {
        self.invalidate_models(field);
        self.llm_selected = self
            .llm_selected
            .min(self.llm_fields().len().saturating_sub(1));
        if matches!(
            field,
            Field::LlmActive
                | Field::LlmProvider
                | Field::LlmBaseUrl
                | Field::LlmApiKeyEnv
                | Field::LlmApiKey
        ) {
            self.ensure_models_loaded();
        }
    }

    /// Забрать готовый результат фонового запроса, не блокируя UI.
    pub(crate) fn poll_background(&mut self) {
        enum Ready {
            Models(DiscoveryTarget, std::result::Result<Vec<ModelInfo>, String>),
            Login(std::result::Result<Tokens, String>),
        }

        let ready = match self.background.as_ref() {
            None => return,
            Some(Background::Models { target, rx }) => match rx.try_recv() {
                Ok(result) => Some(Ready::Models(target.clone(), result)),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Ready::Models(
                    target.clone(),
                    Err("фоновый запрос завершился без ответа".into()),
                )),
            },
            Some(Background::Login { rx }) => match rx.try_recv() {
                Ok(result) => Some(Ready::Login(result)),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Ready::Login(Err(
                    "вход ChatGPT завершился без ответа".into(),
                ))),
            },
        };
        let Some(ready) = ready else {
            return;
        };
        self.background = None;

        match ready {
            Ready::Models(target, result) => match target {
                DiscoveryTarget::Connection(id) => {
                    self.models.insert(
                        id,
                        match result {
                            Ok(models) => ModelsState::Ready(models),
                            Err(error) => ModelsState::Failed(error),
                        },
                    );
                }
                DiscoveryTarget::Wizard => {
                    if let Some(wizard) = self.wizard.as_mut() {
                        wizard.models = match result {
                            Ok(models) => ModelsState::Ready(models),
                            Err(error) => ModelsState::Failed(error),
                        };
                        wizard.model_index = 0;
                    }
                }
            },
            Ready::Login(result) => self.on_login_result(result),
        }
    }

    fn on_login_result(&mut self, result: std::result::Result<Tokens, String>) {
        let Some(wizard) = self.wizard.as_mut() else {
            return;
        };
        match result {
            Ok(tokens) => {
                wizard.error = None;
                wizard.tokens = Some(tokens.clone());
                if let Some(pending) = wizard.pending.as_mut() {
                    pending.connection.account = tokens.email.clone();
                    if !tokens.email.is_empty() {
                        pending.connection.label = format!("ChatGPT — {}", tokens.email);
                    }
                }
                wizard.step = WizardStep::Models;
                wizard.models = ModelsState::Loading;
                wizard.model_index = 0;
                let Some(pending) = wizard.pending.as_ref() else {
                    return;
                };
                let connection = pending.connection.clone();
                self.start_discovery(
                    DiscoveryTarget::Wizard,
                    connection,
                    KeySource::Inline(Some(tokens.access_token)),
                );
            }
            Err(error) => {
                wizard.error = Some(error);
            }
        }
    }

    pub(crate) fn llm_status(&self) -> String {
        let Some(connection) = connection(&self.config) else {
            return "не настроено — добавьте подключение".into();
        };
        let auth = match connection.auth {
            puptr_core::config::AuthMethod::None => "без авторизации".to_string(),
            puptr_core::config::AuthMethod::OAuth => {
                if connection.account.is_empty() {
                    "ChatGPT".to_string()
                } else {
                    format!("ChatGPT · {}", connection.account)
                }
            }
            puptr_core::config::AuthMethod::Environment => "ключ из окружения".to_string(),
            puptr_core::config::AuthMethod::ApiKey => "ключ API".to_string(),
        };
        let models = match self.models.get(&self.config.engine.llm.active) {
            Some(ModelsState::Loading) => "загружаю модели…".to_string(),
            Some(ModelsState::Ready(models)) => {
                format!("{} {}", models.len(), models_word(models.len()))
            }
            Some(ModelsState::Failed(error))
                if error.contains("нет ключа API") || error.contains("не указано имя ключа") =>
            {
                "нужен ключ API".to_string()
            }
            Some(ModelsState::Failed(error)) => format!("модели: {error}"),
            None => "модели не загружены".to_string(),
        };
        format!("{auth} · {models}")
    }

    pub(crate) fn model_options(&self) -> Vec<(String, String)> {
        let mut options = Vec::new();
        if let Some(connection) = connection(&self.config) {
            if !connection.model.trim().is_empty() {
                options.push((
                    connection.model.clone(),
                    format!("{} (текущая)", connection.model),
                ));
            }
        }
        if let Some(ModelsState::Ready(models)) = self.models.get(&self.config.engine.llm.active) {
            for model in models {
                if options.iter().any(|(id, _)| id == &model.id) {
                    continue;
                }
                options.push((model.id.clone(), model.label()));
            }
        }
        options.push((MODEL_MANUAL.to_string(), "Ввести вручную…".into()));
        options.push((MODEL_REFRESH.to_string(), "Обновить список".into()));
        options
    }

    pub(crate) fn open_wizard(&mut self) {
        self.editing = None;
        self.picker = None;
        self.confirm_delete = false;
        self.confirm_quit = false;
        self.wizard = Some(Wizard::new());
        self.status = "новое подключение: выберите сервис".into();
    }

    /// Запустить вход ChatGPT в фоне; браузер откроется системной командой.
    pub(crate) fn start_login(&mut self) {
        self.cancel_background();
        if let Some(wizard) = self.wizard.as_mut() {
            wizard.step = WizardStep::WaitingLogin;
            wizard.error = None;
        }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    let _ = tx.send(Err(format!("не удалось запустить вход: {err}")));
                    return;
                }
            };
            let result = runtime
                .block_on(puptr_core::chatgpt::login(None, open_browser))
                .map_err(|err| err.to_string());
            let _ = tx.send(result);
        });
        self.background = Some(Background::Login { rx });
        self.status = "вход ChatGPT: подтвердите вход в браузере".into();
    }

    pub(crate) fn close_wizard(&mut self, message: &str) {
        self.wizard = None;
        self.cancel_background();
        self.ensure_models_loaded();
        self.status = message.into();
    }

    /// Выбран сервис в мастере.
    pub(crate) fn wizard_choose_provider(&mut self) {
        let index = self
            .wizard
            .as_ref()
            .map(|wizard| wizard.provider_index)
            .unwrap_or(0);
        let Some(preset) = config::PROVIDERS.get(index) else {
            return;
        };

        let id = unique_connection_id(&self.config, preset.id);
        let label = unique_label(&self.config, preset.label);
        let key_env = unique_key_env(&self.config, preset.api_key_env);
        let mut connection = LlmConnection::from_preset(preset);
        connection.label = label;
        connection.api_key_env = key_env;
        let key_required = !matches!(preset.id, "ollama" | "custom");

        let Some(wizard) = self.wizard.as_mut() else {
            return;
        };
        wizard.error = None;
        wizard.pending = Some(PendingConnection {
            id,
            connection,
            key_required,
        });

        if preset.id == "chatgpt" {
            // Секретное имя записи в сейфе; токены сохранятся вместе с конфигом.
            if let Some(pending) = wizard.pending.as_mut() {
                pending.connection.api_key_env = format!("chatgpt:{}", pending.id);
            }
            self.start_login();
        } else if preset.id == "custom" {
            wizard.step = WizardStep::Endpoint;
            wizard.buffer.clear();
        } else if key_required {
            wizard.step = WizardStep::Key;
            wizard.buffer.clear();
        } else {
            wizard.step = WizardStep::Models;
            wizard.models = ModelsState::Loading;
            wizard.model_index = 0;
            if let Some(pending) = wizard.pending.as_ref() {
                let connection = pending.connection.clone();
                self.start_discovery(DiscoveryTarget::Wizard, connection, KeySource::Inline(None));
            }
        }
    }

    /// Адрес введён в мастере.
    pub(crate) fn wizard_enter_endpoint(&mut self) {
        let Some(wizard) = self.wizard.as_mut() else {
            return;
        };
        let endpoint = wizard.buffer.trim().trim_end_matches('/').to_string();
        if !(endpoint.starts_with("http://") || endpoint.starts_with("https://")) {
            wizard.error = Some("адрес должен начинаться с http:// или https://".into());
            return;
        }
        let Some(pending) = wizard.pending.as_mut() else {
            return;
        };
        pending.connection.base_url = endpoint;
        wizard.error = None;
        wizard.step = WizardStep::Key;
        wizard.buffer.clear();
    }

    /// Ключ введён в мастере; запускаем каталог моделей.
    pub(crate) fn wizard_enter_key(&mut self) {
        // У «Своего адреса» имя ключа не задано пресетом: если пользователь
        // всё-таки ввёл ключ, придумываем свободное имя до заимствования wizard.
        let custom_key_env = unique_key_env(&self.config, "CUSTOM_API_KEY");
        let Some(wizard) = self.wizard.as_mut() else {
            return;
        };
        let key = wizard.buffer.trim().to_string();
        let Some(pending) = wizard.pending.as_mut() else {
            return;
        };
        if pending.key_required && key.is_empty() {
            wizard.error = Some("для этого сервиса нужен ключ API".into());
            return;
        }
        pending.connection.auth = if key.is_empty() {
            puptr_core::config::AuthMethod::None
        } else {
            puptr_core::config::AuthMethod::ApiKey
        };
        if key.is_empty() {
            pending.connection.api_key_env.clear();
        } else if pending.connection.api_key_env.trim().is_empty() {
            pending.connection.api_key_env = custom_key_env;
        }
        let inline_key = (!key.is_empty()).then_some(key);
        wizard.key = inline_key.clone();
        wizard.error = None;
        wizard.step = WizardStep::Models;
        wizard.models = ModelsState::Loading;
        wizard.model_index = 0;
        let connection = pending.connection.clone();
        // Передаём `None` при пустом ключе, чтобы на локальный/открытый
        // сервер не уходил пустой заголовок `Authorization: Bearer `.
        self.start_discovery(
            DiscoveryTarget::Wizard,
            connection,
            KeySource::Inline(inline_key),
        );
    }

    /// Выбор на шаге моделей.
    fn wizard_model_chosen(&mut self) {
        let Some(wizard) = self.wizard.as_ref() else {
            return;
        };
        let Some((value, _)) = wizard.selected_model() else {
            return;
        };
        match value.as_str() {
            MODEL_DEFAULT => {
                let model = wizard
                    .pending
                    .as_ref()
                    .map(|pending| pending.connection.model.clone())
                    .unwrap_or_default();
                self.finish_wizard(model);
            }
            MODEL_MANUAL => {
                let current = wizard
                    .pending
                    .as_ref()
                    .map(|pending| pending.connection.model.clone())
                    .unwrap_or_default();
                if let Some(wizard) = self.wizard.as_mut() {
                    wizard.step = WizardStep::ManualModel;
                    wizard.buffer = current;
                    wizard.error = None;
                }
            }
            MODEL_REFRESH => {
                let Some(pending) = wizard.pending.as_ref() else {
                    return;
                };
                let connection = pending.connection.clone();
                let key = wizard.key.clone().or_else(|| {
                    wizard
                        .tokens
                        .as_ref()
                        .map(|tokens| tokens.access_token.clone())
                });
                if let Some(wizard) = self.wizard.as_mut() {
                    wizard.models = ModelsState::Loading;
                    wizard.model_index = 0;
                    wizard.error = None;
                }
                self.start_discovery(DiscoveryTarget::Wizard, connection, KeySource::Inline(key));
            }
            id => self.finish_wizard(id.to_string()),
        }
    }

    /// Завершить мастер: подготовить секрет и подключение (запись на `s`).
    pub(crate) fn finish_wizard(&mut self, model: String) {
        let Some(wizard) = self.wizard.as_ref() else {
            return;
        };
        let Some(pending) = wizard.pending.as_ref() else {
            return;
        };
        if model.trim().is_empty() {
            if let Some(wizard) = self.wizard.as_mut() {
                wizard.error = Some("выберите модель или введите её вручную".into());
            }
            return;
        }

        let id = pending.id.clone();
        let key_env = pending.connection.api_key_env.clone();
        let key = wizard.key.clone();
        let tokens = wizard.tokens.clone();
        // Если мастер закрывают до ответа каталога, не оставляем вечный
        // «загружаю…» в статусе нового подключения.
        let wizard_models = match &wizard.models {
            ModelsState::Loading => ModelsState::Ready(Vec::new()),
            models => models.clone(),
        };
        let mut connection = pending.connection.clone();
        connection.model = model;

        // Секреты откладываем до нажатия `s`, чтобы выход без сохранения
        // не оставлял в keyring осиротевшие ключи/токены.
        if connection.auth == puptr_core::config::AuthMethod::OAuth {
            let Some(tokens) = tokens else {
                if let Some(wizard) = self.wizard.as_mut() {
                    wizard.error = Some("вход ChatGPT не завершён".into());
                }
                return;
            };
            self.pending_secret_ops
                .push(PendingSecretOp::SetChatGptTokens {
                    name: key_env,
                    tokens,
                });
        } else if let Some(key) = key {
            self.pending_secret_ops.push(PendingSecretOp::SetApiKey {
                name: key_env,
                value: key,
            });
        }

        let label = connection.label.clone();
        self.wizard = None;
        self.cancel_background();
        self.config
            .engine
            .llm
            .connections
            .insert(id.clone(), connection);
        self.config.engine.llm.active = id.clone();
        self.models.insert(id, wizard_models);
        self.llm_selected = self
            .llm_fields()
            .iter()
            .position(|field| *field == Field::LlmActive)
            .unwrap_or(0);
        self.dirty = true;
        self.status = format!("подключение «{label}» добавлено · s — сохранить");
    }

    pub(crate) fn request_delete(&mut self) {
        if self.config.engine.llm.connections.is_empty() {
            self.status = "нет подключения для удаления".into();
            return;
        }
        if self.config.engine.llm.connections.len() <= 1 {
            self.status = "нельзя удалить единственное подключение".into();
            return;
        }
        let Some(connection) = connection(&self.config) else {
            return;
        };
        self.confirm_delete = true;
        self.status = format!("удалить «{}»? Enter — да, Esc — отмена", connection.label);
    }

    pub(crate) fn delete_active(&mut self) {
        let id = self.config.engine.llm.active.clone();
        if let Some(connection) = self.config.engine.llm.connections.get(&id) {
            if connection.auth == puptr_core::config::AuthMethod::OAuth {
                // Удаляем токены из keyring только вместе с сохранением конфига (`s`),
                // чтобы выход без сохранения не сломал оставшееся подключение.
                self.pending_secret_ops
                    .push(PendingSecretOp::DeleteChatGptTokens {
                        name: connection.api_key_env.clone(),
                    });
            }
        }
        let removed = self.config.engine.llm.connections.remove(&id);
        self.config.engine.llm.active = self
            .config
            .engine
            .llm
            .connections
            .keys()
            .next()
            .cloned()
            .unwrap_or_default();
        self.models.remove(&id);
        if matches!(
            self.background.as_ref(),
            Some(Background::Models {
                target: DiscoveryTarget::Connection(target),
                ..
            }) if target == &id
        ) {
            self.background = None;
        }
        self.confirm_delete = false;
        self.dirty = true;
        self.status = removed
            .map(|connection| format!("подключение «{}» удалено · s — сохранить", connection.label))
            .unwrap_or_else(|| "подключение не найдено".into());
        self.ensure_models_loaded();
    }

    /// Клавиши мастера нового подключения.
    pub(crate) fn on_wizard_key(&mut self, key: KeyEvent) {
        let Some(step) = self.wizard.as_ref().map(|wizard| wizard.step) else {
            return;
        };

        match step {
            WizardStep::Provider => match key.code {
                KeyCode::Esc => self.close_wizard("добавление отменено"),
                KeyCode::Up | KeyCode::Char('k' | 'л') => {
                    if let Some(wizard) = self.wizard.as_mut() {
                        wizard.provider_index = wizard.provider_index.saturating_sub(1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j' | 'о') => {
                    if let Some(wizard) = self.wizard.as_mut() {
                        wizard.provider_index = (wizard.provider_index + 1)
                            .min(config::PROVIDERS.len().saturating_sub(1));
                    }
                }
                KeyCode::End => {
                    if let Some(wizard) = self.wizard.as_mut() {
                        wizard.provider_index = config::PROVIDERS.len().saturating_sub(1);
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => self.wizard_choose_provider(),
                _ => {}
            },
            WizardStep::WaitingLogin => match key.code {
                KeyCode::Esc => self.close_wizard("вход ChatGPT отменён"),
                KeyCode::Enter | KeyCode::Char(' ')
                    if self
                        .wizard
                        .as_ref()
                        .is_some_and(|wizard| wizard.error.is_some()) =>
                {
                    self.start_login();
                }
                KeyCode::Enter | KeyCode::Char(' ') => {}
                _ => {}
            },
            WizardStep::Endpoint | WizardStep::Key | WizardStep::ManualModel => match key.code {
                KeyCode::Esc => self.close_wizard("добавление отменено"),
                KeyCode::Enter => match step {
                    WizardStep::Endpoint => self.wizard_enter_endpoint(),
                    WizardStep::Key => self.wizard_enter_key(),
                    WizardStep::ManualModel => {
                        let model = self
                            .wizard
                            .as_ref()
                            .map(|wizard| wizard.buffer.trim().to_string())
                            .unwrap_or_default();
                        if model.is_empty() {
                            if let Some(wizard) = self.wizard.as_mut() {
                                wizard.error = Some("введите имя модели".into());
                            }
                        } else {
                            self.finish_wizard(model);
                        }
                    }
                    _ => {}
                },
                KeyCode::Backspace => {
                    if let Some(wizard) = self.wizard.as_mut() {
                        wizard.buffer.pop();
                    }
                }
                KeyCode::Char(ch) => {
                    if let Some(wizard) = self.wizard.as_mut() {
                        wizard.buffer.push(ch);
                    }
                }
                _ => {}
            },
            WizardStep::Models => match key.code {
                KeyCode::Esc => self.close_wizard("добавление отменено"),
                KeyCode::Up | KeyCode::Char('k' | 'л') => {
                    if let Some(wizard) = self.wizard.as_mut() {
                        wizard.model_index = wizard.model_index.saturating_sub(1);
                    }
                }
                KeyCode::Down | KeyCode::Char('j' | 'о') => {
                    let len = self
                        .wizard
                        .as_ref()
                        .map(|wizard| wizard.model_options().len())
                        .unwrap_or(0);
                    if let Some(wizard) = self.wizard.as_mut() {
                        wizard.model_index = (wizard.model_index + 1).min(len.saturating_sub(1));
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => self.wizard_model_chosen(),
                _ => {}
            },
        }
    }
}
