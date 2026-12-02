# andx Toolchain Design

> Status: Phase 0 review approved (2026-12-02)
> Related docs: [architecture.md](architecture.md), [cache.md](cache.md), [security.md](security.md)

## 1. Version Matrix (verified online, 2026-08)

| Component | Version | Notes |
|---|---|---|
| AGP | 9.3.2 | Current stable; max supported API 37 |
| Gradle | 9.7.1 | ≥ AGP 9.3's minimum of 9.5.0 |
| Kotlin | Built-in | AGP 9 bundles KGP; `org.jetbrains.kotlin.android` no longer applied; Kotlin 2.4.10 optional explicit upgrade |
| Compose BOM | 2026.08.00 | Latest on Google Maven |
| JDK | 21 (andx default) | AGP/Gradle minimum is 17 |
| compileSdk / targetSdk | 36 | Latest platform package `platforms;android-36` |
| build-tools | 36.0.0 | AGP 9.x default version |
| platform-tools | latest | Contains adb |
| commandline-tools | `..._latest.zip` | Versioned URL with `_latest`; repository XML carries per-build checksums |

> Note: this matrix is a snapshot from 2026-08 and is several months stale. The first step of the Phase 1 pre-experiment (roadmap.md §3 step 1) must re-verify it against the official metadata below and update this table before freezing template constants:
> - AGP versions: `dl.google.com/dl/android/maven2/com/android/application/com.android.application.gradle.plugin/maven-metadata.xml`
> - Compose BOM: `.../androidx/compose/compose-bom/maven-metadata.xml`
> - Gradle: `services.gradle.org/versions/current`
> - SDK packages: `dl.google.com/android/repository/repository2-3.xml`

## 2. AGP 9 Template Facts (verified from official release notes)

- Minimum Gradle **9.5.0**, minimum JDK **17**, Build Tools **36.0.0**, max API **37**.
- **Built-in Kotlin** (`android.builtInKotlin=true` default): the `org.jetbrains.kotlin.android` plugin is no longer applied; AGP has a runtime dependency on KGP.
- Compose still requires the **`org.jetbrains.kotlin.plugin.compose`** plugin, whose version must match the KGP actually used in the build (bundled KGP version to be verified by a real build during implementation; see risk R1).
- New DSL (`android.newDsl=true` default): the `android {}` block uses the new public interfaces; the template uses minimal DSL only.

## 3. JDK

### 3.1 Detection Order (resolve phase)

1. `JAVA_HOME` environment variable (if it points to a valid JDK)
2. `java` on `PATH` (parse `java -version` major version)
3. Common install paths: `/usr/lib/jvm/*`, `/opt/java/*`, Android Studio bundled JBR (MVP may skip)
4. `~/.andx/toolchains/jdk/<version>/` (installed by andx)

### 3.2 Version Judgment

- Parse the major version from `java -version` / `javac -version` output (`openjdk version "17.0.2"` → 17).
- Compare with andx.toml `[jdk] version`: equal → OK; higher → OK (JDK is backward compatible); lower → warn and optionally auto-install the required version.

### 3.3 Installation (ensure phase, only when missing/insufficient)

- Source: **Adoptium Temurin**, official API:
  `https://api.adoptium.net/v3/binary/latest/21/ga/linux/x64/jdk/hotspot/normal/eclipse`
- Metadata & checksum: `v3/assets/latest/21/ga` returns JSON with download link and sha256.
- download → verify → extract to temp → validate `bin/java` executable → atomic rename to `~/.andx/toolchains/jdk/21/`.
- MVP does not build a complex resolver: only "system has it → use it; missing → install the pinned Temurin version".
- Mirrors: global config `[mirror] jdk` overrides the API base URL (see networking.md).

## 4. Android SDK

### 4.1 Detection Order

1. `ANDROID_HOME` / `ANDROID_SDK_ROOT` environment variables
2. Common paths: `~/Android/Sdk`, `/opt/android-sdk`
3. `~/.andx/toolchains/android-sdk/`

### 4.2 Bootstrap Installation

