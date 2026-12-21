#!/usr/bin/env python3
"""Генератор пиксель-арт иконки puptr (`assets/puptr.png` и `assets/puptr.ico`).

Не требует сторонних библиотек (только стандартная библиотека Python: struct, zlib).
Рисует чистое пиксельное облачко-переводчик 32×32 (и отдельный чёткий 16×16 спрайт
для системного трея при 100% DPI), сохраняя точную пиксельную сетку без мыла.
"""

from __future__ import annotations

import pathlib
import struct
import zlib

PALETTE: dict[str, tuple[int, int, int, int]] = {
    ".": (0, 0, 0, 0),          # прозрачность
    "#": (31, 36, 54, 255),     # тёмный контрастный контур (#1F2436)
    "W": (255, 255, 255, 255),  # белый верх облачка (#FFFFFF)
    "L": (210, 235, 255, 255),  # светлая ледяная тень (#D2EBFF)
    "S": (145, 200, 254, 255),  # нижняя голубая тень (#91C8FE)
    "B": (2, 119, 212, 255),    # синяя стрелка перевода (#0277D4)
    "P": (255, 95, 169, 255),   # розовая стрелка перевода (#FF5FA9)
}

# Основной пиксель-арт спрайт 32×32 (точное попадание в выбранный концепт №3).
SPRITE_32: list[str] = [
    "................................",
    "................................",
    "................................",
    "................######..........",
    "..............##LWWWWL##........",
    ".............#LWWWWWWWWL#.......",
    "........####.#LWWWWWWWWWWL#.....",
    ".......#LWWW##WWWWWWWWWWWWL#....",
    "......#LWWWWLWWWWWWWWWWWWWW#....",
    ".....#LWWWWWWWWWWWWBWWWWWWWL#...",
    ".....#WWWWWWWWWWWWWBBWWWWWLS##..",
    "...###SLWWWWBBBBBBBBBBWWWWSSLL#.",
    "..#LWWWLWWWWBBBBBBBBBBWWWLWWWWL#",
    ".#LWWWWWWWWWWWWWWWWBBWWWWWWWWWW#",
    ".#WWWWWWWWWWWWWWWWWBWWWWWWWWWWW#",
    "#LWWWWWWWWWWWPWWWWWWWWWWWWWWWWL#",
    "#LWWWWWWWWWWPPWWWWWWWWWWWWWWWWL#",
    "#LLWWWWWWWWPPPPPPPPPPWWWWWWWWLL#",
    "#SLLWWWWWWWPPPPPPPPPPWWWWWWWLLS#",
    "#SLLLWWWLWWWPPWWWWWWWLWWWWLLLLS#",
    ".#SLLLLLLWWWWPWWWWWWLLLLLLLLLS#.",
    ".#SSSLLLLLWWWWWWWWWWLLLSLLLLSS#.",
    "..#SSSSSSLLLLLLLLLLLLLLSSSSSS#..",
    "...##SSSLLLLLLLLLLLLLLSSSSS##...",
    ".....###LLLSSSSSSSSSSS#####.....",
    ".......#LLL##SSSSSSSS#..........",
    ".......#LL#..########...........",
    "......#LL#......................",
    "......#L#.......................",
    "......##........................",
    "................................",
    "................................",
]

# Специально выверенный спрайт 16×16 для мелкого трея (100% DPI),
# чтобы стрелки и контур не сливались при сжатии.
SPRITE_16: list[str] = [
    "................",
    ".......####.....",
    "......#WWWW#....",
    "...####WWWWL#...",
    "..#WWWLWWWWWL#..",
    ".#LWWWWBBWWWW##.",
    "#LWWBBBBBBWWWLW#",
    "#WWWWWWBBWWWWWW#",
    "#WWWPWWWWWWWWWL#",
    "#LWPPPPPPWWWWLS#",
    "#SLLPWWWWWWLLSS#",
    ".#SSLLLLLLLSSS#.",
    "..##LLSSSSSS##..",
    "...#L########...",
    "...##...........",
    "................",
]


def parse_sprite(rows: list[str], expected: int) -> list[tuple[int, int, int, int]]:
    assert len(rows) == expected, f"ожидалось {expected} строк, получено {len(rows)}"
    pixels: list[tuple[int, int, int, int]] = []
    for idx, row in enumerate(rows):
        assert len(row) == expected, f"строка {idx}: ожидалось {expected} символов, получено {len(row)}"
        for ch in row:
            pixels.append(PALETTE[ch])
    return pixels


