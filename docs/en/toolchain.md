# andx Toolchain Design

> Status: Phase 0 review approved (2026-12-02)
> Related docs: [architecture.md](architecture.md), [cache.md](cache.md), [security.md](security.md)

## 1. Version Matrix (verified by the 2026-12-02 pre-experiment)

The table below was validated by a real build in Phase 1 step 1 (minimal Compose
project, `assembleDebug` succeeded) — it is measured, not assumed.

| Component | Version | Notes |
|---|---|---|
| AGP | 9.5.3 | Current stable (9.6 is alpha-only); supports up to API 37 |
| Gradle | 9.9.3 | Current stable; requires ≥ 9.5.0 |
| Kotlin | 2.2.10 (bundled by AGP) | Read from the AGP 9.5.3 POM; the Compose compiler plugin must match |
| Compose BOM | 2026.11.01 | Latest stable on Google Maven |
| JDK | 21 (andx default) | AGP needs ≥ 17; Gradle 9.9 verified running on JDK 25 (ceiling 25) |
| compileSdk | **37.2** | Android now ships minor API levels; package is `platforms;android-37.2` |
| minSdk | **24** | Compose Material3 1.5.0 requires ≥ 24 (23 fails the build) |
| targetSdk | 37.2 | Defaults to compileSdk |
| build-tools | **36.0.0** | **AGP 9.5.3's own default** (measured: with only 37.0.0 installed, AGP downloaded 36.0.0 anyway; pre-install AGP's default to avoid the duplicate download) |
| platform-tools | 37.0.3 | Provides adb |
| cmdline-tools | 23.0 (build 16111833) | The manifest only publishes **sha1** (`e025545c62a8e64c7559119566a569fb1dec5f60`), size 181052239 |
| SDK repository | `repository2-4.xml` | v3 is stale; old cmdline-tools (12.0) cannot read v4 manifests |

### Behaviour changes found during the experiment (implementation must adapt)

1. **`sdkmanager` is deprecated**: cmdline-tools 23.0 prints `WARNING: The SDK Manager CLI tool (sdkmanager) is deprecated. Android CLI will be used instead`, with `android sdk` as the replacement. The command still works, but:
   - the first run downloads the `android` CLI and needs a **writable `$HOME` and `ANDROID_USER_HOME`**, otherwise it fails with `Failed to create output file / Read-only file system`;
   - it prints a ToS and metrics notice; `--no-metrics` suppresses the latter.
2. **Package separator changed**: `--list` prints `/` (`build-tools/37.0.0`, `platforms/android-37.2`); installation accepts both `;` and `/`. andx uses `;` internally (older-tool compatible) and `/` for display.
3. **Minor API levels**: `platforms;android-37` does not exist; only `platforms;android-37.2`. On the AGP side use `compileSdk = 37` plus `compileSdkMinor = 2`.
4. **androidx enforces a compileSdk floor**: compose-ui 1.13.0 requires ≥ 37.1, core-ktx 1.19.1 and lifecycle 2.11.1 require ≥ 37, so compileSdk 36 fails outright.
5. **Old cmdline-tools are unusable**: the system copy (12.0) cannot fetch remote manifests (`Failed to download any source lists`); andx must ship 23.0.

> Re-verification (mandatory before each release): AGP from
> `dl.google.com/dl/android/maven2/com/android/application/com.android.application.gradle.plugin/maven-metadata.xml`;
> Compose BOM from `.../androidx/compose/compose-bom/maven-metadata.xml`; Gradle from
> `services.gradle.org/versions/current`; SDK packages from `repository2-4.xml`; the
> bundled Kotlin version from the `kotlin-gradle-plugin` dependency in the AGP POM.

## 2. AGP 9 Template Facts (verified from official release notes)

- Minimum Gradle **9.5.0**, minimum JDK **17**, max API **37**.
- **compileSdk needs a minor version**: `compileSdk = 37` plus `compileSdkMinor = 2` (AGP 9.5 `CommonExtension` exposes `compileSdkMinor`).
- **build-tools is not derived from compileSdk**: AGP 9.5.3 requests **36.0.0** by default (measured log line `Install Android SDK Build-Tools 36 v.36.0.0`); the template omits `buildToolsVersion` and andx pre-installs AGP's default.
- **Built-in Kotlin** (`android.builtInKotlin=true` default): the `org.jetbrains.kotlin.android` plugin is no longer applied; AGP has a runtime dependency on KGP.
- Compose still requires the **`org.jetbrains.kotlin.plugin.compose`** plugin, whose version must match the bundled KGP: AGP 9.5.3 bundles **2.2.10** (verified).
- New DSL (`android.newDsl=true` default): the `android {}` block uses the new public interfaces; the template uses minimal DSL only.

## 3. JDK

### 3.1 Detection Order (resolve phase)

