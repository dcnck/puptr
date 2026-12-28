//! # puptr — зонтичный CLI
//!
//! Единая точка входа. Работают `detect`, `translate`, `engines`, `ping`,
//! `smart` и `daemon`; `tui` и `popup` — заглушки под будущие фазы.
//!
//! Горячий путь — команда `smart`: её вызывает Hyprland по хоткею. Она
//! читает выделение, определяет направление перевода и общается с демоном.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(unix)]
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
#[cfg(unix)]
use std::process::Command as Proc;
#[cfg(unix)]
use std::process::Stdio;
#[cfg(unix)]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

use puptr_core::config::Config;
use puptr_core::engine::{self, Registry, Request};
#[cfg(unix)]
use puptr_core::instance::InstanceGuard;
#[cfg(unix)]
use puptr_core::ipc::{self, Req, Resp};
use puptr_core::lang::Lang;
#[cfg(unix)]
use puptr_platform::{Linux, Platform, SelectionSnapshot, can_paste_text};

#[cfg(windows)]
mod desktop;

#[derive(Parser)]
#[command(name = "puptr", version, long_about = None)]
#[cfg_attr(unix, command(about = "Перевод налету для Hyprland/Omarchy."))]
#[cfg_attr(not(unix), command(about = "Перевод выделенного текста налету."))]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Умный перевод выделенного (цель хоткея)
    #[cfg(unix)]
    Smart,
    /// Фоновый режим: глобальный хоткей переводит выделенный текст (с безопасной автовставкой родного)
    #[cfg(windows)]
    Desktop {
        /// Глобальный хоткей перевода выделенного текста (по умолчанию из config.toml, иначе Alt+X)
        #[arg(long)]
        hotkey: Option<String>,
        /// Глобальный хоткей перевода буфера обмена (по умолчанию из config.toml, иначе Ctrl+Alt+C)
        #[arg(long)]
        clipboard_hotkey: Option<String>,
        /// Отключить автоматическую вставку родного текста (всегда показывать облачко)
        #[arg(long)]
        no_auto_insert: bool,
        /// Запустить в фоне без консольного окна (со значком в системном трее)
        #[arg(long)]
        background: bool,
        /// Печатать диагностику этапов в stderr (без текста перевода)
        #[arg(long)]
        verbose: bool,
    },
    /// Перевести обычный буфер обмена (для TUI, где выделение недоступно)
    #[cfg(unix)]
    Clipboard,
    /// Определить язык текста
    Detect {
        /// Текст; без аргумента читается из stdin
        text: Option<String>,
    },
    /// Перевести текст в stdout
    Translate {
        /// Текст; без аргумента читается из stdin
        text: Option<String>,
        /// Язык-источник ("auto" — определить автоматически)
        #[arg(short, long, default_value = "auto")]
        from: String,
        /// Язык перевода
        #[arg(short, long, default_value = "ru")]
        to: String,
        /// Идентификатор движка (по умолчанию — порядок из конфига)
        #[arg(short, long)]
        engine: Option<String>,
        /// Идти через демон (тёплые соединения и кэш) вместо прямого вызова
        #[cfg(unix)]
        #[arg(long)]
        daemon: bool,
    },
    /// Выбрать язык перевода (без перевода текста)
    #[cfg(unix)]
    Pick {
        /// Что менять: `compose` — язык для перевода с родного,
        /// `read` — язык для перевода чужого текста
        #[arg(default_value = "compose")]
        field: String,
    },
    /// Показать список доступных движков
    Engines,
    /// Ключи API в системном хранилище секретов
    Key {
        #[command(subcommand)]
        action: KeyAction,
    },
    /// Проверить, отвечает ли демон
    #[cfg(unix)]
    Ping,
    /// Запустить резидентный демон (в текущем процессе)
    #[cfg(unix)]
    Daemon,
    /// Интерфейс настроек
    #[cfg_attr(windows, command(alias = "settings"))]
    Tui,
    /// Проверить и установить обновление puptr с GitHub Releases (с проверкой SHA-256)
    #[cfg(windows)]
    Update {
        /// Только проверить наличие новой версии, без скачивания и установки
        #[arg(long)]
        check: bool,
    },
    /// Показать облачко (фаза 4)
    #[cfg(unix)]
    Popup {
        /// Текст; без аргумента читается из stdin
        text: Option<String>,
    },
}

#[derive(Subcommand)]
enum KeyAction {
    /// Сохранить ключ (значение читается из stdin)
    Set {
        /// Имя ключа — как в настройке «LLM: переменная с ключом API»
        name: String,
    },
    /// Проверить, сохранён ли ключ (значение не показывается)
    Status {
        /// Имя ключа
        name: String,
    },
    /// Удалить ключ
    Delete {
        /// Имя ключа
        name: String,
    },
}

#[cfg(unix)]
#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command.unwrap_or(Command::Smart) {
        Command::Smart => smart().await,
        Command::Clipboard => translate_clipboard().await,
        Command::Detect { text } => detect(read_text(text)?).await,
        Command::Translate {
            text,
            from,
            to,
            engine,
            daemon,
        } => translate(read_text(text)?, from, to, engine, daemon).await,
        Command::Engines => list_engines(),
        Command::Key { action } => keys(action),
        Command::Pick { field } => show_pick(&field),
        Command::Ping => ping().await,
        Command::Daemon => run_daemon_inline().await,
        Command::Tui => run_tui_inline(),
        Command::Popup { text } => {
            let shown = read_text(text)?;
            let target = Config::load()?.general.read_lang;
            show_popup(&shown, &shown, &target, None, "")
        }
    }
}

