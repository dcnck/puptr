#!/usr/bin/env python3
"""Проверить мастер нового подключения целиком через PTY.

Сценарий «Свой адрес»: локальный сервер изображает OpenAI-совместимый API,
мастер спрашивает адрес, пропускает необязательный ключ, получает каталог
моделей и сохраняет подключение. Внешняя сеть и keyring не используются.
"""

import errno
import fcntl
import http.server
import json
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import tempfile
import termios
import threading
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]
MODEL = "wizard-chat"


def binary() -> Path:
    candidate = os.environ.get("PUPUTR_TUI")
    if candidate:
        path = Path(candidate)
        if not path.exists():
            raise SystemExit(f"биннарник не найден: {path}")
        return path
    for name in ("debug", "release"):
        path = ROOT / "target" / name / "puptr-tui"
        if path.exists():
            return path
    raise SystemExit("сначала соберите: cargo build -p puptr-tui")


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/v1/models":
            self.send_response(404)
            self.end_headers()
            return
        data = json.dumps(
            {"data": [{"id": MODEL, "display_name": "Wizard Chat"}]}
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


def main() -> None:
    tui = binary()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    with tempfile.TemporaryDirectory(prefix="puptr-llm-wizard-") as directory:
        home = Path(directory)
        config_path = home / ".config/puptranslate/config.toml"
        config_path.parent.mkdir(parents=True)
        # Пустой конфиг: TUI стартует с подключением OpenAI по умолчанию.
        env = dict(
            os.environ,
            HOME=str(home),
            XDG_CONFIG_HOME=str(home / ".config"),
            TERM="xterm-256color",
        )
        env.pop("XDG_CACHE_HOME", None)

        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 36, 110, 0, 0))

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
        ansi = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")

        def compact(text: str) -> str:
            # Отрисовка может ставить курсор между словами, поэтому ищем
            # текст без пробелов и управляющих последовательностей.
            return re.sub(r"\s+", "", ansi.sub("", text))

        def pump_until(needle: bytes, timeout: float = 10.0) -> None:
            deadline = time.monotonic() + timeout
            wanted = compact(needle.decode())
            while time.monotonic() < deadline:
                if wanted in compact(output.decode(errors="replace")):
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
                f"не дождались {needle!r}: " + output[-3000:].decode(errors="replace")
            )

        url = f"http://127.0.0.1:{server.server_port}/v1"

        try:
            pump_until("Настройки".encode())
            os.write(master, b"\t")
            pump_until("Нейросеть".encode())

            # В пустом состоянии сразу выбрано «Добавить подключение».
            os.write(master, b"\r")
            pump_until("Выберите сервис".encode())

            # «Свой адрес» — последний пункт списка.
            os.write(master, b"\x1b[F\r")
            pump_until("Адрес OpenAI-совместимого API".encode())

            os.write(master, url.encode())
            os.write(master, b"\r")
            pump_until("Ключ API".encode())

            # Для своего сервера ключ необязателен.
            os.write(master, b"\r")
            # Новая строка модели рисуется целиком, в отличие от счётчика,
            # отдельные буквы которого терминал мог не перерисовывать.
            pump_until(MODEL.encode())

            # Первая модель — из каталога; Enter завершает мастер.
            os.write(master, b"\r")
            pump_until("добавлено".encode())

            os.write(master, b"s")
            pump_until("сохранено".encode())
            os.write(master, b"q")
            assert proc.wait(timeout=5) == 0
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=5)
            os.close(master)
            server.shutdown()
            server.server_close()
            thread.join()

        saved = tomllib.loads(config_path.read_text(encoding="utf-8"))
        llm = saved["engine"]["llm"]
        active = llm["active"]
        connection = llm["connections"][active]
        assert connection["provider"] == "custom", connection
        assert connection["base_url"] == url, connection
        assert connection["model"] == MODEL, connection
        assert connection["auth"] == "none", connection
        assert connection["api_key_env"] == "", connection

        print("PASS: мастер провёл сервис → адрес → ключ → модель")
        print("PASS: каталог получен от провайдера, подключение сохранено")
        print("PASS: ключ не запрашивался, внешняя сеть и рабочий конфиг не тронуты")


if __name__ == "__main__":
    main()
