//! End-to-end CLI tests.
//!
//! Every test runs the real binary in a hermetic environment: `ANDX_HOME` points
//! at a temp directory and `ANDROID_HOME`/`JAVA_HOME` are cleared, so results do
//! not depend on what the developer machine happens to have installed.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A hermetic sandbox: temp root, its own `ANDX_HOME`, no inherited toolchain env.
struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("tempdir"),
        }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("andx-home")
    }

    fn work(&self) -> PathBuf {
        let path = self.dir.path().join("work");
        std::fs::create_dir_all(&path).expect("workdir");
        path
    }

    fn run(&self, cwd: &Path, args: &[&str]) -> Output {
        self.run_with_env(cwd, args, &[])
    }

    fn run_with_env(&self, cwd: &Path, args: &[&str], extra: &[(&str, &str)]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_andx"));
        command
            .args(args)
            .current_dir(cwd)
            .env("ANDX_HOME", self.home())
            // Isolate the home directory too: SDK/JDK auto-discovery looks at
            // ~/Android/Sdk and ~/.gradle, which would make tests machine-dependent.
            .env("HOME", self.dir.path())
            .env("XDG_CONFIG_HOME", self.dir.path().join("config"))
            .env("XDG_CACHE_HOME", self.dir.path().join("cache"))
            .env_remove("ANDROID_HOME")
            .env_remove("ANDROID_SDK_ROOT")
            .env_remove("JAVA_HOME")
            // Gradle now shares the user home; an exported override would
            // leak the developer machine's cache into every test.
            .env_remove("GRADLE_USER_HOME")
            // A proxy exported by the developer would change what `info` and
            // `doctor` report, so clear it; a test sets its own when needed.
            .env_remove("HTTP_PROXY")
            .env_remove("http_proxy")
            .env_remove("HTTPS_PROXY")
            .env_remove("https_proxy")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .env("LANG", "en_US.UTF-8")
            .env("NO_COLOR", "1");

        for (key, value) in extra {
            command.env(key, value);
        }

        command.output().expect("run andx")
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

#[test]
fn help_lists_the_documented_commands() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(sandbox.root(), &["--help"]);

    assert_eq!(code(&output), 0);
    let text = stdout(&output);
    for command in [
        "init", "build", "run", "doctor", "info", "sdk", "jdk", "emulator", "cache",
    ] {
        assert!(
            text.contains(command),
            "missing `{command}` in help:\n{text}"
        );
    }
}

#[test]
fn version_is_printed() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(sandbox.root(), &["--version"]);

    assert_eq!(code(&output), 0);
    assert!(stdout(&output).contains(env!("CARGO_PKG_VERSION")));
}

#[test]
fn build_outside_a_project_exits_with_code_1() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&sandbox.work(), &["build"]);

    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));
    let text = stderr(&output);
    assert!(
        text.contains("andx.toml"),
        "stderr should mention andx.toml:\n{text}"
    );
    assert!(
        text.contains("andx init"),
        "stderr should suggest init:\n{text}"
    );
}

/// A minimal existing Android project, as `andx init .` would meet it.
fn existing_project(root: &Path) {
    let write = |relative: &str, contents: &str| {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, contents).expect("write");
    };

    write(
        "settings.gradle.kts",
        "rootProject.name = \"existing-app\"\ninclude(\":app\")\n",
    );
    write(
        "gradle/libs.versions.toml",
        "[versions]\nagp = \"9.5.3\"\n\n[plugins]\nandroid-application = { id = \"com.android.application\", version.ref = \"agp\" }\n",
    );
    write(
        "gradle/wrapper/gradle-wrapper.properties",
        "distributionUrl=https\\://services.gradle.org/distributions/gradle-9.9.3-bin.zip\n",
    );
    write(
        "app/build.gradle.kts",
        "plugins {\n    alias(libs.plugins.android.application)\n}\n\n\
         android {\n    namespace = \"com.example.existing\"\n    compileSdk = 36\n\n\
         \x20   defaultConfig {\n        applicationId = \"com.example.existing\"\n        minSdk = 24\n    }\n}\n",
    );
    write("app/src/main/AndroidManifest.xml", "<manifest />\n");
}

