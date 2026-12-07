# andx 工具链设计

> 状态：Phase 0 评审通过（2026-12-02）
> 关联文档：[architecture.md](architecture.md)、[cache.md](cache.md)、[security.md](security.md)

## 1. 版本矩阵（2026-12-02 前置实验实测验证）

下表已由 Phase 1 步骤 1 的真实构建验证（最小 Compose 工程 `assembleDebug` 成功），不是撰写时推测。

| 组件 | 版本 | 说明 |
|---|---|---|
| AGP | 9.5.3 | 当前稳定版（9.6 仅有 alpha）；最大支持 API 37 |
| Gradle | 9.9.3 | 当前稳定版；要求 ≥ 9.5.0 |
| Kotlin | 2.2.10（AGP 内置） | 从 AGP 9.5.3 POM 实测得到；Compose 编译器插件必须用同一版本 |
| Compose BOM | 2026.11.01 | Google Maven 最新稳定 |
| JDK | 21（andx 默认） | AGP 最低 17；Gradle 9.9 实测可在 JDK 25 上运行，上限 25 |
| compileSdk | **37.2** | Android 已启用 minor API 版本；包名为 `platforms;android-37.2` |
| minSdk | **24** | Compose Material3 1.5.0 要求 ≥ 24（23 会构建失败） |
| targetSdk | 37.2 | 默认等于 compileSdk |
| build-tools | **36.0.0** | **AGP 9.5.3 自身默认值**（实测：仅装 37.0.0 时 AGP 仍会下载 36.0.0，故按 AGP 默认预装以避免重复下载） |
| platform-tools | 37.0.3 | 含 adb |
| cmdline-tools | 23.0（build 16111833） | 清单仅提供 **sha1**（`e025545c62a8e64c7559119566a569fb1dec5f60`），大小 181052239 |
| SDK 仓库清单 | `repository2-4.xml` | v3 已过期；旧 cmdline-tools(12.0) 读 v4 清单会失败 |

### 实测中发现的关键变化（实现必须适配）

1. **`sdkmanager` 已废弃**：cmdline-tools 23.0 输出 `WARNING: The SDK Manager CLI tool (sdkmanager) is deprecated. Android CLI will be used instead`，官方替代为 `android sdk`。命令仍可用，但：
   - 首次运行会自动下载/安装 `android` CLI，需要**可写的 `$HOME` 与 `ANDROID_USER_HOME`**，否则报 `Failed to create output file / Read-only file system`；
   - 会打印 ToS 与 metrics 提示，可用 `--no-metrics` 抑制。
2. **包名分隔符变了**：`--list` 输出使用 `/`（`build-tools/37.0.0`、`platforms/android-37.2`），安装时 `;` 与 `/` 均可用。andx 内部统一用 `;`（兼容旧版），对外展示用 `/`。
3. **minor API 版本**：从 API 37 起基座平台本身就带 minor。仓库里是 `platforms;android-37.0`、`-37.1`、`-37.2`，**没有** `platforms;android-37`。AGP 把 `compileSdk = 37` 解析成哈希串 **`android-37.0`**（实测：逐层构建并读 AGP 的 `Failed to find target with hash string …`——34/35/36 不带点，`36` + `compileSdkMinor = 1` 得到 `android-36.1`，38 得到 `android-38.0`；仓库从未发布过 `android-36.0`）。andx 按这条规则生成包名（`config::model` 的 `MINOR_VERSIONED_API_LEVEL`），装的正是 AGP 要找的那个。AGP 侧写法是 `compileSdk = 37` + `compileSdkMinor = 2`（另外 AGP 明确拒绝 36 以下的 minor：`Minor versions are only supported for API 36 and above`）。
   `android sdk` 找不到包时会打印 `Package platforms/android-37 not found.` 却仍返回 **0**，所以 andx 不只看退出码：装完再验目录，没出现就把 CLI 的原话如实报出来（2026-12-07）。
4. **androidx 强制 compileSdk 下限**：compose-ui 1.13.0 要求 ≥ 37.1，core-ktx 1.19.1 与 lifecycle 2.11.1 要求 ≥ 37，因此 compileSdk 36 会直接构建失败。
5. **旧 cmdline-tools 不可用**：系统自带的 12.0 无法拉取远程 manifest（`Failed to download any source lists`），andx 必须自带 23.0。

