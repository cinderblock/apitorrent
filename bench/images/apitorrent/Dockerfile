# syntax=docker/dockerfile:1
# apitorrentd built the way release.yml builds the Linux x86_64 release: web UI and
# first-party plugins built with Bun, then `cargo build --release --locked` with
# `embedded-ui,first-party-plugins`, the repository's own release profile, and no
# target-cpu flags. Build context: the repository root at the commit under test.
ARG BUN
ARG RUST
ARG BASE=apitorrent-bench/base

FROM ${BUN} AS web
WORKDIR /repo
COPY . .
RUN cd web && bun install --frozen-lockfile && bun run build

FROM ${BUN} AS plugins
WORKDIR /repo
COPY . .
RUN bun install --frozen-lockfile && bun run build:first-party

FROM ${RUST} AS build
# rusty_v8 fetches its prebuilt static library with curl, as on the release runners.
RUN apt-get update \
 && apt-get install -y --no-install-recommends curl ca-certificates \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /repo
COPY . .
COPY --from=web /repo/web/dist web/dist
COPY --from=plugins /repo/dist/first-party-plugins dist/first-party-plugins
RUN cargo build --release --locked -p apitorrentd --features embedded-ui,first-party-plugins \
 && install -D target/release/apitorrentd /opt/client/bin/apitorrentd

FROM ${BASE}
COPY --from=build /opt/client /opt/client
CMD ["/opt/client/bin/apitorrentd"]