/// Every file under `root`, with its bytes, for "nothing else changed" checks.
fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("read");
                files.push((path, bytes));
            }
        }
    }
    files.sort();
    files
}

#[test]
fn cache_clean_reclaims_downloads_but_keeps_the_toolchain() {
    let sandbox = Sandbox::new();
    let home = sandbox.home();

    let write = |relative: &str, bytes: &[u8]| {
        let path = home.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, bytes).expect("write");
    };
    write("downloads/pending.part", &[0u8; 2048]);
    write("cache/dlcache/archive.zip", &[0u8; 4096]);
    write("toolchains/jdk/21/bin/java", b"jdk");
    write("state/licenses-accepted.json", b"{}");

    let output = sandbox.run(sandbox.root(), &["cache", "clean"]);
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));

    assert!(!home.join("downloads/pending.part").exists());
    assert!(!home.join("cache/dlcache/archive.zip").exists());
    assert!(
        home.join("toolchains/jdk/21/bin/java").is_file(),
        "toolchains must survive `cache clean`"
    );
    assert!(
        home.join("state/licenses-accepted.json").is_file(),
        "user state must survive `cache clean`"
    );
    let text = stdout(&output);
    assert!(
        text.contains("6.0 KB"),
        "should report the space freed:\n{text}"
    );
}

#[test]
fn cache_clean_on_an_empty_cache_says_so() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(sandbox.root(), &["cache", "clean"]);

    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("nothing to clean"));
}

#[test]
fn sdk_uninstall_requires_confirmation_and_only_touches_andx_sdks() {
    let sandbox = Sandbox::new();
    let home = sandbox.home();
    let platform = home.join("toolchains/android-sdk/platforms/android-36");
    std::fs::create_dir_all(&platform).expect("mkdir");
    std::fs::write(platform.join("android.jar"), b"jar").expect("write");

    // Without --yes nothing is deleted.
    let output = sandbox.run(sandbox.root(), &["sdk", "uninstall", "36"]);
    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));
    assert!(platform.is_dir(), "must not delete without confirmation");
    assert!(
        stderr(&output).contains("--yes"),
        "should show how to confirm:\n{}",
        stderr(&output)
    );

    let output = sandbox.run(sandbox.root(), &["sdk", "uninstall", "36", "--yes"]);
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    assert!(!platform.exists(), "the platform should be gone");
    assert!(
        home.join("toolchains/android-sdk").is_dir(),
        "the SDK root itself must stay"
    );
}

#[test]
fn sdk_uninstall_rejects_a_package_it_does_not_own() {
    let sandbox = Sandbox::new();
    let home = sandbox.home();
    // platform-tools is shared by every build; andx refuses to remove it.
    std::fs::create_dir_all(home.join("toolchains/android-sdk/platform-tools")).expect("mkdir");

    let output = sandbox.run(
        sandbox.root(),
        &["sdk", "uninstall", "platform-tools", "--yes"],
    );
    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));
    assert!(
        stderr(&output).contains("cannot be removed"),
        "got:\n{}",
        stderr(&output)
    );
}

#[test]
fn sdk_uninstall_reports_a_package_that_is_not_installed() {
    let sandbox = Sandbox::new();
    std::fs::create_dir_all(sandbox.home().join("toolchains/android-sdk")).expect("mkdir");

    let output = sandbox.run(
        sandbox.root(),
        &["sdk", "uninstall", "build-tools;33.0.0", "--yes"],
    );
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("not installed"));
}