#[cfg(windows)]
fn should_attach_parent_console(args: &[std::ffi::OsString]) -> bool {
    let Some(first) = args.first() else {
        // Двойной клик по puptr.exe (без аргументов) никогда не трогает консоль.
        return false;
    };
    if args.len() == 1
        && (first.eq_ignore_ascii_case("settings") || first.eq_ignore_ascii_case("tui"))
    {
        return false;
    }
    true
}

#[cfg(windows)]
fn attach_parent_console_if_needed() {
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetStdHandle,
    };

    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if !should_attach_parent_console(&args) {
        return;
    }

    fn is_valid_std_handle(h: HANDLE) -> bool {
        // SAFETY: GetFileType безопасен для проверки валидности стандартного дескриптора.
        !h.is_null() && h != INVALID_HANDLE_VALUE && unsafe { GetFileType(h) != FILE_TYPE_UNKNOWN }
    }

    // Сохраняем все уже перенаправленные дескрипторы (pipe stdin, > out.txt, 2> err.txt),
    // чтобы AttachConsole не затёр их консолью родителя.
    // SAFETY: GetStdHandle / SetStdHandle безопасны без владения дескрипторами.
    unsafe {
        let orig_in = GetStdHandle(STD_INPUT_HANDLE);
        let orig_out = GetStdHandle(STD_OUTPUT_HANDLE);
        let orig_err = GetStdHandle(STD_ERROR_HANDLE);
        let valid_in = is_valid_std_handle(orig_in);
        let valid_out = is_valid_std_handle(orig_out);
        let valid_err = is_valid_std_handle(orig_err);
        if valid_in && valid_out && valid_err {
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            if valid_in {
                SetStdHandle(STD_INPUT_HANDLE, orig_in);
            }
            if valid_out {
                SetStdHandle(STD_OUTPUT_HANDLE, orig_out);
            }
            if valid_err {
                SetStdHandle(STD_ERROR_HANDLE, orig_err);
            }
        }
    }
}

#[cfg(not(unix))]
fn main() -> Result<()> {
    #[cfg(windows)]
    attach_parent_console_if_needed();

    let cli = Cli::parse();
    let Some(command) = cli.command else {
        #[cfg(windows)]
        {
            if puptr_platform::windows::SingleInstanceGuard::is_already_running() {
                return puptr_gui::run();
            }
            return desktop::run(None, None, false, false, false);
        }
        #[cfg(not(windows))]
        {
            <Cli as clap::CommandFactory>::command().print_help()?;
            println!();
            return Ok(());
        }
    };
    match command {
        #[cfg(windows)]
        Command::Desktop {
            hotkey,
            clipboard_hotkey,
            no_auto_insert,
            background,
            verbose,
        } => desktop::run(
            hotkey.as_deref(),
            clipboard_hotkey.as_deref(),
            no_auto_insert,
            background,
            verbose,
        ),
        Command::Detect { text } => {
            let text = read_text(text)?;
            run_async(detect(text))
        }
        Command::Translate {
            text,
            from,
            to,
            engine,
        } => {
            let text = read_text(text)?;
            run_async(translate_direct(text, from, to, engine))
        }
        Command::Engines => list_engines(),
        Command::Key { action } => keys(action),
        Command::Tui => run_tui_inline(),
        #[cfg(windows)]
        Command::Update { check } => run_async(update_windows(check)),
    }
}

#[cfg(windows)]
async fn update_windows(check_only: bool) -> Result<()> {
    let client = engine::http_client();
    let info = puptr_core::update::check_latest(&client)
        .await
        .map_err(anyhow::Error::msg)
        .context("не удалось проверить обновления")?;

    if info.no_releases_yet {
        println!(
            "puptr v{}: релизы на GitHub пока не опубликованы ({}).",
            info.current_version, info.release_url
        );
        return Ok(());
    }

    if !info.has_update {
        println!(
            "puptr v{}: установлена последняя версия.",
            info.current_version
        );
        return Ok(());
    }

    println!(
        "Доступно обновление: v{} → v{} ({})",
        info.current_version, info.latest_version, info.release_url
    );
    if check_only {
        return Ok(());
    }

    let checksums = info
        .checksums_asset
        .as_ref()
        .context("в релизе отсутствует SHA256SUMS.txt — обновление отменено")?;

    let install_kind = puptr_platform::windows_update::detect_install_kind()?;
    let stage_dir = puptr_platform::windows_update::update_staging_dir();

    match install_kind {
        puptr_platform::windows_update::InstallKind::InnoInstaller(_) => {
            let asset = info.setup_asset.as_ref().with_context(|| {
                format!(
                    "в релизе v{} нет установщика Windows x64 — скачайте вручную: {}",
                    info.latest_version, info.release_url
                )
            })?;
            let dest = stage_dir.join(&asset.name);
            println!("Скачивание и проверка SHA-256 ({})…", asset.name);
            puptr_core::update::download_verified(&client, asset, checksums, &dest)
                .await
                .map_err(anyhow::Error::msg)?;
            println!("Запуск тихого обновления…");
            puptr_platform::windows_update::launch_silent_setup(&dest)?;
        }
        puptr_platform::windows_update::InstallKind::Portable(dir) => {
            let asset = info.portable_asset.as_ref().with_context(|| {
                format!(
                    "в релизе v{} нет portable-архива Windows x64 — скачайте вручную: {}",
                    info.latest_version, info.release_url
                )
            })?;
            let dest = stage_dir.join(&asset.name);
            println!("Скачивание и проверка SHA-256 ({})…", asset.name);
            puptr_core::update::download_verified(&client, asset, checksums, &dest)
                .await
                .map_err(anyhow::Error::msg)?;
            println!("Применение обновления в {}…", dir.display());
            puptr_platform::windows_update::launch_portable_swap(&dest, &dir)?;
        }
    }

    println!("Обновление запущено; puptr автоматически перезапустится в системном трее.");
    Ok(())
}

