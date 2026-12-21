//! Встроенный офлайн-движок словарей StarDict (`.ifo` + `.idx` + `.dict` / `.dict.dz`).
//!
//! Работает полностью локально за миллисекунды без сети и сторонних процессов.
//! Совместим с базами словарей GoldenDict (ABBYY Lingvo, Oxford, Multitran,
//! корпоративные глоссарии в формате StarDict).

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use flate2::read::GzDecoder;

use crate::config::{self, StarDictSection};
use crate::engine::{Engine, Request};
use crate::error::{CoreError, Result};

/// Максимальное число словарных статей, объединяемых в одном облачке.
const MAX_MATCHES: usize = 4;
/// Ограничение длины одного словаря/статьи для безопасного чтения с диска.
const MAX_ENTRY_BYTES: usize = 64 * 1024;

/// Сводка об обнаруженном словаре StarDict (для интерфейса настроек).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictMeta {
    pub name: String,
    pub path: PathBuf,
    pub word_count: usize,
}

/// Каталог словарей по умолчанию: `<config_dir>/dicts`.
pub fn default_dicts_dir() -> PathBuf {
    config::config_dir().join("dicts")
}

/// Активные каталоги поиска словарей (пользовательские + дефолтный, если список пуст).
pub fn effective_dirs(configured: &[String]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = configured
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect();
    if out.is_empty() {
        out.push(default_dicts_dir());
    }
    out
}

/// Найти все валидные словари StarDict (`.ifo` с парным `.idx` и `.dict`/`.dict.dz`).
pub fn discover_dictionaries(configured: &[String]) -> Vec<DictMeta> {
    let mut found = Vec::new();
    for dir in effective_dirs(configured) {
        collect_ifo_files(&dir, 0, &mut found);
    }
    found.sort_by_key(|a| a.name.to_lowercase());
    found
}

fn collect_ifo_files(dir: &Path, depth: usize, out: &mut Vec<DictMeta>) {
    // Глубина 3 покрывает структуру папок GoldenDict без риска уйти в глубокие циклы.
    if depth > 3 || !dir.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_ifo_files(&path, depth + 1, out);
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ifo"))
        {
            if let Some(dict) = StarDictBook::open(&path) {
                out.push(DictMeta {
                    name: dict.name,
                    path,
                    word_count: dict.word_count,
                });
            }
        }
    }
}

pub struct StarDict {
    config: StarDictSection,
}

impl StarDict {
    pub fn new(config: StarDictSection) -> Self {
        Self { config }
    }
}

#[async_trait]
impl Engine for StarDict {
    fn id(&self) -> &'static str {
        "stardict"
    }

    async fn translate(&self, req: &Request) -> Result<String> {
        let query = normalize_query(&req.text);
        if query.is_empty() {
            return Err(CoreError::Engine(
                "stardict",
                "пустой запрос для словаря".into(),
            ));
        }
        let dirs = self.config.dirs.clone();
        tokio::task::spawn_blocking(move || lookup_in_dirs(&dirs, &query))
            .await
            .map_err(|err| CoreError::Engine("stardict", format!("ошибка поиска: {err}")))?
    }
}

fn lookup_in_dirs(dirs: &[String], query: &str) -> Result<String> {
    let metas = discover_dictionaries(dirs);
    if metas.is_empty() {
        let default_dir = effective_dirs(dirs)
            .into_iter()
            .next()
            .unwrap_or_else(default_dicts_dir);
        return Err(CoreError::Engine(
            "stardict",
            format!(
                "словари StarDict (.ifo/.idx/.dict) не найдены в {}",
                default_dir.display()
            ),
        ));
    }

    let query_lower = query.to_lowercase();
    let mut results: Vec<(String, String)> = Vec::new();
    for meta in metas {
        if results.len() >= MAX_MATCHES {
            break;
        }
        let Some(book) = StarDictBook::open(&meta.path) else {
            continue;
        };
        if let Some(def) = book.lookup(query, &query_lower) {
            results.push((book.name, def));
        }
    }

    if results.is_empty() {
        return Err(CoreError::Engine(
            "stardict",
            format!("в словарях StarDict не найдено «{query}»"),
        ));
    }

    if results.len() == 1 {
        Ok(results.remove(0).1)
    } else {
        Ok(results
            .into_iter()
            .map(|(name, text)| format!("[{name}]\n{text}"))
            .collect::<Vec<_>>()
            .join("\n\n"))
    }
}

/// Убрать крайние знаки препинания и кавычки при поиске выделенного слова.
fn normalize_query(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(|c: char| {
        matches!(
            c,
            '.' | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '"'
                | '\''
                | '«'
                | '»'
                | '“'
                | '”'
                | '('
                | ')'
                | '['
                | ']'
        )
    });
    trimmed.trim().to_string()
}

