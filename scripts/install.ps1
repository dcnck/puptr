param(
    [string]$InstallDir = "$env:LOCALAPPDATA\Programs\puptr",
    [string]$SourceDir = "",
    [switch]$NoPath,
    [switch]$NoShortcut,
    [switch]$Uninstall
)

$ErrorActionPreference = "Stop"

$ShortcutPath = Join-Path ([Environment]::GetFolderPath("Programs")) "puptr.lnk"
$RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"

function Normalize-PathEntry([string]$Value) {
    return $Value.Trim().TrimEnd('\')
}

function Remove-FromUserPath([string]$TargetDir) {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    if ([string]::IsNullOrWhiteSpace($current)) {
        return $false
    }
    $targetNorm = Normalize-PathEntry $TargetDir
    $kept = New-Object System.Collections.Generic.List[string]
    $removed = $false
    foreach ($entry in ($current -split ';')) {
        if ([string]::IsNullOrWhiteSpace($entry)) {
            continue
        }
        if ((Normalize-PathEntry $entry) -ieq $targetNorm) {
            $removed = $true
        } else {
            $kept.Add($entry)
        }
    }
    if ($removed) {
        [Environment]::SetEnvironmentVariable("Path", ($kept -join ';'), "User")
    }
    return $removed
}

function Add-ToUserPath([string]$TargetDir) {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    $targetNorm = Normalize-PathEntry $TargetDir
    $entries = New-Object System.Collections.Generic.List[string]
    if (-not [string]::IsNullOrWhiteSpace($current)) {
        foreach ($entry in ($current -split ';')) {
            if ([string]::IsNullOrWhiteSpace($entry)) {
                continue
            }
            if ((Normalize-PathEntry $entry) -ieq $targetNorm) {
                return $false
            }
            $entries.Add($entry)
        }
    }
    $entries.Add($TargetDir)
    [Environment]::SetEnvironmentVariable("Path", ($entries -join ';'), "User")
    return $true
}

function Assert-NotRunningFromInstallDir([string]$TargetDir) {
    $targetNorm = (Normalize-PathEntry $TargetDir).ToLowerInvariant()
    $running = Get-Process -Name "puptr", "puptr-gui", "puptr-tui" -ErrorAction SilentlyContinue | Where-Object {
        $_.Path -and ((Normalize-PathEntry (Split-Path $_.Path -Parent)).ToLowerInvariant() -eq $targetNorm)
    }
    if ($running) {
        $names = ($running | Select-Object -ExpandProperty ProcessName -Unique) -join ", "
        throw "Процесс ($names) запущен из '$TargetDir'. Закройте его (выход из трея и окно настроек) и повторите."
    }
}

if ($Uninstall) {
    Assert-NotRunningFromInstallDir $InstallDir

    if (Test-Path $ShortcutPath) {
        Remove-Item $ShortcutPath -Force
        Write-Host "Удалён ярлык: $ShortcutPath"
    }
    if (Test-Path $RunKey) {
        $existingRun = Get-ItemProperty -Path $RunKey -Name "puptr" -ErrorAction SilentlyContinue
        if ($null -ne $existingRun) {
            Remove-ItemProperty -Path $RunKey -Name "puptr" -ErrorAction SilentlyContinue
            Write-Host "Удалён автозапуск из реестра (puptr)"
        }
    }
    if (Remove-FromUserPath $InstallDir) {
        Write-Host "Каталог '$InstallDir' удалён из пользовательского PATH"
    }
    if (Test-Path $InstallDir) {
        Remove-Item $InstallDir -Recurse -Force
        Write-Host "Удалён каталог: $InstallDir"
    }
    Write-Host "Готово: puptr удалён."
    exit 0
}

$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($SourceDir)) {
    $tripleRelease = Join-Path $RepoRoot "target\x86_64-pc-windows-msvc\release"
    $defaultRelease = Join-Path $RepoRoot "target\release"
    $tripleExe = Join-Path $tripleRelease "puptr.exe"
    $defaultExe = Join-Path $defaultRelease "puptr.exe"
    $hasTriple = Test-Path $tripleExe
    $hasDefault = Test-Path $defaultExe
    if ($hasTriple -and $hasDefault) {
        if ((Get-Item $defaultExe).LastWriteTimeUtc -ge (Get-Item $tripleExe).LastWriteTimeUtc) {
            $SourceDir = $defaultRelease
        } else {
            $SourceDir = $tripleRelease
        }
    } elseif ($hasTriple) {
        $SourceDir = $tripleRelease
    } elseif ($hasDefault) {
        $SourceDir = $defaultRelease
    } else {
        throw "Не найдены релизные бинарники. Сначала выполните:`n  cargo build --release -p puptr -p puptr-gui --target x86_64-pc-windows-msvc --locked`n  cargo build --release -p puptr-platform --features win-launcher --bin puptrw --target x86_64-pc-windows-msvc --locked"
    }
}

$PuptrExe = Join-Path $SourceDir "puptr.exe"
$PuptrwExe = Join-Path $SourceDir "puptrw.exe"
$GuiExe = Join-Path $SourceDir "puptr-gui.exe"
$TuiExe = Join-Path $SourceDir "puptr-tui.exe"

if (-not (Test-Path $PuptrExe)) {
    throw "Не найден puptr.exe в '$SourceDir'"
}
if (-not (Test-Path $PuptrwExe)) {
    throw "Не найден puptrw.exe в '$SourceDir' (соберите с --features win-launcher --bin puptrw)"
}

Assert-NotRunningFromInstallDir $InstallDir
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

Copy-Item $PuptrExe (Join-Path $InstallDir "puptr.exe") -Force
Copy-Item $PuptrwExe (Join-Path $InstallDir "puptrw.exe") -Force
$installedGui = $false
if (Test-Path $GuiExe) {
    Copy-Item $GuiExe (Join-Path $InstallDir "puptr-gui.exe") -Force
    $installedGui = $true
}
$installedTui = $false
if (Test-Path $TuiExe) {
    Copy-Item $TuiExe (Join-Path $InstallDir "puptr-tui.exe") -Force
    $installedTui = $true
}

$pathAdded = $false
if (-not $NoPath) {
    $pathAdded = Add-ToUserPath $InstallDir
}

$shortcutCreated = $false
if (-not $NoShortcut) {
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($ShortcutPath)
    $shortcut.TargetPath = Join-Path $InstallDir "puptrw.exe"
    $shortcut.WorkingDirectory = $InstallDir
    $shortcut.Description = "puptr — перевод выделенного текста"
    $shortcut.Save()
    $shortcutCreated = $true
}

Write-Host ""
Write-Host "puptr установлен в: $InstallDir"
Write-Host "  - puptrw.exe (фоновый запуск и системный трей)"
Write-Host "  - puptr.exe  (CLI: detect, translate, engines, key, settings, desktop)"
if ($installedGui) {
    Write-Host "  - puptr-gui.exe (настройки Windows 11)"
} elseif ($installedTui) {
    Write-Host "  - puptr-tui.exe (настройки в терминале)"
} else {
    Write-Host "  - puptr-gui.exe не найден в $SourceDir (пункт «Настройки...» потребует его сборки)"
}
if ($shortcutCreated) {
    Write-Host "Ярлык в меню «Пуск»: $ShortcutPath"
}
if ($pathAdded) {
    Write-Host "Добавлено в пользовательский PATH (откройте новое окно терминала для запуска puptr)."
}
Write-Host ""
Write-Host "Запуск без консоли: `"$InstallDir\puptrw.exe`""
