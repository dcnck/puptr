<p align="center">
  <img src="assets/puptr.png" width="72" height="72" alt="puptr" />
</p>

<h1 align="center">puptr</h1>

<p align="center">
  <strong>English</strong> · <a href="README.ru.md">Русский</a>
</p>

<p align="center">
  <a href="https://github.com/dcnck/puptr/releases/latest"><img src="https://img.shields.io/github/v/release/dcnck/puptr?style=flat-square&color=0277D4" alt="Release" /></a>
  <a href="https://github.com/dcnck/puptr/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/dcnck/puptr/ci.yml?branch=master&style=flat-square" alt="CI" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-blue?style=flat-square" alt="GPL-3.0-only" /></a>
  <img src="https://img.shields.io/badge/platform-Windows%2011%20%7C%20Linux%20Wayland-2ea44f?style=flat-square" alt="Platform" />
</p>

> Fast, native Rust translator for selected text and screen regions (offline OCR) on **Windows 11** and **Linux (Wayland / Hyprland)**.
> Foreign text appears in a lightweight **non-focus-stealing bubble near your cursor**; text in your native language is translated and **safely replaced in place** right inside your input field.

Built as a fast, self-contained modern alternative to `QTranslate` (Windows) and ad-hoc translation scripts (Linux) — single native binary, no Python/Electron bloat.

<p align="center">
  <img src="assets/screenshots/appearance.png" alt="puptr — Bubble Appearance & Themes" width="840" />
</p>

---

## Features

- **Smart Selection Translation (`Alt+X`)** — automatically detects the language: translates foreign text into a cursor popup without stealing focus, or translates and replaces your native-language draft in place with window-focus and clipboard safety checks.
- **Offline Screen & Image OCR (`Ctrl+Alt+Q`, Windows 11)** — drag a rectangle anywhere on screen (like Snipping Tool) or translate a copied screenshot (`Ctrl+Alt+C`) using built-in Windows 11 WinRT OCR (100% offline, ~100 KB overhead).
- **Compact Binary (~10 MB) & 63 Languages** — `ru`, `en`, `uk` are built in; 60 compact language detection packs (6–65 KB each) can be installed or removed in 1 click directly from Settings (or loaded offline from `langpacks/`).
- **Flexible Engines (Cloud, LLM & Air-Gapped Offline)** — free (`Mozhi`, `Google`), LLM providers (`OpenAI`, `ChatGPT OAuth`, `Gemini`, `OpenRouter`, `OpenCode`, local `Ollama`, `LM Studio`, `llama.cpp`, `vLLM`), plus **100% offline / closed-perimeter** engines (`LibreTranslate`, pure-Rust `StarDict` dictionaries, `GoldenDict` integration).
- **Native Windows 11 Experience** — Fluent UI settings window (`en` / `ru` / `uk`), system tray, bubble themes (`Fluent`, `Fantasy`, `Minimal`), inline engine switcher, optional mouse-selection cloud button, and built-in 1-click self-updater with mandatory `SHA-256` verification.
- **Secure Credential Storage** — API keys and OAuth tokens are stored exclusively in the OS keyring (Windows Credential Manager / Linux Secret Service) and never written to `config.toml`.

---

## Screenshots

| | |
| :---: | :---: |
| <img src="assets/screenshots/general.png" alt="Smart Translation & Behavior" width="460" /><br/>**Smart Translation & Behavior** | <img src="assets/screenshots/languages.png" alt="63 Compact Language Packs" width="460" /><br/>**63 Compact Language Packs** |
| <img src="assets/screenshots/engines.png" alt="Free, LLM & Local Engines" width="460" /><br/>**Free, LLM & Local Engines** | <img src="assets/screenshots/hotkeys.png" alt="Global Hotkeys & Offline OCR" width="460" /><br/>**Global Hotkeys & Offline OCR** |

---

## Installation (Windows 11)

