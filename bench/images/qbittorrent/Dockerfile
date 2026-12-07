# syntax=docker/dockerfile:1
# qBittorrent-nox on libtorrent-rasterbar, both from upstream release tarballs, each with
# its own CMake Release build. LT_* picks the libtorrent line (2.1 by default, 1.2 for the
# appendix image), the same two builds qBittorrent itself ships.
ARG BUILDER=apitorrent-bench/builder
ARG BASE=apitorrent-bench/base

FROM ${BUILDER} AS build
ARG LT_URL
ARG LT_SHA256
ARG QBT_URL
ARG QBT_SHA256
WORKDIR /src
RUN fetch "$LT_URL" "$LT_SHA256" lt.tar.gz \
 && mkdir lt && tar xf lt.tar.gz -C lt --strip-components=1 \
 && cmake -S lt -B lt/build -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX=/opt/client -DCMAKE_INSTALL_LIBDIR=lib \
 && cmake --build lt/build \
 && cmake --install lt/build
RUN fetch "$QBT_URL" "$QBT_SHA256" qbt.tar.xz \
 && mkdir qbt && tar xf qbt.tar.xz -C qbt --strip-components=1 \
 && cmake -S qbt -B qbt/build -G Ninja -DCMAKE_BUILD_TYPE=Release -DGUI=OFF \
    -DCMAKE_PREFIX_PATH=/opt/client -DCMAKE_INSTALL_PREFIX=/opt/client \
 && cmake --build qbt/build \
 && cmake --install qbt/build \
 && rm -rf /opt/client/include /opt/client/share/man \
 && runtime-deps /opt/client libqt6sql6-sqlite

FROM ${BASE}
COPY --from=build /opt/client /opt/client
RUN apt-get update \
 && xargs -a /opt/client/runtime-packages.txt apt-get install -y --no-install-recommends \
 && rm -rf /var/lib/apt/lists/*
ENV LD_LIBRARY_PATH=/opt/client/lib
CMD ["/opt/client/bin/qbittorrent-nox", "--profile=/state", "--confirm-legal-notice"]
