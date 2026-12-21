//! Темы оформления облачка.
//!
//! Тема — это набор цветов, отступов и необязательных картинок. Есть две
//! породы тем:
//!
//! * **встроенные** (`anime`, `plain`) — рисуются кодом;
//! * **пользовательские** — лежат в `~/.config/puptranslate/themes/<имя>/`
//!   и состоят из `theme.toml` и картинок:
//!     * `frame.png` — рамка 9-slice (края тянутся, углы нет; центр
//!       прозрачный);
//!     * `background.png` — картинка-подложка внутри рамки;
//!     * `icon.png` — значок в «шапке» облачка.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use tiny_skia::Pixmap;

/// Цвет в формате RGBA (0–255).
pub type Rgba = (u8, u8, u8, u8);

/// Пиксель-арт-спрайт: сетка символов + палитра.
///
/// `.` — прозрачный пиксель, остальные символы ищутся в [`Sprite::palette`].
#[derive(Clone, Copy)]
pub struct Sprite {
    pub rows: &'static [&'static str],
    pub palette: &'static [(char, Rgba)],
    /// Во сколько раз увеличить каждый «пиксель».
    pub scale: f32,
}

impl Sprite {
    pub fn width(&self) -> f32 {
        let cols = self
            .rows
            .iter()
            .map(|r| r.chars().count())
            .max()
            .unwrap_or(0);
        cols as f32 * self.scale
    }

    pub fn height(&self) -> f32 {
        self.rows.len() as f32 * self.scale
    }

    pub fn color(&self, ch: char) -> Option<Rgba> {
        self.palette
            .iter()
            .find(|(c, _)| *c == ch)
            .map(|(_, color)| *color)
    }
}

/// Внешний вид облачка.
#[derive(Clone)]
pub struct Theme {
    pub bg: Rgba,
    /// Внешняя рамка (неон или тонкий контур Windows 11).
    pub border_outer: Rgba,
    /// Внутренняя рамка (для «двойного» аниме-контура).
    pub border_inner: Rgba,
    pub text: Rgba,
    /// Приглушённый цвет подсказок и метаданных.
    pub muted: Rgba,
    /// Акцент: чип, выделение активного языка, полоса прокрутки.
    pub accent: Rgba,
    /// Второй цвет градиента акцентной полосы.
    pub accent_alt: Rgba,
    /// Цвет текста поверх акцентного фона (чип языка).
    pub accent_text: Rgba,
    /// Подложка кнопок и бейджей в шапке.
    pub surface_elevated: Rgba,
    /// Рисовать ли градиентную акцентную полосу сверху панели (для `anime`).
    pub accent_bar: bool,
    /// Радиус мягкой тени вокруг панели (0.0 — без тени).
    pub shadow: f32,
    /// Базовый цвет мягкой тени.
    pub shadow_color: Rgba,
    pub radius: f32,
    pub padding: f32,
    pub border_width: f32,
    pub font_size: f32,
    pub line_height: f32,
    pub max_text_width: f32,
    pub sprite: Option<Sprite>,
    /// Рамка 9-slice из `frame.png` (если задана, векторные рамки не рисуем).
    pub frame: Option<Pixmap>,
    /// Размер угла 9-slice в пикселях.
    pub slice: u32,
    /// Подложка внутри рамки (`background.png`).
    pub background: Option<Pixmap>,
    /// Насколько сильно проявлять подложку (0.0–1.0).
    pub background_opacity: f32,
    /// Значок в «шапке» (`icon.png`) — вместо встроенного спрайта.
    pub icon: Option<Pixmap>,
}

/// Четырёхлучевая звёздочка — «искра» в углу облачка.
static SPARKLE: Sprite = Sprite {
    rows: &[
        "...2...", "...3...", ".23332.", "2333332", ".23332.", "...3...", "...2...",
    ],
    palette: &[('2', (255, 120, 200, 235)), ('3', (255, 235, 250, 255))],
    scale: 2.0,
};

impl Default for Theme {
    /// Тема по умолчанию — «аниме».
    fn default() -> Self {
        Self::anime()
    }
}

impl Theme {
    /// Строгая тёмная тема в стиле Windows 11 Fluent.
    pub fn fluent_dark() -> Self {
        Self {
            bg: (32, 32, 36, 248),
            border_outer: (255, 255, 255, 32),
            border_inner: (0, 0, 0, 0),
            text: (243, 243, 246, 255),
            muted: (166, 170, 178, 255),
            accent: (96, 205, 255, 255),
            accent_alt: (0, 120, 212, 255),
            accent_text: (16, 18, 24, 255),
            surface_elevated: (255, 255, 255, 22),
            accent_bar: false,
            shadow: 10.0,
            shadow_color: (0, 0, 0, 68),
            radius: 10.0,
            padding: 14.0,
            border_width: 1.0,
            font_size: 15.0,
            line_height: 22.0,
            max_text_width: 460.0,
            sprite: None,
            frame: None,
            slice: 8,
            background: None,
            background_opacity: 0.4,
            icon: None,
        }
    }

