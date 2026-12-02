# andx 工具链设计

> 状态：Phase 0 评审通过（2026-12-02）
> 关联文档：[architecture.md](architecture.md)、[cache.md](cache.md)、[security.md](security.md)

## 1. 版本矩阵（2026-08 在线核实）

| 组件 | 版本 | 说明 |
|---|---|---|
| AGP | 9.3.2 | 当前稳定版；最大支持 API 37 |
| Gradle | 9.7.1 | ≥ AGP 9.3 要求的最低 9.5.0 |
| Kotlin | 内置（built-in Kotlin） | AGP 9 内置 KGP，无需应用 `org.jetbrains.kotlin.android`；Kotlin 2.4.10 为可选显式升级 |
| Compose BOM | 2026.08.00 | Google Maven 最新 |
| JDK | 21（andx 默认） | AGP/Gradle 最低 17 |
| compileSdk / targetSdk | 36 | 最新 platform 包 `platforms;android-36` |
| build-tools | 36.0.0 | AGP 9.x 默认版本 |
| platform-tools | 最新 | 包含 adb |
| commandline-tools | `..._latest.zip` | 版本化 URL 带 `_latest`，仓库 XML 提供各构建的 checksum |

> 注意：本矩阵为 2026-08 **撰写时**的快照，已过期若干个月。Phase 1 前置实验（roadmap.md §3 步骤 1）的第一步必须按下列官方元数据重新核实并更新本表，再固化模板常量：
> - AGP 版本：`dl.google.com/dl/android/maven2/com/android/application/com.android.application.gradle.plugin/maven-metadata.xml`
> - Compose BOM：`.../androidx/compose/compose-bom/maven-metadata.xml`
> - Gradle：`services.gradle.org/versions/current`
> - SDK 包：`dl.google.com/android/repository/repository2-3.xml`

## 2. AGP 9 模板要点（已从官方 release notes 核实）

- 最低 Gradle **9.5.0**、最低 JDK **17**、Build Tools **36.0.0**、最大 API **37**。
- **内置 Kotlin**（`android.builtInKotlin=true` 默认）：无需再应用 `org.jetbrains.kotlin.android` 插件；AGP 自带 KGP 运行时依赖。
- Compose 仍需应用 **`org.jetbrains.kotlin.plugin.compose`**，其版本必须与构建中实际使用的 KGP 版本一致（内置 KGP 版本在实现时通过构建验证确定，见风险 R1）。
- 新 DSL（`android.newDsl=true` 默认）：`android {}` 块使用新公开接口，模板保持最简 DSL 用法即可。

## 3. JDK

### 3.1 检测顺序（resolve 阶段）

1. `JAVA_HOME` 环境变量（若指向有效 JDK）
2. `PATH` 上的 `java`（`java -version` 解析 major 版本）
3. 常见安装路径：`/usr/lib/jvm/*`、`/opt/java/*`、Android Studio 自带 JBR（`~/.../Android Studio/jbr`，MVP 可不查）
4. `~/.andx/toolchains/jdk/<version>/`（andx 自己装的）

### 3.2 版本判定

- 解析 `java -version` / `javac -version` 输出的 major 版本（`openjdk version "17.0.2"` → 17）。
- 与 andx.toml `[jdk] version` 比较：相同 → 通过；更高 → 通过（JDK 向后兼容）；更低 → 警告并可自动安装所需版本。

### 3.3 安装（ensure 阶段，仅缺失/不满足时）

- 来源：**Adoptium Temurin**，官方 API：
  `https://api.adoptium.net/v3/binary/latest/21/ga/linux/x64/jdk/hotspot/normal/eclipse`
- 元数据与 checksum：`v3/assets/latest/21/ga` 返回 JSON，含下载链接与 sha256。
- 下载 → 校验 → 解压到临时目录 → 验证 `bin/java` 可执行 → 原子 rename 到 `~/.andx/toolchains/jdk/21/`。
- MVP 不做复杂 resolver：只支持"系统有 → 用系统；没有 → 装 Temurin 指定版本"。
- 镜像：通过全局配置 `[mirror] jdk` 覆盖 API 地址（见 networking.md）。

## 4. Android SDK

### 4.1 检测顺序

1. `ANDROID_HOME` / `ANDROID_SDK_ROOT` 环境变量
2. 常见路径：`~/Android/Sdk`、`/opt/android-sdk`
3. `~/.andx/toolchains/android-sdk/`

### 4.2 引导安装（bootstrap）

