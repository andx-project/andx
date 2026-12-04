# andx 项目格式设计（andx.toml + 模板）

> 状态：Phase 0 评审通过（2026-12-02）
> 关联文档：[architecture.md](architecture.md)、[toolchain.md](toolchain.md)

## 1. 设计原则

- **andx.toml 描述用户真正关心的项目状态**，而不是 Gradle 配置的镜像。
- 用户不感知：Gradle Wrapper、AGP 兼容矩阵、sdkmanager 包名、version catalog 内部结构。
- 生成的项目必须是**普通 Gradle 项目**：删除 andx 后 `./gradlew assembleDebug` 依然可用。
- 未写明的字段全部有默认值（convention over configuration），`andx init hello` 零交互。

## 2. andx.toml

```toml
andx_version = "0.1.0"           # 生成/最近 sync 该项目的 andx 版本（由 andx 自动维护，用户不应手改）

[project]
name = "hello"                  # 必填，与目录名一致（由 init 生成）
app_id = "com.example.hello"    # 可选，默认 com.example.<name>

[android]
min_sdk = 24                    # 默认 24（Compose Material3 要求 ≥ 24）
target_sdk = 37.2               # 默认 = compile_sdk；整数或 "37.2" 均可
compile_sdk = 37.2              # 默认 37.2（androidx 要求 ≥ 37；minor 版本必需）
# build_tools = "37.0.0"        # 默认取 AGP 自身使用的版本（当前 AGP 为 36.0.0），不由 compile_sdk 推导

[jdk]
version = "21"                  # 默认 "21"；"system" 表示用系统任意可用版本

[gradle]
version = "9.9.3"               # 默认：与 AGP 兼容的最新稳定版

[agp]
version = "9.5.3"               # 默认：当前稳定版

[kotlin]
# version = "2.2.10"            # 可选。AGP 9 内置 Kotlin 2.2.10，留空即用内置版本

[compose]
enabled = true                  # 默认 true（Phase 1 只支持 Compose 模板）
# bom = "2026.11.01"            # 可选，默认当前稳定版

[mirror]                        # 可选；项目级仅允许 maven 镜像（详见 networking.md §7）
# maven = "https://mirror.example.com/maven/google"
# jdk / gradle 镜像属于环境级配置，只能写在全局 config.toml

[signing]                        # 可选；配置后 andx build --release 使用
store_file = "release.keystore"  # 相对项目根的路径
key_alias = "release"
store_password_env = "ANDX_STORE_PASSWORD"  # 密码只从环境变量读取，不写入任何文件
key_password_env = "ANDX_KEY_PASSWORD"
```

### 字段规则

- **`[gradle] version` / `[agp] version` / `[kotlin] version` 均可省略**：省略时 andx 使用"已内置的兼容组合"（见 toolchain.md 矩阵）；在线元数据不会自动升级这些默认版本。
- 显式指定时 andx 负责校验兼容性（AGP ↔ Gradle ↔ JDK ↔ compileSdk），不匹配给出可执行的修正建议。内置未覆盖的版本按策略 A 按需查询在线补充规则；查询失败或版本仍未知时只警告并交给官方工具判定，不会仅因“矩阵未收录”而拒绝。
- **`[mirror]` 项目级只允许 `maven`**：它被写入生成的 settings.gradle.kts，随项目一起可复现；`jdk`/`gradle` 镜像影响工具链获取，属于环境行为，只允许写在全局配置。项目级出现其他键时报 `ConfigError`。
- `compile_sdk` 改变时，`andx build` 前 andx 自动安装对应 platform 包。
- **`andx_version` 由 andx 自动维护**：记录生成或最近一次 `init --sync` 时的 andx 版本。andx 升级导致模板常量变化时，用它检测模板漂移并对老项目提示 sync；缺失时按最老支持版本处理并提示。`init --sync` 会原地只改这一行（不重新序列化整个文件），因此用户的注释与格式不受影响。
- **`compile_sdk` / `target_sdk` 支持 minor 版本**：写整数 `37` 或字符串 `"37.2"` 均可；写入 Gradle 时展开为 `compileSdk = 37` + `compileSdkMinor = 2`。
- **项目名规范化**：`init` 时 `name` 小写化、`-`→`_` 后派生 `app_id`；规范化后仍非法（如数字开头、含其他符号）→ 报错并给出合法建议名。
- **`[signing]` 可选**：未配置时 `andx build --release` 报错并提示配置签名（不静默使用 debug 签名）；密码只支持环境变量引用，andx 不存储、不记录明文。
- 未来字段（Phase 3）：`[dependencies]`、lockfile 引用（见 §5）。

