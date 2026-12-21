//! Отрисовка облачка: панель, украшения, текст, «языковой чип» и список языков.
//!
//! Здесь нет ни строчки про Wayland — только «нарисовать картинку» и
//! **посчитать геометрию** (где чип, где пункты списка), чтобы обработчик
//! мыши мог понять, куда попал клик.
//!
//! Слои:
//! * `cosmic_text` — раскладка текста (перенос, шейпинг, измерение);
//! * `tiny_skia` — фон, двойная неоновая рамка, градиент, спрайт, глифы.

use cosmic_text::{
    Align, Attrs, Buffer, Color, FontSystem, Metrics, Scroll, Shaping, SwashCache, Wrap,
};
use tiny_skia::{
    FillRule, FilterQuality, GradientStop, LinearGradient, Paint, Path, PathBuilder, Pattern,
    Pixmap, PixmapPaint, Point, Rect, SpreadMode, Stroke, Transform,
};

use crate::theme::{Rgba, Sprite, Theme};

/// Прямоугольник в тех же координатах, что и буфер поверхности.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        let (x, y) = (x as f32, y as f32);
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Визуальный тон облачка: обычный перевод, ожидание, уведомление или ошибка.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewTone {
    #[default]
    Normal,
    Loading,
    Notice,
    Error,
}

/// Что нарисовать.
pub struct View {
    /// Текст перевода (или заголовок в режиме выбора языка).
    pub text: String,
    /// Определённый язык-источник (код) — показывается слева сверху.
    pub source: Option<String>,
    /// Код языка на чипе (справа сверху). `None` — чипа нет.
    pub chip: Option<String>,
    /// Кнопка копирования в шапке (например, «Копировать» или «Скопировано ✓»).
    pub copy: Option<String>,
    /// Подтверждение успешного копирования (зелёный акцент кнопки).
    pub copied: bool,
    /// Курсор наведён на чип языка.
    pub hover_chip: bool,
    /// Курсор наведён на кнопку копирования.
    pub hover_copy: bool,
    /// Курсор наведён на бейдж движка/источника (переключение движка кликом).
    pub hover_source: bool,
    /// Открытый список языков: (код, название).
    pub menu: Option<Vec<(String, String)>>,
    /// Мелкая подсказка внизу панели (например, про горячие клавиши).
    pub hint: Option<String>,
    /// Пункт списка под курсором (индекс языка).
    pub hover: Option<usize>,
    /// Индекс текущего языка — его подсвечиваем в списке.
    pub mark: Option<usize>,
    /// С какого пункта показывать список (прокрутка).
    pub scroll: usize,
    /// Сколько пунктов помещается за раз.
    pub visible: usize,
    /// С какой визуальной строки показывать длинный текст перевода.
    pub text_scroll: usize,
    /// Ограничение общей высоты поверхности (например, высота экрана с отступами).
    pub max_height: Option<f32>,
    /// Масштаб DPI (1.0 = 96 DPI, 1.5 = 150%, 2.0 = 200%).
    pub scale: f32,
    /// Тон панели для визуального разделения переводов, загрузок и ошибок.
    pub tone: ViewTone,
}

impl View {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            source: None,
            chip: None,
            copy: None,
            copied: false,
            hover_chip: false,
            hover_copy: false,
            hover_source: false,
            menu: None,
            hint: None,
            hover: None,
            mark: None,
            scroll: 0,
            visible: usize::MAX,
            text_scroll: 0,
            max_height: None,
            scale: 1.0,
            tone: ViewTone::Normal,
        }
    }

    /// Добавить кликабельный чип с языком перевода.
    pub fn with_chip(mut self, chip: impl Into<String>) -> Self {
        self.chip = Some(chip.into());
        self
    }

    /// Добавить значок языка-источника.
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Открыть список языков.
    pub fn with_menu(mut self, items: Vec<(String, String)>) -> Self {
        self.menu = Some(items);
        self
    }
}

/// Геометрия нарисованного — для попаданий мышью.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    /// Область чипа.
    pub chip: RectF,
    /// Область кнопки копирования.
    pub copy: RectF,
    pub source: RectF,
    pub decor: RectF,
    pub text: RectF,
    pub hint: Option<RectF>,
    /// Общее число визуальных строк в блоке текста и сколько строк поместилось.
    pub text_total_lines: usize,
    pub text_visible_lines: usize,
    /// Области пунктов списка (пусто, если список закрыт).
    pub items: Vec<RectF>,
}

/// Готовая картинка панели.
pub struct Panel {
    pub width: u32,
    pub height: u32,
    /// Пиксели в формате `wl_shm::Format::Argb8888` (BGRA, premultiplied).
    pub pixels: Vec<u8>,
}

/// Высота акцентной полосы сверху.
const ACCENT_HEIGHT: f32 = 4.0;
/// Отступ от полосы до текста.
const ACCENT_GAP: f32 = 8.0;
/// Размер «языкового чипа».
const CHIP_W: f32 = 32.0;
const CHIP_H: f32 = 18.0;
/// Высота пункта списка языков.
const MENU_ITEM_H: f32 = 22.0;
/// Внутренние отступы списка.
const MENU_PAD: f32 = 6.0;
/// Минимальная ширина списка.
const MENU_MIN_W: f32 = 170.0;
/// Зазор между панелью и списком.
const MENU_GAP: f32 = 4.0;
/// Подсказка не должна касаться ни текста, ни нижней рамки.
const HINT_GAP: f32 = 6.0;
/// Сколько места справа в списке оставляем под полосу прокрутки.
const SCROLLBAR_RESERVE: f32 = 10.0;

/// Разложить текст: вернуть (ширина, высота, число строк).
fn lay_out(
    font_system: &mut FontSystem,
    text: &str,
    font_size: f32,
    line_height: f32,
    max_width: f32,
) -> (f32, f32, usize) {
    let mut buffer = Buffer::new(font_system, Metrics::new(font_size, line_height));
    buffer.set_wrap(Wrap::WordOrGlyph);
    buffer.set_text(text, &Attrs::new(), Shaping::Advanced, None);
    // Ширину задаём, чтобы текст переносился, а высоту — заведомо большую:
    // `shape_until_scroll` раскладывает только «видимые» строки.
    buffer.set_size(Some(max_width), Some(100_000.0));
    buffer.shape_until_scroll(font_system, false);

    let mut width = 0.0f32;
    let mut lines = 0usize;
    for run in buffer.layout_runs() {
        // Каждый прогон — одна визуальная строка (`run.line_i` — индекс абзаца).
        width = width.max(run.line_w);
        lines += 1;
    }
    (
        width.ceil(),
        lines.max(1) as f32 * line_height,
        lines.max(1),
    )
}

