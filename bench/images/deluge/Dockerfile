# syntax=docker/dockerfile:1
# deluged 2.2.0 from the upstream source tarball, on libtorrent-rasterbar 2.0 (the line
# Deluge 2.2 is released against) with its Python bindings, CMake Release build. Deluge's
# Python dependencies come from the pinned Debian snapshot.
#
# This image also makes the benchmark's .torrent files (tools/make_torrents.py), with
# libtorrent's own torrent creator.
ARG BUILDER=apitorrent-bench/builder
ARG BASE=apitorrent-bench/base

FROM ${BUILDER} AS build
ARG LT_URL
ARG LT_SHA256
ARG DELUGE_URL
ARG DELUGE_SHA256
RUN apt-get update \
 && apt-get install -y --no-install-recommends python3-pip python3-wheel \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
RUN fetch "$LT_URL" "$LT_SHA256" lt.tar.gz \
 && mkdir lt && tar xf lt.tar.gz -C lt --strip-components=1 \
 && cmake -S lt -B lt/build -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX=/opt/client -DCMAKE_INSTALL_LIBDIR=lib \
    -Dpython-bindings=ON -Dpython-egg-info=ON \
    -DPython3_EXECUTABLE=/usr/bin/python3 \
 && cmake --build lt/build \
 && cmake --install lt/build
# Debian's pip puts a --prefix install under <prefix>/local unless the deb_system layout
# is asked for; the CMD below expects /opt/client/bin.
RUN fetch "$DELUGE_URL" "$DELUGE_SHA256" deluge.tar.xz \
 && mkdir deluge && tar xf deluge.tar.xz -C deluge --strip-components=1 \
 && DEB_PYTHON_INSTALL_LAYOUT=deb_system pip install --no-deps --no-build-isolation --break-system-packages \
    --prefix=/opt/client ./deluge \
 && test -x /opt/client/bin/deluged \
 && rm -rf /opt/client/include /opt/client/share/man \
 && runtime-deps /opt/client \
 # Where pip and CMake put the Python packages, for PYTHONPATH below.
 && find /opt/client -name 'deluge' -maxdepth 5 -type d -path '*-packages/*' | head -1 \
    | xargs dirname > /opt/client/site-dir \
 && find /opt/client -name 'libtorrent*.so' -path '*-packages*' | head -1 \
    | xargs dirname >> /opt/client/site-dir \
 && cat /opt/client/site-dir

FROM ${BASE}
COPY --from=build /opt/client /opt/client
ENV LD_LIBRARY_PATH=/opt/client/lib
RUN apt-get update \
 && xargs -a /opt/client/runtime-packages.txt apt-get install -y --no-install-recommends \
 && apt-get install -y --no-install-recommends \
    python3 python3-twisted python3-openssl python3-rencode python3-xdg \
    python3-setproctitle python3-zope.interface python3-mako python3-setuptools \
    python3-distro python3-pil \
 && rm -rf /var/lib/apt/lists/* \
 && sort -u /opt/client/site-dir > /usr/lib/python3/dist-packages/bench-client.pth \
 && python3 -c 'import libtorrent, deluge; print("libtorrent", libtorrent.__version__)'
CMD ["/opt/client/bin/deluged", "--do-not-daemonize", "--config", "/state", "--loglevel", "warning"]