def scale_nearest(
    src: list[tuple[int, int, int, int]], src_size: int, dst_size: int
) -> list[tuple[int, int, int, int]]:
    out: list[tuple[int, int, int, int]] = []
    for y in range(dst_size):
        sy = (y * src_size) // dst_size
        row_off = sy * src_size
        for x in range(dst_size):
            sx = (x * src_size) // dst_size
            out.append(src[row_off + sx])
    return out


def encode_png(pixels: list[tuple[int, int, int, int]], width: int, height: int) -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    raw = bytearray()
    for y in range(height):
        raw.append(0)  # filter type 0 (None)
        row = pixels[y * width : (y + 1) * width]
        for r, g, b, a in row:
            raw.extend((r, g, b, a))

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def encode_bmp24(pixels: list[tuple[int, int, int, int]], width: int, height: int) -> bytes:
    """Собрать 24-битный несжатый Windows BMP (поддерживается Inno Setup без внешних библиотек)."""
    row_stride = (width * 3 + 3) & ~3
    pad = b"\x00" * (row_stride - width * 3)
    pixel_data = bytearray()
    # BMP хранит строки снизу вверх в порядке BGR.
    for y in range(height - 1, -1, -1):
        row = pixels[y * width : (y + 1) * width]
        for r, g, b, _ in row:
            pixel_data.extend((b, g, r))
        pixel_data.extend(pad)

    dib_size = 40
    file_header_size = 14
    offset = file_header_size + dib_size
    file_size = offset + len(pixel_data)
    file_header = struct.pack("<2sIHHI", b"BM", file_size, 0, 0, offset)
    dib_header = struct.pack(
        "<IiiHHIIiiII",
        dib_size,
        width,
        height,
        1,
        24,
        0,
        len(pixel_data),
        2835,
        2835,
        0,
        0,
    )
    return file_header + dib_header + bytes(pixel_data)


def render_wizard_small_bmp(sprite32: list[tuple[int, int, int, int]]) -> bytes:
    """Картинка 110×116 для правого верхнего угла установщика Inno Setup (облачко на белом фоне)."""
    w, h = 110, 116
    canvas = [(255, 255, 255, 255)] * (w * h)
    # 96×96 — ровно 3× от 32×32, идеально чёткие пиксели без искажений.
    cloud = scale_nearest(sprite32, 32, 96)
    ox = (w - 96) // 2
    oy = (h - 96) // 2
    for y in range(96):
        for x in range(96):
            sr, sg, sb, sa = cloud[y * 96 + x]
            if sa == 0:
                continue
            canvas[(oy + y) * w + (ox + x)] = (sr, sg, sb, 255)
    return encode_bmp24(canvas, w, h)


def render_wizard_banner_bmp(sprite32: list[tuple[int, int, int, int]]) -> bytes:
    """Боковой баннер 164×314 для экрана завершения Inno Setup (мягкий градиент + облачко)."""
    w, h = 164, 314
    canvas: list[tuple[int, int, int, int]] = []
    # Мягкий вертикальный Fluent-градиент: светло-голубой верх → чистый низ.
    top = (229, 241, 255)
    bottom = (247, 250, 255)
    for y in range(h):
        t = y / (h - 1)
        r = int(top[0] * (1.0 - t) + bottom[0] * t)
        g = int(top[1] * (1.0 - t) + bottom[1] * t)
        b = int(top[2] * (1.0 - t) + bottom[2] * t)
        canvas.extend([(r, g, b, 255)] * w)

    # 96×96 — ровно 3× от 32×32, без искажений.
    cloud = scale_nearest(sprite32, 32, 96)
    ox = (w - 96) // 2
    oy = 78
    for y in range(96):
        for x in range(96):
            sr, sg, sb, sa = cloud[y * 96 + x]
            if sa == 0:
                continue
            canvas[(oy + y) * w + (ox + x)] = (sr, sg, sb, 255)
    return encode_bmp24(canvas, w, h)


