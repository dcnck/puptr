//! Генератор пиксель-арта для темы облачка.
//!
//! ```bash
//! cargo run -p puptr-popup --example make_theme -- ~/.config/puptranslate/themes/scribe
//! ```
//!
//! Рисует три картинки (всё кодом, поэтому лицензионных вопросов нет):
//!
//! * `frame.png` — рамка 9-slice: багет из тёмного дерева с заклёпками;
//! * `background.png` — библиотека: стеллаж с книгами, свеча, стол, за
//!   которым средневековый учёный что-то переводит;
//! * `icon.png` — раскрытая книга с пером (значок темы).

use std::path::{Path, PathBuf};

use tiny_skia::{Color, Pixmap, Rect, Transform};

type Rgba = (u8, u8, u8, u8);

// ── палитра «пергамент и дерево» ────────────────────────────────────
const WALL_TOP: Rgba = (34, 24, 16, 255);
const WALL_BOTTOM: Rgba = (52, 36, 24, 255);
const WOOD_DARK: Rgba = (58, 38, 22, 255);
const WOOD: Rgba = (92, 62, 36, 255);
const WOOD_LIGHT: Rgba = (124, 88, 52, 255);
const SHELF_BACK: Rgba = (40, 28, 18, 255);
const PARCHMENT: Rgba = (232, 216, 176, 255);
const PARCHMENT_DIM: Rgba = (196, 176, 132, 255);
const INK: Rgba = (58, 44, 30, 255);
const ROBE: Rgba = (58, 74, 106, 255);
const ROBE_DARK: Rgba = (40, 52, 78, 255);
const SKIN: Rgba = (217, 185, 138, 255);
const FLAME: Rgba = (255, 210, 122, 255);
const FLAME_CORE: Rgba = (255, 244, 200, 255);
const GOLD: Rgba = (198, 152, 74, 255);
const GOLD_DARK: Rgba = (140, 104, 48, 255);

/// Цвета корешков книг.
const BOOKS: [Rgba; 6] = [
    (122, 59, 46, 255),
    (74, 92, 58, 255),
    (63, 74, 107, 255),
    (138, 106, 47, 255),
    (107, 58, 90, 255),
    (86, 62, 44, 255),
];

/// Простой детерминированный генератор — чтобы картинка была одинаковой.
struct Rand(u32);

impl Rand {
    fn next(&mut self) -> u32 {
        // xorshift32
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    fn range(&mut self, low: u32, high: u32) -> u32 {
        low + self.next() % (high - low).max(1)
    }
}

fn color((r, g, b, a): Rgba) -> Color {
    Color::from_rgba8(r, g, b, a)
}

/// Крошечный «пиксельный холст»: рисуем прямоугольниками по пикселю.
struct Canvas {
    pixmap: Pixmap,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        Self {
            pixmap: Pixmap::new(width, height).expect("нулевой холст"),
        }
    }

    fn width(&self) -> i32 {
        self.pixmap.width() as i32
    }

    fn height(&self) -> i32 {
        self.pixmap.height() as i32
    }

