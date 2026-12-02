# andx Architecture Design

> Status: Phase 0 review approved (2026-12-02)
> Related docs: [toolchain.md](toolchain.md), [project-format.md](project-format.md), [cache.md](cache.md), [networking.md](networking.md)

## 1. Positioning

andx is an **orchestration layer**, not a build system.

It manages, configures, and invokes the official Android ecosystem tools (Gradle, AGP, Kotlin, JDK, Android SDK, adb, emulator), aiming for a `python + uv`-like development experience:

```bash
andx init hello
cd hello
andx run
```

Core principles:

- Do not reinvent any component of the Android ecosystem.
- Hide complexity, do not duplicate functionality.
- Prefer automatic discovery and sensible defaults (convention over configuration).
- Project configuration must be reproducible.
- A generated project must remain a **normal Gradle project**; deleting andx still leaves `./gradlew assembleDebug` working.

## 2. Boundaries

| Component | andx's job | andx will NOT do |
|---|---|---|
| Gradle | Manage distribution, select version, invoke tasks like `assembleDebug`, generate wrapper | Implement a build engine, task graph, or dependency resolution |
| AGP | Select version and write it into generated projects | Implement DSL, variants, D8/R8 pipelines |
| Kotlin | Select version; AGP 9 has built-in Kotlin support (no `kotlin-android` plugin needed) | Implement a compiler |
| Android SDK | Detect, download commandline-tools, auto-accept licenses, install platform packages via `sdkmanager` | Reimplement sdkmanager/adb/emulator |
| JDK | Detect system JDK, download when missing (Adoptium Temurin) | Build a complex JDK resolver (keep simple in Phase 1) |
| Maven deps | Delegate to Gradle; `andx add` is Phase 3 | Implement a Maven resolver |
| Devices | `adb devices` detection, `adb install`, `am start` | Reimplement adb/emulator |

Data flow:

```text
User
  ↓
andx (parse andx.toml → ensure toolchain → execute)
  ↓
Gradle
  ↓
AGP
  ↓
Kotlin / Java
  ↓
Android SDK
  ↓
APK → adb install → am start
```

## 3. Three-Phase Command Model

Every command runs in three phases for consistent error handling and auto-repair:

1. **resolve**: read andx.toml / global config / CLI args; determine required JDK, Gradle, SDK versions. No side effects.
2. **ensure**: locate components per the detection order in [toolchain.md](toolchain.md); download and install missing ones automatically (can be disabled via `--offline` or `--no-install`).
3. **execute**: construct the subprocess environment (andx injects `JAVA_HOME`, `ANDROID_HOME`, etc.), invoke the underlying tool, stream output through.

## 4. Module Layout

```text
src/
├── main.rs            # Entry point; error handling and signal handling
├── error.rs           # Unified error types & classification (thiserror, see §5)
├── cli/               # clap subcommand definitions & orchestration (init/build/run/doctor/info/sdk/jdk)
│   ├── mod.rs
│   ├── init.rs
│   ├── build.rs
│   ├── run.rs
│   ├── doctor.rs
│   ├── info.rs
│   ├── sdk.rs
│   └── jdk.rs
├── config/            # andx.toml model & parsing (serde + toml)
├── project/           # Project template generation, Gradle file mapping
├── toolchain/         # Unified toolchain detection & version matching
├── android_sdk/       # sdkmanager/avdmanager/adb wrappers, license handling
├── gradle/            # Gradle distribution management, invocation, wrapper
├── jdk/               # JDK detection & download
├── net/               # Unified Downloader (proxy/retry/checksum/cache)
├── cache/             # ~/.andx layout & file locking
├── process/           # Cross-platform subprocess execution (env injection, output streaming)
└── ui/                # Terminal output, progress, error rendering (incl. exit codes)
```

Dependency direction: `cli → feature modules → net/cache/ui/process` (one-way, no cycles).

## 5. Error Model

All errors surface through a unified `andx::error::Error` (thiserror) and are rendered by `ui` as a fixed four-part block:

1. **What happened** (one sentence)
2. **Why** (root cause with evidence: path, version, exit code)
3. **Can andx fix it automatically** (`can_fix: bool`)
4. **What the user should do next** (a copy-pasteable command, e.g. `andx sdk install platform-36`)

Error categories (control rendering style and exit codes; see [cli-design.md](cli-design.md)):

- `EnvironmentError`: missing/mismatched system components (usually auto-fixable)
- `NetworkError`: download failure, timeout, checksum mismatch (retry / mirror / offline)
- `ConfigError`: andx.toml parse or semantic errors
- `ProjectError`: not an Android project, template conflicts, existing files
- `BuildError`: Gradle/AGP build failure (tail of logs + diagnosis)
- `DeviceError`: no device, install failure, launch failure
- `InternalError`: andx bug (upgrade / file an issue)

## 6. Configuration Precedence

```text
CLI args > project andx.toml > global config ~/.config/andx/config.toml > built-in defaults
```

- Project and global config are separate; global holds only environment-level settings (mirrors, proxy preferences, offline defaults).
- `andx.toml` is the project source of truth; generated Gradle files derive from it (see [project-format.md](project-format.md)).

## 7. Cross-Platform Strategy

MVP targets Linux x86_64, but the code stays platform-agnostic:

- **Paths**: use the `directories` crate for user directories; no hardcoded `/home`; internal SDK/JDK paths built with `PathBuf`.
- **Processes**: `std::process::Command`; no shell string building; arguments passed as arrays (Windows-compatible).
- **Environment**: `JAVA_HOME`/`ANDROID_HOME` injected via `Command.env()`, never mutated on the parent process.
- **Download URLs & tool names**: per-platform mapping (os/arch → URL template) centralized in `toolchain::platform`.
- **Executable extensions**: `.exe` suffix handled by helpers, not scattered through business code.

Windows/macOS differences are confined to: download URLs, path conventions, process details (e.g. `.bat`/`.exe`, path separators), kept behind a small platform abstraction layer (see [roadmap.md](roadmap.md)).

## 8. Boundary Decision Rules

When in doubt whether andx should implement something, apply:

1. Is there an official tool/CLI? → Call it and hide the details.
2. Does the official tool only lack version management / auto-discovery / argument packaging? → That is andx's job.
3. Am I reimplementing Gradle/Maven/compiler/SDK? → Stop immediately; that is an anti-pattern.

## 9. Non-Goals (explicitly out of scope for MVP)

- Android IDE / Android Studio plugin
- Custom build system, Maven resolver, Kotlin/Java compilers
- Custom emulator / adb / SDK repository
- Full dependency lock resolver (re-evaluate in Phase 3)
