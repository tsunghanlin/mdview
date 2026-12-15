#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${HOME}/.local/bin"
APP_DIR="${HOME}/.local/share/applications"
ICON_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"

echo "Building mdview (release)..."
cargo build --release --manifest-path "${REPO_DIR}/Cargo.toml"

mkdir -p "${BIN_DIR}" "${APP_DIR}" "${ICON_DIR}"
ln -sf "${REPO_DIR}/target/release/mdview" "${BIN_DIR}/mdview"
ln -sf "${REPO_DIR}/gui/mdview_gui.py" "${BIN_DIR}/mdview-gui"

install -m 644 "${REPO_DIR}/assets/mdview.svg" "${ICON_DIR}/org.mdview.App.svg"
sed "s|^Exec=mdview-gui|Exec=${BIN_DIR}/mdview-gui|" \
  "${REPO_DIR}/assets/org.mdview.App.desktop" > "${APP_DIR}/org.mdview.App.desktop"
chmod 644 "${APP_DIR}/org.mdview.App.desktop"

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "${HOME}/.local/share/icons/hicolor" 2>/dev/null || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "${APP_DIR}" 2>/dev/null || true
fi
if command -v xdg-mime >/dev/null 2>&1; then
  xdg-mime default org.mdview.App.desktop text/markdown text/x-markdown
fi

echo "Installed mdview, mdview-gui, icon (org.mdview.App), and desktop launcher."
