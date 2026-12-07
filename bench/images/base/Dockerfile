# syntax=docker/dockerfile:1
# The runtime base every benchmark container shares: one Debian release, one glibc, one
# OpenSSL, with packages from a fixed snapshot so a rebuild gets the same versions.
ARG DEBIAN
FROM ${DEBIAN}
ARG DEBIAN_SNAPSHOT
RUN rm -f /etc/apt/sources.list.d/debian.sources \
 && printf '%s\n' \
    "Types: deb" \
    "URIs: http://snapshot.debian.org/archive/debian/${DEBIAN_SNAPSHOT}" \
    "Suites: trixie trixie-updates" \
    "Components: main" \
    "Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg" \
    "" \
    "Types: deb" \
    "URIs: http://snapshot.debian.org/archive/debian-security/${DEBIAN_SNAPSHOT}" \
    "Suites: trixie-security" \
    "Components: main" \
    "Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg" \
    > /etc/apt/sources.list.d/snapshot.sources \
 # Snapshot Release files are past their Valid-Until date; signatures are still checked.
 && echo 'Acquire::Check-Valid-Until "false";' > /etc/apt/apt.conf.d/99snapshot \
 && apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libssl3t64 zlib1g \
 && rm -rf /var/lib/apt/lists/*
COPY --chmod=0755 bench-entry /usr/local/bin/bench-entry
ENTRYPOINT ["/usr/local/bin/bench-entry"]
