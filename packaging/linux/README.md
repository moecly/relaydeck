# RelayDeck Linux package

This directory is the staged payload for the portable tarball and Debian package.

Tarball install (user-local, no root):

```bash
tar -xzf relaydeck-<version>-linux-<arch>.tar.gz
cd relaydeck-<version>-linux-<arch>
./install.sh
systemctl --user enable --now relaydeck.service
relaydeck web url
```

`install.sh` also installs the desktop launcher and 128×128 icon under
`~/.local/share/applications` and `~/.local/share/icons`.
It also installs bash, zsh, and fish completions under `~/.local/share`.

Debian package:

```bash
sudo dpkg -i relaydeck_<version>_<arch>.deb
systemctl --user enable --now relaydeck-helper.service
systemctl --user enable --now relaydeck.service
```

The desktop shell loads the StatusNotifier tray through
`libayatana-appindicator3`. The Debian package declares it as a runtime
dependency; tarball users on distributions without it can install the
equivalent package. If the tray backend cannot be loaded, RelayDeck logs a
warning and still opens the normal window and WebUI.

TUN requires a capability on the mihomo binary:

```bash
sudo setcap cap_net_admin,cap_net_raw+ep "$(command -v mihomo)"
```

Uninstall preserves `~/.config/relaydeck` and `~/.local/share/relaydeck` profiles.
