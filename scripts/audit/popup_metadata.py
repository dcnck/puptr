#!/usr/bin/env python3
"""Метаморфная GUI-проверка: одинаковый результат двумя публичными путями.

Начальный перевод из argv и результат фонового IPC должны рисовать одну
и ту же шапку. Сравниваем геометрию; не делаем скриншоты чужих окон,
не посылаем мышь/клавиатуру и не меняем clipboard. Нужен живой Wayland.
"""

import json
import os
from pathlib import Path
import re
import selectors
import socket
import struct
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
runtime = os.environ.get("XDG_RUNTIME_DIR")
display = os.environ.get("WAYLAND_DISPLAY")
if not runtime or not display:
    raise SystemExit("нужна Wayland-сессия; это не автоматический headless-тест")
display = Path(display)
if not display.is_absolute():
    display = Path(runtime) / display
root = Path(tempfile.mkdtemp(prefix="puptr-popup-audit-"))
print("Artifacts:", root, flush=True)
binary = Path(os.environ.get("PUPUTR_POPUP", ROOT / "target/debug/puptr-popup")).resolve()
size_pattern = re.compile(r"\.set_size\((\d+), (\d+)\)")


def exact(stream, size):
    result = b""
    while len(result) < size:
        chunk = stream.recv(size - len(result))
        if not chunk:
            raise EOFError("IPC EOF")
        result += chunk
    return result


def measure(name, asynchronous, engine="google"):
    base = root / name
    private_runtime = base / "runtime"
    private_runtime.mkdir(parents=True, mode=0o700)
    config = base / "config/puptranslate"
    config.mkdir(parents=True)
    (config / "config.toml").write_text('[general]\nhints = false\ntheme = "plain"\n')
    # Доступ к компоновщику только для позиции поверхности, не для ввода.
    if (Path(runtime) / "hypr").exists():
        (private_runtime / "hypr").symlink_to(Path(runtime) / "hypr", target_is_directory=True)
    env = dict(os.environ, XDG_RUNTIME_DIR=str(private_runtime),
               XDG_CONFIG_HOME=str(base / "config"), WAYLAND_DISPLAY=str(display),
               WAYLAND_DEBUG="client")
    lines = []
    pending = bytearray()
    sizes = []
    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(str(private_runtime / "puptr.sock"))
        listener.listen(1)
        listener.settimeout(8)
        args = [str(binary), "original", "" if asynchronous else "y", "ru", "en"]
        if not asynchronous and engine:
            args.append(engine)
        process = subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        selector = selectors.DefaultSelector()
        selector.register(process.stderr, selectors.EVENT_READ)

        def wait_line(predicate, timeout=8, idle_ok=False):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                while b"\n" in pending:
                    raw, _, rest = pending.partition(b"\n")
                    pending[:] = rest
                    line = raw.decode(errors="replace")
                    lines.append(line)
                    if match := size_pattern.search(line):
                        sizes.append(tuple(map(int, match.groups())))
                    if predicate(line):
                        return True
                if not selector.select(max(0, deadline - time.monotonic())):
                    break
                chunk = os.read(process.stderr.fileno(), 65536)
                if not chunk:
                    raise RuntimeError("popup exited: " + "\n".join(lines[-10:]))
                pending.extend(chunk)
            if idle_ok:
                return False
            raise TimeoutError("popup update: " + "\n".join(lines[-10:]))

        try:
            wait_line(lambda line: size_pattern.search(line) is not None)
            if asynchronous:
                with listener.accept()[0] as stream:
                    stream.settimeout(8)
                    length = struct.unpack(">I", exact(stream, 4))[0]
                    request = json.loads(exact(stream, length))
                    assert request == {"kind": "translate", "text": "original", "from": "auto",
                                       "to": "ru", "engine": None}, request
                    # Заканчиваем анимацию до ответа — attach после него будет
                    # именно обновлением перевода, а не очередным кадром появления.
                    deadline = time.monotonic() + 8
                    while wait_line(lambda line: True, timeout=0.2, idle_ok=True):
                        if time.monotonic() >= deadline:
                            raise TimeoutError("поверхность не перешла в покой до ответа IPC")
                    reply = json.dumps({"status": "ok", "text": "y", "engine": engine}).encode()
                    stream.sendall(struct.pack(">I", len(reply)) + reply)
                    wait_line(lambda line: ".set_size(" in line)
                    wait_line(lambda line: ".attach(" in line)
            else:
                wait_line(lambda line: ".attach(" in line)
            grabs = [line for line in lines if ".set_keyboard_interactivity(" in line]
            assert grabs and all(".set_keyboard_interactivity(0)" in line for line in grabs), grabs
            return sizes[-1]
        finally:
            process.terminate()
            process.wait(timeout=5)
            selector.close()
            process.stderr.close()
            (base / "wayland.log").write_text("\n".join(lines), encoding="utf-8")


control_initial = measure("control-initial", False, engine="")
control_background = measure("control-background", True, engine="")
assert control_initial == control_background, (
    "контрольные пути без движка тоже расходятся; сначала проверить сам GUI-тест",
    control_initial, control_background)
print("PASS: control paths without engine have equal geometry:", control_initial)
initial = measure("initial", False)
background = measure("background", True)
print("Initial translation geometry:", initial)
print("Background translation geometry:", background)
assert initial == background, (
    "Одинаковые перевод, движок и языки должны давать одинаковую геометрию. "
    "Фоновый ответ не должен терять метаданные движка.", initial, background)
print("PASS: initial and background translation preserve the same header")
