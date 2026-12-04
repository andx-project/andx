# andx Cache & Directory Layout Design

> Status: Phase 0 review approved (2026-12-02)
> Related docs: [architecture.md](architecture.md), [security.md](security.md), [networking.md](networking.md)

## 1. Design Goals

- Users are not required to set `JAVA_HOME` / `ANDROID_HOME` etc.
- Multiple projects share one toolchain and download cache; no duplicate downloads.
- Clear distinction between: cache (deletable, rebuildable), user state (not casually deletable), version isolation (coexistable, upgradeable).
- All installations follow an atomic protocol; the directory is complete and usable at any moment (§5).

## 2. Directory Layout

The root defaults to `~/.andx` and can be overridden with the `ANDX_HOME` environment variable (consistent across platforms). All paths must derive from this root; never hardcode `~/.andx`. Tests and isolated environments rely on this variable for a hermetic layout.

```text
${ANDX_HOME:-~/.andx}/
├── toolchains/                      # version-isolated installed tools (deletable; reinstall cost = re-download)
│   ├── jdk/
│   │   └── 21/                      #   bin/java
│   ├── gradle/
│   │   └── 9.7.1/                   #   bin/gradle
│   └── android-sdk/                 #   SDK root (ANDROID_HOME points here)
│       ├── cmdline-tools/latest/
│       ├── platform-tools/
│       ├── platforms/android-36/
│       └── build-tools/36.0.0/
├── downloads/                       # downloaded archives (deletable)
│   └── <sha256(url)[:12]>.part      #   .part = incomplete/unverified
├── cache/                           # non-tool cache (deletable)
│   ├── metadata/                    #   repository XML, catalog JSON, compat-v1.json, etc.
│   └── dlcache/                     #   final location of verified archives
├── state/                           # user state (do not casually delete)
│   ├── licenses-accepted.json       #   accepted SDK license records
│   ├── config.toml                  #   global config (mirrors/proxy/offline preferences)
│   └── last-error.log               #   diagnostic info of the last failure
└── tmp/                             # atomic-install temp area (safe to delete after crashes)
```

> There is **no** `gradle/` under the root: Gradle's own home is shared with `./gradlew` at `~/.gradle` (§7). Earlier versions kept it here; `andx cache clean` removes it.

## 3. Classification Rules

| Directory | Nature | Deletable? | Notes |
|---|---|---|---|
| `toolchains/` | install artifacts | yes, then reinstall | version-isolated; coexist & atomic upgrade |
| `downloads/` | transport intermediate | yes | basis for retry; promoted into cache after verification |
| `cache/` | pure cache | yes | deleting at any time never affects correctness |
| `state/` | user state | not casually | license records, global config; deletion forces license re-acceptance |
| `tmp/` | temp | yes | crash cleanup target |

## 4. Version Isolation & Upgrades

- All tool directories carry the full version: `jdk/21`, `gradle/9.7.1`, `build-tools/36.0.0`.
- **No symlinks to a "current version"**: avoids dangling links; andx always executes the exact versioned path resolved in the resolve phase.
- Upgrade = install the new version directory; old versions stay. `andx jdk uninstall 17` / `andx sdk uninstall ...` (Phase 2) handle cleanup.
- Android SDK special case: sdkmanager itself manages `platforms/android-36` etc., and `cmdline-tools/latest` is a hard sdkmanager convention. SDK "version isolation" is handled by sdkmanager's own package naming (`platforms/android-36` coexists naturally); andx does not touch its internal layout.

## 5. Atomic Installation Protocol

Every tool installation (JDK/Gradle/cmdline-tools/SDK components) follows:

```text
1. download to downloads/<hash>.part
2. verify checksum (failure → delete .part, error/retry)
3. on success → move to cache/dlcache/<hash>
4. extract to tmp/install-<name>-<version>-<pid>/
5. validate the extracted result (bin/java exists, sdkmanager executable, etc.)
6. rename into the versioned target directory (rename on the same target is atomic)
```