## 3. 生成的项目结构（单模块 Compose 模板）

```text
hello/
├── andx.toml
├── settings.gradle.kts
├── build.gradle.kts
├── gradle.properties
├── gradle/
│   ├── libs.versions.toml        # version catalog
│   └── wrapper/                  # andx init 时由 gradle wrapper 任务生成
├── gradlew / gradlew.bat
├── local.properties              # sdk.dir：让 ./gradlew 自己找到 SDK（机器相关，别提交）
└── app/
    ├── build.gradle.kts
    └── src/
        └── main/
            ├── AndroidManifest.xml
            └── kotlin/
                └── com/example/hello/
                    ├── MainActivity.kt
                    ├── ui/theme/Theme.kt（最小化）
                    └── ui/theme/Color.kt（最小化）
```

### 模板决策依据

| 决策 | 选择 | 理由 |
|---|---|---|
| DSL | Kotlin DSL（`.kts`） | 官方默认，类型安全 |
| version catalog | 用（`gradle/libs.versions.toml`） | 版本集中管理，模板内不重复版本号；AGP 9 官方模板标准做法 |
| buildSrc / convention plugins | 不用 | 单模块模板，复杂度不值 |
| UI | Jetpack Compose | 用户选定；MVP 用最小依赖（activity-compose + compose-bom + material3 + 主题） |
| 图标/启动图 | 不生成 | 最小化；系统默认图标即可运行 |
| Gradle Wrapper | 生成 | 保证"删除 andx 仍可构建" |
| AGP 9 内置 Kotlin | 使用 | 不再应用 `org.jetbrains.kotlin.android` 插件 |

### 各文件要点

- **settings.gradle.kts**：`pluginManagement { repositories { google(); mavenCentral(); gradlePluginPortal() } }`、`dependencyResolutionManagement`、`rootProject.name`、`include(":app")`。仓库地址在启用 `[mirror] maven` 时由 andx 生成（保持"普通项目"：未配置镜像时与官方模板完全一致）。
- **build.gradle.kts（根）**：`plugins { alias(libs.plugins.android.application) apply false; alias(libs.plugins.compose.compiler) apply false }`。
- **app/build.gradle.kts**：`android {}`（namespace、compileSdk、minSdk、targetSdk、`buildFeatures { compose = true }`）、`composeOptions {}` 不再需要（Kotlin 2.x 用 compose 插件）、`dependencies`（BOM + ui + material3 + activity-compose + core-ktx）。
- **AndroidManifest.xml**：仅 `application` + 一个 `activity`（`exported=true`，`LAUNCHER` intent-filter）。
- **gradle.properties**：`org.gradle.jvmargs`、`android.useAndroidX=true`（AGP 9 默认 true，仍显式写出便于阅读）。
- **MainActivity.kt**：`setContent { HelloTheme { ... } }`，显示 "Hello, andx!"。
- **andx.toml**：模板中的版本号与 catalog 中一致，保证"重新生成 = 当前构建所用"。

## 4. andx.toml ↔ Gradle 文件映射

