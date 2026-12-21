//! # puptr-daemon — резидентный демон
//!
//! Живёт с момента входа в систему и держит то, что делает перевод быстрым:
//!
//! * **тёплый HTTP-клиент** — TLS-соединения уже установлены, поэтому нет
//!   рукопожатия на 100–300 мс при каждом нажатии хоткея;
//! * **LRU-кэш** переводов — повтор фразы отдаётся мгновенно;
//! * **определитель языка** — модели языка тяжёлые, поэтому живут здесь,
//!   а не в клиенте, который запускается на каждый хоткей;
//! * **горячая перезагрузка конфига** — перед каждым запросом сверяем время
//!   изменения `config.toml` и, если файл поменяли, перечитываем его.
//!
//! Слушает Unix-сокет `$XDG_RUNTIME_DIR/puptr.sock`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use tokio::io::AsyncReadExt;
use tokio::net::UnixStream;
use tracing::{info, warn};

use puptr_core::Request;
use puptr_core::cache::{Key, RecentTranslation, RecentTranslations, TranslationCache};
use puptr_core::config::{self, Config};
use puptr_core::engine::{self, Registry};
use puptr_core::ipc::{self, Req, Resp};
use puptr_core::lang::{Detector, Lang};

mod socket;

/// Общее состояние демона: всё, что дорого создавать на каждый запрос.
struct State {
    /// Один HTTP-клиент на всё: он держит **пул соединений** (keep-alive),
    /// поэтому повторные запросы не платят за TLS-рукопожатие.
    http: reqwest::Client,
    /// Набор движков. Пересобирается при изменении конфига, поэтому под
    /// замком и в `Arc` — чтобы не держать блокировку во время запроса.
    registry: RwLock<Arc<Registry>>,
    cache: TranslationCache,
    recent: RecentTranslations,
    /// Конфиг под замком: его можно перечитать на ходу.
    config: RwLock<Config>,
    /// Определитель языка. Пересоздаётся только при смене родного языка.
    detector: RwLock<Detector>,
    /// Время изменения файла конфига на момент последнего чтения.
    config_mtime: Mutex<Option<SystemTime>>,
    /// Номер действующих настроек. Входит в ключ кэша, поэтому результат,
    /// начатый до перезагрузки конфига, не подменит перевод нового профиля.
    revision: AtomicU64,
}

/// Перечитать конфиг, если файл изменился.
///
/// Почему так, а не «слежение за файлом»: `stat` перед запросом стоит
/// микросекунды и не требует ни отдельного потока, ни прав на inotify.
/// Хоткеи нажимают редко, поэтому проверки на запрос более чем достаточно.
fn refresh_config(state: &State) {
    let path = config::config_path();
    let current = std::fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok();

    let mut last = state.config_mtime.lock().unwrap();
    if *last == current {
        return;
    }
    match Config::load_from(&path) {
        Ok(new_config) => {
            // Время фиксируем только после успешного разбора: иначе
            // незаконченная правка в редакторе заморозила бы повторы до
            // следующего изменения файла.
            // Следующий клиент не должен увидеть новое mtime до того, как
            // перестроены движки и инвалидированы оба кэша.
            apply_config(state, new_config);
            *last = current;
        }
        Err(err) => warn!("не удалось перечитать конфиг: {err:#}"),
    }
}