struct StarDictBook {
    name: String,
    word_count: usize,
    offset_bits: u8,
    same_type_sequence: String,
    idx_path: PathBuf,
    idx_gzipped: bool,
    dict_path: PathBuf,
    dict_gzipped: bool,
}

impl StarDictBook {
    fn open(ifo_path: &Path) -> Option<Self> {
        let text = fs::read_to_string(ifo_path).ok()?;
        let mut props = BTreeMap::new();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                props.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let stem = ifo_path.file_stem()?.to_str()?;
        let parent = ifo_path.parent()?;

        let idx_plain = parent.join(format!("{stem}.idx"));
        let idx_gz = parent.join(format!("{stem}.idx.gz"));
        let (idx_path, idx_gzipped) = if idx_plain.is_file() {
            (idx_plain, false)
        } else if idx_gz.is_file() {
            (idx_gz, true)
        } else {
            return None;
        };

        let dict_plain = parent.join(format!("{stem}.dict"));
        let dict_dz = parent.join(format!("{stem}.dict.dz"));
        let (dict_path, dict_gzipped) = if dict_plain.is_file() {
            (dict_plain, false)
        } else if dict_dz.is_file() {
            (dict_dz, true)
        } else {
            return None;
        };

        let name = props
            .get("bookname")
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| stem.to_string());
        let word_count = props
            .get("wordcount")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        let offset_bits = props
            .get("idxoffsetbits")
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|&b| b == 32 || b == 64)
            .unwrap_or(32);
        let same_type_sequence = props.get("sametypesequence").cloned().unwrap_or_default();

        Some(Self {
            name,
            word_count,
            offset_bits,
            same_type_sequence,
            idx_path,
            idx_gzipped,
            dict_path,
            dict_gzipped,
        })
    }

    fn lookup(&self, exact: &str, lower: &str) -> Option<String> {
        let idx_bytes = read_maybe_gzip(&self.idx_path, self.idx_gzipped)?;
        let (offset, size) = find_in_index(&idx_bytes, self.offset_bits, exact, lower)?;
        let clamped = (size as usize).min(MAX_ENTRY_BYTES);
        if clamped == 0 {
            return None;
        }
        let raw = read_dict_slice(&self.dict_path, self.dict_gzipped, offset, clamped)?;
        let text = decode_article(&raw, &self.same_type_sequence);
        let clean = strip_markup(&text);
        (!clean.is_empty()).then_some(clean)
    }
}

fn read_maybe_gzip(path: &Path, gzipped: bool) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let mut out = Vec::new();
    if gzipped {
        GzDecoder::new(file).read_to_end(&mut out).ok()?;
    } else {
        let mut file = file;
        file.read_to_end(&mut out).ok()?;
    }
    Some(out)
}

fn find_in_index(data: &[u8], offset_bits: u8, exact: &str, lower: &str) -> Option<(u64, u32)> {
    let off_len = if offset_bits == 64 { 8usize } else { 4usize };
    let mut pos = 0usize;
    let mut ci_match: Option<(u64, u32)> = None;

    while pos < data.len() {
        let rel_nul = data[pos..].iter().position(|&b| b == 0)?;
        let word_bytes = &data[pos..pos + rel_nul];
        pos += rel_nul + 1;
        if pos + off_len + 4 > data.len() {
            break;
        }
        let offset = if off_len == 8 {
            u64::from_be_bytes(data[pos..pos + 8].try_into().ok()?)
        } else {
            u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as u64
        };
        let size = u32::from_be_bytes(data[pos + off_len..pos + off_len + 4].try_into().ok()?);
        pos += off_len + 4;

        if let Ok(word) = std::str::from_utf8(word_bytes) {
            if word == exact {
                return Some((offset, size));
            }
            if ci_match.is_none() && word.to_lowercase() == lower {
                ci_match = Some((offset, size));
            }
        }
    }
    ci_match
}