| andx.toml | 写入位置 |
|---|---|
| `project.name` | settings.gradle.kts `rootProject.name` |
| `project.app_id` | app/build.gradle.kts `namespace` + Manifest `package`（仅语义，manifest 不写 package 也行，AGP 用 namespace） |
| `android.compile_sdk` | app/build.gradle.kts `compileSdk` |
| `android.min_sdk` / `target_sdk` | `defaultConfig.minSdk/targetSdk` |
| `agp.version` | libs.versions.toml `agp` + settings 插件别名 |
| `kotlin.version`（可选） | libs.versions.toml `kotlin` + buildscript classpath |
| `compose.enabled` | 是否加入 compose 插件与依赖 |
| `mirror.maven` | settings.gradle.kts 仓库列表 |
| `[signing]` | app/build.gradle.kts `signingConfigs` + `buildTypes.release`（`store_file` 相对项目根，生成为 `rootProject.file(...)`；密码走 `System.getenv`） |

**冲突规则**：andx.toml 是事实源，但**只管辖受管区域**。生成文件中由 andx 维护的片段用 `// andx:managed-begin` / `// andx:managed-end` 注释标记（版本号、SDK levels、signing、仓库列表等映射内容）；`dependencies` 块与其余内容由用户拥有，andx 永不重写。漂移检测不使用哈希注释：受管区域的渲染是 `andx.toml` 的纯函数，`project::managed_drift()` 在构建时重新渲染并与磁盘内容逐字比对（只读，不写文件），因此用户区域的手改不会被误判。`andx build` 发现不一致时报错并提示运行 `andx init --sync`（v0.1.1 起生效）；`--sync` 只重写受管区域，重写前备份原文件（`*.andx-bak`）。

**三种漂移与修复**（v0.1.2 起，`managed_drift()` 返回 `Drifted { path, kind }`）：

| 种类 | 判定 | `andx build` | `andx init --sync` |
|---|---|---|---|
| `Stale` | 受管区域存在但与 `andx.toml` 渲染结果不同 | 报错，退出码 1 | 只重写受管区域，其余字节不动 |
| `MarkersMissing` | 文件存在但 `managed-begin/end` 标记缺失 | 报错，退出码 1 | 用模板重建整个文件；`app/build.gradle.kts` 的 `dependencies` 块从原文件沿用 |
| `Missing` | andx 生成的文件已不存在 | 报错，退出码 1 | 按模板重新生成（无内容可备份，不写 `*.andx-bak`） |

`local.properties` 不属于受管文件：它是机器相关的，andx 只维护 `sdk.dir` 一行（其余键、注释、空行原样保留，重复的 `sdk.dir` 会合并，位置保持在用户写的那一处）。写入时机是 `andx build`/`run` 解析出 SDK 之后，以及 `init`/`--sync` 在 SDK 已安装时；没有 SDK 时不会为了写这一行而触发下载。

为什么需要它：`andx build` 靠注入 `ANDROID_HOME` 定位 SDK，而 Gradle 单独运行时读的正是 `local.properties` 的 `sdk.dir`。没有这个文件，脱离 andx 直接跑 `./gradlew assembleDebug` 会报 `SDK location not found`——"删除 andx 仍可构建"就不成立。注意该值是 andx 管理的那份 SDK（`$ANDX_HOME/toolchains/android-sdk`）或 `ANDROID_HOME` 指向的 SDK；如果连 `~/.andx` 一起删除，需要把它改指向其它 SDK。

重建会先写 `*.andx-bak` 备份，因此手工改动仍可找回。受管文件特指 `settings.gradle.kts`、`build.gradle.kts`、`gradle.properties`、`gradle/libs.versions.toml`、`app/build.gradle.kts` 五个；`AndroidManifest.xml` 与 `MainActivity.kt` 生成一次后归用户所有，删除它们不会被视为漂移（由构建自身报错）。

## 5. Lockfile 决策

**Phase 1 不做 lockfile。** 理由：

1. Gradle 已承担依赖解析：`implementation("...")` 的传递依赖由 Gradle 在构建时解析并缓存于 `~/.gradle`。
2. 项目内可控的版本（AGP/Kotlin/Compose BOM/SDK）全部收敛在 andx.toml + version catalog 中，`andx.toml` + `libs.versions.toml` 共同构成事实上的版本锁定。
3. 真正未锁的是传递依赖快照（`~/.gradle/caches/modules-2`）。但 Gradle 的 dependency verification 与 `gradle dependencies --write-locks` 是官方能力，Phase 3 评估用 **Gradle 官方机制**（dependency verification metadata）实现，而不是自造 `andx.lock` 格式。

