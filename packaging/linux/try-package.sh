#!/usr/bin/env bash
# Install one release's package in a throwaway systemd container, for this machine's
# architecture, and check that it runs. .github/workflows/smoke.yml does it for each release.
#
#   packaging/linux/try-package.sh <version> <image> [directory of .deb and .rpm files]
#
# With a directory it installs that file, as someone who downloaded it would. Without one
# it follows README.md here: add the published repository, and install from it. Either way the
# signature must be of release/package-signing.asc. Needs Docker.
set -euo pipefail

[ $# -ge 2 ] || { sed -n '2,10p' "$0" >&2; exit 2; }
version=${1#v} image=$2 files=${3:-}
key=$(cd "$(dirname "$0")/../.." && pwd)/release/package-signing.asc
name=apitorrent-try-package-$$-$RANDOM
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; docker image rm "$name" >/dev/null 2>&1 || true' EXIT

case "$image" in
	debian* | ubuntu*) family=apt setup='apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get install -qy systemd systemd-sysv curl ca-certificates >/dev/null && rm -f /usr/sbin/policy-rc.d' ;; # it forbids starting services
	*) family=dnf setup='dnf install -qy systemd curl ca-certificates diffutils >/dev/null' ;;
esac
printf 'FROM %s\nLABEL sentinel.gc=ephemeral\nRUN %s\n' "$image" "$setup" | docker build -q -t "$name" - >/dev/null
docker run -d --name "$name" --cgroupns=private --cap-add SYS_ADMIN --cap-add SYS_PTRACE \
	--security-opt seccomp=unconfined --security-opt apparmor=unconfined --tmpfs /run --tmpfs /run/lock \
	"$name" sh -c 'mount -o remount,rw /sys/fs/cgroup && exec /sbin/init' >/dev/null
inside() { docker exec "$name" sh -ec "$1"; }
fail() { echo "FAILED on $image: $*" >&2; docker exec "$name" journalctl -u apitorrentd --no-pager -n 40 >&2 || true; exit 1; }
for _ in $(seq 60); do inside 'systemctl is-system-running 2>/dev/null | grep -Eq "running|degraded"' && break; sleep 1; done
# Not in /tmp: systemd mounts a new one over it.
docker cp -q "$key" "$name:/srv/key.asc"

site=https://cinderblock.github.io/apitorrent
if [ -n "$files" ]; then
	inside 'mkdir /srv/packages'
	docker cp -q "$(realpath "$files")/." "$name:/srv/packages/"
	if [ $family = apt ]; then
		inside 'DEBIAN_FRONTEND=noninteractive apt-get install -qy /srv/packages/apitorrentd_*_$(dpkg --print-architecture).deb' || fail install
	else
		inside 'rpm --import /srv/key.asc && rpm -K /srv/packages/apitorrentd-*.$(uname -m).rpm' || fail "the .rpm's signature"
		inside 'dnf install -y /srv/packages/apitorrentd-*.$(uname -m).rpm' || fail install
	fi
else
	inside "curl -fsSLo /srv/published.asc $site/key.asc && cmp /srv/published.asc /srv/key.asc" || fail "the published key isn't the repository's"
	if [ $family = apt ]; then
		inside "curl -fsSLo /usr/share/keyrings/apitorrent.asc $site/key.asc
			curl -fsSLo /etc/apt/sources.list.d/apitorrent.sources $site/apitorrent.sources
			apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get install -qy apitorrentd" || fail install
	else
		inside "curl -fsSLo /etc/yum.repos.d/apitorrent.repo $site/apitorrent.repo
			dnf install -y apitorrentd" || fail install
	fi
fi
[ $family = apt ] || inside 'systemctl enable --now apitorrentd'

for _ in $(seq 60); do inside 'curl -fsS http://127.0.0.1:8742/health' >/dev/null 2>&1 && ok=1 && break; sleep 1; done
[ -n "${ok:-}" ] || fail "no answer from the daemon"
inside 'uname -m; apitorrentd --version; apitorrent --version' | tee /dev/stderr | grep -cF "$version" | grep -qx 2 || fail "not version $version"
inside 'test -s /var/lib/apitorrent/setup-token' || fail "no setup token"

if [ $family = apt ]; then inside 'apt-get remove -qy apitorrentd'; else inside 'dnf remove -y apitorrentd'; fi || fail remove
inside '! systemctl is-active --quiet apitorrentd && test ! -e /usr/bin/apitorrentd && test -d /var/lib/apitorrent' || fail "remove left the wrong things"
echo "ok: $image $version"
