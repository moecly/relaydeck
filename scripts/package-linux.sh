#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${root}"

version="$(awk '
  /^\[workspace.package\]/ { in_section = 1; next }
  /^\[/ { in_section = 0 }
  in_section && /^version = / { gsub(/"/, "", $3); print $3; exit }
' Cargo.toml)"
arch="$(uname -m)"
case "${arch}" in
  x86_64) deb_arch="amd64" ;;
  aarch64|arm64) deb_arch="arm64" ;;
  *) echo "unsupported architecture: ${arch}" >&2; exit 1 ;;
esac

out="${OUT_DIR:-dist/release}"
skip_build=0
for argument in "$@"; do
  case "${argument}" in
    --skip-build) skip_build=1 ;;
    --out=*) out="${argument#--out=}" ;;
    *) echo "unknown argument: ${argument}" >&2; exit 2 ;;
  esac
done

if [[ "${skip_build}" == "0" ]]; then
  cargo build --release -p relaydeck -p relaydeck-helper -p relaydeck-tui --offline
  npm --prefix apps/web run build
  cargo build --release --manifest-path apps/relaydeck-desktop/src-tauri/Cargo.toml --offline
fi

desktop="apps/relaydeck-desktop/src-tauri/target/release/relaydeck-desktop"
for binary in target/release/relaydeck target/release/relaydeck-helper target/release/relaydeck-tui "${desktop}"; do
  if [[ ! -x "${binary}" ]]; then
    echo "missing release artifact: ${binary}" >&2
    exit 1
  fi
done
if [[ ! -f apps/web/dist/index.html ]]; then
  echo "missing WebUI build: apps/web/dist/index.html" >&2
  exit 1
fi

mkdir -p "${out}"
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
name="relaydeck-${version}-linux-${arch}"
stage="${work}/${name}"
mkdir -p "${stage}/bin" "${stage}/share/relaydeck/web" "${stage}/share/applications" \
  "${stage}/share/icons/hicolor/128x128/apps" "${stage}/lib/systemd/user"

install -m 0755 target/release/relaydeck "${stage}/bin/relaydeck"
install -m 0755 target/release/relaydeck-helper "${stage}/bin/relaydeck-helper"
install -m 0755 target/release/relaydeck-tui "${stage}/bin/relaydeck-tui"
install -m 0755 "${desktop}" "${stage}/bin/relaydeck-desktop"
cp -a apps/web/dist/. "${stage}/share/relaydeck/web/"
cp packaging/desktop/relaydeck.desktop "${stage}/share/applications/relaydeck.desktop"
cp apps/relaydeck-desktop/src-tauri/icons/128x128.png \
  "${stage}/share/icons/hicolor/128x128/apps/relaydeck.png"
cp packaging/systemd/relaydeck.service "${stage}/lib/systemd/user/relaydeck.service"
cp packaging/systemd/relaydeck-helper.service "${stage}/lib/systemd/user/relaydeck-helper.service"
cp packaging/linux/install.sh packaging/linux/uninstall.sh packaging/linux/README.md "${stage}/"
chmod 0755 "${stage}/install.sh" "${stage}/uninstall.sh"

tarball="${out}/${name}.tar.gz"
tar -C "${work}" -czf "${tarball}" "${name}"

deb=""
if command -v dpkg-deb >/dev/null 2>&1; then
  debroot="${work}/deb"
  mkdir -p "${debroot}/DEBIAN" "${debroot}/usr/bin" "${debroot}/usr/share/relaydeck/web" \
    "${debroot}/usr/lib/systemd/user" "${debroot}/usr/share/applications" \
    "${debroot}/usr/share/icons/hicolor/128x128/apps" "${debroot}/usr/share/doc/relaydeck"
  install -m 0755 target/release/relaydeck "${debroot}/usr/bin/relaydeck"
  install -m 0755 target/release/relaydeck-helper "${debroot}/usr/bin/relaydeck-helper"
  install -m 0755 target/release/relaydeck-tui "${debroot}/usr/bin/relaydeck-tui"
  install -m 0755 "${desktop}" "${debroot}/usr/bin/relaydeck-desktop"
  cp -a apps/web/dist/. "${debroot}/usr/share/relaydeck/web/"
  sed 's|%h/.local/bin|/usr/bin|g; s|%h/.local/share|/usr/share|g' \
    "${stage}/lib/systemd/user/relaydeck.service" >"${debroot}/usr/lib/systemd/user/relaydeck.service"
  sed 's|%h/.local/bin|/usr/bin|g; s|%h/.local/share|/usr/share|g' \
    "${stage}/lib/systemd/user/relaydeck-helper.service" >"${debroot}/usr/lib/systemd/user/relaydeck-helper.service"
  cp packaging/desktop/relaydeck.desktop "${debroot}/usr/share/applications/relaydeck.desktop"
  cp apps/relaydeck-desktop/src-tauri/icons/128x128.png \
    "${debroot}/usr/share/icons/hicolor/128x128/apps/relaydeck.png"
  cp packaging/linux/README.md "${debroot}/usr/share/doc/relaydeck/README.md"
  cat >"${debroot}/DEBIAN/control" <<EOF
Package: relaydeck
Version: ${version}
Section: net
Priority: optional
Architecture: ${deb_arch}
Maintainer: RelayDeck <relaydeck@example.invalid>
Depends: libc6, libgtk-3-0 | libgtk-3-0t64, libwebkit2gtk-4.1-0, libsoup-3.0-0
Description: RelayDeck multi-surface proxy control plane
 Daemon, CLI, TUI, WebUI, and Tauri desktop shell for mihomo.
EOF
  deb="${out}/relaydeck_${version}_${deb_arch}.deb"
  dpkg-deb --root-owner-group --build "${debroot}" "${deb}" >/dev/null
fi

(
  cd "${out}"
  sha256sum "$(basename "${tarball}")" >SHA256SUMS
  if [[ -n "${deb}" ]]; then
    sha256sum "$(basename "${deb}")" >>SHA256SUMS
  fi
  sha256sum -c SHA256SUMS
)

echo "Packaged ${tarball}"
if [[ -n "${deb}" ]]; then
  echo "Packaged ${deb}"
else
  echo "dpkg-deb not found; skipped .deb"
fi
echo "Checksums: ${out}/SHA256SUMS"
