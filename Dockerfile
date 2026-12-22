# syntax=docker/dockerfile:1
#
# The apitorrent daemon, apitorrentd, with the web UI and the first-party plugins built in:
# the image published as ghcr.io/cinderblock/apitorrent (see "Docker" in the README).
#
#   docker build -t apitorrent .
#
# Each architecture is built natively (release.yml uses an amd64 and an arm64 runner). The
# web UI and the plugin bundles are the same everywhere, so that stage runs on the build
# machine's own platform.
#
# Base images are pinned by digest; Dependabot moves the tag and the digest together.

# --- The web UI and the first-party plugin bundles -----------------------------------------

FROM --platform=$BUILDPLATFORM oven/bun:1.4.5@sha256:3aa040e5445efa09d75bb428a64ba50db13e2b3ac9b6b0c7f145615f62b2ee18 AS web
WORKDIR /src
# The plugin SDK and first-party plugins (the root workspace), built to dist/first-party-plugins.
COPY package.json bun.lock ./
COPY packages packages
COPY plugins plugins
COPY scripts/build-first-party.ts scripts/
RUN --mount=type=cache,target=/root/.bun/install/cache \
    bun install --frozen-lockfile \
 && bun run build:first-party
# The web UI (its own lockfile), built to web/dist.
COPY web web
RUN --mount=type=cache,target=/root/.bun/install/cache \
    cd web \
 && bun install --frozen-lockfile \
 && bun run build

# --- apitorrentd -------------------------------------------------------------------------

# The same build as release.yml's daemon job. Debian 13, like the runtime image below, so
# the binary links against the glibc it runs with.
FROM rust:1.100.1-trixie@sha256:df62ac7989cb1de3fe91497ed50fdb5148534baafcb75bdabef0a5f7b965f7a2 AS daemon
ARG TARGETARCH
ENV CARGO_INCREMENTAL=0
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY .cargo .cargo
COPY crates crates
# A workspace member: cargo reads its manifest even though it isn't built here.
COPY apps apps
# The update-signing public key, compiled in (updates are off in the image; see below).
COPY release release
COPY --from=web /src/web/dist web/dist
COPY --from=web /src/dist/first-party-plugins dist/first-party-plugins
# The cache mounts only speed up rebuilds on one machine; the image never contains them.
RUN --mount=type=cache,target=/usr/local/cargo/registry,id=cargo-registry-$TARGETARCH \
    --mount=type=cache,target=/usr/local/cargo/git,id=cargo-git-$TARGETARCH \
    --mount=type=cache,target=/src/target,id=apitorrent-target-$TARGETARCH,sharing=locked \
    cargo build --release --locked -p apitorrentd --features embedded-ui,first-party-plugins \
 && install -D -m 0755 target/release/apitorrentd /out/bin/apitorrentd
# Under this name it is the command that controls a server.
RUN ln -s apitorrentd /out/bin/apitorrent
# The volumes' mount points, owned by the runtime user (the runtime image has no shell).
RUN install -d -m 0750 -o 65532 -g 65532 /out/state/config \
 && install -d -m 0755 -o 65532 -g 65532 /out/state/downloads

# --- The runtime image ---------------------------------------------------------------------

# Distroless "cc": glibc, libgcc, CA certificates and time zones, and nothing else (no
# shell, no package manager). Its "nonroot" user is UID/GID 65532.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd

LABEL org.opencontainers.image.title="apitorrent" \
      org.opencontainers.image.description="The apitorrent BitTorrent daemon, with its web UI" \
      org.opencontainers.image.source="https://github.com/cinderblock/apitorrent" \
      org.opencontainers.image.licenses="MIT"

COPY --from=daemon /out/bin/ /usr/local/bin/
COPY --from=daemon --chown=65532:65532 /out/state/ /
COPY LICENSE /usr/share/doc/apitorrent/LICENSE

# Every option is an APITORRENT_* variable (`apitorrentd --help`); these are the image's
# defaults, and `-e` or compose's `environment:` overrides any of them.
#
# The API listens on all of the container's addresses, in plain HTTP: the container's
# network is the boundary, and the port is published only to the host's loopback
# (`-p 127.0.0.1:8742:8742`), like the API's 127.0.0.1 default outside a container. Sign-in
# is required either way. Other machines reach it through a TLS reverse proxy
# (APITORRENT_TRUSTED_PROXIES, APITORRENT_PUBLIC_URLS) or built-in HTTPS; see the README.
#
# The peer and DHT ports are fixed so they can be published as they are. Updates come from
# pulling a new image, so the daemon doesn't look for releases itself.
#
# The last one is for `docker exec … apitorrent`: where it keeps its sign-ins.
ENV APITORRENT_DATA_DIR=/config \
    APITORRENT_DOWNLOAD_DIR=/downloads \
    APITORRENT_API=0.0.0.0:8742 \
    APITORRENT_ALLOW_INSECURE_LAN=true \
    APITORRENT_PEER_LISTEN=0.0.0.0:28742,[::]:28742 \
    APITORRENT_DHT_PORT=28743 \
    APITORRENT_NO_UPDATE_CHECK=true \
    APITORRENT_SERVERS_FILE=/config/command/servers.json

USER 65532:65532
VOLUME ["/config", "/downloads"]
# The API and web UI; the peer port (TCP, and UDP for uTP); the DHT.
EXPOSE 8742/tcp 28742/tcp 28742/udp 28743/udp

# `apitorrentd healthcheck` asks the daemon's GET /health at APITORRENT_API (pinning the
# served certificate's key when built-in HTTPS is on).
HEALTHCHECK --interval=30s --timeout=10s --start-period=1m --start-interval=2s --retries=3 \
    CMD ["/usr/local/bin/apitorrentd", "healthcheck"]

ENTRYPOINT ["/usr/local/bin/apitorrentd"]
