#!/bin/sh
# Before the files are unpacked, for .deb and .rpm alike.
set -e

# install.sh keeps its own copy up to date in /opt/apitorrent. Two services with one name
# would hide each other, and its data directory fits this package as it is.
unit=/etc/systemd/system/apitorrentd.service
if [ -f "$unit" ] && grep -q 'Written by install.sh' "$unit"; then
	cat >&2 <<'EOF'
apitorrentd is already installed here by install.sh, which updates itself.
To change to this package, remove that program first. Your torrents, data, and settings stay:

  curl -fsSL https://github.com/cinderblock/apitorrent/releases/latest/download/install.sh | sudo sh -s -- --uninstall

EOF
	exit 1
fi

if ! getent passwd apitorrent >/dev/null; then
	nologin=$(command -v nologin || echo /usr/sbin/nologin)
	useradd --system --user-group --home-dir /var/lib/apitorrent --no-create-home \
		--shell "$nologin" --comment apitorrent apitorrent
fi
