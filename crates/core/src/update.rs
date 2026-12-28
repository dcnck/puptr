//! Проверка и верификация обновлений `puptr` через GitHub Releases.
//!
//! Модуль кроссплатформенный: здесь только парсинг SemVer, обращение к
//! публичному API GitHub Releases и проверка целостности файлов по `SHA256SUMS.txt`.
//! Само применение обновления на Windows живёт в `puptr-platform`.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Текущая версия приложения (берётся из корневого `Cargo.toml`).
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Публичный URL последнего стабильного релиза GitHub (основной канал).
pub const LATEST_RELEASE_API_URL: &str = "https://api.github.com/repos/dcnck/puptr/releases/latest";

/// Публичный URL списка релизов GitHub (для beta/prerelease-установок,
/// чтобы видеть как новые пререлизы, так и стабильные релизы).
pub const RELEASES_API_URL: &str = "https://api.github.com/repos/dcnck/puptr/releases?per_page=10";

/// Выбрать endpoint GitHub API для текущей версии (стабильный или с пререлизами).
pub fn api_url_for_version(current_version: &str) -> &'static str {
    if SemVer::parse(current_version).is_some_and(|v| v.is_prerelease()) {
        RELEASES_API_URL
    } else {
        LATEST_RELEASE_API_URL
    }
}

/// Страница релизов в браузере (запасная ссылка, если релизов ещё нет).
pub const RELEASES_PAGE_URL: &str = "https://github.com/dcnck/puptr/releases";

const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_CHECKSUMS_BYTES: usize = 64 * 1024;
const MAX_UPDATE_ASSET_BYTES: usize = 100 * 1024 * 1024;

/// Проверить, что URL указывает строго по HTTPS на доверенный хост GitHub (без userinfo).
pub fn is_trusted_github_https_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    host == "github.com" || host == "api.github.com" || host.ends_with(".githubusercontent.com")
}

/// Проверить, что ссылка ведёт строго на страницу репозитория `dcnck/puptr` на GitHub.
pub fn is_trusted_repo_page_url(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw.trim()) else {
        return false;
    };
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    if !parsed
        .host_str()
        .is_some_and(|h| h.eq_ignore_ascii_case("github.com"))
    {
        return false;
    }
    let path = parsed.path();
    path == "/dcnck/puptr" || path.starts_with("/dcnck/puptr/")
}

/// Разобранная версия в формате SemVer 2.0.0 (`major.minor.patch[-prerelease]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    /// Разобрать строку версии вроде `"0.1.0-beta.2"` или `"v1.2.3+build.4"`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        // Отбрасываем build-метаданные (`+...`), по SemVer 2.0.0 они не влияют на порядок.
        let without_build = without_v.split('+').next()?;
        let (core, pre) = match without_build.split_once('-') {
            Some((c, p)) if !p.is_empty() => (c, Some(p.to_string())),
            Some(_) => return None,
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = parts.next()?.parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        self.pre.is_some()
    }
}

