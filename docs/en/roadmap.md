# andx Roadmap

> Status: Phase 0 review approved (2026-12-02); Phase 1 released as v0.1.2; Phase 2's import, cache/SDK management, wrapper pre-seeding, `--json`, online compatibility supplements and proxy injection delivered (latest release v0.5.1)
> Related docs: all docs/

## 1. Phase Overview

```text
Phase 0  Research & design (this document set)
Phase 1  MVP: init → build → run core path
Phase 2  SDK/JDK management depth, networking enhancements
Phase 3  Reproducibility, lockfile, dependency UX
```

**Discipline**: later-phase features are not implemented before earlier phases are accepted; the MVP revolves around one path: `andx init hello && cd hello && andx run`.

## 2. Phase 0 — Research & Design (done)

Done:

- [x] Verified version matrix online (AGP 9.3.2 / Gradle 9.7.1 / Kotlin built-in / Compose BOM 2026.08.00 / compileSdk 36)
- [x] Key conclusions from AGP 9.0/9.3 release notes (built-in Kotlin, Gradle ≥9.5, new DSL)
- [x] 8 design documents (this set)
- [x] Review conclusions (2026-12-02), see below
- [x] **Phase 1 step 1 pre-experiment completed (2026-12-02)**: the version matrix was re-verified against official metadata (AGP 9.5.3 / Gradle 9.9.3 / bundled Kotlin 2.2.10 / Compose BOM 2026.11.01 / compileSdk 37.2 / minSdk 24 / build-tools 37.0.0) and validated by a real build: a hand-written minimal Compose project reached `assembleDebug` **success**, producing `app-debug.apk` (12.8 MB), with `aapt dump badging` resolving the launcher Activity. See toolchain.md §1 and the findings below.

Review conclusions:

1. **Gradle Wrapper**: adopt toolchain.md §5.2 — andx manages the Gradle distribution; the project gets a standard wrapper pointing to `services.gradle.org`. Satisfies "still builds with `./gradlew` after deleting andx".
2. **`[mirror]` / `[proxy]` scope**: `[proxy]` is global-only (an environment-level property); `[mirror]` is split — `maven` is allowed at project level (written into the generated settings.gradle.kts, reproducible with the project), `jdk`/`gradle` are global-only (toolchain acquisition is environment behavior). See networking.md §7, project-format.md §2.
3. **Copy language**: follow the terminal locale (`LANG=zh*` → Chinese, otherwise English), English by default. Implementation cost is a single string table.
4. **Version matrix freshness**: the matrix is a 2026-08 snapshot; the first step of the Phase 1 pre-experiment must re-verify it against official metadata before freezing template constants.
5. **`ANDX_HOME`**: support an environment variable overriding the `~/.andx` root on all platforms, defaulting to `~/.andx`; tests rely on it for hermetic environments (see cache.md §2).

Second review round (2026-12-02), additional conclusions:

6. **andx distribution**: Phase 1 ships a minimal release — static musl binaries on GitHub Releases + install.sh (curl install, mandatory sha256 verification); GPG/cosign signing is deferred to Phase 3 (see security.md §8).
7. **Emulator moves into Phase 1**: `andx emulator list/create/start` (avdmanager wrapper + system-image install + boot wait) joins Phase 1 so the "clean machine" acceptance holds; `andx run` with no device interactively offers to create/start an emulator.
8. **`--release` stays**: andx.toml gains a `[signing]` section for the user's keystore (passwords via environment variables only); without it, `andx build --release` errors instead of silently falling back to debug signing (see project-format.md §2).
9. **Sync strategy**: generated files mark managed regions with `// andx:managed-begin/end`; `init --sync` rewrites only managed regions; the `dependencies` block belongs entirely to the user (see project-format.md §4).
10. **Multiple devices**: auto-install only when exactly one device is present; otherwise list devices, hint `--device <serial>`, exit code 1.
11. **Launch method**: `andx run` resolves the launcher Activity via `aapt dump badging` instead of hardcoding MainActivity.
12. **License compliance**: the first automatic SDK license acceptance asks for interactive confirmation once (skippable with `--yes`), then records it in licenses-accepted.json (see security.md §7).
13. **Project-name normalization**: init lowercases the name and maps `-`→`_` before deriving the app_id; still-illegal names (e.g. leading digit) get an error plus a suggested valid name (see project-format.md §2).
14. **Maven mirrors**: a mirror must cover google / mavenCentral / gradlePluginPortal together; andx validates this at configuration time and warns on incomplete coverage (see networking.md §7).
15. **Download resume**: the Phase 1 Downloader supports HTTP Range resume (required for 1 GB+ emulator images; see networking.md §3).
16. **Compatibility matrix**: AGP↔Gradle↔JDK compatibility data is hardcoded in Phase 1 with a snapshot-date note; online metadata is re-evaluated in Phase 2. (Phase 2 outcome: Strategy A adopted and delivered — see §4 and toolchain.md §1.1)
17. **Disk thresholds**: warn below 5 GB free for the base toolchain; below 10 GB when emulator system images are involved (see cache.md §8).
18. **Containerized e2e**: Phase 1 step 13 adds a Docker clean-environment e2e (install→init→build→run; degrades to build-only without KVM).

### Step 1 findings (facts that shape the implementation)

