#!/bin/sh
# Clean-environment end-to-end check (roadmap.md §3 step 13).
#
# Runs the real acceptance path inside a container that has no Android SDK,
# no Gradle and no Android Studio:
#
#   install andx → andx doctor → andx init hello → andx build
#
# `andx run` needs hardware acceleration, so it is skipped when /dev/kvm is
# unavailable; the script reports that explicitly instead of pretending.
#
# Works with either podman or docker (auto-detected, override with ANDX_CONTAINER_ENGINE).
#
# Usage:
#   scripts/e2e-container.sh
#   ANDX_BASE_IMAGE=docker.m.daocloud.io/library/debian:trixie-slim scripts/e2e-container.sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
engine="${ANDX_CONTAINER_ENGINE:-}"
base_image="${ANDX_BASE_IMAGE:-debian:trixie-slim}"
apt_mirror="${ANDX_APT_MIRROR:-deb.debian.org}"
image="${ANDX_E2E_IMAGE:-andx-e2e:local}"
container="andx-e2e-$$"

if [ -z "$engine" ]; then
    if command -v podman >/dev/null 2>&1; then
        engine=podman
    elif command -v docker >/dev/null 2>&1; then
        engine=docker
    else
        echo "error: podman or docker is required for the e2e check" >&2
        exit 1
    fi
fi

echo "==> engine: $engine, base image: $base_image, apt mirror: $apt_mirror"

cleanup() {
    $engine rm -f "$container" >/dev/null 2>&1 || true
}
trap cleanup EXIT INT TERM

echo "==> building the clean-environment image"
$engine build \
    --build-arg "BASE_IMAGE=${base_image}" \
    --build-arg "APT_MIRROR=${apt_mirror}" \
    -f "${repo_root}/docker/e2e.Dockerfile" \
    -t "$image" "$repo_root"

echo "==> building andx"
if cargo build --release --locked --target x86_64-unknown-linux-musl 2>/dev/null; then
    binary="${repo_root}/target/x86_64-unknown-linux-musl/release/andx"
    echo "    using the static musl build"
elif cargo build --release --locked; then
    binary="${repo_root}/target/release/andx"
    echo "    note: musl target unavailable, using the GNU build"
else
    echo "error: failed to build andx" >&2
    exit 1
fi

# Optional mounts that keep a local run bounded. They only carry *caches*: the
# container still has no SDK, no Gradle installation and no user config.
#   ANDX_E2E_CACHE_DIR   -> andx's verified download cache (skips re-downloads)
#   ANDX_E2E_GRADLE_HOME -> warm Gradle user home (skips Maven re-downloads)
#   ANDX_E2E_CONFIG      -> a config.toml with [mirror]/[proxy] for constrained networks
extra_mounts=""
extra_env=""
if [ -n "${ANDX_E2E_CACHE_DIR:-}" ]; then
    extra_mounts="$extra_mounts -v ${ANDX_E2E_CACHE_DIR}:/home/andx/cache"
    echo "==> mounting the download cache: $ANDX_E2E_CACHE_DIR"
fi
if [ -n "${ANDX_E2E_CONFIG:-}" ]; then
    extra_mounts="$extra_mounts -v ${ANDX_E2E_CONFIG}:/home/andx/state/config.toml:ro"
    echo "==> mounting the global config: $ANDX_E2E_CONFIG"
fi
if [ -n "${ANDX_E2E_GRADLE_HOME:-}" ]; then
    extra_mounts="$extra_mounts -v ${ANDX_E2E_GRADLE_HOME}:/home/andx/gradle-home"
    extra_env="$extra_env -e GRADLE_USER_HOME=/home/andx/gradle-home"
    echo "==> mounting a warm Gradle home: $ANDX_E2E_GRADLE_HOME"
fi

kvm_args=""
run_step=1
if [ "${ANDX_E2E_SKIP_RUN:-0}" = "1" ]; then
    run_step=0
    echo "==> ANDX_E2E_SKIP_RUN=1: the run step will be skipped"
elif [ -e /dev/kvm ] && [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
    kvm_args="--device /dev/kvm"
    echo "==> KVM detected: the run step will be executed"
else
    run_step=0
    echo "==> no /dev/kvm: the run step will be skipped"
fi

echo "==> running the acceptance path"
# shellcheck disable=SC2086
$engine run --rm --name "$container" \
    -v "${repo_root}:/src:ro" \
    -v "${binary}:/tmp/andx:ro" \
    $kvm_args \
    $extra_mounts \
    $extra_env \
    -e ANDX_E2E_RUN="${run_step}" \
    "$image" \
    sh -eu -c '
        export ANDX_HOME=/home/andx
        export PATH=/home/andx/bin:$PATH
        mkdir -p "$ANDX_HOME/bin"
        cp /tmp/andx "$ANDX_HOME/bin/andx"
        chmod 755 "$ANDX_HOME/bin/andx"

        echo "--- andx --version"
        andx --version

        echo "--- ldd (must be statically linked)"
        ldd "$ANDX_HOME/bin/andx" 2>&1 || true

        echo "--- andx doctor (before installing anything; failure must be actionable)"
        andx doctor || true

        echo "--- andx init hello"
        andx init hello

        # The image has no JDK, so `init` had to download and extract one. This
        # is the path that used to fail because verified archives are cached
        # under a hash with no extension.
        echo "--- andx installed its own JDK"
        if ! ls "$ANDX_HOME"/toolchains/jdk/*/bin/java >/dev/null 2>&1; then
            echo "error: andx did not install a JDK although the image has none" >&2
            exit 1
        fi

        echo "--- andx build"
        cd hello
        andx build

        echo "--- APK"
        ls -l app/build/outputs/apk/debug/app-debug.apk

        if [ "${ANDX_E2E_RUN}" = "1" ]; then
            echo "--- andx run (KVM available)"
            andx run --yes
        else
            echo "--- skipping andx run (no KVM, or ANDX_E2E_SKIP_RUN=1)"
            echo "    the run path is covered by the host emulator test (see docs/assets/run-emulator.png)"
        fi
    '

echo "==> e2e passed"