#[cfg(not(unix))]
fn run_async<F: std::future::Future<Output = Result<()>>>(fut: F) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(fut)
}

// ── Горячий путь ────────────────────────────────────────────────────

/// Умный перевод выделенного текста.
///
/// Решение о направлении принимает **демон** (там живёт детектор языка):
/// родной текст → вставить перевод в активное окно, чужой → показать облачко.
#[cfg(unix)]
async fn smart() -> Result<()> {
    let platform = Linux::new();
    // Не ставим в очередь отложенную печать: повтор во время перевода
    // игнорируется, а не создаёт второй сетевой запрос и вторую вставку.
    let Some(_guard) =
        InstanceGuard::try_acquire(&ipc::socket_path().with_file_name("puptr-smart.lock"))
            .context("не удалось заблокировать параллельный перевод")?
    else {
        return Ok(());
    };
    let Some(mut selection) = SelectionSnapshot::capture(&platform) else {
        platform.notify("Перевод", "Нет выделенного текста");
        return Ok(());
    };
    let original = selection.text.clone();
    let window = selection.window_address().map(str::to_string);

    // Закрытие уже показанного перевода не зависит от сети и демона.
    if close_matching_popup(&original) {
        return Ok(());
    }

    // TUI с захватом мыши (например, OpenCode) может не обновлять primary
    // selection. Повтор того же текста в том же окне сразу после вставки
    // не переводим заново, но и не оставляем пользователя без результата:
    // показываем сохранённый перевод в облачке.
    if let Some(last) = stale_last(&original, window.as_deref()) {
        let cached = match last.recall_token {
            Some(token) => ipc::call(Req::Recall { token }).await.ok(),
            None => None,
        };
        if let Some(Resp::Smart {
            translated,
            target,
            source,
            engine,
            ..
        }) = cached
        {
            let copied = platform.clipboard_set(&translated).is_ok();
            show_popup_again(&original, &translated, &target, source.as_deref(), &engine)?;
            platform.notify(
                "Автовставка пропущена",
                if copied { "Повторная автовставка пропущена. Перевод показан и скопирован." }
                else { "Повторная автовставка пропущена. Перевод показан, но скопировать его не удалось." },
            );
        } else {
            platform.notify(
                "Автовставка пропущена",
                "Повторная автовставка пропущена. Кэш истёк или настройки изменились. \
                 Выделите текст заново и повторите после короткой паузы.",
            );
        }
        return Ok(());
    }

    let response = call_daemon(Req::Smart {
        text: original.clone(),
    })
    .await?;
    let (translated, native, target, source, engine, recall_token) = match response {
        Resp::Smart {
            translated,
            native,
            target,
            source,
            engine,
            recall_token,
        } => (translated, native, target, source, engine, recall_token),
        Resp::Error { message } => {
            platform.notify("Перевод не удался", &message);
            bail!("{message}");
        }
        other => bail!("неожиданный ответ демона: {other:?}"),
    };

    if native {
        let fallback_reason = if !layout_matches(&original, &translated) {
            Some("Переводчик изменил структуру строк или списка. Автовставка отменена.".to_string())
        } else {
            match guarded_insert(&platform, &translated, || {
                selection.still_current(&platform)
            }) {
                Ok(true) => None,
                Ok(false) => Some(
                    "Контекст ввода изменился, недоступен или текст содержит управляющие символы."
                        .into(),
                ),
                // После ошибки ввода нельзя пробовать другой способ: часть событий
                // уже могла попасть в приложение. Показываем результат без повтора.
                Err(err) => Some(format!("Не удалось безопасно вставить перевод: {err}")),
            }
        };
        if let Some(reason) = fallback_reason {
            remember_last(window.as_deref(), &original, false, None);
            let copied = platform.clipboard_set(&translated).is_ok();
            show_popup(&original, &translated, &target, source.as_deref(), &engine)?;
            platform.notify(
                "Перевод готов",
                &format!(
                    "{reason} Перевод показан в облачке{}.",
                    if copied {
                        " и скопирован"
                    } else {
                        ""
                    }
                ),
            );
        } else {
            remember_last(window.as_deref(), &original, true, recall_token.as_deref());
            platform.notify(&format!("Перевод → {target}"), &translated);
        }
    } else {
        remember_last(window.as_deref(), &original, false, None);
        // Чужой текст: кладём перевод в буфер и показываем облачко у курсора.
        platform.clipboard_set(&translated)?;
        show_popup(&original, &translated, &target, source.as_deref(), &engine)?;
    }

    println!("{translated}");
    Ok(())
}

