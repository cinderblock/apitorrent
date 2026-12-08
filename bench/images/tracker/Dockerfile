# syntax=docker/dockerfile:1
# opentracker, Debian's package from the pinned snapshot. It only hands out peer lists
# on the benchmark network; it isn't measured. Debian builds it with a whitelist, so each
# run mounts /tracker with opentracker.conf and whitelist.txt (the fixture's info
# hashes). curl lets the runner scrape it to see that the reference peers have announced.
ARG BASE=apitorrent-bench/base
FROM ${BASE}
ARG OPENTRACKER_VERSION
RUN apt-get update \
 && apt-get install -y --no-install-recommends "opentracker=${OPENTRACKER_VERSION}" curl \
 && rm -rf /var/lib/apt/lists/*
CMD ["opentracker", "-f", "/tracker/opentracker.conf", "-i", "0.0.0.0", "-p", "6969", "-P", "6969"]