```text
download commandlinetools-linux-<build>_latest.zip
  → verify (checksum of the matching build from repository2-3.xml)
  → extract to temp
  → validate sdkmanager exists and is executable
  → atomic install to ~/.andx/toolchains/android-sdk/cmdline-tools/latest/
```

- Use `commandlinetools-linux_latest.zip` directly (redirects to the newest build); the `latest` directory name is a sdkmanager convention and is mandatory.
- Checksum acquisition: resolve the redirect to get the concrete build number, then look up its checksum in `repository2-3.xml` (implementation detail: XML provides sha1; fallback strategy when sha256 is absent is in security.md).

### 4.3 License Acceptance

- Write acceptance files into `$SDK_ROOT/licenses/` (`android-sdk-license`, etc.) before installing, avoiding interaction.
- Known acceptance hashes must be verified against a real `sdkmanager --licenses` output during implementation and recorded in security.md.

### 4.4 Component Installation (`sdkmanager --sdk_root=...`)

```text
platform-tools
platforms;android-36
build-tools;36.0.0
emulator (optional, Phase 2)
```

- Package names derive from andx.toml's `compile_sdk`/`build_tools`; users never deal with sdkmanager naming.
- sdkmanager needs a JDK: invoke with `JAVA_HOME` set to andx's resolved JDK.

### 4.5 Wrapped Commands

```text
andx sdk list       → list installed + available (offline: installed only)
andx sdk install 36 → install platform-36 and matching build-tools
andx sdk doctor     → SDK integrity check (licenses, key components)
```

## 5. Gradle

### 5.1 Distribution Management

- Gradle distributions are **managed by andx**: download `gradle-9.7.1-bin.zip` to `~/.andx/toolchains/gradle/9.7.1/`.
- Checksum: sidecar `-bin.zip.sha256` file on `services.gradle.org`.
- After verify+extract, run `bin/gradle`; do not set `GRADLE_HOME` (not needed by Gradle; avoids polluting the environment).

### 5.2 Wrapper

- After `andx init`, run `gradle wrapper --gradle-version <version>` to generate `gradlew` and `gradle/wrapper/`.
- The generated `gradle-wrapper.properties` points to `services.gradle.org` (portable), **not** to an andx-local path.
- Effect: `andx build` uses the andx-managed Gradle; after deleting andx, `./gradlew` still builds independently (Principle 5).
- Optional optimization (Phase 2): pre-seed the already-downloaded distribution into `~/.gradle/wrapper/dists` to avoid duplicate wrapper downloads.

### 5.3 Invocation Convention

```text
andx build →  [ensure JDK/SDK/Gradle] → gradle assembleDebug
andx run   →  [ensure + build] → adb install → am start
```

Environment injection: `JAVA_HOME=<jdk>`, `ANDROID_HOME=<sdk>`, `ANDROID_SDK_ROOT=<sdk>` (both set for legacy tools), `GRADLE_USER_HOME` (not set by default; reuse `~/.gradle`, see cache.md).

## 6. How AGP/Kotlin Versions Relate to andx.toml

- `[agp] version` and `[kotlin] version` are written into the generated version catalog (`gradle/libs.versions.toml`).
- AGP 9 built-in Kotlin: `[kotlin] version` is **optional**; leave empty to use AGP's bundled KGP; when set explicitly, declare KGP and KSP via `buildscript { classpath(...) }` in the template (official upgrade path).
- The Compose plugin version is pinned at implementation time to match the bundled KGP (verified in R1) and is not exposed to users.

## 7. Compatibility Checklist (doctor rules)

| Check | Pass condition |
|---|---|
| OS | Supported platform (Linux x86_64 MVP) |
| JDK | Exists and major ≥ 17; matches or exceeds `[jdk] version` |
| Android SDK | Exists and contains `platforms;android-<compile_sdk>` |
| Build Tools | `build-tools;<build_tools>` installed |
| platform-tools | `adb` present |
| Gradle | andx distribution present or downloadable; project wrapper intact |
| AGP/Kotlin | Consistent with andx.toml declarations (verifiable from generated files) |
| licenses | `$SDK_ROOT/licenses/android-sdk-license` exists |
| Network | Reachability probe (skipped offline, marked OFFLINE) |