#[test]
fn init_dot_imports_an_existing_project_without_touching_it() {
    let sandbox = Sandbox::new();
    let project = sandbox.work().join("existing");
    std::fs::create_dir_all(&project).expect("mkdir");
    existing_project(&project);

    let before = snapshot(&project);
    let output = sandbox.run(&project, &["init", "."]);
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));

    // Exactly one file is added; every pre-existing file is byte-identical.
    let after = snapshot(&project);
    let added: Vec<&PathBuf> = after
        .iter()
        .map(|(path, _)| path)
        .filter(|path| !before.iter().any(|(seen, _)| seen == *path))
        .collect();
    assert_eq!(added.len(), 1, "added: {added:?}");
    assert!(added[0].ends_with("andx.toml"));
    for (path, bytes) in &before {
        let now = after
            .iter()
            .find(|(seen, _)| seen == path)
            .unwrap_or_else(|| panic!("{} disappeared", path.display()));
        assert_eq!(&now.1, bytes, "{} was modified", path.display());
    }

    let manifest = std::fs::read_to_string(project.join("andx.toml")).expect("read");
    assert!(manifest.contains("mode = \"imported\""), "{manifest}");
    assert!(
        manifest.contains("application_module = \"app\""),
        "{manifest}"
    );

    let text = stdout(&output);
    assert!(text.contains("compileSdk 36"), "got:\n{text}");
    assert!(text.contains("AGP 9.5.3"), "got:\n{text}");
}

#[test]
fn init_dot_twice_is_refused() {
    let sandbox = Sandbox::new();
    let project = sandbox.work().join("existing");
    std::fs::create_dir_all(&project).expect("mkdir");
    existing_project(&project);

    sandbox.run(&project, &["init", "."]);
    let output = sandbox.run(&project, &["init", "."]);

    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));
    assert!(stderr(&output).contains("already exists"));
}

#[test]
fn init_dot_outside_a_gradle_project_says_so() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&sandbox.work(), &["init", "."]);

    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));
    let text = stderr(&output);
    assert!(
        text.contains("not an Android Gradle project"),
        "got:\n{text}"
    );
    assert!(text.contains("andx init <name>"), "got:\n{text}");
}

#[test]
fn an_imported_project_is_never_reported_as_drifted() {
    let sandbox = Sandbox::new();
    let project = sandbox.work().join("existing");
    std::fs::create_dir_all(&project).expect("mkdir");
    existing_project(&project);
    sandbox.run(&project, &["init", "."]);

    // No managed markers exist in an imported project, so drift detection must
    // stay out of the way; `--offline` stops the build before it downloads a
    // toolchain, which keeps the assertion about drift the only thing under test.
    let output = sandbox.run(&project, &["build", "--offline"]);
    let text = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        !text.contains("out of date"),
        "imported projects have no managed regions:\n{text}"
    );
    assert!(
        !text.contains("managed-begin"),
        "no marker advice expected:\n{text}"
    );
}

#[test]
fn init_creates_a_complete_project_without_network() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();

    let output = sandbox.run(&work, &["init", "hello", "--no-install"]);
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));

    let project = work.join("hello");
    for relative in [
        "andx.toml",
        "settings.gradle.kts",
        "build.gradle.kts",
        "gradle.properties",
        "gradle/libs.versions.toml",
        "app/build.gradle.kts",
        "app/src/main/AndroidManifest.xml",
        "app/src/main/kotlin/com/example/hello/MainActivity.kt",
    ] {
        assert!(
            project.join(relative).is_file(),
            "missing {relative} in the generated project"
        );
    }

    let manifest = std::fs::read_to_string(project.join("andx.toml")).expect("manifest");
    assert!(manifest.contains("name = \"hello\""));
}

#[test]
fn generated_manifest_is_accepted_by_info() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    sandbox.run(&work, &["init", "hello", "--no-install"]);

    let output = sandbox.run(&work.join("hello"), &["info"]);
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));

    let text = stdout(&output);
    assert!(text.contains("com.example.hello"), "got:\n{text}");
    assert!(text.contains("37.2"), "compileSdk should be 37.2:\n{text}");
}

#[test]
fn init_rejects_illegal_names_with_a_suggestion() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&sandbox.work(), &["init", "2fa", "--no-install"]);

    assert_eq!(code(&output), 1);
    let text = stderr(&output);
    assert!(text.contains("cannot be used"), "got:\n{text}");
    assert!(
        text.contains("app_2fa"),
        "should suggest a valid name:\n{text}"
    );
}