> 复核方式（发布新版本前必须重跑）：AGP 版本取 `dl.google.com/dl/android/maven2/com/android/application/com.android.application.gradle.plugin/maven-metadata.xml`；Compose BOM 取 `.../androidx/compose/compose-bom/maven-metadata.xml`；Gradle 取 `services.gradle.org/versions/current`；SDK 包取 `repository2-4.xml`；内置 Kotlin 取 AGP 自身 POM 的 `kotlin-gradle-plugin` 依赖版本。

### 1.1 在线兼容矩阵：策略 A（2026-12-04 交付）

在线元数据是**内置基线的按需补充**，不是替代品。内置矩阵与模板默认版本继续随 andx 二进制发布；远程出现新版本时，不会自动改变 `andx init` 生成的 AGP、Gradle、JDK、Kotlin、Compose BOM 或 SDK 版本。

**匹配与校验顺序：**

1. 版本解析为结构化版本号后按 `(major, minor)` 精确匹配矩阵行，不做字符串前缀匹配（`9.50.0` 不会命中 `9.5`）。
2. 先执行与 AGP 无关的独立约束：即便 AGP 未知，已知的 Gradle ↔ JDK 上限仍会执行（旧实现在此提前返回成功，会让一个无法启动的 Gradle 被判定为正常）。
3. AGP 与 Gradle 所需规则都已内置时直接使用基线，不访问网络。
4. 仅当显式声明的 AGP 或 Gradle 超出内置覆盖范围时，才读取在线元数据缓存；需要刷新时通过统一 `Downloader` 请求一个固定 HTTPS URL，不增加镜像或候选源切换。
5. 有效在线规则用于补充校验与修正建议，但不能覆盖或放宽内置已知行；已知行需要修正时通过新版 andx 发布。
6. 所有已知约束执行完后仍有未知版本，只警告“andx 无法提前验证此组合”，交给官方 Gradle/AGP 判定；未知本身不是拒绝构建的理由。

**降级顺序：**

```text
内置规则可直接判定
  → 完成，无网络请求

需要在线补充
  → 有效的未过期缓存
  → 固定 URL 刷新（短超时、至多一次尝试）
  → 过期但结构有效的最后一份缓存
  → 内置基线 + 未知版本警告
```

- `--offline` 完全跳过刷新但可使用缓存；缓存缺失/过期、远程超时、代理失败、HTTP 错误或 JSON 损坏都不会导致构建失败。
- TTL（7 天）只决定何时**尝试刷新**，不决定缓存是否可用；过期缓存不是损坏缓存。
- 新文档必须通过大小上限（256 KiB）、schema、版本号与字段范围校验，才原子替换最后一份有效缓存；校验失败不破坏旧缓存。
- 刷新失败会写入 `cache/metadata/compat-v1.attempt` 标记，1 小时内不再重试。没有这个退避，一台没有加 `--offline` 的离线机器每次构建都要白等一次超时。
- 普通成功路径不打印噪音；`andx doctor` 的 compatibility 行显示来源（`builtin`/`cache`/`network`）与生成日期，过期时额外提示；`doctor --json` 的 `compatibility` 字段暴露 `source`、`snapshot`、`stale`、`unknown`、`verified`。
- 元数据请求是独立的短请求（10s 上限、单次尝试），不沿用大文件下载的“无整体读取超时 + 多次重试”策略。
- `andx build`/`run` 在下载任何工具链之前先做这项校验，因此组合错误不会等到 SDK/JDK 装完才暴露。
- 手动回到纯内置基线：删除 `cache/metadata/compat-v1.json` 后用 `--offline` 运行即可（缓存缺失时离线不会发请求）。这是排查“在线规则是否影响了判定”的最快方式。

**元数据来源与 schema：**

客户端只读本仓库发布的 `compat/compat-v1.json`。该文件目前由维护者按 §1 的复核方式核对官方版本后手工更新；后续可由 GitHub Actions 起草变更 PR，但仍需人工审核并跑真实 `assembleDebug` 后才合并。客户端自身不聚合上游数据源——那样任何一个上游改格式或不可达都会牵连构建。

