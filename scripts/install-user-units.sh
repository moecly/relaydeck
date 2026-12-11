#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
bindir="${HOME}/.local/bin"
unitdir="${HOME}/.config/systemd/user"

if [[ -x "${root}/target/release/relaydeck" ]]; then
  profile="release"
else
  profile="debug"
fi

if [[ ! -x "${root}/target/${profile}/relaydeck" || ! -x "${root}/target/${profile}/relaydeck-helper" ]]; then
  cargo build --manifest-path "${root}/Cargo.toml" -p relaydeck -p relaydeck-helper --offline
fi

install -d -m 0755 "${bindir}" "${unitdir}" "${HOME}/.local/share/relaydeck" "${HOME}/.run/relaydeck"
install -m 0755 "${root}/target/${profile}/relaydeck" "${bindir}/relaydeck"
install -m 0755 "${root}/target/${profile}/relaydeck-helper" "${bindir}/relaydeck-helper"
install -m 0644 "${root}/packaging/systemd/relaydeck-helper.service" "${unitdir}/relaydeck-helper.service"
install -m 0644 "${root}/packaging/systemd/relaydeck.service" "${unitdir}/relaydeck.service"

systemctl --user daemon-reload
systemctl --user enable --now relaydeck-helper.service
echo "Installed RelayDeck user units. Run: relaydeck service status"