#[test]
fn init_twice_reports_a_project_error_instead_of_overwriting() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();

    let first = sandbox.run(&work, &["init", "hello", "--no-install"]);
    assert_eq!(code(&first), 0);

    let second = sandbox.run(&work, &["init", "hello", "--no-install"]);
    assert_eq!(code(&second), 1);
    assert!(stderr(&second).contains("already exists"));
}

#[test]
fn sync_reports_an_up_to_date_project() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    sandbox.run(&work, &["init", "hello", "--no-install"]);

    let output = sandbox.run(&work.join("hello"), &["init", "--sync"]);
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("up to date"));
}

#[test]
fn json_output_is_one_parseable_document() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&sandbox.work(), &["--json", "info"]);
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));

    let text = stdout(&output);
    assert_eq!(
        text.lines().count(),
        1,
        "stdout must carry exactly one document:\n{text}"
    );

    let doc: serde_json::Value = serde_json::from_str(&text).expect("stdout must be valid JSON");
    assert_eq!(doc["schema"], serde_json::json!(1));
    assert_eq!(doc["command"], serde_json::json!("info"));
    assert_eq!(doc["ok"], serde_json::json!(true));
    assert!(
        doc["data"]["gradle_home"].is_string(),
        "info should report the Gradle home: {doc}"
    );
}

#[test]
fn json_doctor_reports_every_check_even_when_it_fails() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&sandbox.work(), &["--json", "doctor", "--no-install"]);

    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));
    let doc: serde_json::Value =
        serde_json::from_str(&stdout(&output)).expect("stdout must be valid JSON");

    assert_eq!(doc["ok"], serde_json::json!(false));
    assert_eq!(doc["error"]["kind"], serde_json::json!("environment"));
    assert_eq!(doc["error"]["exit_code"], serde_json::json!(1));
    assert_eq!(doc["data"]["passed"], serde_json::json!(false));
    assert!(
        !doc["data"]["problems"]
            .as_array()
            .expect("problems")
            .is_empty(),
        "a failing report must name its problems: {doc}"
    );

    let checks = doc["data"]["checks"].as_array().expect("checks");
    assert!(
        checks.iter().any(|c| c["name"] == "Android SDK"),
        "the failing row must appear as data: {doc}"
    );
}

#[test]
fn json_suppresses_the_human_lines_on_stdout() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&sandbox.work(), &["--json", "cache", "clean"]);

    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert_eq!(text.lines().count(), 1, "got:\n{text}");
    let doc: serde_json::Value = serde_json::from_str(&text).expect("stdout must be valid JSON");
    assert_eq!(doc["command"], serde_json::json!("cache"));
}

#[test]
fn json_failures_describe_the_error_instead_of_printing_text() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&sandbox.work(), &["--json", "sdk", "list"]);

    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));
    let doc: serde_json::Value =
        serde_json::from_str(&stdout(&output)).expect("stdout must be valid JSON");
    assert_eq!(doc["ok"], serde_json::json!(false));
    assert_eq!(doc["command"], serde_json::json!("sdk"));
    assert_eq!(doc["error"]["kind"], serde_json::json!("environment"));
    assert!(
        !doc["error"]["summary"].as_str().unwrap_or("").is_empty(),
        "the error needs a summary: {doc}"
    );
}

#[test]
fn info_names_the_gradle_home_shared_with_the_wrapper() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&sandbox.work(), &["info"]);

    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    let text = stdout(&output);
    let expected = format!("{}/.gradle", sandbox.root().display());
    assert!(
        text.contains(&expected),
        "info should report the wrapper's Gradle home ({expected}):\n{text}"
    );
    assert!(
        text.contains("(default)"),
        "info should name the rule behind that path:\n{text}"
    );
}

#[test]
fn doctor_without_a_toolchain_fails_with_actionable_output() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&sandbox.work(), &["doctor", "--no-install"]);

    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));

    let combined = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        combined.contains("Android SDK") || combined.contains("JDK"),
        "doctor should explain what is missing:\n{combined}"
    );
}