/// Нарисовать однострочную или многострочную надпись в точке (x, y) с опциональной прокруткой.
#[allow(clippy::too_many_arguments)]
fn draw_block_scrolled(
    pixmap: &mut Pixmap,
    font_system: &mut FontSystem,
    swash_cache: &mut SwashCache,
    text: &str,
    font_size: f32,
    line_height: f32,
    color: Rgba,
    x: f32,
    y: f32,
    max_width: f32,
    max_height: f32,
    scroll_lines: usize,
) {
    let mut buffer = Buffer::new(font_system, Metrics::new(font_size, line_height));
    buffer.set_wrap(Wrap::WordOrGlyph);
    // Выравнивание всегда влево: так список языков и перевод выглядят
    // единообразно, даже если текст справа налево (арабский, иврит).
    buffer.set_text(text, &Attrs::new(), Shaping::Advanced, Some(Align::Left));
    buffer.set_size(Some(max_width), Some(max_height));
    if scroll_lines > 0 {
        buffer.set_scroll(Scroll::new(0, scroll_lines as f32 * line_height, 0.0));
    }

    let base = Color::rgba(color.0, color.1, color.2, color.3);
    let clip_bottom = (y + max_height).ceil();
    buffer.draw(font_system, swash_cache, base, |gx, gy, gw, gh, glyph| {
        let a = glyph.a();
        if a == 0 {
            return;
        }
        let py = y + gy as f32;
        if py + (gh as f32) <= y || py >= clip_bottom {
            return;
        }
        let mut paint = Paint::default();
        paint.set_color_rgba8(glyph.r(), glyph.g(), glyph.b(), a);
        paint.anti_alias = false;
        let rect = Rect::from_xywh(x + gx as f32, py, gw as f32, gh as f32);
        if let Some(rect) = rect {
            pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }
    });
}

/// Нарисовать однострочную или многострочную надпись в точке (x, y).
#[allow(clippy::too_many_arguments)]
fn draw_block(
    pixmap: &mut Pixmap,
    font_system: &mut FontSystem,
    swash_cache: &mut SwashCache,
    text: &str,
    font_size: f32,
    line_height: f32,
    color: Rgba,
    x: f32,
    y: f32,
    max_width: f32,
    max_height: f32,
) {
    draw_block_scrolled(
        pixmap,
        font_system,
        swash_cache,
        text,
        font_size,
        line_height,
        color,
        x,
        y,
        max_width,
        max_height,
        0,
    );
}

/// Долгоживущий отрисовщик.
///
/// Зачем отдельный тип: при создании `FontSystem` перечитывает системные
/// шрифты — это заметная задержка, а `SwashCache` кэширует растеризованные
/// глифы. Держим оба на всё время жизни облачка (иначе прокрутка «лагает»).
pub struct Renderer {
    font_system: FontSystem,
    swash_cache: SwashCache,
}

impl Default for Renderer {
    fn default() -> Self {
        Self {
            font_system: FontSystem::new(),
            swash_cache: SwashCache::new(),
        }
    }
}

