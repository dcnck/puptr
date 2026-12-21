#!/usr/bin/env python3
"""Проверить Linux-адаптер вставки без реальной клавиатуры и clipboard.

Создаёт временный Rust-бинарник, который использует `puptr-platform` с
подменёнными `wl-copy` и `hyprctl`. Проверяется: точный многострочный текст
попадает в буфер, отправляется ровно один Ctrl+V, а ошибка диспетчера не
превращается в успех и не повторяется.
"""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
CARGO = os.environ.get("CARGO") or shutil.which("cargo") or "cargo"
root = Path(tempfile.mkdtemp(prefix="puptr-insertion-"))
(root / "src").mkdir()
(root / "bin").mkdir()

(root / "Cargo.toml").write_text(
    f"""[package]
name = "puptr-insertion-probe"
version = "0.0.0"
edition = "2024"
[dependencies]
puptr-platform = {{ path = "{ROOT / 'crates/platform'}" }}
""",
    encoding="utf-8",
)
(root / "src/main.rs").write_text(
    r'''
use puptr_platform::{Linux, Platform, can_paste_text};

fn main() {
    let platform = Linux::new();
    for text in ["a\u{8}b", "a\u{1b}b", "a\0b"] {
        assert!(!can_paste_text(text));
    }
    assert!(!std::path::Path::new(&std::env::var("PROBE_KEYS").unwrap()).exists());

    let text = "  Paragraph\r\n\r\n* First\n\t* Second\n  ";
    platform.clipboard_set(text).unwrap();
    if std::env::var_os("PROBE_DISPATCH_FAIL").is_some() {
        assert!(platform.paste().is_err());
    } else {
        platform.paste().unwrap();
    }
}
''',
    encoding="utf-8",
)
(root / "bin/hyprctl").write_text(
    '''#!/usr/bin/env python3
import json, os, sys
with open(os.environ["PROBE_KEYS"], "a", encoding="utf-8") as f:
    f.write(json.dumps(sys.argv[1:]) + "\\n")
print("send_shortcut: window not found" if "PROBE_DISPATCH_FAIL" in os.environ else "ok")
''',
    encoding="utf-8",
)
(root / "bin/wl-copy").write_text(
    '''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
if "--clear" in args:
    Path(os.environ["PROBE_CLEARED"]).write_text("1", encoding="utf-8")
    sys.exit(0)
Path(os.environ["PROBE_CLIPBOARD"]).write_bytes(sys.stdin.buffer.read())
Path(os.environ["PROBE_COPY_ARGS"]).write_text(json.dumps(args), encoding="utf-8")
''',
    encoding="utf-8",
)
for executable in (root / "bin").iterdir():
    executable.chmod(0o755)

env = dict(os.environ)
env.setdefault("CARGO_TARGET_DIR", str(ROOT / "target"))
env.update(
    {
        "PATH": str(root / "bin") + ":" + env["PATH"],
        "CARGO_BUILD_JOBS": "2",
        "CARGO_PROFILE_DEV_DEBUG": "0",
        "PROBE_KEYS": str(root / "keys.jsonl"),
        "PROBE_CLIPBOARD": str(root / "clipboard"),
        "PROBE_COPY_ARGS": str(root / "copy-args.json"),
        "PROBE_CLEARED": str(root / "cleared"),
    }
)

def run_probe() -> None:
    subprocess.run(
        [CARGO, "run", "--quiet", "--manifest-path", str(root / "Cargo.toml")],
        env=env,
        check=True,
    )

run_probe()
assert (root / "clipboard").read_bytes() == b"  Paragraph\r\n\r\n* First\n\t* Second\n  "
assert json.loads((root / "copy-args.json").read_text()) == [
    "--type",
    "text/plain;charset=utf-8",
]
assert not (root / "cleared").exists(), "primary selection нельзя очищать после dispatch"
expected = [
    ["dispatch", "hl.dsp.send_shortcut({ mods = 'CTRL', key = 'code:55', window = 'active' })"]
]
assert [json.loads(line) for line in (root / "keys.jsonl").read_text().splitlines()] == expected

(root / "keys.jsonl").unlink()
env["PROBE_DISPATCH_FAIL"] = "1"
run_probe()
assert [json.loads(line) for line in (root / "keys.jsonl").read_text().splitlines()] == expected

print("PASS: control validation launches no process, clipboard keeps exact multiline text")
print("PASS: one native Ctrl+V only, dispatcher failures detected without retry")
print("PASS: no Enter/Tab typing, real keyboard and clipboard untouched")
print("Artifacts:", root)