#[test]
fn doctor_names_the_platform_the_project_needs() {
    let sandbox = Sandbox::new();
    // A hermetic SDK that has 37.2 but not the 37.0 a `compileSdk = 37`
    // project asks for: the row must name the missing one.
    let sdk = sandbox.root().join("sdk");
    for dir in [
        "platforms/android-37.2",
        "build-tools/36.0.0",
        "platform-tools",
        "cmdline-tools/latest/bin",
        "licenses",
    ] {
        std::fs::create_dir_all(sdk.join(dir)).expect("mkdir");
    }
    std::fs::write(sdk.join("platform-tools").join("adb"), b"adb").expect("adb");
    for name in ["android-sdk-license", "android-sdk-preview-license"] {
        std::fs::write(sdk.join("licenses").join(name), b"accepted\n").expect("license");
    }
    let cli = sdk
        .join("cmdline-tools")
        .join("latest")
        .join("bin")
        .join("android");
    std::fs::write(&cli, "#!/bin/sh\nexit 0\n").expect("cli");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    let work = sandbox.work();
    std::fs::write(
        work.join("andx.toml"),
        "[project]\nname = \"probe\"\n\n[android]\ncompile_sdk = 37\n",
    )
    .expect("manifest");

    let output = sandbox.run_with_env(
        &work,
        &["doctor", "--offline", "--no-install"],
        &[("ANDROID_HOME", sdk.to_str().expect("utf8"))],
    );
    // Warnings go to stderr, so read both streams (as `andx doctor` prints them
    // interleaved on a terminal).
    let text = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        text.contains("missing android-37.0 (installed: android-37.2)"),
        "{text}"
    );
    assert!(text.contains("missing Android platform 37.0"), "{text}");
}

#[test]
fn doctor_verifies_the_default_toolchain_from_the_builtin_matrix() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    std::fs::write(work.join("andx.toml"), "[project]\nname = \"probe\"\n").expect("manifest");

    let output = sandbox.run(&work, &["--json", "doctor", "--offline", "--no-install"]);
    let doc: serde_json::Value =
        serde_json::from_str(&stdout(&output)).expect("stdout must be valid JSON");
    let compat = &doc["data"]["compatibility"];

    // Known versions are judged from the tables in the binary: no network, and
    // nothing left unverified.
    assert_eq!(compat["source"], serde_json::json!("builtin"));
    assert_eq!(compat["verified"], serde_json::json!(true));
    assert_eq!(compat["unknown"], serde_json::json!([]));
}

#[test]
fn known_versions_make_no_metadata_request_even_when_online() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    std::fs::write(work.join("andx.toml"), "[project]\nname = \"probe\"\n").expect("manifest");

    // Not `--offline`: the only thing standing between this run and the network
    // is the built-in table already knowing every version.
    let output = sandbox.run_with_env(
        &work,
        &["--json", "doctor", "--no-install"],
        &[("HTTPS_PROXY", "http://127.0.0.1:1")],
    );
    let doc: serde_json::Value =
        serde_json::from_str(&stdout(&output)).expect("stdout must be valid JSON");
    assert_eq!(
        doc["data"]["compatibility"]["source"],
        serde_json::json!("builtin")
    );

    let metadata = sandbox.home().join("cache").join("metadata");
    let left = std::fs::read_dir(&metadata)
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(left, 0, "a known combination must leave no fetch trace");
}

/// Writes a minimal *imported* project: Gradle files plus the manifest.
///
/// The Gradle files declare AGP 9.6.0 and compileSdk 36, both different from the
/// defaults, so a check that used the defaults would be visibly wrong.
fn write_imported_project(root: &Path) {
    let write = |relative: &str, contents: &str| {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, contents).expect("write");
    };

    write(
        "andx.toml",
        "andx_version = \"0.0.0\"\n\n[project]\nname = \"existing_app\"\nmode = \"imported\"\napplication_module = \"app\"\n",
    );
    write(
        "settings.gradle.kts",
        "rootProject.name = \"existing-app\"\ninclude(\":app\")\n",
    );
    write(
        "gradle/libs.versions.toml",
        "[versions]\nagp = \"9.6.0\"\n\n[plugins]\nandroid-application = { id = \"com.android.application\", version.ref = \"agp\" }\n",
    );
    write(
        "gradle/wrapper/gradle-wrapper.properties",
        "distributionUrl=https\\://services.gradle.org/distributions/gradle-9.9.3-bin.zip\n",
    );
    write(
        "app/build.gradle.kts",
        "plugins {\n    alias(libs.plugins.android.application)\n}\n\n\
         android {\n    namespace = \"com.example.existing\"\n    compileSdk = 36\n\n\
         \x20   defaultConfig {\n        applicationId = \"com.example.existing\"\n        minSdk = 24\n    }\n}\n",
    );
}

