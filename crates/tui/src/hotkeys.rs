//! Настройка горячих клавиш: чтение, проверка занятости и запись в Hyprland.
//!
//! Тонкости, из-за которых всё сделано именно так:
//!
//! * Комбинации хранятся в `~/.config/hypr/bindings.lua` — это конфиг
//!   компоновщика, поэтому правка = перезапись строки + `hyprctl reload`.
//! * Используем **физические** клавиши (`code:N`, где N — код XKB =
//!   evdev + 8). Тогда комбинация работает в любой раскладке: в русской
//!   та же клавиша, что и в английской.
//! * Узнать занятость через `hyprctl binds` нельзя: биндинги Omarchy идут
//!   через Lua и отдают пустой ключ. Поэтому читаем сами файлы `*.lua`.

use std::collections::HashMap;
#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Command;
#[cfg(unix)]
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
#[cfg(unix)]
pub use puptr_platform::hotkeys::current;
pub use puptr_platform::hotkeys::{ACTIONS, Action, display_combo};
use puptr_platform::hotkeys::{Mod, f_key_code, normalize, parse_binds, xkb_code};
#[cfg(unix)]
use puptr_platform::hotkeys::{bindings_path, parse_bind_line};

/// Файлы, где ищем занятые комбинации: настройки Omarchy и пользователя.
fn sources() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for root in [
        "/usr/share/omarchy/default/hypr",
        "/usr/share/omarchy/config/hypr",
    ] {
        collect_lua(&PathBuf::from(root), &mut files);
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        collect_lua(&home.join(".config/hypr"), &mut files);
    }
    files
}

fn collect_lua(dir: &PathBuf, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_lua(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("lua") {
            out.push(path);
        }
    }
}

/// Занятые комбинации: `нормализованная` → откуда занята.
///
/// Свои же строки в списке тоже есть: так видно конфликт между действиями
/// puptr. Для сравнения с самим собой используется ключ действия.
pub fn busy() -> HashMap<String, String> {
    let mut map = HashMap::new();
    for file in sources() {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let source = if file.starts_with("/usr/share/omarchy") {
            "система (Omarchy)".to_string()
        } else {
            format!("{}", file.display())
        };
        for (combo, description) in parse_binds(&text) {
            // Свои собственные действия пропускаем: их конфликты проверяем
            // отдельно, иначе комбинация «занята сама собой».
            if ACTIONS.iter().any(|a| a.description == description) {
                continue;
            }
            let key = normalize(&combo).to_key();
            // Короткая подпись: описание, если есть, иначе источник.
            let who = if description.is_empty() {
                source.clone()
            } else {
                description.clone()
            };
            map.entry(key).or_insert(who);
        }
        // Ещё ловим строки, которые не разобрались выше: другой хелпер
        // вместо `o.bind(`, переменная вместо литерала и т. п.
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("--") || trimmed.is_empty() {
                continue;
            }
            // Свои строки пропускаем: они уже разобраны выше и не должны
            // выглядеть как «занято системой».
            if ACTIONS.iter().any(|a| trimmed.contains(a.description)) {
                continue;
            }
            // Смотрим все куски и в кавычках, и без — заранее неизвестно,
            // с какой стороны стоит комбинация.
            for chunk in trimmed.split('"') {
                let candidate = chunk.trim().trim_end_matches(',').trim();
                if candidate.contains(['"', '(', ')', ',', '=']) {
                    continue;
                }
                if looks_like_combo(candidate) {
                    map.entry(normalize(candidate).to_key())
                        .or_insert(source.clone());
                }
            }
        }
    }
    map
}

/// Похоже ли на комбинацию: есть «+» и модификатор или code:/клавиша.
fn looks_like_combo(text: &str) -> bool {
    text.contains('+')
        && !text.contains('=')
        && text
            .split('+')
            .any(|part| matches!(part.trim(), "SUPER" | "ALT" | "CTRL" | "SHIFT"))
}