| # | Fact | Impact |
|---|---|---|
| E1 | androidx enforces compileSdk ≥ 37 (compose-ui 1.13 needs ≥ 37.1) | default compileSdk moves from 36 to **37.2** |
| E2 | Android now uses minor API levels; the platform package is `platforms;android-37.2`, `android-37` does not exist | andx.toml gains an `ApiLevel` type (integer or `37.2`) that expands to `compileSdk` + `compileSdkMinor` |
| E3 | Compose Material3 1.5.0 requires minSdk ≥ 24 | default minSdk moves from 23 to **24** |
| E4 | AGP 9.5.3 bundles KGP **2.2.10** (from the AGP POM) | compose plugin pinned to 2.2.10; risk R1 closed |
| E5 | In cmdline-tools 23.0 `sdkmanager` is **deprecated** in favour of `android sdk`, and its first run needs a writable `$HOME` | the SDK layer wraps both entry points and injects `ANDROID_USER_HOME` |
| E6 | Old cmdline-tools (12.0) cannot fetch remote manifests | andx must ship 23.0; reusing a system install is not viable |
| E7 | The SDK repository manifest is now `repository2-4.xml`; cmdline-tools only publishes **sha1** | metadata URLs and checksum algorithm follow this |
| E8 | AGP locates `~/.android/debug.keystore` via the Java `user.home`, not `$HOME` | andx injects `ANDROID_SDK_HOME` (proven to work); keystore location belongs in doctor/cache design |
| E10 | AGP 9.5.3 defaults to build-tools **36.0.0** (not 37.0.0 derived from compileSdk 37) | the default build-tools is 36.0.0, avoiding a redundant ~60 MB download on every new machine |
| E9 | Gradle needs a writable `GRADLE_USER_HOME` to unpack native libraries | matches cache.md §7: reuse `~/.gradle` by default, override for isolated environments |

## 3. Phase 1 — MVP (implementation order)

| Step | Deliverable | Acceptance |
|---|---|---|
| 1 | ✅ **Pre-experiment (R1) done**: matrix verified and corrected by a real build; template files frozen as constants (`.p1exp/proj/hello`) | ✅ `gradle assembleDebug` succeeded; bundled KGP = 2.2.10; compose plugin 2.2.10 |
| 2 | CLI skeleton (clap) + error model + ui module + exit codes | `andx --help`; four-part error rendering |
| 3 | andx.toml parsing + defaults | config parsing unit tests |
| 4 | cache layout + `ANDX_HOME` override + file locking | layout tests, lock-conflict tests |
| 5 | Downloader (proxy/retry/Range resume/verify/offline/cache) | mock-server unit tests (incl. resume) |
| 6 | JDK detection & install (Adoptium) | passes on this machine (already has JDK 17); JDK 21 download+install passes |
| 7 | SDK bootstrap + licenses (first-time interactive confirmation) + sdkmanager components | `platform-tools`/`platform-36`/`build-tools;36.0.0`/`emulator`/`system-images;android-36;google_apis;x86_64` installed |
| 8 | Gradle distribution + template generation (managed-region markers) + wrapper | `andx init hello` output builds via `./gradlew assembleDebug` |
| 9 | `andx build` (incl. `--release` + `[signing]`) | end-to-end debug APK; signed release APK when signing is configured; `--release` errors when unconfigured |
| 10 | `andx run` (adb install + aapt-resolved launcher + am start) | end-to-end with a single device; multiple devices listed with `--device` hint; no device offers emulator creation |
| 11 | `andx emulator list/create/start` (avdmanager wrapper, KVM detection, boot wait) | create→start→run end-to-end in a KVM-enabled container |
| 12 | `andx doctor` / `info` / `sdk list` | report format per cli-design.md |
| 13 | Test completion + Docker clean-environment e2e | covers AGENTS.md failure scenarios; stubs + `ANDX_HOME` hermetic environments; e2e runs install→init→build→run (build-only without KVM) |
| 14 | Release: GitHub Actions musl static binaries + install.sh | `curl/install andx` works in a clean container with sha256 verification enforced |

Dependencies (parallelism allowed): steps 2-5 are mutually independent and can run in parallel; step 6 depends on 4+5; step 7 depends on 6 (sdkmanager needs `JAVA_HOME`); step 8 depends on 5+6+7; step 11 depends on 7; step 14 depends on 2. Follow the dependency graph; strict linear order is not required.

### Implementation status (end of this round, 2026-12-02)

| Step | Status | Evidence |
|---|---|---|
| 1 pre-experiment | ✅ | real build succeeded; matrix corrected (toolchain.md §1, E1–E9) |
| 2 CLI / error model | ✅ | `andx --help`; four-part errors; exit codes 0/1/2/3/4 |
| 3 andx.toml | ✅ | model/defaults/validation/compat matrix/name normalization, incl. float form |
| 4 cache layout | ✅ | `ANDX_HOME` override, derived paths, fs2 exclusive locks, staging cleanup |
| 5 Downloader | ✅ | proxy/retry/Range resume/sha1+sha256/offline/TTL; local mock-server tests |
| 6 JDK | ✅ | detection (JAVA_HOME/PATH/common/andx) + Adoptium atomic install |
| 7 SDK | ✅ | cmdline-tools bootstrap (sha1), license pre-write, component install, `android sdk`/`sdkmanager` dual path |
| 8 Gradle + template | ✅ | distribution verification (sidecar sha256), managed-region template, wrapper generation |
| 9 `andx build` | ✅ | end-to-end `app-debug.apk` (12.8 MB); `--release` measured too: temporary keystore → `app-release.apk` → `apksigner verify` passes (v2 scheme, certificate DN matches the keystore) |
| 10 `andx run` | ✅ | **verified end-to-end on a real emulator**: install → aapt launcher resolution → am start, screenshot confirms "Hello, andx!" renders |
| 11 `andx emulator` | ✅ | **measured**: create (auto-installs the system image), start (KVM, booted in 48 s, automatic `-no-window` when headless) |
| 12 doctor/info/sdk | ✅ | `andx doctor` PASS output matches TARGET.md §6 |
| 12 tests | ✅ | 255 unit tests + 29 CLI integration tests (`tests/cli.rs`, isolated `ANDX_HOME`/`HOME`) |
| 13 container e2e | ✅ | full path executed in a clean Debian container on podman (6m25s): static binary → actionable doctor failure → init → SDK bootstrap (cmdline-tools + platform 37.2 + build-tools) → `BUILD SUCCESSFUL` → 12,834,668-byte APK. The script supports `ANDX_BASE_IMAGE`/`ANDX_APT_MIRROR` for registry mirrors |; **now part of CI**: the `cold-e2e` workflow re-runs `doctor → init → build` in a cache-free Debian container on every relevant push, weekly, and on demand (GitHub runners have no usable KVM, so the `run` step is skipped explicitly); first run passed in 2026-12-03 in under five minutes
| 14 release pipeline | ✅ | **v0.1.0 → v0.1.1 → v0.1.2 published** (v0.1.2: x86_64 7,325,784 bytes / aarch64 7,046,840 bytes with `.sha256`; a smoke run installs it after each release and walks the signed release build). v0.1.0: GitHub Actions builds x86_64 and aarch64 static musl binaries (7,297,608 / 6,970,960 bytes) with `.sha256` sidecars; the README one-liner installed it for real, then a cold `andx init hello` + `andx build` in a fresh `~/.andx` produced a 12,834,668-byte APK |

