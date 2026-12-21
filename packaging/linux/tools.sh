#!/usr/bin/env bash
# Download the pinned packaging tools for this machine's architecture into a directory,
# and check them: cargo-zigbuild (builds against an old glibc; it needs `zig` on the PATH)
# and nfpm (makes .deb and .rpm files).
#
#   packaging/linux/tools.sh <directory>
set -euo pipefail

[ $# -eq 1 ] || { sed -n '2,6p' "$0" >&2; exit 2; }
mkdir -p "$1"
cd "$1"
case "$(uname -m)" in
	x86_64)
		zigbuild=x86_64-unknown-linux-gnu zigbuild_sha=58b40e7992d49d967f0f024577d608524ef10dc125ea6edc5aa9ab5828c80ecd
		nfpm=x86_64 nfpm_sha=494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15
		;;
	aarch64)
		zigbuild=aarch64-unknown-linux-gnu zigbuild_sha=87ebabb438bd71cc31c1a8602dd9e1d7c227f84aa120f85d57b3477d3bab9c38
		nfpm=arm64 nfpm_sha=c8fbda66464c76d0dff238ac6edbca5d818c14b333a10611f7dd9a492b7cefde
		;;
	*) echo "tools.sh: no pinned tools for $(uname -m)" >&2; exit 1 ;;
esac

fetch() { # URL FILE SHA256
	curl -fsSL --proto '=https' --retry 3 -o "$2" "$1"
	echo "$3  $2" | sha256sum --check --quiet
}

fetch "https://github.com/rust-cross/cargo-zigbuild/releases/download/v0.25.1/cargo-zigbuild-$zigbuild.tar.xz" zigbuild.tar.xz "$zigbuild_sha"
tar xf zigbuild.tar.xz --strip-components=1 --wildcards '*/cargo-zigbuild'
fetch "https://github.com/goreleaser/nfpm/releases/download/v2.49.2/nfpm_2.49.2_Linux_$nfpm.tar.gz" nfpm.tar.gz "$nfpm_sha"
tar xf nfpm.tar.gz nfpm
rm zigbuild.tar.xz nfpm.tar.gz
./nfpm --version | head -n 1
