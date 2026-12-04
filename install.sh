#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PLASMOID_DIR="${REPO_DIR}/plasmoid"
UNIT_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/systemd/user"
BIN_DIR="$HOME/.local/bin"
DAEMON_ONLY=false

if [[ "${1:-}" == "--daemon-only" ]]; then
    DAEMON_ONLY=true
fi

echo "==> Checking Rust toolchain (cargo)..."
command -v cargo >/dev/null || { echo "Error: cargo (Rust) not found. Install rustup or rust package."; exit 1; }

echo "==> Building release binaries (stock-pulse-daemon & stock-pulse-ctl)..."
cargo build --release --manifest-path "${REPO_DIR}/Cargo.toml"

echo "==> Installing binaries to ${BIN_DIR}..."
mkdir -p "${BIN_DIR}"
install -Dm755 "${REPO_DIR}/target/release/stock-pulse-daemon" "${BIN_DIR}/stock-pulse-daemon"
install -Dm755 "${REPO_DIR}/target/release/stock-pulse-ctl" "${BIN_DIR}/stock-pulse-ctl"

echo "==> Installing systemd --user service in ${UNIT_DIR}..."
mkdir -p "${UNIT_DIR}"
sed -e "s|__DAEMON_BIN__|${BIN_DIR}/stock-pulse-daemon|g" \
    "${REPO_DIR}/systemd/plasma-stock-pulse.service" \
    > "${UNIT_DIR}/plasma-stock-pulse.service"

systemctl --user daemon-reload
systemctl --user enable plasma-stock-pulse.service
systemctl --user restart plasma-stock-pulse.service

if [[ "${DAEMON_ONLY}" == "false" ]] && command -v kpackagetool6 >/dev/null; then
    echo "==> Installing KDE Plasma 6 widget (org.jheanll.stockpulse)..."
    if kpackagetool6 --type Plasma/Applet --list 2>/dev/null | grep -q "org.jheanll.stockpulse"; then
        kpackagetool6 --type Plasma/Applet --upgrade "${PLASMOID_DIR}"
    else
        kpackagetool6 --type Plasma/Applet --install "${PLASMOID_DIR}"
    fi
    echo ""
    echo "Done! Plasma Stock Pulse (Rust) is installed and running."
else
    echo ""
    echo "Done! Background daemon & CLI installed (http://127.0.0.1:17429/state)."
fi

if [[ ":${PATH}:" != *":${BIN_DIR}:"* ]]; then
    echo ""
    echo "Tip: Add '${BIN_DIR}' to your PATH to run 'stock-pulse-ctl' directly."
fi