/// Перевод обычного буфера обмена.
///
/// Нужен для TUI (OpenCode и подобных), которые перехватывают мышь и не
/// обновляют primary selection. Пользователь копирует текст любым способом,
/// затем вызывает `puptr clipboard`; результат показывается облачком и
/// остаётся в буфере для вставки.
#[cfg(unix)]
async fn translate_clipboard() -> Result<()> {
    let platform = Linux::new();
    let Some(text) = platform.clipboard() else {
        platform.notify("Перевод", "Буфер обмена пуст");
        return Ok(());
    };
    if text.trim().is_empty() {
        platform.notify("Перевод", "В буфере нет текста");
        return Ok(());
    }

    let response = call_daemon(Req::Smart { text: text.clone() }).await?;
    let (translated, _native, target, source, engine) = match response {
        Resp::Smart {
            translated,
            native,
            target,
            source,
            engine,
            ..
        } => (translated, native, target, source, engine),
        Resp::Error { message } => {
            platform.notify("Перевод не удался", &message);
            bail!("{message}");
        }
        other => bail!("неожиданный ответ демона: {other:?}"),
    };

    platform.clipboard_set(&translated).ok();
    show_popup(&text, &translated, &target, source.as_deref(), &engine)?;
    println!("{translated}");
    Ok(())
}

#[cfg(unix)]
fn guarded_insert(
    platform: &impl Platform,
    text: &str,
    mut still_current: impl FnMut() -> bool,
) -> Result<bool> {
    if text.trim().is_empty() || !can_paste_text(text) || !still_current() {
        return Ok(false);
    }
    platform.clipboard_set(text)?;
    // Пока запускался wl-copy, clipboard мог перехватить другой владелец.
    // Проверка primary не является проверкой обычного буфера.
    if platform.clipboard().as_deref() != Some(text) || !still_current() {
        return Ok(false);
    }
    platform.paste()?;
    Ok(true)
}

/// Не заменяем исходный черновик ответом, потерявшим абзацы или маркеры.
/// Это проверка plain text, не восстановление HTML/RTF или Markdown-парсер.
#[cfg(any(unix, windows, test))]
pub(crate) fn layout_matches(original: &str, translated: &str) -> bool {
    fn structure(line: &str) -> (&str, &str, bool) {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let content = line.trim_start_matches([' ', '\t']);
        let indent = &line[..line.len() - content.len()];
        let marker = if let Some((marker, _)) = content.split_once([' ', '\t']) {
            if matches!(marker, "*" | "-" | "+" | "•" | ">" | "#" | "##" | "###")
                || marker.strip_suffix(['.', ')']).is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|ch| ch.is_ascii_digit())
                })
            {
                marker
            } else {
                ""
            }
        } else {
            ""
        };
        (indent, marker, content.trim().is_empty())
    }
    let mut source = original.split('\n');
    let mut result = translated.split('\n');
    loop {
        match (source.next(), result.next()) {
            (None, None) => return true,
            (Some(left), Some(right)) if structure(left) == structure(right) => {}
            _ => return false,
        }
    }
}

// ── Общение с демоном ───────────────────────────────────────────────

/// Отправить запрос демону, при необходимости подняв его.
#[cfg(unix)]
async fn call_daemon(request: Req) -> Result<Resp> {
    let mut stream = match ipc::connect().await {
        Ok(stream) => stream,
        Err(err) if daemon_is_absent(&err) => {
            spawn_daemon()?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            loop {
                match ipc::connect().await {
                    Ok(stream) => break stream,
                    Err(err)
                        if daemon_is_absent(&err) && tokio::time::Instant::now() < deadline =>
                    {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    Err(err) => return Err(err).context("не удалось подключиться к демону"),
                }
            }
        }
        Err(err) => return Err(err).context("не удалось подключиться к демону"),
    };
    // После отправки неизвестно, успел ли сервис выполнить перевод.
    // Повтор мог бы создать второй платный запрос и лишний демон.
    ipc::exchange(&mut stream, &request)
        .await
        .context("ошибка запроса к демону (без автоматического повтора)")
}

#[cfg(unix)]
fn daemon_is_absent(err: &puptr_core::CoreError) -> bool {
    matches!(err, puptr_core::CoreError::Io(err)
        if matches!(err.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused))
}

#[cfg(unix)]
fn close_matching_popup(original: &str) -> bool {
    if let Some((pid, shown)) = read_popup_state() {
        if shown == text_hash(original) && process_alive(pid) {
            close_popup(pid);
            return true;
        }
    }
    false
}

/// Путь к соседнему бинарнику (лежит рядом с `puptr`).
#[cfg(unix)]
fn sibling(name: &str) -> Result<std::path::PathBuf> {
    let exe = std::env::current_exe().context("не удалось найти исполняемый файл")?;
    let dir = exe.parent().unwrap_or_else(|| std::path::Path::new("."));
    let file_name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let path = dir.join(&file_name);
    if !path.exists() {
        bail!("не найден бинарник {file_name}: {}", path.display());
    }
    Ok(path)
}

/// Показать облачко с текстом — или закрыть уже показанное.
///
/// Работает как переключатель: повторное нажатие хоткея с тем же текстом
/// закрывает облачко. Если выделен другой текст — прежнее облачко гасим и
/// показываем новое.
#[cfg(unix)]
fn show_popup(
    original: &str,
    translated: &str,
    target: &str,
    source: Option<&str>,
    engine: &str,
) -> Result<()> {
    show_popup_inner(original, translated, target, source, engine, true)
}

/// Показать облачко принудительно, не закрывая его как переключатель.
///
/// Нужно, когда повторное нажатие должно снова показать перевод, а не
/// погасить уже открытое облачко.
#[cfg(unix)]
fn show_popup_again(
    original: &str,
    translated: &str,
    target: &str,
    source: Option<&str>,
    engine: &str,
) -> Result<()> {
    show_popup_inner(original, translated, target, source, engine, false)
}

#[cfg(unix)]
fn show_popup_inner(
    original: &str,
    translated: &str,
    target: &str,
    source: Option<&str>,
    engine: &str,
    toggle: bool,
) -> Result<()> {
    if let Some((pid, shown)) = read_popup_state() {
        if process_alive(pid) {
            if toggle && shown == text_hash(original) {
                close_popup(pid);
                return Ok(());
            }
            close_popup(pid);
        }
        let _ = std::fs::remove_file(popup_state_path());
    }

    let mut command = Proc::new(sibling("puptr-popup")?);
    command
        .arg(original)
        .arg(translated)
        .arg(target)
        .arg(source.unwrap_or(""))
        .arg(engine);

    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("не удалось показать облачко")?;

    write_popup_state(child.id(), original);
    Ok(())
}

/// Показать экран выбора языка (без перевода).
///
/// `field` — что меняем: `compose` (язык для перевода с родного) или
/// `read` (язык для перевода чужого текста).
#[cfg(unix)]
fn show_pick(field: &str) -> Result<()> {
    let key = format!("pick:{field}");

    // Если экран выбора уже открыт — повторное нажатие его закрывает.
    if let Some((pid, shown)) = read_popup_state() {
        if process_alive(pid) {
            close_popup(pid);
            if shown == text_hash(&key) {
                return Ok(());
            }
        } else {
            let _ = std::fs::remove_file(popup_state_path());
        }
    }

    let child = Proc::new(sibling("puptr-popup")?)
        .arg("--pick")
        .arg(field)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("не удалось показать выбор языка")?;

    write_popup_state(child.id(), &key);
    Ok(())
}

/// Сколько секунд считаем повторное нажатие тем же выделением случайным.
///
/// Это защита от двойного срабатывания хоткея, а не запрет на повторный
/// перевод. Две минуты оставляли пользователя без выхода; несколько секунд
/// достаточно, чтобы отсечь случайный дубль.
#[cfg(unix)]
const STALE_SELECTION_SECS: u64 = 8;

#[cfg(unix)]
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LastTranslation {
    window: Option<String>,
    text_hash: u64,
    /// Shortcut отправлен; это не подтверждение изменения поля приложением.
    inserted: bool,
    at: u64,
    /// Случайная ссылка на краткоживущий кэш демона, не сам текст.
    #[serde(default)]
    recall_token: Option<String>,
}

#[cfg(unix)]
fn last_translation_path() -> std::path::PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    dir.join("puptr-last-translation.json")
}

