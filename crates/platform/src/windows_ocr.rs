//! Офлайн-распознавание текста с экрана и изображений из буфера на Windows 11.
//!
//! Использует встроенный в Windows 11 движок `Windows.Media.Ocr` (WinRT):
//! 0 МБ к размеру бинарника, 100% локальная работа без отправки картинок в сеть.
//! Захват области экрана выполняется через «замороженный» снимок всего
//! виртуального рабочего стола (включая несколько мониторов) с плавным
//! двойным буфером без мерцания.

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::Once;

use anyhow::{Context, Result, bail};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC,
    CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, EndPaint, GetDC, GetDIBits,
    GetObjectW, GetStockObject, HBITMAP, HDC, HOLLOW_BRUSH, InvalidateRect, PAINTSTRUCT, PS_SOLID,
    Rectangle, ReleaseDC, RoundRect, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
    UpdateWindow,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Ole::CF_BITMAP;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, VK_ESCAPE, VK_F4,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, IDC_CROSS,
    LoadCursorW, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, ShowWindow, TranslateMessage, WM_CAPTURECHANGED,
    WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NULL,
    WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WM_SYSKEYDOWN, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

/// Захваченное изображение в формате top-down 32-bit BGRA (4 байта на пиксель).
#[derive(Clone, Debug)]
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    /// Координаты на экране (физические px), рядом с которыми удобно показать облачко.
    pub anchor_x: i32,
    pub anchor_y: i32,
}

/// Языковой пакет OCR, установленный в системе Windows 11.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcrLangInfo {
    pub tag: String,
    pub display_name: String,
}

/// Результат распознавания текста с изображения.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcrOutput {
    pub text: String,
    /// Тег языка Windows OCR, который дал лучший результат (например, `"en-US"`, `"ru"`).
    pub lang_tag: String,
}

fn encode_utf16_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn ensure_winrt_init() {
    // SAFETY: RoInitialize безопасна для повторного вызова; ошибка RPC_E_CHANGED_MODE
    // означает, что поток уже инициализирован как STA, что тоже подходит для WinRT.
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
}

/// Список языков распознавания OCR, установленных в Windows 11.
pub fn available_ocr_languages() -> Vec<OcrLangInfo> {
    ensure_winrt_init();
    let Ok(list) = OcrEngine::AvailableRecognizerLanguages() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let count = list.Size().unwrap_or(0);
    for i in 0..count {
        if let Ok(lang) = list.GetAt(i) {
            let tag = lang
                .LanguageTag()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            let display_name = lang
                .DisplayName()
                .map(|s| s.to_string_lossy())
                .unwrap_or_else(|_| tag.clone());
            if !tag.is_empty() {
                out.push(OcrLangInfo { tag, display_name });
            }
        }
    }
    out
}

/// Распознать текст на изображении средствами встроенного офлайн OCR Windows 11.
///
/// Пробует установленные в системе языки (с приоритетом по `preferred_lang_codes`)
/// и выбирает наиболее связный результат, чтобы английский скриншот на русской Windows
/// не превращался в кириллическую абракадабру.
pub fn ocr_image(img: &CapturedImage, preferred_lang_codes: &[String]) -> Result<OcrOutput> {
    if img.width == 0 || img.height == 0 || img.bgra.len() != (img.width * img.height * 4) as usize
    {
        bail!("пустое или повреждённое изображение для OCR");
    }

    ensure_winrt_init();

    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(4096).max(512);
    let (w, h, pixels) = prepare_ocr_pixels(img.width, img.height, &img.bgra, max_dim);
    let bitmap = create_software_bitmap(w, h, &pixels)?;

    let available = OcrEngine::AvailableRecognizerLanguages()
        .context("не удалось получить список языков Windows OCR")?;
    let count = available.Size().unwrap_or(0);
    if count == 0 {
        bail!(
            "в Windows не установлены языковые пакеты OCR (Параметры → Время и язык → Язык и регион)"
        );
    }

    let mut installed: Vec<(Language, String)> = Vec::with_capacity(count as usize);
    for i in 0..count {
        if let Ok(lang) = available.GetAt(i)
            && let Ok(tag) = lang.LanguageTag()
        {
            installed.push((lang, tag.to_string_lossy()));
        }
    }

    let ordered = order_ocr_candidates(installed, preferred_lang_codes);
    let mut best: Option<(f64, String, String)> = None;

    for (lang, tag) in ordered.into_iter().take(5) {
        let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) else {
            continue;
        };
        let Ok(op) = engine.RecognizeAsync(&bitmap) else {
            continue;
        };
        let Ok(result) = op.get() else {
            continue;
        };
        let text = extract_clean_text(&result, &tag);
        if text.is_empty() {
            continue;
        }
        let score = score_ocr_candidate(&text, &tag);
        if best
            .as_ref()
            .is_none_or(|(best_score, _, _)| score > *best_score)
        {
            best = Some((score, text, tag));
        }
    }

    if let Some((_, text, lang_tag)) = best {
        Ok(OcrOutput { text, lang_tag })
    } else {
        Ok(OcrOutput {
            text: String::new(),
            lang_tag: String::new(),
        })
    }
}

