# andx 路线图

> 状态：Phase 0 评审通过（2026-12-02）
> 关联文档：全部 docs/

## 1. 阶段总览

```text
Phase 0  研究与设计（本文档）
Phase 1  MVP：init → build → run 核心路径
Phase 2  SDK/JDK 管理深化、网络增强、emulator 基础
Phase 3  可复现性、lockfile、依赖 UX
```

**执行纪律**：前序阶段未验收不得提前实现后续功能；MVP 只围绕一条路径：`andx init hello && cd hello && andx run`。

## 2. Phase 0 — 研究与设计（当前）

已完成：

- [x] 在线核实版本矩阵（AGP 9.3.2 / Gradle 9.7.1 / Kotlin 内置 / Compose BOM 2026.08.00 / compileSdk 36）
- [x] AGP 9.0/9.3 release notes 关键结论（内置 Kotlin、Gradle ≥9.5、新 DSL）
- [x] 8 份设计文档（本文档集）
- [x] 评审结论（2026-12-02），见下

评审结论：

1. **Gradle Wrapper**：采纳 toolchain.md §5.2 方案——andx 管理 Gradle 分发，项目内生成标准 wrapper（指向 `services.gradle.org`）。满足"删除 andx 仍可 `./gradlew` 构建"。
2. **`[mirror]` / `[proxy]` 作用域**：`[proxy]` 仅允许全局配置（环境级属性）；`[mirror]` 拆分——`maven` 允许项目级（写入生成的 settings.gradle.kts，随项目可复现），`jdk`/`gradle` 仅允许全局配置（工具链获取属于环境行为）。详见 networking.md §7、project-format.md §2。
3. **文案语言**：跟随终端 locale（`LANG=zh*` → 中文，否则英文），英文为默认。实现成本仅一张字符串表。
4. **版本矩阵时效**：矩阵为 2026-08 快照，Phase 1 前置实验第一步必须按官方元数据重新核实，再固化模板常量。
5. **`ANDX_HOME`**：全平台支持环境变量覆盖 `~/.andx` 根目录，默认 `~/.andx`；测试依赖此变量构造 hermetic 环境（详见 cache.md §2）。

## 3. Phase 1 — MVP（实现顺序）

| 步骤 | 交付物 | 验收 |
|---|---|---|
| 1 | **前置实验（R1）**：先按官方元数据重新核实版本矩阵；再用本机现有 JDK + SDK 手工生成最小 Compose 工程并真实构建（一次性，不进产品路径） | `gradle assembleDebug` 成功；确认内置 KGP 与 compose 插件版本；模板文件内容固化为常量 |
| 2 | CLI 骨架（clap）+ 错误模型 + ui 模块 + 退出码 | `andx --help`、错误四段式渲染 |
| 3 | andx.toml 解析 + 默认值 | 配置解析单元测试 |
| 4 | cache 布局 + `ANDX_HOME` 覆盖 + 文件锁 | 布局测试、锁冲突测试 |
| 5 | Downloader（代理/重试/校验/离线/缓存） | mock 服务器单测 |
| 6 | JDK 检测与安装（Adoptium） | 本机（已有 JDK 17）检测通过；21 下载安装通过 |
| 7 | SDK 引导安装 + license + sdkmanager 组件 | `platform-tools`/`platform-36`/`build-tools;36.0.0` 装好 |
| 8 | Gradle 分发 + 模板生成 + wrapper | `andx init hello` 产物可 `./gradlew assembleDebug` |
| 9 | `andx build` | 端到端产出 debug APK |
| 10 | `andx run`（adb install + am start） | 有设备/模拟器时端到端 |
| 11 | `andx doctor` / `info` / `sdk list` | 报告格式符合 cli-design.md |
| 12 | 测试补齐：unit + integration + CLI tests | 覆盖 AGENTS.md 列出的失败场景；toolchain 检测用假 `java`/`sdkmanager`/`adb` stub + `ANDX_HOME` 指向临时目录构造 hermetic 环境 |