impl Renderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Нарисовать облачко и вернуть картинку вместе с геометрией.
    pub fn render(&mut self, view: &View, theme: &Theme) -> (Pixmap, Layout) {
        let font_system = &mut self.font_system;
        let swash_cache = &mut self.swash_cache;

        let scale = if view.scale.is_finite() && view.scale > 0.0 {
            view.scale.clamp(0.75, 3.0)
        } else {
            1.0
        };
        let font_size = theme.font_size * scale;
        let line_height = theme.line_height * scale;
        let max_text_limit = theme.max_text_width * scale;
        let pad = theme.padding.max(0.0) * scale;
        let radius = theme.radius * scale;
        let border_width = theme.border_width * scale;
        let chip_min_w = CHIP_W * scale;
        let chip_h = CHIP_H * scale;
        let menu_item_h = MENU_ITEM_H * scale;
        let menu_pad = MENU_PAD * scale;
        let menu_min_w = MENU_MIN_W * scale;
        let menu_gap = MENU_GAP * scale;
        let hint_gap = HINT_GAP * scale;
        let scrollbar_reserve = SCROLLBAR_RESERVE * scale;
        let header_elem_gap = 8.0 * scale;

        let shadow = if theme.frame.is_none() {
            theme.shadow.max(0.0) * scale
        } else {
            0.0
        };
        let shadow_x = shadow.ceil();
        let shadow_top = (shadow * 0.6).ceil();
        let shadow_bottom = (shadow * 1.4).ceil();

        // Акцентная полоса нужна только векторным темам с явным `accent_bar` (например, `anime`).
        let accent_h = if theme.frame.is_none() && theme.accent_bar && alpha(theme.accent) > 0 {
            ACCENT_HEIGHT * scale
        } else {
            0.0
        };
        let accent_gap = if accent_h > 0.0 {
            ACCENT_GAP * scale
        } else {
            0.0
        };

        // Значок в «шапке»: картинка темы (масштабируем до высоты чипа) или
        // встроенный пиксель-арт-спрайт.
        let (decor_w, decor_h) = if let Some(icon) = theme.icon.as_ref() {
            let h = chip_h;
            let w = (icon.width() as f32 * h / icon.height().max(1) as f32).round();
            (w, h)
        } else if let Some(sprite) = theme.sprite.as_ref() {
            (sprite.width() * scale, sprite.height() * scale)
        } else {
            (0.0, 0.0)
        };

        let label_size = font_size * 0.72;
        let source_w = view
            .source
            .as_deref()
            .map(|source| {
                let (width, _, _) =
                    lay_out(font_system, source, label_size, label_size, 200.0 * scale);
                (width + 12.0 * scale).max(28.0 * scale)
            })
            .unwrap_or(0.0);

        let chip_w = view
            .chip
            .as_deref()
            .map(|code| {
                let (width, _, _) =
                    lay_out(font_system, code, label_size, label_size, 120.0 * scale);
                (width + 12.0 * scale).max(chip_min_w)
            })
            .unwrap_or(0.0);

        let copy_w = view
            .copy
            .as_deref()
            .filter(|label| !label.trim().is_empty())
            .map(|label| {
                let (width, _, _) =
                    lay_out(font_system, label, label_size, label_size, 180.0 * scale);
                (width + 14.0 * scale).max(52.0 * scale)
            })
            .unwrap_or(0.0);

        let mut right_w = 0.0f32;
        if chip_w > 0.0 {
            right_w += chip_w;
        }
        if copy_w > 0.0 {
            if right_w > 0.0 {
                right_w += 6.0 * scale;
            }
            right_w += copy_w;
        }
        if decor_w > 0.0 {
            if right_w > 0.0 {
                right_w += header_elem_gap;
            }
            right_w += decor_w;
        }

        let header_w = source_w
            + right_w
            + if source_w > 0.0 && right_w > 0.0 {
                header_elem_gap
            } else {
                0.0
            };
        let has_header = header_w > 0.0;
        let header_h = if has_header { chip_h.max(decor_h) } else { 0.0 };
        let header_gap = if has_header { 6.0 * scale } else { 0.0 };

        // При статусе ошибки/ожидания рисуем тонкую вертикальную полосу слева от текста.
        let tone_stripe = matches!(
            view.tone,
            ViewTone::Error | ViewTone::Loading | ViewTone::Notice
        );
        let tone_indent = if tone_stripe { 10.0 * scale } else { 0.0 };

        // Шапка, перевод и подсказка — разные строки. Каждая участвует в
        // измерении ширины, иначе слово «т» обрезает хоткеи или сталкивает значки.
        let text_max_w = max_text_limit.max(header_w).max(120.0 * scale);

        let (text_w, measured_text_h, text_total_lines) = lay_out(
            font_system,
            &view.text,
            font_size,
            line_height,
            (text_max_w - tone_indent).max(80.0 * scale),
        );

        let hint = view.hint.as_deref().filter(|text| !text.trim().is_empty());
        let hint_size = (font_size - 4.0 * scale).max(8.0 * scale);
        let hint_line_height = hint_size + 3.0 * scale;
        let (hint_w, hint_h, _) = hint
            .map(|hint| lay_out(font_system, hint, hint_size, hint_line_height, text_max_w))
            .unwrap_or((0.0, 0.0, 0));

        // Список языков, если открыт. Показываем окно [scroll, scroll+visible).
        let menu = view.menu.as_ref().filter(|items| !items.is_empty());
        let total_items = menu.map(Vec::len).unwrap_or(0);
        let visible_items = if total_items == 0 {
            0
        } else {
            view.visible.max(1).min(total_items)
        };
        let scroll = if total_items > visible_items {
            view.scroll.min(total_items - visible_items)
        } else {
            0
        };
        let menu_h = if visible_items > 0 {
            menu_pad * 2.0 + visible_items as f32 * menu_item_h
        } else {
            0.0
        };
        let menu_extra = if menu.is_some() {
            menu_gap + menu_h
        } else {
            0.0
        };

        let hint_extra = if hint.is_some() {
            hint_gap + hint_h
        } else {
            0.0
        };
        let panel_chrome_h = pad * 2.0 + accent_h + accent_gap + header_h + header_gap + hint_extra;
        // Ограничиваем высоту текстового блока экраном (с запасом под меню и тень),
        // чтобы большой абзац не уводил облачко за границы монитора.
        let (text_h, text_visible_lines) = if let Some(limit) = view.max_height {
            let max_text_h =
                (limit - shadow_top - shadow_bottom - panel_chrome_h - menu_extra).max(line_height);
            let max_lines = (max_text_h / line_height).floor().max(1.0) as usize;
            let visible = text_total_lines.min(max_lines).max(1);
            (measured_text_h.min(visible as f32 * line_height), visible)
        } else {
            (measured_text_h, text_total_lines.max(1))
        };
        let text_scrollable = text_total_lines > text_visible_lines;
        let text_scroll = view
            .text_scroll
            .min(text_total_lines.saturating_sub(text_visible_lines));
        let text_bar_extra = if text_scrollable {
            scrollbar_reserve
        } else {
            0.0
        };

        let content_w = (text_w + tone_indent + text_bar_extra)
            .max(header_w)
            .max(hint_w)
            .ceil()
            .max(1.0);
        let panel_w = (content_w + pad * 2.0).ceil().max(1.0);
        let panel_h = (text_h + panel_chrome_h).ceil().max(1.0);

        let ox = shadow_x;
        let oy = shadow_top;
        let content_y = oy + pad + accent_h + accent_gap;
        let text_rect = RectF {
            x: ox + pad + tone_indent,
            y: content_y + header_h + header_gap,
            w: (content_w - tone_indent - text_bar_extra).max(1.0),
            h: text_h,
        };
        let hint_rect = hint.map(|_| RectF {
            x: ox + pad,
            y: text_rect.y + text_h + hint_gap,
            w: content_w,
            h: hint_h,
        });
        let source_rect = if source_w > 0.0 {
            RectF {
                x: ox + pad,
                y: content_y,
                w: source_w,
                h: chip_h,
            }
        } else {
            RectF::default()
        };
        let mut decor_rect = RectF::default();

        let total_panel_w = panel_w.max(if menu.is_some() { menu_min_w } else { 0.0 });
        let total_w = total_panel_w + shadow_x * 2.0;
        let total_h = shadow_top + panel_h + menu_extra + shadow_bottom;

        let width = total_w.ceil().max(1.0) as u32;
        let height = total_h.ceil().max(1.0) as u32;
        let mut pixmap = Pixmap::new(width, height).expect("нулевой размер панели");

        // ── мягкая тень панели (Fluent) ──────────────────────────────────
        if shadow > 0.0 && alpha(theme.shadow_color) > 0 {
            draw_soft_shadow(
                &mut pixmap,
                ox,
                oy,
                panel_w,
                panel_h,
                radius,
                shadow,
                theme.shadow_color,
            );
        }

        // ── фон панели ───────────────────────────────────────────────────
        let panel = rounded_rect_at(ox, oy, panel_w, panel_h, radius);
        fill(&mut pixmap, &panel, theme.bg);

        // ── подложка-картинка (если тема её задаёт) ──────────────────────
        if let Some(background) = theme.background.as_ref() {
            draw_background(
                &mut pixmap,
                background,
                ox,
                oy,
                panel_w,
                panel_h,
                radius,
                theme.background_opacity,
            );
            // Лёгкая затемняющая прокладка: сцена остаётся видна, но текст
            // читается уверенно даже над свечой.
            fill(
                &mut pixmap,
                &panel,
                (theme.bg.0, theme.bg.1, theme.bg.2, 130),
            );
        }

        // ── рамка: картинкой (9-slice) или вектором ──────────────────────
        if let Some(frame) = theme.frame.as_ref() {
            draw_nine_slice(&mut pixmap, frame, theme.slice, panel_w, panel_h);
        } else {
            if border_width > 0.0 && alpha(theme.border_outer) > 0 {
                stroke(&mut pixmap, &panel, theme.border_outer, border_width);
            }
            if alpha(theme.border_inner) > 0 {
                let inset = border_width + 2.0 * scale;
                if panel_w > inset * 2.0 && panel_h > inset * 2.0 {
                    let inner = rounded_rect_at(
                        ox + inset,
                        oy + inset,
                        panel_w - inset * 2.0,
                        panel_h - inset * 2.0,
                        (radius - 2.0 * scale).max(0.0),
                    );
                    stroke(&mut pixmap, &inner, theme.border_inner, 1.0 * scale);
                }
            }
        }

        // ── акцентная полоса-градиент сверху ─────────────────────────────
        if accent_h > 0.0 {
            let bar_x = ox + pad - 2.0 * scale;
            let bar_y = oy + pad - 2.0 * scale;
            let bar_w = panel_w - (pad - 2.0 * scale) * 2.0;
            let bar = rounded_rect_at(bar_x, bar_y, bar_w, accent_h, accent_h / 2.0);
            if let Some(shader) = LinearGradient::new(
                Point::from_xy(bar_x, 0.0),
                Point::from_xy(bar_x + bar_w, 0.0),
                vec![
                    GradientStop::new(0.0, rgba(theme.accent)),
                    GradientStop::new(1.0, rgba(theme.accent_alt)),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let paint = Paint {
                    shader,
                    anti_alias: true,
                    ..Default::default()
                };
                pixmap.fill_path(&bar, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }

        // ── «шапка»: язык-источник слева; декор, копирование и чип справа ─
        let mut chip_rect = RectF::default();
        let mut copy_rect = RectF::default();
        let badge_r = 5.0 * scale;

        if let Some(source) = view.source.as_deref() {
            let badge = rounded_rect_at(source_rect.x, source_rect.y, source_w, chip_h, badge_r);
            let bg_color = if view.hover_source {
                let base = theme.surface_elevated;
                (base.0, base.1, base.2, base.3.saturating_add(36))
            } else {
                theme.surface_elevated
            };
            fill(&mut pixmap, &badge, bg_color);
            if view.hover_source && alpha(theme.accent) > 0 {
                stroke(
                    &mut pixmap,
                    &badge,
                    (theme.accent.0, theme.accent.1, theme.accent.2, 160),
                    1.0 * scale,
                );
            }
            draw_block(
                &mut pixmap,
                font_system,
                swash_cache,
                source,
                label_size,
                label_size,
                theme.text,
                source_rect.x + 6.0 * scale,
                source_rect.y + (chip_h - label_size) / 2.0 - 1.0 * scale,
                source_w - 12.0 * scale,
                chip_h,
            );
        }

        let mut cursor_right = ox + panel_w - pad;
        if let Some(code) = view.chip.as_deref() {
            chip_rect = RectF {
                x: cursor_right - chip_w,
                y: content_y,
                w: chip_w,
                h: chip_h,
            };
            cursor_right = chip_rect.x;
            let (label_w, _, _) = lay_out(font_system, code, label_size, label_size, chip_w);
            let chip_bg = rounded_rect_at(chip_rect.x, chip_rect.y, chip_w, chip_h, badge_r);
            let (fill_color, fg_color) = if alpha(theme.accent) > 0 {
                (theme.accent, theme.accent_text)
            } else {
                (theme.surface_elevated, theme.text)
            };
            fill(&mut pixmap, &chip_bg, fill_color);
            if view.hover_chip {
                fill(&mut pixmap, &chip_bg, (255, 255, 255, 42));
            }
            draw_block(
                &mut pixmap,
                font_system,
                swash_cache,
                code,
                label_size,
                label_size,
                fg_color,
                chip_rect.x + (chip_w - label_w) / 2.0,
                chip_rect.y + (chip_h - label_size) / 2.0 - 1.0 * scale,
                chip_w,
                chip_h,
            );
        }

        if let Some(copy_label) = view
            .copy
            .as_deref()
            .filter(|label| !label.trim().is_empty())
        {
            let x = if chip_w > 0.0 {
                cursor_right - 6.0 * scale - copy_w
            } else {
                cursor_right - copy_w
            };
            copy_rect = RectF {
                x,
                y: content_y,
                w: copy_w,
                h: chip_h,
            };
            cursor_right = copy_rect.x;
            let (label_w, _, _) = lay_out(font_system, copy_label, label_size, label_size, copy_w);
            let pill = rounded_rect_at(copy_rect.x, copy_rect.y, copy_w, chip_h, badge_r);
            let (bg_color, fg_color) = if view.copied {
                ((34, 197, 94, 52), (34, 197, 94, 255))
            } else if view.hover_copy {
                let base = theme.surface_elevated;
                (
                    (base.0, base.1, base.2, base.3.saturating_add(28)),
                    theme.text,
                )
            } else {
                (theme.surface_elevated, theme.muted)
            };
            fill(&mut pixmap, &pill, bg_color);
            draw_block(
                &mut pixmap,
                font_system,
                swash_cache,
                copy_label,
                label_size,
                label_size,
                fg_color,
                copy_rect.x + (copy_w - label_w) / 2.0,
                copy_rect.y + (chip_h - label_size) / 2.0 - 1.0 * scale,
                copy_w,
                chip_h,
            );
        }

        if decor_w > 0.0 {
            let x = if chip_w > 0.0 || copy_w > 0.0 {
                cursor_right - header_elem_gap - decor_w
            } else {
                ox + panel_w - pad - decor_w
            };
            decor_rect = RectF {
                x,
                y: content_y,
                w: decor_w,
                h: decor_h,
            };
            if let Some(icon) = theme.icon.as_ref() {
                draw_image(&mut pixmap, icon, decor_rect, 1.0);
            } else if let Some(sprite) = theme.sprite.as_ref() {
                draw_sprite(&mut pixmap, sprite, x, content_y, scale);
            }
        }

        // ── цветовой маркер тона (ошибка / загрузка / уведомление) ────────
        if tone_stripe {
            let stripe_color = match view.tone {
                ViewTone::Error => (239, 68, 68, 225),
                ViewTone::Loading => {
                    if alpha(theme.accent) > 0 {
                        theme.accent
                    } else {
                        (96, 205, 255, 220)
                    }
                }
                ViewTone::Notice => (245, 158, 11, 220),
                ViewTone::Normal => (0, 0, 0, 0),
            };
            let stripe = rounded_rect_at(
                ox + pad,
                text_rect.y + 2.0 * scale,
                3.0 * scale,
                (text_rect.h - 4.0 * scale).max(6.0 * scale),
                1.5 * scale,
            );
            fill(&mut pixmap, &stripe, stripe_color);
        }

        // ── текст перевода ───────────────────────────────────────────────
        draw_block_scrolled(
            &mut pixmap,
            font_system,
            swash_cache,
            &view.text,
            font_size,
            line_height,
            theme.text,
            text_rect.x,
            text_rect.y,
            text_rect.w,
            text_rect.h,
            text_scroll,
        );

        // Полоса прокрутки для длинного текста.
        if text_scrollable {
            let track = RectF {
                x: ox + panel_w - pad - 3.0 * scale,
                y: text_rect.y + 2.0 * scale,
                w: 3.0 * scale,
                h: (text_rect.h - 4.0 * scale).max(12.0 * scale),
            };
            let track_path = rounded_rect_at(track.x, track.y, track.w, track.h, 1.5 * scale);
            fill(
                &mut pixmap,
                &track_path,
                (theme.text.0, theme.text.1, theme.text.2, 42),
            );
            let ratio = text_visible_lines as f32 / text_total_lines as f32;
            let thumb_h = (track.h * ratio).max(16.0 * scale).min(track.h);
            let max_offset = (text_total_lines - text_visible_lines) as f32;
            let pos = if max_offset > 0.0 {
                text_scroll as f32 / max_offset
            } else {
                0.0
            };
            let thumb_y = track.y + (track.h - thumb_h) * pos;
            let thumb_path = rounded_rect_at(track.x, thumb_y, track.w, thumb_h, 1.5 * scale);
            let thumb_color = if alpha(theme.accent) > 0 {
                theme.accent
            } else {
                (theme.text.0, theme.text.1, theme.text.2, 160)
            };
            fill(&mut pixmap, &thumb_path, thumb_color);
        }

        // ── подсказка внизу ──────────────────────────────────────────────
        if let (Some(hint), Some(rect)) = (hint, hint_rect) {
            draw_block(
                &mut pixmap,
                font_system,
                swash_cache,
                hint,
                hint_size,
                hint_line_height,
                theme.muted,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
            );
        }

        // ── список языков ────────────────────────────────────────────────
        let mut items = Vec::new();
        if let Some(languages) = menu {
            let menu_y = oy + panel_h + menu_gap;
            if shadow > 0.0 && alpha(theme.shadow_color) > 0 {
                draw_soft_shadow(
                    &mut pixmap,
                    ox,
                    menu_y,
                    total_panel_w,
                    menu_h,
                    radius,
                    shadow,
                    theme.shadow_color,
                );
            }
            let menu_rect = rounded_rect_at(ox, menu_y, total_panel_w, menu_h, radius);
            fill(&mut pixmap, &menu_rect, theme.bg);
            stroke(&mut pixmap, &menu_rect, theme.border_outer, 1.0 * scale);

            let menu_accent = if alpha(theme.accent) > 0 {
                theme.accent
            } else {
                (96, 205, 255, 220)
            };

            for (offset, (_, name)) in languages
                .iter()
                .enumerate()
                .skip(scroll)
                .take(visible_items)
            {
                let row = offset - scroll;
                let item = RectF {
                    x: ox + menu_pad,
                    y: menu_y + menu_pad + row as f32 * menu_item_h,
                    w: total_panel_w - menu_pad * 2.0 - scrollbar_reserve,
                    h: menu_item_h,
                };
                if view.hover == Some(offset) {
                    let highlight = rounded_rect_at(item.x, item.y, item.w, item.h, 5.0 * scale);
                    fill(
                        &mut pixmap,
                        &highlight,
                        (menu_accent.0, menu_accent.1, menu_accent.2, 64),
                    );
                }

                // Текущий язык помечаем точкой и акцентным цветом.
                let is_current = view.mark == Some(offset);
                let (label, color) = if is_current {
                    (format!("• {name}"), menu_accent)
                } else {
                    (name.clone(), theme.text)
                };

                draw_block(
                    &mut pixmap,
                    font_system,
                    swash_cache,
                    &label,
                    font_size - 2.0 * scale,
                    menu_item_h,
                    color,
                    item.x + 8.0 * scale,
                    item.y + 3.0 * scale,
                    item.w - 16.0 * scale,
                    menu_item_h,
                );
                items.push(item);
            }

            // Полоса прокрутки: видно, что список длиннее окна и где мы в нём.
            if total_items > visible_items {
                let track = RectF {
                    x: ox + total_panel_w - 6.0 * scale,
                    y: menu_y + menu_pad,
                    w: 3.0 * scale,
                    h: menu_h - menu_pad * 2.0,
                };
                let track_path = rounded_rect_at(track.x, track.y, track.w, track.h, 1.5 * scale);
                fill(
                    &mut pixmap,
                    &track_path,
                    (theme.text.0, theme.text.1, theme.text.2, 45),
                );

                let ratio = visible_items as f32 / total_items as f32;
                let thumb_h = (track.h * ratio).max(18.0 * scale);
                let max_offset = (total_items - visible_items) as f32;
                let position = if max_offset > 0.0 {
                    scroll as f32 / max_offset
                } else {
                    0.0
                };
                let thumb_y = track.y + (track.h - thumb_h) * position;
                let thumb_path = rounded_rect_at(track.x, thumb_y, track.w, thumb_h, 1.5 * scale);
                fill(&mut pixmap, &thumb_path, menu_accent);
            }
        }

        let layout = Layout {
            width,
            height,
            chip: chip_rect,
            copy: copy_rect,
            source: source_rect,
            decor: decor_rect,
            text: text_rect,
            hint: hint_rect,
            text_total_lines,
            text_visible_lines,
            items,
        };
        (pixmap, layout)
    }

    /// То же, но сразу в виде панели для `wl_shm`.
    pub fn render_panel(&mut self, view: &View, theme: &Theme) -> (Panel, Layout) {
        let (pixmap, layout) = self.render(view, theme);
        let panel = Panel {
            width: pixmap.width(),
            height: pixmap.height(),
            pixels: to_bgra(pixmap.data()),
        };
        (panel, layout)
    }
}

/// Разовая отрисовка — для примеров и тестов (создаёт отрисовщик заново).
pub fn render(view: &View, theme: &Theme) -> (Pixmap, Layout) {
    Renderer::new().render(view, theme)
}

/// Разовая отрисовка сразу в панель — для примеров и тестов.
pub fn render_panel(view: &View, theme: &Theme) -> (Panel, Layout) {
    Renderer::new().render_panel(view, theme)
}

/// Нарисовать картинку, растянув её на область.
///
/// Увеличение — «по клеточкам» (`Nearest`), иначе пиксель-арт превратится
/// в мыло.
fn draw_image(pixmap: &mut Pixmap, src: &Pixmap, area: RectF, opacity: f32) {
    let sx = area.w / src.width().max(1) as f32;
    let sy = area.h / src.height().max(1) as f32;
    let paint = Paint {
        shader: Pattern::new(
            src.as_ref(),
            SpreadMode::Pad,
            FilterQuality::Nearest,
            opacity.clamp(0.0, 1.0),
            Transform::from_translate(area.x, area.y).pre_scale(sx, sy),
        ),
        ..Default::default()
    };
    if let Some(rect) = Rect::from_xywh(area.x, area.y, area.w, area.h) {
        pixmap.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

/// Мягкая многослойная тень под панелью (имитация Windows 11 elevation без blur-шейдеров).
#[allow(clippy::too_many_arguments)]
fn draw_soft_shadow(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    shadow: f32,
    color: Rgba,
) {
    let layers = [
        (1.00f32, 0.35f32, 0.16f32),
        (0.70, 0.28, 0.24),
        (0.42, 0.20, 0.32),
        (0.20, 0.12, 0.42),
    ];
    for (spread_k, y_off_k, alpha_k) in layers {
        let spread = shadow * spread_k;
        let y_off = shadow * y_off_k;
        let a = ((color.3 as f32) * alpha_k).round().clamp(1.0, 255.0) as u8;
        let path = rounded_rect_at(
            x - spread * 0.5,
            y - spread * 0.3 + y_off,
            w + spread,
            h + spread * 0.9,
            radius + spread * 0.35,
        );
        fill(pixmap, &path, (color.0, color.1, color.2, a));
    }
}

/// Подложка панели: картинка растягивается на всю панель и приглушается,
/// чтобы текст поверх неё оставался читаемым.
#[allow(clippy::too_many_arguments)]
fn draw_background(
    pixmap: &mut Pixmap,
    src: &Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    opacity: f32,
) {
    let paint = Paint {
        shader: Pattern::new(
            src.as_ref(),
            SpreadMode::Pad,
            FilterQuality::Nearest,
            opacity.clamp(0.0, 1.0),
            Transform::from_translate(x, y).pre_scale(
                w / src.width().max(1) as f32,
                h / src.height().max(1) as f32,
            ),
        ),
        ..Default::default()
    };
    // Обрезаем по скруглённому контуру панели.
    let clip = rounded_rect_at(x, y, w, h, radius);
    pixmap.fill_path(
        &clip,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

/// Вырезать кусок картинки (для 9-slice).
fn crop_tile(src: &Pixmap, x: u32, y: u32, w: u32, h: u32) -> Option<Pixmap> {
    if w == 0 || h == 0 {
        return None;
    }
    let mut tile = Pixmap::new(w, h)?;
    tile.draw_pixmap(
        -(x as i32),
        -(y as i32),
        src.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    Some(tile)
}

/// Нарисовать рамку 9-slice: углы — как есть, края — тайлами.
///
/// Поэтому рамка тянется на любую панель: углы не искажаются, а край
/// повторяется.
fn draw_nine_slice(dst: &mut Pixmap, src: &Pixmap, slice: u32, w: f32, h: f32) {
    let s = slice.max(1);
    let (sw, sh) = (src.width(), src.height());
    if sw < s * 2 || sh < s * 2 || w < (s * 2) as f32 || h < (s * 2) as f32 {
        return; // панель меньше самой рамки — рисовать нечего
    }

    let paint = PixmapPaint::default();
    let (wi, hi) = (w as i32, h as i32);
    let si = s as i32;

    // Края. Рисуем их первыми в строго своих координатах (верх/низ и лево/право),
    // подрезая последний тайл, чтобы не залезать под полупрозрачные углы.
    let horizontal_edges = [
        (crop_tile(src, s, 0, sw - s * 2, s), 0),
        (crop_tile(src, s, sh - s, sw - s * 2, s), hi - si),
    ];
    for (tile, y) in horizontal_edges {
        let Some(tile) = tile else { continue };
        let step = tile.width().max(1) as i32;
        let mut x = si;
        while x < wi - si {
            let remaining = (wi - si - x) as u32;
            if remaining < tile.width() {
                if let Some(partial) = crop_tile(&tile, 0, 0, remaining, tile.height()) {
                    dst.draw_pixmap(x, y, partial.as_ref(), &paint, Transform::identity(), None);
                }
                break;
            }
            dst.draw_pixmap(x, y, tile.as_ref(), &paint, Transform::identity(), None);
            x += step;
        }
    }

    let vertical_edges = [
        (crop_tile(src, 0, s, s, sh - s * 2), 0),
        (crop_tile(src, sw - s, s, s, sh - s * 2), wi - si),
    ];
    for (tile, x) in vertical_edges {
        let Some(tile) = tile else { continue };
        let step = tile.height().max(1) as i32;
        let mut y = si;
        while y < hi - si {
            let remaining = (hi - si - y) as u32;
            if remaining < tile.height() {
                if let Some(partial) = crop_tile(&tile, 0, 0, tile.width(), remaining) {
                    dst.draw_pixmap(x, y, partial.as_ref(), &paint, Transform::identity(), None);
                }
                break;
            }
            dst.draw_pixmap(x, y, tile.as_ref(), &paint, Transform::identity(), None);
            y += step;
        }
    }

    // Углы — последними.
    let corners = [
        (crop_tile(src, 0, 0, s, s), 0, 0),
        (crop_tile(src, sw - s, 0, s, s), wi - si, 0),
        (crop_tile(src, 0, sh - s, s, s), 0, hi - si),
        (crop_tile(src, sw - s, sh - s, s, s), wi - si, hi - si),
    ];
    for (tile, x, y) in corners.into_iter() {
        if let Some(tile) = tile {
            dst.draw_pixmap(x, y, tile.as_ref(), &paint, Transform::identity(), None);
        }
    }
}

/// Пиксель-арт-спрайт: каждый символ — квадратик `(sprite.scale * scale)`.
fn draw_sprite(pixmap: &mut Pixmap, sprite: &Sprite, x: f32, y: f32, scale: f32) {
    let pixel = sprite.scale * scale;
    for (row_index, row) in sprite.rows.iter().enumerate() {
        for (col_index, ch) in row.chars().enumerate() {
            let Some((r, g, b, a)) = sprite.color(ch) else {
                continue;
            };
            let mut paint = Paint::default();
            paint.set_color_rgba8(r, g, b, a);
            paint.anti_alias = false;
            let rect = Rect::from_xywh(
                x + col_index as f32 * pixel,
                y + row_index as f32 * pixel,
                pixel,
                pixel,
            );
            if let Some(rect) = rect {
                pixmap.fill_rect(rect, &paint, Transform::identity(), None);
            }
        }
    }
}

fn fill(pixmap: &mut Pixmap, path: &Path, color: Rgba) {
    let mut paint = Paint::default();
    paint.set_color(rgba(color));
    paint.anti_alias = true;
    pixmap.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
}

fn stroke(pixmap: &mut Pixmap, path: &Path, color: Rgba, width: f32) {
    let mut paint = Paint::default();
    paint.set_color(rgba(color));
    paint.anti_alias = true;
    let stroke = Stroke {
        width,
        ..Default::default()
    };
    pixmap.stroke_path(path, &paint, &stroke, Transform::identity(), None);
}

/// Скруглённый прямоугольник с заданной позицией.
fn rounded_rect_at(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Path {
    let r = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    let (x1, y1) = (x + width, y + height);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x1 - r, y);
    pb.quad_to(x1, y, x1, y + r);
    pb.line_to(x1, y1 - r);
    pb.quad_to(x1, y1, x1 - r, y1);
    pb.line_to(x + r, y1);
    pb.quad_to(x, y1, x, y1 - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    pb.finish()
        .expect("скруглённый прямоугольник всегда валиден")
}

fn rgba((r, g, b, a): Rgba) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(r, g, b, a)
}

fn alpha((_, _, _, a): Rgba) -> u8 {
    a
}

/// RGBA (как у tiny_skia) → BGRA (как ждёт wl_shm Argb8888).
fn to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        out.push(px[2]); // B
        out.push(px[1]); // G
        out.push(px[0]); // R
        out.push(px[3]); // A
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> View {
        View::new("Привет")
    }

    #[test]
    fn short_text_fits_one_line() {
        let theme = Theme::plain();
        let (panel, _) = render_panel(&sample(), &theme);
        let expected = (theme.line_height + theme.padding * 2.0).ceil() as u32;
        assert_eq!(panel.height, expected);
    }

    #[test]
    fn long_text_wraps_and_grows() {
        let theme = Theme::anime();
        let (short, _) = render_panel(&View::new("Привет").with_chip("ru"), &theme);
        let (long, _) = render_panel(
            &View::new(
                "Это довольно длинный текст, который обязан перенестись на несколько строк, \
                 иначе облачко вылезет за края и станет некрасивым.",
            )
            .with_chip("ru"),
            &theme,
        );
        assert!(long.height > short.height, "длинный текст должен быть выше");
    }

    #[test]
    fn source_badge_does_not_wrap_text_away() {
        let theme = Theme::anime();
        let (with_source, layout) = render_panel(
            &View::new("Hallo").with_source("de").with_chip("ru"),
            &theme,
        );
        assert!(with_source.width > 0);
        assert!(layout.chip.w > 0.0, "чип должен быть на месте");
    }

    #[test]
    fn short_words_fit_header_text_and_both_hint_lines_without_overlap() {
        for theme in [Theme::anime(), Theme::plain()] {
            for word in ["т", "бежит", "OK", "日本語", "🙂"] {
                let mut view = View::new(word).with_source("en").with_chip("ru");
                view.hint = Some("Alt+Z — язык\nAlt+Q — закрыть".into());
                let (panel, layout) = render_panel(&view, &theme);
                let hint = layout.hint.expect("подсказка измерена");
                let right_header = if layout.decor.w > 0.0 {
                    layout.decor
                } else {
                    layout.chip
                };
                assert!(layout.source.x + layout.source.w + 8.0 <= right_header.x + 0.1);
                assert!(layout.text.y >= layout.source.y + layout.source.h);
                assert!(hint.y >= layout.text.y + layout.text.h + HINT_GAP);
                assert!(hint.x + hint.w <= panel.width as f32 - theme.padding + 0.1);
                assert!(hint.y + hint.h <= panel.height as f32 - theme.padding + 0.1);
                assert!(
                    panel.width < 250,
                    "слово не должно создавать широкую плашку"
                );
                assert_eq!(hint.h, ((theme.font_size - 4.0).max(8.0) + 3.0) * 2.0);
            }
        }
    }

    #[test]
    fn long_hotkeys_wrap_inside_narrow_theme_without_clipping() {
        let mut theme = Theme::anime();
        theme.max_text_width = 120.0;
        let mut view = View::new("т").with_source("en").with_chip("ru");
        view.hint =
            Some("Super+Ctrl+Alt+Shift+F12 — язык\nSuper+Ctrl+Alt+Shift+F11 — закрыть".into());
        let (panel, layout) = render_panel(&view, &theme);
        let hint = layout.hint.unwrap();
        assert!(hint.h > 30.0, "высота растёт вместе с числом переносов");
        assert!(panel.width as f32 <= theme.max_text_width + theme.padding * 2.0 + 1.0);
        assert!(hint.y + hint.h <= panel.height as f32 - theme.padding + 0.1);
    }

    #[test]
    fn hint_height_follows_font_size_and_does_not_touch_menu() {
        let mut theme = Theme::plain();
        theme.font_size = 24.0;
        theme.line_height = 32.0;
        let mut view = View::new("OK")
            .with_source("en")
            .with_chip("ru")
            .with_menu(vec![("ru".into(), "Русский".into())]);
        view.hint = Some("Alt+Z — язык\nAlt+Q — закрыть".into());
        let (_, layout) = render_panel(&view, &theme);
        let hint = layout.hint.unwrap();
        assert_eq!(hint.h, 46.0);
        assert!(layout.items[0].y >= hint.y + hint.h + theme.padding + MENU_GAP);
    }

    #[test]
    fn empty_hint_does_not_reserve_a_footer() {
        let mut view = View::new("OK").with_chip("ru");
        let (without, _) = render_panel(&view, &Theme::plain());
        view.hint = Some("   ".into());
        let (empty, layout) = render_panel(&view, &Theme::plain());
        assert_eq!((without.width, without.height), (empty.width, empty.height));
        assert!(layout.hint.is_none());
    }

    #[test]
    fn pixels_match_dimensions_and_format() {
        let (panel, layout) = render_panel(&sample(), &Theme::default());
        assert_eq!(panel.pixels.len() as u32, panel.width * panel.height * 4);
        assert_eq!((panel.width, panel.height), (layout.width, layout.height));
    }

    #[test]
    fn menu_extends_surface_and_has_hit_boxes() {
        let theme = Theme::anime();
        let (closed, closed_layout) = render_panel(&View::new("Привет").with_chip("ru"), &theme);

        let open_view = View::new("Привет").with_chip("ru").with_menu(vec![
            ("ru".into(), "Русский".into()),
            ("en".into(), "English".into()),
            ("ja".into(), "日本語".into()),
        ]);
        let (open, open_layout) = render_panel(&open_view, &theme);

        assert!(
            open.height > closed.height,
            "список должен увеличить высоту"
        );
        assert_eq!(open_layout.items.len(), 3);
        assert_eq!(closed_layout.items.len(), 0);

        // Попадание: центр первого пункта должен попадать в него.
        let first = open_layout.items[0];
        assert!(first.contains(
            (first.x + first.w / 2.0) as f64,
            (first.y + first.h / 2.0) as f64
        ));
    }

    #[test]
    fn chip_hit_box_is_inside_surface() {
        let (_, layout) = render_panel(&View::new("Привет").with_chip("ru"), &Theme::anime());
        assert!(layout.chip.x > 0.0 && layout.chip.y > 0.0);
        assert!(layout.chip.x + layout.chip.w <= layout.width as f32);
        assert!(
            layout
                .chip
                .contains((layout.chip.x + 1.0) as f64, (layout.chip.y + 1.0) as f64)
        );
    }

    #[test]
    fn builtin_lookup_falls_back_to_anime() {
        assert!(Theme::builtin("plain").sprite.is_none());
        assert!(Theme::builtin("нет-такой").sprite.is_some());
    }

    #[test]
    fn nine_slice_draws_all_four_edges() {
        let mut frame = Pixmap::new(12, 12).unwrap();
        // Верх — красный, низ — зелёный, лево — синий, право — жёлтый.
        let mut paint = Paint::default();
        paint.set_color_rgba8(255, 0, 0, 255);
        frame.fill_rect(
            Rect::from_xywh(4.0, 0.0, 4.0, 4.0).unwrap(),
            &paint,
            Transform::identity(),
            None,
        );
        paint.set_color_rgba8(0, 255, 0, 255);
        frame.fill_rect(
            Rect::from_xywh(4.0, 8.0, 4.0, 4.0).unwrap(),
            &paint,
            Transform::identity(),
            None,
        );
        paint.set_color_rgba8(0, 0, 255, 255);
        frame.fill_rect(
            Rect::from_xywh(0.0, 4.0, 4.0, 4.0).unwrap(),
            &paint,
            Transform::identity(),
            None,
        );
        paint.set_color_rgba8(255, 255, 0, 255);
        frame.fill_rect(
            Rect::from_xywh(8.0, 4.0, 4.0, 4.0).unwrap(),
            &paint,
            Transform::identity(),
            None,
        );

        let mut dst = Pixmap::new(30, 24).unwrap();
        draw_nine_slice(&mut dst, &frame, 4, 30.0, 24.0);

        let pixel = |x: u32, y: u32| {
            let p = dst.pixel(x, y).unwrap();
            (p.red(), p.green(), p.blue(), p.alpha())
        };
        assert_eq!(pixel(15, 1), (255, 0, 0, 255), "верхняя грань");
        assert_eq!(pixel(15, 22), (0, 255, 0, 255), "нижняя грань");
        assert_eq!(pixel(1, 12), (0, 0, 255, 255), "левая грань");
        assert_eq!(pixel(28, 12), (255, 255, 0, 255), "правая грань");
    }

    #[test]
    fn max_height_caps_long_text_panel() {
        let theme = Theme::plain();
        let long = "Длинное предложение для проверки переноса. ".repeat(60);
        let mut view = View::new(long).with_chip("ru");
        view.max_height = Some(220.0);
        let (panel, _) = render_panel(&view, &theme);
        assert!(
            panel.height <= 220,
            "высота не должна выходить за лимит: {}",
            panel.height
        );
    }

    #[test]
    fn fluent_themes_render_copy_button_and_scale_with_dpi() {
        for theme in [Theme::fluent_dark(), Theme::fluent_light()] {
            let mut v1 = View::new("Hello world")
                .with_source("mozhi · en")
                .with_chip("ru");
            v1.copy = Some("Копировать".into());
            let (p1, l1) = render_panel(&v1, &theme);

            let mut v2 = View::new("Hello world")
                .with_source("mozhi · en")
                .with_chip("ru");
            v2.copy = Some("Копировать".into());
            v2.scale = 1.5;
            let (p2, l2) = render_panel(&v2, &theme);

            assert!(p2.width > p1.width && p2.height > p1.height);
            assert!(l1.copy.w > 0.0 && l1.copy.h > 0.0);
            assert!(l1.source.x + l1.source.w <= l1.copy.x + 0.1);
            assert!(l1.copy.x + l1.copy.w <= l1.chip.x + 0.1);
            assert!(l2.copy.x + l2.copy.w <= l2.chip.x + 0.1);
        }
    }

    #[test]
    fn long_text_reports_scroll_lines_and_renders_scrolled_offset() {
        let theme = Theme::fluent_dark();
        let long = "Первая строка для проверки прокрутки длинного перевода.\n".repeat(25);
        let mut view = View::new(long).with_chip("ru");
        view.max_height = Some(220.0);
        let (top, layout) = render_panel(&view, &theme);
        assert!(layout.text_total_lines > layout.text_visible_lines);

        view.text_scroll = 5;
        let (scrolled, _) = render_panel(&view, &theme);
        assert_eq!((top.width, top.height), (scrolled.width, scrolled.height));
        assert_ne!(top.pixels, scrolled.pixels);
    }
}