`schema = 1` 包含 `generated_at`、AGP 行（`version`、`min_gradle`、`min_jdk`、`max_api`，可选 `verified_at`/`sources`）与独立的 Gradle `max_jdk` 行。`sources` 只是审计证据，运行时不访问。文档**不得包含**工具链下载 URL、可执行命令或模板默认版本，因此无法重定向下载或改变 `andx init` 的产物。

**实现与测试：**

- 规则与匹配在 `src/config/compat.rs`，文档/缓存/降级在 `src/config/compat_online.rs`，接线是 `src/toolchain/mod.rs` 的 `verify_compatibility`，被 `andx build`、`andx run` 与 `andx doctor` 共用。
- 单元测试覆盖：精确 minor 匹配（`9.50.0` 不误匹配）、未知 AGP 仍执行 Gradle/JDK 上限、在线规则补位且不能放宽内置行、schema/字段/重复行/超大文档拒绝、无需补充时不发请求、过期缓存离线可用、坏刷新与 HTTP 错误保留旧缓存、失败后 1 小时内不重试，以及发布文件与内置基线一致（防止二进制与线上数据漂移）。

## 2. AGP 9 模板要点（已从官方 release notes 核实）

- 最低 Gradle **9.5.0**、最低 JDK **17**、最大 API **37**。
- **compileSdk 需要 minor 版本**：`compileSdk = 37` + `compileSdkMinor = 2`（AGP 9.5 的 `CommonExtension` 提供 `compileSdkMinor`）。
- **build-tools 不由 compileSdk 推导**：AGP 9.5.3 默认请求 **36.0.0**（实测日志 `Install Android SDK Build-Tools 36 v.36.0.0`），模板不写 `buildToolsVersion`，andx 预装 AGP 的默认版本。
- **内置 Kotlin**（`android.builtInKotlin=true` 默认）：无需再应用 `org.jetbrains.kotlin.android` 插件；AGP 自带 KGP 运行时依赖。
- Compose 仍需应用 **`org.jetbrains.kotlin.plugin.compose`**，版本必须与内置 KGP 一致：AGP 9.5.3 内置 **2.2.10**（已实测验证）。
- 新 DSL（`android.newDsl=true` 默认）：`android {}` 块使用新公开接口，模板保持最简 DSL 用法即可。

## 3. JDK

### 3.1 检测顺序（resolve 阶段）

1. `JAVA_HOME` 环境变量（若指向有效 JDK）
2. `PATH` 上的 `java`（`java -version` 解析 major 版本）
3. 常见安装路径：`/usr/lib/jvm/*`、`/opt/java/*`、Android Studio 自带 JBR（`~/.../Android Studio/jbr`，MVP 可不查）
4. `~/.andx/toolchains/jdk/<version>/`（andx 自己装的）

### 3.2 版本判定

- 解析 `java -version` / `javac -version` 输出的 major 版本（`openjdk version "17.0.2"` → 17）。
- 与 andx.toml `[jdk] version` 比较：相同 → 通过；更低 → 警告并可自动安装所需版本；更高 → 仅在不高于当前 Gradle 支持的最高 JDK 版本时通过（Gradle 对运行 daemon 的 JDK major 有上限，超出会拒绝启动），超出上限 → 视同不满足，警告并可自动安装所需版本。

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
emulator + system-images;android-36;google_apis;x86_64（andx emulator create 时安装）
```

- 包名由 andx.toml 的 `compile_sdk`/`build_tools` 派生，不要求用户理解 sdkmanager 命名。
- sdkmanager 需要 JDK：用 andx 解析出的 JDK 设置 `JAVA_HOME` 后调用。

### 4.5 封装接口

```text
andx sdk list       → 列出已安装 + 可用（离线时只列已安装）
andx sdk install 36 → 安装 platform-36 及配套 build-tools
andx sdk doctor     → 检查 SDK 完整性（licenses、关键组件）

