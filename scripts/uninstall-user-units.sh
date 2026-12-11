#!/usr/bin/env bash
set -euo pipefail

unitdir="${HOME}/.config/systemd/user"
systemctl --user disable --now relaydeck.service 2>/dev/null || true
systemctl --user disable --now relaydeck-helper.service 2>/dev/null || true
rm -f "${unitdir}/relaydeck.service" "${unitdir}/relaydeck-helper.service"
systemctl --user daemon-reload
echo "Removed RelayDeck user units; config and profiles were preserved."