### Known limitations (recorded honestly)

Resolved in the 2026-12-02 re-review: the emulator path for `andx run` (measured on KVM), the musl static binary (built and install-verified), and the container e2e (executed on podman).

Also resolved in the second 2026-12-02 re-review: the fully automatic `andx run --yes` branch (no device → create AVD → start → install → launch), measured from a device-less state.

Still open:

1. **No real corporate proxy was tested**: proxy/retry/resume are covered by a local mock server only.
2. **macOS / Windows are entirely unverified**: all measurements are on Linux x86_64.
3. **The first `andx run` downloads about 1 GB** for the system image (`system-images;android-36;google_apis;x86_64`); the container e2e skipped this step because of the slow network.
4. **The container e2e used mounted caches**: verified download and Gradle caches were mounted to bound the runtime (the container itself still had no SDK, no Gradle install and no user config). The fully cold variant is the script's default behaviour.
5. **The fully cold container e2e passes (measured 2026-12-03)**: in a clean Debian container with no cache mounts, the static musl binary completed `doctor → init → build → run`: cmdline-tools, platform 37.2, build-tools 36.0.0 and platform-tools installed from scratch, `BUILD SUCCESSFUL`, APK 12,834,668 bytes; then an AVD was created, the system image downloaded, the emulator started under KVM, the APK installed and `MainActivity` launched on `emulator-5554` — `e2e passed`. The only adaptation was `[mirror] gradle = https://mirrors.cloud.tencent.com/gradle`, because this network reaches `services.gradle.org → GitHub` at 48–55 KB/s. That run exposed and fixed three real defects: the wrapper's redundant URL validation, mirror path mapping that ignored flattened layouts (silently falling back to the slow official host), and discarded emulator output that made `exit 127` unexplainable (the image now ships the emulator's runtime libraries).

### Real defects fixed during this re-review (only visible with containers/KVM)

| Defect | Symptom | Fix |
|---|---|---|
| wrong build-tools path | `andx run` failed with `aapt is not available` | build-tools binaries live in the version dir, not `bin/`; resolve directly and fall back to aapt2 |
| inconsistent AVD location | `andx emulator list` did not see a freshly created AVD | avdmanager/emulator locate AVDs via the JVM `user.home`; `list`/`start` now inject `ANDROID_USER_HOME` |
| headless start failure | the emulator exited immediately over SSH/CI | add `-no-window` automatically when neither `DISPLAY` nor `WAYLAND_DISPLAY` is set |
| device state race | a just-disconnected device was still listed; install failed with "device offline" | re-check via `adb get-state` before installing |
| stdout/stderr interleaving | doctor warnings appeared after unrelated lines | flush stdout before writing to stderr |
| duplicate build-tools download | andx installed 37.0.0 while AGP fetched 36.0.0 | default to AGP's own 36.0.0 |

**End-to-end verification (measured this round)**:

```text
$ andx init hello
✓ created .../hello (8 files)
app id: com.example.hello
compileSdk 37.2 / minSdk 24
✓ Gradle wrapper generated

$ cd hello && andx build
BUILD SUCCESSFUL in 4m 14s
✓ built .../app/build/outputs/apk/debug/app-debug.apk
```

Measured exit codes: `doctor`=0, `run` (no device)=1, `build --release` (unsigned)=1, `build` outside a project=1.

### v0.1.1 release-path hardening (2026-12-03)

The first `andx build --release` with a real keystore — after v0.1.0 shipped — exposed three connected defects: **signing was configured, the build reported success, and the artifact was unsigned**.

| Defect | Symptom | Fix |
|---|---|---|
| managed-region drift undetected | `[signing]` added after `andx init` never reached `app/build.gradle.kts` — no `signingConfigs` at all — yet `andx build` ran normally | `project::managed_drift()` compares managed regions against `andx.toml` read-only; `andx build` now errors and points at `andx init --sync` (the requirement in project-format.md §4, previously unimplemented) |
| unsigned APK counted as success | the old logic inferred signing from the filename, so an unsigned artifact could pass; acceptance also reproduced "unsigned bytes at `app-release.apk`, build exits 0" | release builds are now gated by a real `apksigner verify` from build-tools: the filename only locates a candidate, and an `-unsigned.apk` written by this build fails immediately |
| keystore path resolved against `app/` | a documented root-relative `store_file` failed with `Keystore file '.../app/release.keystore' not found` | the generated `signingConfig` uses `rootProject.file(...)` to anchor at the project root |

