//! Управление компактными языковыми пакетами (`.lp`) для офлайн-определения языка.
//!
//! Зачем пакеты вынесены из бинарника: раньше `lingua` вшивала ~100 МБ моделей
//! 21 языка прямо в `puptr.exe`. Теперь в бинарник вшиты только базовые пакеты
//! (`ru`, `en`, `uk` — ~180 КБ суммарно), а остальные 18 языков можно
//! устанавливать и удалять прямо из настроек или положить рядом с программой
//! в папку `langpacks/` для работы в закрытом контуре без интернета.

#[cfg(any(feature = "detect", feature = "network"))]
use std::collections::HashMap;
use std::fs;
#[cfg(any(feature = "detect", feature = "network"))]
use std::path::Path;
use std::path::PathBuf;

use crate::config;
use crate::lang::is_supported_language;

/// Магический заголовок формата языкового пакета `puptr`.
pub const MAGIC: &[u8; 8] = b"PUPTRLP1";

/// Максимальный допустимый размер одного сжатого пакета (защита от мусора).
#[cfg(any(feature = "detect", feature = "network"))]
const MAX_PACK_BYTES: usize = 2 * 1024 * 1024;

/// Максимальный допустимый размер распакованного пакета (защита от gzip-бомбы).
#[cfg(any(feature = "detect", feature = "network"))]
const MAX_UNCOMPRESSED_PACK_BYTES: usize = 4 * 1024 * 1024;

/// Языки, встроенные в бинарник по умолчанию (~180 КБ суммарно).
///
/// `ru` и `en` обеспечивают базовый сценарий из коробки, а `uk` позволяет
/// корректно различать неоднозначную кириллицу (`ок`, `да` и т.п.) без
/// ложных автовставок, даже если пользователь не скачал ни одного пакета.
pub const BUILTIN_CODES: &[&str] = &["ru", "en", "uk"];

/// Популярный набор пакетов для установки одной кнопкой в настройках.
pub const POPULAR_CODES: &[&str] = &["de", "fr", "es", "it", "pt", "pl", "vi", "ko", "zh", "ja"];

/// Размер встроенных пакетов на диске (для отображения в GUI без вшивания байтов).
#[cfg(not(feature = "detect"))]
const BUILTIN_SIZES: &[(&str, u64)] = &[("ru", 63_029), ("en", 58_400), ("uk", 63_692)];

/// Встроенные байты базовых языковых пакетов (только там, где включена фича `detect`).
#[cfg(feature = "detect")]
const BUILTIN_RU: &[u8] = include_bytes!("../../../assets/langpacks/ru.lp");
#[cfg(feature = "detect")]
const BUILTIN_EN: &[u8] = include_bytes!("../../../assets/langpacks/en.lp");
#[cfg(feature = "detect")]
const BUILTIN_UK: &[u8] = include_bytes!("../../../assets/langpacks/uk.lp");

/// Состояние языкового пакета.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackStatus {
    /// Встроен в бинарник, удалять нельзя.
    BuiltIn { bytes: u64 },
    /// Установлен локально на диске (`<config_dir>/langpacks/` или `<exe_dir>/langpacks/`).
    Installed {
        bytes: u64,
        path: PathBuf,
        removable: bool,
    },
    /// Не установлен — можно скачать или скопировать в `langpacks/`.
    Available,
}

impl PackStatus {
    pub fn is_ready(&self) -> bool {
        !matches!(self, Self::Available)
    }

    pub fn bytes(&self) -> u64 {
        match self {
            Self::BuiltIn { bytes } | Self::Installed { bytes, .. } => *bytes,
            Self::Available => 0,
        }
    }

    pub fn code_str(&self) -> &'static str {
        match self {
            Self::BuiltIn { .. } => "builtin",
            Self::Installed { .. } => "installed",
            Self::Available => "available",
        }
    }
}

/// Распакованная n-граммная модель одного языка.
#[cfg(any(feature = "detect", feature = "network"))]
#[derive(Clone, Debug)]
pub struct LangPack {
    pub code: String,
    pub ngrams: HashMap<String, f64>,
}

/// Является ли код языка встроенным в бинарник.
pub fn is_builtin(code: &str) -> bool {
    let lower = code.to_lowercase();
    BUILTIN_CODES.contains(&lower.as_str())
}