/// Применить уже разобранный конфиг целиком.
///
/// Отдельная функция нужна, чтобы регрессии проверяли смену настроек без
/// подмены глобального `XDG_CONFIG_HOME` у параллельных тестов.
fn apply_config(state: &State, new_config: Config) {
    let new_native = new_config.general.native_lang.clone();
    let new_enabled = new_config.general.enabled_languages.clone();
    let (old_native, old_enabled) = {
        let current = state.config.read().unwrap();
        (
            current.general.native_lang.clone(),
            current.general.enabled_languages.clone(),
        )
    };

    if new_native != old_native || new_enabled != old_enabled {
        match Detector::with_languages(&new_native, &new_enabled) {
            Some(detector) => *state.detector.write().unwrap() = detector,
            None => warn!("набор языков некорректен — оставляю прежний детектор"),
        }
    }

    // Движки тоже могли измениться (адрес API, модель, стиль).
    // Клиент переиспользуем: пул соединений не теряется.
    let rebuilt = Arc::new(Registry::with_config(state.http.clone(), &new_config));

    *state.config.write().unwrap() = new_config;
    *state.registry.write().unwrap() = rebuilt;
    // Сначала меняем ревизию, потом чистим кэш: запрос, начатый до смены,
    // не должен успеть записать результат старого профиля. Если он всё же
    // попадёт в кэш между этими шагами, очистка его уберёт.
    state.revision.fetch_add(1, Ordering::SeqCst);
    state.cache.clear();
    state.recent.clear();
    info!("конфиг перечитан");
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();

    let path = ipc::socket_path();
    let Some(socket) = socket::DaemonSocket::bind(&path).await? else {
        info!("демон уже запущен");
        return Ok(());
    };

    // Старые версии сохраняли полный перевод в runtime-файле. После
    // перезапуска любые ссылки на прежнюю память всё равно недействительны.
    let _ = std::fs::remove_file(path.with_file_name("puptr-last-translation.json"));
    let popup_state = path.with_file_name("puptr-popup.state");
    if std::fs::read_to_string(&popup_state).is_ok_and(|raw| !raw.starts_with("v2\n")) {
        let _ = std::fs::remove_file(popup_state);
    }

    let config = Config::load()?;
    let detector = Detector::with_languages(
        &config.general.native_lang,
        &config.general.enabled_languages,
    )
    .with_context(|| {
        format!(
            "родной язык «{}» не поддерживается детектором",
            config.general.native_lang
        )
    })?;

    info!("демон слушает {}", path.display());

    let initial_mtime = std::fs::metadata(config::config_path())
        .and_then(|meta| meta.modified())
        .ok();

    let http = engine::http_client();
    let registry = Arc::new(Registry::with_config(http.clone(), &config));

    let state = Arc::new(State {
        http,
        registry: RwLock::new(registry),
        cache: TranslationCache::new(1024),
        recent: RecentTranslations::default(),
        config: RwLock::new(config),
        detector: RwLock::new(detector),
        config_mtime: Mutex::new(initial_mtime),
        revision: AtomicU64::new(0),
    });

    let mut cleanup = tokio::time::interval(std::time::Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = cleanup.tick() => { state.recent.prune(); state.cache.prune(); },
            accepted = socket.listener.accept() => {
                let (stream, _addr) = accepted.context("не удалось принять соединение")?;
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    if let Err(err) = handle(stream, state).await {
                        warn!("запрос не обработан: {err:#}");
                    }
                });
            }
            _ = shutdown_signal() => {
                info!("получен сигнал, выходим");
                break;
            }
        }
    }

    Ok(())
}

/// Ждём сигнал остановки: Ctrl+C (ручной запуск) или SIGTERM (systemd).
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = match signal(SignalKind::terminate()) {
        Ok(stream) => stream,
        Err(_) => {
            // Не смогли подписаться — останется только Ctrl+C.
            let _ = tokio::signal::ctrl_c().await;
            return;
        }
    };

    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}

async fn handle(mut stream: UnixStream, state: Arc<State>) -> Result<()> {
    // Перед каждым запросом — шанс подхватить новые настройки из TUI.
    refresh_config(&state);

    let request: Req = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        ipc::read_frame(&mut stream),
    )
    .await
    .context("клиент не прислал запрос вовремя")??;
    let Some(response) = dispatch_connected(request, &state, &mut stream).await? else {
        return Ok(());
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        ipc::write_frame(&mut stream, &response),
    )
    .await
    .context("клиент не читает ответ")??;
    Ok(())
}

async fn dispatch_connected(
    request: Req,
    state: &State,
    stream: &mut UnixStream,
) -> Result<Option<Resp>> {
    // Один кадр на соединение. Клиент держит его открытым до ответа;
    // при закрытии прекращаем фолбэк и освобождаем сетевой запрос.
    let mut extra = [0];
    tokio::select! {
        biased;
        disconnected = stream.read(&mut extra) => {
            match disconnected? {
                0 => Ok(None),
                _ => bail!("ожидалось одно сообщение на соединение"),
            }
        }
        response = dispatch(request, state) => Ok(Some(response)),
    }
}

