# Smoke-проверки

Дополнительные проверки поведения, которое неудобно или опасно тестировать
в рабочем чате. Все автоматические сценарии используют временные конфиги,
заглушки процессов и локальные сокеты; рабочие настройки, буфер обмена и
клавиатура не затрагиваются.

## Автоматические (запускаются в CI)

Сначала соберите бинарники:

```bash
cargo build -p puptr -p puptr-tui
```

Затем из корня репозитория:

```bash
python3 scripts/smoke/insertion.py
python3 scripts/smoke/formatting.py
python3 scripts/smoke/tui_hotkeys.py
python3 scripts/smoke/config_migration.py
python3 scripts/smoke/llm_models.py
python3 scripts/smoke/llm_wizard.py
```

| Скрипт | Что проверяет |
|---|---|
| `insertion.py` | Linux-адаптер кладёт точный многострочный текст в буфер, отправляет ровно один Ctrl+V, не повторяет вставку после ошибки; подменены `wl-copy` и `hyprctl`. |
| `formatting.py` | Полный путь `puptr translate` → локальный OpenAI-совместимый HTTP → stdout: CRLF, пустые строки, отступы, маркеры списка; обрезанный LLM-ответ отклоняется. |
| `tui_hotkeys.py` | Настоящий TUI в PTY на 66 колонок: первое назначение и переназначение, резервная копия, вызовы `reload`/`configerrors`, валидность Lua. `hyprctl` — заглушка, живой `bindings.lua` не меняется. |
| `config_migration.py` | Старый плоский `[engine.llm]` открывается в TUI, сохраняется как одно подключение, и адрес, модель, ключ, стиль, температура и лимит остаются на месте. |
| `llm_models.py` | Вкладка «Нейросеть» получает каталог моделей от локального OpenAI-совместимого сервера, показывает его в списке и сохраняет выбранную модель. Внешняя сеть и keyring не используются. |
| `llm_wizard.py` | Мастер «Свой адрес»: сервис → адрес → необязательный ключ → каталог → модель. Подключение сохраняется с `auth = "none"`; внешняя сеть и keyring не используются. |

`PUPUTR_BIN` и `PUPUTR_TUI` позволяют указать другие бинарники. Для
`tui_hotkeys.py` желателен `lua`/`lua5.4`: без него проверка синтаксиса
пропускается, остальные шаги выполняются.

## Ручные (нужны Wayland/Hyprland)

Эти сценарии запускаются на живой сессии, но по-прежнему не вводят текст в
рабочий чат: облачко работает с локальной IPC-заглушкой, Qt-поле — во
вложенном приватном Hyprland.

```bash
# Облачко: обновление без событий, отсутствие захвата клавиатуры
python3 scripts/smoke/popup.py

# Полный smart → Ctrl+V → Qt-поле; рабочее поле не используется
python3 scripts/smoke/qt_insertion.py

# Дополнительно: одна строка, русская раскладка и удержанный Alt
PROBE_SINGLE_LINE=1 python3 scripts/smoke/qt_insertion.py
PROBE_RUSSIAN=1 PROBE_HOLD_ALT=1 python3 scripts/smoke/qt_insertion.py

# Частичное выделение: текст до и после диапазона должен сохраниться
PROBE_PARTIAL=1 python3 scripts/smoke/qt_insertion.py

# Настоящий демон + локальная HTTP-заглушка + настоящий Ctrl+V, без реальных API
PROBE_REAL_DAEMON=1 PROBE_PARTIAL=1 PROBE_SINGLE_LINE=1 \
  PROBE_SOURCE_TEXT='Не спамьте пожалуйста' \
  PROBE_TRANSLATED_TEXT='Please do not spam.' \
  python3 scripts/smoke/qt_insertion.py
```

Для `qt_insertion.py` нужны `Hyprland`, Qt6 Widgets, `g++`, `cc`,
`wayland-scanner`, `wayland-protocols`, `wl-clipboard`, `pkg-config` и
`xkbcommon`. Скрипт сам находит XML протокола виртуальной клавиатуры,
включая запасной путь в cargo registry.

Артефакты каждого запуска (логи, запросы, итоговый текст) остаются во
временном каталоге, путь печатается в конце. В CI он удаляется вместе с
раннером.