/// Пользовательский каталог скачанных языковых пакетов (`<config_dir>/langpacks`).
pub fn langpacks_dir() -> PathBuf {
    config::config_dir().join("langpacks")
}

/// Путь к конкретному пакету в пользовательском каталоге.
pub fn user_pack_path(code: &str) -> PathBuf {
    langpacks_dir().join(format!("{}.lp", code.to_lowercase()))
}

/// Портативный каталог `langpacks/` рядом с исполняемым файлом (для офлайн-раздачи).
fn exe_langpacks_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("langpacks")))
}

/// Каталог пакетов в дереве исходников — используется при установке без сети,
/// а также в `cargo test` и в офлайн-аудите `AUDIT_LANGUAGE_CASES`.
#[cfg(any(feature = "detect", feature = "network"))]
fn repo_langpacks_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets")
        .join("langpacks")
}

/// Нужно ли автоматически подхватывать пакеты прямо из `assets/langpacks` репозитория
/// (для unit-тестов и контрактного офлайн-аудита CI с пустым `XDG_CONFIG_HOME`).
#[cfg(feature = "detect")]
fn allow_repo_autoload() -> bool {
    cfg!(test) || std::env::var_os("AUDIT_LANGUAGE_CASES").is_some()
}

/// Найти локальный файл пакета для рабочего статуса и загрузки.
fn find_installed_file(code: &str) -> Option<(PathBuf, bool)> {
    let lower = code.to_lowercase();
    if !is_supported_language(&lower) {
        return None;
    }
    let file_name = format!("{lower}.lp");

    if let Some(env_dir) = std::env::var_os("PUPTR_LANGPACKS_DIR") {
        let candidate = PathBuf::from(env_dir).join(&file_name);
        if candidate.is_file() {
            return Some((candidate, false));
        }
    }

    let user_path = user_pack_path(&lower);
    if user_path.is_file() {
        return Some((user_path, true));
    }

    if let Some(exe_dir) = exe_langpacks_dir() {
        let candidate = exe_dir.join(&file_name);
        if candidate.is_file() {
            return Some((candidate, false));
        }
    }

    None
}

/// Узнать статус пакета для отображения в интерфейсе настроек.
pub fn pack_status(code: &str) -> PackStatus {
    let lower = code.to_lowercase();
    if is_builtin(&lower) {
        #[cfg(feature = "detect")]
        let bytes = builtin_bytes(&lower).map(|b| b.len() as u64).unwrap_or(0);
        #[cfg(not(feature = "detect"))]
        let bytes = BUILTIN_SIZES
            .iter()
            .find(|(c, _)| *c == lower)
            .map(|(_, s)| *s)
            .unwrap_or(0);
        return PackStatus::BuiltIn { bytes };
    }

    if let Some((path, removable)) = find_installed_file(&lower)
        && let Ok(meta) = fs::metadata(&path)
    {
        return PackStatus::Installed {
            bytes: meta.len(),
            path,
            removable,
        };
    }

    PackStatus::Available
}

#[cfg(feature = "detect")]
fn builtin_bytes(code: &str) -> Option<&'static [u8]> {
    match code {
        "ru" => Some(BUILTIN_RU),
        "en" => Some(BUILTIN_EN),
        "uk" => Some(BUILTIN_UK),
        _ => None,
    }
}

