#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC_DIR="${REPO_DIR}/src"
PLASMOID_DIR="${REPO_DIR}/plasmoid"
UNIT_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/systemd/user"
BIN_DIR="$HOME/.local/bin"
DAEMON_ONLY=false

if [[ "${1:-}" == "--daemon-only" ]]; then
    DAEMON_ONLY=true
fi

echo "==> Checking Python 3.11+..."
command -v python3 >/dev/null || { echo "Error: python3 not found."; exit 1; }
python3 -c "import sys; assert sys.version_info >= (3, 11)" 2>/dev/null || {
    echo "Error: Python 3.11 or newer is required."
    exit 1
}

PYTHON_BIN="$(command -v python3)"
if ! "${PYTHON_BIN}" -c "import aiohttp" 2>/dev/null; then
    VENV_DIR="${REPO_DIR}/.venv"
    echo "==> 'aiohttp' not found in system Python; setting up local venv at ${VENV_DIR}..."
    if "${PYTHON_BIN}" -m venv "${VENV_DIR}" 2>/dev/null && "${VENV_DIR}/bin/pip" install --quiet "aiohttp>=3.9"; then
        PYTHON_BIN="${VENV_DIR}/bin/python3"
    else
        echo "Error: could not install 'aiohttp' automatically. Install it via your package manager:"
        echo "  Arch / CachyOS:   sudo pacman -S python-aiohttp"
        echo "  Ubuntu / Debian:  sudo apt install python3-aiohttp"
        echo "  Fedora:           sudo dnf install python3-aiohttp"
        echo "  openSUSE:         sudo zypper install python3-aiohttp"
        exit 1
    fi
fi

echo "==> Installing CLI at ${BIN_DIR}/stock-pulse-ctl..."
mkdir -p "${BIN_DIR}"
cat > "${BIN_DIR}/stock-pulse-ctl" <<EOF
#!/usr/bin/env bash
export PYTHONPATH="${SRC_DIR}\${PYTHONPATH:+:\$PYTHONPATH}"
exec "${PYTHON_BIN}" -m plasma_stock_pulse.cli "\$@"
EOF
chmod +x "${BIN_DIR}/stock-pulse-ctl"

echo "==> Installing systemd --user service in ${UNIT_DIR}..."
mkdir -p "${UNIT_DIR}"
sed -e "s|__PYTHON_BIN__|${PYTHON_BIN}|g" \
    -e "s|__PROJECT_SRC__|${SRC_DIR}|g" \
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
    echo "Done! Plasma Stock Pulse is installed and running."
    echo "To add it to your KDE Plasma 6 panel:"
    echo "  1. Right-click your panel -> 'Add or Manage Widgets...'"
    echo "  2. Search for 'Plasma Stock Pulse' and drag it onto your bar."
    echo "  3. Click the ticker on your bar to set target alarms and customize view/theme."
else
    echo ""
    echo "Done! Background daemon & CLI installed (http://127.0.0.1:17429/state)."
    if [[ "${DAEMON_ONLY}" == "false" ]]; then
        echo "Note: kpackagetool6 (KDE Plasma 6) was not detected, so only the daemon & CLI were installed."
        echo "You can query the live JSON API from Waybar/Polybar or use 'stock-pulse-ctl status'."
    fi
fi

if [[ ":${PATH}:" != *":${BIN_DIR}:"* ]]; then
    echo ""
    echo "Tip: Add '${BIN_DIR}' to your PATH to run 'stock-pulse-ctl' directly."
fi