依赖关系（允许并行）：步骤 2-5 相互独立，可并行推进；步骤 6 依赖 4+5；步骤 7 依赖 6（sdkmanager 需要 `JAVA_HOME`）；步骤 8 依赖 5+6+7。按依赖图推进，不强制线性。

### MVP 验收标准（干净 Linux 机器，无需 Android Studio）

```bash
curl/install andx
andx doctor        # 全绿或可修复
andx init hello
cd hello
andx build         # 产出 APK
andx run           # 安装并启动
```

## 4. Phase 2 — 管理深化

- `andx sdk update` / `uninstall`、`andx jdk uninstall`
- 镜像回退、SOCKS5 完善、`--json` 结构化输出
- `andx emulator list/create/start`（avdmanager 封装；要求宿主机 KVM）
- `andx init .` 导入已有项目（逆向生成 andx.toml）
- `andx cache clean`
- wrapper dists 预置（避免 `./gradlew` 重复下载）
- `run` 无设备时自动引导创建模拟器

## 5. Phase 3 — 可复现性与依赖 UX

- Gradle dependency verification（`gradle dependencies --write-locks` + metadata）作为官方 lockfile 机制接入，决策记录在 project-format.md §5
- `andx add <dependency>`（写 version catalog + app 依赖块）
- 依赖冲突报告（调用 Gradle 报告，不自行解析）
- 发布管道：签名 + checksum 的安装脚本

## 6. 与 Google `android` CLI 的边界

- Google `android` CLI 提供：项目模板生成、AVD 管理、SDK 组件查看、官方文档/技能安装。
- andx 的立场：
  - **复用**其底层官方工具（sdkmanager/avdmanager/adb），不绕过；
  - 项目模板以 Android 官方结构与 AGP 9 官方模板语义为准，但不复制其完整脚手架（Room/Hilt/Nav 等对 MVP 过重）；
  - 不依赖 `android` CLI 的私有行为，只依赖公开文档化接口。
- 明确不做：集成到 `android` CLI 内、成为它的插件。

## 7. macOS / Windows 扩展要点

| 维度 | macOS | Windows |
|---|---|---|
| 下载源 | JDK: darwin/x64+arm64；SDK: commandlinetools-mac | JDK: windows/x64；SDK: commandlinetools-win |
| 路径 | 无特殊（`directories`） | Program Files、`%LOCALAPPDATA%\andx`（尊重 ANDX_HOME） |
| 进程 | 同 POSIX | `.exe` 后缀、`cmd /c` 仅用于无直接 API 的场景 |
| 工具链约定 | 同 | Android Studio 安装路径扫描（`%LOCALAPPDATA%\Android\Sdk`） |
| 特殊问题 | arm64 SDK 兼容、Apple Silicon JDK | 路径大小写、长路径（`\\?\` 前缀）、防病毒扫描性能 |

架构约束（architecture.md §7）保证这些差异只在平台抽象层出现。

## 8. 风险清单

| # | 风险 | 影响 | 缓解 |
|---|---|---|---|
| R1 | AGP 9 内置 Kotlin / compose 插件版本匹配细节未知 | 模板可能失败 | Phase 1 第 1 步真实构建验证；失败回退 AGP 8.13.x + Gradle 8.14 |
| R2 | 首次构建下载量数 GB、耗时长 | 验收体验差 | 进度显示、缓存复用、重试；验收机预缓存 |
| R3 | SDK license 哈希、cmdline-tools checksum 来源细节 | 自动接受可能失效 | 实现时以真实工具输出核实（security.md §10） |
| R4 | 无设备时 `andx run` 无路可走 | MVP 验收卡住 | MVP 验收环境必须预置可用模拟器或真机；`andx run` 无设备时输出设备选项指引并以退出码 1 结束（不阻塞、不算失败）；emulator 支持在 Phase 2 前段实现 |
| R5 | 网络环境无法直连 Google | 下载失败 | 镜像机制 Phase 1 就位（networking.md §7） |
