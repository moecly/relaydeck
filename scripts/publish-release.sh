#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${root}"

repo="${1:-}"
if [[ -z "${repo}" ]]; then
  echo "missing packages repository" >&2
  exit 2
fi

if ! command -v gh >/dev/null 2>&1; then
  echo "gh is required to publish releases" >&2
  exit 1
fi
if ! gh auth status >/dev/null 2>&1; then
  echo "gh is not authenticated; run: gh auth login" >&2
  exit 1
fi

read_version() {
  awk '
    /^\[workspace.package\]/ { in_section = 1; next }
    /^\[/ { in_section = 0 }
    in_section && /^version = / { gsub(/"/, "", $3); print $3; exit }
  ' Cargo.toml
}

version="$(read_version)"
tag="v${version}"
echo "Building RelayDeck ${version} from current workspace"
bash scripts/package-linux.sh

arch="$(uname -m)"
tarball="dist/release/relaydeck-${version}-linux-${arch}.tar.gz"
if [[ ! -f "${tarball}" ]]; then
  echo "missing release tarball: ${tarball}" >&2
  exit 1
fi
if [[ ! -f dist/release/SHA256SUMS ]]; then
  echo "missing checksums: dist/release/SHA256SUMS" >&2
  exit 1
fi

assets=("${tarball}" "dist/release/SHA256SUMS")
shopt -s nullglob
debs=(dist/release/relaydeck_${version}_*.deb)
assets+=("${debs[@]}")
shopt -u nullglob

if gh release view "${tag}" -R "${repo}" >/dev/null 2>&1; then
  echo "Release ${tag} exists; overwriting release assets with latest build"
  gh release upload "${tag}" "${assets[@]}" -R "${repo}" --clobber
else
  gh release create "${tag}" -R "${repo}" \
    --title "RelayDeck ${version}" \
    --notes "RelayDeck ${version}"
  gh release upload "${tag}" "${assets[@]}" -R "${repo}"
fi

printf 'published: https://github.com/%s/releases/tag/%s\n' "${repo}" "${tag}"