### Option 1 — Installer (Recommended)
1. Download `puptr-<version>-windows-x64-setup.exe` from [GitHub Releases](https://github.com/dcnck/puptr/releases/latest).
2. Run it — no administrator rights required. Installs to `%LOCALAPPDATA%\Programs\puptr`, adds Start Menu shortcuts, optional Windows autostart, and `puptr` CLI to your user `PATH`.
3. Future updates install in 1 click from **Settings → Check for updates** (or `puptr update`) with `SHA-256` verification.

### Option 2 — Portable / Offline Archive
Download `puptr-<version>-windows-x64-portable.zip` from [GitHub Releases](https://github.com/dcnck/puptr/releases/latest) — includes all 63 offline language packs in `langpacks/` for air-gapped environments.

### Default Windows 11 Hotkeys
All hotkeys are customizable in Settings:

| Hotkey | Action |
|---|---|
| `Alt+X` | Smart translate selected text (bubble or in-place replace) |
| `Ctrl+Alt+C` | Translate clipboard text or image (OCR) |
| `Ctrl+Alt+Q` | Capture screen region and translate (offline OCR) |
| `Ctrl+Alt+X` / `Ctrl+Alt+Y` | Quick-switch compose / read target language |
| `Ctrl+Alt+T` | Open Settings |

---

## Installation (Linux / Wayland / Hyprland)

Requires Rust 1.85+ and Wayland (`wl-copy`, `hyprctl`):

```bash
./install.sh
```

Builds release binaries into `~/.local/bin`, sets up and enables the `puptr-daemon` user systemd service (warm TLS connections, in-memory cache, language detection), and prints ready-to-paste Hyprland keybindings.

For detailed Linux configuration, themes, and CLI reference, see [README.ru.md](README.ru.md).

---

## Building from Source

Requires **Rust 1.85+** (edition 2024):

```powershell
# Windows 11 (MSVC toolchain)
cargo build --release --locked -p puptr -p puptr-gui
cargo build --release --locked -p puptr-platform --features win-launcher --bin puptrw
.\scripts\install.ps1
```

```bash
# Linux
cargo build --release --locked
cargo test --locked
```

---

## Project Layout

```text
puptr/
├── crates/
│   ├── core/       # language detection (63 .lp packs), engines, config, cache, keyring, updater
│   ├── platform/   # OS seam (Windows 11 + WinRT OCR / Linux Wayland)
│   ├── gui/        # Windows 11 Settings UI (Fluent / WebView2)
│   ├── cli/        # `puptr` CLI & Windows desktop tray host
│   ├── tui/        # terminal settings UI (ratatui)
│   ├── daemon/     # resident Linux daemon
│   └── popup/      # Linux layer-shell popup renderer
├── assets/         # icon, installer art, themes, and 63 compact language packs
├── packaging/      # Inno Setup script & WinGet manifests
└── scripts/        # installer, release builder, smoke & contract tests
```

---

## Feedback & Bug Reports

Found a bug or have an idea?
- [Report a bug or suggest a feature](https://github.com/dcnck/puptr/issues/new/choose) (GitHub Issues — English or Russian)
- [Questions & general discussion](https://github.com/dcnck/puptr/discussions) (GitHub Discussions)

---

## Support the Project

`puptr` is completely free and open-source. If it saves you time, you can support the author (`dcnck`):

- **USDT (ERC-20):** `0x226Fd19A67DEA7601253508504483dbFe5DeA002`
- **USDT (TRC-20):** `TRChh3Ca5gZzYnJbpNS9mRU9dUHNEPABRa`
- **Bitcoin (BTC):** `bc1qntx0j87mfwcxrhytxyxzgnneeu3sga0e8z4q6e`

---

## License

Copyright © 2026 **dcnck**.

Licensed under the **GNU General Public License v3.0 only (`GPL-3.0-only`)** — see [LICENSE](LICENSE).
Compact language packs in `assets/langpacks/` are derived from [`lingua-rs`](https://github.com/pemistahl/lingua-rs) (Apache-2.0, GPLv3-compatible).
