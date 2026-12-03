# andx CLI Design

> Status: Phase 0 review approved (2026-12-02)
> Related docs: [architecture.md](architecture.md)

## 1. Principles

- **Convention over configuration**: `andx init hello`, `andx build`, `andx run` are all non-interactive.
- Few commands, sensible defaults, actionable errors.
- Stable, scriptable output: progress to stderr, results to stdout; color only in TTY mode.

## 2. Command Tree

```text
andx
├── init [name]        Create a new project (import when the current dir holds a complete project)
│   └── --sync         Regenerate Gradle files from andx.toml (provided in Phase 1)
├── build              Build the debug APK
│   └── --release      Build release
├── run                Build + install + launch (default: debug)
│   └── --device <serial>  Select a device (required with multiple devices)
├── doctor             Environment & project health check
├── info               Print andx version, cache directory, config sources
├── sdk
│   ├── list           List installed/available SDK components
│   ├── install <api>  Install platform, build-tools, platform-tools (build-tools is AGP's default revision, not `<api>.0.0`)
│   ├── update         Update installed components
│   └── doctor         SDK integrity check (licenses, key components)
├── jdk
│   ├── list           List available/installed JDKs
│   ├── install <v>    Install a JDK version
│   └── uninstall <v>  Uninstall (Phase 2)
└── emulator
    ├── list           List AVDs
    ├── create <name>  Create an AVD (auto-installs the system-image, detects KVM)
    └── start <name>   Start and wait for boot to complete
```

Common global options:

```text
--offline           disallow network
--verbose / -v      verbose logging (stream subprocess output)
--no-install        do not auto-install missing components; error instead
--color <auto|always|never>
--yes / -y          auto-accept all prompts
```

## 3. Default Behaviors per Command

| Command | Default behavior |
|---|---|
| `init hello` | Creates `hello/` in the current dir; template + `andx.toml` + `gradle wrapper`; if the target exists and is non-empty → error (unless `--force`, Phase 2) |
| `build` | `assembleDebug`; auto-ensures JDK/SDK/Gradle; prints the APK output path to stdout (located at the conventional path `app/build/outputs/apk/debug/app-debug.apk`; Gradle output is not parsed); `--release` requires the `[signing]` section in andx.toml (see project-format.md §2) and errors when unconfigured instead of silently degrading; the artifact must pass build-tools' `apksigner verify`, otherwise the build fails |
| `run` | Builds, then locates the APK at the same conventional path; exactly one device → `adb install -r` + launcher Activity resolved via `aapt dump badging` + `am start`; multiple devices → list them, hint `--device <serial>`, exit code 1; no device → interactively offer to create/start an emulator (`--yes` auto-creates a default AVD), and where emulators are unavailable (no KVM) print device options and exit code 1 |
| `doctor` | Reports each item from the toolchain.md §7 checklist; missing items get fix commands; final overall PASS/FAIL summary |
| `info` | Version, `ANDX_HOME` (or default `~/.andx`) location, effective config sources (project/global/default), key paths |

## 4. Error Message Spec

Every error output must include four parts:

```text
✗ What happened: Android SDK platform-36 is not installed
  Why: andx.toml declares compileSdk = 36, but platforms/android-36 is missing from the SDK
  andx can fix this automatically: yes (downloads ~60 MB)
  Next step: run andx build (auto-install) or andx sdk install 36
```

Format rules:

- First line `✗ <one sentence>`; following lines indented two spaces.
- "Why" carries evidence (path, version, command exit code).
- "Can andx fix it" is always an explicit yes/no plus a short description of the fix.
- "Next step" gives a **copy-pasteable command**.
- Success output prints one `✓ done ...` line to stdout; progress and warnings to stderr.

## 5. Exit Codes

| Code | Meaning | Typical scenario |
|---|---|---|
| 0 | Success | all good |
| 1 | User-fixable environment/config error | missing SDK, version mismatch, no device |
| 2 | Needs andx upgrade/fix | internal error, triggered bug |
| 3 | Build failure (Gradle returned non-zero) | compile error, dependency resolution failure |
| 4 | Network failure (retries & mirrors exhausted) | offline without cache, dead proxy |
| 130 | Interrupted (SIGINT) | Ctrl-C |

Scripts can distinguish categories by exit code; `--json` output (Phase 2) provides structured errors.

## 6. Output Spec

- **stdout**: machine-readable results (APK path, versions, lists). No progress bars or animation.
- **stderr**: progress, warnings, errors, streamed subprocess output.
- Progress format: `[1/4] Checking JDK...` → `[2/4] Downloading Gradle 9.7.1 (128 MB)...`; percentages for long downloads.
- Color: TTY only and not `--color never`; green success, yellow warnings, red errors.
- Subprocess output: by default only the stderr tail on failure (last N lines + full log path `~/.andx/state/last-error.log`); `--verbose` streams everything.

## 7. Interaction Policy

- **Zero interaction by default**: all automatic installs/accepts run by default (`andx build` auto-downloads the SDK on first run).
- Only these cases prompt (all bypassable with `--yes`):
  - disk space confirmation (before the first large download)
  - overwriting existing files (`init --sync` scenarios)
  - first-time acceptance of the Android SDK license (one interactive confirmation; afterwards andx handles installations by pre-writing hash files, see security.md §7)
- Help text: 2-3 lines + an example per subcommand; no underlying-tool knowledge dump.

## 8. Copy Language

- User-facing copy follows the **terminal locale**: `LANG=zh*` → Chinese, otherwise English (Phase 1 implements English + Chinese tables; locale detection stays simple).
- Code comments and docs: bilingual (repo convention).

## 9. Future Evolution (non-blocking for MVP)

- `andx add <dependency>` (Phase 3; writes version catalog + app/build.gradle.kts)
- `andx run --variant`
- `andx --json` structured output
