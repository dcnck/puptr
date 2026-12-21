#!/usr/bin/env python3
"""Ручная проверка полного пути `smart` в изолированном Qt-поле.

Поднимает вложенный Hyprland, Qt-поле и виртуальную клавиатуру, отвечает на
IPC заглушкой и проверяет, что Ctrl+V заменяет весь выделенный многострочный
текст. Рабочий чат, буфер и настройки не затрагиваются.

Зависимости: Hyprland, Qt6 Widgets, g++, wayland-scanner, wayland-protocols,
wl-clipboard, pkg-config, xkbcommon. В CI не выполняется.
"""

import json
import http.server
import os
from pathlib import Path
import selectors
import shlex
import shutil
import socket
import struct
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = Path(__file__).resolve().parent / "fixtures"


def require(name: str) -> str:
    found = shutil.which(name)
    if not found:
        raise SystemExit(f"не найден {name}; см. scripts/smoke/README.md")
    return found


def binary() -> Path:
    candidate = os.environ.get("PUPUTR_BIN")
    if candidate:
        return Path(candidate)
    for name in ("debug", "release"):
        path = ROOT / "target" / name / "puptr"
        if path.exists():
            return path
    raise SystemExit("сначала соберите: cargo build -p puptr")


def protocol_xml() -> Path:
    candidates = []
    try:
        data = subprocess.check_output(
            ["pkg-config", "--variable=pkgdatadir", "wayland-protocols"],
            text=True,
        ).strip()
        candidates.append(
            Path(data)
            / "unstable/virtual-keyboard/virtual-keyboard-unstable-v1.xml"
        )
    except (subprocess.CalledProcessError, FileNotFoundError):
        pass
    candidates.extend(
        [
            Path(
                "/usr/share/wayland-protocols/unstable/virtual-keyboard/"
                "virtual-keyboard-unstable-v1.xml"
            ),
            Path(
                "/usr/share/wayland-protocols/stable/virtual-keyboard/"
                "virtual-keyboard-unstable-v1.xml"
            ),
        ]
    )
    for path in candidates:
        if path.exists():
            return path
    # Запасной путь для машин, где XML не установлен системным пакетом.
    for path in Path.home().glob(
        ".cargo/registry/src/*/wayland-protocols-misc-*/protocols/"
        "virtual-keyboard-unstable-v1.xml"
    ):
        return path
    raise SystemExit("не найден virtual-keyboard-unstable-v1.xml")


hyprland = require("Hyprland")
wayland_scanner = require("wayland-scanner")
gxx = require("g++")
cc = require("cc")
require("wl-paste")
cli = binary()

# Длинный signature Hyprland вместе с /tmp/opencode упирается в 108 байт
# Unix-сокета. Не добавляем лишний префикс к приватному runtime-пути.
root = Path(tempfile.mkdtemp(prefix=""))
runtime = root
config = root / "hyprland.lua"
config.write_text(
    'hl.monitor({ output = "HEADLESS-1", mode = "1280x720@60", '
    'position = "0x0", scale = 1 })\n',
    encoding="utf-8",
)

qt_flags = shlex.split(
    subprocess.check_output(["pkg-config", "--cflags", "--libs", "Qt6Widgets"], text=True)
)
subprocess.run(
    [
        gxx,
        "-std=c++17",
        "-fPIC",
        str(FIXTURES / "qt_editor.cpp"),
        "-o",
        str(root / "editor"),
        *qt_flags,
    ],
    check=True,
)

xml = protocol_xml()
subprocess.run(
    [wayland_scanner, "client-header", str(xml), str(root / "virtual-keyboard.h")],
    check=True,
)
subprocess.run(
    [wayland_scanner, "private-code", str(xml), str(root / "virtual-keyboard.c")],
    check=True,
)
wayland_flags = shlex.split(
    subprocess.check_output(
        ["pkg-config", "--cflags", "--libs", "wayland-client", "xkbcommon"],
        text=True,
    )
)
subprocess.run(
    [
        cc,
        f"-I{root}",
        str(FIXTURES / "keyboard_helper.c"),
        str(root / "virtual-keyboard.c"),
        "-o",
        str(root / "keyboard"),
        *wayland_flags,
    ],
    check=True,
)

parent_display = Path(os.environ["WAYLAND_DISPLAY"])
if not parent_display.is_absolute():
    parent_display = Path(os.environ["XDG_RUNTIME_DIR"]) / parent_display
env = dict(
    os.environ,
    XDG_RUNTIME_DIR=str(runtime),
    XDG_CONFIG_HOME=str(root / "config"),
    XDG_CACHE_HOME=str(root / "cache"),
    WAYLAND_DISPLAY=str(parent_display),
    HYPRLAND_NO_SD_NOTIFY="1",
    HYPRLAND_NO_SD_VARS="1",
    QT_QPA_PLATFORM="wayland",
)
env.pop("HYPRLAND_INSTANCE_SIGNATURE", None)
env.pop("DISPLAY", None)

