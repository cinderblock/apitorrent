# syntax=docker/dockerfile:1
# The harness itself: Bun for the TypeScript runner, the Docker CLI to start containers,
# and the Linux tools it uses from outside the clients (ip, tc, nft, ethtool, nsenter,
# perf, iperf3, fincore). It runs privileged in the host's PID and cgroup namespaces.
ARG BUN
ARG DOCKER_CLI
ARG BASE=apitorrent-bench/base

FROM ${BUN} AS bun
FROM ${DOCKER_CLI} AS docker

FROM ${BASE}
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
    iproute2 nftables ethtool util-linux util-linux-extra procps linux-perf iperf3 iputils-ping openssl \
    python3 \
 && rm -rf /var/lib/apt/lists/*
COPY --from=bun /usr/local/bin/bun /usr/local/bin/bun
COPY --from=docker /usr/local/bin/docker /usr/local/bin/docker
# BuildKit builds go through the buildx plugin.
COPY --from=docker /usr/local/libexec/docker/cli-plugins/docker-buildx /usr/local/libexec/docker/cli-plugins/docker-buildx
ENTRYPOINT []
