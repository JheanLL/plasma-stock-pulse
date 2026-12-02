#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC_DIR="${REPO_DIR}/src"
PLASMOID_DIR="${REPO_DIR}/plasmoid"
UNIT_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/systemd/user"
BIN_DIR="$HOME/.local/bin"

echo "==> Verificando dependencias..."
command -v python3 >/dev/null || { echo "Error: python3 no encontrado"; exit 1; }
command -v kpackagetool6 >/dev/null || { echo "Error: kpackagetool6 (KDE Plasma 6) no encontrado"; exit 1; }
python3 -c "import aiohttp" 2>/dev/null || {
    echo "Error: falta 'aiohttp'. En Arch/CachyOS instálalo con: sudo pacman -S python-aiohttp"
    exit 1
}

echo "==> Instalando CLI en ${BIN_DIR}/stock-pulse-ctl..."
mkdir -p "${BIN_DIR}"
cat > "${BIN_DIR}/stock-pulse-ctl" <<EOF
#!/usr/bin/env bash
export PYTHONPATH="${SRC_DIR}\${PYTHONPATH:+:\$PYTHONPATH}"
exec python3 -m plasma_stock_pulse.cli "\$@"
EOF
chmod +x "${BIN_DIR}/stock-pulse-ctl"

echo "==> Instalando servicio systemd --user en ${UNIT_DIR}..."
mkdir -p "${UNIT_DIR}"
sed "s|__PROJECT_SRC__|${SRC_DIR}|g" "${REPO_DIR}/systemd/plasma-stock-pulse.service" \
    > "${UNIT_DIR}/plasma-stock-pulse.service"

systemctl --user daemon-reload
systemctl --user enable --now plasma-stock-pulse.service

echo "==> Instalando widget KDE Plasma 6 (org.jheanll.stockpulse)..."
if kpackagetool6 --type Plasma/Applet --list 2>/dev/null | grep -q "org.jheanll.stockpulse"; then
    kpackagetool6 --type Plasma/Applet --upgrade "${PLASMOID_DIR}"
else
    kpackagetool6 --type Plasma/Applet --install "${PLASMOID_DIR}"
fi

echo ""
echo "Listo. Plasma Stock Pulse está instalado y corriendo."
echo "Para añadirlo a tu barra de KDE Plasma 6:"
echo "  1. Clic derecho en tu barra/panel -> 'Añadir o gestionar widgets...'"
echo "  2. Busca 'Plasma Stock Pulse' y arrástralo a tu barra."
echo "  3. Haz clic sobre el precio en la barra para fijar tus precios objetivo."
