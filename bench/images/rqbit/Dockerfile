# syntax=docker/dockerfile:1
# rqbit from its git tag (commit checked), with its own Cargo.lock, release profile and
# default features, as released (its web UI is built with npm).
ARG RUST
ARG BASE=apitorrent-bench/base

FROM ${RUST} AS build
ARG RQBIT_REPO
ARG RQBIT_COMMIT
RUN apt-get update \
 && apt-get install -y --no-install-recommends git pkg-config libssl-dev nodejs npm \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
RUN git init rqbit && cd rqbit \
 && git fetch --depth 1 "$RQBIT_REPO" "$RQBIT_COMMIT" \
 && git checkout FETCH_HEAD \
 && test "$(git rev-parse HEAD)" = "$RQBIT_COMMIT" \
 && cargo build --release --locked -p rqbit \
 && install -D target/release/rqbit /opt/client/bin/rqbit

FROM ${BASE}
COPY --from=build /opt/client /opt/client
CMD ["/opt/client/bin/rqbit"]