    /// Строгая светлая тема в стиле Windows 11 Fluent.
    pub fn fluent_light() -> Self {
        Self {
            bg: (249, 249, 251, 252),
            border_outer: (0, 0, 0, 28),
            border_inner: (0, 0, 0, 0),
            text: (26, 26, 30, 255),
            muted: (102, 106, 114, 255),
            accent: (0, 103, 192, 255),
            accent_alt: (0, 120, 212, 255),
            accent_text: (255, 255, 255, 255),
            surface_elevated: (0, 0, 0, 14),
            accent_bar: false,
            shadow: 10.0,
            shadow_color: (0, 0, 0, 38),
            radius: 10.0,
            padding: 14.0,
            border_width: 1.0,
            font_size: 15.0,
            line_height: 22.0,
            max_text_width: 460.0,
            sprite: None,
            frame: None,
            slice: 8,
            background: None,
            background_opacity: 0.4,
            icon: None,
        }
    }

    /// Fluent-тема с учётом светлого или тёмного режима системы.
    pub fn fluent(system_light: bool) -> Self {
        if system_light {
            Self::fluent_light()
        } else {
            Self::fluent_dark()
        }
    }

    /// Аниме-тема: тёмная панель, неоновый двойной контур, градиентный акцент
    /// и звёздочка в углу.
    pub fn anime() -> Self {
        Self {
            bg: (16, 14, 24, 246),
            border_outer: (255, 96, 190, 255),
            border_inner: (110, 230, 255, 200),
            text: (238, 234, 248, 255),
            muted: (238, 234, 248, 120),
            accent: (255, 96, 190, 255),
            accent_alt: (110, 230, 255, 255),
            accent_text: (16, 14, 24, 255),
            surface_elevated: (238, 234, 248, 30),
            accent_bar: true,
            shadow: 0.0,
            shadow_color: (0, 0, 0, 0),
            radius: 14.0,
            padding: 14.0,
            border_width: 2.0,
            font_size: 16.0,
            line_height: 22.0,
            max_text_width: 460.0,
            sprite: Some(SPARKLE),
            frame: None,
            slice: 8,
            background: None,
            background_opacity: 0.4,
            icon: None,
        }
    }

    /// Скромная тёмная тема без украшений — на случай, если аниме не нужен.
    pub fn plain() -> Self {
        Self {
            bg: (18, 18, 22, 245),
            border_outer: (255, 255, 255, 46),
            border_inner: (0, 0, 0, 0),
            text: (232, 232, 238, 255),
            muted: (232, 232, 238, 120),
            accent: (0, 0, 0, 0),
            accent_alt: (0, 0, 0, 0),
            accent_text: (18, 18, 22, 255),
            surface_elevated: (232, 232, 238, 30),
            accent_bar: false,
            shadow: 0.0,
            shadow_color: (0, 0, 0, 0),
            radius: 12.0,
            padding: 14.0,
            border_width: 1.0,
            font_size: 16.0,
            line_height: 22.0,
            max_text_width: 460.0,
            sprite: None,
            frame: None,
            slice: 8,
            background: None,
            background_opacity: 0.4,
            icon: None,
        }
    }

    /// Выбрать встроенную тему по имени с учётом светлой/тёмной темы ОС.
    pub fn builtin_with_system(name: &str, system_light: bool) -> Self {
        match name {
            "fluent" => Self::fluent(system_light),
            "fluent-dark" => Self::fluent_dark(),
            "fluent-light" => Self::fluent_light(),
            "plain" => Self::plain(),
            _ => Self::anime(),
        }
    }

    /// Выбрать встроенную тему по имени (неизвестное имя → аниме).
    pub fn builtin(name: &str) -> Self {
        Self::builtin_with_system(name, false)
    }