fn read_dict_slice(path: &Path, gzipped: bool, offset: u64, size: usize) -> Option<Vec<u8>> {
    let mut file = File::open(path).ok()?;
    if !gzipped {
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = vec![0u8; size];
        file.read_exact(&mut buf).ok()?;
        return Some(buf);
    }
    // dictzip (`.dict.dz`) — это стандартный поток gzip; пропускаем `offset` байт и читаем `size`.
    let mut decoder = GzDecoder::new(file);
    std::io::copy(&mut (&mut decoder).take(offset), &mut std::io::sink()).ok()?;
    let mut buf = vec![0u8; size];
    decoder.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn decode_article(raw: &[u8], same_type_sequence: &str) -> String {
    if !same_type_sequence.is_empty() {
        // При одном типе (обычно 'm', 'g', 'h', 'x') всё содержимое — одна строка UTF-8.
        if same_type_sequence.len() == 1 {
            return String::from_utf8_lossy(raw).into_owned();
        }
        // Несколько полей подряд: текстовые разделены NUL.
        let parts: Vec<String> = raw
            .split(|&b| b == 0)
            .filter(|slice| !slice.is_empty())
            .map(|slice| String::from_utf8_lossy(slice).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        return parts.join("\n");
    }

    // Без sametypesequence: каждый блок начинается с 1-байтового идентификатора типа.
    let mut pos = 0usize;
    let mut parts = Vec::new();
    while pos < raw.len() {
        let kind = raw[pos] as char;
        pos += 1;
        if kind.is_ascii_lowercase() {
            let end = raw[pos..]
                .iter()
                .position(|&b| b == 0)
                .map(|rel| pos + rel)
                .unwrap_or(raw.len());
            let s = String::from_utf8_lossy(&raw[pos..end]).trim().to_string();
            if !s.is_empty() {
                parts.push(s);
            }
            pos = (end + 1).min(raw.len());
        } else if pos + 4 <= raw.len() {
            let len = u32::from_be_bytes(raw[pos..pos + 4].try_into().unwrap()) as usize;
            pos = pos.saturating_add(4 + len).min(raw.len());
        } else {
            break;
        }
    }
    if parts.is_empty() {
        String::from_utf8_lossy(raw).into_owned()
    } else {
        parts.join("\n")
    }
}

/// Очистить HTML / XDXF / Pango-разметку в аккуратный читаемый текст для облачка.
fn strip_markup(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            for tc in chars.by_ref() {
                if tc == '>' {
                    break;
                }
                tag.push(tc);
            }
            let lower = tag.trim().to_ascii_lowercase();
            let is_break = lower.starts_with("br")
                || matches!(
                    lower.as_str(),
                    "/p" | "/div" | "/tr" | "/li" | "/k" | "/dtrn"
                );
            if is_break && !out.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push(ch);
        }
    }

    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");

    let lines: Vec<&str> = decoded
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::Lang;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;

    fn write_test_dict(
        dir: &Path,
        stem: &str,
        bookname: &str,
        entries: &[(&str, &str)],
        gzip: bool,
    ) {
        fs::create_dir_all(dir).unwrap();
        let mut dict_bytes = Vec::new();
        let mut idx_bytes = Vec::new();
        for (word, def) in entries {
            let offset = dict_bytes.len() as u32;
            let bytes = def.as_bytes();
            dict_bytes.extend_from_slice(bytes);
            idx_bytes.extend_from_slice(word.as_bytes());
            idx_bytes.push(0);
            idx_bytes.extend_from_slice(&offset.to_be_bytes());
            idx_bytes.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        }

        let ifo = format!(
            "StarDict's dict ifo file\nversion=2.4.2\nwordcount={}\nidxfilesize={}\nbookname={bookname}\nsametypesequence=h\n",
            entries.len(),
            idx_bytes.len()
        );
        fs::write(dir.join(format!("{stem}.ifo")), ifo).unwrap();
        fs::write(dir.join(format!("{stem}.idx")), &idx_bytes).unwrap();
        if gzip {
            let mut enc = GzEncoder::new(Vec::new(), Compression::default());
            enc.write_all(&dict_bytes).unwrap();
            let compressed = enc.finish().unwrap();
            fs::write(dir.join(format!("{stem}.dict.dz")), compressed).unwrap();
        } else {
            fs::write(dir.join(format!("{stem}.dict")), &dict_bytes).unwrap();
        }
    }

    #[tokio::test]
    async fn looks_up_plain_and_dictzip_stardict_entries_with_markup_stripping() {
        let dir = std::env::temp_dir().join(format!("puptr-stardict-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        write_test_dict(
            &dir,
            "corp",
            "Corp Glossary",
            &[(
                "SLA",
                "<b>Service Level Agreement</b><br/>Соглашение об уровне сервиса",
            )],
            false,
        );
        write_test_dict(
            &dir,
            "enru",
            "En-Ru Compact",
            &[
                ("hello", "<k>hello</k><dtrn>привет &amp; здравствуй</dtrn>"),
                ("world", "мир"),
            ],
            true,
        );

        let dirs = vec![dir.display().to_string()];
        let discovered = discover_dictionaries(&dirs);
        assert_eq!(discovered.len(), 2);

        let engine = StarDict::new(StarDictSection { dirs });
        let sla = engine
            .translate(&Request::new("  sla, ", Lang::auto(), Lang::new("ru")))
            .await
            .unwrap();
        assert_eq!(sla, "Service Level Agreement\nСоглашение об уровне сервиса");

        let hello = engine
            .translate(&Request::new("Hello!", Lang::auto(), Lang::new("ru")))
            .await
            .unwrap();
        assert_eq!(hello, "hello\nпривет & здравствуй");

        let missing = engine
            .translate(&Request::new(
                "nonexistentword",
                Lang::auto(),
                Lang::new("ru"),
            ))
            .await
            .unwrap_err()
            .to_string();
        assert!(missing.contains("не найдено"), "{missing}");

        let _ = fs::remove_dir_all(&dir);
    }
}
