param(
    [string]$Version = "",
    [string]$OutputDir = "",
    [switch]$SkipBuild,
    [string]$SignPfx = "",
    [string]$SignPassword = "",
    [string]$SignThumbprint = "",
    [string]$TimestampUrl = "http://timestamp.digicert.com"
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $RepoRoot "dist"
}

if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content (Join-Path $RepoRoot "Cargo.toml") -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Не удалось определить версию из Cargo.toml"
    }
}

Write-Host "==> Релизная сборка puptr v$Version" -ForegroundColor Cyan

if (-not $SkipBuild) {
    Push-Location $RepoRoot
    try {
        cargo build --release --locked -p puptr -p puptr-gui
        if ($LASTEXITCODE -ne 0) { throw "Ошибка сборки puptr / puptr-gui" }
        cargo build --release --locked -p puptr-platform --features win-launcher --bin puptrw
        if ($LASTEXITCODE -ne 0) { throw "Ошибка сборки puptrw" }
    } finally {
        Pop-Location
    }
}

$ReleaseDir = Join-Path $RepoRoot "target\release"
$Binaries = @(
    (Join-Path $ReleaseDir "puptr.exe"),
    (Join-Path $ReleaseDir "puptrw.exe"),
    (Join-Path $ReleaseDir "puptr-gui.exe")
)
foreach ($bin in $Binaries) {
    if (-not (Test-Path $bin)) {
        throw "Не найден бинарник: $bin"
    }
}

function Find-SignTool {
    $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $kits = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue | Sort-Object FullName -Descending | Select-Object -First 1
    if ($kits) { return $kits.FullName }
    return $null
}

function Sign-Binary([string]$FilePath) {
    if ([string]::IsNullOrWhiteSpace($SignPfx) -and [string]::IsNullOrWhiteSpace($SignThumbprint)) {
        return
    }
    $signtool = Find-SignTool
    if (-not $signtool) {
        throw "signtool.exe не найден (нужен Windows 10/11 SDK)"
    }
    $args = @("sign", "/fd", "SHA256", "/tr", $TimestampUrl, "/td", "SHA256")
    if (-not [string]::IsNullOrWhiteSpace($SignPfx)) {
        $args += @("/f", $SignPfx)
        if (-not [string]::IsNullOrWhiteSpace($SignPassword)) {
            $args += @("/p", $SignPassword)
        }
    } else {
        $args += @("/sha1", $SignThumbprint)
    }
    $args += $FilePath
    Write-Host "    Подпись: $(Split-Path $FilePath -Leaf)"
    & $signtool @args
    if ($LASTEXITCODE -ne 0) {
        throw "Ошибка подписи $FilePath (код $LASTEXITCODE)"
    }
}

function Find-Iscc {
    $cmd = Get-Command iscc.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $candidates = @(
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe",
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    )
    foreach ($c in $candidates) {
        if (Test-Path $c) { return $c }
    }
    return $null
}

New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null

# 1. Подпись бинарников (если передан сертификат).
foreach ($bin in $Binaries) {
    Sign-Binary $bin
}

# 2. Портативный архив (включая все 63 языковых пакета для закрытого контура).
$PortableStage = Join-Path $OutputDir "portable-stage"
if (Test-Path $PortableStage) { Remove-Item $PortableStage -Recurse -Force }
New-Item -ItemType Directory -Force -Path $PortableStage | Out-Null
foreach ($bin in $Binaries) {
    Copy-Item $bin $PortableStage -Force
}
Copy-Item (Join-Path $RepoRoot "LICENSE") $PortableStage -Force
$LangpacksSrc = Join-Path $RepoRoot "assets\langpacks"
if (Test-Path $LangpacksSrc) {
    $LangpacksDst = Join-Path $PortableStage "langpacks"
    New-Item -ItemType Directory -Force -Path $LangpacksDst | Out-Null
    Copy-Item (Join-Path $LangpacksSrc "*.lp") $LangpacksDst -Force
}
$PortableZip = Join-Path $OutputDir "puptr-$Version-windows-x64-portable.zip"
if (Test-Path $PortableZip) { Remove-Item $PortableZip -Force }
Compress-Archive -Path (Join-Path $PortableStage "*") -DestinationPath $PortableZip -CompressionLevel Optimal
Remove-Item $PortableStage -Recurse -Force
Write-Host "==> Портативный архив: $PortableZip" -ForegroundColor Green

# 3. Установщик Inno Setup (для обычных пользователей и WinGet).
$SetupExe = Join-Path $OutputDir "puptr-$Version-windows-x64-setup.exe"
$Iscc = Find-Iscc
if ($Iscc) {
    $IssPath = Join-Path $RepoRoot "packaging\windows\puptr.iss"
    & $Iscc "/DAppVersion=$Version" "/DSourceDir=$ReleaseDir" "/DOutputDir=$OutputDir" $IssPath
    if ($LASTEXITCODE -ne 0) {
        throw "Inno Setup завершился с кодом $LASTEXITCODE"
    }
    Sign-Binary $SetupExe
    Write-Host "==> Установщик: $SetupExe" -ForegroundColor Green
} else {
    Write-Warning "Inno Setup (ISCC.exe) не найден. Установите: winget install JRSoftware.InnoSetup"
}

# 4. Контрольные суммы SHA-256 и готовые манифесты WinGet.
$Artifacts = @($PortableZip)
if (Test-Path $SetupExe) { $Artifacts = @($SetupExe) + $Artifacts }
$SumsPath = Join-Path $OutputDir "SHA256SUMS.txt"
$SumLines = foreach ($a in $Artifacts) {
    $hash = (Get-FileHash $a -Algorithm SHA256).Hash
    "$hash  $(Split-Path $a -Leaf)"
}
Set-Content -Path $SumsPath -Value $SumLines -Encoding UTF8
Write-Host "==> Контрольные суммы: $SumsPath" -ForegroundColor Green

if (Test-Path $SetupExe) {
    $SetupSha = (Get-FileHash $SetupExe -Algorithm SHA256).Hash
    $ReleaseDate = (Get-Date).ToString("yyyy-MM-dd")
    $WingetSrc = Join-Path $RepoRoot "packaging\winget\dcnck.puptr"
    $WingetOut = Join-Path $OutputDir "winget\dcnck.puptr\$Version"
    New-Item -ItemType Directory -Force -Path $WingetOut | Out-Null

    Get-ChildItem $WingetSrc -Filter "*.yaml" | ForEach-Object {
        $text = Get-Content $_.FullName -Raw
        $text = $text.Replace("__VERSION__", $Version)
        $text = $text.Replace("__SHA256__", $SetupSha)
        $text = $text.Replace("__RELEASE_DATE__", $ReleaseDate)
        Set-Content -Path (Join-Path $WingetOut $_.Name) -Value $text -Encoding UTF8 -NoNewline
    }
    Write-Host "==> Манифесты WinGet: $WingetOut" -ForegroundColor Green
}
