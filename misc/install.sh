#!/usr/bin/env bash
# Compila in release e installa Ampfin per l'utente: binari in ~/.local/bin, voce del launcher.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -j2
install -Dm755 target/release/ampfin ~/.local/bin/ampfin
install -Dm755 target/release/ampfin-cli ~/.local/bin/ampfin-cli
install -Dm644 misc/ampfin.desktop ~/.local/share/applications/ampfin.desktop
[ -f misc/ampfin.svg ] && install -Dm644 misc/ampfin.svg ~/.local/share/icons/hicolor/scalable/apps/ampfin.svg
update-desktop-database ~/.local/share/applications 2>/dev/null || true
echo "Installato: ~/.local/bin/ampfin"