/// Совпадают ли комбинации (с учётом имя↔код клавиши).
pub fn same_combo(left: &str, right: &str) -> bool {
    normalize(left).to_key() == normalize(right).to_key()
}

/// Нормализованный ключ комбинации — для поиска в списке занятых.
pub fn normalized_key(combo: &str) -> String {
    normalize(combo).to_key()
}

/// Проверить, свободна ли комбинация. `Some(кто занял)` — если занята.
pub fn occupied_by(combo: &str, ignore_action: Option<&str>) -> Option<String> {
    let key = normalize(combo).to_key();
    let busy = busy();

    // Свои собственные строки пропускаем: там комбинация может совпасть
    // с редактируемым действием.
    let ours: Vec<String> = current()
        .into_iter()
        .filter(|(id, _)| Some(id.as_str()) != ignore_action)
        .map(|(_, combo)| normalize(&combo).to_key())
        .collect();
    if ours.contains(&key) {
        return Some("другое действие puptr".to_string());
    }

    busy.get(&key).cloned()
}

/// Проблемы, которые видно и без проверки занятости.
pub fn warning(combo: &str) -> Option<&'static str> {
    let n = normalize(combo);
    let function_key = (1..=12)
        .any(|number| f_key_code(number).is_some_and(|code| n.key == format!("code:{code}")));
    if !n.has(Mod::Ctrl) && !n.has(Mod::Alt) && !n.has(Mod::Super) && !function_key {
        return Some("добавьте Ctrl, Alt или Super: обычный ввод нельзя занимать хоткеем");
    }
    if n.has(Mod::Alt) && n.has(Mod::Shift) {
        #[cfg(unix)]
        return Some("Alt+Shift переключает раскладку в Omarchy — такая комбинация не сработает");
        #[cfg(not(unix))]
        return Some(
            "Alt+Shift часто переключает раскладку в Windows — такая комбинация может не сработать",
        );
    }
    None
}

/// Меняем только выбранный биндинг; при первом назначении добавляем строку.
#[cfg(unix)]
pub fn set_binding(action: &Action, combo: &str) -> Result<(), String> {
    let path = bindings_path();
    let exe = std::env::current_exe().map_err(|err| format!("не найден TUI: {err}"))?;
    let cli = exe
        .parent()
        .ok_or("не найден каталог сборки")?
        .join("puptr");
    save_binding_file(&path, action, combo, &cli)?;

    let reload = Command::new("hyprctl")
        .arg("reload")
        .output()
        .map_err(|err| format!("сохранено, но hyprctl reload не запустился: {err}"))?;
    if !reload.status.success() {
        return Err(format!(
            "сохранено, но Hyprland не перезагрузил конфиг: {}",
            String::from_utf8_lossy(&reload.stderr).trim()
        ));
    }
    let errors = config_errors()?;
    if !errors.is_empty() {
        return Err(format!("сохранено, но в конфиге Hyprland ошибки: {errors}"));
    }
    Ok(())
}

/// Текущие хоткеи Windows desktop-режима из `config.toml`.
#[cfg(not(unix))]
pub fn current() -> HashMap<String, String> {
    let config = puptr_core::config::Config::load().unwrap_or_default();
    let mut bindings = HashMap::new();
    bindings.insert("smart".to_string(), config.desktop.hotkey);
    bindings.insert(
        "pick_compose".to_string(),
        config.desktop.pick_compose_hotkey,
    );
    bindings.insert("pick_read".to_string(), config.desktop.pick_read_hotkey);
    bindings.insert("tui".to_string(), config.desktop.tui_hotkey);
    bindings.insert("clipboard".to_string(), config.desktop.clipboard_hotkey);
    bindings
}

