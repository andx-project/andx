# andx

## 1. 项目目标

开发一个 Rust 编写的 Android 开发工具链与项目管理 CLI，项目名称为 **andx**。

核心目标：

> 尽可能降低 Android 开发的上手难度，让 Android 开发获得类似 Python + uv 的开发体验。

andx **不是新的 Android Build System**。

底层继续使用 Android 官方生态：

* Gradle
* Android Gradle Plugin（AGP）
* Kotlin
* Java / Kotlin compiler
* Android SDK
* Android SDK Build Tools
* adb
* emulator

andx 负责对这些工具进行统一的安装、配置、版本管理、项目初始化、环境检测和调用。

核心设计原则：

> **andx should orchestrate the Android toolchain, not replace it.**

---

# 2. 参考模型

设计理念主要参考：

* uv
* cargo
* rustup

尤其关注 uv 的几个特点：

1. 单一 CLI
2. 尽可能少的用户配置
3. 自动管理工具链
4. 项目级配置
5. 全局缓存
6. 可复现环境
7. 快速 CLI
8. 良好的错误信息
9. 默认行为合理
10. 用户无需理解底层工具的复杂性

理想体验：

```bash
andx init hello
cd hello

andx run
```

用户不应该被迫理解：

* Gradle Wrapper
* Android SDK 环境变量
* JAVA_HOME
* ANDROID_HOME
* sdkmanager
* build-tools
* platform-tools
* AGP
* Kotlin Gradle Plugin
* Gradle compatibility matrix

这些复杂性应该尽可能由 andx 隐藏。

---

# 3. 第一阶段目标

第一阶段不要试图实现完整 Android IDE。

MVP 重点：

```text
andx
 ├── init
 ├── doctor
 ├── info
 ├── sdk
 ├── jdk
 ├── run
 └── build
```

最低目标：

```bash
andx init hello
cd hello
andx run
```

在一个尽可能干净的 Linux 环境中，能够：

1. 检测必要环境
2. 安装/准备 Android SDK
3. 准备 JDK
4. 创建最小 Android 项目
5. 配置 Gradle
6. 下载必要依赖
7. 编译 APK
8. 连接 Android emulator/device
9. 安装并启动 APK

---

# 4. 项目初始化

目标：

```bash
andx init hello
```

生成：

```text
hello/
├── andx.toml
├── settings.gradle.kts
├── build.gradle.kts
├── gradle.properties
├── app/
│   ├── build.gradle.kts
│   └── src/
│       └── main/
│           ├── AndroidManifest.xml
│           └── kotlin/
│               └── ...
└── ...
```

具体项目结构不要机械复制 Android Studio 模板。

目标是创建：

> **最小、透明、容易理解、可以直接被 Gradle 使用的 Android 项目。**

需要研究：

* Kotlin DSL vs Groovy
* 是否需要 Gradle Wrapper
* 是否需要 version catalog
* 是否需要 buildSrc / convention plugins
* Compose vs XML/View
* 最小依赖集合

第一阶段优先选择简单、稳定、维护成本最低的方案。

---

# 5. andx.toml

设计一个项目配置文件：

```toml
[project]
name = "hello"

[android]
min_sdk = 23
target_sdk = 35
compile_sdk = 35

[jdk]
version = "21"

[gradle]
version = "..."

[agp]
version = "..."

[kotlin]
version = "..."
```

但不要过早锁死所有字段。

请先研究：

* uv 的 pyproject.toml / lockfile 模型
* Cargo.toml / Cargo.lock
* Gradle Wrapper
* Gradle version catalog
* Android Studio project configuration

然后提出合理的 andx manifest 设计。

重要：

**andx.toml 应该描述用户真正关心的项目状态，而不是简单复制 Gradle 配置。**

---

# 6. Toolchain 管理

andx 应能够检测并逐步管理：

```text
JDK
Android SDK
Android SDK Platform
Android SDK Build Tools
platform-tools
emulator
Gradle
AGP
Kotlin
```

例如：

```bash
andx doctor
```

输出应该类似：

```text
andx environment

✓ OS              Linux x86_64
✓ JDK             21
✓ Android SDK     35
✓ Build Tools     35.0.0
✓ Platform Tools  36.x
✓ Gradle          9.x

Project:
✓ compileSdk     35
✓ minSdk         23
✓ AGP            ...
✓ Kotlin         ...
```

如果缺少：

```text
✗ Android SDK 35 is not installed

  andx can install it automatically.

  Run:
    andx sdk install platform-35
```

或者直接根据命令自动解决。

---

# 7. 环境变量

目标是尽量减少用户配置：

不要求用户手动设置：

```text
JAVA_HOME
ANDROID_HOME
ANDROID_SDK_ROOT
GRADLE_HOME
```

andx 应优先使用自己的目录，例如：

```text
~/.andx/
```

建议研究类似：

```text
~/.andx/
├── toolchains/
│   ├── jdk/
│   ├── gradle/
│   └── android-sdk/
├── cache/
├── downloads/
└── state/
```