def encode_ico(images: list[tuple[int, bytes]]) -> bytes:
    """Собрать ICO с PNG-кадрами (поддерживается всеми версиями Windows с Vista+)."""
    count = len(images)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + 16 * count
    entries = bytearray()
    payload = bytearray()
    for size, png_data in images:
        dim = 0 if size >= 256 else size
        entries.extend(
            struct.pack(
                "<BBBBHHII",
                dim,
                dim,
                0,
                0,
                1,
                32,
                len(png_data),
                offset,
            )
        )
        payload.extend(png_data)
        offset += len(png_data)
    return header + bytes(entries) + bytes(payload)


def composite_preview(
    sprite32: list[tuple[int, int, int, int]],
    sprite16: list[tuple[int, int, int, int]],
    out_path: pathlib.Path,
) -> None:
    """Рендерит проверочный лист на тёмном и светлом фоне в размерах 256/64/32/16."""
    w, h = 760, 340
    canvas = [(0, 0, 0, 255)] * (w * h)
    dark = (32, 32, 36, 255)
    light = (243, 243, 246, 255)
    for y in range(h):
        bg = dark if y < h // 2 else light
        for x in range(w):
            canvas[y * w + x] = bg

    def blit(img: list[tuple[int, int, int, int]], size: int, ox: int, oy: int) -> None:
        for y in range(size):
            for x in range(size):
                sr, sg, sb, sa = img[y * size + x]
                if sa == 0:
                    continue
                idx = (oy + y) * w + (ox + x)
                dr, dg, db, _ = canvas[idx]
                a = sa / 255.0
                canvas[idx] = (
                    int(sr * a + dr * (1 - a)),
                    int(sg * a + dg * (1 - a)),
                    int(sb * a + db * (1 - a)),
                    255,
                )

    samples = [
        (128, scale_nearest(sprite32, 32, 128)),
        (64, scale_nearest(sprite32, 32, 64)),
        (32, sprite32),
        (16, sprite16),
    ]
    for row_idx, base_y in enumerate((21, 191)):
        cx = 40
        for size, img in samples:
            oy = base_y + (128 - size) // 2
            blit(img, size, cx, oy)
            cx += size + 48

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_bytes(encode_png(canvas, w, h))


def main() -> None:
    import sys

    repo_root = pathlib.Path(__file__).resolve().parent.parent
    assets = repo_root / "assets"
    assets.mkdir(parents=True, exist_ok=True)

    s32 = parse_sprite(SPRITE_32, 32)
    s16 = parse_sprite(SPRITE_16, 16)

    # PNG 256×256 (ровно 8× от 32×32 без дробного масштабирования).
    p256 = encode_png(scale_nearest(s32, 32, 256), 256, 256)
    (assets / "puptr.png").write_bytes(p256)

    # Мультиразмерный Windows ICO: 16, 24, 32, 48, 64, 128, 256.
    ico_frames = [
        (16, encode_png(s16, 16, 16)),
        (24, encode_png(scale_nearest(s32, 32, 24), 24, 24)),
        (32, encode_png(s32, 32, 32)),
        (48, encode_png(scale_nearest(s32, 32, 48), 48, 48)),
        (64, encode_png(scale_nearest(s32, 32, 64), 64, 64)),
        (128, encode_png(scale_nearest(s32, 32, 128), 128, 128)),
        (256, p256),
    ]
    (assets / "puptr.ico").write_bytes(encode_ico(ico_frames))

    # BMP-графика для мастера Inno Setup (заменяет стандартный диск/коробку на наше облачко).
    (assets / "wizard-small.bmp").write_bytes(render_wizard_small_bmp(s32))
    (assets / "wizard-banner.bmp").write_bytes(render_wizard_banner_bmp(s32))

    if len(sys.argv) >= 3 and sys.argv[1] == "--preview":
        composite_preview(s32, s16, pathlib.Path(sys.argv[2]))

    print(f"OK: {assets / 'puptr.ico'} ({(assets / 'puptr.ico').stat().st_size} B)")
    print(f"OK: {assets / 'puptr.png'} ({(assets / 'puptr.png').stat().st_size} B)")
    print(f"OK: {assets / 'wizard-small.bmp'} ({(assets / 'wizard-small.bmp').stat().st_size} B)")
    print(f"OK: {assets / 'wizard-banner.bmp'} ({(assets / 'wizard-banner.bmp').stat().st_size} B)")


if __name__ == "__main__":
    main()