fn create_software_bitmap(width: u32, height: u32, bgra: &[u8]) -> Result<SoftwareBitmap> {
    let writer = DataWriter::new().context("DataWriter::new")?;
    writer.WriteBytes(bgra).context("DataWriter::WriteBytes")?;
    let buffer = writer.DetachBuffer().context("DataWriter::DetachBuffer")?;
    SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        width as i32,
        height as i32,
        BitmapAlphaMode::Premultiplied,
    )
    .context("SoftwareBitmap::CreateCopyWithAlphaFromBuffer")
}

/// Упорядочить установленные языки Windows OCR: сначала те, что включены в `puptr`
/// (плюс английский как самый частый в интерфейсах), затем остальные.
fn order_ocr_candidates(
    installed: Vec<(Language, String)>,
    preferred_codes: &[String],
) -> Vec<(Language, String)> {
    let mut prio = Vec::new();
    let mut rest = Vec::new();
    for item in installed {
        let primary = primary_subtag(&item.1);
        let is_pref = preferred_codes
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&primary))
            || primary == "en";
        if is_pref {
            prio.push(item);
        } else {
            rest.push(item);
        }
    }
    prio.extend(rest);
    prio
}

fn primary_subtag(tag: &str) -> String {
    tag.split(['-', '_'])
        .next()
        .unwrap_or(tag)
        .to_ascii_lowercase()
}

fn is_cjk_tag(tag: &str) -> bool {
    matches!(primary_subtag(tag).as_str(), "zh" | "ja" | "ko")
}

fn is_cjk_char(c: char) -> bool {
    let u = c as u32;
    (0x4E00..=0x9FFF).contains(&u)
        || (0x3400..=0x4DBF).contains(&u)
        || (0x3040..=0x30FF).contains(&u)
        || (0xAC00..=0xD7AF).contains(&u)
}

fn extract_clean_text(result: &windows::Media::Ocr::OcrResult, tag: &str) -> String {
    let cjk = is_cjk_tag(tag);
    let Ok(lines) = result.Lines() else {
        return result
            .Text()
            .map(|s| s.to_string_lossy().trim().to_string())
            .unwrap_or_default();
    };
    let mut out_lines = Vec::new();
    let count = lines.Size().unwrap_or(0);
    for i in 0..count {
        let Ok(line) = lines.GetAt(i) else {
            continue;
        };
        let Ok(words) = line.Words() else {
            if let Ok(t) = line.Text() {
                let s = t.to_string_lossy();
                if !s.trim().is_empty() {
                    out_lines.push(s.trim().to_string());
                }
            }
            continue;
        };
        let wcount = words.Size().unwrap_or(0);
        let mut word_strs = Vec::with_capacity(wcount as usize);
        for j in 0..wcount {
            if let Ok(w) = words.GetAt(j)
                && let Ok(t) = w.Text()
            {
                let s = t.to_string_lossy();
                if !s.is_empty() {
                    word_strs.push(s);
                }
            }
        }
        let joined = join_ocr_words(&word_strs, cjk);
        if !joined.is_empty() {
            out_lines.push(joined);
        }
    }
    out_lines.join("\n").trim().to_string()
}