fn cmp_pre_segment(a: &str, b: &str) -> Ordering {
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(na), Ok(nb)) => na.cmp(&nb),
        // По SemVer 2.0.0 числовой идентификатор всегда меньше строкового.
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                // Стабильный релиз всегда новее пререлиза той же версии.
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => {
                    let mut ia = a.split('.');
                    let mut ib = b.split('.');
                    loop {
                        match (ia.next(), ib.next()) {
                            (Some(sa), Some(sb)) => {
                                let ord = cmp_pre_segment(sa, sb);
                                if ord != Ordering::Equal {
                                    return ord;
                                }
                            }
                            (None, Some(_)) => return Ordering::Less,
                            (Some(_), None) => return Ordering::Greater,
                            (None, None) => return Ordering::Equal,
                        }
                    }
                }
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Файл-артефакт внутри GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// Результат проверки обновлений.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub has_update: bool,
    pub no_releases_yet: bool,
    pub is_prerelease: bool,
    pub release_url: String,
    pub notes: String,
    pub setup_asset: Option<ReleaseAsset>,
    pub portable_asset: Option<ReleaseAsset>,
    pub checksums_asset: Option<ReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn select_best_release(releases: Vec<GhRelease>, current_raw: &str) -> UpdateInfo {
    let current_ver = SemVer::parse(current_raw);
    let allow_prereleases = current_ver.as_ref().is_some_and(SemVer::is_prerelease);

    let mut best: Option<(SemVer, GhRelease)> = None;
    for rel in releases {
        if rel.draft {
            continue;
        }
        let Some(ver) = SemVer::parse(&rel.tag_name) else {
            continue;
        };
        let is_pre = rel.prerelease || ver.is_prerelease();
        if is_pre && !allow_prereleases {
            continue;
        }
        let take = match &best {
            None => true,
            Some((best_ver, _)) => ver > *best_ver,
        };
        if take {
            best = Some((ver, rel));
        }
    }

    let Some((best_ver, rel)) = best else {
        return UpdateInfo {
            current_version: current_raw.to_string(),
            latest_version: current_raw.to_string(),
            tag_name: format!("v{current_raw}"),
            has_update: false,
            no_releases_yet: true,
            is_prerelease: allow_prereleases,
            release_url: RELEASES_PAGE_URL.to_string(),
            notes: String::new(),
            setup_asset: None,
            portable_asset: None,
            checksums_asset: None,
        };
    };

    let has_update = match current_ver {
        Some(ref cur) => best_ver > *cur,
        None => rel.tag_name.trim_start_matches(['v', 'V']) != current_raw,
    };

    let mut setup_asset = None;
    let mut portable_asset = None;
    let mut checksums_asset = None;

    for asset in rel.assets {
        let lower = asset.name.to_ascii_lowercase();
        let mapped = ReleaseAsset {
            name: asset.name,
            url: asset.browser_download_url,
            size: asset.size,
        };
        if lower.ends_with("-windows-x64-setup.exe") {
            setup_asset = Some(mapped);
        } else if lower.ends_with("-windows-x64-portable.zip") {
            portable_asset = Some(mapped);
        } else if lower == "sha256sums.txt" {
            checksums_asset = Some(mapped);
        }
    }

    let latest_version = rel
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();

    UpdateInfo {
        current_version: current_raw.to_string(),
        latest_version,
        tag_name: rel.tag_name,
        has_update,
        no_releases_yet: false,
        is_prerelease: rel.prerelease || best_ver.is_prerelease(),
        release_url: if rel.html_url.is_empty() {
            RELEASES_PAGE_URL.to_string()
        } else {
            rel.html_url
        },
        notes: rel.body.unwrap_or_default().trim().to_string(),
        setup_asset,
        portable_asset,
        checksums_asset,
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum GhReleasesPayload {
    Single(Box<GhRelease>),
    List(Vec<GhRelease>),
}

/// Проверить наличие более свежей версии на GitHub Releases.
pub async fn check_latest(client: &reqwest::Client) -> std::result::Result<UpdateInfo, String> {
    check_latest_from(
        client,
        api_url_for_version(CURRENT_VERSION),
        CURRENT_VERSION,
    )
    .await
}

/// Проверить обновления по указанному URL (удобно для тестов).
pub async fn check_latest_from(
    client: &reqwest::Client,
    api_url: &str,
    current_version: &str,
) -> std::result::Result<UpdateInfo, String> {
    let resp = client
        .get(api_url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header(
            reqwest::header::USER_AGENT,
            format!("puptr/{current_version}"),
        )
        .timeout(CHECK_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("не удалось подключиться к GitHub: {}", e.without_url()))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        // Для `/releases/latest` GitHub возвращает 404, если стабильных релизов ещё нет.
        if api_url.trim_end_matches('/').ends_with("/releases/latest") {
            return Ok(select_best_release(Vec::new(), current_version));
        }
        return Err(
            "репозиторий недоступен (HTTP 404) — проверьте, что dcnck/puptr публичный на GitHub"
                .into(),
        );
    }

    let status = resp.status();
    if !status.is_success() {
        return Err(format!("GitHub API вернул статус {}", status.as_u16()));
    }

    let payload: GhReleasesPayload = resp.json().await.map_err(|e| {
        format!(
            "не удалось разобрать ответ GitHub Releases: {}",
            e.without_url()
        )
    })?;
    let releases = match payload {
        GhReleasesPayload::Single(rel) => vec![*rel],
        GhReleasesPayload::List(list) => list,
    };

    Ok(select_best_release(releases, current_version))
}

/// Разобрать файл контрольных сумм `SHA256SUMS.txt` (`<hex>  <filename>` или `<hex> *<filename>`).
pub fn parse_sha256_sums(contents: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let Some(hash_raw) = parts.next() else {
            continue;
        };
        let Some(rest) = parts.next() else {
            continue;
        };
        let hash = hash_raw.trim().to_ascii_lowercase();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let name = rest
            .trim()
            .trim_start_matches('*')
            .trim()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_string();
        if !name.is_empty() {
            map.insert(name, hash);
        }
    }
    map
}

/// Вычислить SHA-256 в нижнем регистре hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Проверить совпадение SHA-256 буфера с ожидаемой hex-строкой.
pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> bool {
    let expected = expected_hex.trim().to_ascii_lowercase();
    expected.len() == 64 && sha256_hex(bytes) == expected
}

/// Скачать файл обновления и обязательно сверить его SHA-256 с `SHA256SUMS.txt`.
pub async fn download_verified(
    _client: &reqwest::Client,
    asset: &ReleaseAsset,
    checksums: &ReleaseAsset,
    dest: &Path,
) -> std::result::Result<(), String> {
    // Разрешаем только HTTPS с доверенных хостов GitHub и запрещаем понижение до HTTP при редиректе.
    if !is_trusted_github_https_url(&asset.url) || !is_trusted_github_https_url(&checksums.url) {
        return Err("ссылка обновления должна указывать на доверенный HTTPS-адрес GitHub".into());
    }

    let strict_client = reqwest::Client::builder()
        .https_only(true)
        .timeout(DOWNLOAD_TIMEOUT)
        .user_agent(format!("puptr/{CURRENT_VERSION}"))
        .build()
        .map_err(|e| format!("не удалось инициализировать HTTPS-клиент: {e}"))?;

    let sums_resp = strict_client
        .get(&checksums.url)
        .timeout(CHECK_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("не удалось скачать SHA256SUMS.txt: {}", e.without_url()))?;
    if !sums_resp.status().is_success() {
        return Err(format!(
            "не удалось скачать SHA256SUMS.txt (HTTP {})",
            sums_resp.status().as_u16()
        ));
    }
    if sums_resp
        .content_length()
        .is_some_and(|n| n > MAX_CHECKSUMS_BYTES as u64)
    {
        return Err("файл SHA256SUMS.txt превышает допустимый размер".into());
    }
    let sums_bytes = sums_resp
        .bytes()
        .await
        .map_err(|e| format!("ошибка чтения SHA256SUMS.txt: {}", e.without_url()))?;
    if sums_bytes.len() > MAX_CHECKSUMS_BYTES {
        return Err("файл SHA256SUMS.txt превышает допустимый размер".into());
    }
    let sums_text = String::from_utf8_lossy(&sums_bytes);
    let sums = parse_sha256_sums(&sums_text);
    let expected_hash = sums.get(&asset.name).ok_or_else(|| {
        format!(
            "в SHA256SUMS.txt отсутствует контрольная сумма для {}",
            asset.name
        )
    })?;

    let bin_resp = strict_client
        .get(&asset.url)
        .timeout(DOWNLOAD_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("не удалось скачать {}: {}", asset.name, e.without_url()))?;
    if !bin_resp.status().is_success() {
        return Err(format!(
            "не удалось скачать {} (HTTP {})",
            asset.name,
            bin_resp.status().as_u16()
        ));
    }
    if bin_resp
        .content_length()
        .is_some_and(|n| n > MAX_UPDATE_ASSET_BYTES as u64)
    {
        return Err(format!(
            "файл {} превышает допустимый размер обновления",
            asset.name
        ));
    }
    let bytes = bin_resp
        .bytes()
        .await
        .map_err(|e| format!("ошибка чтения {}: {}", asset.name, e.without_url()))?;
    if bytes.len() > MAX_UPDATE_ASSET_BYTES {
        return Err(format!(
            "файл {} превышает допустимый размер обновления",
            asset.name
        ));
    }

    if !verify_sha256(&bytes, expected_hash) {
        return Err(format!(
            "контрольная сумма SHA-256 для {} не совпала — обновление отменено",
            asset.name
        ));
    }

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("не удалось создать каталог обновления: {e}"))?;
    }
    let tmp = dest.with_extension("part");
    std::fs::write(&tmp, &bytes)
        .map_err(|e| format!("не удалось записать временный файл обновления: {e}"))?;
    if dest.exists() {
        let _ = std::fs::remove_file(dest);
    }
    std::fs::rename(&tmp, dest)
        .map_err(|e| format!("не удалось сохранить файл обновления: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parse_and_ordering() {
        let b2 = SemVer::parse("0.1.0-beta.2").unwrap();
        let b10 = SemVer::parse("v0.1.0-beta.10").unwrap();
        let stable = SemVer::parse("v0.1.0").unwrap();
        let next = SemVer::parse("0.2.0+meta").unwrap();

        assert!(b2 < b10);
        assert!(b10 < stable);
        assert!(stable < next);
        assert!(SemVer::parse("0.1.0-alpha.1").unwrap() < b2);
        assert!(SemVer::parse("not-a-version").is_none());
        assert!(SemVer::parse("1.2").is_none());
        assert!(SemVer::parse("1.2.3-").is_none());
    }

    #[test]
    fn release_selection_respects_channel_and_drafts() {
        let releases = vec![
            GhRelease {
                tag_name: "v9.9.9".into(),
                draft: true,
                prerelease: false,
                html_url: "https://example.com/draft".into(),
                body: None,
                assets: vec![],
            },
            GhRelease {
                tag_name: "v0.1.0-beta.3".into(),
                draft: false,
                prerelease: true,
                html_url: "https://example.com/b3".into(),
                body: Some("Исправления".into()),
                assets: vec![
                    GhAsset {
                        name: "puptr-0.1.0-beta.3-windows-x64-setup.exe".into(),
                        browser_download_url: "https://example.com/setup.exe".into(),
                        size: 123,
                    },
                    GhAsset {
                        name: "SHA256SUMS.txt".into(),
                        browser_download_url: "https://example.com/SHA256SUMS.txt".into(),
                        size: 45,
                    },
                ],
            },
            GhRelease {
                tag_name: "v0.1.0-beta.2".into(),
                draft: false,
                prerelease: true,
                html_url: "https://example.com/b2".into(),
                body: None,
                assets: vec![],
            },
        ];

        // Beta-установка видит v0.1.0-beta.3.
        let beta_info = select_best_release(releases, "0.1.0-beta.2");
        assert!(beta_info.has_update);
        assert_eq!(beta_info.latest_version, "0.1.0-beta.3");
        assert!(beta_info.setup_asset.is_some());
        assert!(beta_info.checksums_asset.is_some());

        // Стабильная установка пропускает пререлизы.
        let stable_info = select_best_release(
            vec![GhRelease {
                tag_name: "v0.2.0-beta.1".into(),
                draft: false,
                prerelease: true,
                html_url: "https://example.com/b1".into(),
                body: None,
                assets: vec![],
            }],
            "0.1.0",
        );
        assert!(!stable_info.has_update);
        assert!(stable_info.no_releases_yet);
    }

    #[test]
    fn sha256_sums_parsing_and_verification() {
        let data = b"hello puptr";
        let digest = sha256_hex(data);
        let sums = format!(
            "# comment\n{}  puptr-0.2.0-windows-x64-setup.exe\r\n{} *dir/puptr-0.2.0-windows-x64-portable.zip\n",
            digest.to_uppercase(),
            digest
        );
        let parsed = parse_sha256_sums(&sums);
        assert_eq!(
            parsed
                .get("puptr-0.2.0-windows-x64-setup.exe")
                .map(String::as_str),
            Some(digest.as_str())
        );
        assert_eq!(
            parsed
                .get("puptr-0.2.0-windows-x64-portable.zip")
                .map(String::as_str),
            Some(digest.as_str())
        );
        assert!(verify_sha256(data, &digest.to_uppercase()));
        assert!(!verify_sha256(b"tampered", &digest));
    }

    #[test]
    fn trusted_github_url_checks_reject_downgrades_and_lookalikes() {
        assert!(is_trusted_github_https_url(
            "https://github.com/dcnck/puptr/releases/download/v0.2.0/setup.exe"
        ));
        assert!(is_trusted_github_https_url(
            "https://objects.githubusercontent.com/abc/setup.exe"
        ));
        assert!(!is_trusted_github_https_url(
            "http://github.com/dcnck/puptr/releases"
        ));
        assert!(!is_trusted_github_https_url(
            "https://github.com.evil.example/dcnck/puptr"
        ));
        assert!(!is_trusted_github_https_url(
            "https://evil@github.com/dcnck/puptr"
        ));

        assert!(is_trusted_repo_page_url("https://github.com/dcnck/puptr"));
        assert!(is_trusted_repo_page_url(
            "https://github.com/dcnck/puptr/releases/tag/v0.2.0"
        ));
        assert!(!is_trusted_repo_page_url(
            "https://github.com/dcnck/puptr-evil"
        ));
        assert!(!is_trusted_repo_page_url("https://github.com/other/repo"));
    }

    #[test]
    fn api_url_for_version_picks_latest_for_stable_and_list_for_prerelease() {
        assert_eq!(api_url_for_version("0.2.7"), LATEST_RELEASE_API_URL);
        assert_eq!(api_url_for_version("0.2.8-beta.1"), RELEASES_API_URL);
    }

    #[tokio::test]
    async fn check_latest_from_parses_single_object_and_handles_latest_404() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        async fn serve_once(status: &str, body: &str) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let status = status.to_string();
            let body = body.to_string();
            tokio::spawn(async move {
                if let Ok((mut s, _)) = listener.accept().await {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                    let _ = s.shutdown().await;
                }
            });
            format!("http://{addr}/repos/dcnck/puptr/releases/latest")
        }

        let client = reqwest::Client::new();
        let url_ok = serve_once(
            "200 OK",
            r#"{"tag_name":"v0.2.8","draft":false,"prerelease":false,"html_url":"https://github.com/dcnck/puptr/releases/tag/v0.2.8","body":"notes","assets":[]}"#,
        )
        .await;
        let info = check_latest_from(&client, &url_ok, "0.2.7").await.unwrap();
        assert!(info.has_update);
        assert_eq!(info.latest_version, "0.2.8");

        let url_404 = serve_once("404 Not Found", r#"{"message":"Not Found"}"#).await;
        let empty = check_latest_from(&client, &url_404, "0.2.7").await.unwrap();
        assert!(!empty.has_update);
        assert!(empty.no_releases_yet);
    }
}