    fn px(&mut self, x: i32, y: i32, c: Rgba) {
        if x < 0 || y < 0 || x >= self.width() || y >= self.height() || c.3 == 0 {
            return;
        }
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(color(c));
        paint.anti_alias = false;
        if let Some(rect) = Rect::from_xywh(x as f32, y as f32, 1.0, 1.0) {
            self.pixmap
                .fill_rect(rect, &paint, Transform::identity(), None);
        }
    }

    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgba) {
        for dy in 0..h {
            for dx in 0..w {
                self.px(x + dx, y + dy, c);
            }
        }
    }

    /// Прямоугольник с обводкой.
    fn boxed(&mut self, x: i32, y: i32, w: i32, h: i32, fill: Rgba, border: Rgba) {
        self.rect(x, y, w, h, fill);
        self.rect(x, y, w, 1, border);
        self.rect(x, y + h - 1, w, 1, border);
        self.rect(x, y, 1, h, border);
        self.rect(x + w - 1, y, 1, h, border);
    }

    /// Стереть прямоугольник в прозрачность.
    ///
    /// Обычная отрисовка «накладывает» цвет, поэтому полностью прозрачным
    /// (`alpha = 0`) ничего не стереть — нужен режим замены `Source`.
    fn clear(&mut self, x: i32, y: i32, w: i32, h: i32) {
        let mut paint = tiny_skia::Paint::default();
        paint.set_color(Color::TRANSPARENT);
        paint.blend_mode = tiny_skia::BlendMode::Source;
        if let Some(rect) = Rect::from_xywh(x as f32, y as f32, w as f32, h as f32) {
            self.pixmap
                .fill_rect(rect, &paint, Transform::identity(), None);
        }
    }

    /// Вертикальная линия (для стеблей пера и т.п.).
    fn vline(&mut self, x: i32, y: i32, h: i32, c: Rgba) {
        self.rect(x, y, 1, h, c);
    }

    /// Мягкое свечение (радиальный градиент), а не резкий круг.
    fn glow(&mut self, cx: f32, cy: f32, radius: f32, from: Rgba) {
        use tiny_skia::{GradientStop, PathBuilder, RadialGradient, SpreadMode};

        let path = PathBuilder::from_circle(cx, cy, radius).expect("круг свечения");
        let shader = RadialGradient::new(
            tiny_skia::Point::from_xy(cx, cy),
            0.0,
            tiny_skia::Point::from_xy(cx, cy),
            radius,
            vec![
                GradientStop::new(0.0, color(from)),
                GradientStop::new(1.0, color((from.0, from.1, from.2, 0))),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        );
        let Some(shader) = shader else { return };
        let paint = tiny_skia::Paint {
            shader,
            ..Default::default()
        };
        self.pixmap.fill_path(
            &path,
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    /// Увеличить без сглаживания — для предпросмотра.
    fn scaled(&self, factor: u32) -> Pixmap {
        use tiny_skia::{FilterQuality, Paint, Pattern, SpreadMode};

        let (width, height) = (self.pixmap.width() * factor, self.pixmap.height() * factor);
        let mut out = Pixmap::new(width, height).expect("нулевое увеличение");

        // Пиксель-арт увеличиваем «по клеточкам» — без размытия.
        let paint = Paint {
            shader: Pattern::new(
                self.pixmap.as_ref(),
                SpreadMode::Pad,
                FilterQuality::Nearest,
                1.0,
                Transform::from_scale(factor as f32, factor as f32),
            ),
            ..Default::default()
        };
        let area = Rect::from_xywh(0.0, 0.0, width as f32, height as f32).expect("область превью");
        out.fill_rect(area, &paint, Transform::identity(), None);
        out
    }
}

/// Рамка 9-slice: 24×24, срез по 8 пикселей с каждой стороны.
fn make_frame() -> Canvas {
    const SIZE: i32 = 24;
    const SLICE: i32 = 8;
    let mut c = Canvas::new(SIZE as u32, SIZE as u32);

    // Внешний тёмный кант
    c.rect(0, 0, SIZE, SIZE, WOOD_DARK);
    // Багет из дерева
    c.rect(1, 1, SIZE - 2, SIZE - 2, WOOD);
    // Светлая фаска сверху и слева
    c.rect(1, 1, SIZE - 2, 1, WOOD_LIGHT);
    c.rect(1, 1, 1, SIZE - 2, WOOD_LIGHT);
    // Тёмная фаска снизу и справа
    c.rect(1, SIZE - 2, SIZE - 2, 1, WOOD_DARK);
    c.rect(SIZE - 2, 1, 1, SIZE - 2, WOOD_DARK);
    // Внутренняя золотая жилка
    c.rect(2, 2, SIZE - 4, 1, GOLD_DARK);
    c.rect(2, 2, 1, SIZE - 4, GOLD_DARK);
    c.rect(2, SIZE - 3, SIZE - 4, 1, GOLD_DARK);
    c.rect(SIZE - 3, 2, 1, SIZE - 4, GOLD_DARK);
    // Центр прозрачный — там будет текст и подложка темы.
    c.clear(SLICE, SLICE, SIZE - SLICE * 2, SIZE - SLICE * 2);

    // Заклёпки по углам: рамка будет растягиваться, а углы — нет,
    // поэтому именно в углах декор смотрится уместно.
    for (cx, cy) in [(3, 3), (SIZE - 6, 3), (3, SIZE - 6), (SIZE - 6, SIZE - 6)] {
        c.rect(cx, cy, 3, 3, GOLD);
        c.px(cx + 1, cy + 1, GOLD_DARK);
    }

    c
}

/// Библиотека: стеллаж, свеча, стол и учёный за переводом.
fn make_background() -> Canvas {
    const W: i32 = 160;
    const H: i32 = 64;
    let mut c = Canvas::new(W as u32, H as u32);
    let mut rnd = Rand(0x5eed_1234);

    // Стена: мягкий градиент сверху вниз
    for y in 0..H {
        let t = y as f32 / H as f32;
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
        let wall = (
            mix(WALL_TOP.0, WALL_BOTTOM.0),
            mix(WALL_TOP.1, WALL_BOTTOM.1),
            mix(WALL_TOP.2, WALL_BOTTOM.2),
            255,
        );
        c.rect(0, y, W, 1, wall);
    }
    // Пол
    c.rect(0, 52, W, H - 52, (26, 18, 12, 255));
    c.rect(0, 52, W, 1, WOOD_DARK);

    // ── стеллаж с книгами (слева) ───────────────────────────────────
    const SHELF_X: i32 = 4;
    const SHELF_W: i32 = 62;
    c.rect(SHELF_X, 4, SHELF_W, 46, SHELF_BACK);
    c.rect(SHELF_X, 4, SHELF_W, 1, WOOD_LIGHT);
    c.rect(SHELF_X, 4, 1, 46, WOOD_LIGHT);
    c.rect(SHELF_X + SHELF_W - 1, 4, 1, 46, WOOD_DARK);

    let mut shelf_y = 6;
    while shelf_y < 46 {
        c.rect(SHELF_X, shelf_y + 12, SHELF_W, 2, WOOD); // полка
        c.rect(SHELF_X + 1, shelf_y, SHELF_W - 2, 12, SHELF_BACK);

        // Книги: корешки разной ширины и цвета
        let mut x = SHELF_X + 2;
        while x < SHELF_X + SHELF_W - 3 {
            let spine_w = rnd.range(2, 5) as i32;
            let book_h = rnd.range(8, 12) as i32;
            let book = BOOKS[rnd.range(0, BOOKS.len() as u32) as usize];
            let y = shelf_y + 12 - book_h;
            c.rect(x, y, spine_w, book_h, book);
            // блик на корешке
            c.rect(
                x,
                y,
                1,
                book_h,
                (
                    (book.0 as u16 + 40).min(255) as u8,
                    (book.1 as u16 + 40).min(255) as u8,
                    (book.2 as u16 + 40).min(255) as u8,
                    book.3,
                ),
            );
            x += spine_w + 1;
        }
        shelf_y += 14;
    }

    // ── стол ────────────────────────────────────────────────────────
    c.rect(70, 46, 74, 3, WOOD);
    c.rect(70, 46, 74, 1, WOOD_LIGHT);
    c.rect(74, 49, 3, 12, WOOD_DARK);
    c.rect(137, 49, 3, 12, WOOD_DARK);

    // ── учёный за переводом ─────────────────────────────────────────
    // Сидит вполоборота, в капюшоне, склонился над раскрытой книгой.
    c.rect(96, 26, 14, 20, ROBE_DARK); // мантия
    c.rect(98, 24, 10, 4, ROBE); // плечи
    c.rect(99, 14, 8, 10, ROBE_DARK); // капюшон
    c.rect(101, 17, 5, 5, SKIN); // лицо в тени капюшона
    c.px(102, 19, INK);
    c.px(104, 19, INK); // глаза
    c.rect(99, 22, 8, 1, ROBE); // козырёк капюшона

    // Руки к книге
    c.rect(92, 38, 6, 3, ROBE);
    c.rect(108, 38, 6, 3, ROBE);

    // Раскрытая книга на столе
    c.rect(86, 41, 28, 6, PARCHMENT);
    c.rect(86, 41, 28, 1, (255, 248, 226, 255));
    c.vline(99, 41, 6, PARCHMENT_DIM); // сгиб
    for i in 0..4 {
        c.rect(89 + i * 2, 43, 1, 1, INK);
        c.rect(103 + i * 2, 43, 1, 1, INK);
    }
    c.rect(86, 47, 1, 2, WOOD_DARK);
    c.rect(113, 47, 1, 2, WOOD_DARK);

    // Перо в руке
    c.rect(92, 30, 1, 9, PARCHMENT_DIM);
    c.px(93, 29, PARCHMENT);
    c.px(92, 28, PARCHMENT);

    // ── свеча справа ────────────────────────────────────────────────
    c.glow(148.0, 25.0, 14.0, (255, 200, 120, 150));
    c.rect(146, 30, 4, 16, PARCHMENT);
    c.rect(146, 30, 1, 16, (255, 248, 226, 255));
    c.rect(145, 46, 6, 2, (120, 92, 56, 255)); // подсвечник
    // пламя
    c.rect(147, 24, 2, 6, FLAME);
    c.rect(147, 22, 2, 3, FLAME);
    c.rect(147, 26, 2, 3, FLAME_CORE);

    // Пара книг стопкой на столе
    c.rect(120, 42, 12, 2, BOOKS[0]);
    c.rect(121, 44, 11, 2, BOOKS[2]);

    c
}

/// Значок темы: раскрытая книга с пером.
fn make_icon() -> Canvas {
    const S: i32 = 24;
    let mut c = Canvas::new(S as u32, S as u32);

    // Книга: две страницы с тёмной обложкой
    c.boxed(2, 8, 20, 12, PARCHMENT, INK);
    c.rect(11, 8, 2, 12, INK); // сгиб
    c.rect(3, 9, 8, 1, (255, 250, 232, 255));
    c.rect(13, 9, 8, 1, (255, 250, 232, 255));
    // Строчки текста
    for row in 0..3 {
        c.rect(4, 12 + row * 2, 6, 1, PARCHMENT_DIM);
        c.rect(14, 12 + row * 2, 6, 1, PARCHMENT_DIM);
    }

    // Перо: стебель по диагонали и цельный плюмаж у верхушки.
    for i in 0..5 {
        c.px(15 + i, 9 - i, GOLD_DARK);
    }
    c.px(17, 5, GOLD_DARK);
    c.rect(17, 1, 2, 1, GOLD);
    c.rect(16, 2, 3, 2, GOLD);
    c.rect(17, 4, 2, 1, GOLD);

    c
}

fn save(canvas: &Canvas, path: &Path) {
    let png = canvas
        .pixmap
        .encode_png()
        .expect("не удалось закодировать PNG");
    std::fs::write(path, png).expect("не удалось записать файл");
    println!("  {}", path.display());
}

fn save_preview(canvas: &Canvas, path: &Path, factor: u32) {
    let scaled = canvas.scaled(factor);
    let png = scaled.encode_png().expect("не удалось закодировать превью");
    std::fs::write(path, png).expect("не удалось записать превью");
    println!("  превью: {}", path.display());
}

fn main() {
    let dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/opencode/theme-scribe"));
    std::fs::create_dir_all(&dir).expect("не удалось создать каталог темы");

    println!("Тема → {}", dir.display());

    let frame = make_frame();
    let background = make_background();
    let icon = make_icon();

    save(&frame, &dir.join("frame.png"));
    save(&background, &dir.join("background.png"));
    save(&icon, &dir.join("icon.png"));

    // Превью — чтобы посмотреть глазами.
    let preview = PathBuf::from("/tmp/opencode");
    save_preview(&frame, &preview.join("theme_frame@6x.png"), 6);
    save_preview(&background, &preview.join("theme_background@3x.png"), 3);
    save_preview(&icon, &preview.join("theme_icon@6x.png"), 6);
}