andx emulator list    → 列出 AVD
andx emulator create  → 安装 system-image 并创建 AVD（avdmanager 封装，先检测 KVM）
andx emulator start   → 启动并等待 boot 完成（adb wait-for-device + sys.boot_completed）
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
- **分发预置（2026-12-04 交付）**：`andx init` 生成 wrapper 后，把已校验的分发压缩包放进 wrapper 自己查找的位置 `$GRADLE_USER_HOME/wrapper/dists/gradle-<版本>-bin/<hash>/`（`GRADLE_USER_HOME` 未设置时即 `~/.gradle`），`<hash>` 是分发 URL 的 MD5 base36。wrapper 于是不再下载，只在本地解压。
  - 只放压缩包：解压、`.ok` 标记与 `.lck` 锁文件仍归 Gradle，andx 写了一半的目录不可能被当成完成的安装。
  - 同一文件系统上用硬链接（实测与 `cache/dlcache/` 共享同一 inode，额外占用 0 字节）；跨设备时退化为「写 `.seed` 临时文件再 rename」的原子复制。
  - 离线实测（`unshare -n`，无 DNS）：预置后 `./gradlew --version` 退出码 0；同一工程不预置时 `Install.forceFetch` 失败退出码 1。
  - 依赖缓存同样共享：`andx build` 与 `./gradlew` 现在使用同一个 `GRADLE_USER_HOME`（cache.md §7），andx 下过的 AGP/Compose 依赖 wrapper 直接复用；无网络命名空间内实测 `./gradlew assembleDebug` 通过。
  - `andx init --sync` 也会尝试预置，已有项目无需重建即可受益；归档不在下载缓存中时静默跳过，不影响 sync 的结果。

### 5.3 调用约定

```text
andx build →  [确保 JDK/SDK/Gradle] → gradle assembleDebug
andx run   →  [确保 + build] → adb install → am start
```

环境注入：`JAVA_HOME=<jdk>`、`ANDROID_HOME=<sdk>`、`ANDROID_SDK_ROOT=<sdk>`（两者都设，兼容旧工具）、`GRADLE_USER_HOME=<环境变量 | [gradle] user_home | ~/.gradle>`（与 `./gradlew` 共用，见 cache.md §7）。

代理（networking.md §4.1）：生效的代理会以 **`-Dhttps.proxyHost`/`-Dhttps.proxyPort`/`-D…nonProxyHosts`** 传给 Gradle（Java 只认系统属性，不读 `HTTP(S)_PROXY`；实测确认导出环境变量对依赖解析无效），带凭据的 `proxyUser`/`proxyPassword` 走 `GRADLE_OPTS` 以免进入 argv；同时 `HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY` 会导出给子进程，让 `android sdk` 一类工具也走同一条代理。`andx init` 的 `gradle wrapper` 使用同一套注入。

## 6. AGP / Kotlin 版本如何与 andx.toml 关联

- `[agp] version`、`[kotlin] version` 写入生成的 version catalog（`gradle/libs.versions.toml`）。
- AGP 9 内置 Kotlin：`[kotlin] version` 为**可选项**，留空则用 AGP 内置 KGP；显式指定时在模板中通过 `buildscript { classpath(...) }` 声明 KGP 与 KSP 版本（官方升级路径）。
- Compose 插件版本在实现时固定为与内置 KGP 匹配的版本（R1 验证），不向用户暴露。

## 7. 兼容性检查表（doctor 判定规则）

| 检查项 | 通过条件 |
|---|---|
| OS | 支持的平台（Linux x86_64 MVP） |
| JDK | 存在且 17 ≤ major ≤ 当前 Gradle 支持上限；与 `[jdk] version` 一致或更高 |
| Android SDK | 存在且含 AGP 实际要找的平台包：`compileSdk = 37` 对应 `platforms;android-37.0`，36 及以下对应 `android-36`（`doctor` 显示该包名，并列出已安装的平台） |
| Build Tools | `build-tools;<build_tools>` 已安装 |
| platform-tools | `adb` 存在 |
| Emulator | `emulator` 与对应 system-image 已安装（`andx run` 无设备引导时需要）；KVM 可用性单独标注 |
| Gradle | andx 分发存在或可下载；项目 wrapper 完整 |
| AGP/Kotlin | 与 andx.toml 声明一致（生成文件可校验） |
| license | `$SDK_ROOT/licenses/android-sdk-license` 存在 |
| 网络 | 可达性探测（离线时跳过，标注 OFFLINE） |