#[test]
fn doctor_reads_the_real_versions_of_an_imported_project() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    write_imported_project(&work);

    let output = sandbox.run(&work, &["--json", "doctor", "--offline", "--no-install"]);
    let doc: serde_json::Value =
        serde_json::from_str(&stdout(&output)).expect("stdout must be valid JSON");

    // The manifest records no versions; these come from the Gradle files.
    assert_eq!(
        doc["data"]["compatibility"]["unknown"],
        serde_json::json!(["AGP 9.6.0"]),
        "doctor must judge the versions the project actually builds with: {doc}"
    );

    let checks = doc["data"]["checks"].as_array().expect("checks");
    let compile_sdk = checks
        .iter()
        .find(|check| check["name"] == "compileSdk")
        .expect("compileSdk row");
    assert_eq!(compile_sdk["detail"], serde_json::json!("36"));
}

#[test]
fn doctor_reports_a_version_this_release_cannot_judge() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    std::fs::write(
        work.join("andx.toml"),
        "[project]\nname = \"probe\"\n\n[agp]\nversion = \"9.6.0\"\n",
    )
    .expect("manifest");

    let output = sandbox.run(&work, &["--json", "doctor", "--offline", "--no-install"]);
    let doc: serde_json::Value =
        serde_json::from_str(&stdout(&output)).expect("stdout must be valid JSON");
    let compat = &doc["data"]["compatibility"];

    assert_eq!(compat["verified"], serde_json::json!(false));
    assert_eq!(compat["unknown"], serde_json::json!(["AGP 9.6.0"]));
    assert!(
        stderr(&output).contains("not pre-validated: AGP 9.6.0"),
        "the terminal must say what could not be checked:\n{}",
        stderr(&output)
    );
    // Unknown is not a failure: the official tools are the authority.
    assert!(
        !doc["data"]["problems"]
            .as_array()
            .expect("problems")
            .contains(&serde_json::json!("compatibility")),
        "an unknown version must not be a problem: {doc}"
    );
}

#[test]
fn doctor_reports_an_unusable_manifest_instead_of_ignoring_it() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    // Gradle 8.0 cannot satisfy AGP 9.5.3, so the manifest itself is rejected.
    std::fs::write(
        work.join("andx.toml"),
        "[project]\nname = \"probe\"\n\n[gradle]\nversion = \"8.0\"\n",
    )
    .expect("manifest");

    let output = sandbox.run(&work, &["doctor", "--offline", "--no-install"]);

    assert_eq!(code(&output), 1);
    let text = stderr(&output);
    assert!(
        text.contains("requires Gradle"),
        "doctor must surface the manifest error:\n{text}"
    );
}

#[test]
fn sdk_list_without_an_sdk_reports_an_actionable_error() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&sandbox.work(), &["sdk", "list"]);

    assert_eq!(code(&output), 1);
    let text = stderr(&output);
    assert!(text.contains("no Android SDK found"), "got:\n{text}");
    assert!(
        text.contains("Next step"),
        "errors must be actionable:\n{text}"
    );
}

#[test]
fn jdk_list_reports_whether_any_jdk_is_present() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(sandbox.root(), &["jdk", "list"]);

    // Either a list or a friendly hint; both are a successful command.
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.contains("JDK") || text.contains("no JDK"),
        "got:\n{text}"
    );
}

#[test]
fn offline_build_fails_fast_without_touching_the_network() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    sandbox.run(&work, &["init", "hello", "--no-install"]);

    let output = sandbox.run(&work.join("hello"), &["build", "--offline"]);
    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));

    let text = stderr(&output);
    assert!(
        text.contains("offline") || text.contains("not cached") || text.contains("JDK"),
        "offline failures must mention the missing piece:\n{text}"
    );
}

