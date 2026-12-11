#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
prefix="${PREFIX:-${HOME}/.local}"

if [[ "${prefix}" != "${HOME}/.local" ]]; then
  echo "PREFIX=${prefix} is not supported; the bundled units target \${HOME}/.local" >&2
  exit 2
fi

bindir="${prefix}/bin"
webdir="${prefix}/share/relaydeck/web"
unitdir="${XDG_CONFIG_HOME:-${HOME}/.config}/systemd/user"
appdir="${prefix}/share/applications"
icondir="${prefix}/share/icons/hicolor/128x128/apps"

install -d -m 0755 "${bindir}" "${webdir}" "${unitdir}" "${appdir}" "${icondir}"
install -m 0755 "${root}/bin/relaydeck" "${bindir}/relaydeck"
install -m 0755 "${root}/bin/relaydeck-helper" "${bindir}/relaydeck-helper"
install -m 0755 "${root}/bin/relaydeck-tui" "${bindir}/relaydeck-tui"
if [[ -x "${root}/bin/relaydeck-desktop" ]]; then
  install -m 0755 "${root}/bin/relaydeck-desktop" "${bindir}/relaydeck-desktop"
fi

rm -rf "${webdir}"
install -d -m 0755 "${webdir}"
cp -a "${root}/share/relaydeck/web/." "${webdir}/"
install -m 0644 "${root}/share/applications/relaydeck.desktop" "${appdir}/relaydeck.desktop"
install -m 0644 "${root}/share/icons/hicolor/128x128/apps/relaydeck.png" "${icondir}/relaydeck.png"
install -m 0644 "${root}/lib/systemd/user/relaydeck.service" "${unitdir}/relaydeck.service"
install -m 0644 "${root}/lib/systemd/user/relaydeck-helper.service" "${unitdir}/relaydeck-helper.service"

if command -v systemctl >/dev/null 2>&1; then
  systemctl --user daemon-reload || true
  systemctl --user enable --now relaydeck-helper.service || true
fi

echo "Installed RelayDeck into ${prefix}."
echo "Start the daemon: systemctl --user enable --now relaydeck.service"
echo "Open the WebUI:  relaydeck web url"
