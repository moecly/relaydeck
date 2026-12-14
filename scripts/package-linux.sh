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
manifest_base_url=""
manifest_channel="stable"
signing_key=""
release_notes="${RELEASE_NOTES:-}"
for argument in "$@"; do
  case "${argument}" in
    --skip-build) skip_build=1 ;;
    --out=*) out="${argument#--out=}" ;;
    --manifest-base-url=*) manifest_base_url="${argument#--manifest-base-url=}" ;;
    --channel=*) manifest_channel="${argument#--channel=}" ;;
    --signing-key=*) signing_key="${argument#--signing-key=}" ;;
    --notes=*) release_notes="${argument#--notes=}" ;;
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
  "${stage}/share/icons/hicolor/128x128/apps" "${stage}/lib/systemd/user" \
  "${stage}/share/bash-completion/completions" \
  "${stage}/share/zsh/site-functions" \
  "${stage}/share/fish/vendor_completions.d"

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
"${stage}/bin/relaydeck" completions bash >"${stage}/share/bash-completion/completions/relaydeck"
"${stage}/bin/relaydeck" completions zsh >"${stage}/share/zsh/site-functions/_relaydeck"
"${stage}/bin/relaydeck" completions fish >"${stage}/share/fish/vendor_completions.d/relaydeck.fish"

tarball="${out}/${name}.tar.gz"
tar --sort=name --mtime='@0' --owner=0 --group=0 --numeric-owner \
  -C "${work}" -cf - "${name}" | gzip -n >"${tarball}"

manifest=""
if [[ -n "${manifest_base_url}" ]]; then
  if ! command -v python3 >/dev/null 2>&1; then
    echo "python3 is required to generate update manifests" >&2
    exit 1
  fi
  package_sha="$(sha256sum "${tarball}" | awk '{print $1}')"
  package_url="${manifest_base_url%/}/${name}.tar.gz"
  payload="${work}/manifest-payload.json"
  python3 - "${version}" "${manifest_channel}" "${package_url}" "${package_sha}" \
    "${release_notes}" >"${payload}" <<'PY'
import json
import sys

version, channel, package_url, package_sha, notes = sys.argv[1:6]
json.dump(
    {
        "version": version,
        "channel": channel,
        "package_kind": "tar.gz",
        "download_url": "",
        "sha256": "",
        "package_url": package_url,
        "package_sha256": package_sha,
        "notes": notes,
    },
    sys.stdout,
    separators=(",", ":"),
    ensure_ascii=False,
)
PY
  signature=""
  if [[ -n "${signing_key}" ]]; then
    if [[ ! -f "${signing_key}" ]]; then
      echo "signing key not found: ${signing_key}" >&2
      exit 1
    fi
    if ! command -v openssl >/dev/null 2>&1; then
      echo "openssl is required to sign update manifests" >&2
      exit 1
    fi
    signature="$(
      openssl pkeyutl -sign -rawin -inkey "${signing_key}" -in "${payload}" \
        | od -An -v -tx1 | tr -d ' \n'
    )"
  fi
  manifest="${out}/manifest.json"
  python3 - "${payload}" "${signature}" "${manifest}" <<'PY'
import json
import sys

payload_path, signature, output_path = sys.argv[1:4]
with open(payload_path, encoding="utf-8") as handle:
    manifest = json.load(handle)
manifest["signature"] = signature
with open(output_path, "w", encoding="utf-8") as handle:
    json.dump(manifest, handle, indent=2, ensure_ascii=False)
    handle.write("\n")
PY
fi

deb=""
if command -v dpkg-deb >/dev/null 2>&1; then
  debroot="${work}/deb"
  mkdir -p "${debroot}/DEBIAN" "${debroot}/usr/bin" "${debroot}/usr/share/relaydeck/web" \
    "${debroot}/usr/lib/systemd/user" "${debroot}/usr/share/applications" \
    "${debroot}/usr/share/icons/hicolor/128x128/apps" "${debroot}/usr/share/doc/relaydeck" \
    "${debroot}/usr/share/bash-completion/completions" \
    "${debroot}/usr/share/zsh/vendor-completions" \
    "${debroot}/usr/share/fish/vendor_completions.d"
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
  cp "${stage}/share/bash-completion/completions/relaydeck" \
    "${debroot}/usr/share/bash-completion/completions/relaydeck"
  cp "${stage}/share/zsh/site-functions/_relaydeck" \
    "${debroot}/usr/share/zsh/vendor-completions/_relaydeck"
  cp "${stage}/share/fish/vendor_completions.d/relaydeck.fish" \
    "${debroot}/usr/share/fish/vendor_completions.d/relaydeck.fish"
  cp packaging/linux/README.md "${debroot}/usr/share/doc/relaydeck/README.md"
  cat >"${debroot}/DEBIAN/control" <<EOF
Package: relaydeck
Version: ${version}
Section: net
Priority: optional
Architecture: ${deb_arch}
Maintainer: RelayDeck <relaydeck@example.invalid>
Depends: libc6, libgtk-3-0 | libgtk-3-0t64, libwebkit2gtk-4.1-0, libsoup-3.0-0, libayatana-appindicator3-1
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
  if [[ -n "${manifest}" ]]; then
    sha256sum "$(basename "${manifest}")" >>SHA256SUMS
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
if [[ -n "${manifest}" ]]; then
  echo "Update manifest: ${manifest}"
fi
