#!/usr/bin/env python3
"""Проверить вкладку «Нейросеть»: каталог моделей и выбор без ручного ввода.

Локальный HTTP-сервер изображает OpenAI-совместимый `/v1/models`. Настоящий
TUI в PTY открывает вкладку, получает список в фоне и сохраняет выбранную
модель. Внешняя сеть, keyring и рабочий конфиг не затрагиваются.
"""

import errno
import fcntl
import http.server
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import tempfile
import termios
import threading
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]
MODEL = "test-chat"
DISPLAY = "Test Chat"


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


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/v1/models":
            self.send_response(404)
            self.end_headers()
            return
        data = json.dumps(
            {"data": [{"id": MODEL, "display_name": DISPLAY}]}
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

    with tempfile.TemporaryDirectory(prefix="puptr-llm-models-") as directory:
        home = Path(directory)
        config_path = home / ".config/puptranslate/config.toml"
        config_path.parent.mkdir(parents=True)
        config_path.write_text(
            f"""\
[engine.llm]
active = "test"

[engine.llm.connections.test]
label = "Local test"
provider = "custom"
base_url = "http://127.0.0.1:{server.server_port}/v1"
wire = "chat"
model = "old-model"
auth = "none"
api_key_env = ""
""",
            encoding="utf-8",
        )

        env = dict(
            os.environ,
            HOME=str(home),
            XDG_CONFIG_HOME=str(home / ".config"),
            TERM="xterm-256color",
        )
        env.pop("XDG_CACHE_HOME", None)

        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 34, 110, 0, 0))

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

        def pump_until(needle: bytes, timeout: float = 8.0) -> None:
            deadline = time.monotonic() + timeout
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
                f"не дождались {needle!r}: " + output[-2500:].decode(errors="replace")
            )

        try:
            pump_until("Настройки".encode())
            os.write(master, b"\t")
            pump_until("Нейросеть".encode())
            # Каталог приходит в фоне; статус меняется на «1 модель».
            pump_until("1 модель".encode(), timeout=10)

            # Активное подключение → Добавить → Удалить → Состояние → Модель.
            for _ in range(4):
                os.write(master, b"\x1b[B")
            os.write(master, b"\r")
            # Список открылся и содержит и наши модели, и ручной ввод.
            pump_until("Ввести вручную".encode())

            # Текущая модель идёт первой, выбранная провайдером — второй.
            os.write(master, b"\x1b[B")
            os.write(master, b"\r")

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
        connection = saved["engine"]["llm"]["connections"]["test"]
        assert connection["model"] == MODEL, connection
        assert connection["auth"] == "none"

        print("PASS: TUI получил каталог моделей от провайдера в фоне")
        print("PASS: модель выбрана из списка и сохранена без ручного ввода")
        print("PASS: внешняя сеть, keyring и рабочий конфиг не затрагивались")


if __name__ == "__main__":
    main()
