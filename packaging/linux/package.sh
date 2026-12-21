#!/usr/bin/env bash
# Build the daemon's .deb and .rpm from an apitorrentd executable, with nfpm.
#
#   packaging/linux/package.sh <version> <amd64|arm64> <apitorrentd> <output directory>
#
# The packages bring the repository they're upgraded from, so they need its public key,
# release/package-signing.asc (scripts/package-signing-key.ts makes it). PACKAGE_KEY names
# another one, for tests. SIGNING_KEY_FILE, with NFPM_RPM_PASSPHRASE, signs the .rpm; the
# .deb is covered by the repository's signed index.
set -euo pipefail

[ $# -eq 4 ] || { sed -n '2,10p' "$0" >&2; exit 2; }
version=${1#v} arch=$2 binary=$(realpath "$3") out=$(realpath -m "$4")
cd "$(dirname "$0")/../.."
key=$(realpath "${PACKAGE_KEY:-release/package-signing.asc}")
[ -s "$key" ] || { echo "package.sh: no public key at $key" >&2; exit 1; }
[ -x "$binary" ] || { echo "package.sh: $binary isn't an executable" >&2; exit 1; }
mkdir -p "$out"

export VERSION=$version ARCH=$arch BINARY=$binary KEY=$key SIGNING_KEY_FILE=${SIGNING_KEY_FILE:-}
for packager in deb rpm; do
	nfpm package --config packaging/linux/package/nfpm.yaml --packager "$packager" --target "$out/"
done