但不要直接照抄。

请先设计目录布局，并解释：

* 哪些内容属于 cache
* 哪些内容属于用户状态
* 哪些内容可以删除
* 哪些内容需要版本隔离
* 如何避免多个项目重复下载
* 如何支持未来升级

---

# 8. Gradle

非常重要：

**不要重新实现 Gradle。**

andx 应该把 Gradle 当作底层 build engine。

例如：

```bash
andx build
```

内部最终可以执行类似：

```bash
gradle assembleDebug
```

或者：

```bash
./gradlew assembleDebug
```

但用户不需要知道具体细节。

需要研究：

* Gradle Wrapper 是否仍然保留
* Gradle distribution 是否由 andx 管理
* wrapper 与 andx toolchain 如何共存
* 离线 cache
* Gradle daemon
* Gradle dependency cache
* Gradle version compatibility

设计目标：

```text
User
 ↓
andx
 ↓
Gradle
 ↓
AGP
 ↓
Kotlin / Java
 ↓
Android SDK
 ↓
APK
```

---

# 9. Android SDK

andx 不应该重新实现 Android SDK。

应该优先调用/复用官方 SDK 工具：

```text
sdkmanager
avdmanager
adb
emulator
```

但要隐藏它们的复杂性。

例如：

```bash
andx sdk list
andx sdk install 35
andx sdk update
andx sdk doctor
```

并研究：

* SDK license acceptance
* package.xml
* repositories.cfg
* Android SDK package naming
* command-line tools
* platform packages
* build-tools
* platform-tools
* emulator

---

# 10. JDK

研究以下方案：

1. 使用系统 JDK
2. andx 自动发现 JDK
3. 自动下载 JDK
4. Gradle Java Toolchain
5. Android Studio bundled JDK

优先目标：

```bash
andx doctor
```

能够告诉用户：

```text
JDK 21 required
JDK 21 found
```

如果没有：

```text
JDK 21 not found.

andx can install a compatible JDK.
```

不要在第一阶段自己实现复杂的 JDK resolver。

---

# 11. 项目运行

目标：

```bash
andx run
```

自动完成：

```text
detect device
      ↓
build debug APK
      ↓
install APK
      ↓
launch application
```

如果没有 device：

```text
No Android device detected.

Available options:

1. Start an emulator
2. Connect an Android device
```

未来可以：

```bash
andx emulator list
andx emulator create
andx emulator start
```

但 MVP 不一定需要完整 emulator manager。

---

# 12. Dependency 管理

这是需要重点研究的问题。

不要在第一阶段自己实现 Maven dependency resolver。

Gradle 已经负责：

```text
Maven Central
Google Maven
dependency resolution
version conflict
transitive dependencies
```

andx 可以提供更高层的接口：

```bash
andx add retrofit
andx add kotlinx-coroutines
```

但 MVP 可以暂时不实现。

先研究：

```text
andx add
        ↓
dependency metadata
        ↓
Gradle build.gradle.kts
        ↓
Gradle resolution
```

以及未来是否需要类似：

```text
andx.lock
```

的 lockfile。

---

# 13. Rust 架构

CLI 使用 Rust。

建议研究：

* clap
* reqwest
* serde
* toml
* tokio
* tracing
* anyhow / thiserror
* indicatif
* which
* directories
* fs2 / file locking
* semver

不要为了“看起来像 uv”而盲目增加依赖。

设计一个清晰的模块结构，例如：

```text
src/
├── main.rs
├── cli/
│   ├── mod.rs
│   ├── init.rs
│   ├── build.rs
│   ├── run.rs
│   ├── sdk.rs
│   ├── jdk.rs
│   └── doctor.rs
├── project/
├── toolchain/
├── android_sdk/
├── gradle/
├── jdk/
├── process/
├── config/
├── cache/
└── ui/
```

实际结构由 agent 根据设计调整。

---

# 14. CLI UX

CLI 必须遵循：

> convention over configuration

例如：

```bash
andx init hello
```

应该尽量做到零交互。

```bash
andx build
```

默认：

```text
debug
```

```bash
andx run
```

默认：

```text
debug + connected device
```

不要要求用户输入大量参数。

错误信息应该告诉用户：

1. 发生了什么
2. 为什么
3. andx 能否自动解决
4. 用户下一步应该做什么

---

# 15. 网络与代理

必须把网络访问设计成一等公民。

Android 开发环境大量依赖网络：

```text
Google Maven
Maven Central
dl.google.com
JDK downloads
Gradle distributions
Android SDK
```

需要支持：

```text
HTTP_PROXY
HTTPS_PROXY
ALL_PROXY
NO_PROXY
```

同时考虑：

* HTTP proxy
* HTTPS proxy
* SOCKS5
* certificate
* timeout
* retry
* mirror
* offline mode

不要假设用户拥有直连 Google 的网络环境。

设计统一 downloader abstraction，例如：

