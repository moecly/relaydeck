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
  x86_64)
    deb_arch="amd64"
    mihomo_asset="mihomo-linux-amd64-v1.19.34.gz"
    mihomo_sha256="223fab877e5795ce780ba39902e5f0b1113c1256ae244a7160f1165e017e9ccc"
    ;;
  aarch64|arm64)
    deb_arch="arm64"
    mihomo_asset="mihomo-linux-arm64-v1.19.34.gz"
    mihomo_sha256="daaf78a6240a282cdfd75bcbf98fe321f6bd52765cc29e79f344191198f0b50f"
    ;;
  *) echo "unsupported architecture: ${arch}" >&2; exit 1 ;;
esac

out="${OUT_DIR:-dist/release}"
geo_data_dir="${GEO_DATA_DIR:-}"
geo_cache_dir="${GEO_CACHE_DIR:-${root}/dist/geo-cache}"
mihomo_cache_dir="${MIHOMO_CACHE_DIR:-${root}/dist/mihomo-cache}"
mihomo_version="1.19.34"
geo_ref="58e9d88210c19388870c70ec83ca00980492761e"
geo_source_base="${GEO_MIRROR_BASE:-https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/${geo_ref}}"
geo_dir=""
mihomo_binary="${MIHOMO_BINARY:-}"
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