A separate **flaky CI failure** (about 5% of runs) was pinned down by stress-running the suite: `Text file busy (os error 26)`. `execve` returns ETXTBSY while any process still holds the target file open for writing — in tests it is the fork/write interleaving, in real use it is two andx processes sharing `~/.andx` while one extracts a toolchain and the other runs it. The process layer now retries ETXTBSY up to 8 times with exponential backoff; 60 stress runs, 0 failures.

Also fixed while in there:

- a missing keystore or unset password variable used to surface as the tail of a Gradle stack trace; both now fail before Gradle with the four-part error and the exact `export ...` command.
- `andx sdk install 37.2` derived `build-tools;37.0.0` from the API level while `andx build` used AGP's `36.0.0`, so AGP downloaded its own afterwards; both now share `package::build_packages_for()`, `sdk install` picks 36.0.0 and says so.

Evidence:

```text
$ andx build --release          # stale managed region
✗ the project files are out of date with andx.toml
  Next step: andx init --sync
[exit 1]

$ andx init --sync && andx build --release
✓ built .../app-release.apk
[exit 0]

$ apksigner verify --print-certs app-release.apk
Verifies
Verified using v2 scheme (APK Signature Scheme v2): true
Signer #1 certificate DN: CN=andx Test, O=andx, C=CN
```

Tests: 215 unit + 16 CLI (new cases for drift detection, unsigned-artifact rejection, missing keystore/password, and `sdk install` agreeing with `build`).

Added after the acceptance review:

- Verification changed from "look at the filename" to an authoritative `apksigner verify`. Artifacts are also matched against the build start time, so a signed APK from an earlier build can no longer mask an unsigned one from this build.
- Reproduced during acceptance: placing unsigned bytes at `app-release.apk` (Gradle leaves it alone when the task is up to date) made the old code exit 0 while `apksigner` reported `DOES NOT VERIFY`; the same scenario now exits 3 with the reason.
- The two direct `spawn` paths in `andx emulator create/start` also retry ETXTBSY.

### v0.1.2 sync boundary closure (2026-12-03)

The two drift gaps left by v0.1.1 are closed: andx now recognises a **deleted managed marker pair** and a **deleted managed file**, and `andx init --sync` repairs both. `project::managed_drift()` returns `Vec<Drifted { path, kind }>` instead of `Vec<PathBuf>`, with `kind` distinguishing `Stale` / `MarkersMissing` / `Missing`, so the build error names the actual problem (for example `app/build.gradle.kts lost its andx:managed-begin/end markers`).

| Scenario | Before | Now |
|---|---|---|
| a config change such as `[signing]` leaves the region stale | errors | errors (unchanged) |
| the `managed-begin/end` markers are deleted by hand | undetected; `sync` was a no-op | reported as `MarkersMissing`; `sync` rebuilds the file from the template, carries the `dependencies` block over, and writes `*.andx-bak` first |
| a managed file such as `gradle.properties` is deleted | undetected | reported as `Missing`; `sync` regenerates it from the template (nothing to back up, so no bak file) |

`AndroidManifest.xml` and `MainActivity.kt` become user-owned after generation, so deleting them is not drift — the build itself reports it. That is now stated in project-format.md §4 so andx never overwrites user code.

Another pre-existing defect fixed in the same round: **`init --sync` never updated `andx_version` in `andx.toml`**. The field was only written by `init`, while `andx build` uses it to decide whether the template is stale, so an older project looped forever — the build said `run andx init --sync`, and the warning survived the sync. `--sync` now refreshes it, editing **only that one line** (`config::set_andx_version`) rather than re-serializing the file, so user comments and formatting are untouched; `config::save` would have dropped every comment.

Acceptance evidence (a real project, not a mock):

```text
$ rm gradle.properties && andx init --sync
updated gradle.properties
✓ 1 file(s) updated          # byte-identical to the original (empty diff)

$ # marker lines removed from app/build.gradle.kts, plus a user dependency
$ andx build
✗ the project files are out of date with andx.toml
  Why: app/build.gradle.kts lost its andx:managed-begin/end markers
  andx can fix this automatically: yes (rewrites the managed regions, restores deleted ones and keeps your own code)
  Next step: andx init --sync
[exit 1]

$ andx init --sync && grep -c 'andx:managed-' app/build.gradle.kts
2                            # markers are back
$ grep okhttp app/build.gradle.kts
    implementation("com.squareup.okhttp3:okhttp:5.0.0")   # user dependency kept
```

Refreshing `andx_version` (an older project, with a user comment in `andx.toml`):

```text
$ andx build
! this project was generated by andx 0.0.9 (current 0.1.1)
run `andx init --sync` to refresh the managed configuration

$ andx init --sync
andx_version = "0.1.1" in andx.toml
✓ project files are already up to date

$ andx build            # the warning is gone; the loop is closed
```

The `andx.toml` diff is that one line; `# my own note` is kept verbatim.

Tests: 228 unit + 20 CLI (new cases for "build fails on a deleted managed file", "build fails on deleted markers", "sync restores a deleted file", "sync restores markers and keeps dependencies", and "sync refreshes andx_version and keeps comments").

### v0.2.0 `andx init .` project import (2026-12-03)

Phase 2 starts here: andx takes over *execution*, not the project's files.

