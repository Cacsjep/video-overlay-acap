# Build image for both apps: the ACAP Native SDK plus Rust for aarch64 and FFmpeg's decoders. build.ps1 builds this
# image once; scripts/docker-build.sh then copies the project into a container of it (to /src, no
# folder is shared) and runs scripts/build.sh there.
ARG SDK_VERSION=12.11.0
FROM axisecp/acap-native-sdk:${SDK_VERSION}-aarch64-ubuntu24.04

ENV RUSTUP_HOME=/opt/rust/rustup \
    CARGO_HOME=/opt/rust/cargo \
    PATH=/opt/rust/cargo/bin:${PATH}

# A native compiler for build scripts; the SDK image has only the cross one.
RUN apt-get update && apt-get install -y --no-install-recommends gcc libc6-dev && rm -rf /var/lib/apt/lists/*

RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.100.1 -t aarch64-unknown-linux-gnu

# Rust links with the SDK's cross compiler, which needs the SDK environment (sysroot, flags). The
# compiler line is read from that environment once, here: sourcing it at link time fails, because
# cargo sets LD_LIBRARY_PATH and the SDK script refuses to run with it.
RUN bash -c '. /opt/axis/acapsdk/environment-setup* >/dev/null && printf "#!/bin/bash\nexec %s \"\$@\"\n" "$CC" > /usr/local/bin/acap-cc' \
    && chmod +x /usr/local/bin/acap-cc && cat /usr/local/bin/acap-cc
ENV CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=/usr/local/bin/acap-cc

# FFmpeg for the camera, as static libraries in /opt/ffmpeg: the decoders and file formats uploads
# come in, and the MPEG-2 encoder with the transport stream writer the app converts them with.
# Only what is listed; LGPL parts only. The source is checked against
# the checksum it had when this line was written.
ARG FFMPEG_VERSION=7.1.1
ARG FFMPEG_SHA256=733984395e0dbbe5c046abda2dc49a5544e7e0e1e2366bba849222ae9e3a03b1
RUN apt-get update && apt-get install -y --no-install-recommends xz-utils && rm -rf /var/lib/apt/lists/*     && mkdir -p /opt/ffsrc && cd /opt/ffsrc     && curl -fsSL -o /tmp/ffmpeg.tar.xz https://ffmpeg.org/releases/ffmpeg-${FFMPEG_VERSION}.tar.xz     && echo "${FFMPEG_SHA256}  /tmp/ffmpeg.tar.xz" | sha256sum -c -     && tar -xJf /tmp/ffmpeg.tar.xz --strip-components=1 && rm /tmp/ffmpeg.tar.xz     && bash -c '. /opt/axis/acapsdk/environment-setup* >/dev/null && ./configure --prefix=/opt/ffmpeg        --enable-cross-compile --arch=aarch64 --target-os=linux --cc="$CC" --ar="$AR" --ranlib="$RANLIB" --nm="$NM" --strip="$STRIP"        --disable-everything --disable-programs --disable-doc --disable-network --disable-autodetect        --disable-avdevice --disable-swresample --disable-avfilter        --enable-decoder=mpeg2video,mpeg1video,h264,hevc,mpeg4,vp8,vp9 --enable-parser=mpegvideo,h264,hevc,mpeg4video,vp8,vp9 --enable-demuxer=mpegvideo,h264,hevc,mpegts,mpegps,mov,matroska,avi --enable-encoder=mpeg2video --enable-muxer=mpegts        --enable-protocol=file --enable-static --disable-shared --enable-pic --enable-pthreads --disable-debug        && make -j"$(nproc)" && make install'     && rm -rf /opt/ffsrc
ENV FFMPEG_DIR=/opt/ffmpeg

# An ffmpeg that runs in this image, for scripts/convert.sh and scripts/testclips.sh (not part of the app).
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg && rm -rf /var/lib/apt/lists/*

WORKDIR /src
