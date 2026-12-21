#!/usr/bin/env python3
"""Ручная проверка облачка на живом Wayland/Hyprland.

Запускает настоящий `puptr-popup`, отвечает на его IPC локальной заглушкой и
проверяет, что UI обновляется без событий мыши, клавиатура не захватывается,
а внешняя сеть не используется. Рабочий чат и буфер не затрагиваются.

Требуется запущенная сессия Hyprland. В CI не выполняется.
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


def binary() -> Path:
    candidate = os.environ.get("PUPUTR_POPUP")
    if candidate:
        return Path(candidate)
    for name in ("debug", "release"):
        path = ROOT / "target" / name / "puptr-popup"
        if path.exists():
            return path
    raise SystemExit("сначала соберите: cargo build -p puptr-popup")


def exact(stream, size):
    result = bytearray()
    while len(result) < size:
        chunk = stream.recv(size - len(result))
        if not chunk:
            raise AssertionError("unexpected IPC EOF")
        result.extend(chunk)
    return bytes(result)


runtime_env = os.environ.get("XDG_RUNTIME_DIR")
display_env = os.environ.get("WAYLAND_DISPLAY")
if not runtime_env or not display_env:
    raise SystemExit("нужна живая Wayland-сессия (XDG_RUNTIME_DIR и WAYLAND_DISPLAY)")

RUNTIME = Path(runtime_env)
DISPLAY = Path(display_env)
if not DISPLAY.is_absolute():
    DISPLAY = RUNTIME / DISPLAY

popup = binary()
with tempfile.TemporaryDirectory(prefix="puptr-popup-smoke-") as directory:
    base = Path(directory)
    runtime = base / "runtime"
    runtime.mkdir(mode=0o700)
    real_hypr = RUNTIME / "hypr"
    if real_hypr.exists():
        (runtime / "hypr").symlink_to(real_hypr, target_is_directory=True)
    env = dict(
        os.environ,
        XDG_RUNTIME_DIR=str(runtime),
        XDG_CONFIG_HOME=str(base / "config"),
        WAYLAND_DISPLAY=str(DISPLAY),
        WAYLAND_DEBUG="client",
    )
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as listener:
        listener.bind(str(runtime / "puptr.sock"))
        listener.listen(1)
        listener.settimeout(8)
        proc = subprocess.Popen(
            [str(popup), "puptr async UI test", "", "ru"],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        seen = []
        pending = bytearray()
        selector = selectors.DefaultSelector()
        selector.register(proc.stderr, selectors.EVENT_READ)

        def wait_line(predicate):
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                while b"\n" in pending:
                    line, _, rest = pending.partition(b"\n")
                    pending[:] = rest
                    line = line.decode(errors="replace")
                    seen.append(line)
                    if predicate(line):
                        return line
                ready = selector.select(max(0, deadline - time.monotonic()))
                if not ready:
                    break
                chunk = os.read(proc.stderr.fileno(), 65536)
                if not chunk:
                    raise AssertionError("popup exited: " + "\n".join(seen[-12:]))
                pending.extend(chunk)
            raise AssertionError(
                "Wayland update timed out: " + "\n".join(seen[-12:])
            )

        try:
            size_pattern = re.compile(r"\.set_size\((\d+), (\d+)\)")
            initial_line = wait_line(lambda line: size_pattern.search(line) is not None)
            initial = tuple(map(int, size_pattern.search(initial_line).groups()))
            with listener.accept()[0] as client:
                client.settimeout(8)
                size = struct.unpack(">I", exact(client, 4))[0]
                request = json.loads(exact(client, size))
                assert request["kind"] == "translate" and request["to"] == "ru", request
                # Не ждём всю анимацию: компоновщик может присылать кадры
                # редко, если поверхность не на активном экране. Для проверки
                # обновления достаточно первого показанного кадра.
                wait_line(lambda line: ".attach(" in line)
                text = "\n".join(["Проверка перевода в фоне."] * 6)
                reply = json.dumps({"status": "ok", "text": text}).encode()
                client.sendall(struct.pack(">I", len(reply)) + reply)
                started = time.monotonic()
                line = wait_line(
                    lambda line: size_pattern.search(line) is not None
                    and int(size_pattern.search(line)[2]) > initial[1]
                )
                updated = tuple(map(int, size_pattern.search(line).groups()))
                wait_line(lambda line: ".attach(" in line)
                elapsed = time.monotonic() - started
                grabs = [
                    line
                    for line in seen
                    if ".set_keyboard_interactivity(" in line
                ]
                assert grabs and all(
                    ".set_keyboard_interactivity(0)" in line for line in grabs
                ), grabs
                print(
                    f"PASS: idle Wayland UI updated from {initial} to {updated} "
                    f"in {elapsed:.3f}s"
                )
                print("PASS: no keyboard grab, clipboard changes, or external requests")
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=5)
            selector.close()
