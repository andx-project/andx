# andx 架构设计

> 状态：Phase 0 评审通过（2026-12-02）
> 关联文档：[toolchain.md](toolchain.md)、[project-format.md](project-format.md)、[cache.md](cache.md)、[networking.md](networking.md)

## 1. 定位

andx 是一个 **orchestration layer（编排层）**，不是 build system。

它管理、配置并调用 Android 官方生态中的既有工具（Gradle、AGP、Kotlin、JDK、Android SDK、adb、emulator），目标是让用户以接近 `python + uv` 的体验完成 Android 开发：

```bash
andx init hello
cd hello
andx run
```

核心原则：

- 不重新实现 Android 生态中的任何组件。
- 隐藏复杂性，而非复制功能。
- 自动发现 + 合理默认值（convention over configuration）。
- 项目配置可复现。
- 生成的项目始终是一个**普通 Gradle 项目**，删除 andx 后仍可用 `./gradlew assembleDebug` 构建。

## 2. 边界

| 组件 | andx 的职责 | andx 不做的 |
|---|---|---|
| Gradle | 管理分发、选择版本、调用 `assembleDebug` 等任务、生成 wrapper | 不实现构建引擎、任务图、依赖解析 |
| AGP | 选择版本并写入生成的项目 | 不实现 DSL、变体、D8/R8 管线 |
| Kotlin | 选择版本；AGP 9 内置 Kotlin 支持（无需再应用 `kotlin-android` 插件） | 不实现编译器 |
| Android SDK | 检测、下载 commandline-tools、自动接受 license、通过 `sdkmanager` 安装平台包 | 不实现 sdkmanager/adb/emulator 本身 |
| JDK | 检测系统 JDK，缺失时下载（Adoptium Temurin） | 不实现 JDK resolver（Phase 1 保持简单） |
| Maven 依赖 | 交给 Gradle 解析；`andx add` 属于 Phase 3 | 不实现 Maven resolver |
| 设备 | `adb devices` 检测、`adb install`、`am start` | 不实现 adb/emulator |

数据流：

```text
User
  ↓
andx（解析 andx.toml → 确保工具链 → 执行）
  ↓
Gradle
  ↓
AGP
  ↓
Kotlin / Java
  ↓
Android SDK
  ↓
APK → adb install → am start
```

## 3. 命令执行的三阶段模型

每条命令的执行统一划分为三个阶段，保证错误处理与自动修复的一致性：

1. **resolve（解析）**：读取 andx.toml / 全局配置 / 命令行参数，确定所需的 JDK、Gradle、SDK 版本。此阶段不产生副作用。
2. **ensure（确保）**：按 [toolchain.md](toolchain.md) 的检测顺序定位各组件；缺失时按配置自动下载安装（可被 `--offline` 或 `--no-install` 禁止）。
3. **execute（执行）**：构造子进程环境（`JAVA_HOME`、`ANDROID_HOME` 等由 andx 注入），调用底层工具，流式透传输出。

## 4. 模块结构

```text
src/
├── main.rs            # 入口，装配错误处理与信号处理
├── error.rs           # 统一错误类型与分类（thiserror，见 §5）
├── cli/               # clap 子命令定义与编排（init/build/run/doctor/info/sdk/jdk）
│   ├── mod.rs
│   ├── init.rs
│   ├── build.rs
│   ├── run.rs
│   ├── doctor.rs
│   ├── info.rs
│   ├── sdk.rs
│   └── jdk.rs
├── config/            # andx.toml 模型与解析（serde + toml）
├── project/           # 项目模板生成、Gradle 文件映射
├── toolchain/         # 统一工具链检测与版本匹配
├── android_sdk/       # sdkmanager/avdmanager/adb 封装、license 处理
├── gradle/            # Gradle 分发管理、调用、wrapper 生成
├── jdk/               # JDK 检测与下载
├── net/               # 统一 Downloader（代理/重试/校验和/缓存）
├── cache/             # ~/.andx 布局与文件锁
├── process/           # 跨平台子进程执行（环境注入、输出透传）
└── ui/                # 终端输出、进度、错误渲染（含退出码）
```

模块依赖方向：`cli → 各功能模块 → net/cache/ui/process`（单向，避免循环依赖）。

## 5. 错误模型

所有错误通过统一的 `andx::error::Error`（thiserror）向上抛，最终由 `ui` 渲染成固定四段式：

1. **发生了什么**（一句话）
2. **为什么**（根因，尽量给出证据：路径、版本号、退出码）
3. **andx 能否自动解决**（`can_fix: bool`）
4. **用户下一步做什么**（具体命令，例如 `andx sdk install platform-36`）

错误分类（决定渲染风格与退出码，详见 [cli-design.md](cli-design.md)）：

- `EnvironmentError`：系统缺组件或版本不符（多数可由 andx 自动修复）
- `NetworkError`：下载失败、超时、校验和不符（提示重试 / 换镜像 / 离线）
- `ConfigError`：andx.toml 解析或语义错误
- `ProjectError`：非 Android 项目、模板冲突、已有文件
- `BuildError`：Gradle/AGP 构建失败（透传日志尾部 + 定位）
- `DeviceError`：无设备、安装失败、启动失败
- `InternalError`：andx 自身 bug（提示升级 / 报告）

## 6. 配置优先级

```text
命令行参数 > 项目 andx.toml > 全局配置 ~/.config/andx/config.toml > 内置默认值
```

- 项目配置与全局配置分开，全局配置只放镜像、代理偏好、离线默认值等环境级设置。
- `andx.toml` 是项目事实源，Gradle 生成文件由它派生（见 [project-format.md](project-format.md)）。

## 7. 跨平台策略

MVP 目标平台为 Linux x86_64，但代码层保持平台无关：

- **路径**：统一用 `directories` crate 解析用户目录，禁止硬编码 `/home`；SDK/JDK 内部路径用 `PathBuf` 拼接。
- **进程**：`std::process::Command`，不依赖 shell 字符串；参数用数组传递（Windows 兼容）。
- **环境变量**：`JAVA_HOME`/`ANDROID_HOME` 等通过 `Command.env()` 注入，不在父进程上持久修改。
- **下载 URL 与工具名**：按平台映射表（os/arch → URL 模板），集中在 `toolchain::platform` 模块。
- **可执行文件扩展名**：`.exe` 后缀通过辅助函数处理，不散落在业务代码中。

Windows/macOS 的差异只影响：下载源 URL、路径约定、进程细节（如 Windows 的 `.bat`/`.exe`、路径分隔符），这些被限制在少量平台抽象中，详见 [roadmap.md](roadmap.md)。

## 8. 与官方工具的边界判定规则

当"要不要自己做某件事"有疑问时，使用以下判定：

1. 官方是否有现成工具/CLI？有 → 调用它，隐藏细节。
2. 官方工具缺少的只是"版本管理/自动发现/参数封装"？→ 那是 andx 的职责。
3. 是否在重新实现 Gradle/Maven/编译器/SDK？→ 立即停止，那是反模式。

## 9. 非目标（MVP 明确不做）

- Android IDE / Android Studio 插件
- 自定义 build system、Maven resolver、Kotlin/Java 编译器
- 自定义 emulator / adb / SDK repository
- 完整依赖 lock resolver（Phase 3 再评估）
