# Linux packages of the daemon

**Not published yet:** the apt and dnf repositories start with the first release that has signed packages
([`release/README.md`](../../release/README.md)). Until then, use the [install script](../../README.md#installing).

The package is `apitorrentd`, for x86-64 and ARM64 (`amd64` and `arm64`), on any distribution with systemd and glibc 2.28
or newer: Debian 10, Ubuntu 20.04, RHEL 8, Fedora, and later. The x86-64 package is tested on Debian 12 and 13, Ubuntu 22.04 and
26.04, Rocky Linux 8 and 10, and the current Fedora. The desktop app's package is `apitorrent`; both can be
installed together.

If you used the install script before, run it with `--uninstall` first. Your data and settings stay, and the package uses
them. It refuses to install while the script's service exists.

## Debian and Ubuntu

```sh
sudo curl -fsSLo /usr/share/keyrings/apitorrent.asc https://cinderblock.github.io/apitorrent/key.asc
sudo curl -fsSLo /etc/apt/sources.list.d/apitorrent.sources https://cinderblock.github.io/apitorrent/apitorrent.sources
sudo apt update && sudo apt install apitorrentd
```

The daemon starts right away.

## Fedora, RHEL, Rocky Linux, and AlmaLinux

```sh
sudo curl -fsSLo /etc/yum.repos.d/apitorrent.repo https://cinderblock.github.io/apitorrent/apitorrent.repo
sudo dnf install apitorrentd
sudo systemctl enable --now apitorrentd
```

## After installing

- **The first admin:** `sudo cat /var/lib/apitorrent/setup-token` on the server shows the setup token. From another
  computer, forward the port from there: `ssh -N -L 8742:localhost:8742 your-server`. Then enter the token at
  `http://localhost:8742/setup`, or in the desktop app.
- **Settings** go in `/etc/apitorrent/apitorrentd.env`. Restart `apitorrentd` after a change. Upgrades don't change that
  file.
- **To run as another user,** such as Deluge's when moving from it, run `sudo systemctl edit apitorrentd`, add
  `[Service]` and `User=deluge`, and restart. systemd gives `/var/lib/apitorrent` to that user.
- **Upgrades:** `apt upgrade` and `dnf upgrade` bring new versions and restart the daemon.
- **Removing the package** keeps the data and downloads in `/var/lib/apitorrent`.

A downloaded `.deb` or `.rpm` adds the repository too, so it is upgraded the same way.

## How they're made

| File | |
| --- | --- |
| `package.sh` | Builds the `.deb` and `.rpm` from an executable, with nfpm and `package/nfpm.yaml` |
| `repository.sh` | Builds the signed apt and dnf repositories from a directory of packages |
| `test-packages.sh` | Installs, upgrades, and removes them in systemd containers of several distributions |
| `try-package.sh` | Installs a release's package, or the repository's, in a container; `smoke.yml` runs it for each release |
| `tools.sh` | Downloads the pinned cargo-zigbuild and nfpm |

`release.yml` builds the packages, and `packages.yml` the repositories, when a release is published. Without the signing
key, both skip them.
