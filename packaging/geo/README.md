# Bundled Geo data

Release packages ship a pinned snapshot of `geoip.dat`, `geosite.dat`,
`country.mmdb`, and `ASN.mmdb` from
[MetaCubeX/meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat).
The files are installed under `share/relaydeck/geo` and copied into the
mihomo `-d` core home only when the target file is missing or empty.
Existing user-updated files are never overwritten.

`checksums.txt` is the source of truth for the snapshot. Both
`scripts/package-linux.sh` and the Nix flake verify these hashes.

## Refreshing the snapshot

1. Download the four files from the release assets.
2. Run `sha256sum` and update `checksums.txt`.
3. Convert each hash to SRI (`nix hash convert --hash-algo sha256 --to sri`)
   and update the `fetchurl` pins in `flake.nix`.
4. Update the snapshot date in `NOTICE`.
5. Rebuild the release package and verify with
   `tar -tzf dist/release/relaydeck-*-linux-*.tar.gz | grep share/relaydeck/geo`.

`scripts/package-linux.sh` caches downloads in `dist/geo-cache`. Set
`GEO_DATA_DIR` to a directory containing the four pinned files for an
offline build, or `GEO_CACHE_DIR` to move the cache.