/// Склеить слова строки OCR: для CJK не вставлять лишние пробелы между иероглифами.
fn join_ocr_words(words: &[String], cjk: bool) -> String {
    let mut out = String::new();
    for word in words {
        let w = word.trim();
        if w.is_empty() {
            continue;
        }
        if !out.is_empty() {
            let prev_cjk = out.chars().next_back().is_some_and(is_cjk_char);
            let next_cjk = w.chars().next().is_some_and(is_cjk_char);
            if !(cjk && prev_cjk && next_cjk) {
                out.push(' ');
            }
        }
        out.push_str(w);
    }
    out
}

/// Оценка качества распознанного текста для выбора лучшего языка Windows OCR.
fn score_ocr_candidate(text: &str, tag: &str) -> f64 {
    let primary = primary_subtag(tag);
    let mut matching_letters = 0usize;
    let mut other_letters = 0usize;
    let mut digits = 0usize;
    let mut noise = 0usize;

    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if ch.is_ascii_digit() {
            digits += 1;
        } else if ch.is_alphabetic() {
            if char_matches_ocr_lang(ch, &primary) {
                matching_letters += 1;
            } else {
                other_letters += 1;
            }
        } else if matches!(
            ch,
            '.' | ','
                | '!'
                | '?'
                | ':'
                | ';'
                | '-'
                | '—'
                | '–'
                | '('
                | ')'
                | '"'
                | '\''
                | '/'
                | '«'
                | '»'
                | '%'
                | '@'
                | '#'
                | '_'
                | '+'
                | '='
                | '。'
                | '、'
                | '，'
        ) {
            // Обычная пунктуация — нейтрально.
        } else {
            noise += 1;
        }
    }

    let total_letters = matching_letters + other_letters;
    let word_bonus: f64 = text
        .split_whitespace()
        .filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 2)
        .count() as f64
        * 1.5;

    let coherence = if total_letters > 0 {
        matching_letters as f64 / total_letters as f64
    } else {
        0.0
    };

    (matching_letters as f64) * (1.2 + coherence) + (digits as f64) * 0.5 + word_bonus
        - (other_letters as f64) * 0.8
        - (noise as f64) * 1.4
}

fn char_matches_ocr_lang(ch: char, primary: &str) -> bool {
    let u = ch as u32;
    match primary {
        "ru" | "uk" | "be" | "bg" | "sr" | "mk" | "kk" | "mn" => (0x0400..=0x052F).contains(&u),
        "ja" => {
            (0x3040..=0x30FF).contains(&u)
                || (0x4E00..=0x9FFF).contains(&u)
                || (0x3400..=0x4DBF).contains(&u)
        }
        "zh" => (0x4E00..=0x9FFF).contains(&u) || (0x3400..=0x4DBF).contains(&u),
        "ko" => (0xAC00..=0xD7AF).contains(&u) || (0x1100..=0x11FF).contains(&u),
        "ar" | "fa" | "ur" => (0x0600..=0x06FF).contains(&u),
        "he" => (0x0590..=0x05FF).contains(&u),
        "el" => (0x0370..=0x03FF).contains(&u) || (0x1F00..=0x1FFF).contains(&u),
        "th" => (0x0E00..=0x0E7F).contains(&u),
        "hi" | "mr" => (0x0900..=0x097F).contains(&u),
        _ => (0x0041..=0x024F).contains(&u) || (0x1E00..=0x1EFF).contains(&u),
    }
}

/// Подготовить BGRA-буфер для Windows OCR: мелкие фрагменты увеличить в 2 раза
/// (сильно повышает точность на мелких шрифтах UI), слишком большие — ужать до `max_dim`.
fn prepare_ocr_pixels(width: u32, height: u32, bgra: &[u8], max_dim: u32) -> (u32, u32, Vec<u8>) {
    let max_side = width.max(height);
    if max_side > max_dim {
        let scale = max_dim as f64 / max_side as f64;
        let nw = ((width as f64 * scale).round() as u32).max(1);
        let nh = ((height as f64 * scale).round() as u32).max(1);
        return (nw, nh, scale_bgra(bgra, width, height, nw, nh));
    }
    if (width < 320 || height < 100) && width * 2 <= max_dim && height * 2 <= max_dim {
        let nw = width * 2;
        let nh = height * 2;
        return (nw, nh, scale_bgra(bgra, width, height, nw, nh));
    }
    (width, height, bgra.to_vec())
}

