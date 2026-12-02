# andx Roadmap

> Status: Phase 0 review approved (2026-12-02)
> Related docs: all docs/

## 1. Phase Overview

```text
Phase 0  Research & design (this document set)
Phase 1  MVP: init → build → run core path
Phase 2  SDK/JDK management depth, networking enhancements, emulator basics
Phase 3  Reproducibility, lockfile, dependency UX
```

**Discipline**: later-phase features are not implemented before earlier phases are accepted; the MVP revolves around one path: `andx init hello && cd hello && andx run`.

## 2. Phase 0 — Research & Design (current)

Done:

- [x] Verified version matrix online (AGP 9.3.2 / Gradle 9.7.1 / Kotlin built-in / Compose BOM 2026.08.00 / compileSdk 36)
- [x] Key conclusions from AGP 9.0/9.3 release notes (built-in Kotlin, Gradle ≥9.5, new DSL)
- [x] 8 design documents (this set)
- [x] Review conclusions (2026-12-02), see below

Review conclusions:

1. **Gradle Wrapper**: adopt toolchain.md §5.2 — andx manages the Gradle distribution; the project gets a standard wrapper pointing to `services.gradle.org`. Satisfies "still builds with `./gradlew` after deleting andx".
2. **`[mirror]` / `[proxy]` scope**: `[proxy]` is global-only (an environment-level property); `[mirror]` is split — `maven` is allowed at project level (written into the generated settings.gradle.kts, reproducible with the project), `jdk`/`gradle` are global-only (toolchain acquisition is environment behavior). See networking.md §7, project-format.md §2.
3. **Copy language**: follow the terminal locale (`LANG=zh*` → Chinese, otherwise English), English by default. Implementation cost is a single string table.
4. **Version matrix freshness**: the matrix is a 2026-08 snapshot; the first step of the Phase 1 pre-experiment must re-verify it against official metadata before freezing template constants.
5. **`ANDX_HOME`**: support an environment variable overriding the `~/.andx` root on all platforms, defaulting to `~/.andx`; tests rely on it for hermetic environments (see cache.md §2).

## 3. Phase 1 — MVP (implementation order)

| Step | Deliverable | Acceptance |
|---|---|---|
| 1 | **Pre-experiment (R1)**: re-verify the version matrix from official metadata, then hand-generate a minimal Compose project with the machine's existing JDK + SDK and really build it (one-off, not part of the product path) | `gradle assembleDebug` succeeds; bundled KGP ↔ compose plugin versions confirmed; template file contents frozen as constants |
| 2 | CLI skeleton (clap) + error model + ui module + exit codes | `andx --help`; four-part error rendering |
| 3 | andx.toml parsing + defaults | config parsing unit tests |
| 4 | cache layout + `ANDX_HOME` override + file locking | layout tests, lock-conflict tests |
| 5 | Downloader (proxy/retry/verify/offline/cache) | mock-server unit tests |
| 6 | JDK detection & install (Adoptium) | passes on this machine (already has JDK 17); JDK 21 download+install passes |
| 7 | SDK bootstrap + licenses + sdkmanager components | `platform-tools`/`platform-36`/`build-tools;36.0.0` installed |
| 8 | Gradle distribution + template generation + wrapper | `andx init hello` output builds via `./gradlew assembleDebug` |
| 9 | `andx build` | end-to-end debug APK |
| 10 | `andx run` (adb install + am start) | end-to-end with a device/emulator |
| 11 | `andx doctor` / `info` / `sdk list` | report format per cli-design.md |
| 12 | Tests: unit + integration + CLI tests | covers the failure scenarios listed in AGENTS.md; toolchain detection uses fake `java`/`sdkmanager`/`adb` stubs + `ANDX_HOME` pointing at a temp dir for hermetic environments |

Dependencies (parallelism allowed): steps 2-5 are mutually independent and can run in parallel; step 6 depends on 4+5; step 7 depends on 6 (sdkmanager needs `JAVA_HOME`); step 8 depends on 5+6+7. Follow the dependency graph; strict linear order is not required.

### MVP Acceptance (clean Linux machine, no Android Studio)

```bash
curl/install andx
andx doctor        # all green or fixable
andx init hello
cd hello
andx build         # produces an APK
andx run           # installs and launches
```

## 4. Phase 2 — Management Depth

- `andx sdk update` / `uninstall`, `andx jdk uninstall`
- mirror fallback, SOCKS5 polish, `--json` structured output
- `andx emulator list/create/start` (avdmanager wrapper; requires host KVM)
- `andx init .` project import (reverse-generate andx.toml)
- `andx cache clean`
- wrapper dists pre-seeding (avoid duplicate `./gradlew` downloads)
- `run` with no device guides the user into creating an emulator

## 5. Phase 3 — Reproducibility & Dependency UX

- Gradle dependency verification (`gradle dependencies --write-locks` + metadata) as the official lockfile mechanism; decision rationale in project-format.md §5
- `andx add <dependency>` (writes version catalog + app dependency block)
- Dependency conflict reports (via Gradle reports, not self-parsed)
- Release pipeline: signed + checksummed install script

## 6. Boundary with Google's `android` CLI

- Google's `android` CLI provides: project template generation, AVD management, SDK component browsing, official docs/skill installation.
- andx's stance:
  - **Reuse** its underlying official tools (sdkmanager/avdmanager/adb); never bypass them;
  - project templates follow official Android structure and AGP 9 official template semantics, but do not copy its full scaffolding (Room/Hilt/Nav are too heavy for MVP);
  - do not depend on non-public behavior of the `android` CLI — only documented interfaces.
- Explicitly not doing: integrating into the `android` CLI, becoming its plugin.

## 7. macOS / Windows Extension Points

| Dimension | macOS | Windows |
|---|---|---|
| Download sources | JDK: darwin/x64+arm64; SDK: commandlinetools-mac | JDK: windows/x64; SDK: commandlinetools-win |
| Paths | none special (`directories`) | Program Files, `%LOCALAPPDATA%\andx` (respect ANDX_HOME) |
| Processes | same as POSIX | `.exe` suffix; `cmd /c` only where no direct API exists |
| Toolchain conventions | same | Android Studio path scanning (`%LOCALAPPDATA%\Android\Sdk`) |
| Special concerns | arm64 SDK compat, Apple Silicon JDK | case sensitivity, long paths (`\\?\` prefix), antivirus scan performance |

The architecture constraints (architecture.md §7) confine these differences to the platform abstraction layer.

## 8. Risk Register

| # | Risk | Impact | Mitigation |
|---|---|---|---|
| R1 | AGP 9 built-in Kotlin / compose plugin version-matching details unknown | template may fail | real build validation as Phase 1 step 1; fallback AGP 8.13.x + Gradle 8.14 |
| R2 | first build downloads multiple GB; slow | poor acceptance experience | progress display, cache reuse, retries; pre-cache the acceptance machine |
| R3 | SDK license hashes, cmdline-tools checksum source details | auto-acceptance may fail | verify against real tool output at implementation (security.md §10) |
| R4 | `andx run` dead-ends with no device | MVP acceptance blocked | the MVP acceptance environment must have a working emulator or real device; with no device, `andx run` prints device options and exits with code 1 (non-blocking, not a failure); emulator support lands early in Phase 2 |
| R5 | no direct Google access from the network | downloads fail | mirror mechanism in place from Phase 1 (networking.md §7) |