/// На Windows глобальные хоткеи сохраняются в секцию `[desktop]` файла `config.toml`
/// и перехватываются запущенным `puptr desktop` автоматически.
#[cfg(not(unix))]
pub fn set_binding(action: &Action, combo: &str) -> Result<(), String> {
    save_windows_binding_to(&puptr_core::config::config_path(), action, combo)
}

#[cfg(not(unix))]
fn format_windows_hotkey(combo: &str) -> Result<String, String> {
    let readable = display_combo(combo);
    let win_spec = readable
        .split('+')
        .map(|part| if part == "Super" { "Win" } else { part })
        .collect::<Vec<_>>()
        .join("+");
    #[cfg(windows)]
    {
        puptr_platform::windows::parse_hotkey(&win_spec)
            .map(|parsed| parsed.display)
            .map_err(|err| err.to_string())
    }
    #[cfg(not(windows))]
    {
        Ok(win_spec)
    }
}

#[cfg(not(unix))]
fn save_windows_binding_to(
    path: &std::path::Path,
    action: &Action,
    combo: &str,
) -> Result<(), String> {
    if let Some(reason) = warning(combo) {
        return Err(reason.into());
    }
    let formatted = format_windows_hotkey(combo)?;
    let base = puptr_core::config::Config::load_from(path)
        .map_err(|err| format!("не удалось прочитать config.toml: {err}"))?;
    let mut edited = base.clone();
    match action.id {
        "smart" => edited.desktop.hotkey = formatted,
        "pick_compose" => edited.desktop.pick_compose_hotkey = formatted,
        "pick_read" => edited.desktop.pick_read_hotkey = formatted,
        "tui" => edited.desktop.tui_hotkey = formatted,
        "clipboard" => edited.desktop.clipboard_hotkey = formatted,
        _ => return Err("неизвестное действие хоткея".into()),
    }
    #[cfg(windows)]
    {
        let specs = [
            ("smart", edited.desktop.hotkey.as_str()),
            ("pick_compose", edited.desktop.pick_compose_hotkey.as_str()),
            ("pick_read", edited.desktop.pick_read_hotkey.as_str()),
            ("tui", edited.desktop.tui_hotkey.as_str()),
            ("clipboard", edited.desktop.clipboard_hotkey.as_str()),
        ];
        let mut parsed_list = Vec::with_capacity(specs.len());
        for (id, spec) in specs {
            if spec.trim().is_empty() {
                continue;
            }
            let parsed =
                puptr_platform::windows::parse_hotkey(spec).map_err(|err| err.to_string())?;
            if parsed_list.iter().any(|(other_id, mods, vk)| {
                *other_id != id && *mods == parsed.mods && *vk == parsed.vk
            }) {
                return Err("сочетание уже занято другим действием puptr".into());
            }
            parsed_list.push((id, parsed.mods, parsed.vk));
        }
    }
    edited
        .save_merged_to(&base, path)
        .map_err(|err| format!("не удалось сохранить config.toml: {err}"))
}