The key decision is a new `mode`: `managed` (`andx init <name>` generates the project, andx owns the managed regions) versus `imported` (`andx init .` imports it, Gradle stays the source of truth). Import writes exactly one file and deliberately does **not** copy versions into the manifest — doing so would create a second source of truth that goes stale the first time the user edits Gradle. Versions are re-read on every build, so editing Gradle never requires `--sync`.

| Behaviour | managed | imported |
|---|---|---|
| drift detection | three kinds (see the v0.1.2 section) | never runs |
| `init --sync` | rewrites managed regions | nothing is managed |
| release signing advice | points at `andx.toml` | points at the project's own `signingConfig` |

Verified on a real project (module `app` renamed to `mobile`, original `andx.toml` deleted to look pre-existing):

```text
$ andx init .
✓ imported /tmp/…/hello (…/andx.toml)
application module: mobile
app id: com.example.hello
compileSdk 37.2
AGP 9.5.3
Gradle 9.9.3
mode: imported (your Gradle files are not modified)
✓ next step: andx build

$ andx build
BUILD SUCCESSFUL in 15m 52s
✓ built …/mobile/build/outputs/apk/debug/mobile-debug.apk
```

The real run exposed three defects in the new code, all fixed:

| Defect | Symptom | Fix |
|---|---|---|
| one-line DSL blocks unreadable | `android { compileSdk = 36 }` on a single line was not detected | `assignment()` now searches the whole text for a whole-word key followed by `=`, instead of requiring the key at line start |
| `versionCode` read as the plugin version | `plugin_version()` used `find("version")` and matched `versionCode`, reporting AGP as `Code` | only `version "x"` / `version("x")` are accepted |
| APK path hard-coded to `app` | AGP names the artifact after the **module**, so a `mobile` module produces `mobile-debug.apk` | `debug_apk()` / `release_apk()` derive from the module (`lib:core` → `lib/core/…/core-debug.apk`) |

A real hazard for the rest of Phase 2 also surfaced: deleting `toolchains/gradle/<v>` while that version's Gradle daemon is still alive leaves the daemon holding a classpath into the deleted distribution, and the next build fails with `NoSuchFileException`. It is recorded in the Phase 2 list below: `cache clean` / `sdk uninstall` must stop the daemon first.

### v0.2.0 cache and SDK removal (2026-12-03)

The day-to-day management half of Phase 2. Both commands follow one rule: **delete only what andx owns, and refuse while someone else is using it.**

| Command | Scope | Refused when |
|---|---|---|
| `andx cache clean` | contents of `downloads/`, `cache/metadata`, `cache/dlcache`, `tmp/`; keeps `toolchains/`, `state/`, `tmp/locks` | another andx process holds a lock (exit code 1) |
| `andx sdk uninstall <pkg>` | a single platform / build-tools / system-image directory | the SDK is not andx-managed (`ANDROID_HOME`, system paths); the package is `platform-tools` or `emulator`; `--yes` is missing |

Design tradeoffs:

- **No retention policy**: the cache is rebuildable by definition (cache.md §3), so everything is cleared. Predictable, and it never leaves "a little left over".
- **Directory shells survive**: `ensure_layout` runs afterwards so the next command cannot fail on a missing directory.
- **Concurrency guard** landed as a reusable `AndxHome::active_locks()`: every lock file is probed with `try_lock_exclusive`, and any holder aborts the command. It is the guard rail for every future destructive command too.
- **`sdk uninstall` refuses shared packages**: `platform-tools` and `emulator` underpin every build and andx itself, so removing them would break `doctor` and `run`.
- The exact path and size are printed before anything is deleted, keeping an irreversible action visible.

Real output:

```text
$ andx cache clean
cache root: /home/user/.andx
✓ removed 3 entries (412.7 MB)
kept: toolchains/ and state/

$ andx sdk uninstall 36
SDK root: /home/user/.andx/toolchains/android-sdk
remove:   …/platforms/android-36
size:     81.4 MB
✗ confirm removing Android platform 36
  Why: this deletes the package directory and cannot be undone
  andx can fix this automatically: runs the removal without asking
  Next step: andx sdk uninstall 36 --yes
[exit 1]
```

Tests: 255 unit + 29 CLI (new cases for cache clearing, lock contention, package-spec parsing, refusing a non-andx SDK, refusing shared packages, and the idempotent "not installed" path).

### Wrapper Distribution Pre-seeding (2026-12-04)

The last experience gap in Phase 2: `andx build` runs the andx-managed Gradle, while the project's `./gradlew` would fetch the very same distribution again — on a bad or absent network, "andx builds but `./gradlew` hangs".

The implementation does exactly one thing: put the verified archive where the wrapper looks, and leave the rest to Gradle.

| Decision | Rationale |
|---|---|
| Place only the zip — no `.ok` marker, no unpacking | Unpacking, marking and locking are Gradle's job; an interrupted andx write can then never pass for a finished install |
| Path `<GRADLE_USER_HOME>/wrapper/dists/gradle-<v>-bin/<MD5-base36(URL)>/` | This is `PathAssembler`'s naming rule, confirmed against a real directory (`gradle-8.9-bin/90cnw93cvbtalezasaz0blq0a`) |
| Hard-link on the same filesystem | The archive is 135 MB; measured to share an inode with `cache/dlcache/`, so 0 extra bytes |
| Target home is `GRADLE_USER_HOME` or `~/.gradle` | `./gradlew` knows nothing about `andx.toml`; only the environment and the user's home decide its home |
| Failures only warn (and `--sync` seeds too, best effort) | The project is already usable at that point; seeding is an optimisation |

Evidence:

```text
$ andx init hello
✓ Gradle wrapper generated
✓ pre-placed Gradle 9.9.3 for ./gradlew

$ ls ~/.gradle/wrapper/dists/gradle-9.9.3-bin/*/
gradle-9.9.3-bin.zip          # 2 links, same inode as cache/dlcache

$ unshare -n ./gradlew --version     # no network, no DNS
Gradle 9.9.3 … exit 0

$ unshare -n ./gradlew --version     # same project, nothing pre-seeded
org.gradle.wrapper.Install.forceFetch … exit 1
```

The round also turned up a divergence between `cache.md` §7 and the code: andx injects `GRADLE_USER_HOME=$ANDX_HOME/gradle`, so `./gradlew` shares only the distribution with `andx build`, not the dependency cache. Recorded as a known gap (cache.md §7) and closed in the next section.

Tests: 265 unit + 29 CLI.

### Unifying the Gradle Home (2026-12-04)

While writing the pre-seeding docs, checking cache.md §7 turned up a design/implementation split: both language versions and toolchain.md §5.3 said "reuse `~/.gradle` by default", `GlobalConfig::gradle_user_home()` had existed all along — **with no caller**. `Environment::env_pairs()` injected `$ANDX_HOME/gradle` instead.

The cost was measurable: 923 MB in `~/.andx/gradle` and 489 MB in `~/.gradle`, unrelated to each other, so switching from `andx build` to `./gradlew` re-downloaded ≈500 MB of dependencies (8–16 min cold). The previous round's pre-seeding covered only the 135 MB distribution.

Resolution order is now **`GRADLE_USER_HOME` env var → `[gradle] user_home` → `~/.gradle`**:

- The environment wins deliberately: whenever it is exported, `andx build` and `./gradlew` cannot disagree. That invariant is worth more than "config always wins".
- `[gradle] user_home` therefore covers the case where the environment is unset, e.g. a home pinned in config.
- `andx info` prints the effective value and its source (`GRADLE_USER_HOME` / `[gradle] user_home` / `default`), so nothing has to be guessed.

Migration and reclamation:

```text
$ andx cache clean
✓ removed 3 entries and the old andx Gradle cache (1.1 GB)
kept: toolchains/ and state/
Gradle now uses /home/rwen/.gradle for every build, shared with ./gradlew
```

`cache clean` removes the legacy `$ANDX_HOME/gradle`, but **only when it is not the Gradle home in effect** — pointing `[gradle] user_home` there keeps it. 923 MB were reclaimed on the development machine.

Verification (real builds, no mocks):

```text
default rule: HOME=/home/rwen/probe-home andx build --offline
              → /home/rwen/probe-home/.gradle/{caches,daemon,native,notifications}
env rule:     GRADLE_USER_HOME=/home/rwen/probe-env-gradle andx build --offline
              → the same layout appears there
old home:     ~/.andx/gradle keeps its 2026-12-03 mtime (never touched)
```

Tests: 269 unit + 30 CLI (three resolution-precedence cases, legacy reclamation and "in use, keep it", plus `andx info` reporting the source).

### `--json` Structured Output (2026-12-04)

Phase 2's second item: making andx reliably consumable by scripts. The hard part is not printing JSON but **guaranteeing stdout holds exactly one document**.

Three ways that could break, handled one by one:

| Risk | Handling |
|---|---|
| Gradle's task log streams to stdout (`run_inherit`) | Under `--json` it runs through a pipe and a forwarding thread, so all child stdout lands on stderr; `andx --json build` was measured to produce exactly one line |
| Human `✓`/info lines also go to stdout | `Ui` simply stops printing them in JSON mode (progress and warnings stay on stderr) |
| A failing command prints only text | Failures emit a document too: `ok:false` plus `error{kind,summary,why,fixable,fix,hint,exit_code}`, with the exit code unchanged |

`doctor` was refactored to "record as data, then render": every row is `{name,status,detail}`, so the text and the JSON cannot disagree. A failed run still carries `data.checks`, so a script learns *which* rows failed, not just that something did.

```text
$ andx --json info
{"command":"info","data":{"andx_home":"/home/user/.andx",…,"gradle_home":"/home/user/.gradle","gradle_home_source":"default"},"ok":true,"schema":1}

$ andx --json doctor --no-install        # no SDK
{"command":"doctor","data":{"checks":[…],"passed":false,"problems":["sdk"]},"error":{"exit_code":1,"kind":"environment",…},"ok":false,"schema":1}
[exit 1]
```

Rules: `schema` only bumps on breaking changes; `command` is the top-level name; success carries `data`, failure carries `error`, and `data` is optional on failure. Commands without a payload return `data:{}`, yet structured errors still apply to them.

Tests: 271 unit + 34 CLI (single document, `doctor` checks on failure, no human text on stdout, the four-part failure document).
### `local.properties`: Letting `./gradlew` Find the SDK Alone (2026-12-04)

The first error from the previous round's offline `./gradlew assembleDebug` was not a dependency but this:

```text
> SDK location not found. Define ANDROID_HOME or set sdk.dir at …/local.properties
```

`andx build` locates the SDK by injecting `ANDROID_HOME`; Gradle on its own reads `sdk.dir` from `local.properties`. Without the file, "still builds after deleting andx" was only half true.

The implementation maintains exactly one line:

| Decision | Rationale |
|---|---|
| Write only `sdk.dir`; keep comments, `ndk.dir` and blank lines verbatim | The file belongs to the user (or Android Studio); andx just records a path in it |
| Do not rewrite a matching value | Repeated builds must not churn the mtime; two `--sync` runs left the file untouched |
| Keep the first occurrence in place, merge duplicates | Gradle reads one line; leftovers only mislead |
| Escape the value as Java properties (`\\`, `:`) | `C:\\Users\\…\\Sdk` parses wrongly otherwise |
| Write only when the SDK is already usable | Creating a project must not download an SDK to write one line |
| A write failure is a warning | The project is buildable by then; the file is a convenience, not a precondition |

