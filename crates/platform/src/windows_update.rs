//! Бесшовное обновление `puptr` на Windows 11 без ручной переустановки.
//!
//! Поддерживаются оба сценария:
//! 1. **Установленная версия (Inno Setup / WinGet):** скачанный и проверенный по SHA-256
//!    `setup.exe` запускается в полностью тихом режиме (`/VERYSILENT /LAUNCHAFTERUPDATE`).
//!    Он сам закрывает старые процессы, подменяет бинарники, обновляет запись версии
//!    в «Установленных приложениях» Windows (чтобы `winget` видел актуальную версию)
//!    и снова запускает `puptrw.exe` в трее.
//! 2. **Портативная версия / `install.ps1`:** проверенный по SHA-256 `portable.zip`
//!    распаковывается фоновым PowerShell-скриптом на место текущих бинарников после
//!    выхода процессов и перезапускает `puptrw.exe` в трее.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

/// Идентификатор приложения из `packaging/windows/puptr.iss` (`AppId`).
const INNO_UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{A7C9E6D4-4B8F-4E21-9A63-1D4E5C8B9F2A}_is1";

/// Флаги Win32 `CreateProcess`: фоновый процесс без всплывающего консольного окна.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

/// Способ установки текущего экземпляра `puptr`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    /// Установлен через наш установщик Inno Setup (или WinGet).
    InnoInstaller(PathBuf),
    /// Портативная сборка или установка через `install.ps1`.
    Portable(PathBuf),
}

fn normalize_dir(path: &Path) -> String {
    path.to_string_lossy()
        .trim()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

/// Прочитать `InstallLocation` из ветки Uninstall текущего пользователя, если установлен Inno Setup.
fn read_inno_install_location() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_READ, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };

    let subkey: Vec<u16> = INNO_UNINSTALL_SUBKEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let value_name: Vec<u16> = "InstallLocation"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut hkey = std::ptr::null_mut();
    // SAFETY: стандартное чтение ключа реестра HKCU.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_READ,
            &raw mut hkey,
        )
    };
    if status != 0 || hkey.is_null() {
        return None;
    }

    let mut kind = 0u32;
    let mut byte_len = 0u32;
    // SAFETY: первый вызов узнаёт размер буфера.
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null(),
            &raw mut kind,
            std::ptr::null_mut(),
            &raw mut byte_len,
        )
    };
    if rc != 0 || kind != REG_SZ || byte_len < 2 {
        unsafe {
            RegCloseKey(hkey);
        }
        return None;
    }

    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let rc2 = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null(),
            &raw mut kind,
            buf.as_mut_ptr().cast::<u8>(),
            &raw mut byte_len,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    if rc2 != 0 {
        return None;
    }

    while buf.last() == Some(&0) {
        buf.pop();
    }
    let text = String::from_utf16_lossy(&buf);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

/// Определить, как установлен текущий `puptr` (Inno Setup / WinGet или portable).
pub fn detect_install_kind() -> Result<InstallKind> {
    let exe = std::env::current_exe().context("не удалось определить путь текущего бинарника")?;
    let exe_dir = exe
        .parent()
        .context("у текущего бинарника отсутствует родительский каталог")?
        .to_path_buf();

    // Если рядом лежит unins000.exe или каталог совпадает с записью Inno Setup в реестре —
    // обновляемся тихим setup.exe, чтобы в Windows/WinGet обновилась и версия пакета.
    if exe_dir.join("unins000.exe").is_file() {
        return Ok(InstallKind::InnoInstaller(exe_dir));
    }
    if let Some(inno_dir) = read_inno_install_location()
        && normalize_dir(&inno_dir) == normalize_dir(&exe_dir)
    {
        return Ok(InstallKind::InnoInstaller(exe_dir));
    }

    Ok(InstallKind::Portable(exe_dir))
}

/// Каталог во временной папке для скачивания проверенного обновления.
pub fn update_staging_dir() -> PathBuf {
    std::env::temp_dir().join("puptr-update")
}

/// Запустить проверенный по SHA-256 `setup.exe` в тихом режиме (без мастера и UAC).
///
/// После возврата `Ok(())` вызывающий процесс должен завершиться сам —
/// установщик также страховочно закрывает `puptr.exe` (и старые `puptr-gui.exe` / `puptrw.exe`),
/// заменяет файлы и автоматически перезапускает `puptr.exe` в трее.
pub fn launch_silent_setup(setup_exe: &Path) -> Result<()> {
    if !setup_exe.is_file() {
        bail!("файл установщика не найден: {}", setup_exe.display());
    }
    Command::new(setup_exe)
        .args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/CLOSEAPPLICATIONS",
            "/FORCECLOSEAPPLICATIONS",
            "/LAUNCHAFTERUPDATE",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS)
        .spawn()
        .with_context(|| format!("не удалось запустить обновление {}", setup_exe.display()))?;
    Ok(())
}

/// Полный системный путь до Windows PowerShell (защита от EXE/DLL-hijacking в Downloads\).
fn resolve_powershell_exe() -> PathBuf {
    let root = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

/// Статический параметризованный PowerShell-скрипт подмены бинарников для portable-установки.
/// Пути передаются отдельными аргументами через `param(...)` и всегда обрабатываются
/// с `-LiteralPath`, чтобы кавычки и `[` / `]` в путях не ломали и не внедряли команды.
fn build_portable_swap_script() -> &'static str {
    r#"param(
    [Parameter(Mandatory=$true)][string]$zip,
    [Parameter(Mandatory=$true)][string]$target,
    [Parameter(Mandatory=$true)][string]$stage
)
$ErrorActionPreference = 'Stop'

