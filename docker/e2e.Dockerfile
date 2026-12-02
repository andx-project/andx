# Clean-machine end-to-end check for andx.
#
# The image intentionally contains nothing but curl, a shell and a JDK: no
# Android SDK, no Gradle, no Android Studio. That is the acceptance environment
# described in TARGET.md §22.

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

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        unzip \
        openjdk-21-jdk-headless \
    && rm -rf /var/lib/apt/lists/*

ENV LANG=C.UTF-8

WORKDIR /work
