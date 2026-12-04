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
├── init [name]        Create a new project; `init .` imports an existing Android project
│   └── --sync         Regenerate Gradle files from andx.toml (managed projects only)
├── build              Build the debug APK
│   └── --release      Build release
├── run                Build + install + launch (default: debug)
│   └── --device <serial>  Select a device (required with multiple devices)
├── doctor             Environment & project health check
├── info               Print andx version, cache directory, config sources
├── sdk
│   ├── list           List installed/available SDK components
│   ├── install <api>  Install platform, build-tools, platform-tools (build-tools is AGP's default revision, not `<api>.0.0`)
│   ├── uninstall <pkg> Remove an installed platform / build-tools / system image (andx-managed SDKs only; asks first)
│   ├── update         Update installed components
│   └── doctor         SDK integrity check (licenses, key components)
├── cache
│   └── clean          Delete downloads/, cache/, tmp/ contents and the legacy gradle/; keep toolchains/ and state/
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
| `init hello` | Creates `hello/` in the current dir: template + `andx.toml` + `gradle wrapper`, and places the verified Gradle distribution in the wrapper's home (so `./gradlew` does not download it); if the target exists and is non-empty → error (unless `--force`, Phase 2) |
| `build` | `assembleDebug`; auto-ensures JDK/SDK/Gradle and records the SDK path as `sdk.dir` in `local.properties` so `./gradlew` finds it without andx; prints the APK output path to stdout (located at the conventional path `app/build/outputs/apk/debug/app-debug.apk`; Gradle output is not parsed); `--release` requires the `[signing]` section in andx.toml (see project-format.md §2) and errors when unconfigured instead of silently degrading; the artifact must pass build-tools' `apksigner verify`, otherwise the build fails |
| `run` | Builds, then locates the APK at the same conventional path; exactly one device → `adb install -r` + launcher Activity resolved via `aapt dump badging` + `am start`; multiple devices → list them, hint `--device <serial>`, exit code 1; no device → interactively offer to create/start an emulator (`--yes` auto-creates a default AVD), and where emulators are unavailable (no KVM) print device options and exit code 1 |
| `doctor` | Reports each item from the toolchain.md §7 checklist; missing items get fix commands; final overall PASS/FAIL summary |
| `info` | Version, `ANDX_HOME` (or default `~/.andx`) location, effective config sources (project/global/default), key paths, and the effective Gradle home with its source (environment/config/default) |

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

Scripts can distinguish categories by exit code; `--json` (§10) provides structured results and errors.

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


## 10. `--json` Output (delivered 2026-12-04)

Under `--json`, stdout carries **one** JSON document; progress, warnings and the human error block stay on stderr.

```json
{"schema":1,"command":"build","ok":true,"data":{"apk":"/…/app-debug.apk","release":false}}
{"schema":1,"command":"sdk","ok":false,"error":{"kind":"environment","summary":"no Android SDK found","why":"…","fixable":true,"fix":"installs the SDK command-line tools automatically","hint":"andx build","exit_code":1}}
```

Rules:

- `schema` versions the layout; only breaking changes bump it, additive fields do not.
- `command` is the **top-level** command (`sdk`, not `sdk list`).
- Success carries `data`, failure carries `error`; exit codes are identical to human mode, so a script may rely on either.
- `data` may also appear on failure (`doctor` includes its checks), so parsers must treat it as optional.
- Subprocess output (the Gradle task log) is forwarded to stderr under `--json` and can never pollute stdout: `andx --json build` was measured to produce exactly one parseable line.

Payloads:

| Command | `data` |
|---|---|
| `info` | `version`, `andx_home`, `toolchains`, `cache`, `state`, `gradle_home`, `gradle_home_source` (`GRADLE_USER_HOME` / `[gradle] user_home` / `default`), `proxy` (nullable: `url`, `scheme`, `origin` as `environment`/`config`, `no_proxy`, `ca_cert`), `project` (nullable) |
| `doctor` | `passed`, `problems`, `checks[]{name,status,detail}` (`status` is `ok`/`warn`/`info`), `compatibility`: `verified` plus `source` (`builtin`/`cache`/`network`), `snapshot`, `stale`, `unknown[]`; a rejected combination carries only `verified: false` and `violation` (either source can reject, and the human "why" line names it), `proxy` (same shape as `info`, null when direct) |
| `build` | `apk`, `release` |
| `jdk list` | `jdks[]{major,version,source,home}` |
| `sdk list` | `sdks[]{label,root,platforms,build_tools,platform_tools,emulator,system_images,cli}` |
| `emulator list` | `avds[]{name,target}` |
| everything else | `{}` — no payload defined yet, structured **errors** still apply |

Every `doctor` row is recorded as data before it is printed, so the text and the JSON cannot disagree.
