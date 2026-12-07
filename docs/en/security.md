# andx Security Design

> Status: Phase 0 review approved (2026-12-02)
> Related docs: [networking.md](networking.md), [cache.md](cache.md)

## 1. Threat Model

| Threat | Attack path | Mitigation |
|---|---|---|
| Tampered downloads | MITM / malicious mirror / DNS hijack | HTTPS + checksums from independent sources |
| Corrupted installation | interrupted download, disk errors | archive verification + post-extract validation |
| Overwritten/partial install | crash, concurrency | atomic install protocol (cache.md §5) |
| Zip-slip path traversal | malicious zip archive | reject `..` and absolute paths during extraction |
| Supply-chain poisoning | replaced crate or download source | minimal dependencies, pinned sources, checksums |
| Tampered/corrupt compatibility metadata | wrongly rejects/accepts versions or redirects downloads | data-only schema, immutable known built-in rows, no download URLs/commands, size/field validation, atomic cache, built-in fallback |

## 2. Transport Security

- All toolchain downloads require **HTTPS**; `http://` is always rejected (except tests with explicit `insecure` config).
- TLS via rustls + webpki-roots (bundled Mozilla roots + system roots), independent of distro cert management.
- Custom CA for enterprises: global config `[proxy] ca_cert`.

## 3. Checksum Policy

| Artifact | checksum | Independence from download source |
|---|---|---|
| JDK (Adoptium) | sha256 from `v3/assets` JSON | same host, but JSON and binary endpoints are separate (API layer) |
| Gradle | sha256 sidecar | distributed with the zip, standard practice |
| cmdline-tools | checksum from repository2-3.xml | same repository but separate from the zip file itself |
| SDK components | sdkmanager's own | trust official sdkmanager behavior |

- Mandatory verification: missing checksum → **refuse to install** and raise `NetworkError` (better not install than install wrong).
- Verification failure: delete `.part`, retry once per networking.md, then error.

## 4. Archive Extraction Safety

- Supported archives: `.zip` (SDK/JDK/Gradle official artifacts are zip; JDK also offers `.tar.gz` as an alternative).
- **The format is decided by content, never by file name**: verified archives are stored as `cache/dlcache/<hash>` with no extension. Dispatching on the suffix broke every JDK install that had to download one, before extraction even started (`unsupported archive format: fa348fb24ac7b275`); the leading magic bytes (`PK\x03\x04`, `1f 8b`) now decide, and an unknown format reports the bytes it actually saw.
- Extraction (`zip` crate) checks every entry:
  - normalized path must not contain a leading `..` or be absolute;
  - total-size cap (zip-bomb protection; per-component thresholds, e.g. 2× expected size).
- **Handling of links** (corrected 2026-12-04): every symlink and hard link used to be refused outright, which contradicted this section's own rule ("reject symlinks pointing outside the extraction dir") and made official JDK tarballs uninstallable — Temurin contains links such as `legal/<module>/ADDITIONAL_LICENSE_INFO -> ../../LICENSE`. The rules now are:
  - the target must be relative and, resolved component by component, stay inside the extraction directory (`..` is allowed as long as it does not escape);
  - every link is created only **after all regular entries are extracted**, so an archive cannot use a directory link it created to write later entries through — which is why a textual check plus deferred creation is sufficient here;
  - absolute targets, escaping `..`, and links inside zip archives (Windows needs extra privileges to create symlinks) are still refused.
- Extract into a fresh directory under `$ANDX_HOME/tmp/`; never overwrite existing content.

## 5. Atomic Install Protocol

Strictly follow the six steps of cache.md §5:

```text
download(.part) → verify → promote(cache/dlcache) → extract(tmp/) → validate → rename(target)
```

- `validate` varies by component:
  - JDK: `bin/java -version` runs and reports the expected major version
  - Gradle: `bin/gradle --version` runs
  - cmdline-tools: `cmdline-tools/latest/bin/sdkmanager` exists and is executable
- `fsync` before rename (flush to disk, then switch the directory), preventing inconsistent trees after power loss.

## 5.1 Verifying build artifacts

- Before reporting success, `andx build --release` runs build-tools' `apksigner verify` on the artifact. The filename is not evidence: an unsigned file called `app-release.apk` is rejected.
- An `*-unsigned.apk` written by the current build fails immediately, so a signed APK from an earlier build cannot mask an unsigned one.
- The verifier comes from the installed build-tools (the revision AGP uses), so nothing is downloaded and no extra component is required.

## 6. Permissions & File Attributes

- Explicitly set executable bits after extraction (`bin/java`, `bin/gradle`, `sdkmanager`, `adb`, etc.); zips often lose exec bits.
- Toolchain dirs: `755`; license and state dirs: `700`.
- Installation respects the current umask; never loosens it.

## 7. SDK License Handling

- **One interactive confirmation before the first SDK install**: the user is told that andx is about to accept the Android SDK License on their behalf (with a link to the official terms); after confirmation, andx writes `$SDK_ROOT/licenses/android-sdk-license` etc. (contents are acceptance hashes) to skip `sdkmanager --licenses` interaction thereafter; `--yes` skips the confirmation, and a non-TTY environment without `--yes` gets an explanatory error.
- Acceptance hashes are **verified against real `sdkmanager --licenses` output**, then hardcoded and recorded in the appendix; changes ship with releases.
- `state/licenses-accepted.json` records acceptance time and version for `andx sdk doctor` checks and revocation (`andx sdk licenses reset`, Phase 2).

## 8. Supply-Chain Minimalism

- Dependencies stay within the candidate list in AGENTS.md; additions require justification.
- Download sources are pinned to official ones: Adoptium, services.gradle.org, dl.google.com; mirrors only replace hosts, checksum rules unchanged.
- andx's own releases: from Phase 1, static musl binaries ship on GitHub Releases with an install.sh that enforces sha256 verification (checksums published separately from binaries); GPG/cosign signing is added by the Phase 3 release pipeline.
- Online compatibility metadata (Strategy A, delivered 2026-12-04) may declare only version constraints, verification dates, and audit sources — never download locations, commands, or template defaults. It therefore cannot redirect toolchain downloads or change `andx init` output. Clients cap document size, strictly validate schema/versions/field ranges, and atomically replace the cache only after validation. Fetch or parse failures fall back to the old cache and built-in baseline. Online data cannot override known built-in rows, so remote content cannot silently change existing decisions made by a released binary.

## 9. Logging & Privacy

- `state/last-error.log` records failure diagnostics; by default **no** query params of request URLs or proxy credentials are logged.
- A proxy password never reaches a **command line** either: when the proxy is injected into Gradle, `proxyUser`/`proxyPassword` travel through `GRADLE_OPTS` (environment), so they do not appear in `ps` or in the `command:` line shown to others; `andx info`/`doctor` redact credentials and print `scheme://host:port` only (the Java mapping keeps the credential in its `secret` half, out of argv).
- Proxy URLs containing passwords are redacted before logging.
- No telemetry.

## 10. Appendix: SDK License Acceptance Hashes (to be verified at implementation)

```text
android-sdk-license:
  8933bad161af4178b1185d1a37fbf41ea5269c55
  d56f5187479451eabf01fb78af6dfcb131a6481e
  24333f8a63b6825ea9c5514f83c2829b004d1fee

android-sdk-preview-license:
  84831b9409646a918e30573bab4c9c91346d8abd
  504667f4c0de7af1a06de9f4b1727b84351f2910
```

> The above are known public hashes; Phase 1 implementation re-verifies them against a real local `sdkmanager --licenses` run.
