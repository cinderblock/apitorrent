#!/bin/sh
# Try install-dlnad.sh for real, on a machine with systemd that may be changed (CI's):
#
#   sudo sh packaging/linux/test-install-dlnad.sh target/debug/apitorrent-dlnad
#
# From a folder with the script and a config file, as on a USB stick, it installs, keeps and
# replaces the config file, and uninstalls. The server in the config can't be reached, which the
# program waits out.
set -eu

BINARY=$1
[ ! -e /opt/apitorrent-dlnad ] || { echo "/opt/apitorrent-dlnad is there already"; exit 1; }
STICK=$(mktemp -d)
cp "$(dirname -- "$0")/install-dlnad.sh" "$STICK/"
cat >"$STICK/apitorrent-dlnad.yml" <<'EOF'
upstream:
  urls:
    - https://server.invalid
    - url: https://relay.invalid
      priority: 1
  token: not-a-real-token
tv:
  interfaces: [auto]
cache:
  max-size: 1 GiB
EOF
# As it was before 0.6.8.
cat >"$STICK/old.toml" <<'EOF'
[upstream]
url = "https://server.invalid"
token = "not-a-real-token"
[tv]
interfaces = ["auto"]
[cache]
max-size = "1 GiB"
EOF

fail() { echo "FAILED: $*"; journalctl -u apitorrent-dlnad --no-pager -n 50 || true; exit 1; }
install() { sh "$STICK/install-dlnad.sh" --binary "$BINARY" "$@"; }
installed=/opt/apitorrent-dlnad/apitorrent-dlnad.yml
old=/opt/apitorrent-dlnad/apitorrent-dlnad.toml

install
systemctl is-active --quiet apitorrent-dlnad || fail "it isn't running"
systemctl is-enabled --quiet apitorrent-dlnad || fail "it doesn't start with the machine"
[ "$(stat -c '%a %U %G' $installed)" = "640 root apitorrent-dlnad" ] || fail "others can read the token"
[ "$(ps -o user:32= -C apitorrent-dlnad | tr -d ' ')" = apitorrent-dlnad ] || fail "it runs as someone else"
[ -s /opt/apitorrent-dlnad/apitorrent-dlnad-data/state.json ] || fail "it keeps nothing"

echo '# changed' >>"$STICK/apitorrent-dlnad.yml"
install
! grep -q '# changed' $installed || fail "the config file was replaced unasked"
install --config "$STICK/apitorrent-dlnad.yml"
grep -q '# changed' $installed || fail "the config file wasn't replaced"

# A TOML file from before still works, and an upgrade keeps it.
install --config "$STICK/old.toml"
[ -e $old ] && [ ! -e $installed ] || fail "there isn't one config file, but two or none"
[ "$(stat -c '%a %U %G' $old)" = "640 root apitorrent-dlnad" ] || fail "others can read the token"
install
[ -e $old ] && [ ! -e $installed ] || fail "an upgrade didn't keep the TOML file"
systemctl is-active --quiet apitorrent-dlnad || fail "it doesn't run with a TOML file"
install --config "$STICK/apitorrent-dlnad.yml"
[ -e $installed ] && [ ! -e $old ] || fail "the TOML file is still there"

# One that can't work is noticed.
sed 's/max-size/max-sized/' "$STICK/apitorrent-dlnad.yml" >"$STICK/wrong.yml"
! install --config "$STICK/wrong.yml" || fail "a wrong config file went unnoticed"

sh "$STICK/install-dlnad.sh" --uninstall
! systemctl is-active --quiet apitorrent-dlnad || fail "it still runs"
[ ! -e /opt/apitorrent-dlnad/apitorrent-dlnad ] || fail "the program is still there"
[ -e $installed ] || fail "the config file is gone"
echo "install-dlnad.sh works."