## 6. 已有项目导入（`andx init .`）

导入是**增量**操作：andx 只写一个文件 `andx.toml`，不修改其他任何东西。与生成的项目不同，导入后 **Gradle 文件仍是事实源**。

```toml
andx_version = "0.2.0"

# 导入的项目：你的 Gradle 文件是事实源。
[project]
name = "existing_app"
app_id = "com.example.existing"
mode = "imported"
application_module = "app"
```

### 两种项目模式

| | `managed`（默认） | `imported` |
|---|---|---|
| 事实源 | `andx.toml` | 项目自身的 Gradle 文件 |
| 由谁创建 | `andx init <name>` | `andx init .` |
| `andx.toml` 里的版本键 | 有（AGP/Gradle/SDK/JDK） | **无**——每次运行从 Gradle 读取 |
| 漂移检测 | 三种（见 §4） | 永不执行 |
| `andx init --sync` | 重写受管区域 | 拒绝：没有 andx 拥有的内容 |
| release 签名 | `[signing]` → 生成 `signingConfigs` | 沿用你已有的 `signingConfig`；andx 仍然验签 |

managed 项目的 `mode` 不写进文件，因此既有 manifest 不受影响。

### 为什么不把版本抄进 manifest

把 `compileSdk`/AGP 抄进 `andx.toml` 就会制造第二个事实源：用户第一次修改 Gradle 后它就开始悄悄过期。andx 改为每次构建重新读取，因此**改 Gradle 永远不需要 `--sync`**。

### andx 读取什么

| 内容 | 来源 |
|---|---|
| 项目名 | `rootProject.name`，缺失时用目录名 |
| application 模块 | 唯一应用 `com.android.application` 的模块（按 id，或经 version catalog 别名） |
| applicationId | `applicationId`，回退 `namespace` |
| compile/min/target SDK | 模块 `android {}` 块（含 `compileSdkMinor`） |
| AGP | catalog 的 `versions.agp`，或 `id("com.android.application") version "x"` |
| Gradle | `gradle/wrapper/gradle-wrapper.properties` 的 `distributionUrl` |
| Kotlin | `versions.kotlin`（若声明） |

### 支持的子集（以及明确拒绝的情况）

支持：Kotlin DSL、单个 application 模块（目录名任意）、额外的 library 模块、version catalog、静态声明的版本。

以下情况**报错并指出文件**，绝不猜测：

- Groovy DSL（`build.gradle`）；
- 存在多个 `com.android.application` 模块；
- 没有任何 application 模块；
- 必需的版本读不到：`andx build` 停下并说明缺哪个值、该在哪声明。

`[jdk]` 仍由 andx 决定（用哪个 JDK 跑 Gradle）；`[android] build_tools` 保持默认。其余一切以 Gradle 为准。

### 边界

- 没有 `--force`、不覆盖：项目已有 `andx.toml` 时导入直接失败。
- 导入不运行 Gradle、不下载任何东西、不生成 wrapper。
- 把 imported 转换为 managed 故意不做自动处理；需要显式命令（§4 的归属规则）。

## 7. 模板验证（Phase 1 第一步，风险 R1）

写模板生成器之前，先用本设计中的版本组合手工生成一个最小工程并真实构建（`gradle assembleDebug`），验证：

- AGP 9.3 内置 Kotlin 与 `org.jetbrains.kotlin.plugin.compose` 的版本匹配关系；
- catalog 写法与 AGP 9 DSL 兼容；
- 首次构建成功。

验证通过后，把最终确认的文件内容固化为模板常量。若验证失败，回退矩阵：AGP 8.13.x + Gradle 8.14（此时需重新评估 `kotlin-android` 插件方案）。