/// Билинейное масштабирование BGRA-буфера (чистый Rust, без внешних крейтов).
fn scale_bgra(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut dst = vec![0u8; (dw as usize) * (dh as usize) * 4];
    let sw_f = sw as f64;
    let sh_f = sh as f64;
    let dw_f = dw as f64;
    let dh_f = dh as f64;

    for y in 0..dh {
        let sy = ((y as f64 + 0.5) * sh_f / dh_f - 0.5).clamp(0.0, sh_f - 1.0);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f64;

        for x in 0..dw {
            let sx = ((x as f64 + 0.5) * sw_f / dw_f - 0.5).clamp(0.0, sw_f - 1.0);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f64;

            let i00 = ((y0 * sw + x0) * 4) as usize;
            let i10 = ((y0 * sw + x1) * 4) as usize;
            let i01 = ((y1 * sw + x0) * 4) as usize;
            let i11 = ((y1 * sw + x1) * 4) as usize;
            let di = ((y * dw + x) * 4) as usize;

            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            for c in 0..3 {
                let v = src[i00 + c] as f64 * w00
                    + src[i10 + c] as f64 * w10
                    + src[i01 + c] as f64 * w01
                    + src[i11 + c] as f64 * w11;
                dst[di + c] = v.round().clamp(0.0, 255.0) as u8;
            }
            dst[di + 3] = 255;
        }
    }
    dst
}

