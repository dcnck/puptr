<p align="center">
  <img src="assets/puptr.png" width="72" height="72" alt="puptr" />
</p>

<h1 align="center">puptr</h1>

<p align="center">
  Instant cursor-popup translator &amp; offline screen OCR for <strong>Windows 11</strong> and <strong>Linux (Wayland)</strong>.
</p>

<p align="center">
  <strong>English</strong> · <a href="README.ru.md">Русский</a>
</p>

<p align="center">
  <a href="https://github.com/dcnck/puptr/releases/latest"><img src="https://img.shields.io/github/v/release/dcnck/puptr?style=flat-square&color=0277D4" alt="Release" /></a>
  <a href="https://github.com/dcnck/puptr/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/dcnck/puptr/ci.yml?branch=master&style=flat-square" alt="CI" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-blue?style=flat-square" alt="GPL-3.0-only" /></a>
  <img src="https://img.shields.io/badge/platform-Windows%2011%20%7C%20Linux%20Wayland-2ea44f?style=flat-square" alt="Platform" />
</p>

<p align="center">
  <a href="#installation-windows-11">Download (Windows 11)</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#installation-linux--wayland">Linux</a> ·
  <a href="#feedback--bug-reports">Feedback</a>
</p>

<p align="center">
  <img src="assets/screenshots/demo.gif" alt="puptr in action — cursor popup, in-place replace, circle mouse gesture, and offline screen OCR" width="880" />
</p>

---

## How it works

1. **Read foreign text (`Alt+X`)** — select text in any app and get a lightweight, non-focus-stealing bubble right near your cursor.
2. **Reply in any language (`Alt+X`)** — select your native-language draft and replace it in place inside the input field with focus & clipboard safety checks.
3. **Translate images & UI (`Ctrl+Alt+Q` / `Ctrl+Alt+C`)** — drag a screen region or press on a copied screenshot using built-in Windows 11 OCR (100% offline).
4. **Translate with a circle mouse gesture (optional)** — enable **Settings → General & Languages → Behavior → Translate with circle mouse gesture**, highlight text (drag, double-click, or triple-click a paragraph), and draw a rough circle with the cursor in either direction to translate without touching the keyboard (shows the bubble for foreign text, or replaces native text in place when auto-insert is enabled).

## Highlights

- **Single native Rust binary** — `~6 MB` installer / `~8.8 MB` portable archive, fast startup, zero Python/Electron bloat.
- **63 languages on demand** — `en`, `ru`, `uk` built in; 60 tiny `.lp` packs (6–65 KB) install or remove in 1 click from Settings.
- **Cloud, LLM & air-gapped offline** — `Mozhi`, `Google`, `OpenAI`, `ChatGPT OAuth`, `Gemini`, `OpenRouter`, local `Ollama`/`LM Studio`/`llama.cpp`/`vLLM`, plus offline `LibreTranslate`, `StarDict`, and `GoldenDict`.
- **Native Windows 11 Fluent UI** — `en` / `ru` / `uk` interface, system tray, bubble themes, mouse-selection button, optional circle mouse gesture, and 1-click updater with `SHA-256` verification.
- **OS keyring-only secrets** — API keys and OAuth tokens live in Windows Credential Manager / Linux Secret Service, never in `config.toml`.

---

## Screenshots

| | |
| :---: | :---: |
| <img src="assets/screenshots/appearance.png" alt="Bubble Appearance & Themes" width="460" /><br/>**Bubble Appearance & Themes** | <img src="assets/screenshots/languages.png" alt="63 Compact Language Packs" width="460" /><br/>**63 Compact Language Packs** |
| <img src="assets/screenshots/engines.png" alt="Free, LLM & Local Engines" width="460" /><br/>**Free, LLM & Local Engines** | <img src="assets/screenshots/hotkeys.png" alt="Global Hotkeys & Offline OCR" width="460" /><br/>**Global Hotkeys & Offline OCR** |

---

## Installation (Windows 11)

### Option 1 — Installer (Recommended)
1. Download `puptr-<version>-windows-x64-setup.exe` from [GitHub Releases](https://github.com/dcnck/puptr/releases/latest).
2. Run it — no administrator rights required. Installs to `%LOCALAPPDATA%\Programs\puptr`, adds Start Menu shortcuts, optional autostart, and `puptr` CLI to your user `PATH`.
3. Update later in 1 click from **Settings → Check for updates** (or `puptr update`) with mandatory `SHA-256` verification.

### Option 2 — Portable / Offline Archive
Download `puptr-<version>-windows-x64-portable.zip` from [GitHub Releases](https://github.com/dcnck/puptr/releases/latest) — includes all 63 offline language packs in `langpacks/` for air-gapped environments.

> [!NOTE]
> Release binaries are not code-signed yet, so Windows SmartScreen may show an *"Unknown publisher"* prompt on first launch. Click **More info → Run anyway** only after verifying your download against `SHA256SUMS.txt` attached to the release.

### Default Windows 11 Hotkeys

| Hotkey | Action |
|---|---|
| `Alt+X` | Smart translate selected text (bubble or in-place replace) |
| `Ctrl+Alt+C` | Translate clipboard text or image (OCR) |
| `Ctrl+Alt+Q` | Capture screen region and translate (offline OCR) |
| `Ctrl+Alt+X` / `Ctrl+Alt+Y` | Quick-switch compose / read target language |
| `Ctrl+Alt+T` | Open Settings |

---

## Installation (Linux / Wayland)

Requires Rust 1.85+ and Wayland (`wl-copy`, `hyprctl`):

```bash
./install.sh
```

Builds release binaries into `~/.local/bin`, enables the `puptr-daemon` user systemd service (warm TLS connections, cache, language detection), and prints ready-to-paste Hyprland keybindings. Full Linux guide: [README.ru.md](README.ru.md).

---

## Development

<details>
<summary><strong>Building from Source</strong></summary>

Requires **Rust 1.85+** (edition 2024):

```powershell
# Windows 11 (MSVC toolchain)
cargo build --release --locked -p puptr
.\scripts\install.ps1
```

```bash
# Linux
cargo build --release --locked
cargo test --locked
```

</details>

<details>
<summary><strong>Project Layout</strong></summary>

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
├── assets/         # icon, installer art, screenshots, themes, and 63 compact language packs
├── packaging/      # Inno Setup script & WinGet manifests
└── scripts/        # installer, release builder, smoke & contract tests
```

</details>

---

## Feedback & Bug Reports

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
