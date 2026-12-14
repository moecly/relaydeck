# Bundled Geo data

Release packages ship a pinned snapshot of `geoip.dat`, `geosite.dat`,
`country.mmdb`, and `ASN.mmdb` from the `release` branch of
[MetaCubeX/meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat).
The files are installed under `share/relaydeck/geo` and copied into the
mihomo `-d` core home only when the target file is missing or empty.
Existing user-updated files are never overwritten.

`checksums.txt` is the source of truth for the snapshot. Both
`scripts/package-linux.sh` and the Nix flake verify these hashes.
Downloads use the fixed `release` branch commit pinned in `flake.nix`
instead of the mutable `latest` release assets. `GeoLite2-ASN.mmdb` is
stored locally as `ASN.mmdb`.

## Refreshing the snapshot

1. Resolve the latest commit on the `release` branch.
2. Download `geoip.dat`, `geosite.dat`, `country.mmdb`, and
   `GeoLite2-ASN.mmdb` from that commit; rename `GeoLite2-ASN.mmdb` to
   `ASN.mmdb` or use the `GEO_DATA_DIR` layout.
3. Run `sha256sum` and update `checksums.txt`.
4. Convert each hash to SRI (`nix hash convert --hash-algo sha256 --to sri`),
   and update `geoRef`, `geoBase`, and the `fetchurl` pins in `flake.nix`
   plus `geo_ref` in `scripts/package-linux.sh`.
5. Update the snapshot commit, date, and hashes in `NOTICE`.
6. Rebuild the release package and verify with
   `tar -tzf dist/release/relaydeck-*-linux-*.tar.gz | grep share/relaydeck/geo`.

`scripts/package-linux.sh` caches downloads in `dist/geo-cache`. Set
`GEO_DATA_DIR` to a directory containing the four pinned files for an
offline build, or `GEO_CACHE_DIR` to move the cache.