    /// Имена встроенных тем (для перебора в настройках).
    pub fn builtin_names() -> &'static [&'static str] {
        &["fluent", "fluent-dark", "fluent-light", "anime", "plain"]
    }

    /// Загрузить тему с явным флагом светлой темы ОС.
    pub fn load_with_system(name: &str, system_light: bool) -> Self {
        Self::from_dir(&themes_dir().join(name))
            .unwrap_or_else(|| Self::builtin_with_system(name, system_light))
    }

    /// Загрузить тему: сначала ищем пользовательскую в
    /// `~/.config/puptranslate/themes/<имя>/`, иначе берём встроенную.
    pub fn load(name: &str) -> Self {
        Self::load_with_system(name, false)
    }

    /// Собрать тему из каталога. `None` — если `theme.toml` нет или он битый.
    fn from_dir(dir: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(dir.join("theme.toml")).ok()?;
        let file: ThemeFile = toml::from_str(&text).ok()?;

        // Берём за основу скромную тему и накладываем настройки из файла.
        let mut theme = Self::plain();
        theme.bg = rgba(file.bg);
        theme.text = rgba(file.text);
        theme.muted = (theme.text.0, theme.text.1, theme.text.2, 120);
        theme.accent = rgba(file.accent);
        theme.accent_alt = rgba(file.accent_alt);
        theme.accent_text = theme.bg;
        theme.surface_elevated = (theme.text.0, theme.text.1, theme.text.2, 30);
        theme.accent_bar = theme.accent.3 > 0;
        theme.border_outer = rgba(file.border_outer);
        theme.border_inner = rgba(file.border_inner);
        theme.radius = file.radius;
        theme.padding = file.padding;
        theme.border_width = file.border_width;
        theme.font_size = file.font_size.max(8.0);
        theme.line_height = file.line_height.max(theme.font_size);
        theme.max_text_width = file.max_text_width.max(120.0);
        theme.slice = file.slice.max(1);
        theme.background_opacity = file.background_opacity.clamp(0.0, 1.0);

        theme.frame = load_png(&dir.join("frame.png"));
        theme.background = load_png(&dir.join("background.png"));
        theme.icon = load_png(&dir.join("icon.png"));
        // У темы с картинками встроенный спрайт не нужен.
        theme.sprite = None;
        Some(theme)
    }

    /// Имена доступных тем: пользовательские, затем встроенные.
    ///
    /// Логику держим в ядре, чтобы её же мог использовать экран настроек.
    pub fn available() -> Vec<String> {
        puptr_core::config::available_themes()
    }
}

/// Каталог пользовательских тем.
pub fn themes_dir() -> PathBuf {
    puptr_core::config::config_dir().join("themes")
}

fn load_png(path: &Path) -> Option<Pixmap> {
    let bytes = std::fs::read(path).ok()?;
    Pixmap::decode_png(&bytes).ok()
}

fn rgba([r, g, b, a]: [u8; 4]) -> Rgba {
    (r, g, b, a)
}

/// Содержимое `theme.toml`. Лишние ключи в файле игнорируются.
#[derive(Deserialize)]
#[serde(default)]
struct ThemeFile {
    bg: [u8; 4],
    text: [u8; 4],
    accent: [u8; 4],
    accent_alt: [u8; 4],
    border_outer: [u8; 4],
    border_inner: [u8; 4],
    radius: f32,
    padding: f32,
    border_width: f32,
    font_size: f32,
    line_height: f32,
    max_text_width: f32,
    slice: u32,
    background_opacity: f32,
}

impl Default for ThemeFile {
    fn default() -> Self {
        Self {
            bg: [18, 18, 22, 245],
            text: [232, 232, 238, 255],
            accent: [0, 0, 0, 0],
            accent_alt: [0, 0, 0, 0],
            border_outer: [255, 255, 255, 46],
            border_inner: [0, 0, 0, 0],
            radius: 12.0,
            padding: 14.0,
            border_width: 1.0,
            font_size: 16.0,
            line_height: 22.0,
            max_text_width: 460.0,
            slice: 8,
            background_opacity: 0.4,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_name_falls_back_to_builtin() {
        // Пользовательской темы с таким именем нет — берём встроенную.
        let theme = Theme::load("такой-темы-точно-нет");
        assert!(
            theme.sprite.is_some(),
            "должна достаться встроенная «аниме»"
        );
        assert!(theme.frame.is_none());
    }

    #[test]
    fn loads_colors_and_images_from_directory() {
        let dir = std::env::temp_dir().join("puptr-theme-load-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("theme.toml"),
            "slice = 4\nbg = [10, 20, 30, 255]\nbackground_opacity = 0.5\n",
        )
        .unwrap();

        // Крошечная картинка-рамка, чтобы проверить загрузку PNG.
        let mut frame = Pixmap::new(12, 12).unwrap();
        frame.fill(tiny_skia::Color::from_rgba8(200, 150, 60, 255));
        std::fs::write(dir.join("frame.png"), frame.encode_png().unwrap()).unwrap();

        let theme = Theme::from_dir(&dir).expect("тема должна загрузиться");
        assert_eq!(theme.slice, 4);
        assert_eq!(theme.bg, (10, 20, 30, 255));
        assert!(theme.frame.is_some(), "рамка должна подхватиться");
        assert!(theme.background.is_none(), "подложки нет — и хорошо");
        assert!(
            theme.sprite.is_none(),
            "у темы с картинками спрайт не нужен"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}
