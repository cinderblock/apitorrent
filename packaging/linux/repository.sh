#!/usr/bin/env bash
# Build the apt and dnf repositories, as static files, from a directory of .deb and .rpm
# files. .github/workflows/packages.yml puts them on GitHub Pages.
#
#   packaging/linux/repository.sh <packages directory> <output directory>
#
# Needs apt-ftparchive (apt-utils), createrepo_c with rpm's own files, and gpg with one secret key, whose
# passphrase, if any, is in PACKAGE_SIGNING_KEY_PASSWORD.
#
#   deb/pool/…, deb/dists/stable/   apt (its index is signed: InRelease, Release.gpg)
#   rpm/<arch>/…, …/repodata/       dnf (packages and index are signed)
#   key.asc, apitorrent.sources, apitorrent.repo
set -euo pipefail

[ $# -eq 2 ] || { sed -n '2,13p' "$0" >&2; exit 2; }
packages=$(realpath "$1") out=$(realpath -m "$2") here=$(cd "$(dirname "$0")" && pwd)
[ ! -e "$out" ] || { echo "repository.sh: $out exists already" >&2; exit 1; }
sign() {
	gpg --batch --yes --quiet --digest-algo SHA256 --pinentry-mode loopback \
		--passphrase-file <(printf '%s' "${PACKAGE_SIGNING_KEY_PASSWORD:-}") "$@"
}

mkdir -p "$out"
gpg --batch --armor --export >"$out/key.asc"
[ -s "$out/key.asc" ] || { echo "repository.sh: gpg has no key" >&2; exit 1; }

# --- apt ---
mkdir -p "$out/deb/pool/main"
cp "$packages"/apitorrentd_*.deb "$out/deb/pool/main/"
cd "$out/deb"
for arch in amd64 arm64; do
	dir=dists/stable/main/binary-$arch
	mkdir -p "$dir"
	apt-ftparchive --arch "$arch" packages pool >"$dir/Packages"
	gzip -9kn "$dir/Packages"
done
apt-ftparchive \
	-o APT::FTPArchive::Release::Origin=apitorrent \
	-o APT::FTPArchive::Release::Label=apitorrent \
	-o APT::FTPArchive::Release::Suite=stable \
	-o APT::FTPArchive::Release::Codename=stable \
	-o APT::FTPArchive::Release::Components=main \
	-o APT::FTPArchive::Release::Architectures="amd64 arm64" \
	release dists/stable >Release.new
mv Release.new dists/stable/Release
sign --clearsign --output dists/stable/InRelease dists/stable/Release
sign --armor --detach-sign --output dists/stable/Release.gpg dists/stable/Release

# --- dnf ---
for arch in x86_64 aarch64; do
	mkdir -p "$out/rpm/$arch"
	cp "$packages"/apitorrentd-*."$arch".rpm "$out/rpm/$arch/"
	createrepo_c --quiet --general-compress-type=gz "$out/rpm/$arch"
	sign --armor --detach-sign --output "$out/rpm/$arch/repodata/repomd.xml.asc" "$out/rpm/$arch/repodata/repomd.xml"
done

cp "$here/package/deb/apitorrent.sources" "$here/package/rpm/apitorrent.repo" "$out/"
cat >"$out/index.html" <<'EOF'
<!doctype html>
<meta charset="utf-8">
<meta http-equiv="refresh" content="0; url=https://github.com/cinderblock/apitorrent#installing">
<title>apitorrent packages</title>
<p>The apt and dnf repositories of <a href="https://github.com/cinderblock/apitorrent#installing">apitorrent</a>.</p>
EOF
