# История версий

Формат — [Keep a Changelog](https://keepachangelog.com/ru/1.1.0/),
нумерация — [SemVer](https://semver.org/lang/ru/).

## [0.2.9] — 2027-01-02

### Fixes

- **Multi-word native language auto-insert confidence** — restricted unigram-count normalization in `lang.rs` to single and very short words (`words.len() < 2 || char_count < 6`) so multi-word phrases like `"Привет как дела"` or `"Доброе утро, друг"` reliably trigger in-place replacement with `uk` enabled, while keeping short ambiguous words (`"ок"`, `"да"`, `"строка"`) and Ukrainian phrases protected.
- **Circle mouse gesture honors auto-insert** — drawing a circle around native text now replaces it in place when `auto_insert` is enabled (while staying silent on empty selections and terminals).

### Исправления

- **Уверенная автовставка фраз из 2+ слов на родном языке** — нормировка на число уникальных букв в `lang.rs` теперь применяется только к одиночным и сверхкоротким словам (`words.len() < 2 || char_count < 6`), поэтому фразы вроде «Привет как дела» или «Доброе утро, друг» уверенно заменяются на месте даже при включённом `uk`, а короткие спорные слова («ок», «да», «строка») и украинские фразы по-прежнему защищены.
- **Круговой жест мыши учитывает автовставку** — круговой жест на родном тексте теперь заменяет его на месте, когда включена опция `auto_insert` (оставаясь тихим при пустом выделении и в терминалах).

## [0.2.8] — 2026-12-28

### Fixes

- **Theme & language pack toggles now persist in Settings** — fixed a 3-way merge bug where `saveGeneral()` mutated `STATE` before capturing `base`, causing theme cards and language chips to revert right after saving.
- **UTF-8-safe lossless long-text chunking & unspaced CJK** — refactored the chunker to track explicit byte-offset triples so trailing multi-byte whitespace (NBSP, em-space, ideographic space) never causes a panic or drops `\n`; split unspaced CJK sentences at `。`/`！`/`？`; aligned `MAX_CHUNKS = 24` with `MT_LONG_TIMEOUT = 30 s`.
- **Legacy autostart migration (`puptrw.exe` → `puptr.exe`)** — automatically migrates `HKCU\...\Run\puptr` entries pointing to removed `puptrw.exe` on desktop startup, in the portable updater, and in `install.ps1`.
- **Dedicated `WH_MOUSE_LL` thread** — moved the global mouse hook off the UI thread so slow `Ctrl+C` clipboard waits (up to `700 ms`) can no longer trip Windows `LowLevelHooksTimeout`.
- **Windows CLI stdio & `--help` handling** — `AttachConsole` now preserves piped `stdin`, redirected `stdout`, and redirected `stderr`, and `puptr settings --help` / `puptr tui --help` print help properly.
- **Overlay & capture reliability** — cleared `MOUSE_BADGE_VISIBLE` before showing translation/picker/notice bubbles (restoring `Esc` dismissal after `SelectionBadge`); restored previous clipboard on focus loss during `CLIPBOARD_SETTLE_WAIT`; re-posted `WM_QUIT` from `capture_screen_region`; cleared stale OCR/auto-insert state in picker and OCR handlers; synced hotkeys and selection watch after tray/picker config merges.
- **Auth, CSS, language detection & updater polish** — stopped editing local LLM connections from flipping `auth = "none"` to `"api_key"` and wired `fetch_models` to respect `none`/`environment`; replaced undefined `--bg-input`/`--fg` CSS variables; added Azerbaijani `'ə'` (`U+0259`) to `Alphabet::of_char`; added process-exit wait and `Copy-Item` retries to the portable updater; switched stable update checks to `/releases/latest` and removed the silent `Portable` → `setup.exe` fallback.

### Исправления

- **Сохранение темы и языков в Настройках** — исправлен баг 3-way merge, из-за которого `saveGeneral()` менял `STATE` до формирования `base`, и выбор темы/языков сразу откатывался после тоста «Сохранено».
- **UTF-8-безопасный чанкер длинных текстов и CJK без пробелов** — разбиение переведено на явные байтовые границы, поэтому хвостовые многобайтовые пробелы (`NBSP`, `U+2003`, `U+3000`) больше не вызывают панику и не съедают `\n`; поддержаны CJK-предложения без пробелов (`。`/`！`/`？`); согласованы `MAX_CHUNKS = 24` и `MT_LONG_TIMEOUT = 30 с`.
- **Миграция автозапуска (`puptrw.exe` → `puptr.exe`)** — записи `HKCU\...\Run\puptr` на удалённый `puptrw.exe` автоматически обновляются при старте desktop-режима, в portable-апдейтере и в `install.ps1`.
- **Выделенный поток для `WH_MOUSE_LL`** — глобальный хук мыши вынесен с UI-потока в отдельный поток, чтобы ожидание `Ctrl+C` (до `700 мс`) не превышало `LowLevelHooksTimeout` в Windows.
- **Потоки ввода/вывода и `--help` в CLI на Windows** — `AttachConsole` теперь сохраняет pipe `stdin`, перенаправленные `stdout`/`stderr`, а `puptr settings --help` и `puptr tui --help` корректно выводят справку.
- **Надёжность облачка и захвата** — сброс `MOUSE_BADGE_VISIBLE` перед показом облачка перевода/пикера/уведомлений (возвращён `Esc` после `SelectionBadge`); восстановление прежнего буфера при смене фокуса в `CLIPBOARD_SETTLE_WAIT`; проброс `WM_QUIT` из `capture_screen_region`; сброс устаревшего OCR/auto-insert в пикере и OCR; применение хоткеев и `selection_watch` после слияния конфига из трея/пикера.
- **LLM-аутентификация, CSS, детект языка и апдейтер** — редактирование локального LLM больше не сбрасывает `auth = "none"` на `"api_key"`, `fetch_models` учитывает `none`/`environment`; заменены неопределённые `--bg-input`/`--fg`; добавлена азербайджанская `'ə'` (`U+0259`) в `Alphabet::of_char`; добавлены ожидание завершения процессов и повторы `Copy-Item` в portable-апдейтере; стабильный канал проверок переведён на `/releases/latest` и убран тихий fallback `Portable` → `setup.exe`.

## [0.2.7] — 2026-12-27

### Fixes (Windows 11)

- **Screen OCR bubble dismissed immediately (`Ctrl+Alt+Q`)** — suppressed the global `WH_MOUSE_LL` hook during the modal screen-capture loop and purged queued mouse events on exit, preventing the snip drag click from closing the `"Recognizing…"` bubble and canceling OCR.
- **Tray menu modal click leakage** — applied the same mouse-hook suppression and stale-event purge around the tray context menu so menu clicks no longer dismiss follow-up notices or arm gesture/selection tracking.
- **Clipboard OCR overlay reset (`Ctrl+Alt+C`)** — cleanly resets interactive mode, pending insert watch, badge state, loading tone, DPI scale, hover/scroll, and search state when starting OCR from a clipboard image.

### Исправления (Windows 11)

- **Мгновенное закрытие облачка OCR экрана (`Ctrl+Alt+Q`)** — на время модального окна выделения области экрана подавляется глобальный хук `WH_MOUSE_LL` и очищаются накопившиеся события мыши, чтобы клик обводки не закрывал облачко «Распознавание…» и не отменял OCR.
- **Утечка кликов из меню трея** — такое же подавление хука и очистка устаревших событий мыши применены к контекстному меню трея, чтобы клики по пунктам меню не сносили последующие уведомления и не взводили отслеживание выделения/жеста.
- **Сброс состояния облачка для OCR из буфера (`Ctrl+Alt+C`)** — при запуске распознавания картинки из буфера корректно сбрасываются интерактивный режим, ожидание автовставки, значок выделения, состояние загрузки, DPI-масштаб, прокрутка, hover и поиск.

## [0.2.6] — 2026-12-27

### Fixes & Improvements (Windows 11)

- **Triple-click gesture arming** — triple-clicking a paragraph now re-arms the circle gesture (while keeping single-click cancel and drag/click streak separation).
- **Resilient clipboard capture** — increased clipboard wait timeout to `700 ms` with early abort on focus change, plus a `100 ms` settle retry after `GetClipboardSequenceNumber` changes.
- **Long-text chunking for Mozhi & Google** — automatically splits long selections along paragraph, line, sentence, and word boundaries under a strict URL-encoded length budget (`3 000` for Mozhi, `4 500` for Google) with lossless whitespace/newline preservation and atomic failure reporting (prevents HTTP 431/400 errors on long Cyrillic and non-ASCII texts).
- **Accurate error engine header** — when fallback also fails, the popup header now displays the engine that actually produced the final error.

### Исправления и улучшения (Windows 11)

- **Жест после тройного щелчка** — тройной щелчок по абзацу теперь снова взводит ожидание кругового жеста (с сохранением отмены одиночным кликом и разделения перетаскивания/кликов).
- **Устойчивый захват буфера** — ожидание буфера обмена увеличено до `700 мс` с ранней отменой при смене фокуса и дочитыванием до `100 мс` после смены `GetClipboardSequenceNumber`.
- **Разбиение длинных текстов для Mozhi и Google** — длинные выделения автоматически делятся по абзацам, строкам, предложениям и словам в пределах бюджета длины URL после кодирования (`3 000` для Mozhi, `4 500` для Google) с полным сохранением отступов/переносов и атомарной ошибкой при сбое любой части (устраняет HTTP 431/400 на длинной кириллице и не-ASCII текстах).
- **Точный движок в шапке при ошибке** — при отказе и основного, и резервного движка в заголовке облачка показывается именно тот движок, который реально вернул последнюю ошибку.

## [0.2.5] — 2026-12-27

### Fixes & Improvements (Windows 11)

- **Circle gesture detector overhaul** — replaced the angle-only heuristic with strict geometric loop/area/corner validation using Win32 event timestamps (`MSLLHOOKSTRUCT.time`), DPI-aware scaling, pause reset, drag/double-click separation, and held-modifier/window-identity guards. Straight lines, diagonal back-and-forth dashes, sharp polygons, and casual cursor movements no longer trigger false translations.
- **Auto-insert & clipboard safety** — pending auto-insert is now canceled immediately on mouse click, new selection, key press, or disabling auto-insert; user clipboard contents are preserved if auto-insert is declined or paste fails; stale OCR results are dropped when hiding the popup or starting another action.
- **Settings & tray reliability** — quitting `puptr` from the tray now cleanly closes an open Settings window; 3-way config merging prevents overwriting concurrent tray/disk edits; extra fallback engines beyond the top two are preserved; failed toggle saves revert visually; LibreTranslate connection tests use unsaved API keys; hotkey availability probes handle out-of-order responses; fallback routing is preserved when switching target languages.
- **Linux CI** — fixed the `puptr-gui` non-Windows stub signature and `interaction_contracts.py` crate path rewrite.

### Исправления и улучшения (Windows 11)

- **Новый распознаватель кругового жеста** — прежняя эвристика по углу заменена на строгую геометрическую проверку петли, площади и углов с оригинальными метками времени Win32 (`MSLLHOOKSTRUCT.time`), учётом DPI-масштаба, сбросом паузы, разделением перетаскивания и двойного щелчка, а также проверкой активного окна и зажатых клавиш/кнопок мыши. Прямые и диагональные чёрточки туда-сюда, острые углы и случайные движения курсора больше не вызывают ложные срабатывания.
- **Безопасность автовставки и буфера обмена** — ожидающая автовставка немедленно отменяется при клике мыши, новом выделении, нажатии клавиши или выключении автовставки; буфер обмена пользователя сохраняется при отказе от вставки или ошибке; устаревшие результаты OCR сбрасываются при скрытии облачка или запуске другого действия.
- **Надёжность Настроек и трея** — при выходе из `puptr` через трей открытое окно Настроек теперь корректно закрывается; 3-стороннее слияние конфига не затирает параллельные правки из трея и с диска; сохраняются дополнительные резервные движки после первых двух; неудачные переключения тумблеров визуально откатываются; тест подключения LibreTranslate учитывает несохранённый API-ключ; проверка хоткеев защищена от гонок ответов; сохраняется резервный движок при смене целевого языка.
- **Linux CI** — исправлена сигнатура не-Windows заглушки `puptr-gui` и переписывание пути к `puptr-gui` в `interaction_contracts.py`.

## [0.2.4] — 2026-12-27

### Highlights (Windows 11)

- **Single unified `puptr.exe`** — merged `puptr-gui.exe` and `puptrw.exe` into one silent `puptr.exe` (~7–8 MB smaller portable archive, zero console flash). Double-clicking `puptr.exe` launches in the tray; double-clicking again opens Settings; CLI commands (`translate`, `detect`, `update`, `settings`) continue working from terminals. Upgrading automatically removes legacy `puptrw.exe` and `puptr-gui.exe`.
- **Circle mouse gesture translation (optional, off by default)** — enable **Settings → General & Languages → Behavior → Translate with circle mouse gesture**: select text with the mouse, release, and draw a rough circle with the cursor in either direction within 6 seconds to show the translation bubble without touching the keyboard or overwriting the original text.

### Главное (Windows 11)

- **Один единый `puptr.exe`** — объединены `puptr.exe`, `puptr-gui.exe` и `puptrw.exe` в один тихий `puptr.exe` без окна консоли (портативный архив стал легче на ~7–8 МБ). Первый двойной клик запускает программу в трее, повторный — открывает Настройки; CLI-команды (`translate`, `detect`, `update`, `settings`) продолжают работать в терминале. При обновлении старые `puptrw.exe` и `puptr-gui.exe` удаляются автоматически.
- **Перевод круговым жестом мыши (выключен по умолчанию)** — включается в **Настройки → Общее и языки → Поведение → Перевод круговым жестом мыши**: выделите текст мышью, отпустите кнопку и в течение 6 секунд нарисуйте курсором круг в любую сторону — перевод появится в облачке без клавиатуры и без перезаписи исходного текста.

## [0.2.3] — 2026-12-27

### UX & UI (Windows 11)

- **Click outside to dismiss bubble** — any mouse click outside the translation bubble, picker, or engine menu now closes it immediately without stealing the click from the underlying app; clicks inside the bubble (`Copy`, engine/language switchers) and mouse wheel scrolling continue working normally.
- **Standard tray click behavior** — left-clicking the tray icon now opens Settings (`puptr-gui`), while right-clicking opens the tray context menu.
- **Aligned sidebar footer icons** — replaced mixed Unicode/emoji glyphs in Settings with uniform monochrome SVG icons so *Check for updates*, *Feedback & bugs*, and *Support project* align cleanly in both light and dark themes.

### Улучшения UX и UI (Windows 11)

- **Закрытие облачка кликом мимо** — любой клик мыши вне облачка перевода, меню движка или выбора языка сразу его закрывает, не перехватывая клик у другого окна; клики внутри облачка (`Копировать`, выбор движка и языка) и прокрутка колеса работают как раньше.
- **Привычные клики по иконке в трее** — левый клик теперь открывает окно настроек (`puptr-gui`), а правый — контекстное меню трея.
- **Выровненные иконки внизу сайдбара** — заменены разноразмерные символы и эмодзи на единые монохромные SVG-иконки: «Проверить обновления», «Баги и идеи» и «Поддержать проект» стоят ровно в светлой и тёмной темах.

## [0.2.2] — 2026-12-24

### Безопасность

- В окне настроек WebView2 (`puptr-gui`) заблокированы drag-and-drop файлов, внешняя навигация, скачивания и вызовы `ipc_handler` с недоверенных URI.
- В `fetch_models` и `test_libretranslate` добавлена проверка совпадения `origin` (scheme + host + port) перед подстановкой сохранённого ключа из keyring.
- Портативный PowerShell-апдейтер переведён на абсолютный системный путь `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`, передачу путей через `param(...)` и `-LiteralPath`.
- В ошибках `update.rs` скрыты полные URL запросов через `.without_url()`.

### Исправлено

- Чтение `CF_UNICODETEXT` из буфера обмена ограничено фактическим `GlobalSize`.
- В `OverlayWindow::run` добавлен RAII-гард очистки `GWLP_USERDATA` до уничтожения `EventQueue` (в том числе при `panic`).
- Глобальный `Esc` больше не перехватывается, пока показан только плавающий значок выделения (`SelectionBadge`).
- В окне выделения области OCR добавлена чистая отмена по `Alt+F4` / `WM_CLOSE`.
- В определении языка добавлен сдвиг log-sum-exp, защищающий от `f64::exp()` underflow на длинных текстах.

## [0.2.1] — 2026-12-24

### Безопасность

- Открытие ссылок в браузере на Windows переведено с `cmd /C start` на прямой вызов Win32 `ShellExecuteW` (исключена шелл-инъекция).
- Усилена проверка языковых пакетов: защита `remove_pack` / `find_installed_file` от path traversal, лимит 4 МБ против gzip-бомбы при распаковке `.lp`, удалена устаревшая ветка из URL загрузки.
- Усилено автообновление: строгий `https_only(true)`, проверка доверенных доменов GitHub и лимиты размера файлов.
- В CI выставлены минимальные права `permissions: contents: read`.

### Изменено

- В окне настроек убрана подпись работы в трее из сайдбара; кнопка `Открыть config.toml…` перенесена в «Общее и языки → Поведение» с отображением пути к файлу.
- Добавлена кнопка `💬 Баги и идеи` в Настройках, двуязычные формы GitHub Issues и ссылки на GitHub Discussions.

## [0.2.0] — 2026-12-21

### Добавлено

- **Полноценный порт на Windows 11:** фоновый запуск в системном трее (`puptrw.exe`), глобальные хоткеи, нативное облачко перевода (Win32/DirectWrite, темы Fluent / Fantasy / минимализм), опциональный значок при выделении мышью и окно настроек на WebView2 (`ru` / `en` / `uk`).
- **Офлайн OCR областей экрана (`Ctrl+Alt+Q`) и картинок из буфера (`Ctrl+Alt+C`)** на встроенном Windows 11 WinRT OCR.
- **Компактные языковые пакеты (63 языка):** `ru`, `en`, `uk` встроены в бинарник (~10 МБ вместо ~107 МБ), остальные 60 пакетов устанавливаются и удаляются в 1 клик из Настроек.
- **Закрытый контур и офлайн-движки:** `LibreTranslate`, чистый Rust-парсер словарей `StarDict`, интеграция с `GoldenDict`, локальные LLM-пресеты (`Ollama`, `LM Studio`, `llama.cpp`, `vLLM`).
- **Установщик Windows 11 (Inno Setup), манифесты WinGet и встроенное автообновление** с обязательной проверкой `SHA-256` из GitHub Releases.
- Лицензия **GNU GPL-3.0-only** и метаданные `VERSIONINFO` для бинарников Windows.

### Исправлено

- Повторное нажатие на то же выделение больше не блокирует перевод на две
  минуты: защита от случайного дубля сокращена до 8 секунд, а сохранённый
  перевод берётся из памяти демона через cache-only IPC. На диске только
  метаданные; истёкшие записи очищаются и без дальнейших обращений.
- Удалена безусловная очистка primary. Перед Ctrl+V проверяются clipboard
  и контекст; изменённый буфер не вставляется. Гарантия остаётся best-effort.
- Общий таймаут wl-copy охватывает также запись stdin; зависший child
  завершается и собирается, не удерживая smart-lock.
- Отменена подмена коротких слов родным языком, в том числе смешение CJK.
  Распознавание, направление перевода и разрешение вставки разделены:
  неоднозначность не запрещает перевод, но запрещает автоматическую замену.
- Обычный кэш в памяти ограничен 15 минутами; повторный — 8 секундами.
- Контрактные регрессии гонок, дедлайна и определения языка добавлены в CI.
  Для Qt проверяются частичное выделение, сохранение соседнего текста,
  русская раскладка и отсутствие Enter/Tab.

## [0.1.0-beta.2] — 2026-11-08

### Добавлено

- `scripts/smoke/`: автоматические проверки вставки, форматирования и хоткеев
  TUI, а также ручные сценарии облачка и Qt-поля на живой Wayland-сессии.
  Все используют временные конфиги и заглушки, не затрагивая рабочий чат.
- `.github/workflows/ci.yml`: форматирование, clippy, тесты и автоматические
  smoke-проверки на каждый push и pull request.
- `scripts/smoke/config_migration.py`: старый плоский `[engine.llm]`
  открывается в TUI, сохраняется как одно подключение, и адрес, модель, ключ,
  стиль, температура и лимит остаются на месте.
- Основа подключений LLM: адрес, модель и способ входа хранятся отдельно от
  стиля перевода и могут существовать в нескольких экземплярах. У пресетов
  появились явные возможности (температура, лимит, каталог моделей, OAuth,
  Responses), а старый плоский `[engine.llm]` автоматически превращается в
  одно подключение без потери ключа, модели, адреса и стиля.
- В TUI у температуры появилось объяснение простыми словами: `0.0` — минимум
  вариативности, `0.2–0.5` — обычный перевод, выше `0.8` — больше вольностей.
- Вкладка «Нейросеть»: мастер подключения (сервис → ключ → модель),
  переключение и удаление нескольких подключений, готовые стили перевода,
  отдельное поле «Инструкция» и лимит ответа.
- Каталог моделей от провайдера: OpenAI-совместимый `/models`, для Ollama —
  запасной `/api/tags`; embeddings, аудио и картинки отфильтровываются.
  Список загружается в фоне, не блокируя интерфейс; при недоступном каталоге
  остаётся ручной ввод модели.
- `scripts/smoke/llm_models.py` и `scripts/smoke/llm_wizard.py`: локальный
  OpenAI-совместимый сервер, реальный TUI в PTY, выбор модели из каталога и
  полный мастер «Свой адрес». Внешняя сеть и keyring не используются.
- Вход **ChatGPT по подписке**: PKCE, системный браузер, локальный callback
  на `127.0.0.1`, проверка ID-токена по JWKS, хранение токенов в keyring,
  автоматическое обновление и перевод через Responses API. Токены не попадают
  в конфиг и журнал.
- Первый запуск больше не показывает выдуманное подключение и модель
  `gpt-4o-mini`: пока пользователь не вошёл или не вставил ключ, вкладка
  «Нейросеть» пуста. Старые сохранённые настройки при этом не удаляются.
- Технические поля (сервис, адрес, источник ключа) свёрнуты и раскрываются
  пунктом «Технические поля»; для своего сервера показываются автоматически.
- У ChatGPT в статусе виден email аккаунта; температура и лимит для этого
  режима скрыты, потому что Responses API их не принимает.
- Температура описана точнее: низкое значение уменьшает вариативность, но не
  гарантирует дословность — точность задаёт инструкция.
- Защита от повторной вставки: если TUI с захватом мыши не обновил primary
  selection, `smart` больше не вставляет только что сделанный перевод второй
  раз, а показывает уведомление. Состояние хранит только хеш текста и живёт
  2 минуты.
- `puptr clipboard` и пример биндинга `Ctrl+Alt+C`: перевод обычного буфера
  обмена для OpenCode/TUI, которые не отдают Wayland primary selection.
  Результат показывается облачком и остаётся в буфере.
- Управление языками в TUI: активный набор из встроенных моделей `lingua`,
  по умолчанию `en, de, it, fr, pl, pt, es, uk, ru, ko, vi`. Остальные
  встроенные языки выключены и не участвуют в определении; родной язык и
  языки перевода защищены от отключения. Добавлен вьетнамский.
- Языковые модели **не скачиваются**: они входят в сборку. Включение и
  выключение меняет только активный набор.
- В шапке облачка показывается **фактический движок** вместе с языком-
  источником (`llm · de`). При фолбэке отображается тот движок, который
  реально ответил; IPC-ответы теперь возвращают `engine`.
- Пресеты OpenAI-совместимых провайдеров: OpenRouter, Groq, Mistral,
  DeepSeek, xAI и Google Gemini. У каждого свой ключ, каталог моделей и
  обычные параметры Chat Completions.
- Smoke-проверка форматирования теперь подтверждает, что пользовательская
  инструкция, температура и `max_tokens` действительно доходят до провайдера.

### Удалено

- Посимвольный режим `type`, переключатель способа вставки в TUI и зависимость
  от `wtype`. Весь перевод вставляется через clipboard + Ctrl+V. Старое поле
  `general.insert_mode` игнорируется при чтении и удаляется при сохранении;
  миграция вручную не нужна.

### Исправлено

- LLM-ответ с `tool_calls`, `function_call` или явной незнакомой причиной
  завершения больше не считается переводом: он не вставляется и не попадает
  в кэш. Отсутствие `finish_reason` по-прежнему допустимо для локальных
  моделей. Добавлены контрактные проверки в CI.
- Правки разных полей одного LLM-подключения в двух окнах больше не затирают
  друг друга: при слиянии переносятся только реально изменённые поля.
- Локальность адреса API определяется через разбор URL: IPv6-loopback
  распознаётся, а `localhost` в логине больше не делает удалённый сервер
  локальным и не отключает требование ключа.
- Облачко хранит язык-источник и движок отдельно, поэтому фоновый перевод
  и смена языка не теряют фактический движок; ошибка не оставляет старую
  подпись.
- Обрезанный LLM-ответ (`finish_reason = "length"`) и ответ, отклонённый
  фильтром содержимого, больше не считаются переводом: они не вставляются
  и не попадают в кэш. В сообщении предлагается увеличить `max_tokens`.
- Текст перевода и ключи больше не попадают в журнал через URL сетевой
  ошибки `reqwest`: перед записью адрес удаляется из диагностики.
- TUI действительно сохраняет API-ключ и сообщает об успехе только после
  записи в системное хранилище. Пустое имя ключа отклоняется. Удаление
  отсутствующего ключа по-прежнему не ошибка, но недоступное хранилище
  больше не маскируется под успех.
- Смена модели, адреса API или промпта инвалидирует кэш переводов. Запрос,
  начатый до перезагрузки конфига, не записывает результат старого профиля
  в новый кэш.
- Конфиг сохраняется атомарно, символическая ссылка не заменяется файлом.
  TUI и облачко записывают только изменённые поля, поэтому устаревшее окно
  не отменяет язык, выбранный в другом окне. Повреждённый TOML не затирается,
  а демон не «замораживает» повторное чтение после ошибки.
- Списки настроек открываются на текущем значении: раньше внутренний код
  сравнивался с отображаемой подписью и выбирался первый пункт.
- Локальные команды и чтение выделения ограничены по времени; keyring больше
  не опрашивается на каждой перерисовке TUI.
- Ctrl+V на Omarchy/Lua отправляется штатным API Hyprland с физическим кодом V,
  без временной keymap `wtype` и scan code Escape. Ошибка диспетчера не
  считается успехом и не вызывает повторной вставки. Изменение проверено на
  отдельном Qt-поле; пользователь подтвердил работу вставки в Telegram.
- Устранена посимвольная отправка многострочного перевода: переносы больше
  не превращаются в Enter и отдельные сообщения в чате. Управляющие символы
  проверяются до ввода, ошибки вставки не вызывают повторную печать.
- Убрано обрезание отступов/крайних переносов в stdin и ответах всех движков.
  При изменении структуры строк или распознаваемого списка перевод показывается
  в облачке без замены черновика. LLM получает явную инструкцию сохранять строки.
- Облачко для коротких слов больше не обрезает подсказку и не сталкивает
  значки шапки. Ширина учитывает все элементы, подсказки занимают две короткие
  строки; длинные сочетания переносятся с увеличением высоты.
- Popup показывает фактически назначенные хоткеи, а не константы `Alt+X` /
  `Ctrl+Alt+Y`. Чтение и отображение хоткеев вынесены в общий модуль платформы
  для TUI и popup. Без назначения показывается соответствующее действие мышью.
- Первое назначение хоткея в TUI теперь добавляет отсутствующий биндинг —
  предварительно копировать строки вручную не нужно. Команда указывает на
  `puptr` из той же папки, что и запущенный TUI; чужие строки сохраняются.
- Неназначенные хоткеи больше не выдаются за работающие сочетания по умолчанию.
  Подписи действий сокращены; таблица адаптируется к ширине терминала,
  показывает `Alt+X` вместо `ALT + code:53`, подробности конфликта — внизу.
- Запись хоткеев создаёт уникальную резервную копию, атомарно заменяет файл
  и проверяет результат reload/configerrors. Комментарии-примеры `-- o.bind`
  не считаются назначениями, поддержаны литералы с одинарными кавычками и
  `o.rebind`. Ссылка на dotfiles сохраняется.
- Перед автовставкой проверяются исходное окно, точное выделение и события
  смены контекста Hyprland. Если проверка не пройдена — перевод показывается
  облачком и копируется без печати в активное приложение.
- Повторный `smart` во время перевода игнорируется: отложенные вставки не
  накапливаются. Закрытие уже показанного перевода больше не обращается к демону.
- Отсутствие primary selection не подменяется старым текстом clipboard.
- Второй демон не удаляет сокет работающего. Межпроцессная блокировка
  освобождается ядром при аварийном выходе, оставшийся сокет восстанавливается.
- Клиент повторяет только подключение к отсутствующему демону, но не запрос
  после отправки. Размер кадра IPC ограничен 1 МиБ, ожидание IPC ограничено.
- При закрытии облачка проверяется, что PID всё ещё принадлежит `puptr-popup`.
- Повторный перевод и старт popup без готового текста больше не блокируют
  Wayland: показано «Перевожу…», интерфейс остаётся отзывчивым, клавиатура
  освобождается сразу после выбора языка. Новый выбор отменяет старый IPC,
  запоздавший ответ не заменяет результат для нового языка.
- Цикл `calloop` обслуживает Wayland, канал результатов и автозакрытие без
  отдельного опрашивающего потока. Облачко не скрывается во время перевода;
  после ответа у пользователя снова есть 20 секунд на чтение.
- MT-движок ограничен 5 с, LLM — 60 с, общая последовательность попыток —
  70 с. HTTP-подключение ограничено 2 с. Политика общая для CLI и демона;
  IPC ожидает результат не дольше 75 с, `ping` — 2 с.
- Закрытие IPC-клиента отменяет выполняющийся перевод в демоне, не запускает
  оставшиеся резервные движки. Чтение keyring вынесено из потоков Tokio.

### Ограничения

- Захват и вставка используют plain text: HTML/RTF-оформление не сохраняется.
  Проверка структуры не является полным Markdown-парсером. Приложение может
  по-своему обрабатывать Ctrl+V; гарантия исправления — отсутствие Enter от
  посимвольного ввода многострочного текста, не контроль поведения любого чата.
- Защита вставки best-effort: Wayland не предоставляет атомарную проверку
  фокуса вместе со вставкой и не позволяет проверить активное поле внутри окна.
  После последней проверки остаётся короткое окно гонки с отправкой Ctrl+V.
- Отмена прерывает локальную работу; уже отправленный запрос может быть
  обработан внешним сервисом. Отменить его тарификацию приложение не может.

## [0.1.0-beta.1] — 2026-10-19

Первая пронумерованная бета: утилитой уже можно пользоваться в работе.
Обратную совместимость конфига и протокола до `0.1.0` не гарантируем.

### Добавлено

- **Ядро.** Определение языка (`lingua`, 20 языков), кэш переводов, конфиг с
  горячей перечиткой.
- **Демон** (`puptr-daemon`) и микро-клиент: Unix-сокет, кадры с префиксом
  длины, тёплые соединения. Повторный перевод того же текста — ~0.01 с.
- **Движки:** `mozhi`, `google` и `llm` (OpenAI-совместимый протокол:
  OpenAI, OpenCode Console, Ollama, свой адрес) с настраиваемым стилем
  перевода.
- **Облачко** (`puptr-popup`): Wayland layer-shell, позиция над курсором
  (или под ним у верхнего края), темы — встроенные и пользовательские
  (`theme.toml` + `frame.png` 9-slice, `background.png`, `icon.png`),
  управление с клавиатуры, чип для разовой смены языка, анимация, таймер
  автозакрытия.
- **Настройки** (`puptr-tui`): выбор из списков вместо ручного ввода,
  пояснения к полям, вкладка «Хоткеи» с назначением комбинаций и подсветкой
  занятых, режим `--dump` для просмотра вида без терминала.
- **Ключи API** — в системном хранилище секретов (`puptr key set|status|delete`),
  в конфиг не попадают.
- Установщик `install.sh` и systemd-юнит `puptr-daemon.service`.

### Решения, которые стоит знать

- Комбинации задаются **физическими** клавишами (`code:N`, XKB = evdev + 8),
  поэтому работают в любой раскладке.
- `Alt+Shift` не используется: этой парой Omarchy переключает раскладку.
- Определение языка живёт в демоне — клиент в горячем пути весит ~8 МБ
  вместо ~102 МБ.

### Известные ограничения

- Вход ChatGPT по подписке реализован, но переключение сохранённых
  ChatGPT-аккаунтов и отзыв сессии при выходе ещё не сделаны.
- Для OpenCode публичного входа по подписке нет — только ключ API.
- Порт на Windows отложен.
- Комбинации, собираемые в Lua циклом (например, `SUPER + 1…0` в tiling.lua
  Omarchy), не распознаются как занятые.
- Версию сообщает только `puptr ping`; отдельного номера версии протокола нет.
