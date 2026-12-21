#!/usr/bin/env bash
# Try the daemon's packages the way people use them, in throwaway systemd containers: add
# the repository, install, set up, upgrade, remove, and (apt) purge.
#
#   packaging/linux/test-packages.sh <old version's packages> <new version's packages> [image…]
#
# Each directory holds the .deb and .rpm of one version, made by package.sh with a key of
# which gpg has the secret half (for a test: a throwaway GNUPGHOME, and PACKAGE_KEY).
# Needs Docker, and what repository.sh needs. The images default to the oldest and the
# newest system of each family that the packages support. Everything is removed at the end.
set -euo pipefail

[ $# -ge 2 ] || { sed -n '2,12p' "$0" >&2; exit 2; }
old=$(realpath "$1") new=$(realpath "$2") here=$(cd "$(dirname "$0")" && pwd)
shift 2
[ $# -gt 0 ] || set -- debian:12 debian:13 ubuntu:22.04 ubuntu:26.04 rockylinux/rockylinux:8 rockylinux/rockylinux:10 fedora:latest

work=$(mktemp -d)
name=apitorrent-packages-test-$$-$RANDOM # $$ is 1 for each run in a container of its own
cleanup() {
	docker rm -f "$name" >/dev/null 2>&1 || true
	docker image rm "$name" >/dev/null 2>&1 || true
	rm -rf "$work"
}
trap cleanup EXIT

version_of() { basename "$1"/apitorrentd_*_amd64.deb | cut -d_ -f2 | cut -d- -f1; } # without the package's own -1
old_version=$(version_of "$old") new_version=$(version_of "$new")
echo "upgrade: $old_version -> $new_version"

# Two states of the repository: the old release alone, then with the new one.
mkdir "$work/both"
cp "$old"/* "$new"/* "$work/both/"
"$here/repository.sh" "$old" "$work/site-old"
"$here/repository.sh" "$work/both" "$work/site-new"

inside() { docker exec "$name" sh -ec "$1"; }
fail() { echo "FAILED on $image: $*" >&2; docker exec "$name" journalctl -u apitorrentd --no-pager -n 40 >&2 || true; exit 1; }
answers() { # VERSION
	for _ in $(seq 60); do
		if inside 'curl -fsS http://127.0.0.1:8742/health' >/dev/null 2>&1; then
			inside 'apitorrentd --version; apitorrent --version' | tee "$work/version"
			[ "$(grep -cF "$1" "$work/version")" = 2 ] || fail "not version $1"
			pid=$(inside 'systemctl show -p MainPID --value apitorrentd')
			inside "cmp /proc/$pid/exe /usr/bin/apitorrentd" || fail "the old program still runs"
			return
		fi
		sleep 1
	done
	fail "no answer from the daemon"
}
serve() { inside "rm -f /srv/www; ln -s /srv/$1 /srv/www"; }

for image in "$@"; do
	echo "=== $image"
	case "$image" in
		debian* | ubuntu*) family=apt setup='apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get install -qy systemd systemd-sysv curl ca-certificates python3 >/dev/null && rm -f /usr/sbin/policy-rc.d' ;; # it forbids starting services
		*) family=dnf setup='dnf install -qy systemd curl ca-certificates python3 diffutils >/dev/null' ;;
	esac
	printf 'FROM %s\nRUN %s\n' "$image" "$setup" | docker build -q -t "$name" - >/dev/null
	docker run -d --name "$name" --cgroupns=private --cap-add SYS_ADMIN --cap-add SYS_PTRACE \
		--security-opt seccomp=unconfined --security-opt apparmor=unconfined --tmpfs /run --tmpfs /run/lock \
		"$name" sh -c 'mount -o remount,rw /sys/fs/cgroup && exec /sbin/init' >/dev/null
	docker cp -q "$work/site-old" "$name:/srv/old"
	docker cp -q "$work/site-new" "$name:/srv/new"
	for _ in $(seq 30); do inside 'systemctl is-system-running 2>/dev/null | grep -Eq "running|degraded"' && break; sleep 1; done

	# The published address, answered in here: a name for this machine, and the site on it.
	serve old
	inside 'cd /srv && python3 -m http.server 8099 --bind 127.0.0.1 >/dev/null 2>&1 &'
	site=http://127.0.0.1:8099/www
	local_repo() { inside "sed -i 's,https://cinderblock.github.io/apitorrent,$site,' $1"; }

	# Install, by the README's steps.
	if [ $family = apt ]; then
		inside "sleep 1; curl -fsSLo /usr/share/keyrings/apitorrent.asc $site/key.asc
			curl -fsSLo /etc/apt/sources.list.d/apitorrent.sources $site/apitorrent.sources"
		local_repo /etc/apt/sources.list.d/apitorrent.sources
		inside 'apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get install -qy -o Dpkg::Options::=--force-confold apitorrentd' || fail install
	else
		inside "sleep 1; curl -fsSLo /etc/yum.repos.d/apitorrent.repo $site/apitorrent.repo"
		local_repo /etc/yum.repos.d/apitorrent.repo
		inside 'dnf install -y apitorrentd && systemctl enable --now apitorrentd' || fail install
	fi
	answers "$old_version"
	inside 'test -s /var/lib/apitorrent/setup-token' || fail "no setup token"
	inside '[ "$(stat -c %U:%a /var/lib/apitorrent)" = apitorrent:750 ] && [ "$(stat -c %U /proc/$(systemctl show -p MainPID --value apitorrentd))" = apitorrent ]' || fail "wrong owner"
	inside 'apitorrentd update 2>&1 | grep -E "is available|up to date"' || fail "update --check"

	# A setting, and another user: both survive the upgrade.
	inside 'echo APITORRENT_WRITE_SETUP_TOKEN=true >/dev/null
		sed -i "s/^#APITORRENT_API=.*/APITORRENT_API=127.0.0.1:8742/" /etc/apitorrent/apitorrentd.env
		useradd --create-home deluge
		mkdir -p /etc/systemd/system/apitorrentd.service.d
		printf "[Service]\nUser=deluge\n" >/etc/systemd/system/apitorrentd.service.d/override.conf
		systemctl daemon-reload && systemctl restart apitorrentd'
	answers "$old_version"
	inside '[ "$(stat -c %U /var/lib/apitorrent/setup-token)" = deluge ]' || fail "the data isn't the new user's"

	# Upgrade with everything else.
	serve new
	if [ $family = apt ]; then
		inside 'apt-get update -q && DEBIAN_FRONTEND=noninteractive apt-get upgrade -qy' || fail upgrade
	else
		inside 'dnf upgrade -y --refresh' || fail upgrade
	fi
	answers "$new_version"
	inside 'grep -q "^APITORRENT_API=127" /etc/apitorrent/apitorrentd.env' || fail "the settings were replaced"

	# Remove: the program goes, the data stays.
	if [ $family = apt ]; then inside 'apt-get remove -qy apitorrentd'; else inside 'dnf remove -y apitorrentd'; fi || fail remove
	inside '! systemctl is-active --quiet apitorrentd && test ! -e /usr/bin/apitorrentd && test -d /var/lib/apitorrent && test -e /etc/apitorrent/apitorrentd.env' || fail "remove left the wrong things"
	if [ $family = apt ]; then
		inside 'apt-get purge -qy apitorrentd && test ! -e /etc/apitorrent && test ! -e /etc/apt/sources.list.d/apitorrent.sources && test -d /var/lib/apitorrent' || fail purge
	fi

	# Next to install.sh's copy it refuses.
	inside 'printf "# Written by install.sh\n" >/etc/systemd/system/apitorrentd.service'
	docker cp -q "$new/." "$name:/tmp/"
	if [ $family = apt ]; then
		inside 'dpkg -i /tmp/apitorrentd_*_amd64.deb' && fail "installed over install.sh"
	else
		inside 'rpm -i /tmp/apitorrentd-*.x86_64.rpm' && fail "installed over install.sh"
	fi
	echo "ok: $image"
	docker rm -f "$name" >/dev/null
	docker image rm "$name" >/dev/null
done