/// Разобрать и провалидировать сжатый пакет `.lp`.
#[cfg(any(feature = "detect", feature = "network"))]
pub fn parse_pack(compressed: &[u8]) -> Result<LangPack, String> {
    use flate2::read::GzDecoder;
    use std::io::Read;

    if compressed.len() > MAX_PACK_BYTES {
        return Err("файл языкового пакета превышает допустимый размер".into());
    }
    let decoder = GzDecoder::new(compressed);
    let mut raw = Vec::new();
    decoder
        .take((MAX_UNCOMPRESSED_PACK_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .map_err(|e| format!("не удалось распаковать языковой пакет: {e}"))?;
    if raw.len() > MAX_UNCOMPRESSED_PACK_BYTES {
        return Err("распакованный языковой пакет превышает допустимый размер".into());
    }

    if raw.len() < 13 || &raw[..8] != MAGIC {
        return Err("неверный заголовок языкового пакета".into());
    }
    let mut pos = 8usize;
    let code_len = raw[pos] as usize;
    pos += 1;
    if code_len == 0 || pos + code_len + 4 > raw.len() {
        return Err("повреждён код языка в пакете".into());
    }
    let code = std::str::from_utf8(&raw[pos..pos + code_len])
        .map_err(|_| "невалидный UTF-8 в коде языка".to_string())?
        .to_lowercase();
    pos += code_len;

    let count = u32::from_le_bytes(raw[pos..pos + 4].try_into().unwrap()) as usize;
    pos += 4;
    if count == 0 || count > 200_000 {
        return Err("некорректное число n-грамм в пакете".into());
    }

    let mut ngrams = HashMap::with_capacity(count);
    for _ in 0..count {
        if pos >= raw.len() {
            return Err("неожиданный конец языкового пакета".into());
        }
        let nlen = raw[pos] as usize;
        pos += 1;
        if nlen == 0 || pos + nlen + 2 > raw.len() {
            return Err("повреждённая запись n-граммы в пакете".into());
        }
        let ngram = std::str::from_utf8(&raw[pos..pos + nlen])
            .map_err(|_| "невалидный UTF-8 в n-грамме".to_string())?;
        pos += nlen;
        let q = i16::from_le_bytes(raw[pos..pos + 2].try_into().unwrap());
        pos += 2;
        ngrams.insert(ngram.to_owned(), f64::from(q) / 1000.0);
    }

    Ok(LangPack { code, ngrams })
}

/// Загрузить модель языка для детектора (встроенную или с диска).
#[cfg(feature = "detect")]
pub fn load_pack(code: &str) -> Option<LangPack> {
    let lower = code.to_lowercase();
    if let Some(bytes) = builtin_bytes(&lower) {
        return parse_pack(bytes).ok();
    }
    if let Some((path, _)) = find_installed_file(&lower)
        && let Ok(bytes) = fs::read(&path)
        && let Ok(pack) = parse_pack(&bytes)
        && pack.code == lower
    {
        return Some(pack);
    }
    if allow_repo_autoload() {
        let candidate = repo_langpacks_dir().join(format!("{lower}.lp"));
        if let Ok(bytes) = fs::read(&candidate)
            && let Ok(pack) = parse_pack(&bytes)
            && pack.code == lower
        {
            return Some(pack);
        }
    }
    None
}

/// Удалить пользовательский языковой пакет. Встроенные пакеты не удаляются.
pub fn remove_pack(code: &str) -> Result<(), String> {
    let lower = code.to_lowercase();
    if !is_supported_language(&lower) {
        return Err(format!("неподдерживаемый код языка: {lower}"));
    }
    if is_builtin(&lower) {
        return Err(format!("язык {lower} встроен в программу и не удаляется"));
    }
    let path = user_pack_path(&lower);
    if path.is_file() {
        fs::remove_file(&path).map_err(|e| format!("не удалось удалить пакет {lower}: {e}"))?;
    }
    Ok(())
}

/// Список URL для скачивания языкового пакета (можно переопределить через `PUPTR_LANGPACKS_URL`).
#[cfg(feature = "network")]
fn download_urls(code: &str) -> Vec<String> {
    let lower = code.to_lowercase();
    if let Ok(base) = std::env::var("PUPTR_LANGPACKS_URL") {
        let base = base.trim().trim_end_matches('/');
        if !base.is_empty() {
            return vec![format!("{base}/{lower}.lp")];
        }
    }
    vec![format!(
        "https://raw.githubusercontent.com/dcnck/puptr/master/assets/langpacks/{lower}.lp"
    )]
}

/// Установить языковой пакет в `<config_dir>/langpacks/<code>.lp`.
///
/// Сначала ищет локальную копию (в `<exe_dir>/langpacks/` или в дереве исходников,
/// чтобы установка работала мгновенно и даже без интернета), и только если локально
/// пакета нет — скачивает по HTTPS. Перед записью пакет полностью проверяется.
#[cfg(feature = "network")]
pub async fn install_pack(code: &str) -> Result<PackStatus, String> {
    let lower = code.to_lowercase();
    if !is_supported_language(&lower) {
        return Err(format!("неподдерживаемый код языка: {lower}"));
    }
    if is_builtin(&lower) {
        return Ok(pack_status(&lower));
    }

    // 1. Локальные офлайн-источники (портативная папка или репозиторий сборки).
    let file_name = format!("{lower}.lp");
    let local_candidates = [
        exe_langpacks_dir().map(|d| d.join(&file_name)),
        Some(repo_langpacks_dir().join(&file_name)),
    ];
    let mut payload: Option<Vec<u8>> = None;
    for candidate in local_candidates.into_iter().flatten() {
        if candidate.is_file()
            && let Ok(bytes) = fs::read(&candidate)
            && let Ok(pack) = parse_pack(&bytes)
            && pack.code == lower
        {
            payload = Some(bytes);
            break;
        }
    }

    // 2. Если локального пакета нет — скачиваем с GitHub.
    let bytes = match payload {
        Some(local) => local,
        None => download_pack_bytes(&lower).await?,
    };

    // 3. Строгая проверка целостности и кода языка перед атомарной записью.
    let parsed = parse_pack(&bytes)?;
    if parsed.code != lower {
        return Err(format!(
            "пакет содержит язык {}, ожидался {lower}",
            parsed.code
        ));
    }

    let dir = langpacks_dir();
    fs::create_dir_all(&dir)
        .map_err(|e| format!("не удалось создать папку языковых пакетов: {e}"))?;
    let target = user_pack_path(&lower);
    let tmp = dir.join(format!("{lower}.lp.tmp"));
    fs::write(&tmp, &bytes).map_err(|e| format!("не удалось записать пакет {lower}: {e}"))?;
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("не удалось сохранить пакет {lower}: {e}")
    })?;

    Ok(pack_status(&lower))
}

