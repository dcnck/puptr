-- Биндинги puptr для ~/.config/hypr/bindings.lua
--
-- `code:N` — это XKB-код (evdev + 8), поэтому привязка работает в ЛЮБОЙ
-- раскладке: X = evdev 45 → code:53, Y = 21 → 29, T = 20 → 28.

-- Alt+X — умный перевод выделенного: родной текст → вставка в строку,
-- чужой → облачко у курсора. Повторное нажатие закрывает облачко.
o.bind("ALT + code:53", "Перевод: умный", "%h/.local/bin/puptr smart")

-- Не используем Alt+Shift: этой парой Omarchy переключает раскладку,
-- и биндинг не сработал бы.

-- Ctrl+Alt+X — выбрать язык, НА КОТОРЫЙ переводить родной текст (без перевода).
o.bind("CTRL + ALT + code:53", "Перевод: язык сочинения", "%h/.local/bin/puptr pick compose")

-- Ctrl+Alt+Y — выбрать язык для перевода чужого текста.
o.bind("CTRL + ALT + code:29", "Перевод: язык чтения", "%h/.local/bin/puptr pick read")

-- Ctrl+Alt+C — перевести текст из буфера обмена. Нужно для TUI (OpenCode),
-- которые перехватывают мышь и не обновляют primary selection.
o.bind("CTRL + ALT + code:54", "Перевод: из буфера", "%h/.local/bin/puptr clipboard")

-- Super+Shift+T — полный экран настроек. TUI рисуется в терминале, поэтому
-- запускаем через обёртку Omarchy.
o.bind("SUPER + SHIFT + code:28", "Перевод: настройки", "omarchy-launch-terminal %h/.local/bin/puptr tui")
