# andx

Android development, the simple way.

**andx** is an orchestration layer for the official Android toolchain. It manages the
JDK, Android SDK and Gradle for you, so you never have to touch `JAVA_HOME`,
`ANDROID_HOME`, `sdkmanager` or the AGP/Gradle compatibility matrix.

```bash
andx init hello
cd hello
andx run
```

andx does **not** replace Gradle, AGP or the Android SDK — it drives them. The
generated project is an ordinary Gradle project: delete andx and
`./gradlew assembleDebug` still works.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/andx-project/andx/main/scripts/install.sh | sh
```

The installer downloads a static musl binary and verifies its sha256 checksum
against the published `.sha256` file before installing.

## Commands

| Command | Purpose |
|---|---|
| `andx init [name]` | Create a project (`--sync` refreshes managed Gradle regions) |
| `andx build` | Build the debug APK (`--release` needs `[signing]` in `andx.toml`) |
| `andx run` | Build, install and launch on a device or emulator |
| `andx doctor` | Check the environment and project health |
| `andx info` | Show version, paths and effective configuration |
| `andx sdk list\|install\|update\|doctor` | Manage SDK components |
| `andx jdk list\|install\|uninstall` | Manage JDKs |
| `andx emulator list\|create\|start` | Manage AVDs |

Global options: `--offline`, `--no-install`, `--verbose`, `--yes`, `--color`.

## How it works

```
User → andx → Gradle → AGP → Kotlin/Java → Android SDK → APK → adb install
```

Every command runs in three phases:

1. **resolve** — read `andx.toml`, global config and flags (no side effects);
2. **ensure** — locate or install the JDK, SDK and Gradle (skipped with `--offline`/`--no-install`);
3. **execute** — run the official tool with an injected environment.

Nothing is installed into system directories. Everything lives under
`ANDX_HOME` (default `~/.andx`):

```
~/.andx/
├── toolchains/   # jdk/, gradle/, android-sdk/ (version-isolated, re-installable)
├── downloads/    # in-flight transfers (.part)
├── cache/        # metadata + verified archives (safe to delete)
├── state/        # global config, license records, last error log
└── tmp/          # atomic-install staging
```

## Configuration

`andx.toml` describes what you care about:

```toml
[project]
name = "hello"

[android]
min_sdk = 24
compile_sdk = 37.2

[jdk]
version = "21"
```

Environment-level settings (toolchain mirrors, proxy, offline default) live in
`~/.andx/state/config.toml` and are documented in
[docs/zh/networking.md](docs/zh/networking.md).

## Documentation

Design documents (Chinese and English) live in `docs/`:

- [architecture.md](docs/zh/architecture.md) — boundaries, module layout, error model
- [toolchain.md](docs/zh/toolchain.md) — verified version matrix, JDK/SDK/Gradle handling
- [project-format.md](docs/zh/project-format.md) — `andx.toml` and the generated project
- [cache.md](docs/zh/cache.md) — directory layout and the atomic install protocol
- [networking.md](docs/zh/networking.md) — proxy, retry, mirrors, offline
- [security.md](docs/zh/security.md) — checksums, extraction safety, licenses
- [cli-design.md](docs/zh/cli-design.md) — commands, errors, exit codes
- [roadmap.md](docs/zh/roadmap.md) — phases and implementation status

The authoritative product specification is [TARGET.md](TARGET.md).

## Development

```bash
cargo build
cargo test          # unit + CLI integration tests
cargo clippy --all-targets -- -D warnings
cargo fmt
```

A clean-environment end-to-end check (no Android SDK, no Gradle) runs in a
container — podman or docker, auto-detected:

```bash
scripts/e2e-container.sh
# behind a registry mirror:
ANDX_BASE_IMAGE=docker.m.daocloud.io/library/debian:trixie-slim scripts/e2e-container.sh
```

The same script runs in CI (`.github/workflows/cold-e2e.yml`) on every relevant
push, weekly, and on demand, with no caches mounted. GitHub's hosted runners have
no usable `/dev/kvm`, so `andx run` is skipped there and the script says so; the
emulator path is covered on a KVM host.

Building the static musl binary locally needs a musl C toolchain (for `ring`):

```bash
rustup target add x86_64-unknown-linux-musl
CC_x86_64_unknown_linux_musl=<musl-gcc> cargo build --release --target x86_64-unknown-linux-musl
```

## Status

Phase 1 (MVP) is implemented, verified end to end on Linux x86_64 and published
as [`v0.1.0`](https://github.com/andx-project/andx/releases/tag/v0.1.0):

```bash
andx doctor → andx init hello → andx build → andx run
```

`andx run` was validated on a KVM-accelerated emulator: the emulator booted in
48 s, the APK was installed and the activity launched and rendered:

![andx run on the emulator](docs/assets/run-emulator.png) The static musl binary and
`scripts/install.sh` were verified together. Release builds are gated by a real
`apksigner verify` from build-tools: a build that produces an unsigned APK fails
instead of reporting success (on main, pending v0.1.1). See
[roadmap.md](docs/zh/roadmap.md) for the status table and remaining limitations
(macOS/Windows are unverified; a real corporate proxy was not tested).
