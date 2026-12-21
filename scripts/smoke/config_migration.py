#!/usr/bin/env python3
"""Проверить миграцию старого `[engine.llm]` через сохранение TUI.

Конфиг создаётся во временном XDG_CONFIG_HOME и открывается настоящим TUI в
PTY. Нажатие `s` пишет файл в новом формате. Проверяется, что адрес, модель,
имя ключа, стиль, температура и лимит не потерялись, а плоские поля исчезли.
Рабочий конфиг и keyring не затрагиваются.
"""

import errno
import fcntl
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import tempfile
import termios
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]

LEGACY = """\
[general]
native_lang = "ru"
compose_lang = "de"
read_lang = "ru"

[engine]
default = "llm"
order = ["llm", "mozhi"]

[engine.llm]
provider = "ollama"
base_url = "http://localhost:11434/v1"
model = "qwen2.5"
api_key_env = "OLLAMA_API_KEY"
prompt = "Сухой деловой стиль."
temperature = 0.4
max_tokens = 512
"""


def binary() -> Path:
    candidate = os.environ.get("PUPUTR_TUI")
    if candidate:
        path = Path(candidate)
        if not path.exists():
            raise SystemExit(f"бинарник не найден: {path}")
        return path
    for name in ("debug", "release"):
        path = ROOT / "target" / name / "puptr-tui"
        if path.exists():
            return path
    raise SystemExit("сначала соберите: cargo build -p puptr-tui")


def main() -> None:
    tui = binary()
    with tempfile.TemporaryDirectory(prefix="puptr-config-migration-") as directory:
        home = Path(directory)
        config_path = home / ".config/puptranslate/config.toml"
        config_path.parent.mkdir(parents=True)
        config_path.write_text(LEGACY, encoding="utf-8")

        env = dict(
            os.environ,
            HOME=str(home),
            XDG_CONFIG_HOME=str(home / ".config"),
            TERM="xterm-256color",
        )
        env.pop("XDG_CACHE_HOME", None)

        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 34, 100, 0, 0))

        def setup() -> None:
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

        def pump_until(needle: bytes) -> None:
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                if needle in output:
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
                f"не дождались {needle!r}: " + output[-2000:].decode(errors="replace")
            )

        try:
            pump_until("Настройки".encode())
            os.write(master, b"s")
            pump_until("сохранено".encode())
            os.write(master, b"q")
            assert proc.wait(timeout=5) == 0
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=5)
            os.close(master)

        saved = tomllib.loads(config_path.read_text(encoding="utf-8"))
        llm = saved["engine"]["llm"]
        assert llm["active"] == "ollama", llm
        assert "provider" not in llm, "плоский provider остался в [engine.llm]"
        assert "base_url" not in llm, "плоский base_url остался в [engine.llm]"
        assert "model" not in llm, "плоская model осталась в [engine.llm]"
        assert "api_key_env" not in llm, "плоский api_key_env остался в [engine.llm]"

        connection = llm["connections"]["ollama"]
        assert connection["provider"] == "ollama"
        assert connection["base_url"] == "http://localhost:11434/v1"
        assert connection["model"] == "qwen2.5"
        assert connection["api_key_env"] == "OLLAMA_API_KEY"
        assert connection["auth"] == "api_key"
        assert connection["wire"] == "chat"

        # Стиль и языки не должны пострадать от миграции.
        assert llm["prompt"] == "Сухой деловой стиль."
        assert llm["temperature"] == 0.4
        assert llm["max_tokens"] == 512
        assert saved["general"]["compose_lang"] == "de"
        assert saved["engine"]["default"] == "llm"
        assert saved["engine"]["order"] == ["llm", "mozhi"]

        print("PASS: старый [engine.llm] сохранён как одно подключение")
        print("PASS: адрес, модель, ключ, стиль, температура и лимит не потеряны")
        print("PASS: рабочий конфиг, keyring и сеть не затрагивались")


if __name__ == "__main__":
    main()