bin_dir = root / "bin"
bin_dir.mkdir()
notify = bin_dir / "notify-send"
notify.write_text(
    '#!/usr/bin/env python3\n'
    "import json, os, sys\n"
    'with open(os.environ["PROBE_NOTIFICATIONS"], "a", encoding="utf-8") as f:\n'
    '    f.write(json.dumps(sys.argv[1:]) + "\\n")\n',
    encoding="utf-8",
)
notify.chmod(0o755)
env["PATH"] = str(bin_dir) + ":" + env["PATH"]
env["PROBE_NOTIFICATIONS"] = str(root / "notifications")
env["PROBE_INSPECT_FILE"] = str(root / "inspect")

single = os.environ.get("PROBE_SINGLE_LINE")
source = "Original draft" if single else "Original draft\n\n* First\n* Second"
source = os.environ.get("PROBE_SOURCE_TEXT", source)
translated = "Translated draft" if single else "Translated paragraph\n\n* One\n* Two"
translated = os.environ.get("PROBE_TRANSLATED_TEXT", translated)
env["PROBE_SOURCE"] = source
prefix = "UNCHANGED BEFORE: " if os.environ.get("PROBE_PARTIAL") else ""
suffix = " :UNCHANGED AFTER" if os.environ.get("PROBE_PARTIAL") else ""
env["PROBE_PREFIX"] = prefix
env["PROBE_SUFFIX"] = suffix
if os.environ.get("PROBE_PARTIAL"):
    env["PROBE_PARTIAL"] = "1"