/// Прочитать изображение из буфера обмена Windows (если там лежит картинка/скриншот).
pub fn read_clipboard_image() -> Option<CapturedImage> {
    // SAFETY: стандартная работа с Win32 Clipboard и GDI GetDIBits.
    unsafe {
        if IsClipboardFormatAvailable(CF_BITMAP as u32) == 0 {
            return None;
        }
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        let result = (|| -> Option<CapturedImage> {
            let hbmp = GetClipboardData(CF_BITMAP as u32) as HBITMAP;
            if hbmp.is_null() {
                return None;
            }
            let mut bmp: BITMAP = std::mem::zeroed();
            if GetObjectW(
                hbmp,
                size_of::<BITMAP>() as i32,
                (&mut bmp as *mut BITMAP).cast(),
            ) == 0
            {
                return None;
            }
            let width = bmp.bmWidth.max(0) as u32;
            let height = bmp.bmHeight.max(0) as u32;
            if width == 0 || height == 0 || width > 16384 || height > 16384 {
                return None;
            }

            let screen_dc = GetDC(null_mut());
            if screen_dc.is_null() {
                return None;
            }
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
            let lines = GetDIBits(
                screen_dc,
                hbmp,
                0,
                height,
                bgra.as_mut_ptr().cast::<c_void>(),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            ReleaseDC(null_mut(), screen_dc);
            if lines == 0 {
                return None;
            }
            // Многие приложения оставляют альфа-канал = 0 в CF_BITMAP; фиксируем 255.
            for px in bgra.chunks_exact_mut(4) {
                px[3] = 255;
            }

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            Some(CapturedImage {
                width,
                height,
                bgra,
                anchor_x: pt.x,
                anchor_y: pt.y,
            })
        })();
        CloseClipboard();
        result
    }
}

// ── Интерактивный захват области экрана (как «Ножницы» Windows 11) ───────────

const SNIP_CLASS_NAME: &[u16] = &[
    b'p' as u16,
    b'u' as u16,
    b'p' as u16,
    b't' as u16,
    b'r' as u16,
    b'S' as u16,
    b'n' as u16,
    b'i' as u16,
    b'p' as u16,
    b'O' as u16,
    b'v' as u16,
    b'e' as u16,
    b'r' as u16,
    b'l' as u16,
    b'a' as u16,
    b'y' as u16,
    0,
];
static SNIP_CLASS_REG: Once = Once::new();

struct DibSurface {
    dc: HDC,
    bmp: HBITMAP,
    old_bmp: *mut c_void,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl DibSurface {
    unsafe fn new(screen_dc: HDC, width: i32, height: i32) -> Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(screen_dc);
            if dc.is_null() {
                bail!("CreateCompatibleDC failed");
            }
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let mut bits: *mut c_void = null_mut();
            let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                if !bmp.is_null() {
                    DeleteObject(bmp);
                }
                DeleteDC(dc);
                bail!("CreateDIBSection failed");
            }
            let old_bmp = SelectObject(dc, bmp);
            Ok(Self {
                dc,
                bmp,
                old_bmp,
                bits: bits.cast::<u8>(),
                width,
                height,
            })
        }
    }

    fn as_slice(&self) -> &[u8] {
        let len = (self.width as usize) * (self.height as usize) * 4;
        // SAFETY: буфер DIB валиден на протяжении жизни DibSurface.
        unsafe { std::slice::from_raw_parts(self.bits, len) }
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        let len = (self.width as usize) * (self.height as usize) * 4;
        // SAFETY: буфер DIB валиден и принадлежит исключительно self.
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        // SAFETY: освобождаем GDI-ресурсы в обратном порядке.
        unsafe {
            SelectObject(self.dc, self.old_bmp);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

struct SnipState {
    virt_x: i32,
    virt_y: i32,
    width: i32,
    height: i32,
    orig: DibSurface,
    dark: DibSurface,
    back: DibSurface,
    hint: Vec<u16>,
    dragging: bool,
    start_x: i32,
    start_y: i32,
    cur_x: i32,
    cur_y: i32,
    selection: Option<RECT>,
    done: bool,
}

impl SnipState {
    fn normalized_rect(&self) -> Option<RECT> {
        if !self.dragging {
            return None;
        }
        let left = self.start_x.min(self.cur_x).clamp(0, self.width);
        let right = self.start_x.max(self.cur_x).clamp(0, self.width);
        let top = self.start_y.min(self.cur_y).clamp(0, self.height);
        let bottom = self.start_y.max(self.cur_y).clamp(0, self.height);
        Some(RECT {
            left,
            top,
            right,
            bottom,
        })
    }

    fn crop(&self, rect: RECT) -> Option<CapturedImage> {
        let w = (rect.right - rect.left).max(0) as u32;
        let h = (rect.bottom - rect.top).max(0) as u32;
        if w < 6 || h < 6 {
            return None;
        }
        let src = self.orig.as_slice();
        let stride = (self.width as usize) * 4;
        let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
        for row in 0..h as usize {
            let src_off = (rect.top as usize + row) * stride + (rect.left as usize) * 4;
            let dst_off = row * (w as usize) * 4;
            bgra[dst_off..dst_off + (w as usize) * 4]
                .copy_from_slice(&src[src_off..src_off + (w as usize) * 4]);
        }
        for px in bgra.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Some(CapturedImage {
            width: w,
            height: h,
            bgra,
            anchor_x: self.virt_x + rect.left + (w as i32) / 2,
            anchor_y: self.virt_y + rect.bottom + 8,
        })
    }
}

fn ensure_snip_class() {
    SNIP_CLASS_REG.call_once(|| unsafe {
        let hinstance = GetModuleHandleW(null());
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(snip_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_CROSS),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: SNIP_CLASS_NAME.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc);
    });
}

/// Запустить полноэкранный режим выделения области экрана мышкой (как «Ножницы»).
///
/// Возвращает `Ok(None)`, если пользователь нажал `Esc` / ПКМ или выделил
/// слишком маленькую область (< 6×6 пикселей).
pub fn capture_screen_region(hint_text: &str) -> Result<Option<CapturedImage>> {
    ensure_snip_class();

    // SAFETY: захватываем виртуальный экран, создаём временный оверлей и крутим локальный цикл сообщений.
    unsafe {
        let virt_x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let virt_y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if width <= 0 || height <= 0 {
            bail!("не удалось определить размеры виртуального экрана");
        }

        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            bail!("GetDC(NULL) failed");
        }
        let orig = DibSurface::new(screen_dc, width, height);
        let dark = DibSurface::new(screen_dc, width, height);
        let back = DibSurface::new(screen_dc, width, height);
        if let Ok(ref orig_surf) = orig {
            BitBlt(
                orig_surf.dc,
                0,
                0,
                width,
                height,
                screen_dc,
                virt_x,
                virt_y,
                SRCCOPY,
            );
        }
        ReleaseDC(null_mut(), screen_dc);

        let orig = orig?;
        let mut dark = dark?;
        let back = back?;

        // Готовим затемнённый (52% яркости) кадр один раз — рисование будет мгновенным.
        {
            let src = orig.as_slice();
            let dst = dark.as_mut_slice();
            for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                d[0] = ((s[0] as u16 * 132) >> 8) as u8;
                d[1] = ((s[1] as u16 * 132) >> 8) as u8;
                d[2] = ((s[2] as u16 * 132) >> 8) as u8;
                d[3] = 255;
            }
        }

        let state = Box::new(RefCell::new(SnipState {
            virt_x,
            virt_y,
            width,
            height,
            orig,
            dark,
            back,
            hint: encode_utf16_nul(hint_text),
            dragging: false,
            start_x: 0,
            start_y: 0,
            cur_x: 0,
            cur_y: 0,
            selection: None,
            done: false,
        }));
        let state_ptr = Box::into_raw(state);

        let title = encode_utf16_nul("puptr OCR");
        let hinstance = GetModuleHandleW(null());
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            SNIP_CLASS_NAME.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_VISIBLE,
            virt_x,
            virt_y,
            width,
            height,
            null_mut(),
            null_mut(),
            hinstance,
            null_mut(),
        );
        if hwnd.is_null() {
            drop(Box::from_raw(state_ptr));
            bail!("не удалось создать окно выделения области экрана");
        }

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        UpdateWindow(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while !(*state_ptr).borrow().done {
            let ret = GetMessageW(&mut msg, null_mut(), 0, 0);
            if ret == 0 {
                // Сохраняем внешний сигнал завершения для основного цикла сообщений.
                PostQuitMessage(msg.wParam as i32);
                break;
            }
            if ret < 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);

        let state = Box::from_raw(state_ptr);
        let borrowed = state.borrow();
        let captured = borrowed.selection.and_then(|r| borrowed.crop(r));
        Ok(captured)
    }
}

