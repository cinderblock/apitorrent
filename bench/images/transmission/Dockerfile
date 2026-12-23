# syntax=docker/dockerfile:1
# transmission-daemon from the upstream release tarball (which bundles its third-party
# code), CMake Release build, daemon only.
ARG BUILDER=apitorrent-bench/builder
ARG BASE=apitorrent-bench/base

FROM ${BUILDER} AS build
ARG TR_URL
ARG TR_SHA256
WORKDIR /src
RUN fetch "$TR_URL" "$TR_SHA256" tr.tar.xz \
 && mkdir tr && tar xf tr.tar.xz -C tr --strip-components=1 \
 && cmake -S tr -B tr/build -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX=/opt/client \
    -DENABLE_DAEMON=ON -DENABLE_GTK=OFF -DENABLE_QT=OFF -DENABLE_MAC=OFF \
    -DENABLE_CLI=OFF -DENABLE_UTILS=OFF -DENABLE_TESTS=OFF -DINSTALL_WEB=OFF \
 && cmake --build tr/build \
 && cmake --install tr/build \
 && rm -rf /opt/client/share/man \
 && runtime-deps /opt/client

FROM ${BASE}
COPY --from=build /opt/client /opt/client
RUN apt-get update \
 && xargs -a /opt/client/runtime-packages.txt apt-get install -y --no-install-recommends \
 && rm -rf /var/lib/apt/lists/*
CMD ["/opt/client/bin/transmission-daemon", "--foreground", "--config-dir", "/state"]
