#!/bin/sh
# Install, upgrade, remove, or only download apitorrent-dlnad on this machine. It shows your TVs what an
# apitorrent server elsewhere shares.
#
# Put this file in a folder with apitorrent-dlnad.yml, such as on a USB stick. The server makes that
# file in Settings > Media, with "Create token" under "Shared media access". Then, on the machine at home:
#
#   sudo sh install-dlnad.sh
#
# The program and its config file go in /opt/apitorrent-dlnad, and systemd starts it with the
# machine. Run this again to upgrade to the latest release.
set -eu

REPO=cinderblock/apitorrent
NAME=apitorrent-dlnad
PREFIX=/opt/$NAME
CONFIG=$PREFIX/$NAME.yml
# What it was before 0.6.8. The program still reads it.
OLD_CONFIG=$PREFIX/$NAME.toml
DATA=$PREFIX/$NAME-data
UNIT=/etc/systemd/system/$NAME.service
SVC_USER=$NAME

usage() {
	cat <<'EOF'
Usage: install-dlnad.sh [options]

  --config FILE     Use this config file, also in place of the one from the last install.
                    Default: the installed one, or else apitorrent-dlnad.yml (or .toml) next to this
                    script.
  --version vX.Y.Z  Install this release instead of the latest.
  --binary FILE     Install this apitorrent-dlnad instead of downloading one.
  --download        Only download the program, into the folder of this script. Needs no root,
                    and also works on macOS.
  --uninstall       Remove the service and the program. The config file and the saved copies stay.
  -h, --help        This help.
EOF
}

say() { printf '%s\n' "$*"; }
die() { printf 'install-dlnad.sh: %s\n' "$*" >&2; exit 1; }

HERE=$(cd -- "$(dirname -- "$0")" && pwd)
NEW_CONFIG='' VERSION='' BINARY='' DOWNLOAD='' UNINSTALL=''
while [ $# -gt 0 ]; do
	case "$1" in
		--config) [ $# -ge 2 ] || die "$1 needs a value"; NEW_CONFIG=$2; shift 2 ;;
		--version) [ $# -ge 2 ] || die "$1 needs a value"; VERSION=$2; shift 2 ;;
		--binary) [ $# -ge 2 ] || die "$1 needs a value"; BINARY=$2; shift 2 ;;
		--download) DOWNLOAD=1; shift ;;
		--uninstall) UNINSTALL=1; shift ;;
		-h | --help) usage; exit 0 ;;
		*) usage >&2; die "unknown option: $1" ;;
	esac
done

if [ -z "$DOWNLOAD" ]; then
	[ "$(uname -s)" = Linux ] || die "this sets $NAME up on Linux only. To only download it, add: --download"
	[ "$(id -u)" -eq 0 ] || die "run this as root: sudo sh install-dlnad.sh (or with --download, to only download the program)"
	[ -d /run/systemd/system ] || die "systemd isn't running here. Use --download, and start $NAME another way"
fi

if [ -n "$UNINSTALL" ]; then
	if [ -f "$UNIT" ]; then
		systemctl disable --now "$NAME.service" 2>/dev/null || true
		rm -f "$UNIT"
		systemctl daemon-reload
	fi
	rm -f "$PREFIX/$NAME"
	say "$NAME is removed. Its config file, with the API token, and any saved copies are still in $PREFIX."
	say "If you don't need them any more, delete that folder, and revoke the API token on the Account page of your apitorrent server."
	exit 0
fi

# --- The config file -----------------------------------------------------------------

# Looked for first, so that nothing is downloaded for nothing.
if [ -z "$DOWNLOAD" ]; then
	NEXT_TO_THIS=$HERE/$NAME.yml
	if [ ! -f "$NEXT_TO_THIS" ] && [ -f "$HERE/$NAME.toml" ]; then
		NEXT_TO_THIS=$HERE/$NAME.toml
	fi
	if [ -n "$NEW_CONFIG" ]; then
		[ -f "$NEW_CONFIG" ] || die "no such file: $NEW_CONFIG"
	elif [ -f "$CONFIG" ] || [ -f "$OLD_CONFIG" ]; then
		[ -f "$CONFIG" ] || CONFIG=$OLD_CONFIG
		if [ -f "$NEXT_TO_THIS" ] && ! cmp -s "$NEXT_TO_THIS" "$CONFIG"; then
			say "Keeping the installed config file, $CONFIG."
			say "To replace it with the one next to this script, add: --config '$NEXT_TO_THIS'"
		fi
	elif [ -f "$NEXT_TO_THIS" ]; then
		NEW_CONFIG=$NEXT_TO_THIS
	else
		die "there is no $NAME.yml in $HERE. Make one on your apitorrent server, in Settings > Media, and put it there, or add: --config FILE"
	fi
fi

# --- The program ---------------------------------------------------------------------

case "$(uname -s) $(uname -m)" in
	"Linux x86_64" | "Linux amd64") TARGET=x86_64-unknown-linux-gnu ;;
	"Linux aarch64" | "Linux arm64") TARGET=aarch64-unknown-linux-gnu ;;
	"Darwin arm64") TARGET=aarch64-apple-darwin ;;
	*) die "there is no $NAME for $(uname -s) on $(uname -m) yet" ;;
esac

fetch() { # URL FILE
	if command -v curl >/dev/null 2>&1; then
		curl -fsSL --proto '=https' --tlsv1.2 -o "$2" "$1"
	elif command -v wget >/dev/null 2>&1; then
		wget -q --https-only -O "$2" "$1"
	else
		die "this needs curl or wget to download. Install one of them, or download $NAME yourself and add: --binary FILE"
	fi
}

