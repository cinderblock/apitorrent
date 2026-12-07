# syntax=docker/dockerfile:1
# Toolchain for the C and C++ clients, on the same base as the runtime images. Each
# project is built with its own release build type; see each client's Dockerfile.
ARG BASE=apitorrent-bench/base
FROM ${BASE}
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
    build-essential cmake ninja-build pkg-config autoconf automake libtool \
    curl xz-utils git \
    libssl-dev zlib1g-dev libboost-dev libboost-system-dev libboost-python-dev \
    python3-dev python3-setuptools \
    qt6-base-dev qt6-base-private-dev qt6-tools-dev qt6-tools-dev-tools \
    libcurl4-openssl-dev libevent-dev libpsl-dev libdeflate-dev libminiupnpc-dev libnatpmp-dev \
    libsystemd-dev libncurses-dev \
 && rm -rf /var/lib/apt/lists/*
# fetch URL SHA256 OUT: download a pinned source and refuse it if the hash differs.
RUN printf '%s\n' '#!/bin/sh' 'set -eu' \
    'curl -fsSL --retry 3 -o "$3" "$1"' \
    'echo "$2  $3" | sha256sum -c -' > /usr/local/bin/fetch \
 && chmod +x /usr/local/bin/fetch
# runtime-deps DIR: the Debian packages that provide the shared libraries DIR's binaries
# link to (outside DIR), written to DIR/runtime-packages.txt for the runtime stage.
COPY --chmod=0755 runtime-deps /usr/local/bin/runtime-deps
ENTRYPOINT []