```text
下载 commandlinetools-linux-<build>_latest.zip
  → 校验（repository2-3.xml 中对应构建的 checksum）
  → 解压到临时目录
  → 验证 sdkmanager 存在且可执行
  → 原子安装到 ~/.andx/toolchains/android-sdk/cmdline-tools/latest/
```

- URL 直接使用 `commandlinetools-linux_latest.zip`（重定向到最新构建）；`latest` 目录名是 sdkmanager 的约定，必须如此。
- checksum 获取方式：先解析重定向获得具体 build 号，再从 `repository2-3.xml` 中按 URL 匹配取 sha1（实现时核实：XML 提供 sha1，无 sha256 时降级策略见 security.md）。

### 4.3 License 接受

- 安装前向 `$SDK_ROOT/licenses/` 写入接受文件（`android-sdk-license` 等），避免交互。
- 已知接受哈希在实现时通过真实 `sdkmanager --licenses` 输出核实并记录到 security.md。

### 4.4 组件安装（`sdkmanager --sdk_root=...`）

```text
platform-tools
platforms;android-36
build-tools;36.0.0
emulator（可选，Phase 2）
```

- 包名由 andx.toml 的 `compile_sdk`/`build_tools` 派生，不要求用户理解 sdkmanager 命名。
- sdkmanager 需要 JDK：用 andx 解析出的 JDK 设置 `JAVA_HOME` 后调用。

### 4.5 封装接口

```text
andx sdk list       → 列出已安装 + 可用（离线时只列已安装）
andx sdk install 36 → 安装 platform-36 及配套 build-tools
andx sdk doctor     → 检查 SDK 完整性（licenses、关键组件）
```

## 5. Gradle

### 5.1 分发管理

- Gradle 分发由 **andx 管理**：下载 `gradle-9.7.1-bin.zip` 到 `~/.andx/toolchains/gradle/9.7.1/`。
- checksum：`services.gradle.org` 的 `-bin.zip.sha256` 旁挂文件。
- 解压校验后运行 `bin/gradle`，不设置 `GRADLE_HOME`（Gradle 本身不需要，只是避免污染环境）。

### 5.2 Wrapper

- `andx init` 完成后执行 `gradle wrapper --gradle-version <版本>` 生成 `gradlew`、`gradle/wrapper/`。
- 生成项目的 `gradle-wrapper.properties` 指向 `services.gradle.org`（保持可移植），**不**指向 andx 本地目录。
- 效果：`andx build` 用 andx 管理的 Gradle；用户删除 andx 后 `./gradlew` 仍能独立构建（原则 5）。
- 可选优化（Phase 2）：andx 将已下载的分发预置进 `~/.gradle/wrapper/dists`，避免 wrapper 重复下载。

### 5.3 调用约定

```text
andx build →  [确保 JDK/SDK/Gradle] → gradle assembleDebug
andx run   →  [确保 + build] → adb install → am start
```

环境注入：`JAVA_HOME=<jdk>`、`ANDROID_HOME=<sdk>`、`ANDROID_SDK_ROOT=<sdk>`（两者都设，兼容旧工具）、`GRADLE_USER_HOME`（默认不设，复用 `~/.gradle`，见 cache.md）。

## 6. AGP / Kotlin 版本如何与 andx.toml 关联

- `[agp] version`、`[kotlin] version` 写入生成的 version catalog（`gradle/libs.versions.toml`）。
- AGP 9 内置 Kotlin：`[kotlin] version` 为**可选项**，留空则用 AGP 内置 KGP；显式指定时在模板中通过 `buildscript { classpath(...) }` 声明 KGP 与 KSP 版本（官方升级路径）。
- Compose 插件版本在实现时固定为与内置 KGP 匹配的版本（R1 验证），不向用户暴露。

## 7. 兼容性检查表（doctor 判定规则）

| 检查项 | 通过条件 |
|---|---|
| OS | 支持的平台（Linux x86_64 MVP） |
| JDK | 存在且 major ≥ 17；与 `[jdk] version` 一致或更高 |
| Android SDK | 存在且含 `platforms;android-<compile_sdk>` |
| Build Tools | `build-tools;<build_tools>` 已安装 |
| platform-tools | `adb` 存在 |
| Gradle | andx 分发存在或可下载；项目 wrapper 完整 |
| AGP/Kotlin | 与 andx.toml 声明一致（生成文件可校验） |
| license | `$SDK_ROOT/licenses/android-sdk-license` 存在 |
| 网络 | 可达性探测（离线时跳过，标注 OFFLINE） |