Key points:

- If the target directory exists, it is treated as "already installed" and skipped (idempotent).
- Extraction and validation happen entirely in `tmp/`; **never** write incrementally into an active installation.
- `rename` is atomic on POSIX; Windows uses `fs::rename` overwrite semantics or `MoveFileEx` (verify at implementation, see roadmap).
- Each tool directory holds an fs2 exclusive lock: prevents two andx processes installing the same version concurrently.

## 6. Concurrency & Locks

- Lock files live in `$ANDX_HOME/tmp/<name>.lock` (fs2 exclusive lock).
- Lock granularity = specific tool version (`jdk-21.lock`, `gradle-9.7.1.lock`, `sdk.lock`).
- Only the "write" path (ensure phase) locks; the read path (detection) does not.

## 7. Gradle Cache (GRADLE_USER_HOME) Trade-off

- **Reuse the system `~/.gradle` by default**: Gradle dependency cache, daemon, wrapper dists all live there. Rationale:
  1. shared with other tools (Android Studio, manual gradlew) — avoids downloading GBs of deps twice;
  2. generated projects keep their "normal Gradle project" semantics;
  3. daemon reuse makes builds faster.
- Global config offers `gradle.user_home` to override (CI, isolated environments).
- Note: `~/.gradle` is a mix of user state and cache; andx never cleans it, doctor only checks availability.
- ✅ **Unified (2026-12-04)**: `andx build`/`run` inject the same `GRADLE_USER_HOME` the wrapper uses, resolved as **`GRADLE_USER_HOME` environment variable → `[gradle] user_home` in the global config → `~/.gradle`**; `andx info` prints the effective value and its source.
  - The environment coming first is deliberate: whenever it is exported, `andx build` and `./gradlew` cannot disagree, so there is exactly one dependency cache.
  - Migration: earlier versions kept Gradle's home at `$ANDX_HOME/gradle`. It is unused now, and `andx cache clean` removes it (923 MB reclaimed on the development machine); it is kept if `[gradle] user_home` happens to point there.
  - The gain is measurable: dependencies fetched by `andx build` are reused by `./gradlew` — `./gradlew assembleDebug` was verified inside a network-less namespace, where it previously re-downloaded ≈500 MB over 8–16 minutes.

## 8. Disk Usage & Cleanup

- `andx cache clean` (Phase 2): clears `downloads/`, `cache/`, and stale `tmp/` leftovers.
  - Strategy A's online compatibility cache lives under `cache/metadata` and may be removed by cleanup. The last-known-good document remains usable after its TTL expires, and a new document replaces it atomically only after full validation. Missing or corrupt cache data always falls back to the binary's built-in matrix, so default-project correctness is unaffected. The sibling `compat-v1.attempt` marker only records a failed refresh (it drives the one-hour backoff); deleting it costs at most one extra attempt.
- `andx sdk doctor` can report SDK usage and unused platform packages.
- `andx sdk uninstall <pkg>` (delivered in v0.2.0): removes a platform, build-tools revision or system image. Only **andx-managed** SDKs are eligible (an `ANDROID_HOME` or system SDK belongs to the user or Android Studio and is refused); `platform-tools` and `emulator` cannot be removed because every build and andx itself depend on them; `--yes` is required, and the exact path and size are printed first.
- It also removes the legacy `$ANDX_HOME/gradle` home from earlier versions, unless that directory is the Gradle home currently in effect (§7).
- MVP does no automatic quota management, but checks free disk space before downloads with scenario-based thresholds: below 5 GB free warns for the base toolchain (JDK/Gradle/SDK); below 10 GB warns when emulator system images are involved.

## 9. Multi-User / Multi-Machine (Phase 3 outlook)

- Toolchains are user-level shared (`~/.andx`); no system-level install planned.
- Reproducibility comes from andx.toml + version pinning; the cache itself needs no cross-machine sync (CI scenarios are handled by CI caching).
