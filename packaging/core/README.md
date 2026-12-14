# Bundled mihomo

Release packages include a static mihomo binary at
`share/relaydeck/core/mihomo`. It is built by the Nix flake from the
Nixpkgs revision in `flake.lock`:

```bash
nix build .#core --no-link --print-out-paths
```

The daemon resolves the core in this order:

1. explicit external `core.binary`
2. managed version under `<data_dir>/core/mihomo/current`
3. bundled `share/relaydeck/core/mihomo`
4. `PATH`

`RELAYDECK_CORE_BUNDLE` can point to another bundle directory (containing
`mihomo`) for tests or non-standard installs.

`scripts/package-linux.sh` uses `MIHOMO_BINARY` when set; otherwise it
builds `.#core` with Nix and copies the static binary into the package.