#[cfg(feature = "network")]
async fn download_pack_bytes(code: &str) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("puptr")
        .build()
        .map_err(|e| format!("не удалось инициализировать HTTP-клиент: {e}"))?;

    let mut last_err = String::from("не удалось скачать языковой пакет");
    for url in download_urls(code) {
        match client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => {
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|e| format!("ошибка чтения ответа при скачивании: {e}"))?;
                if bytes.len() > MAX_PACK_BYTES {
                    last_err = "скачанный пакет слишком большой".into();
                    continue;
                }
                return Ok(bytes.to_vec());
            }
            Ok(resp) => {
                last_err = format!(
                    "сервер вернул HTTP {} при скачивании пакета {code}",
                    resp.status().as_u16()
                );
            }
            Err(_) => {
                last_err = format!(
                    "нет доступа к сети для скачивания пакета {code} (в закрытом контуре положите {code}.lp в папку langpacks)"
                );
            }
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_packs_are_non_removable_and_parseable() {
        for code in BUILTIN_CODES {
            assert!(is_builtin(code));
            assert!(remove_pack(code).is_err());
            assert!(matches!(pack_status(code), PackStatus::BuiltIn { bytes } if bytes > 0));
            #[cfg(feature = "detect")]
            {
                let pack = load_pack(code).expect("builtin pack loads");
                assert_eq!(pack.code, *code);
                assert!(pack.ngrams.len() > 1000);
            }
        }
    }

    #[cfg(any(feature = "detect", feature = "network"))]
    #[test]
    fn parse_pack_rejects_corrupt_data() {
        assert!(parse_pack(b"not gzip at all").is_err());
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, b"BADMAGIC1234567890").unwrap();
        let bad = gz.finish().unwrap();
        assert!(parse_pack(&bad).is_err());
    }

    #[test]
    fn remove_pack_rejects_path_traversal_and_unknown_codes() {
        for bad in ["../config", "..\\evil", "en/../../x", "zz", ""] {
            assert!(remove_pack(bad).is_err(), "ожидался отказ для {bad:?}");
        }
    }

    #[cfg(any(feature = "detect", feature = "network"))]
    #[test]
    fn parse_pack_rejects_gzip_decompression_bomb() {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        // 5 МБ нулей сжимаются в ~5 КБ, но должны быть остановлены лимитом распаковки.
        let zeros = vec![0u8; 5 * 1024 * 1024];
        std::io::Write::write_all(&mut gz, &zeros).unwrap();
        let bomb = gz.finish().unwrap();
        assert!(bomb.len() < MAX_PACK_BYTES);
        assert!(parse_pack(&bomb).is_err());
    }
}