#[cfg(unix)]
fn text_hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Вернуть прошлую запись, если это тот же текст в том же окне и время
/// ещё не вышло. Запись нужна целиком: из неё можно показать перевод.
#[cfg(unix)]
fn stale_last(text: &str, window: Option<&str>) -> Option<LastTranslation> {
    let Ok(raw) = std::fs::read_to_string(last_translation_path()) else {
        return None;
    };
    let Ok(last) = serde_json::from_str::<LastTranslation>(&raw) else {
        // В старом формате тут лежал plaintext перевода. Не сохраняем его
        // после обновления, даже если пользователь больше не переводит.
        let _ = std::fs::remove_file(last_translation_path());
        return None;
    };
    if now_secs().saturating_sub(last.at) >= STALE_SELECTION_SECS {
        let _ = std::fs::remove_file(last_translation_path());
        return None;
    }
    is_stale(&last, text, window, now_secs()).then_some(last)
}

#[cfg(unix)]
fn is_stale(last: &LastTranslation, text: &str, window: Option<&str>, now: u64) -> bool {
    last.inserted
        && last.window.as_deref() == window
        && last.text_hash == text_hash(text)
        && now.saturating_sub(last.at) < STALE_SELECTION_SECS
}

#[cfg(unix)]
fn remember_last(window: Option<&str>, text: &str, inserted: bool, recall_token: Option<&str>) {
    if !inserted {
        let _ = std::fs::remove_file(last_translation_path());
        return;
    }
    let state = LastTranslation {
        window: window.map(str::to_string),
        text_hash: text_hash(text),
        inserted,
        at: now_secs(),
        recall_token: recall_token.map(str::to_string),
    };
    let Ok(json) = serde_json::to_vec(&state) else {
        return;
    };
    let path = last_translation_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
        {
            let _ = file.write_all(&json);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = std::fs::write(&path, &json);
    }
}

#[cfg(unix)]
fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Файл с данными о показанном облачке (PID + хеш, без исходного текста).
#[cfg(unix)]
fn popup_state_path() -> std::path::PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
    dir.join("puptr-popup.state")
}

/// Переносы и приватный текст не записываются даже в runtime-файл.
#[cfg(unix)]
fn encode_state(pid: u32, text: &str) -> String {
    format!("v2\n{pid}\n{}", text_hash(text))
}

/// Разбор состояния, записанного [`encode_state`].
#[cfg(unix)]
fn decode_state(raw: &str) -> Option<(u32, u64)> {
    let raw = raw.strip_prefix("v2\n")?;
    let (pid, text) = raw.split_once('\n')?;
    Some((pid.trim().parse().ok()?, text.parse().ok()?))
}

#[cfg(unix)]
fn read_popup_state() -> Option<(u32, u64)> {
    let raw = std::fs::read_to_string(popup_state_path()).ok()?;
    let decoded = decode_state(&raw);
    if decoded.is_none() {
        let _ = std::fs::remove_file(popup_state_path());
    }
    decoded
}

#[cfg(unix)]
fn write_popup_state(pid: u32, text: &str) {
    let _ = std::fs::write(popup_state_path(), encode_state(pid, text));
}

