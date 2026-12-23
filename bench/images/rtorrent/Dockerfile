# syntax=docker/dockerfile:1
# rTorrent and its libtorrent (same version, as rTorrent requires) from the upstream
# release tarballs, autotools with their default flags. XML-RPC is built in (tinyxml2).
ARG BUILDER=apitorrent-bench/builder
ARG BASE=apitorrent-bench/base

FROM ${BUILDER} AS build
ARG LIB_URL
ARG LIB_SHA256
ARG RT_URL
ARG RT_SHA256
WORKDIR /src
RUN fetch "$LIB_URL" "$LIB_SHA256" lib.tar.gz \
 && mkdir lib && tar xf lib.tar.gz -C lib --strip-components=1 \
 && cd lib && ./configure --prefix=/opt/client && make -j"$(nproc)" && make install
RUN fetch "$RT_URL" "$RT_SHA256" rt.tar.gz \
 && mkdir rt && tar xf rt.tar.gz -C rt --strip-components=1 \
 && cd rt \
 && PKG_CONFIG_PATH=/opt/client/lib/pkgconfig ./configure --prefix=/opt/client \
    --with-xmlrpc-tinyxml2 \
 && make -j"$(nproc)" && make install \
 && rm -rf /opt/client/include /opt/client/share/man \
 && runtime-deps /opt/client

FROM ${BASE}
COPY --from=build /opt/client /opt/client
RUN apt-get update \
 && xargs -a /opt/client/runtime-packages.txt apt-get install -y --no-install-recommends \
 && rm -rf /var/lib/apt/lists/*
ENV LD_LIBRARY_PATH=/opt/client/lib HOME=/state TERM=dumb
CMD ["/opt/client/bin/rtorrent", "-n", "-o", "import=/state/rtorrent.rc"]