The SDK selection was unified as a side effect: `init` previously took the **first** `android_sdk::detect()` candidate (possibly `~/Android/Sdk`), while `andx build` uses `ANDROID_HOME` or the andx-managed SDK (`select()` orders differently). Both now share `toolchain::sdk_root()`, so the recorded path is always the one the build actually uses — otherwise the wrapper would silently build against a different SDK.

Verification (real builds, no mocks):

```text
$ andx init hello            # SDK already installed
sdk.dir:    /home/rwen/.andx/toolchains/android-sdk (local.properties)

$ rm local.properties && env -u ANDROID_HOME ./gradlew assembleDebug
> SDK location not found …                              # counterfactual: the file is required

$ andx build                 # restores sdk.dir, keeps the user's ndk.dir and comment
$ env -u ANDROID_HOME ./gradlew assembleDebug
BUILD SUCCESSFUL in 1s

$ unshare -n … ./gradlew assembleDebug    # no network, no ANDROID_HOME
BUILD SUCCESSFUL in 13s
```

Tests: 281 unit + 34 CLI (ten new `local.properties` cases: creation, preserving user keys, in-place replacement, idempotency, Windows escaping, missing trailing newline, colon syntax, `sdk.dir.extra` not misread, duplicate merging, following a moved SDK).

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

Status check (2026-12-03) so nothing gets rebuilt twice:

- ✅ Already delivered in Phase 1: `andx sdk update`, `andx jdk uninstall`, mirror host rewriting with fallback (including `strict_mirror`), SOCKS5 proxy parsing
- ✅ `andx sdk uninstall <pkg>` (andx-managed SDKs only; refuses platform-tools/emulator; needs confirmation)
- ✅ `andx cache clean` (clears cache contents, keeps `toolchains/` and `state/`, refuses while a lock is held)
  - ⚠️ Still applies (found by real-run testing): deleting `toolchains/gradle/<v>` while that version's Gradle **daemon is still running** breaks the next build with `NoSuchFileException: …/gradle-runtime-api-info-<v>.jar`, because the daemon still holds the classpath of the deleted distribution. Removal commands must stop the daemon first (`gradle --stop`) or refuse to delete a toolchain in use.