async fn dispatch(request: Req, state: &State) -> Resp {
    match request {
        Req::Ping => Resp::Pong {
            version: env!("CARGO_PKG_VERSION").to_string(),
        },
        Req::Detect { text } => {
            let detector = state.detector.read().unwrap();
            let assessment = detector.assess(&text);
            let native = assessment
                .language
                .as_ref()
                .is_some_and(|lang| lang.code() == detector.native());
            let lang = assessment.language.map(|lang| lang.code().to_string());
            Resp::Detected { lang, native }
        }
        Req::Recall { token } => match state
            .recent
            .get(&token, state.revision.load(Ordering::SeqCst))
        {
            Some(hit) => Resp::Smart {
                translated: hit.translated,
                native: false,
                target: hit.target,
                source: hit.source,
                engine: hit.engine,
                recall_token: None,
            },
            None => Resp::CacheMiss,
        },
        Req::Smart { text } => {
            let revision = state.revision.load(Ordering::SeqCst);
            match smart(state, text).await {
                Ok((translated, native, target, source, engine)) => {
                    let recall_token = if state.revision.load(Ordering::SeqCst) == revision {
                        state
                            .recent
                            .put(
                                RecentTranslation {
                                    translated: translated.clone(),
                                    target: target.clone(),
                                    source: source.clone(),
                                    engine: engine.clone(),
                                },
                                revision,
                            )
                            .ok()
                    } else {
                        None
                    };
                    Resp::Smart {
                        translated,
                        native,
                        target,
                        source,
                        engine,
                        recall_token,
                    }
                }
                Err(err) => Resp::Error {
                    message: format!("{err:#}"),
                },
            }
        }
        Req::Translate {
            text,
            from,
            to,
            engine,
        } => match translate(state, text, from, to, engine).await {
            Ok((translated, engine)) => Resp::Ok {
                text: translated,
                engine,
            },
            Err(err) => Resp::Error {
                message: format!("{err:#}"),
            },
        },
    }
}

/// Умный перевод: сами решаем направление по языку текста.
///
/// * родной текст → переводим на язык сочинения (клиент вставит в строку);
/// * чужой текст  → переводим на язык чтения (клиент покажет облачком).
///
/// Возвращаем ещё и определённый язык-источник: облачку полезно показать
/// «с какого языка» был перевод.
async fn smart(
    state: &State,
    text: String,
) -> Result<(String, bool, String, Option<String>, String)> {
    let (native, target, source) = {
        let detector = state.detector.read().unwrap();
        let config = state.config.read().unwrap();
        let assessment = detector.assess(&text);
        let native = assessment.auto_insert;
        // Низкую оценку нельзя показывать в шапке как установленный факт.
        // Переводчик по-прежнему получает from=auto и сам видит оригинал.
        let source = if assessment.confident {
            assessment.language.map(|lang| lang.code().to_string())
        } else {
            None
        };
        let target = if assessment.compose {
            config.general.compose_lang.clone()
        } else {
            config.general.read_lang.clone()
        };
        (native, target, source)
    };

    let (translated, engine) = translate(state, text, "auto".into(), target.clone(), None).await?;
    Ok((translated, native, target, source, engine))
}