#[test]
fn jdk_uninstall_requires_confirmation() {
    let sandbox = Sandbox::new();
    // Create a fake managed JDK so the command gets past the existence check.
    let managed = sandbox.home().join("toolchains/jdk/21/bin");
    std::fs::create_dir_all(&managed).expect("fake jdk");

    let output = sandbox.run(sandbox.root(), &["jdk", "uninstall", "21"]);
    assert_eq!(code(&output), 1);
    let text = stderr(&output);
    assert!(text.contains("without confirmation"), "got:\n{text}");
    assert!(text.contains("--yes"), "must show how to proceed:\n{text}");

    let confirmed = sandbox.run(sandbox.root(), &["jdk", "uninstall", "21", "--yes"]);
    assert_eq!(code(&confirmed), 0, "stderr: {}", stderr(&confirmed));
    assert!(!sandbox.home().join("toolchains/jdk/21").exists());
}

#[test]
fn malformed_manifest_is_reported_as_a_config_error() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    std::fs::write(work.join("andx.toml"), "[project\nname =").expect("write");

    let output = sandbox.run(&work, &["build"]);
    assert_eq!(code(&output), 1);
    let text = stderr(&output);
    assert!(text.contains("not a valid andx manifest"), "got:\n{text}");
}

#[test]
fn build_refuses_a_stale_managed_region() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    sandbox.run(&work, &["init", "hello", "--no-install"]);
    let project = work.join("hello");

    // Adding [signing] after init leaves app/build.gradle.kts stale; building
    // through it would silently produce an unsigned release APK.
    let manifest = project.join("andx.toml");
    let text = std::fs::read_to_string(&manifest).expect("read");
    std::fs::write(
        &manifest,
        format!(
            "{text}\n[signing]\nstore_file = \"release.keystore\"\nkey_alias = \"release\"\nstore_password_env = \"PW\"\n"
        ),
    )
    .expect("write");

    let output = sandbox.run(&project, &["build"]);
    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));

    let text = stderr(&output);
    assert!(text.contains("out of date"), "got:\n{text}");
    assert!(text.contains("andx init --sync"), "got:\n{text}");
}

#[test]
fn build_refuses_a_project_missing_a_managed_file() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    sandbox.run(&work, &["init", "hello", "--no-install"]);
    let project = work.join("hello");

    // Delegating to Gradle would build from files andx no longer controls, and
    // nothing would report the missing configuration.
    std::fs::remove_file(project.join("gradle.properties")).expect("remove");

    let output = sandbox.run(&project, &["build"]);
    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));

    let text = stderr(&output);
    assert!(text.contains("out of date"), "got:\n{text}");
    assert!(text.contains("gradle.properties"), "got:\n{text}");
    assert!(text.contains("is missing"), "got:\n{text}");
    assert!(text.contains("andx init --sync"), "got:\n{text}");
}

#[test]
fn build_refuses_a_project_whose_managed_markers_were_deleted() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    sandbox.run(&work, &["init", "hello", "--no-install"]);
    let project = work.join("hello");

    let app = project.join("app/build.gradle.kts");
    let text = std::fs::read_to_string(&app).expect("read");
    let stripped: String = text
        .lines()
        .filter(|line| !line.contains("andx:managed-"))
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&app, format!("{stripped}\n")).expect("write");

    let output = sandbox.run(&project, &["build"]);
    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));

    let text = stderr(&output);
    assert!(text.contains("out of date"), "got:\n{text}");
    assert!(text.contains("markers"), "got:\n{text}");
    assert!(text.contains("andx init --sync"), "got:\n{text}");
}

#[test]
fn sync_restores_a_deleted_managed_file() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    sandbox.run(&work, &["init", "hello", "--no-install"]);
    let project = work.join("hello");

    let properties = project.join("gradle.properties");
    std::fs::remove_file(&properties).expect("remove");

    let output = sandbox.run(&project, &["init", "--sync"]);
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    assert!(
        stdout(&output).contains("gradle.properties"),
        "sync should report what it restored:\n{}",
        stdout(&output)
    );
    assert!(properties.is_file(), "the file must be back");

    // A second sync has nothing left to do.
    let output = sandbox.run(&project, &["init", "--sync"]);
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("up to date"));
}

