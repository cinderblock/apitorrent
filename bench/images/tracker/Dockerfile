# syntax=docker/dockerfile:1
# opentracker, Debian's package from the pinned snapshot. It only hands out peer lists
# on the benchmark network; it isn't measured.
ARG BASE=apitorrent-bench/base
FROM ${BASE}
ARG OPENTRACKER_VERSION
RUN apt-get update \
 && apt-get install -y --no-install-recommends "opentracker=${OPENTRACKER_VERSION}" \
 && rm -rf /var/lib/apt/lists/*
CMD ["opentracker", "-i", "0.0.0.0", "-p", "6969", "-P", "6969"]
