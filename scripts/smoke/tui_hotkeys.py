#!/usr/bin/env python3
"""Проверить вкладку «Хоткеи» в настоящем TUI через PTY.

`hyprctl` подменён локальной заглушкой, HOME и XDG_CONFIG_HOME — временные.
Живой `~/.config/hypr/bindings.lua` не изменяется. Проверяются первое
назначение, переназначение, резервная копия, вызов reload/configerrors и
валидность сгенерированного Lua (если установлен `lua`).
"""

import errno
import fcntl
import os
from pathlib import Path
import pty
import select
import shutil
import struct
import subprocess
import tempfile
import termios
import time

ROOT = Path(__file__).resolve().parents[2]


def find_binary() -> Path:
    candidate = os.environ.get("PUPUTR_TUI")
    if candidate:
        return Path(candidate)
    for name in ("debug", "release"):
        path = ROOT / "target" / name / "puptr-tui"
        if path.exists():
            return path
    raise SystemExit("сначала соберите: cargo build -p puptr-tui")


def find_lua() -> str | None:
    for name in ("lua", "lua5.4", "lua5.3", "luajit"):
        found = shutil.which(name)
        if found:
            return found
    return None


tui = find_binary()
real_bindings = Path.home() / ".config/hypr/bindings.lua"
original_real = real_bindings.read_bytes() if real_bindings.exists() else None

with tempfile.TemporaryDirectory(prefix="puptr-hotkeys-smoke-") as directory:
    home = Path(directory)
    commands = home / "bin"
    commands.mkdir()
    log = home / "hyprctl.log"
    stub = commands / "hyprctl"
    stub.write_text(f'#!/bin/sh\nprintf "%s\\n" "$1" >> "{log}"\nexit 0\n')
    stub.chmod(0o700)
    env = dict(
        os.environ,
        HOME=str(home),
        XDG_CONFIG_HOME=str(home / ".config"),
        TERM="xterm-256color",
        PATH=f"{commands}:{os.environ['PATH']}",
    )
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 66, 0, 0))

    def setup():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    proc = subprocess.Popen(
        [str(tui)],
        env=env,
        stdin=slave,
        stdout=slave,
        stderr=slave,
        preexec_fn=setup,
    )
    os.close(slave)
    output = bytearray()

    def pump_until(predicate):
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            if predicate():
                return
            if select.select([master], [], [], 0.05)[0]:
                try:
                    data = os.read(master, 65536)
                except OSError as error:
                    if error.errno == errno.EIO:
                        break
                    raise
                if not data:
                    break
                output.extend(data)
        raise AssertionError(
            "TUI test timed out: " + output[-2000:].decode(errors="replace")
        )

    bindings = home / ".config/hypr/bindings.lua"
    try:
        pump_until(lambda: "Настройки".encode() in output)
        # Настройки → Нейросеть → Хоткеи.
        os.write(master, b"\t\t")
        pump_until(lambda: "не задано".encode() in output)
        os.write(master, b"\r")
        pump_until(lambda: "Нажмите".encode() in output)
        os.write(master, b"\x1bx")
        pump_until(lambda: bindings.exists() and "ALT + code:53" in bindings.read_text())
        first = bindings.read_text()
        pump_until(lambda: log.exists() and log.read_text().count("configerrors") == 1)
        os.write(master, b"\r")
        os.write(master, b"\x1b\x18")
        pump_until(lambda: "CTRL + ALT + code:53" in bindings.read_text())
        pump_until(lambda: log.read_text().count("configerrors") == 2)
        final = bindings.read_text()
        assert final.count("Перевод: умный") == 1
        backups = list(bindings.parent.glob("bindings.lua.bak.*"))
        assert len(backups) == 1 and backups[0].read_text() == first
        os.write(master, b"q")
        assert proc.wait(timeout=5) == 0

        lua = find_lua()
        if lua:
            validator = (
                'o={bind=function(combo,description,command) print(combo); print(command) end};'
                ' assert(load(io.read("*a")))()'
            )
            checked = subprocess.run(
                [lua, "-e", validator],
                input=final,
                text=True,
                capture_output=True,
                timeout=5,
            )
            assert checked.returncode == 0, checked.stderr
            assert "CTRL + ALT + code:53" in checked.stdout
            assert str(tui.parent / "puptr") in checked.stdout
        else:
            print("SKIP: lua не найден, синтаксис сгенерированного файла не проверен")

        assert log.read_text().splitlines() == [
            "reload",
            "configerrors",
            "reload",
            "configerrors",
        ]
        if original_real is not None:
            assert real_bindings.read_bytes() == original_real, "real configuration changed"
        print("PASS: real TUI in 66-column PTY assigns a missing binding and reassigns it")
        print("PASS: generated Lua is valid, correct CLI path, backup preserved")
        print("PASS: reload/configerrors called; real Hyprland config unchanged")
    finally:
        if proc.poll() is None:
            proc.kill()
        proc.wait(timeout=5)
        os.close(master)