```text
Downloader
 ├── HTTP
 ├── proxy
 ├── retry
 ├── checksum
 └── cache
```

底层组件全部复用它。

---

# 16. 安全性

任何下载的：

* JDK
* Gradle
* Android SDK
* CLI component

都需要考虑：

* HTTPS
* checksum
* archive validation
* atomic installation
* corrupted download recovery

不要直接：

```text
download → overwrite active installation
```

推荐：

```text
download
 ↓
verify
 ↓
extract temporary directory
 ↓
validate
 ↓
atomic rename
```

---

# 17. Cross-platform

第一阶段重点支持：

```text
Linux x86_64
```

但架构必须考虑：

```text
Linux x86_64
Linux arm64
macOS x86_64
macOS arm64
Windows x86_64
```

避免把路径、shell、进程执行逻辑硬编码为 Linux。

---

# 18. 测试

至少设计：

```text
unit tests
integration tests
CLI tests
toolchain detection tests
config parsing tests
```

尤其测试：

```text
missing JDK
wrong JDK
missing SDK
wrong SDK
missing Gradle
broken Gradle
proxy
offline
corrupted download
existing Android project
fresh project
```

---

# 19. 第一阶段明确不做

MVP 暂时不要实现：

* Android IDE
* 自己的 build system
* 自己的 Maven resolver
* 自己的 Kotlin compiler
* 自己的 Java compiler
* 自己的 emulator
* 自己的 adb
* 自己的 Android SDK repository
* 完整 dependency lock resolver
* Android Studio 插件
* Android Studio 替代品

andx 应该是：

> **一个 orchestration layer。**

---

# 20. 研究任务

在写大量代码之前，先完成技术调研。

重点研究：

### uv

研究：

* toolchain management
* project configuration
* lockfile
* cache
* executable discovery
* environment isolation
* CLI UX

### Cargo

研究：

* manifest
* lockfile
* workspace
* toolchain
* build/run/test UX

### rustup

研究：

* toolchain installation
* version selection
* global vs project toolchain

### Gradle

研究：

* Wrapper
* Java Toolchains
* dependency cache
* distribution
* daemon

### Android

研究：

* SDK command-line tools
* sdkmanager
* Android SDK repository
* build-tools
* platform-tools
* emulator
* AGP/Gradle compatibility
* JDK requirements

### Google Android CLI

研究其公开文档和行为，但不要依赖其未公开源码。

---

# 21. 最终需要提交的设计文档

在开始大规模实现之前，先生成：

```text
docs/
├── architecture.md
├── toolchain.md
├── project-format.md
├── cache.md
├── networking.md
├── cli-design.md
├── security.md
└── roadmap.md
```

其中必须明确：

1. andx 与 Gradle 的边界
2. andx 与 Android SDK 的边界
3. andx 如何管理 JDK
4. andx 如何管理 Gradle
5. andx 如何管理 SDK
6. `andx.toml` 的设计
7. 是否需要 lockfile，以及为什么
8. cache layout
9. network abstraction
10. Linux MVP 的实现方案
11. 后续 macOS / Windows 扩展方案
12. 与 Google `android` CLI 的功能边界

---

# 22. MVP 验收标准

最终必须能够在一个干净的 Linux 环境中实现：

```bash
curl/install andx

andx doctor

andx init hello

cd hello

andx build

andx run
```

并且用户**不需要手工安装 Android Studio**。

理想情况下：

```text
clean machine
     ↓
install andx
     ↓
andx init hello
     ↓
andx run
     ↓
Hello Android application
```

这是 MVP 最重要的成功标准。

---

# 23. 开发原则

整个项目遵循：

### Principle 1

**Don't reinvent the Android ecosystem.**

### Principle 2

**Hide complexity, don't duplicate functionality.**

### Principle 3

**Prefer automatic discovery and sensible defaults.**

### Principle 4

**Project configuration should be reproducible.**

### Principle 5

**The underlying Android project should remain a normal Gradle project.**

用户即使删除 andx，也应该能够继续：

```bash
./gradlew assembleDebug
```

构建项目。

### Principle 6

**andx should be useful without Android Studio.**

### Principle 7

**Fast path first.**

90% 用户应该只需要：

```bash
andx init
andx run
```

---

# 24. Agent 执行顺序

严格按照以下阶段推进：

```text
Phase 0
  ↓
Research
  ↓
Architecture proposal
  ↓
Review assumptions
  ↓
Phase 1
  ↓
Minimal Rust CLI
  ↓
Toolchain detection
  ↓
Project generation
  ↓
Build
  ↓
Run
  ↓
Phase 2
  ↓
SDK/JDK management
  ↓
Cache
  ↓
Network/proxy
  ↓
Phase 3
  ↓
Reproducibility
  ↓
Lockfile
  ↓
Dependency UX
```

**不要在 Phase 0/1 就实现大量未来功能。**

首先证明：

```bash
andx init hello
andx run
```

这个核心路径成立。

所有设计都应该围绕这个目标服务。

