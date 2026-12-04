# Clean-machine end-to-end check for andx.
#
# The image intentionally contains nothing but curl and a shell: no JDK, no
# Android SDK, no Gradle, no Android Studio. That is the acceptance environment
# described in TARGET.md §22 — and it is the only way the *download* paths get
# exercised. An older image pre-installed openjdk-21, so `andx` always found a
# JDK and never had to install one; a name-based archive dispatch bug therefore
# survived every run (`unsupported archive format: fa348fb24ac7b275`).

# Base image is overridable so a registry mirror can be used:
#   podman build --build-arg BASE_IMAGE=<mirror>/library/debian:trixie-slim ...
ARG BASE_IMAGE=debian:trixie-slim
FROM ${BASE_IMAGE}

# Debian's default mirror is often throttled from inside containers; allow a
# faster mirror to be substituted at build time.
ARG APT_MIRROR=deb.debian.org
RUN if [ -f /etc/apt/sources.list.d/debian.sources ]; then \
        sed -i "s|deb.debian.org|${APT_MIRROR}|g" /etc/apt/sources.list.d/debian.sources; \
    else \
        sed -i "s|deb.debian.org|${APT_MIRROR}|g" /etc/apt/sources.list; \
    fi

# The headless emulator is a Linux desktop binary: it links against X11,
# PulseAudio and GL even when started with -no-window, and exits 127 without
# them. Keep the list minimal but complete for `andx run`.
ARG EMULATOR_RUNTIME=1

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        unzip \
    && if [ "$EMULATOR_RUNTIME" = "1" ]; then \
        apt-get install -y --no-install-recommends \
            libpulse0 \
            libx11-6 \
            libxcb1 \
            libxcomposite1 \
            libxcursor1 \
            libxdamage1 \
            libxext6 \
            libxfixes3 \
            libxi6 \
            libxrandr2 \
            libxrender1 \
            libxtst6 \
            libsm6 \
            libice6 \
            libgl1 \
            libnss3 \
            libgbm1 \
            libasound2t64; \
    fi \
    && rm -rf /var/lib/apt/lists/*

ENV LANG=C.UTF-8

WORKDIR /work
