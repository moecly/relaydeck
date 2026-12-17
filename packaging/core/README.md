# Bundled mihomo

Release packages include a static mihomo binary at
`share/relaydeck/core/mihomo`. `scripts/package-linux.sh` downloads the
official MetaCubeX/mihomo Linux release `v1.19.34` and verifies its
SHA-256 before unpacking it.

The daemon resolves the core in this order:

1. explicit external `core.binary`
2. managed version under `<data_dir>/core/mihomo/current`
3. bundled `share/relaydeck/core/mihomo`
4. `PATH`

`RELAYDECK_CORE_BUNDLE` can point to another bundle directory (containing
`mihomo`) for tests or non-standard installs.

`scripts/package-linux.sh` uses `MIHOMO_BINARY` when set; otherwise it
downloads and verifies the official release binary into
`dist/mihomo-cache` and copies the static binary into the package.