/// Ошибки конфига после перезагрузки (пусто — всё хорошо).
#[cfg(unix)]
fn config_errors() -> Result<String, String> {
    let output = Command::new("hyprctl")
        .arg("configerrors")
        .output()
        .map_err(|err| format!("сохранено, но не удалось проверить Hyprland: {err}"))?;
    if !output.status.success() {
        return Err("сохранено, но hyprctl configerrors завершился с ошибкой".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(any(unix, test))]
fn lua_string(value: &str) -> Result<String, String> {
    if value.chars().any(char::is_control) {
        return Err("в биндинге недопустимы управляющие символы".into());
    }
    Ok(format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

#[cfg(unix)]
fn binding_command(action: &Action, cli: &Path) -> Result<String, String> {
    if !cli.is_file() {
        return Err(format!(
            "сначала соберите puptr: не найден {}",
            cli.display()
        ));
    }
    let path = cli.to_str().ok_or("путь puptr должен быть в UTF-8")?;
    let quoted = format!("'{}'", path.replace('\'', "'\\''"));
    match action.id {
        "smart" => Ok(format!("{quoted} smart")),
        "pick_compose" => Ok(format!("{quoted} pick compose")),
        "pick_read" => Ok(format!("{quoted} pick read")),
        "tui" => Ok(format!("omarchy-launch-terminal {quoted} tui")),
        _ => Err("неизвестное действие хоткея".into()),
    }
}

#[cfg(unix)]
fn rewrite_binding(text: &str, action: &Action, combo: &str, cli: &Path) -> Result<String, String> {
    if let Some(reason) = warning(combo) {
        return Err(reason.into());
    }
    if parse_binds(text)
        .iter()
        .any(|(other, description)| description != action.description && same_combo(other, combo))
    {
        return Err("сочетание уже занято другим действием в bindings.lua".into());
    }
    let literal = lua_string(combo)?;
    let mut out = String::with_capacity(text.len() + 128);
    let mut matches = 0;
    for line in text.split_inclusive('\n') {
        if let Some(binding) =
            parse_bind_line(line).filter(|binding| binding.description == action.description)
        {
            matches += 1;
            if matches > 1 {
                return Err("для действия найдено несколько биндингов; устраните дубликаты".into());
            }
            out.push_str(&line[..binding.combo_range.start]);
            out.push_str(&literal);
            out.push_str(&line[binding.combo_range.end..]);
        } else {
            // Комментарии и чужие команды сохраняем побайтно, включая CRLF.
            out.push_str(line);
        }
    }
    if matches == 0 {
        // Не дописываем второй биндинг поверх неизвестного Lua-выражения.
        if text
            .lines()
            .any(|line| !line.trim_start().starts_with("--") && line.contains(action.description))
        {
            return Err("существующий биндинг записан в неподдерживаемом формате".into());
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("\n-- puptr\n");
        out.push_str(&format!(
            "o.bind({}, {}, {})\n",
            literal,
            lua_string(action.description)?,
            lua_string(&binding_command(action, cli)?)?
        ));
    }
    Ok(out)
}

#[cfg(unix)]
fn read_optional(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

#[cfg(unix)]
fn write_new(
    path: &Path,
    text: &str,
    permissions: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    if let Some(permissions) = permissions {
        file.set_permissions(permissions)?;
    }
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// Сколько последних резервных копий `bindings.lua.bak.*` держим рядом с конфигом.
#[cfg(unix)]
const MAX_BACKUPS: usize = 5;

#[cfg(unix)]
fn prune_old_backups(dir: &Path, name: &str) {
    let prefix = format!("{name}.bak.");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut backups: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let file_name = entry.file_name().to_str()?.to_string();
            file_name
                .starts_with(&prefix)
                .then(|| (file_name, entry.path()))
        })
        .collect();
    if backups.len() <= MAX_BACKUPS {
        return;
    }
    backups.sort_by(|left, right| left.0.cmp(&right.0));
    let excess = backups.len() - MAX_BACKUPS;
    for (_, path) in backups.into_iter().take(excess) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(unix)]
fn save_binding_file(path: &Path, action: &Action, combo: &str, cli: &Path) -> Result<(), String> {
    // Сохраняем сам symlink, если пользователь ведёт конфиг в dotfiles.
    let path = if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        path.canonicalize()
            .map_err(|err| format!("не прочитать цель ссылки: {err}"))?
    } else {
        path.to_path_buf()
    };
    let parent = path.parent().ok_or("не найден каталог биндингов")?;
    std::fs::create_dir_all(parent).map_err(|err| format!("не создать каталог: {err}"))?;
    let _guard =
        puptr_core::instance::InstanceGuard::try_acquire(&path.with_extension("lua.puptr.lock"))
            .map_err(|err| format!("не заблокировать конфиг: {err}"))?
            .ok_or("другой экземпляр puptr редактирует конфиг")?;
    let original = read_optional(&path).map_err(|err| format!("не прочитать конфиг: {err}"))?;
    let out = rewrite_binding(original.as_deref().unwrap_or_default(), action, combo, cli)?;
    if original.as_deref() == Some(out.as_str()) {
        return Ok(());
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|err| err.to_string())?
        .as_nanos();
    let name = path
        .file_name()
        .ok_or("нет имени файла биндингов")?
        .to_string_lossy();
    let backup = parent.join(format!("{name}.bak.{stamp}"));
    let temp = parent.join(format!(".{name}.puptr-{}-{stamp}.tmp", std::process::id()));
    let permissions = std::fs::metadata(&path).ok().map(|meta| meta.permissions());
    if let Some(original) = &original {
        write_new(&backup, original, permissions.clone())
            .map_err(|err| format!("не создать резервную копию; конфиг не изменён: {err}"))?;
        prune_old_backups(parent, &name);
    }
    let result = (|| {
        write_new(&temp, &out, permissions)
            .map_err(|err| format!("не записать новый конфиг: {err}"))?;
        if read_optional(&path).map_err(|err| err.to_string())? != original {
            return Err("конфиг изменён другим приложением; повторите назначение".into());
        }
        std::fs::rename(&temp, &path).map_err(|err| format!("не заменить конфиг: {err}"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// Клавиша из нажатия в TUI → строка для `bindings.lua`.
///
/// Возвращаем физический код (`code:N`), чтобы работало в любой раскладке.
pub fn combo_from_key(event: &KeyEvent) -> Option<String> {
    let mut parts = Vec::new();
    if event.modifiers.contains(KeyModifiers::SUPER) {
        parts.push("SUPER".to_string());
    }
    if event.modifiers.contains(KeyModifiers::CONTROL) {
        parts.push("CTRL".to_string());
    }
    if event.modifiers.contains(KeyModifiers::ALT) {
        parts.push("ALT".to_string());
    }
    if event.modifiers.contains(KeyModifiers::SHIFT) {
        parts.push("SHIFT".to_string());
    }

    let code = match event.code {
        KeyCode::Char(ch) => xkb_code(&latin_equivalent(ch)?.to_string())?,
        KeyCode::F(number) => f_key_code(number)?,
        KeyCode::Up => 111,
        KeyCode::Down => 116,
        KeyCode::Left => 113,
        KeyCode::Right => 114,
        KeyCode::Home => 110,
        KeyCode::End => 115,
        KeyCode::PageUp => 112,
        KeyCode::PageDown => 117,
        KeyCode::Tab => 23,
        KeyCode::Enter => 36,
        KeyCode::Backspace => 22,
        KeyCode::Delete => 119,
        KeyCode::Insert => 118,
        _ => return None,
    };

    parts.push(format!("code:{code}"));
    Some(parts.join(" + "))
}

/// Кириллица → латинская клавиша на той же физической позиции (ЙЦУКЕН).
fn latin_equivalent(ch: char) -> Option<char> {
    if ('\x01'..='\x1a').contains(&ch) {
        return Some((b'a' + (ch as u8 - 1)) as char);
    }
    let lower = ch.to_ascii_lowercase();
    if lower.is_ascii() {
        return Some(lower);
    }
    Some(match ch.to_lowercase().next()? {
        'й' => 'q',
        'ц' => 'w',
        'у' => 'e',
        'к' => 'r',
        'е' => 't',
        'н' => 'y',
        'г' => 'u',
        'ш' => 'i',
        'щ' => 'o',
        'з' => 'p',
        'ф' => 'a',
        'ы' => 's',
        'в' => 'd',
        'а' => 'f',
        'п' => 'g',
        'р' => 'h',
        'о' => 'j',
        'л' => 'k',
        'д' => 'l',
        'я' => 'z',
        'ч' => 'x',
        'с' => 'c',
        'м' => 'v',
        'и' => 'b',
        'т' => 'n',
        'ь' => 'm',
        'б' => ',',
        'ю' => '.',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[cfg(unix)]
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    #[cfg(unix)]
    struct Fixture(PathBuf);
    #[cfg(unix)]
    impl Fixture {
        fn new() -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "puptr-hotkeys-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn cli(&self) -> PathBuf {
            let path = self.0.join("pup tr's \"cli\"");
            std::fs::write(&path, "test fixture").unwrap();
            path
        }
    }
    #[cfg(unix)]
    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn first_assignment_appends_one_action_without_touching_user_bindings() {
        let fixture = Fixture::new();
        let original =
            "-- user's settings\r\no.rebind(\"SUPER + W\", \"Network\", { panel = \"network\" })";
        let updated =
            rewrite_binding(original, &ACTIONS[0], "ALT + code:53", &fixture.cli()).unwrap();
        assert!(updated.starts_with(original));
        let bindings = parse_binds(&updated);
        assert_eq!(bindings.len(), 2);
        assert_eq!(
            bindings[1],
            ("ALT + code:53".into(), ACTIONS[0].description.into())
        );
        assert!(!updated.contains(ACTIONS[1].description));
        assert!(
            updated.contains("'\\\\''"),
            "апостроф экранирован сначала для shell, потом Lua: {updated}"
        );
        assert!(updated.contains("\\\"cli\\\""));
    }

    #[cfg(unix)]
    #[test]
    fn reassignment_preserves_command_comments_and_line_endings() {
        let original = "-- o.bind(\"ALT + X\", \"Перевод: умный\", \"example\")\r\n  o.bind ( 'ALT + X', 'Перевод: умный', '/custom/command --flag') -- keep\r\n";
        let updated = rewrite_binding(
            original,
            &ACTIONS[0],
            "CTRL + code:53",
            Path::new("/missing-cli"),
        )
        .unwrap();
        assert_eq!(updated, original.replace("'ALT + X'", "\"CTRL + code:53\""));
        assert_eq!(parse_binds(&updated).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn commented_example_is_not_an_installed_binding() {
        let fixture = Fixture::new();
        let original = "-- o.bind(\"ALT + X\", \"Перевод: умный\", \"example\")\n";
        assert!(parse_binds(original).is_empty());
        let updated =
            rewrite_binding(original, &ACTIONS[0], "ALT + code:53", &fixture.cli()).unwrap();
        assert!(updated.starts_with(original));
        assert_eq!(parse_binds(&updated).len(), 1);
    }

    #[test]
    fn parser_supports_rebind_whitespace_single_quotes_and_nil_description() {
        let bindings = parse_binds(
            "o.rebind ( 'SUPER + W', 'Network', {})\n o.bind(\"ALT + X\", nil, \"cmd\")\n",
        );
        assert_eq!(
            bindings,
            vec![
                ("SUPER + W".into(), "Network".into()),
                ("ALT + X".into(), "".into())
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn refuses_duplicate_action_or_conflicting_combination() {
        let line = "o.bind(\"ALT + X\", \"Перевод: умный\", \"cmd\")\n";
        assert!(
            rewrite_binding(
                &line.repeat(2),
                &ACTIONS[0],
                "CTRL + X",
                Path::new("/missing")
            )
            .is_err()
        );
        assert!(
            rewrite_binding(line, &ACTIONS[1], "ALT + code:53", Path::new("/missing")).is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    fn creates_missing_file_and_makes_backup_before_reassignment() {
        let fixture = Fixture::new();
        let cli = fixture.cli();
        let path = fixture.0.join("hypr/bindings.lua");
        save_binding_file(&path, &ACTIONS[0], "ALT + code:53", &cli).unwrap();
        let original = std::fs::read_to_string(&path).unwrap();
        save_binding_file(&path, &ACTIONS[0], "CTRL + code:53", &cli).unwrap();
        assert_eq!(
            parse_binds(&std::fs::read_to_string(&path).unwrap())[0].0,
            "CTRL + code:53"
        );
        let backups: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("bindings.lua.bak.")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            std::fs::read_to_string(backups[0].path()).unwrap(),
            original
        );
        assert!(
            !std::fs::read_dir(path.parent().unwrap())
                .unwrap()
                .flatten()
                .any(|entry| entry.path().extension().is_some_and(|ext| ext == "tmp"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn rotates_old_hotkey_backups_beyond_limit() {
        let fixture = Fixture::new();
        let cli = fixture.cli();
        let path = fixture.0.join("bindings.lua");
        save_binding_file(&path, &ACTIONS[0], "ALT + code:53", &cli).unwrap();
        for key in [
            "CTRL + code:53",
            "ALT + code:54",
            "CTRL + code:54",
            "ALT + code:52",
            "CTRL + code:52",
            "ALT + code:28",
            "CTRL + code:28",
        ] {
            save_binding_file(&path, &ACTIONS[0], key, &cli).unwrap();
        }
        let backups: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("bindings.lua.bak.")
            })
            .collect();
        assert_eq!(backups.len(), MAX_BACKUPS);
    }

    #[cfg(unix)]
    #[test]
    fn failed_first_assignment_leaves_original_file_untouched() {
        let fixture = Fixture::new();
        let path = fixture.0.join("bindings.lua");
        let original = "-- user data\n";
        std::fs::write(&path, original).unwrap();
        assert!(
            save_binding_file(
                &path,
                &ACTIONS[0],
                "ALT + X",
                &fixture.0.join("missing-puptr")
            )
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn keeps_symlink_to_dotfiles() {
        let fixture = Fixture::new();
        let target = fixture.0.join("dotfiles.lua");
        let path = fixture.0.join("bindings.lua");
        std::fs::write(&target, "-- dotfiles\n").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        save_binding_file(&path, &ACTIONS[0], "ALT + X", &fixture.cli()).unwrap();
        assert!(
            std::fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            parse_binds(&std::fs::read_to_string(target).unwrap()).len(),
            1
        );
    }

    #[test]
    fn display_uses_readable_names_but_stored_combo_stays_physical() {
        assert_eq!(display_combo("ALT + code:53"), "Alt+X");
        assert_eq!(display_combo("CTRL + ALT + code:29"), "Ctrl+Alt+Y");
        assert_eq!(display_combo("SUPER + SHIFT + code:28"), "Super+Shift+T");
        assert_eq!(display_combo("CTRL + code:111"), "Ctrl+Up");
        assert_eq!(display_combo(""), "—");
    }

    #[test]
    fn unmodified_typing_and_control_characters_are_not_global_bindings() {
        assert!(warning("code:53").is_some());
        assert!(warning("SHIFT + code:53").is_some());
        assert!(warning("F8").is_none());
        assert!(warning("SHIFT + F8").is_none());
        assert!(lua_string("injected\ncommand").is_err());
    }

    #[test]
    fn normalizes_names_and_codes_to_the_same_key() {
        // Имя клавиши и физический код должны сравниваться одинаково.
        assert_eq!(
            normalize("SUPER + SHIFT + T").to_key(),
            normalize("SUPER + SHIFT + code:28").to_key()
        );
        // Порядок модификаторов не важен.
        assert_eq!(
            normalize("ALT + CTRL + code:53").to_key(),
            normalize("CTRL + ALT + code:53").to_key()
        );
    }

    #[test]
    fn cyrillic_maps_to_the_same_physical_key() {
        // «ч» в русской раскладке — та же клавиша, что X в английской.
        let event = KeyEvent::new(KeyCode::Char('ч'), KeyModifiers::ALT);
        assert_eq!(combo_from_key(&event).as_deref(), Some("ALT + code:53"));
    }

    #[test]
    fn builds_combo_from_keypress() {
        let event = KeyEvent::new(
            KeyCode::Char('y'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        );
        assert_eq!(
            combo_from_key(&event).as_deref(),
            Some("CTRL + ALT + code:29")
        );
    }

    #[test]
    fn warns_about_layout_switching_combo() {
        assert!(warning("CTRL + ALT + SHIFT + code:53").is_some());
        assert!(warning("CTRL + ALT + code:29").is_none());
    }

    #[test]
    fn parses_binds_from_lua_text() {
        let text = r#"
-- комментарий
o.bind("ALT + code:53", "Перевод: умный", "/x/puptr smart")
o.bind("SUPER + SHIFT + T", "Terminal", "foot")
"#;
        let binds = parse_binds(text);
        assert_eq!(binds.len(), 2);
        assert_eq!(binds[0].0, "ALT + code:53");
        assert_eq!(binds[0].1, "Перевод: умный");
    }

    #[test]
    fn reads_omarchy_bindings_when_present() {
        // На другой машине проверять нечего — тест не должен падать.
        if !std::path::Path::new("/usr/share/omarchy/default/hypr").exists() {
            return;
        }
        let busy = super::busy();
        assert!(
            !busy.is_empty(),
            "комбинации Omarchy должны читаться из их конфигов"
        );
        // В tiling.lua есть `o.bind("SUPER + J", "Toggle window split", …)`.
        // Имя клавиши должно сойтись с физическим кодом J (evdev 36 + 8 = 44).
        assert!(
            busy.contains_key(&normalize("SUPER + code:44").to_key()),
            "SUPER + J из Omarchy должен считаться занятой"
        );
    }

    #[test]
    fn our_own_bindings_are_not_reported_as_foreign() {
        let busy = super::busy();
        // Наши действия из bindings.lua не должны попадать в «занято системой».
        let key = normalize("ALT + code:53").to_key();
        assert!(
            !busy.contains_key(&key) || !busy[&key].contains("Перевод"),
            "свои строки не считаем чужими: {:?}",
            busy.get(&key)
        );
    }

    #[cfg(windows)]
    #[test]
    fn saves_windows_hotkeys_to_config_and_rejects_duplicates() {
        let dir = std::env::temp_dir().join(format!("puptr-tui-win-hotkey-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.toml");

        // Ctrl+Alt+T по умолчанию занят действием «Настройки» (tui).
        assert!(save_windows_binding_to(&cfg_path, &ACTIONS[0], "CTRL + ALT + code:28").is_err());
        save_windows_binding_to(&cfg_path, &ACTIONS[0], "CTRL + ALT + F9").unwrap();
        save_windows_binding_to(&cfg_path, &ACTIONS[1], "CTRL + ALT + F10").unwrap();
        save_windows_binding_to(&cfg_path, &ACTIONS[2], "CTRL + ALT + F11").unwrap();
        save_windows_binding_to(&cfg_path, &ACTIONS[3], "CTRL + ALT + F12").unwrap();
        save_windows_binding_to(&cfg_path, &ACTIONS[4], "CTRL + ALT + F8").unwrap();
        let saved = puptr_core::config::Config::load_from(&cfg_path).unwrap();
        assert_eq!(saved.desktop.hotkey, "Ctrl+Alt+F9");
        assert_eq!(saved.desktop.pick_compose_hotkey, "Ctrl+Alt+F10");
        assert_eq!(saved.desktop.pick_read_hotkey, "Ctrl+Alt+F11");
        assert_eq!(saved.desktop.tui_hotkey, "Ctrl+Alt+F12");
        assert_eq!(saved.desktop.clipboard_hotkey, "Ctrl+Alt+F8");

        assert!(save_windows_binding_to(&cfg_path, &ACTIONS[4], "CTRL + ALT + F9").is_err());
        assert!(save_windows_binding_to(&cfg_path, &ACTIONS[0], "ALT + code:118").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