Start-Sleep -Milliseconds 400
# Закрываем только процессы puptr, чтобы освободить бинарники перед копированием.
Get-Process -Name 'puptr','puptr-gui','puptrw' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
for ($i = 0; $i -lt 25; $i++) {
    if (-not (Get-Process -Name 'puptr','puptr-gui','puptrw' -ErrorAction SilentlyContinue)) { break }
    Start-Sleep -Milliseconds 200
}

if (Test-Path -LiteralPath $stage) {
    Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
}
Expand-Archive -LiteralPath $zip -DestinationPath $stage -Force

foreach ($name in @('puptr.exe','LICENSE')) {
    $src = Join-Path $stage $name
    if (Test-Path -LiteralPath $src) {
        $dst = Join-Path $target $name
        for ($attempt = 0; $attempt -lt 8; $attempt++) {
            try {
                Copy-Item -LiteralPath $src -Destination $dst -Force
                break
            } catch {
                if ($attempt -eq 7) { throw }
                Start-Sleep -Milliseconds 300
            }
        }
    }
}

foreach ($legacy in @('puptrw.exe','puptr-gui.exe')) {
    $legacyPath = Join-Path $target $legacy
    if (Test-Path -LiteralPath $legacyPath) {
        Remove-Item -LiteralPath $legacyPath -Force -ErrorAction SilentlyContinue
    }
}

$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$runVal = (Get-ItemProperty -Path $runKey -Name 'puptr' -ErrorAction SilentlyContinue).puptr
if ($runVal) {
    $launcher = Join-Path $target 'puptr.exe'
    if ($runVal -match '^"([^"]*puptrw\.exe)"(.*)$') {
        Set-ItemProperty -Path $runKey -Name 'puptr' -Value ('"' + $launcher + '"' + $Matches[2])
    } elseif ($runVal -match '^(\S*puptrw\.exe)(.*)$') {
        Set-ItemProperty -Path $runKey -Name 'puptr' -Value ('"' + $launcher + '"' + $Matches[2])
    }
}

$srcLangs = Join-Path $stage 'langpacks'
$dstLangs = Join-Path $target 'langpacks'
if ((Test-Path -LiteralPath $srcLangs) -and (Test-Path -LiteralPath $dstLangs)) {
    Get-ChildItem -LiteralPath $srcLangs -Filter '*.lp' -File | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination $dstLangs -Force -ErrorAction SilentlyContinue
    }
}

$launcher = Join-Path $target 'puptr.exe'
if (Test-Path -LiteralPath $launcher) {
    Start-Process -FilePath $launcher -WorkingDirectory $target
}

Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $zip -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue
"#
}

/// Запустить фоновую замену файлов из проверенного `portable.zip` и перезапустить `puptr.exe`.
pub fn launch_portable_swap(zip_path: &Path, target_dir: &Path) -> Result<()> {
    if !zip_path.is_file() {
        bail!("архив обновления не найден: {}", zip_path.display());
    }
    let stage_root = update_staging_dir();
    std::fs::create_dir_all(&stage_root)?;
    let extract_dir = stage_root.join("extracted");
    let script_path = stage_root.join("apply-update.ps1");

    let script = build_portable_swap_script();
    // Записываем с UTF-8 BOM, чтобы Windows PowerShell 5.1 корректно читал кириллические пути.
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.as_bytes());
    std::fs::write(&script_path, bytes).with_context(|| {
        format!(
            "не удалось записать скрипт обновления {}",
            script_path.display()
        )
    })?;

    Command::new(resolve_powershell_exe())
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&script_path)
        .arg("-zip")
        .arg(zip_path)
        .arg("-target")
        .arg(target_dir)
        .arg("-stage")
        .arg(&extract_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .context("не удалось запустить PowerShell для применения обновления")?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_dirs_case_insensitively() {
        assert_eq!(
            normalize_dir(Path::new(r"C:\Users\Test\AppData\Local\Programs\puptr\")),
            normalize_dir(Path::new(r"c:\users\test\appdata\local\programs\puptr"))
        );
    }

    #[test]
    fn resolves_absolute_powershell_and_uses_parameterized_literal_paths() {
        let ps = resolve_powershell_exe();
        let lower = ps.to_string_lossy().to_ascii_lowercase();
        assert!(ps.is_absolute(), "ожидался абсолютный путь: {ps:?}");
        assert!(
            lower.ends_with(r"system32\windowspowershell\v1.0\powershell.exe"),
            "неожиданный путь PowerShell: {ps:?}"
        );

        let script = build_portable_swap_script();
        assert!(script.starts_with("param("));
        assert!(script.contains("Expand-Archive -LiteralPath $zip"));
        assert!(script.contains("Get-ChildItem -LiteralPath $srcLangs"));
        assert!(script.contains("Copy-Item -LiteralPath $_.FullName"));
        assert!(script.contains("Remove-Item -LiteralPath $PSCommandPath"));
        assert!(script.contains("Join-Path $target 'puptr.exe'"));
        assert!(script.contains("foreach ($legacy in @('puptrw.exe','puptr-gui.exe'))"));
        assert!(script.contains("for ($i = 0; $i -lt 25; $i++)"));
        assert!(script.contains("for ($attempt = 0; $attempt -lt 8; $attempt++)"));
        assert!(script.contains("puptrw\\.exe"));
    }
}