unsafe fn paint_snip(hwnd: HWND, state: &SnipState) {
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        if hdc.is_null() {
            return;
        }
        let bdc = state.back.dc;

        // 1. Затемнённый фон всего виртуального экрана.
        BitBlt(
            bdc,
            0,
            0,
            state.width,
            state.height,
            state.dark.dc,
            0,
            0,
            SRCCOPY,
        );

        // 2. Яркая выделенная область + голубая рамка + размер в пикселях.
        if let Some(rect) = state.normalized_rect() {
            let rw = rect.right - rect.left;
            let rh = rect.bottom - rect.top;
            if rw > 0 && rh > 0 {
                BitBlt(
                    bdc,
                    rect.left,
                    rect.top,
                    rw,
                    rh,
                    state.orig.dc,
                    rect.left,
                    rect.top,
                    SRCCOPY,
                );

                let pen = CreatePen(PS_SOLID, 2, rgb_color(56, 189, 248));
                let old_pen = SelectObject(bdc, pen);
                let old_brush = SelectObject(bdc, GetStockObject(HOLLOW_BRUSH));
                Rectangle(bdc, rect.left, rect.top, rect.right, rect.bottom);
                SelectObject(bdc, old_brush);
                SelectObject(bdc, old_pen);
                DeleteObject(pen);

                if rw >= 24 && rh >= 16 {
                    let size_label = encode_utf16_nul(&format!("{rw} × {rh}"));
                    let badge_w = 84;
                    let badge_h = 22;
                    let bx = rect.left.min(state.width - badge_w - 4).max(4);
                    let by = if rect.top >= badge_h + 8 {
                        rect.top - badge_h - 6
                    } else {
                        (rect.bottom + 6).min(state.height - badge_h - 4)
                    };
                    draw_pill(bdc, bx, by, badge_w, badge_h, &size_label);
                }
            }
        }

        // 3. Плашка-подсказка вверху экрана (по центру основного монитора / виртуального экрана).
        if !state.dragging && !state.hint.is_empty() {
            let pill_w = 430.min(state.width - 24).max(200);
            let pill_h = 34;
            let px = (state.width - pill_w) / 2;
            let py = 26;
            draw_pill(bdc, px, py, pill_w, pill_h, &state.hint);
        }

        BitBlt(hdc, 0, 0, state.width, state.height, bdc, 0, 0, SRCCOPY);
        EndPaint(hwnd, &ps);
    }
}