/// Перевести текст: сначала кэш, затем движки по порядку (роутинг/фолбэк).
async fn translate(
    state: &State,
    text: String,
    from: String,
    to: String,
    engine: Option<String>,
) -> Result<(String, String)> {
    if text.trim().is_empty() {
        bail!("пустой текст");
    }

    // Если движок задан явно — только он; иначе порядок из конфига.
    let order = match engine {
        Some(id) => vec![id],
        None => state.config.read().unwrap().engine.order.clone(),
    };
    // Снимок ревизии вместе с порядком движков: результат старого профиля
    // останется под старым ключом и не попадёт в новый.
    let revision = state.revision.load(Ordering::SeqCst);

    let request = Request::new(text.clone(), Lang::new(from.clone()), Lang::new(to.clone()));
    let mut last_error = None;

    // Берём снимок набора движков, чтобы не держать блокировку во время
    // сетевого запроса: `Arc` дешёвый, движки внутри неизменяемы.
    let registry = state.registry.read().unwrap().clone();
    let budget = engine::TranslationBudget::default();

    for id in &order {
        if budget.exhausted() {
            bail!("исчерпан общий бюджет перевода");
        }
        let key = Key::new(id, &from, &to, &text, revision);

        // Кэш проверяем до сети — повтор отдаётся мгновенно.
        if let Some(hit) = state.cache.get(&key) {
            info!("кэш: {id} {from}→{to}");
            return Ok((hit, id.clone()));
        }

        let Some(engine) = registry.get(id) else {
            last_error = Some(anyhow::anyhow!("движок «{id}» не найден"));
            continue;
        };

        match budget.run(engine, &request).await {
            Ok(translated) => {
                info!("{id}: {from}→{to}");
                // Пока шёл запрос, настройки могли смениться. Результат старого
                // профиля нельзя класть под новый ключ (даже под старым номером
                // он только занимал бы место до следующей очистки).
                if state.revision.load(Ordering::SeqCst) == revision {
                    state.cache.put(key, translated.clone());
                }
                return Ok((translated, id.clone()));
            }
            Err(err) => {
                warn!("движок «{id}» не смог: {err}");
                last_error = Some(err.into());
            }
        }
    }

    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("нет доступных движков")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use puptr_core::engine::Engine;
    use std::{
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };
    use tokio::{sync::Notify, time::Instant};

    struct FakeEngine {
        id: &'static str,
        pending: bool,
        started: Arc<Notify>,
        cancelled: Arc<AtomicBool>,
    }

    struct Cancelled(Arc<AtomicBool>);
    impl Drop for Cancelled {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait::async_trait]
    impl Engine for FakeEngine {
        fn id(&self) -> &'static str {
            self.id
        }
        async fn translate(&self, _: &Request) -> puptr_core::Result<String> {
            let _cancelled = Cancelled(self.cancelled.clone());
            self.started.notify_one();
            if self.pending {
                std::future::pending::<()>().await;
            }
            Ok("готово".into())
        }
    }

    fn state(started: Arc<Notify>, cancelled: Arc<AtomicBool>) -> State {
        let mut registry = Registry::new();
        registry.register(Box::new(FakeEngine {
            id: "google",
            pending: true,
            started,
            cancelled,
        }));
        registry.register(Box::new(FakeEngine {
            id: "mozhi",
            pending: false,
            started: Arc::default(),
            cancelled: Arc::default(),
        }));
        let config = Config {
            engine: config::EngineSection {
                default: "google".into(),
                order: vec!["google".into(), "mozhi".into()],
                ..Default::default()
            },
            ..Default::default()
        };
        State {
            http: engine::http_client(),
            registry: RwLock::new(Arc::new(registry)),
            cache: TranslationCache::new(16),
            recent: RecentTranslations::default(),
            detector: RwLock::new(Detector::new("ru").unwrap()),
            config: RwLock::new(config),
            config_mtime: Mutex::new(None),
            revision: AtomicU64::new(0),
        }
    }

    fn request() -> Req {
        Req::Translate {
            text: "hello".into(),
            from: "en".into(),
            to: "ru".into(),
            engine: None,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn daemon_uses_fallback_after_short_mt_timeout() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let state = state(Arc::default(), cancelled.clone());
        let start = Instant::now();
        let response = dispatch(request(), &state).await;
        assert!(
            matches!(response, Resp::Ok { text, engine } if text == "готово" && engine == "mozhi")
        );
        assert_eq!(start.elapsed(), engine::MT_TIMEOUT);
        assert!(cancelled.load(Ordering::SeqCst));
        assert_eq!(state.cache.len(), 1);

        // Запрошенный явно резервный движок должен вернуть тот же результат
        // из кэша и не потерять происхождение перевода.
        let cached = dispatch(
            Req::Translate {
                text: "hello".into(),
                from: "en".into(),
                to: "ru".into(),
                engine: Some("mozhi".into()),
            },
            &state,
        )
        .await;
        assert!(
            matches!(cached, Resp::Ok { text, engine } if text == "готово" && engine == "mozhi")
        );
        assert_eq!(
            start.elapsed(),
            engine::MT_TIMEOUT,
            "кэш не должен ждать сеть"
        );
    }

    #[test]
    fn config_reload_drops_cached_translations_of_the_old_profile() {
        let state = state(Arc::default(), Arc::default());
        state.cache.put(
            Key::new("llm", "en", "ru", "hello", 0),
            "старый стиль".into(),
        );
        let mut changed = Config::default();
        let preset = puptr_core::config::provider_preset("openai").unwrap();
        let mut connection = puptr_core::config::LlmConnection::from_preset(preset);
        connection.model = "another-model".into();
        changed
            .engine
            .llm
            .connections
            .insert(preset.id.into(), connection);
        changed.engine.llm.active = preset.id.into();

        apply_config(&state, changed);

        assert_eq!(state.revision.load(Ordering::SeqCst), 1);
        assert!(
            state.cache.is_empty(),
            "старые переводы не должны пережить смену модели"
        );
        assert_eq!(
            state
                .config
                .read()
                .unwrap()
                .engine
                .llm
                .active_connection()
                .unwrap()
                .model,
            "another-model"
        );
    }

    #[tokio::test]
    async fn client_disconnect_cancels_engine_without_waiting_for_timeout() {
        let started = Arc::new(Notify::new());
        let cancelled = Arc::new(AtomicBool::new(false));
        let state = state(started.clone(), cancelled.clone());
        let (mut server, client) = UnixStream::pair().unwrap();
        let task = tokio::spawn(async move {
            let result = dispatch_connected(request(), &state, &mut server).await;
            assert!(
                state.cache.is_empty(),
                "отменённый запрос не запускает резервный движок"
            );
            result
        });
        tokio::time::timeout(Duration::from_secs(2), started.notified())
            .await
            .unwrap();
        drop(client);
        let result = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(result.is_none());
        assert!(cancelled.load(Ordering::SeqCst));
    }
}
