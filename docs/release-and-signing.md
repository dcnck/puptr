# Релиз для Windows 11, подпись кода и публикация в WinGet

## 1. Локальная сборка установщика и портативного архива

Установите бесплатный **Inno Setup 6** один раз:

```powershell
winget install JRSoftware.InnoSetup
```

Затем соберите все релизные артефакты одной командой:

```powershell
.\scripts\build-release.ps1
```

В папке `dist/` появятся:
- `puptr-<версия>-windows-x64-setup.exe` — установщик Windows 11 (не требует прав администратора, добавляет ярлыки, автозапуск, PATH и запись в «Установленные приложения»);
- `puptr-<версия>-windows-x64-portable.zip` — портативная версия со всеми 63 офлайн-пакетами языков (`langpacks/`);
- `SHA256SUMS.txt` — контрольные суммы;
- `winget/dcnck.puptr/<версия>/` — готовые манифесты для `microsoft/winget-pkgs` с уже подставленным SHA-256.

---

## 2. Цифровая подпись (Authenticode) и SmartScreen

> **Важно:** самоподписанный сертификат не снимает предупреждение Windows SmartScreen на чужих компьютерах (Windows доверяет только сертификатам от доверенных центров сертификации).

### Лучшие реальные варианты для open-source (GPL-3.0-only)

1. **SignPath Foundation — бесплатно для Open Source** (рекомендуется):
   - Официальная программа бесплатной подписи кода для открытых проектов под OSI-лицензией (`GPL-3.0-only` подходит).
   - Подписывает бинарники и установщик прямо из GitHub Actions настоящим доверенным сертификатом, что снимает предупреждения SmartScreen.
   - Подать заявку: [signpath.org](https://signpath.org/) (нужен публичный репозиторий на GitHub и стабильный CI).
2. **Certum Open Source Code Signing** (~€25–35/год):
   - Облачный сертификат (SimplySign) для независимых open-source разработчиков.
   - Подписывается локально через `signtool.exe` по отпечатку сертификата:
     ```powershell
     .\scripts\build-release.ps1 -SignThumbprint "<SHA1_ОТПЕЧАТОК>"
     ```
3. **PFX-сертификат в GitHub Actions (для `.github/workflows/release.yml`):**
   - Добавьте секреты репозитория `SIGN_PFX_BASE64` (файл `.pfx` в base64) и `SIGN_PFX_PASSWORD`.
   - Воркфлоу автоматически подпишет `puptr.exe`, `puptrw.exe`, `puptr-gui.exe` и `puptr-*-setup.exe` с меткой времени RFC 3161 (`timestamp.digicert.com`).

---

## 3. Автоматический GitHub Release

Когда ветка готова к релизу, создайте тег `v<версия>` (например, `v0.1.0-beta.2` или `v1.0.0`):

```powershell
git tag v0.1.0-beta.2
git push origin v0.1.0-beta.2
```

GitHub Actions (`.github/workflows/release.yml`) сам соберёт `puptr-*-setup.exe`, `puptr-*-portable.zip`, `SHA256SUMS.txt` и `winget-manifests.zip` и опубликует их в GitHub Releases.

---

## 4. Публикация в WinGet (`winget install dcnck.puptr`)

> WinGet принимает как подписанные, так и неподписанные установщики с GitHub Releases (главное — стабильная ссылка и совпадение SHA-256).

### Способ А — через `wingetcreate` (самый простой, 1 команда)

```powershell
winget install Microsoft.WingetCreate
wingetcreate submit dist\winget\dcnck.puptr\0.1.0-beta.2
```

Утилита сама проверит манифесты, сделает fork `microsoft/winget-pkgs` и откроет Pull Request. После автоматической проверки и мержа Microsoft любой пользователь сможет поставить программу командой:

```powershell
winget install dcnck.puptr
```

### Способ Б — вручную через PR в `microsoft/winget-pkgs`

1. Сделайте fork репозитория [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs).
2. Скопируйте папку `dist/winget/dcnck.puptr/<версия>/` в `manifests/d/dcnck/puptr/<версия>/`.
3. Проверьте локально:
   ```powershell
   winget validate --manifest dist\winget\dcnck.puptr\<версия>
   ```
4. Откройте Pull Request в `microsoft/winget-pkgs`.