prepare_geo_data() {
  local checksums="${root}/packaging/geo/checksums.txt"
  local expected name source actual remote_name downloaded
  if [[ ! -f "${checksums}" ]]; then
    echo "missing Geo checksums: ${checksums}" >&2
    exit 1
  fi
  if [[ -n "${geo_data_dir}" ]]; then
    if [[ ! -d "${geo_data_dir}" ]]; then
      echo "GEO_DATA_DIR is not a directory: ${geo_data_dir}" >&2
      exit 1
    fi
  else
    mkdir -p "${geo_cache_dir}"
  fi

  while read -r expected name; do
    if [[ -z "${expected}" || "${expected}" == \#* ]]; then
      continue
    fi
    if [[ -n "${geo_data_dir}" ]]; then
      source="${geo_data_dir}/${name}"
    else
      source="${geo_cache_dir}/${name}"
      if [[ ! -f "${source}" ]] || [[ "$(sha256sum "${source}" | awk '{print $1}')" != "${expected}" ]]; then
        if ! command -v curl >/dev/null 2>&1; then
          echo "curl is required to download Geo data; set GEO_DATA_DIR for offline packaging" >&2
          exit 1
        fi
        remote_name="${name}"
        if [[ "${name}" == "ASN.mmdb" ]]; then
          remote_name="GeoLite2-ASN.mmdb"
        fi
        echo "Downloading Geo data: ${name}"
        rm -f "${source}.part"
        if ! curl --fail --location --retry 3 --connect-timeout 15 \
          --output "${source}.part" "${geo_source_base%/}/${remote_name}"; then
          rm -f "${source}.part"
          echo "failed to download ${name}; set GEO_DATA_DIR to use a local pinned snapshot" >&2
          exit 1
        fi
        downloaded="$(sha256sum "${source}.part" | awk '{print $1}')"
        if [[ "${downloaded}" != "${expected}" ]]; then
          rm -f "${source}.part"
          echo "Geo checksum mismatch for ${name}: expected ${expected}, got ${downloaded}" >&2
          echo "the pinned snapshot changed upstream; refresh packaging/geo/checksums.txt" >&2
          exit 1
        fi
        mv "${source}.part" "${source}"
      fi
    fi
    if [[ ! -f "${source}" ]]; then
      echo "missing Geo data: ${source}" >&2
      exit 1
    fi
    actual="$(sha256sum "${source}" | awk '{print $1}')"
    if [[ "${actual}" != "${expected}" ]]; then
      echo "Geo checksum mismatch for ${name}: expected ${expected}, got ${actual}" >&2
      exit 1
    fi
  done <"${checksums}"

  if [[ -n "${geo_data_dir}" ]]; then
    geo_dir="${geo_data_dir}"
  else
    geo_dir="${geo_cache_dir}"
  fi
}

prepare_geo_data

prepare_mihomo() {
  if [[ -z "${mihomo_binary}" ]]; then
    local archive binary downloaded
    archive="${mihomo_cache_dir}/${mihomo_asset}"
    binary="${mihomo_cache_dir}/mihomo-${mihomo_version}-${arch}"
    mkdir -p "${mihomo_cache_dir}"
    if [[ ! -f "${archive}" ]] || [[ "$(sha256sum "${archive}" | awk '{print $1}')" != "${mihomo_sha256}" ]]; then
      if ! command -v curl >/dev/null 2>&1; then
        echo "curl is required to download bundled mihomo; set MIHOMO_BINARY for a prebuilt binary" >&2
        exit 1
      fi
      echo "Downloading mihomo ${mihomo_version}"
      rm -f "${archive}.part"
      if ! curl --fail --location --retry 3 --connect-timeout 15 \
        --output "${archive}.part" \
        "https://github.com/MetaCubeX/mihomo/releases/download/v${mihomo_version}/${mihomo_asset}"; then
        rm -f "${archive}.part"
        echo "failed to download mihomo; set MIHOMO_BINARY to use a local static binary" >&2
        exit 1
      fi
      downloaded="$(sha256sum "${archive}.part" | awk '{print $1}')"
      if [[ "${downloaded}" != "${mihomo_sha256}" ]]; then
        rm -f "${archive}.part"
        echo "mihomo checksum mismatch: expected ${mihomo_sha256}, got ${downloaded}" >&2
        exit 1
      fi
      mv "${archive}.part" "${archive}"
    fi
    if [[ ! -f "${binary}" ]] || [[ "${archive}" -nt "${binary}" ]]; then
      if ! command -v gzip >/dev/null 2>&1; then
        echo "gzip is required to unpack bundled mihomo" >&2
        exit 1
      fi
      gzip -dc "${archive}" >"${binary}.part"
      chmod 0755 "${binary}.part"
      mv "${binary}.part" "${binary}"
    fi
    mihomo_binary="${binary}"
  fi
  if [[ ! -x "${mihomo_binary}" ]]; then
    echo "bundled mihomo is not executable: ${mihomo_binary}" >&2
    exit 1
  fi
  if ! "${mihomo_binary}" -v >/dev/null 2>&1; then
    echo "bundled mihomo failed to run: ${mihomo_binary}" >&2
    exit 1
  fi
  if command -v readelf >/dev/null 2>&1 \
    && readelf -d "${mihomo_binary}" 2>/dev/null | grep -q '(NEEDED)'; then
    echo "bundled mihomo must be statically linked: ${mihomo_binary}" >&2
    exit 1
  fi
}

prepare_mihomo

mkdir -p "${out}"
work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
name="relaydeck-${version}-linux-${arch}"
stage="${work}/${name}"
mkdir -p "${stage}/bin" "${stage}/share/relaydeck/web" "${stage}/share/applications" \
  "${stage}/share/icons/hicolor/128x128/apps" "${stage}/lib/systemd/user" \
  "${stage}/share/relaydeck/geo" "${stage}/share/relaydeck/core" \
  "${stage}/share/bash-completion/completions" \
  "${stage}/share/zsh/site-functions" \
  "${stage}/share/fish/vendor_completions.d"

install -m 0755 target/release/relaydeck "${stage}/bin/relaydeck"
install -m 0755 target/release/relaydeck-helper "${stage}/bin/relaydeck-helper"
install -m 0755 target/release/relaydeck-tui "${stage}/bin/relaydeck-tui"
install -m 0755 "${desktop}" "${stage}/bin/relaydeck-desktop"
cp -a apps/web/dist/. "${stage}/share/relaydeck/web/"
install -m 0755 "${mihomo_binary}" "${stage}/share/relaydeck/core/mihomo"
install -m 0644 packaging/geo/LICENSE packaging/core/NOTICE \
  "${stage}/share/relaydeck/core/"
for geo_file in geoip.dat geosite.dat country.mmdb ASN.mmdb; do
  install -m 0644 "${geo_dir}/${geo_file}" "${stage}/share/relaydeck/geo/${geo_file}"
done
install -m 0644 packaging/geo/LICENSE packaging/geo/NOTICE packaging/geo/README.md \
  "${stage}/share/relaydeck/geo/"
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
    "${debroot}/usr/share/relaydeck/geo" "${debroot}/usr/share/relaydeck/core" \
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
  install -m 0755 "${mihomo_binary}" "${debroot}/usr/share/relaydeck/core/mihomo"
  install -m 0644 packaging/geo/LICENSE packaging/core/NOTICE \
    "${debroot}/usr/share/relaydeck/core/"
  for geo_file in geoip.dat geosite.dat country.mmdb ASN.mmdb; do
    install -m 0644 "${geo_dir}/${geo_file}" "${debroot}/usr/share/relaydeck/geo/${geo_file}"
  done
  install -m 0644 packaging/geo/LICENSE packaging/geo/NOTICE packaging/geo/README.md \
    "${debroot}/usr/share/relaydeck/geo/"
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