/// PID мог быть переиспользован после закрытия облачка: чужой процесс не трогаем.
#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .is_some_and(|path| path.file_name().is_some_and(|name| name == "puptr-popup"))
}

/// Погасить облачко по PID.
#[cfg(unix)]
fn close_popup(pid: u32) {
    let _ = Proc::new("kill").arg(pid.to_string()).status();
    let _ = std::fs::remove_file(popup_state_path());
}

/// Запустить экран настроек (на Windows — встроенный GUI, на Unix — TUI).
fn run_tui_inline() -> Result<()> {
    #[cfg(windows)]
    {
        puptr_gui::run()
    }
    #[cfg(not(windows))]
    {
        let status = Proc::new(sibling("puptr-tui")?)
            .status()
            .context("не удалось запустить настройки")?;
        if !status.success() {
            bail!("настройки завершились с ошибкой ({status})");
        }
        Ok(())
    }
}

/// Путь к бинарнику демона (лежит рядом с `puptr`).
#[cfg(unix)]
fn daemon_binary() -> Result<std::path::PathBuf> {
    sibling("puptr-daemon")
}

/// Запустить демон отдельным процессом и отпустить.
#[cfg(unix)]
fn spawn_daemon() -> Result<()> {
    Proc::new(daemon_binary()?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("не удалось запустить демон")?;
    Ok(())
}

/// `puptr daemon` — запустить демон в текущем процессе (для ручного запуска
/// и будущего systemd-юнита).
#[cfg(unix)]
async fn run_daemon_inline() -> Result<()> {
    let status = Proc::new(daemon_binary()?)
        .status()
        .context("не удалось запустить демон")?;
    if !status.success() {
        bail!("демон завершился с ошибкой ({status})");
    }
    Ok(())
}

#[cfg(unix)]
async fn ping() -> Result<()> {
    match call_daemon(Req::Ping).await? {
        Resp::Pong { version } => {
            let ours = env!("CARGO_PKG_VERSION");
            if version.is_empty() {
                // Старый демон не умеет сообщать версию.
                println!("демон отвечает, но собран старой версией — перезапустите:");
                println!("  systemctl --user restart puptr-daemon");
            } else if version != ours {
                // Демон живёт под systemd и переживает пересборку: расхождение
                // версий — самая частая причина «настройки не применились».
                println!("демон отвечает, но версия не совпадает: демон {version}, клиент {ours}");
                println!("  systemctl --user restart puptr-daemon");
            } else {
                println!("демон отвечает (версия {version})");
            }
        }
        _ => println!("неожиданный ответ демона"),
    }
    Ok(())
}

// ── Отладочные команды ──────────────────────────────────────────────

fn read_text(arg: Option<String>) -> Result<String> {
    match arg {
        Some(text) => Ok(text),
        None => read_text_from(std::io::stdin()),
    }
}

fn read_text_from(mut reader: impl Read) -> Result<String> {
    let mut buffer = String::new();
    reader
        .read_to_string(&mut buffer)
        .context("не удалось прочитать stdin")?;
    Ok(buffer)
}

#[cfg(unix)]
async fn detect(text: String) -> Result<()> {
    match call_daemon(Req::Detect { text }).await? {
        Resp::Detected {
            lang: Some(lang),
            native,
        } => {
            let kind = if native { "родной" } else { "чужой" };
            println!("{lang} ({kind})");
        }
        Resp::Detected { lang: None, .. } => println!("язык не определён"),
        Resp::Error { message } => bail!("{message}"),
        other => bail!("неожиданный ответ демона: {other:?}"),
    }
    Ok(())
}

#[cfg(not(unix))]
async fn detect(text: String) -> Result<()> {
    let config = Config::load()?;
    let (lang, native) = detect_with_config(&text, &config)?;
    match lang {
        Some(lang) => {
            let kind = if native { "родной" } else { "чужой" };
            println!("{lang} ({kind})");
        }
        None => println!("язык не определён"),
    }
    Ok(())
}

/// Определить язык текста локально по настройкам из конфига.
///
/// Результат детектора не является разрешением на автовставку или замену текста.
#[cfg(any(not(unix), test))]
fn detect_with_config(text: &str, config: &Config) -> Result<(Option<String>, bool)> {
    let detector = puptr_core::lang::Detector::with_languages(
        &config.general.native_lang,
        &config.general.enabled_languages,
    )
    .ok_or_else(|| {
        anyhow::anyhow!(
            "неподдерживаемый родной язык: {}",
            config.general.native_lang
        )
    })?;
    let assessment = detector.assess(text);
    let native = assessment
        .language
        .as_ref()
        .is_some_and(|lang| lang.code() == detector.native());
    let lang = assessment.language.map(|lang| lang.code().to_string());
    Ok((lang, native))
}

#[cfg(unix)]
async fn translate(
    text: String,
    from: String,
    to: String,
    engine: Option<String>,
    via_daemon: bool,
) -> Result<()> {
    if via_daemon {
        let response = call_daemon(Req::Translate {
            text,
            from,
            to,
            engine,
        })
        .await?;
        return match response {
            Resp::Ok { text, .. } => {
                println!("{text}");
                Ok(())
            }
            Resp::Error { message } => bail!("{message}"),
            other => bail!("неожиданный ответ демона: {other:?}"),
        };
    }

    translate_direct(text, from, to, engine).await
}

async fn translate_direct(
    text: String,
    from: String,
    to: String,
    engine: Option<String>,
) -> Result<()> {
    // Прямой путь: без демона, для отладки и Windows CLI.
    let config = Config::load()?;
    let registry = Registry::with_config(engine::http_client(), &config);
    let order = match engine {
        Some(id) => vec![id],
        None => config.engine.order.clone(),
    };

    let request = Request::new(text, Lang::new(from), Lang::new(to));
    let mut last_error = None;
    let budget = engine::TranslationBudget::default();
    for id in &order {
        if budget.exhausted() {
            bail!("исчерпан общий бюджет перевода");
        }
        let Some(engine) = registry.get(id) else {
            last_error = Some(anyhow::anyhow!("движок «{id}» не найден"));
            continue;
        };
        match budget.run(engine, &request).await {
            Ok(translated) => {
                println!("{translated}");
                return Ok(());
            }
            Err(err) => last_error = Some(err.into()),
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("нет доступных движков")))
}

/// Работа с ключами API в системном хранилище секретов.
fn keys(action: KeyAction) -> Result<()> {
    match action {
        KeyAction::Set { name } => {
            let value = read_text(None)?;
            puptr_core::secrets::set(&name, value.trim())?;
            println!("ключ «{name}» сохранён в системном хранилище");
        }
        KeyAction::Status { name } => {
            let state = if puptr_core::secrets::has(&name) {
                "сохранён"
            } else {
                "не найден"
            };
            println!("{name}: {state}");
        }
        KeyAction::Delete { name } => {
            puptr_core::secrets::delete(&name)?;
            println!("ключ «{name}» удалён");
        }
    }
    Ok(())
}

fn list_engines() -> Result<()> {
    let config = Config::load()?;
    let registry = Registry::with_config(engine::http_client(), &config);
    for id in registry.ids() {
        println!("{id}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::sync::Mutex;

    #[cfg(unix)]
    #[derive(Default)]
    struct FakePlatform {
        calls: Mutex<Vec<&'static str>>,
        clipboard_text: Mutex<String>,
        fail_clipboard: bool,
        fail_paste: bool,
    }

    #[test]
    fn stdin_and_arguments_preserve_exact_layout() {
        let text = "  Paragraph\r\n\r\n* First\n\t* Second\n  ";
        assert_eq!(read_text_from(text.as_bytes()).unwrap(), text);
        assert_eq!(read_text(Some(text.to_string())).unwrap(), text);
    }

    #[test]
    fn local_detect_uses_config_languages_and_distinguishes_native_from_foreign() {
        let config = Config::default();
        assert_eq!(
            detect_with_config("Не спамьте пожалуйста", &config).unwrap(),
            (Some("ru".into()), true)
        );
        assert_eq!(
            detect_with_config(
                "This is a complete English sentence for detection.",
                &config
            )
            .unwrap(),
            (Some("en".into()), false)
        );
        assert_eq!(detect_with_config("   ", &config).unwrap(), (None, false));
    }

    #[cfg(unix)]
    impl Platform for FakePlatform {
        fn selection(&self) -> Option<String> {
            None
        }
        fn clipboard(&self) -> Option<String> {
            let text = self.clipboard_text.lock().unwrap().clone();
            (!text.is_empty()).then_some(text)
        }
        fn active_window(&self) -> Option<puptr_platform::WindowIdentity> {
            None
        }
        fn clipboard_set(&self, text: &str) -> Result<()> {
            self.calls.lock().unwrap().push("clipboard");
            if self.fail_clipboard {
                bail!("fake clipboard failure");
            }
            *self.clipboard_text.lock().unwrap() = text.to_string();
            Ok(())
        }
        fn paste(&self) -> Result<()> {
            self.calls.lock().unwrap().push("paste");
            if self.fail_paste {
                bail!("fake paste failure");
            }
            Ok(())
        }
        fn clear_selection(&self) {
            self.calls.lock().unwrap().push("clear");
        }
        fn cursor_position(&self) -> Option<(i32, i32)> {
            None
        }
        fn monitor_size(&self) -> Option<(i32, i32)> {
            None
        }
        fn notify(&self, _: &str, _: &str) {}
    }

    #[cfg(unix)]
    #[test]
    fn changed_context_never_pastes() {
        let platform = FakePlatform::default();
        assert!(!guarded_insert(&platform, "translation", || false).unwrap());
        assert!(platform.calls.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn repeated_stale_selection_is_blocked_but_new_text_and_cooldown_are_allowed() {
        let last = LastTranslation {
            window: Some("0x123".into()),
            text_hash: text_hash("мне"),
            inserted: true,
            at: 100,
            recall_token: Some("opaque-token".into()),
        };
        assert!(is_stale(&last, "мне", Some("0x123"), 105));
        assert!(!is_stale(&last, "warnings", Some("0x123"), 105));
        assert!(!is_stale(&last, "мне", Some("0x999"), 105));
        assert!(!is_stale(
            &last,
            "мне",
            Some("0x123"),
            100 + STALE_SELECTION_SECS
        ));
        let popup = LastTranslation {
            inserted: false,
            ..last
        };
        assert!(!is_stale(&popup, "мне", Some("0x123"), 105));
    }

    #[cfg(unix)]
    #[test]
    fn old_last_translation_file_without_translation_still_parses() {
        let raw = r#"{"window":"0x1","text_hash":1,"inserted":true,"at":2}"#;
        let last: LastTranslation = serde_json::from_str(raw).unwrap();
        assert_eq!(last.window.as_deref(), Some("0x1"));
        assert!(last.recall_token.is_none());
        assert!(
            serde_json::from_str::<LastTranslation>(
                r#"{"window":null,"text_hash":1,"inserted":true,"at":2,"translation":"private"}"#
            )
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn checks_context_again_after_writing_clipboard() {
        let platform = FakePlatform::default();
        let mut checks = 0;
        let inserted = guarded_insert(&platform, "translation\n* item", || {
            checks += 1;
            checks == 1
        })
        .unwrap();
        assert!(!inserted);
        assert_eq!(*platform.calls.lock().unwrap(), vec!["clipboard"]);
    }

    #[cfg(unix)]
    #[test]
    fn all_text_is_pasted_once_without_partial_typing() {
        for text in [
            "One line",
            "Paragraph\n\n* First\n* Second\n",
            "  Heading\r\n\r\n\t* Item\r\n",
            "a\rb",
            "a\tb",
            "a\u{2028}b",
            "a\u{2029}b",
        ] {
            let platform = FakePlatform::default();
            assert!(guarded_insert(&platform, text, || true).unwrap());
            assert_eq!(*platform.calls.lock().unwrap(), vec!["clipboard", "paste"]);
            assert_eq!(*platform.clipboard_text.lock().unwrap(), text);
        }
    }

    #[cfg(unix)]
    #[test]
    fn controls_and_empty_results_never_start_insertion() {
        for text in [
            "",
            " \n\t",
            "prefix\0suffix",
            "prefix\u{8}suffix",
            "prefix\u{1b}suffix",
            "prefix\u{7f}suffix",
        ] {
            let platform = FakePlatform::default();
            assert!(!guarded_insert(&platform, text, || true).unwrap());
            assert!(platform.calls.lock().unwrap().is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn clipboard_failure_never_starts_pasting() {
        let platform = FakePlatform {
            fail_clipboard: true,
            ..FakePlatform::default()
        };
        assert!(guarded_insert(&platform, "Paragraph\n* Item", || true).is_err());
        assert_eq!(*platform.calls.lock().unwrap(), vec!["clipboard"]);
    }

    #[cfg(unix)]
    #[test]
    fn failed_paste_is_not_retried() {
        let platform = FakePlatform {
            fail_paste: true,
            ..FakePlatform::default()
        };
        assert!(guarded_insert(&platform, "Paragraph\n* Item", || true).is_err());
        assert_eq!(
            *platform.calls.lock().unwrap(),
            vec!["clipboard", "paste"],
            "после ошибки вставки primary нельзя трогать"
        );
    }

    #[test]
    fn layout_check_accepts_translated_lists_with_lf_or_crlf() {
        assert!(layout_matches(
            "Абзац\r\n\r\n* Один\r\n  - Два\r\n3) Три\r\n",
            "Paragraph\n\n* One\n  - Two\n3) Three\n"
        ));
        assert!(layout_matches("Привет!", "Hello!"));
    }

    #[test]
    fn damaged_layout_cannot_replace_a_draft() {
        let source = "Абзац\n\n* Один\n  - Два\n3. Три\n";
        for translated in [
            "Paragraph * One - Two 3. Three",
            "Paragraph\n* One\n  - Two\n3. Three\n",
            "Paragraph\n\nOne\n  - Two\n3. Three\n",
            "Paragraph\n\n* One\n- Two\n3. Three\n",
            "Paragraph\n\n* One\n  - Two\n4. Three\n",
        ] {
            assert!(!layout_matches(source, translated), "{translated:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn unchanged_context_inserts_once() {
        let platform = FakePlatform::default();
        assert!(guarded_insert(&platform, "translation", || true).unwrap());
        assert_eq!(*platform.calls.lock().unwrap(), vec!["clipboard", "paste"]);
    }

    #[cfg(unix)]
    #[test]
    fn only_missing_or_refused_connection_can_start_daemon() {
        for kind in [
            std::io::ErrorKind::NotFound,
            std::io::ErrorKind::ConnectionRefused,
        ] {
            assert!(daemon_is_absent(&std::io::Error::from(kind).into()));
        }
        for kind in [
            std::io::ErrorKind::PermissionDenied,
            std::io::ErrorKind::TimedOut,
            std::io::ErrorKind::UnexpectedEof,
            std::io::ErrorKind::ConnectionReset,
        ] {
            assert!(!daemon_is_absent(&std::io::Error::from(kind).into()));
        }
    }

    #[cfg(unix)]
    #[test]
    fn popup_state_keeps_only_hash_not_private_text() {
        let raw = encode_state(4242, "первая строка\nвторая строка");
        let (pid, text) = decode_state(&raw).expect("состояние должно разбираться");
        assert_eq!(pid, 4242);
        assert_eq!(text, text_hash("первая строка\nвторая строка"));
        assert!(!raw.contains("первая"));
    }

    #[cfg(unix)]
    #[test]
    fn popup_state_rejects_garbage() {
        assert!(decode_state("не число\nтекст").is_none());
        assert!(decode_state("42").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn should_attach_parent_console_handles_gui_and_help_invocations() {
        use std::ffi::OsString;
        assert!(!should_attach_parent_console(&[]));
        assert!(!should_attach_parent_console(&[OsString::from("settings")]));
        assert!(!should_attach_parent_console(&[OsString::from("TUI")]));
        assert!(should_attach_parent_console(&[
            OsString::from("settings"),
            OsString::from("--help"),
        ]));
        assert!(should_attach_parent_console(&[OsString::from("detect")]));
        assert!(should_attach_parent_console(&[OsString::from("--version")]));
    }
}