1. `JAVA_HOME` environment variable (if it points to a valid JDK)
2. `java` on `PATH` (parse `java -version` major version)
3. Common install paths: `/usr/lib/jvm/*`, `/opt/java/*`, Android Studio bundled JBR (MVP may skip)
4. `~/.andx/toolchains/jdk/<version>/` (installed by andx)

### 3.2 Version Judgment

- Parse the major version from `java -version` / `javac -version` output (`openjdk version "17.0.2"` → 17).
- Compare with andx.toml `[jdk] version`: equal → OK; lower → warn and optionally auto-install the required version; higher → OK only up to the maximum JDK version supported by the current Gradle (Gradle enforces an upper bound on the JDK major that may run the daemon and refuses to start beyond it); above the bound → treated as insufficient: warn and optionally auto-install the required version.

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
emulator + system-images;android-36;google_apis;x86_64 (installed by andx emulator create)
```

- Package names derive from andx.toml's `compile_sdk`/`build_tools`; users never deal with sdkmanager naming.
- sdkmanager needs a JDK: invoke with `JAVA_HOME` set to andx's resolved JDK.

### 4.5 Wrapped Commands

```text
andx sdk list       → list installed + available (offline: installed only)
andx sdk install 36 → install platform-36 and matching build-tools
andx sdk doctor     → SDK integrity check (licenses, key components)

andx emulator list    → list AVDs
andx emulator create  → install the system-image and create an AVD (avdmanager wrapper; KVM check first)
andx emulator start   → start and wait for boot (adb wait-for-device + sys.boot_completed)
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
- **Distribution pre-seeding (delivered 2026-12-04)**: after `andx init` writes the wrapper, the verified archive is placed where the wrapper looks for it, `$GRADLE_USER_HOME/wrapper/dists/gradle-<version>-bin/<hash>/` (`~/.gradle` when `GRADLE_USER_HOME` is unset), where `<hash>` is the MD5 of the distribution URL in base 36. The wrapper then unpacks locally instead of downloading.
  - Only the archive is placed: unpacking, the `.ok` marker and the `.lck` lock stay Gradle's business, so a half-written andx directory can never be mistaken for a finished install.
  - Hard-linked when both paths share a filesystem (measured: same inode as `cache/dlcache/`, 0 extra bytes); otherwise an atomic copy via a `.seed` staging file and rename.
  - Offline check (`unshare -n`, no DNS): `./gradlew --version` exits 0 after seeding and 1 without it (`Install.forceFetch` fails).
  - Dependencies are shared too: `andx build` and `./gradlew` now use the same `GRADLE_USER_HOME` (cache.md §7), so the AGP/Compose artifacts andx fetched are reused by the wrapper — `./gradlew assembleDebug` was verified inside a network-less namespace.
  - `andx init --sync` seeds too, so existing projects benefit without being recreated; if the archive is not in the download cache the step is skipped silently and sync's result is unchanged.

### 5.3 Invocation Convention

```text
andx build →  [ensure JDK/SDK/Gradle] → gradle assembleDebug
andx run   →  [ensure + build] → adb install → am start
```

Environment injection: `JAVA_HOME=<jdk>`, `ANDROID_HOME=<sdk>`, `ANDROID_SDK_ROOT=<sdk>` (both set for legacy tools), `GRADLE_USER_HOME=<env var | [gradle] user_home | ~/.gradle>` (shared with `./gradlew`, see cache.md §7).

## 6. How AGP/Kotlin Versions Relate to andx.toml

- `[agp] version` and `[kotlin] version` are written into the generated version catalog (`gradle/libs.versions.toml`).
- AGP 9 built-in Kotlin: `[kotlin] version` is **optional**; leave empty to use AGP's bundled KGP; when set explicitly, declare KGP and KSP via `buildscript { classpath(...) }` in the template (official upgrade path).
- The Compose plugin version is pinned at implementation time to match the bundled KGP (verified in R1) and is not exposed to users.

## 7. Compatibility Checklist (doctor rules)

| Check | Pass condition |
|---|---|
| OS | Supported platform (Linux x86_64 MVP) |
| JDK | Exists and 17 ≤ major ≤ current Gradle's supported maximum; matches or exceeds `[jdk] version` |
| Android SDK | Exists and contains `platforms;android-<compile_sdk>` |
| Build Tools | `build-tools;<build_tools>` installed |
| platform-tools | `adb` present |
| Emulator | `emulator` and the matching system-image installed (needed for `andx run` no-device guidance); KVM availability reported separately |
| Gradle | andx distribution present or downloadable; project wrapper intact |
| AGP/Kotlin | Consistent with andx.toml declarations (verifiable from generated files) |
| licenses | `$SDK_ROOT/licenses/android-sdk-license` exists |
| Network | Reachability probe (skipped offline, marked OFFLINE) |
