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

Debian package:

```bash
sudo dpkg -i relaydeck_<version>_<arch>.deb
systemctl --user enable --now relaydeck-helper.service
systemctl --user enable --now relaydeck.service
```

TUN requires a capability on the mihomo binary:

```bash
sudo setcap cap_net_admin,cap_net_raw+ep "$(command -v mihomo)"
```

Uninstall preserves `~/.config/relaydeck` and `~/.local/share/relaydeck` profiles.
