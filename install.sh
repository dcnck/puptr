#!/bin/bash
# Сборка и установка puptr: бинарники, служба демона, подсказка про хоткеи.
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$DIR"                    # install.sh лежит в корне репозитория
SCRIPTS="$DIR/scripts"
DEST="$HOME/.local/bin"
UNIT_DIR="$HOME/.config/systemd/user"

echo "==> Сборка (release)"
cargo build --release --manifest-path "$ROOT/Cargo.toml"

echo "==> Бинарники → $DEST"
mkdir -p "$DEST"
for bin in puptr puptr-daemon puptr-popup puptr-tui; do
  install -m 0755 "$ROOT/target/release/$bin" "$DEST/$bin"
  echo "    $DEST/$bin"
done

echo "==> Служба демона"
# Демон мог подняться сам при первом нажатии хоткея — убираем, чтобы
# служба заняла сокет.
pkill -x puptr-daemon 2>/dev/null || true
sleep 0.3
mkdir -p "$UNIT_DIR"
install -m 0644 "$SCRIPTS/puptr-daemon.service" "$UNIT_DIR/puptr-daemon.service"
systemctl --user daemon-reload
systemctl --user enable --now puptr-daemon.service
echo "    запущена. Статус: systemctl --user status puptr-daemon"

echo
echo "==> Хоткеи: добавь в ~/.config/hypr/bindings.lua"
sed "s#%h#$HOME#g" "$SCRIPTS/hypr-bindings.lua"
echo
echo "Затем: hyprctl reload"
echo
echo "Проверить связку: $DEST/puptr ping"