sha256() {
	if command -v sha256sum >/dev/null 2>&1; then
		sha256sum "$1" | cut -d' ' -f1
	else
		shasum -a 256 "$1" | cut -d' ' -f1
	fi
}

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM

if [ -n "$BINARY" ]; then
	[ -f "$BINARY" ] || die "no such file: $BINARY"
	cp "$BINARY" "$TMP/$NAME"
else
	if [ -n "$VERSION" ]; then
		base=https://github.com/$REPO/releases/download/$VERSION
	else
		base=https://github.com/$REPO/releases/latest/download
	fi
	fetch "$base/$NAME-manifest.json" "$TMP/manifest.json" ||
		die "couldn't download $base/$NAME-manifest.json. Check the internet connection${VERSION:+, and that there is a release $VERSION}"
	# The manifest lists one asset per target, one field per line: target, url, sha256.
	# shellcheck disable=SC2046 # two words wanted: the URL and the hash
	set -- $(awk -v t="\"$TARGET\"" '
		$1 == "\"target\":" { hit = ($2 == t "," || $2 == t) }
		hit && $1 == "\"url\":" { gsub(/[",]/, "", $2); url = $2 }
		hit && $1 == "\"sha256\":" { gsub(/[",]/, "", $2); print url, $2; exit }
	' "$TMP/manifest.json")
	[ $# -eq 2 ] || die "the release has no build for $TARGET"
	url=$1 want=$2
	version=$(awk -F'"' '$2 == "version" { print $4; exit }' "$TMP/manifest.json")
	say "Downloading $NAME $version for $TARGET..."
	fetch "$url" "$TMP/$NAME" || die "couldn't download $url"
	got=$(sha256 "$TMP/$NAME")
	[ "$got" = "$want" ] || die "the download is damaged: its SHA-256 is $got, but the manifest says $want. Run this script again"
fi
chmod 755 "$TMP/$NAME"

if [ -n "$DOWNLOAD" ]; then
	cp "$TMP/$NAME" "$HERE/$NAME"
	say "Downloaded to $HERE/$NAME."
	say "Start it with $NAME.yml in the same folder."
	exit 0
fi

# --- Files ---------------------------------------------------------------------------

if ! id "$SVC_USER" >/dev/null 2>&1; then
	nologin=$(command -v nologin || echo /usr/sbin/nologin)
	useradd --system --user-group --home-dir "$PREFIX" --no-create-home --shell "$nologin" --comment "$NAME" "$SVC_USER"
fi

install -d -m 755 "$PREFIX"
install -m 755 "$TMP/$NAME" "$PREFIX/$NAME.new"
# Tried here, not in $TMP: /tmp is often mounted noexec.
if ! why=$("$PREFIX/$NAME.new" --version 2>&1); then
	rm -f "$PREFIX/$NAME.new"
	die "$NAME doesn't run here (too old a glibc?): $why"
fi
mv -f "$PREFIX/$NAME.new" "$PREFIX/$NAME"
install -d -m 750 -o "$SVC_USER" -g "$SVC_USER" "$DATA"

if [ -n "$NEW_CONFIG" ]; then
	REPLACED=$OLD_CONFIG
	# The program goes by the ending.
	case "$NEW_CONFIG" in
		*.toml) REPLACED=$CONFIG CONFIG=$OLD_CONFIG ;;
	esac
	if [ "$NEW_CONFIG" != "$CONFIG" ]; then
		# Only root can change it, and only the service can read it: it has the token.
		install -m 640 -o root -g "$SVC_USER" "$NEW_CONFIG" "$CONFIG"
	fi
	# One of the two is read, so the other one would only leave its token there.
	[ "$NEW_CONFIG" = "$REPLACED" ] || rm -f "$REPLACED"
fi

cat >"$UNIT" <<EOF
# Written by install-dlnad.sh, which rewrites it on every run. The settings are in
# $CONFIG.
[Unit]
Description=apitorrent media server for TVs
Documentation=https://github.com/$REPO#readme
Wants=network-online.target
After=network-online.target

[Service]
User=$SVC_USER
Group=$SVC_USER
ExecStart=$PREFIX/$NAME
Restart=on-failure
RestartSec=10
LimitNOFILE=65536

NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=full
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
LockPersonality=yes

[Install]
WantedBy=multi-user.target
EOF

since=$(date '+%Y-%m-%d %H:%M:%S')
systemctl daemon-reload
systemctl enable "$NAME.service" 2>/dev/null
systemctl restart "$NAME.service"

# --- What next -----------------------------------------------------------------------

# A wrong token or address ends it within a few seconds.
sleep 5
say ""
journalctl -u "$NAME.service" --since "$since" --no-pager -o cat || true
say ""
systemctl is-active --quiet "$NAME.service" ||
	die "$NAME doesn't stay up; what it says is above. Correct $CONFIG, then run: sudo systemctl restart $NAME"
say "$("$PREFIX/$NAME" --version) is running, and starts with this machine."
say "  Settings: $CONFIG (after a change: sudo systemctl restart $NAME)"
say "  Log:      sudo journalctl -u $NAME -f"
say "If this machine has a firewall, let in TCP port 8743 (or the port in $CONFIG) and UDP port 1900 from your network."
if [ -n "$NEW_CONFIG" ] && [ "$NEW_CONFIG" != "$CONFIG" ]; then
	say "Your config file was copied to $CONFIG. The one you installed from still has the API token: $NEW_CONFIG"
	say "Delete it unless you'll set up another machine with it."
fi
