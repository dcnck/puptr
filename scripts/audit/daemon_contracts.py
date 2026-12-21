#!/usr/bin/env python3
"""Контрактный аудит настоящего демона, без внешних API и рабочего окружения.

Не xfail: нарушение контракта оставляет ненулевой exit code.
Проверяем IPC и наблюдаемые HTTP-запросы, не внутреннее устройство демона.
"""

import http.server
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import threading
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]


class Provider(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        with self.server.lock:
            self.server.requests.append(
                {"path": self.path, "auth": self.headers.get("Authorization"), "body": body}
            )
            status, response = self.server.reply
        data = response if isinstance(response, bytes) else json.dumps(response).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


def completion(reason="stop", text="  Ready 🙂\r\n\r\n* item\n  ", **fields):
    return {"choices": [{"message": {"role": "assistant", "content": text, **fields},
                         "finish_reason": reason}]}


class DaemonContracts(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.root = Path(tempfile.mkdtemp(prefix="puptr-daemon-audit-"))
        print("Artifacts:", cls.root, flush=True)
        cls.runtime = cls.root / "runtime"
        cls.runtime.mkdir(mode=0o700)
        cls.config = cls.root / "config/puptranslate/config.toml"
        cls.config.parent.mkdir(parents=True)
        cls.stamp = time.time_ns()
        cls.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider)
        cls.server.lock = threading.Lock()
        cls.server.requests = []
        cls.server.reply = (200, completion())
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()
        cls.addClassCleanup(cls.thread.join)
        cls.addClassCleanup(cls.server.server_close)
        cls.addClassCleanup(cls.server.shutdown)
        cls.write_config()
        env = dict(os.environ, XDG_CONFIG_HOME=str(cls.root / "config"),
                   XDG_RUNTIME_DIR=str(cls.runtime), NO_PROXY="*", no_proxy="*",
                   DBUS_SESSION_BUS_ADDRESS="unix:path=" + str(cls.root / "no-bus"),
                   PUPTR_AUDIT_KEY_A="audit-A", PUPTR_AUDIT_KEY_B="audit-B")
        cls.log = (cls.root / "daemon.log").open("wb")
        cls.addClassCleanup(cls.log.close)
        binary = Path(os.environ.get("PUPUTR_DAEMON", ROOT / "target/debug/puptr-daemon"))
        cls.process = subprocess.Popen([str(binary.resolve())], env=env,
                                       stdout=cls.log, stderr=subprocess.STDOUT)
        cls.addClassCleanup(cls.stop_daemon)
        deadline = time.monotonic() + 10
        while True:
            try:
                if cls.call({"kind": "ping"})["status"] == "pong":
                    break
            except (FileNotFoundError, ConnectionRefusedError):
                if cls.process.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError((cls.root / "daemon.log").read_text())
                time.sleep(0.01)

    @classmethod
    def stop_daemon(cls):
        cls.process.terminate()
        try:
            cls.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            cls.process.kill()  # Только дочерний изолированный тестовый демон.
            cls.process.wait(timeout=5)

    @classmethod
    def write_config(cls, prompt="Style A", temperature=0.2, limit=512,
                     active="a", model="model-a"):
        text = f'''[engine]
default = "llm"
order = ["llm"]
[engine.llm]
active = {json.dumps(active)}
prompt = {json.dumps(prompt, ensure_ascii=False)}
temperature = {temperature}
max_tokens = {limit}
[engine.llm.connections.a]
provider = "custom"
label = "Audit A"
base_url = "http://127.0.0.1:{cls.server.server_port}/a/v1"
model = {json.dumps(model)}
auth = "environment"
api_key_env = "PUPTR_AUDIT_KEY_A"
[engine.llm.connections.b]
provider = "custom"
label = "Audit B"
base_url = "http://127.0.0.1:{cls.server.server_port}/b/v1"
model = "model-b"
auth = "environment"
api_key_env = "PUPTR_AUDIT_KEY_B"
'''
        cls.replace_config(text)

    @classmethod
    def replace_config(cls, text):
        temporary = cls.config.with_suffix(".new")
        temporary.write_text(text, encoding="utf-8")
        # Явно меняем mtime, без вероятностных sleep между сохранениями.
        cls.stamp += 1_000_000_000
        os.utime(temporary, ns=(cls.stamp, cls.stamp))
        temporary.replace(cls.config)

    @classmethod
    def call(cls, request):
        data = json.dumps(request).encode()
        with socket.socket(socket.AF_UNIX) as stream:
            stream.settimeout(5)
            stream.connect(str(cls.runtime / "puptr.sock"))
            stream.sendall(struct.pack(">I", len(data)) + data)

            def read_exact(size):
                result = b""
                while len(result) < size:
                    chunk = stream.recv(size - len(result))
                    if not chunk:
                        raise EOFError("демон оборвал ответ")
                    result += chunk
                return result

            length = struct.unpack(">I", read_exact(4))[0]
            if not 0 < length <= 1024 * 1024:
                raise AssertionError(f"недопустимый размер ответа: {length}")
            return json.loads(read_exact(length))

    def setUp(self):
        self.write_config()
        with self.server.lock:
            self.server.requests.clear()
            self.server.reply = (200, completion())

    def tearDown(self):
        (self.root / (self._testMethodName + ".http.json")).write_text(
            json.dumps(self.requests(), ensure_ascii=False, indent=2), encoding="utf-8")

    def translate(self, text="Исходник", **options):
        return self.call(dict(kind="translate", text=text, **{"from": "ru"}, to="en", **options))

    def reply(self, body, status=200):
        with self.server.lock:
            self.server.reply = status, body

    def requests(self):
        with self.server.lock:
            return list(self.server.requests)

    def test_exact_text_and_cache(self):
        source = "  Привет 🙂\r\n\r\n* Один\n\t* Два\n  "
        first = self.translate(source)
        self.assertEqual(first["status"], "ok", first)
        self.assertEqual(first["text"], completion()["choices"][0]["message"]["content"])
        self.assertEqual(first["engine"], "llm")
        self.assertEqual(self.translate(source), first)
        requests = self.requests()
        self.assertEqual(len(requests), 1, "повтор не должен идти в сеть")
        self.assertEqual(requests[0]["body"]["messages"][1], {"role": "user", "content": source})

    def test_saved_style_temperature_limit_and_model_invalidate_cache(self):
        cases = [dict(prompt="Обязательно добавь один эмодзи 🙂"),
                 dict(temperature=0.8), dict(limit=2048), dict(model="model-new")]
        for index, edit in enumerate(cases, 1):
            with self.subTest(edit=edit):
                self.write_config()
                self.reply(completion(text="Before edit"))
                source = f"style-test-{index}"
                self.assertEqual(self.translate(source).get("text"), "Before edit")
                before = len(self.requests())
                self.write_config(**edit)
                self.reply(completion(text=f"answer-{index}"))
                response = self.translate(source)
                self.assertEqual(response.get("text"), f"answer-{index}", response)
                requests = self.requests()
                self.assertEqual(len(requests), before + 1, "после сохранения нужен новый запрос")
                body = requests[-1]["body"]
                self.assertIn(edit.get("prompt", "Style A"), body["messages"][0]["content"])
                self.assertEqual(body["temperature"], edit.get("temperature", 0.2))
                self.assertEqual(body["max_tokens"], edit.get("limit", 512))
                self.assertEqual(body["model"], edit.get("model", "model-a"))

    def test_active_connection_is_the_only_recipient(self):
        for active, model, key in [("a", "model-a", "audit-A"), ("b", "model-b", "audit-B")]:
            self.write_config(active=active)
            self.assertEqual(self.translate()["status"], "ok")
            request = self.requests()[-1]
            self.assertEqual(request["path"], f"/{active}/v1/chat/completions")
            self.assertEqual(request["auth"], f"Bearer {key}")
            self.assertEqual(request["body"]["model"], model)
        self.assertEqual(len(self.requests()), 2, "не должно быть параллельной рассылки")

    def test_http_failures_are_not_cached_or_leaked(self):
        for status in [401, 403, 429, 500, 503]:
            with self.subTest(status=status):
                self.reply({"error": "PRIVATE-TEXT audit-A"}, status)
                source = f"http-{status}"
                response = self.translate(source)
                self.assertEqual(response["status"], "error", response)
                self.assertNotIn("PRIVATE-TEXT", str(response))
                self.assertNotIn("audit-A", str(response))
                self.reply(completion(text="Recovered"))
                self.assertEqual(self.translate(source).get("text"), "Recovered")
        self.assertEqual(len(self.requests()), 10, "ошибки нельзя кэшировать или повторять молча")

    def test_invalid_payloads_are_not_translations(self):
        for index, body in enumerate([b"not JSON", {}, {"choices": []},
                                      completion(text=" \r\n\t "), completion(text=None)]):
            with self.subTest(body=body):
                self.reply(body)
                self.assertEqual(self.translate(f"bad-{index}")["status"], "error")

    def test_incomplete_answers_never_become_success_or_cache_entries(self):
        for reason in ["length", "content_filter", "tool_calls", "function_call", "unknown"]:
            with self.subTest(reason=reason):
                self.reply(completion(reason=reason, text="partial answer"))
                source = f"unfinished-{reason}"
                response = self.translate(source)
                with self.subTest(check="must reject"):
                    self.assertEqual(response["status"], "error", response)
                self.reply(completion(text="Complete"))
                with self.subTest(check="must not cache"):
                    self.assertEqual(self.translate(source).get("text"), "Complete")

    def test_tool_call_mixed_with_text_is_not_a_translation(self):
        self.reply(completion(text="I'll call a tool", tool_calls=[
            {"id": "call-1", "type": "function", "function": {"name": "translate", "arguments": "{}"}}
        ]))
        response = self.translate()
        self.assertEqual(response["status"], "error", response)

    def test_invalid_config_keeps_last_good_profile(self):
        self.assertEqual(self.translate("before")["status"], "ok")
        self.replace_config("[engine\ninvalid TOML")
        response = self.translate("after")
        self.assertEqual(response["status"], "ok", response)
        self.assertEqual(self.requests()[-1]["body"]["model"], "model-a")
        self.write_config(model="repaired")
        self.assertEqual(self.translate("after")["status"], "ok")
        self.assertEqual(self.requests()[-1]["body"]["model"], "repaired")

    def test_explicit_unknown_engine_does_not_send_text_elsewhere(self):
        response = self.translate(engine="nonexistent")
        self.assertEqual(response["status"], "error", response)
        self.assertEqual(self.requests(), [])

    def test_empty_input_does_not_call_provider(self):
        self.assertEqual(self.translate(" \r\n\t ")["status"], "error")
        self.assertEqual(self.requests(), [])

    def test_recall_never_calls_provider_and_cannot_auto_insert(self):
        first = self.call({"kind": "smart", "text": "Это русская фраза для проверки перевода."})
        self.assertEqual(first["status"], "smart", first)
        self.assertTrue(first["native"], first)
        token = first["recall_token"]
        self.assertTrue(token)
        self.assertEqual(len(self.requests()), 1)
        self.reply({"error": "offline"}, 503)
        cached = self.call({"kind": "recall", "token": token})
        self.assertEqual(cached["translated"], first["translated"])
        self.assertEqual(cached["engine"], first["engine"])
        self.assertFalse(cached["native"], "кэш повтора показывается только облачком")
        self.assertEqual(len(self.requests()), 1, "Recall не имеет сетевого фолбэка")
        self.write_config(model="changed-model")
        self.assertEqual(self.call({"kind": "recall", "token": token})["status"], "cache_miss")
        self.assertEqual(len(self.requests()), 1)

    def test_recall_expires_without_network(self):
        first = self.call({"kind": "smart", "text": "Это ещё одна русская фраза для проверки кэша."})
        self.assertEqual(first["status"], "smart", first)
        time.sleep(8.1)
        self.assertEqual(self.call({"kind": "recall", "token": first["recall_token"]})["status"], "cache_miss")
        self.assertEqual(len(self.requests()), 1)

    def test_unknown_recall_does_not_send_text_anywhere(self):
        self.assertEqual(self.call({"kind": "recall", "token": "not-a-real-token"})["status"], "cache_miss")
        self.assertEqual(self.requests(), [])

    def test_ambiguous_word_is_translated_but_not_auto_inserted(self):
        first = self.call({"kind": "smart", "text": "ок"})
        self.assertEqual(first["status"], "smart", first)
        self.assertFalse(first["native"], "неопределённость — не разрешение на автовставку")
        self.assertEqual(first["target"], "en", "вместо перевода ru→ru предлагается compose-направление")
        self.assertEqual(len(self.requests()), 1)

    def test_oversized_frame_does_not_crash_daemon(self):
        with socket.socket(socket.AF_UNIX) as stream:
            stream.settimeout(5)
            stream.connect(str(self.runtime / "puptr.sock"))
            stream.sendall(struct.pack(">I", 1024 * 1024 + 1))
            self.assertEqual(stream.recv(1), b"")
        self.assertEqual(self.call({"kind": "ping"})["status"], "pong")
        self.assertEqual(self.requests(), [])


if __name__ == "__main__":
    unittest.main(verbosity=2)
