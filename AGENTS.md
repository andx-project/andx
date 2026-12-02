# AGENTS.md

Guidance for AI agents and developers working on the **andx** project.
[TARGET.md](TARGET.md) is the authoritative specification; when in doubt, follow it.

## Project Overview

**andx** is a Rust-based Android development toolchain and project management CLI.
Its goal is to make Android development as approachable as Python + `uv`:

```bash
andx init hello
cd hello
andx run
```

andx is **an orchestration layer, not a build system**. It manages, configures, and
invokes the official Android ecosystem (Gradle, AGP, Kotlin, Android SDK, adb, emulator)
so users never need to understand Gradle Wrapper, `JAVA_HOME`, `ANDROID_HOME`,
`sdkmanager`, or compatibility matrices.

## Core Principles

1. **Don't reinvent the Android ecosystem.** Use official tools underneath.
2. **Hide complexity, don't duplicate functionality.**
3. **Prefer automatic discovery and sensible defaults** (convention over configuration).
4. **Project configuration should be reproducible.**
5. **The generated project must remain a normal Gradle project** — a user should be
   able to delete andx and still run `./gradlew assembleDebug`.
6. **andx must be useful without Android Studio.**
7. **Fast path first.** 90% of users only need `andx init` and `andx run`.

## What NOT to Do (MVP)

Do not implement in Phase 0/1:

- An Android IDE or Android Studio replacement/plugin
- A custom build system, Maven resolver, Kotlin/Java compiler
- A custom emulator, adb, or Android SDK repository
- A full dependency lock resolver

## Tech Stack

- Rust (edition 2024)
- Candidate crates (add only as needed, do not bloat the dependency tree):
  `clap`, `serde`, `toml`, `reqwest`, `tokio`, `tracing`, `anyhow`/`thiserror`,
  `indicatif`, `which`, `directories`, `fs2`, `semver`

Standard commands:

```bash
cargo build
cargo test
cargo clippy
cargo fmt
```

## Module Structure

Proposed layout (adjust as needed during design):

```text
src/
├── main.rs
├── cli/          # subcommands: init, build, run, sdk, jdk, doctor, info
├── project/      # project generation, andx.toml model
├── toolchain/    # unified toolchain detection/management
├── android_sdk/  # sdkmanager/avdmanager/adb wrappers
├── gradle/       # Gradle invocation, wrapper, distribution
├── jdk/          # JDK detection/download
├── process/      # cross-platform process execution
├── config/       # andx.toml parsing
├── cache/        # ~/.andx caching and layout
└── ui/           # terminal output, progress, errors
```

## Design Docs

Before large-scale implementation, produce design documents under `docs/`:

```text
docs/
├── architecture.md
├── toolchain.md
├── project-format.md
├── cache.md
├── networking.md
├── cli-design.md
├── security.md
└── roadmap.md
```

These must clarify the boundaries with Gradle, the Android SDK, and Google's
`android` CLI; JDK/Gradle/SDK management; the `andx.toml` design; lockfile
decision; cache layout; network abstraction; Linux MVP plan; macOS/Windows
extension plan.

## Key Design Constraints

- **andx.toml** describes what users actually care about (project name, SDK levels,
  JDK/Gradle/AGP/Kotlin versions) — not a mirror of Gradle config.
- **Environment**: prefer andx-managed directories (`~/.andx/`) over requiring
  `JAVA_HOME`, `ANDROID_HOME`, etc. Design the layout deliberately: what is cache,
  what is user state, what is deletable, what needs version isolation.
- **Gradle**: use it as the build engine (e.g. `andx build` → `gradle assembleDebug`).
  Never reimplement Gradle. Research wrapper vs. andx-managed distribution.
- **Android SDK**: reuse official tools (`sdkmanager`, `avdmanager`, `adb`,
  `emulator`) and hide their complexity.
- **JDK**: detect system JDK, download if missing. Do not build a complex resolver
  in Phase 1.
- **Network is a first-class citizen**: support `HTTP_PROXY`/`HTTPS_PROXY`/
  `ALL_PROXY`/`NO_PROXY`, SOCKS5, certs, timeout, retry, mirrors, and offline mode.
  Do not assume direct access to Google. Build one shared `Downloader` abstraction
  (HTTP, proxy, retry, checksum, cache) reused by all components.
- **Security**: every download (JDK, Gradle, SDK) needs HTTPS, checksum,
  archive validation, and atomic installation. Never `download → overwrite active
  installation`; always `download → verify → extract to temp → validate →
  atomic rename`.
- **Cross-platform**: MVP targets Linux x86_64, but keep the architecture ready for
  Linux arm64, macOS x86_64/arm64, Windows x86_64. Do not hardcode paths, shells,
  or process logic to Linux.

## Development Workflow

Follow this order strictly — do not implement future features during earlier phases:

```text
Phase 0 → Research (uv, cargo, rustup, Gradle, Android SDK, Google android CLI)
       → Architecture proposal → Review assumptions
Phase 1 → Minimal Rust CLI → Toolchain detection → Project generation → Build → Run
Phase 2 → SDK/JDK management → Cache → Network/proxy
Phase 3 → Reproducibility → Lockfile → Dependency UX
```

Prove the core path first:

```bash
andx init hello
andx run
```

## CLI UX

- Convention over configuration; zero-interaction by default (`andx init hello`,
  `andx build` → debug, `andx run` → debug + connected device).
- Error messages must tell the user: what happened, why, whether andx can fix it
  automatically, and what to do next (e.g. `andx sdk install platform-35`).

## Testing

At minimum design and implement:

- Unit tests, integration tests, CLI tests
- Toolchain detection tests, config parsing tests

Cover at least: missing/wrong JDK, missing/wrong SDK, missing/broken Gradle,
proxy, offline, corrupted download, existing Android project, fresh project.

## MVP Acceptance

On a clean Linux machine, without manually installing Android Studio:

```bash
curl/install andx
andx doctor
andx init hello
cd hello
andx build
andx run
```

This is the single most important success criterion.
