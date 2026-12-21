#!/usr/bin/env python3
"""Проверки публичного API ядра независимым Rust-клиентом; без keyring/GUI."""

import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
root = Path(tempfile.mkdtemp(prefix="puptr-core-audit-"))
(root / "src").mkdir()
(root / "Cargo.toml").write_text(
    f'''[package]
name = "puptr-core-contract-audit"
version = "0.0.0"
edition = "2024"
[dependencies]
puptr-core = {{ path = "{ROOT / 'crates/core'}" }}
''', encoding="utf-8")
shutil.copyfile(Path(__file__).with_suffix(".rs"), root / "src/lib.rs")
# Сохраняем версии проекта, в том числе уже зафиксированные yanked-релизы.
# Cargo добавит только тестовый корневой пакет во временную копию lock-файла.
shutil.copyfile(ROOT / "Cargo.lock", root / "Cargo.lock")
env = dict(os.environ, CARGO_BUILD_JOBS="2", CARGO_PROFILE_DEV_DEBUG="0",
           CARGO_PROFILE_TEST_DEBUG="0", CARGO_TARGET_DIR=str(ROOT / "target"),
           AUDIT_ARTIFACTS=str(root))
cargo = os.environ.get("CARGO") or shutil.which("cargo") or str(Path.home() / ".cargo/bin/cargo")
print("Artifacts:", root, flush=True)
result = subprocess.run([cargo, "test", "--offline", "--manifest-path",
                         str(root / "Cargo.toml"), "--", "--nocapture"], env=env, timeout=300)
sys.exit(result.returncode)
