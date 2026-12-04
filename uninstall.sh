#!/usr/bin/env bash
set -euo pipefail

UNIT_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/systemd/user"
BIN_DIR="$HOME/.local/bin"

echo "==> Deteniendo y eliminando servicio systemd --user..."
systemctl --user disable --now plasma-stock-pulse.service 2>/dev/null || true
rm -f "${UNIT_DIR}/plasma-stock-pulse.service"
systemctl --user daemon-reload

echo "==> Eliminando widget KDE Plasma 6..."
kpackagetool6 --type Plasma/Applet --remove org.jheanll.stockpulse 2>/dev/null || true

echo "==> Eliminando binarios..."
rm -f "${BIN_DIR}/stock-pulse-daemon" "${BIN_DIR}/stock-pulse-ctl"

echo "Desinstalado. Tus datos en ~/.local/share/plasma-stock-pulse se conservaron."
