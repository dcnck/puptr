#!/usr/bin/env python3
"""Аудит последних изменений: настоящие функции CLI с подставной платформой.

Исходник CLI копируется без правок в отдельный временный crate, к нему
добавляются тесты. Это позволяет проверить приватные функции, не меняя
рабочую реализацию. Отказы контрактов дают ненулевой exit code, без xfail.
"""

import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
root = Path(tempfile.mkdtemp(prefix="puptr-interaction-audit-"))
(root / "src").mkdir()
(root / "runtime").mkdir(mode=0o700)
(root / "home").mkdir()
(root / "bin").mkdir()
# Единственный тест Linux-адаптера использует заглушку, которая не читает
# stdin. Она завершится сама через 5 с: реальный clipboard не затрагивается.
copy_stub = root / "bin/wl-copy"
copy_stub.write_text(f"#!{sys.executable}\nimport os, time\nfrom pathlib import Path\nPath(os.environ['AUDIT_COPY_PID']).write_text(str(os.getpid()))\ntime.sleep(5)\n", encoding="utf-8")
copy_stub.chmod(0o755)

# Наследуем реальные зависимости и версии CLI, не придумывая отдельную
# упрощённую реализацию проверяемых функций.
workspace = (ROOT / "Cargo.toml").read_text()
inherited = workspace[workspace.index("[workspace.package]"):workspace.index("[profile.release]")]
manifest = (ROOT / "crates/cli/Cargo.toml").read_text()
manifest = manifest.replace('name = "puptr"', 'name = "puptr-interaction-review"', 1)
manifest = manifest.replace('path = "../core"', f'path = "{ROOT / "crates/core"}"')
manifest = manifest.replace('path = "../gui"', f'path = "{ROOT / "crates/gui"}"')
manifest = manifest.replace('path = "../platform"', f'path = "{ROOT / "crates/platform"}"')
manifest = manifest.replace('path = "../popup"', f'path = "{ROOT / "crates/popup"}"')
(root / "Cargo.toml").write_text(
    manifest + '\n[workspace]\nresolver = "3"\n\n' + inherited, encoding="utf-8")
source = (ROOT / "crates/cli/src/main.rs").read_text()
contracts = Path(__file__).with_suffix(".rs").read_text()
(root / "src/main.rs").write_text(source + "\n" + contracts, encoding="utf-8")
shutil.copyfile(ROOT / "Cargo.lock", root / "Cargo.lock")
env = dict(os.environ, CARGO_BUILD_JOBS="2", CARGO_TARGET_DIR=str(ROOT / "target"),
           XDG_RUNTIME_DIR=str(root / "runtime"), XDG_CONFIG_HOME=str(root / "config"),
           HOME=str(root / "home"), AUDIT_ARTIFACTS=str(root),
           AUDIT_LANGUAGE_CASES=str(Path(__file__).with_name("language_cases.json")),
           AUDIT_COPY_PID=str(root / "copy.pid"),
           PATH=str(root / "bin") + ":" + os.environ["PATH"],
           DBUS_SESSION_BUS_ADDRESS="unix:path=" + str(root / "no-bus"))
# Cargo/rustup должны видеть тулчейн, но не рабочие пользовательские настройки.
env["CARGO_HOME"] = os.environ.get("CARGO_HOME", str(Path.home() / ".cargo"))
env["RUSTUP_HOME"] = os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup"))
cargo = os.environ.get("CARGO") or shutil.which("cargo") or str(Path.home() / ".cargo/bin/cargo")
print("Artifacts:", root, flush=True)
result = subprocess.run(
    [cargo, "test", "--release", "--offline", "--manifest-path", str(root / "Cargo.toml"),
     "review_contracts::", "--", "--nocapture"], env=env, timeout=600)
sys.exit(result.returncode)