fn rgb_color(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

unsafe fn draw_pill(dc: HDC, x: i32, y: i32, w: i32, h: i32, text_nul: &[u16]) {
    unsafe {
        let brush = CreateSolidBrush(rgb_color(20, 22, 30));
        let pen = CreatePen(PS_SOLID, 1, rgb_color(72, 160, 220));
        let old_brush = SelectObject(dc, brush);
        let old_pen = SelectObject(dc, pen);
        RoundRect(dc, x, y, x + w, y + h, 10, 10);
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        DeleteObject(brush);
        DeleteObject(pen);

        let face = encode_utf16_nul("Segoe UI");
        let font = CreateFontW(-14, 0, 0, 0, 500, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
        let old_font = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, rgb_color(242, 245, 250));
        let mut r = RECT {
            left: x + 8,
            top: y,
            right: x + w - 8,
            bottom: y + h,
        };
        let char_len = text_nul.len().saturating_sub(1) as i32;
        DrawTextW(
            dc,
            text_nul.as_ptr(),
            char_len,
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, old_font);
        DeleteObject(font);
    }
}

unsafe extern "system" fn snip_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<SnipState>;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let state_cell = &*ptr;

        match msg {
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(null_mut(), IDC_CROSS));
                1
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let state = state_cell.borrow();
                paint_snip(hwnd, &state);
                0
            }
            WM_LBUTTONDOWN => {
                let x = (lparam as i32 as i16) as i32;
                let y = ((lparam >> 16) as i32 as i16) as i32;
                {
                    let mut st = state_cell.borrow_mut();
                    st.dragging = true;
                    st.start_x = x;
                    st.start_y = y;
                    st.cur_x = x;
                    st.cur_y = y;
                }
                SetCapture(hwnd);
                InvalidateRect(hwnd, null(), 0);
                0
            }
            WM_MOUSEMOVE => {
                let x = (lparam as i32 as i16) as i32;
                let y = ((lparam >> 16) as i32 as i16) as i32;
                let needs_repaint = {
                    let mut st = state_cell.borrow_mut();
                    if st.dragging {
                        st.cur_x = x;
                        st.cur_y = y;
                        true
                    } else {
                        false
                    }
                };
                if needs_repaint {
                    InvalidateRect(hwnd, null(), 0);
                }
                0
            }
            WM_LBUTTONUP => {
                let x = (lparam as i32 as i16) as i32;
                let y = ((lparam >> 16) as i32 as i16) as i32;
                {
                    let mut st = state_cell.borrow_mut();
                    if st.dragging {
                        st.cur_x = x;
                        st.cur_y = y;
                        st.selection = st.normalized_rect();
                        st.dragging = false;
                        st.done = true;
                    }
                }
                ReleaseCapture();
                // Никакого PostQuitMessage во вложенном модальном цикле: WM_QUIT
                // иначе останется в очереди потока и закроет основной цикл puptr!
                PostMessageW(hwnd, WM_NULL, 0, 0);
                0
            }
            WM_RBUTTONDOWN | WM_CAPTURECHANGED => {
                let mut st = state_cell.borrow_mut();
                if !st.done {
                    st.selection = None;
                    st.dragging = false;
                    st.done = true;
                    drop(st);
                    ReleaseCapture();
                    PostMessageW(hwnd, WM_NULL, 0, 0);
                }
                0
            }
            WM_CLOSE => {
                let mut st = state_cell.borrow_mut();
                if !st.done {
                    st.selection = None;
                    st.dragging = false;
                    st.done = true;
                    drop(st);
                    ReleaseCapture();
                    PostMessageW(hwnd, WM_NULL, 0, 0);
                }
                0
            }
            WM_SYSKEYDOWN => {
                if wparam as u16 == VK_F4 {
                    let mut st = state_cell.borrow_mut();
                    if !st.done {
                        st.selection = None;
                        st.dragging = false;
                        st.done = true;
                        drop(st);
                        ReleaseCapture();
                        PostMessageW(hwnd, WM_NULL, 0, 0);
                    }
                    0
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            WM_KEYDOWN => {
                if wparam as u16 == VK_ESCAPE {
                    let mut st = state_cell.borrow_mut();
                    st.selection = None;
                    st.dragging = false;
                    st.done = true;
                    drop(st);
                    ReleaseCapture();
                    PostMessageW(hwnd, WM_NULL, 0, 0);
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Graphics::Gdi::FillRect;

    #[test]
    fn ocr_scoring_prefers_script_coherent_text() {
        let en_good = score_ocr_candidate("Export all repositories and metadata", "en-US");
        let ru_garbled = score_ocr_candidate("Ехроrt аll rероs|t0r!еs", "ru");
        assert!(en_good > ru_garbled, "{en_good} vs {ru_garbled}");

        let ru_good = score_ocr_candidate("Привет, как у тебя дела сегодня?", "ru");
        let en_garbled = score_ocr_candidate("Ilp|BeT Kak y Te6R AeJla", "en-US");
        assert!(ru_good > en_garbled, "{ru_good} vs {en_garbled}");
    }

    #[test]
    fn join_ocr_words_handles_latin_and_cjk() {
        let latin = vec!["Hello".into(), "world!".into()];
        assert_eq!(join_ocr_words(&latin, false), "Hello world!");

        let cjk = vec!["你".into(), "好".into(), "世界".into()];
        assert_eq!(join_ocr_words(&cjk, true), "你好世界");
    }

    #[test]
    fn scale_bgra_produces_expected_dimensions() {
        let src = vec![200u8; 40 * 20 * 4];
        let (w, h, scaled) = prepare_ocr_pixels(40, 20, &src, 4096);
        assert_eq!((w, h), (80, 40));
        assert_eq!(scaled.len(), 80 * 40 * 4);
    }

    #[test]
    fn windows_ocr_recognizes_rendered_text_when_pack_available() {
        let langs = available_ocr_languages();
        if !langs.iter().any(|l| primary_subtag(&l.tag) == "en") {
            return;
        }

        // Рисуем чёткий текст на белом фоне в DIB и проверяем сквозное распознавание WinRT OCR.
        let (w, h) = (420i32, 96i32);
        let bgra = unsafe {
            let screen_dc = GetDC(null_mut());
            let mut surf = DibSurface::new(screen_dc, w, h).unwrap();
            ReleaseDC(null_mut(), screen_dc);
            let white = CreateSolidBrush(rgb_color(255, 255, 255));
            let mut full = RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            };
            FillRect(surf.dc, &full, white);
            DeleteObject(white);

            let face = encode_utf16_nul("Segoe UI");
            let font = CreateFontW(-42, 0, 0, 0, 600, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr());
            let old = SelectObject(surf.dc, font);
            SetBkMode(surf.dc, TRANSPARENT as i32);
            SetTextColor(surf.dc, rgb_color(0, 0, 0));
            let text = encode_utf16_nul("Hello World");
            DrawTextW(
                surf.dc,
                text.as_ptr(),
                (text.len() - 1) as i32,
                &mut full,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(surf.dc, old);
            DeleteObject(font);
            for px in surf.as_mut_slice().chunks_exact_mut(4) {
                px[3] = 255;
            }
            surf.as_slice().to_vec()
        };

        let img = CapturedImage {
            width: w as u32,
            height: h as u32,
            bgra,
            anchor_x: 0,
            anchor_y: 0,
        };
        let out = ocr_image(&img, &["en".into(), "ru".into()]).unwrap();
        let lower = out.text.to_lowercase();
        assert!(
            lower.contains("hello") && lower.contains("world"),
            "Windows OCR вернул неожиданный текст: {:?}",
            out
        );
    }
}
