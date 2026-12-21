#!/usr/bin/env python3
"""Проверить CLI → локальный OpenAI-совместимый HTTP → stdout.

Внешние сервисы не используются. Проверяется сохранение CRLF, пустых строк,
отступов и маркеров списка, ровно один запрос, а также отказ от обрезанного
ответа LLM (`finish_reason = "length"`).
"""

import argparse
import http.server
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[2]
SOURCE = "  Абзац\r\n\r\n* Один\n\t* Два\n  "
TRANSLATED = "  Paragraph\r\n\r\n* One\n\t* Two\n  "

state = {"truncated": False}
requests = []


class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        assert self.path == "/v1/chat/completions", self.path
        requests.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
        reason = "length" if state["truncated"] else "stop"
        data = json.dumps(
            {
                "choices": [
                    {
                        "message": {"content": TRANSLATED},
                        "finish_reason": reason,
                    }
                ]
            }
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


def binary() -> Path:
    candidate = os.environ.get("PUPUTR_BIN")
    if candidate:
        path = Path(candidate)
    else:
        exe = "puptr.exe" if os.name == "nt" else "puptr"
        for name in ("debug", "release"):
            path = ROOT / "target" / name / exe
            if path.exists():
                return path
        raise SystemExit("сначала соберите: cargo build -p puptr")
    if not path.exists():
        raise SystemExit(f"бинарник не найден: {path}")
    return path


parser = argparse.ArgumentParser()
parser.add_argument("--bin", help="путь к puptr (иначе PUPUTR_BIN или target/{debug,release})")
args = parser.parse_args()
cli = Path(args.bin) if args.bin else binary()

root = Path(tempfile.mkdtemp(prefix="puptr-formatting-"))
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
thread = threading.Thread(target=server.serve_forever, daemon=True)
thread.start()
config = root / "config/puptranslate"
config.mkdir(parents=True)
(config / "config.toml").write_text(
    f"""# Старое поле намеренно проверяет совместимость: оно должно игнорироваться.
[general]
insert_mode = "type"
[engine]
default = "llm"
order = ["llm"]
[engine.llm]
base_url = "http://127.0.0.1:{server.server_port}/v1"
model = "layout-test"
api_key_env = ""
prompt = "Добавляй уместные эмодзи."
temperature = 0.8
max_tokens = 512
""",
    encoding="utf-8",
)
env = dict(
    os.environ,
    XDG_CONFIG_HOME=str(root / "config"),
    PUPTR_CONFIG_DIR=str(config),
)
command = [
    str(cli),
    "translate",
    "--from",
    "ru",
    "--to",
    "en",
    "--engine",
    "llm",
]

try:
    result = subprocess.run(
        command,
        input=SOURCE.encode(),
        capture_output=True,
        env=env,
        timeout=15,
        check=True,
    )
    assert result.stdout == (TRANSLATED + "\n").encode(), repr(result.stdout)

    state["truncated"] = True
    truncated = subprocess.run(
        command,
        input=SOURCE.encode(),
        capture_output=True,
        env=env,
        timeout=15,
    )
finally:
    server.shutdown()
    server.server_close()
    thread.join()

assert len(requests) == 2, requests
assert requests[0]["messages"][1]["content"] == SOURCE
assert "пустые строки, отступы, маркеры" in requests[0]["messages"][0]["content"]
assert "Добавляй уместные эмодзи." in requests[0]["messages"][0]["content"]
assert requests[0]["temperature"] == 0.8
assert requests[0]["max_tokens"] == 512
assert truncated.returncode != 0, truncated
assert truncated.stdout == b"", truncated.stdout
assert "обрезан" in truncated.stderr.decode(errors="replace"), truncated.stderr

(root / "request.json").write_text(
    json.dumps(requests[0], ensure_ascii=False, indent=2), encoding="utf-8"
)
(root / "result.txt").write_bytes(result.stdout)
print("PASS: CLI preserves stdin, CRLF, blank lines, list markers and indentation end to end")
print("PASS: exactly one local HTTP request per translation, no external provider")
print("PASS: custom instruction, temperature and max_tokens reach the provider")
print("PASS: truncated LLM answer is rejected and does not reach stdout")
print("Artifacts:", root)