#[test]
fn sync_refreshes_a_stale_andx_version_and_keeps_comments() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    sandbox.run(&work, &["init", "hello", "--no-install"]);
    let project = work.join("hello");

    // A project generated by an older andx, plus a note the user added.
    let manifest = project.join("andx.toml");
    let text = std::fs::read_to_string(&manifest).expect("read");
    let current = env!("CARGO_PKG_VERSION");
    let older = text.replacen(
        &format!("andx_version = \"{current}\""),
        "andx_version = \"0.0.9\"\n# my own note",
        1,
    );
    assert_ne!(
        older, text,
        "the generated manifest must carry andx_version"
    );
    std::fs::write(&manifest, &older).expect("write");

    let output = sandbox.run(&project, &["init", "--sync"]);
    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    assert!(
        stdout(&output).contains("andx_version"),
        "sync should report the refresh:\n{}",
        stdout(&output)
    );

    let updated = std::fs::read_to_string(&manifest).expect("read");
    assert!(
        updated.contains(&format!("andx_version = \"{current}\"")),
        "sync must refresh andx_version, or the stale-template warning never stops:\n{updated}"
    );
    assert!(
        updated.contains("# my own note"),
        "andx.toml is user-owned; comments must survive:\n{updated}"
    );
}

#[test]
fn release_build_without_signing_is_a_config_error() {
    let sandbox = Sandbox::new();
    let work = sandbox.work();
    sandbox.run(&work, &["init", "hello", "--no-install"]);

    let output = sandbox.run(&work.join("hello"), &["build", "--release"]);
    assert_eq!(code(&output), 1, "stderr: {}", stderr(&output));

    let text = stderr(&output);
    assert!(text.contains("[signing]"), "got:\n{text}");
}

#[test]
fn info_names_the_proxy_in_effect_and_its_source() {
    let sandbox = Sandbox::new();
    let output = sandbox.run_with_env(
        sandbox.root(),
        &["info"],
        &[("HTTPS_PROXY", "http://proxy.example:8080")],
    );

    assert_eq!(code(&output), 0, "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("http://proxy.example:8080"), "{text}");
    assert!(
        text.contains("HTTPS_PROXY"),
        "the source must be named, not just the value:\n{text}"
    );
}

#[test]
fn info_says_when_it_connects_directly() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(sandbox.root(), &["info"]);

    assert_eq!(code(&output), 0);
    assert!(
        stdout(&output).contains("proxy:      none (direct)"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn doctor_json_exposes_the_proxy() {
    let sandbox = Sandbox::new();
    let output = sandbox.run_with_env(
        &sandbox.work(),
        &["--json", "doctor", "--no-install"],
        &[("HTTPS_PROXY", "http://proxy.example:8080")],
    );

    let doc: serde_json::Value =
        serde_json::from_str(&stdout(&output)).expect("stdout must be valid JSON");
    assert_eq!(
        doc["data"]["proxy"]["url"],
        serde_json::json!("http://proxy.example:8080")
    );
    assert_eq!(
        doc["data"]["proxy"]["origin"],
        serde_json::json!("environment")
    );
    assert_eq!(doc["data"]["proxy"]["scheme"], serde_json::json!("https"));
}

#[test]
fn info_never_prints_a_proxy_password() {
    let sandbox = Sandbox::new();
    let output = sandbox.run_with_env(
        sandbox.root(),
        &["info"],
        &[("HTTPS_PROXY", "http://user:s3cret@proxy.example:8080")],
    );

    let text = stdout(&output);
    assert!(
        text.contains("http://proxy.example:8080"),
        "the host must still be visible:\n{text}"
    );
    assert!(!text.contains("s3cret"), "the password leaked:\n{text}");
    assert!(!text.contains("user@"), "the username leaked:\n{text}");
}