cfg_dir = root / "config/puptranslate"
cfg_dir.mkdir(parents=True)
real_daemon = bool(os.environ.get("PROBE_REAL_DAEMON"))
http_server = None
http_thread = None
http_requests = []
if real_daemon:
    class Provider(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            http_requests.append((self.path, body))
            data = json.dumps({"choices": [{"message": {"content": translated}, "finish_reason": "stop"}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, *args):
            pass

    http_server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    http_thread = threading.Thread(target=http_server.serve_forever, daemon=True)
    http_thread.start()
    (cfg_dir / "config.toml").write_text(f'''[general]
native_lang = "ru"
compose_lang = "en"
read_lang = "ru"
[engine]
default = "llm"
order = ["llm"]
[engine.llm]
active = "local-test"
[engine.llm.connections.local-test]
provider = "custom"
base_url = "http://127.0.0.1:{http_server.server_port}/v1"
model = "isolated-test"
auth = "none"
''', encoding="utf-8")
    env.update(NO_PROXY="*", no_proxy="*")
else:
    (cfg_dir / "config.toml").write_text(
        '[general]\ncompose_lang = "en"\nread_lang = "en"\n', encoding="utf-8"
    )

logfile = (root / "hyprland.log").open("w")
compositor = subprocess.Popen(
    [hyprland, "--config", str(config)],
    env=env,
    stdout=logfile,
    stderr=subprocess.STDOUT,
)
editor = None
keyboard = None
daemon = None
daemon_log = None
try:
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if compositor.poll() is not None:
            raise RuntimeError((root / "hyprland.log").read_text()[-12000:])
        sockets = [
            path for path in runtime.glob("wayland-*") if not path.name.endswith(".lock")
        ]
        signatures = list((runtime / "hypr").glob("*"))
        if sockets and signatures and (signatures[0] / ".socket2.sock").exists():
            assert len(os.fsencode(str(signatures[0] / ".socket2.sock"))) < 108
            env["WAYLAND_DISPLAY"] = str(sockets[0])
            env["HYPRLAND_INSTANCE_SIGNATURE"] = signatures[0].name
            break
        time.sleep(0.05)
    else:
        raise RuntimeError(
            "private compositor not ready: "
            + (root / "hyprland.log").read_text()[-6000:]
        )
    assert Path(env["WAYLAND_DISPLAY"]).parent == runtime

    keyboard = subprocess.Popen(
        [str(root / "keyboard")],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
    )
    assert keyboard.stdout.readline().strip() == b"ready"
    editor = subprocess.Popen(
        [str(root / "editor")],
        env=env,
        stdout=subprocess.PIPE,
        stderr=(root / "qt.log").open("w"),
    )
    selector = selectors.DefaultSelector()
    selector.register(editor.stdout, selectors.EVENT_READ)
    pending = b""
    observed = []

    def wait_event(kind, timeout=6, expected_text=None):
        global pending
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            while b"\n" in pending:
                line, pending = pending.split(b"\n", 1)
                event = json.loads(line)
                observed.append(event)
                if event["event"] == kind and (
                    expected_text is None or event.get("text") == expected_text
                ):
                    return event
            if not selector.select(max(0, deadline - time.monotonic())):
                break
            part = os.read(editor.stdout.fileno(), 65536)
            if not part:
                break
            pending += part
        raise RuntimeError(
            "missing " + kind + "; qt log: " + (root / "qt.log").read_text()
        )

    ready = wait_event("ready")
    assert ready["focus"]
    keyboard.stdin.write(b"select\n")
    keyboard.stdin.flush()
    assert keyboard.stdout.readline().strip() == b"done"
    # Qt публикует primary selection после события ввода.
    wait_event("key")
    deadline = time.monotonic() + 4
    while time.monotonic() < deadline:
        selection = subprocess.run(["wl-paste", "--primary", "--no-newline"],
                                   env=env, capture_output=True, timeout=2)
        if selection.returncode == 0 and selection.stdout.decode() == source:
            break
        time.sleep(0.05)
    else:
        raise RuntimeError("Qt не опубликовал ожидаемое выделение в приватном primary")
    if os.environ.get("PROBE_RUSSIAN"):
        keyboard.stdin.write(b"ru\n")
        keyboard.stdin.flush()
        assert keyboard.stdout.readline().strip() == b"done"
    if os.environ.get("PROBE_HOLD_ALT"):
        keyboard.stdin.write(
            b"ru-alt\n" if os.environ.get("PROBE_RUSSIAN") else b"alt\n"
        )
        keyboard.stdin.flush()
        assert keyboard.stdout.readline().strip() == b"done"

    listener = None
    if real_daemon:
        daemon_binary = Path(os.environ.get("PUPUTR_DAEMON", cli.with_name("puptr-daemon"))).resolve()
        daemon_log = (root / "daemon.log").open("w")
        daemon = subprocess.Popen([str(daemon_binary)], env=env, stdout=daemon_log, stderr=subprocess.STDOUT)
        deadline = time.monotonic() + 8
        while not (runtime / "puptr.sock").exists():
            if daemon.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError("private daemon failed: " + (root / "daemon.log").read_text())
            time.sleep(0.01)
    else:
        listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        listener.bind(str(runtime / "puptr.sock"))
        listener.listen(1)
        listener.settimeout(8)

    def recv_exact(conn, size):
        out = b""
        while len(out) < size:
            part = conn.recv(size - len(out))
            if not part:
                raise RuntimeError("unexpected IPC EOF")
            out += part
        return out

    def respond():
        with listener.accept()[0] as conn:
            size = struct.unpack(">I", recv_exact(conn, 4))[0]
            request = json.loads(recv_exact(conn, size))
            assert request == {"kind": "smart", "text": source}, request
            reply = json.dumps(
                {
                    "status": "smart",
                    "translated": translated,
                    "native": True,
                    "target": "en",
                    "source": "ru",
                }
            ).encode()
            conn.sendall(struct.pack(">I", len(reply)) + reply)

    worker = None
    if listener is not None:
        worker = threading.Thread(target=respond, daemon=True)
        worker.start()
    result = subprocess.run(
        [str(cli), "smart"], env=env, capture_output=True, timeout=10
    )
    if worker is not None:
        worker.join(timeout=1)
        listener.close()
    if result.returncode != 0:
        raise RuntimeError(result.stderr.decode(errors="replace"))

    changed = wait_event("text", expected_text=prefix + translated + suffix)
    assert changed["text"] == prefix + translated + suffix, changed
    (root / "inspect").touch()
    final_state = wait_event("state")
    assert final_state["text"] == prefix + translated + suffix, final_state
    assert not any(event.get("event") == "key" and event.get("key") in [0x01000004, 0x01000005, 0x01000001]
                   for event in observed), "Enter/Return/Tab не должны посылаться"
    if real_daemon:
        assert len(http_requests) == 1, http_requests
        path, body = http_requests[0]
        assert path == "/v1/chat/completions", path
        assert body["messages"][1]["content"] == source, body
        assert "«en»" in body["messages"][0]["content"], body
        print("PASS: actual daemon detects Russian, selects English and makes exactly one local HTTP request")
    print("PASS: real Ctrl+V replaces the selected multiline text in a private Qt editor")
    print("PASS: private compositor and local provider/stub used; no real chat, clipboard or settings touched")
finally:
    if daemon is not None:
        daemon.terminate()
        daemon.wait(timeout=5)
    if daemon_log is not None:
        daemon_log.close()
    if http_server is not None:
        http_server.shutdown()
        http_server.server_close()
        http_thread.join(timeout=5)
    if keyboard is not None and keyboard.poll() is None:
        keyboard.stdin.close()
        keyboard.wait(timeout=5)
    if editor is not None and editor.poll() is None:
        editor.terminate()
        editor.wait(timeout=5)
    compositor.terminate()
    try:
        compositor.wait(timeout=8)
    except subprocess.TimeoutExpired:
        compositor.kill()
        compositor.wait()
    logfile.close()
    print("Artifacts:", root)