- ✅ `andx init .` imports an existing project (writes a 6-line `andx.toml`; Gradle stays the source of truth; delivered in this round)
- ✅ wrapper dists pre-seeding (`andx init`/`--sync` place the verified distribution in the wrapper's home; offline `./gradlew` verified)
- ✅ **`./gradlew` could not locate the SDK** (found during 2026-12-04 verification, fixed the same day): `andx init` writes no `local.properties`, and `andx build` only works because it injects `ANDROID_HOME`. Running `./gradlew assembleDebug` outside andx therefore fails with `SDK location not found` — still short of "the project builds after deleting andx". Proposal: once `andx build`/`--sync` has resolved the SDK, write `sdk.dir` into `local.properties` (preserving other keys); write it at init only when the SDK already exists, so creating a project never triggers a download for this.
- ✅ `--json` structured output (payloads for `info`/`doctor`/`build`/`jdk list`/`sdk list`/`emulator list`; structured errors everywhere; stdout guaranteed to hold one document)
- ✅ online compatibility-matrix supplements (**Strategy A, delivered 2026-12-04**): the verified built-in baseline is retained; known combinations require no network, and only explicitly declared AGP/Gradle versions outside built-in coverage trigger a lookup of one fixed URL. Failures degrade through a valid cache → the fixed URL (10 s, single attempt) → a stale cache → the built-in baseline, and a failed refresh backs off for an hour. Remote data neither overrides known rows nor changes template defaults. Two defects were fixed along the way: an unknown AGP used to skip the independent Gradle/JDK ceiling, and string-prefix matching let `9.50.0` match `9.5`. `doctor` now also reports an unparseable `andx.toml` as a failing check (it used to treat the directory as "not a project", which hid the problem). `andx build`/`run` and `doctor` share the check, and `doctor --json` exposes `source`/`snapshot`/`stale`. See toolchain.md §1.1 (the Phase 2 outcome of review conclusion 16)
- ✅ **`doctor` validated the defaults for imported projects** (fixed 2026-12-04, v0.4.0): the `andx.toml` written by `andx init .` records no versions — the Gradle files are the source of truth — and `build` re-reads them every run, while `doctor` kept checking the defaults (9.5.3/9.9.3) and so reported a combination the project never used. Doctor now reuses `effective_manifest`. The same pass fixed the hints: the Gradle/JDK fixes now quote the rule's own bound (an online rule can require a version above the default), and a compileSdk overrun says to lower `compile_sdk` instead of installing an older platform. When the real versions cannot be read, that is reported as a failing check rather than silently falling back to the defaults.
- ✅ **First-time JDK installation always failed** (reported 2026-12-04, fixed the same day, v0.4.2): two defects stacked, both only reachable on a machine with **no** JDK. ① `extract_auto` chose the archive format from the file name, but verified downloads are cached as `cache/dlcache/<hash>` with no extension, so it failed before extraction even started — `unsupported archive format: fa348fb24ac7b275`; the format now comes from the magic bytes (`PK\x03\x04`, `1f 8b`), and an unknown format reports the leading bytes it saw. ② Fixing that exposed the second one immediately: extraction refused **every** symlink and hard link, while Temurin tarballs contain `legal/<module>/ADDITIONAL_LICENSE_INFO -> ../../LICENSE`. Only escaping targets are refused now, and links are created after all regular entries are extracted (security.md §4). This path survived until v0.4.0 because the e2e image pre-installed `openjdk-21-jdk-headless`, so **CI never exercised the JDK download path**; that package is gone, and cold-e2e now fails unless andx installs its own JDK (the script asserts `toolchains/jdk/*/bin/java` exists).
- ✅ cold-e2e failures are visible to outsiders (v0.4.2): workflow logs need an authenticated token (the public API answers 403), so only repository members could see why it failed. The tail of the container output is published as an `::error` **annotation** now — annotations are public, and this is what pinned the failure to the refused symlink.
- ✅ Download progress no longer floods the terminal (v0.4.1): on a terminal the line is rewritten in place (`JDK 21: 47% (94/198 MB)`); when stderr is not a terminal (CI, pipes, redirection) it prints one line at the start and one at the end. It previously printed a line per 10% — eleven lines for a 200 MB JDK — and the first line used a different label from the rest (`JDK 21 (OpenJDK21U-….tar.gz): 0%` followed by `JDK 21: 0%`).
- ✅ **The proxy stopped at andx itself** (fixed 2026-12-07): `[proxy]`/`*_PROXY` only reached andx's own HTTP client, so `andx build` still fetched AGP/Compose dependencies directly and failed. Measured: Gradle **ignores** `HTTP(S)_PROXY` entirely (dependency resolution stayed direct with the variables exported) and reads JVM system properties only. The effective proxy is now injected as `-Dhttps.proxyHost`/`-D…nonProxyHosts` into every Gradle invocation (including `andx init`'s `gradle wrapper`), with credentials routed through `GRADLE_OPTS` so they never enter argv or logs; `HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY` are exported to child processes, so `android sdk` uses the same proxy. `no_proxy` is converted to Java's `|`-separated `*.` wildcard form (port suffixes stripped, CIDR dropped — documented). `andx info`/`doctor` show the effective proxy and its source with credentials redacted. Remaining: legacy `sdkmanager` (Java, no injection point) and a manually run `./gradlew` (configure `gradle.properties`).
- ⬜ **No read timeout on downloads** (found while verifying 2026-12-04): the HTTP client sets `timeout(None)`, so a peer that silently stops sending leaves the process waiting forever — measured after Adoptium throttled a transfer: `.part` stopped growing and the process never exited (only `kill` ended it). reqwest's blocking API does not expose `read_timeout`, so the fix is either a per-attempt overall deadline plus resume, or moving the transfer into a worker thread with a watchdog. That changes network semantics, so it is evaluated on its own rather than folded into this hotfix.
- ✅ **`compileSdk = 37` asked for a platform that does not exist** (reported 2026-12-07 in a real user run, fixed the same day): three defects stacked behind one symptom — `andx build` and `andx sdk install 37` both printed `the SDK CLI reported success but Android platform 37 is still missing`. ① The level was translated to `platforms;android-37`, which no longer exists: from API 37 the base platform itself carries a minor (`android-37.0`, `-37.1`, `-37.2`), and AGP resolves `compileSdk = 37` to the hash string `android-37.0` — measured by building against each level and reading AGP's `Failed to find target with hash string ...` (34/35/36 stay bare, `36.1`, `37 → 37.0`, `38 → 38.0`; `android-36.0` was never published). The name now follows that rule (`MINOR_VERSIONED_API_LEVEL`), pinned by a test. ② `android sdk` prints `Package platforms/android-37 not found.` and exits **0**, so the exit code proved nothing and the message hid the cause; the directory check still decides, and when it fails the CLI's own words are quoted (indented under the reason). ③ `doctor` showed `✓ Platform android-37.2` — the alphabetically last installed directory — directly above `! SDK components missing Android platform 37`, which reads like a contradiction; with a project the row now names the platform AGP will look for and lists the installed ones as context (v0.5.1).
- ⬜ **AAR-metadata failures are handed to AGP untouched** (2026-12-07): a project whose `compileSdk` is lower than its dependencies require (for example `compileSdk = 37` with compose-ui 1.13.0 requiring ≥ 37.1) fails in `checkDebugAarMetadata`. AGP's message names the remedy, but the fix spans two places — `compile_sdk` in `andx.toml` and the managed block. Proposal: recognise that failure and print the exact edit plus `andx init --sync`.
- ⬜ real corporate-proxy verification (currently only a local mock server)

## 5. Phase 3 — Reproducibility & Dependency UX

- Gradle dependency verification (`gradle dependencies --write-locks` + metadata) as the official lockfile mechanism; decision rationale in project-format.md §5
- `andx add <dependency>` (writes version catalog + app dependency block)
- Dependency conflict reports (via Gradle reports, not self-parsed)
- Release pipeline: install-script & binary signing (GPG/cosign; Phase 1 already ships a sha256-verified install.sh)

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
| R1 | ~~AGP 9 built-in Kotlin / compose plugin version match unknown~~ **closed** | — | measured: AGP 9.5.3 bundles KGP 2.2.10, compose plugin 2.2.10, build succeeded |
| R2 | first build downloads multiple GB; slow | poor acceptance experience | progress display, cache reuse, retries; pre-cache the acceptance machine |
| R3 | SDK license hashes, cmdline-tools checksum source details | auto-acceptance may fail | verify against real tool output at implementation (security.md §10) |
| R4 | `andx run` dead-ends with no device | MVP acceptance blocked | emulator moved into Phase 1: `andx run` with no device interactively offers to create/start an emulator; where emulators are unavailable (no KVM), it prints device options and exits with code 1 (non-blocking, not a failure) |
| R5 | no direct Google access from the network | downloads fail | mirror mechanism in place from Phase 1 (networking.md §7) |
