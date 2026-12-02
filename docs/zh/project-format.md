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
[project]
name = "hello"                  # 必填，与目录名一致（由 init 生成）
app_id = "com.example.hello"    # 可选，默认 com.example.<name>

[android]
min_sdk = 23                    # 默认 23
target_sdk = 36                 # 默认 = compile_sdk
compile_sdk = 36                # 默认 36

[jdk]
version = "21"                  # 默认 "21"；"system" 表示用系统任意可用版本

[gradle]
version = "9.7.1"               # 默认：与 AGP 兼容的最新稳定版

[agp]
version = "9.3.2"               # 默认：当前稳定版

[kotlin]
# version = "2.4.10"            # 可选。AGP 9 内置 Kotlin，留空用内置版本

[compose]
enabled = true                  # 默认 true（Phase 1 只支持 Compose 模板）
# bom = "2026.08.00"            # 可选，默认当前稳定版

[mirror]                        # 可选；项目级仅允许 maven 镜像（详见 networking.md §7）
# maven = "https://mirror.example.com/maven/google"
# jdk / gradle 镜像属于环境级配置，只能写在全局 config.toml
```

### 字段规则

- **`[gradle] version` / `[agp] version` / `[kotlin] version` 均可省略**：省略时 andx 使用"已内置的兼容组合"（见 toolchain.md 矩阵），保证任意两个版本组合在矩阵内才被允许显式指定。
- 显式指定时 andx 负责校验兼容性（AGP ↔ Gradle ↔ JDK ↔ compileSdk），不匹配给出可执行的修正建议。
- **`[mirror]` 项目级只允许 `maven`**：它被写入生成的 settings.gradle.kts，随项目一起可复现；`jdk`/`gradle` 镜像影响工具链获取，属于环境行为，只允许写在全局配置。项目级出现其他键时报 `ConfigError`。
- `compile_sdk` 改变时，`andx build` 前 andx 自动安装对应 platform 包。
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

**冲突规则**：andx.toml 是事实源。`andx build` 检测到生成文件与 andx.toml 不一致时，报错并提示运行 `andx init --sync`（Phase 1 提供 `--sync` 重新生成；实现时评估"静默重新生成" vs "提示"，倾向提示 + 备份原文件）。

## 5. Lockfile 决策

**Phase 1 不做 lockfile。** 理由：

1. Gradle 已承担依赖解析：`implementation("...")` 的传递依赖由 Gradle 在构建时解析并缓存于 `~/.gradle`。
2. 项目内可控的版本（AGP/Kotlin/Compose BOM/SDK）全部收敛在 andx.toml + version catalog 中，`andx.toml` + `libs.versions.toml` 共同构成事实上的版本锁定。
3. 真正未锁的是传递依赖快照（`~/.gradle/caches/modules-2`）。但 Gradle 的 dependency verification 与 `gradle dependencies --write-locks` 是官方能力，Phase 3 评估用 **Gradle 官方机制**（dependency verification metadata）实现，而不是自造 `andx.lock` 格式。

## 6. 已有项目导入（Phase 2 预留）

- `andx init .`：检测已有 Gradle Android 项目，生成/补齐 andx.toml（从 settings/version catalog 逆向解析版本），不覆盖任何用户文件。
- 版本不一致时仅警告，由用户决定是否同步。

## 7. 模板验证（Phase 1 第一步，风险 R1）

写模板生成器之前，先用本设计中的版本组合手工生成一个最小工程并真实构建（`gradle assembleDebug`），验证：

- AGP 9.3 内置 Kotlin 与 `org.jetbrains.kotlin.plugin.compose` 的版本匹配关系；
- catalog 写法与 AGP 9 DSL 兼容；
- 首次构建成功。

验证通过后，把最终确认的文件内容固化为模板常量。若验证失败，回退矩阵：AGP 8.13.x + Gradle 8.14（此时需重新评估 `kotlin-android` 插件方案）。
