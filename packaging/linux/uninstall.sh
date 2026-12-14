#!/usr/bin/env bash
set -euo pipefail

bindir="${HOME}/.local/bin"
webdir="${HOME}/.local/share/relaydeck/web"
geodir="${HOME}/.local/share/relaydeck/geo"
coredir="${HOME}/.local/share/relaydeck/core"
unitdir="${XDG_CONFIG_HOME:-${HOME}/.config}/systemd/user"
appdir="${HOME}/.local/share/applications"
icondir="${HOME}/.local/share/icons/hicolor/128x128/apps"
bashcompdir="${HOME}/.local/share/bash-completion/completions"
zshcompdir="${HOME}/.local/share/zsh/site-functions"
fishcompdir="${HOME}/.local/share/fish/vendor_completions.d"

if command -v systemctl >/dev/null 2>&1; then
  systemctl --user disable --now relaydeck.service 2>/dev/null || true
  systemctl --user disable --now relaydeck-helper.service 2>/dev/null || true
fi

rm -f "${bindir}/relaydeck" "${bindir}/relaydeck-helper" "${bindir}/relaydeck-tui" "${bindir}/relaydeck-desktop"
rm -rf "${webdir}"
rm -rf "${geodir}"
rm -rf "${coredir}"
rm -f "${appdir}/relaydeck.desktop" "${icondir}/relaydeck.png"
rm -f "${bashcompdir}/relaydeck" "${zshcompdir}/_relaydeck" "${fishcompdir}/relaydeck.fish"
rm -f "${unitdir}/relaydeck.service" "${unitdir}/relaydeck-helper.service"

if command -v systemctl >/dev/null 2>&1; then
  systemctl --user daemon-reload || true
fi

echo "Removed RelayDeck binaries and units; config and profiles were preserved."
