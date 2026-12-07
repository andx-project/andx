# andx 路线图

> 状态：Phase 0 评审通过（2026-12-02）；Phase 1 已发布 v0.1.2；Phase 2 的导入、缓存/SDK 管理、wrapper 分发预置、`--json`、兼容矩阵在线补充与代理注入已交付（最新发布 v0.5.1）
> 关联文档：全部 docs/

## 1. 阶段总览

```text
Phase 0  研究与设计（本文档）
Phase 1  MVP：init → build → run 核心路径
Phase 2  SDK/JDK 管理深化、网络增强
Phase 3  可复现性、lockfile、依赖 UX
```

**执行纪律**：前序阶段未验收不得提前实现后续功能；MVP 只围绕一条路径：`andx init hello && cd hello && andx run`。

## 2. Phase 0 — 研究与设计（已完成）

已完成：

- [x] 在线核实版本矩阵（AGP 9.3.2 / Gradle 9.7.1 / Kotlin 内置 / Compose BOM 2026.08.00 / compileSdk 36）
- [x] AGP 9.0/9.3 release notes 关键结论（内置 Kotlin、Gradle ≥9.5、新 DSL）
- [x] 8 份设计文档（本文档集）
- [x] 评审结论（2026-12-02），见下
- [x] **Phase 1 步骤 1 前置实验已完成（2026-12-02）**：版本矩阵已按官方元数据实测核实（AGP 9.5.3 / Gradle 9.9.3 / 内置 Kotlin 2.2.10 / Compose BOM 2026.11.01 / compileSdk 37.2 / minSdk 24 / build-tools 37.0.0），并用真实构建验证：手工最小 Compose 工程 `assembleDebug` **成功**，产出 `app-debug.apk`（12.8 MB），`aapt dump badging` 正确解析 launcher Activity。详见 toolchain.md §1 与下方"实验结论"。

评审结论：

1. **Gradle Wrapper**：采纳 toolchain.md §5.2 方案——andx 管理 Gradle 分发，项目内生成标准 wrapper（指向 `services.gradle.org`）。满足"删除 andx 仍可 `./gradlew` 构建"。
2. **`[mirror]` / `[proxy]` 作用域**：`[proxy]` 仅允许全局配置（环境级属性）；`[mirror]` 拆分——`maven` 允许项目级（写入生成的 settings.gradle.kts，随项目可复现），`jdk`/`gradle` 仅允许全局配置（工具链获取属于环境行为）。详见 networking.md §7、project-format.md §2。
3. **文案语言**：跟随终端 locale（`LANG=zh*` → 中文，否则英文），英文为默认。实现成本仅一张字符串表。
4. **版本矩阵时效**：矩阵为 2026-08 快照，Phase 1 前置实验第一步必须按官方元数据重新核实，再固化模板常量。
5. **`ANDX_HOME`**：全平台支持环境变量覆盖 `~/.andx` 根目录，默认 `~/.andx`；测试依赖此变量构造 hermetic 环境（详见 cache.md §2）。

第二轮评审（2026-12-02）追加结论：

6. **andx 分发**：Phase 1 提供最小发布——GitHub Releases 静态 musl 二进制 + install.sh（curl 安装、强制 sha256 校验）；GPG/cosign 签名留 Phase 3（见 security.md §8）。
7. **emulator 提前到 Phase 1**：`andx emulator list/create/start`（avdmanager 封装 + system-image 安装 + 等待 boot）进入 Phase 1，保证"干净机器"验收成立；`andx run` 无设备时交互引导创建/启动模拟器。
8. **`--release` 保留**：andx.toml 增加 `[signing]` 节支持用户 keystore（密码只走环境变量）；未配置时 `andx build --release` 报错，不静默降级 debug 签名（见 project-format.md §2）。
9. **sync 策略**：生成文件用 `// andx:managed-begin/end` 标记受管区域，`init --sync` 只重写受管区域；`dependencies` 块完全归用户（见 project-format.md §4）。
10. **多设备**：恰好一台设备时自动安装；多台列出并提示 `--device <serial>`，退出码 1。
11. **启动方式**：`andx run` 用 `aapt dump badging` 解析 launcher Activity，不硬编码 MainActivity。
12. **license 合规**：首次自动接受 SDK license 前交互确认一次（`--yes` 跳过），确认后记录 licenses-accepted.json（见 security.md §7）。
13. **项目名规范化**：init 时小写化、`-`→`_` 后派生 app_id；仍非法（如数字开头）报错并给出合法建议名（见 project-format.md §2）。
14. **maven 镜像**：必须同时覆盖 google / mavenCentral / gradlePluginPortal，配置时校验并对不覆盖者给出警告（见 networking.md §7）。
15. **断点续传**：Phase 1 Downloader 支持 HTTP Range 续传（emulator 镜像 1GB+ 场景必需，见 networking.md §3）。
16. **兼容矩阵**：AGP↔Gradle↔JDK 兼容数据 Phase 1 硬编码于代码并注明快照日期；在线元数据 Phase 2 再评估。（Phase 2 结论：采用策略 A 并已交付，见 §4 与 toolchain.md §1.1）
17. **磁盘阈值**：基础工具链剩余 < 5GB 警告；涉及 emulator 系统镜像时 < 10GB 警告（见 cache.md §8）。
18. **容器化 e2e**：Phase 1 步骤 13 增加 Docker 干净环境 e2e（install→init→build→run；无 KVM 环境降级为仅 build）。

### 步骤 1 实验结论（影响实现的关键事实）

| # | 事实 | 对实现的影响 |
|---|---|---|
| E1 | androidx 强制 compileSdk ≥ 37（compose-ui 1.13 要求 ≥ 37.1） | 默认 compileSdk 从 36 改为 **37.2** |
| E2 | Android 启用 minor API 版本，平台包为 `platforms;android-37.2`，无 `android-37` | andx.toml 引入别名类型 `ApiLevel`（整数或 `37.2`），写入 Gradle 时展开 `compileSdk` + `compileSdkMinor` |
| E3 | Compose Material3 1.5.0 要求 minSdk ≥ 24 | 默认 minSdk 从 23 改为 **24** |
| E4 | AGP 9.5.3 内置 KGP **2.2.10**（读 AGP POM 得出） | compose 插件版本固定为 2.2.10；风险 R1 关闭 |
| E5 | cmdline-tools 23.0 中 `sdkmanager` **已废弃**，替代为 `android sdk`，且首次运行需可写 `$HOME` | SDK 层需封装 `android sdk` 与 `sdkmanager` 双路径，并注入 `ANDROID_USER_HOME` |
| E6 | 旧 cmdline-tools(12.0) 无法拉取远程 manifest | andx 必须自带 23.0，不能复用系统安装 |
| E7 | SDK 仓库清单版本已到 `repository2-4.xml`；cmdline-tools 仅有 **sha1** | 元数据 URL 与校验算法按此调整 |
| E8 | AGP 用 Java `user.home` 定位 `~/.android/debug.keystore`，不读 `$HOME` | andx 注入 `ANDROID_SDK_HOME`（实验证明有效）；debug keystore 位置需纳入 doctor/缓存设计 |
| E10 | AGP 9.5.3 默认 build-tools 是 **36.0.0**（非 compileSdk 37 推导出的 37.0.0） | 默认 build-tools 改为 36.0.0，避免每次新环境多下载约 60 MB |
| E9 | Gradle 需要可写 `GRADLE_USER_HOME` 才能解出 native 库 | 与 cache.md §7 一致：默认复用 `~/.gradle`，隔离环境用配置覆盖 |

## 3. Phase 1 — MVP（实现顺序）

| 步骤 | 交付物 | 验收 |
|---|---|---|
| 1 | ✅ **前置实验（R1）已完成**：矩阵已核实并按真实构建修正；模板文件已固化为常量（`.p1exp/proj/hello`） | ✅ `gradle assembleDebug` 成功；内置 KGP = 2.2.10；compose 插件 2.2.10 |
| 2 | CLI 骨架（clap）+ 错误模型 + ui 模块 + 退出码 | `andx --help`、错误四段式渲染 |
| 3 | andx.toml 解析 + 默认值 | 配置解析单元测试 |
| 4 | cache 布局 + `ANDX_HOME` 覆盖 + 文件锁 | 布局测试、锁冲突测试 |
| 5 | Downloader（代理/重试/Range 续传/校验/离线/缓存） | mock 服务器单测（含续传） |
| 6 | JDK 检测与安装（Adoptium） | 本机（已有 JDK 17）检测通过；21 下载安装通过 |
| 7 | SDK 引导安装 + license（首次交互确认）+ sdkmanager 组件 | `platform-tools`/`platform-36`/`build-tools;36.0.0`/`emulator`/`system-images;android-36;google_apis;x86_64` 装好 |
| 8 | Gradle 分发 + 模板生成（受管区域标记）+ wrapper | `andx init hello` 产物可 `./gradlew assembleDebug` |
| 9 | `andx build`（含 `--release` + `[signing]`） | 端到端产出 debug APK；配置签名后产出已签名 release APK，未配置时 `--release` 报错 |
| 10 | `andx run`（adb install + aapt 解析 launcher + am start） | 单设备端到端；多设备列出并提示 `--device`；无设备交互引导创建模拟器 |
| 11 | `andx emulator list/create/start`（avdmanager 封装、KVM 检测、boot 等待） | KVM 容器内 create→start→run 端到端 |
| 12 | `andx doctor` / `info` / `sdk list` | 报告格式符合 cli-design.md |
| 13 | 测试补齐 + Docker 干净环境 e2e | 覆盖 AGENTS.md 失败场景；stub + `ANDX_HOME` hermetic；e2e 跑 install→init→build→run（无 KVM 降级为仅 build） |
| 14 | 发布：GitHub Actions 构建 musl 静态二进制 + install.sh | 干净容器内 `curl/install andx` 成功且 sha256 校验生效 |

依赖关系（允许并行）：步骤 2-5 相互独立，可并行推进；步骤 6 依赖 4+5；步骤 7 依赖 6（sdkmanager 需要 `JAVA_HOME`）；步骤 8 依赖 5+6+7；步骤 11 依赖 7；步骤 14 依赖 2。按依赖图推进，不强制线性。

### 实现进度（2026-12-02 本轮结束）

| 步骤 | 状态 | 证据 |
|---|---|---|
| 1 前置实验 | ✅ | 真实构建成功；矩阵已修正（见 toolchain.md §1、E1–E9） |
| 2 CLI/错误模型 | ✅ | `andx --help`；四段式错误；退出码 0/1/2/3/4 |
| 3 andx.toml | ✅ | 模型/默认值/校验/兼容矩阵/项目名规范化，含 float 写法 |
| 4 cache 布局 | ✅ | `ANDX_HOME` 覆盖、目录派生、fs2 排他锁、staging 清理 |
| 5 Downloader | ✅ | 代理/重试/Range 续传/sha1+sha256/离线/TTL；本地 mock server 测试 |
| 6 JDK | ✅ | 检测（JAVA_HOME/PATH/常见路径/andx）+ Adoptium 原子安装 |
| 7 SDK | ✅ | cmdline-tools 引导（sha1 校验）、license 预写、组件安装、`android sdk`/`sdkmanager` 双路径 |
| 8 Gradle+模板 | ✅ | 分发校验（sidecar sha256）、受管区域模板、wrapper 生成 |
| 9 `andx build` | ✅ | 端到端产出 `app-debug.apk`（12.8 MB）；`--release` 已实测：临时 keystore → `app-release.apk` → `apksigner verify` 通过（v2 签名，证书 DN 与 keystore 一致） |
| 10 `andx run` | ✅ | **已在真实模拟器上端到端验证**：install → aapt 解析 launcher → am start，截图确认 "Hello, andx!" 渲染 |
| 11 `andx emulator` | ✅ | **已实测**：create（自动装 system-image）、start（KVM、48s 引导完成、无显示时自动 `-no-window`） |
| 12 doctor/info/sdk | ✅ | `andx doctor` PASS 输出与 TARGET.md §6 一致 |
| 12 测试 | ✅ | 255 个单元测试 + 29 个 CLI 集成测试（`tests/cli.rs`，`ANDX_HOME`/`HOME` 隔离） |
| 13 容器 e2e | ✅ | podman 干净 Debian 容器内跑通完整路径（6m25s）：静态二进制 → doctor 可行动报错 → init → SDK 引导（cmdline-tools + platform 37.2 + build-tools）→ `BUILD SUCCESSFUL` → APK 12834668 字节。脚本支持 `ANDX_BASE_IMAGE`/`ANDX_APT_MIRROR` 适配镜像站 |；**已纳入 CI**：`cold-e2e` 工作流在 push/每周定时/手动触发时，用无缓存挂载的干净 Debian 容器重跑 `doctor → init → build`（GitHub runner 无可用 KVM，`run` 步骤显式跳过并说明），2026-12-03 首次运行 5 分钟内通过
| 14 发布管道 | ✅ | **已发布 v0.1.0 → v0.1.1 → v0.1.2**（最新 v0.1.2：x86_64 7,325,784 字节 / aarch64 7,046,840 字节 + `.sha256`，发布后 smoke 自动安装并走完签名 release 构建）。v0.1.0：GitHub Actions 构建 x86_64 + aarch64 静态 musl 二进制（7,297,608 / 6,970,960 字节）并附 `.sha256`；README 的 `curl \| sh` 一行命令实测安装成功，随后从零 `~/.andx` 冷启动 `andx init hello` + `andx build` 产出 12,834,668 字节 APK |

### 已知限制（诚实记录）

已在 2026-12-02 复审中消除：`andx run` 的模拟器路径（已在 KVM 上实测）、musl 静态二进制（已实际构建并安装验证）、容器 e2e（已在 podman 上执行）。

已在 2026-12-02 二次复审中消除：`andx run --yes` 的"无设备 → 建 AVD → 启动 → 安装 → 启动应用"全自动分支（已实测，从零状态跑通）。

仍存在的限制：

1. **未验证真实企业代理**：代理/重试/续传由本地 mock server 覆盖，未在真实代理后跑过。
2. **macOS / Windows 完全未验证**：所有实测均在 Linux x86_64。
3. **首次 `andx run` 需下载约 1 GB** 系统镜像（`system-images;android-36;google_apis;x86_64`）；容器 e2e 中因网络较慢未包含这一步。
4. **容器 e2e 使用了挂载缓存**：为控制时长挂载了已验证的下载缓存与 Gradle 缓存（容器本身仍无 SDK、无 Gradle 安装、无用户配置）。完全冷网络的变体见脚本默认行为。
5. **完全冷容器 e2e 已跑通（2026-12-03 实测）**：无任何缓存挂载的干净 Debian 容器内，静态 musl 二进制完成 `doctor → init → build → run`：从零安装 cmdline-tools、platform 37.2、build-tools 36.0.0、platform-tools，`BUILD SUCCESSFUL`，APK 12,834,668 字节；随后自动创建 AVD、下载系统镜像、KVM 启动模拟器、安装并在 `emulator-5554` 上启动 `MainActivity`，`e2e passed`。唯一的环境适配是 `[mirror] gradle` 指向 `https://mirrors.cloud.tencent.com/gradle`（本机到 `services.gradle.org → GitHub` 的重定向链路实测约 48–55 KB/s）。该轮暴露并修复了三个真实缺陷：wrapper 的 URL 二次校验误报失败、镜像路径映射不支持扁平布局（导致静默回退到慢的官方源）、模拟器输出被丢弃导致 `exit 127` 无从解释（容器镜像也因此补装了模拟器运行库）。

### 复审中修复的真实缺陷（容器/KVM 环境下才暴露）

| 缺陷 | 现象 | 修复 |
|---|---|---|
| build-tools 路径拼接错误 | `andx run` 报 `aapt is not available` | build-tools 的可执行文件在版本目录下而非 `bin/`，改为直接解析并回退 aapt2 |
| AVD 位置不一致 | `andx emulator list` 看不到刚创建的 AVD | avdmanager/emulator 用 JVM `user.home` 定位 AVD，`list`/`start` 未注入 `ANDROID_USER_HOME` |
| 无显示环境启动失败 | headless/SSH 下模拟器立即退出 | 无 `DISPLAY`/`WAYLAND_DISPLAY` 时自动加 `-no-window` |
| 设备状态竞态 | 刚断开的设备仍被 `adb devices` 列出，安装报 "device offline" | 安装前用 `adb get-state` 复核设备可用性 |
| stdout/stderr 交错 | `andx doctor` 报告中警告出现在无关行之后 | 写 stderr 前先 flush stdout |
| build-tools 重复下载 | andx 装 37.0.0，AGP 仍下载 36.0.0 | 默认改为 AGP 自身的 36.0.0 |

**端到端验证（本轮实测）**：

```text
$ andx init hello
✓ created .../hello (8 files)
app id: com.example.hello
compileSdk 37.2 / minSdk 24
✓ Gradle wrapper generated

$ cd hello && andx build
BUILD SUCCESSFUL in 4m 14s
✓ built .../app/build/outputs/apk/debug/app-debug.apk
```

退出码实测：`doctor`=0、`run`（无设备）=1、`build --release`（未配签名）=1、非项目目录 `build`=1。

### v0.1.1 发布路径加固（2026-12-03）

v0.1.0 发布后首次用真实 keystore 跑 `andx build --release`，暴露了三个连在一起的缺陷——**签名配置存在，构建却报成功，产物是未签名 APK**：

| 缺陷 | 现象 | 修复 |
|---|---|---|
| 受管区域漂移未检测 | `andx init` 之后才加 `[signing]`，`app/build.gradle.kts` 里根本没有 `signingConfigs`，`andx build` 照常构建 | `project::managed_drift()` 只读比对受管区域与 `andx.toml`；`andx build` 发现漂移即报错并提示 `andx init --sync`（project-format.md §4 的既定要求，此前未实现） |
| 未签名 APK 被视为成功 | 旧逻辑按文件名判断签名，未签名产物可被当作成功；验收时更复现出「未签名字节放在 `app-release.apk`，构建仍返回退出码 0」 | release 构建改为**用 build-tools 的 `apksigner verify` 真实验签**：文件名只用于定位，通过验签才返回；本次构建新写出的 `-unsigned.apk` 直接判失败 |
| keystore 路径按 `app/` 解析 | 按文档把 `store_file` 写成相对项目根的路径，构建失败：`Keystore file '.../app/release.keystore' not found` | 生成的 `signingConfig` 改用 `rootProject.file(...)`，锚定项目根 |

另有一处**偶发的 CI 失败**（约 5% 概率）被压测定位：`jdk::install` 的测试与 CI 上都会出现 `Text file busy (os error 26)`。原因是 `execve` 在目标文件仍被某个进程以写方式打开时返回 ETXTBSY——多线程测试里 fork 与写文件交错，真实场景则是两个 andx 进程共享 `~/.andx` 时一个在解压、一个在执行。进程层现在对 ETXTBSY 做最多 8 次指数退避重试，压测 60 轮 0 失败。

顺带修掉的体验问题：

- `[signing]` 的 keystore 缺失、密码环境变量未设置，原先都会落到 Gradle 堆栈末尾；现在构建前就给出四段式错误（含 `export ...` 的具体命令）。
- `andx sdk install 37.2` 原本按 API 号推导出 `build-tools;37.0.0`，而 `andx build` 用的是 AGP 自己的 `36.0.0`，导致 AGP 事后又下一遍；现在两处共用 `package::build_packages_for()`，`sdk install` 也装 36.0.0 并在输出里说明。

验收证据：

```text
$ andx build --release          # 受管区域过期
✗ the project files are out of date with andx.toml
  Next step: andx init --sync
[exit 1]

$ andx init --sync && andx build --release
✓ built .../app-release.apk
[exit 0]

$ apksigner verify --print-certs app-release.apk
Verifies
Verified using v2 scheme (APK Signature Scheme v2): true
Signer #1 certificate DN: CN=andx Test, O=andx, C=CN
```

测试：215 单元 + 16 CLI（新增漂移检测、未签名产物拒绝、keystore/密码缺失、`sdk install` 与 `build` 包集一致性等用例）。

补充说明（同轮验收后追加）：

- 校验方式由「看文件名」升级为「`apksigner verify` 权威判定」。同时按构建开始时间区分本次产物，避免上一次的已签名 APK 掩盖本次的未签名构建。
- 验收复现记录：把未签名字节放到 `app-release.apk`（Gradle 判定 up-to-date 时不会被覆盖），旧逻辑返回退出码 0，而 `apksigner` 对该文件报 `DOES NOT VERIFY`；修复后同一场景退出码 3 并给出原因。
- `andx emulator create/start` 两条直接 `spawn` 路径也接入了 ETXTBSY 重试。

### v0.1.2 同步边界收尾（2026-12-03）

v0.1.1 遗留的两个漂移缺口在本轮关闭：andx 现在能识别**受管标记被删**与**受管文件被删**，并由 `andx init --sync` 修复。`project::managed_drift()` 的返回值从 `Vec<PathBuf>` 升级为 `Vec<Drifted { path, kind }>`，`kind` 区分 `Stale` / `MarkersMissing` / `Missing`，构建报错会逐条说明是哪种问题（例如 `app/build.gradle.kts lost its andx:managed-begin/end markers`）。

| 场景 | 旧行为 | 新行为 |
|---|---|---|
| `[signing]` 等配置改动导致区域过期 | 报错 | 报错（不变） |
| 手工删除 `managed-begin/end` 标记 | 检测不到，`sync` 是 no-op | 报 `MarkersMissing`；`sync` 用模板重建文件，`dependencies` 块从原文件沿用，先写 `*.andx-bak` |
| 删除 `gradle.properties` 等受管文件 | 检测不到 | 报 `Missing`；`sync` 按模板重新生成（无内容可备份，不写 bak） |

`AndroidManifest.xml` 与 `MainActivity.kt` 生成后归用户所有，删除它们不算漂移，由构建自身报错——这一点在 project-format.md §4 中明确写出，避免 andx 覆盖用户代码。

同轮修掉的另一个既有缺陷：**`init --sync` 从不更新 `andx.toml` 里的 `andx_version`**。该字段只在 `init` 时写入，而 `andx build` 用它判断模板是否过期，于是老项目会陷入死循环——构建提示 `run andx init --sync`，用户照做后提示依然存在。现在 `--sync` 会刷新它，并且**只原地改这一行**（`config::set_andx_version`），不重新序列化整个文件，用户的注释与格式一字不动；`config::save` 那样整文件重写会把注释全丢掉。

验收证据（真实项目，非 mock）：

```text
$ rm gradle.properties && andx init --sync
updated gradle.properties
✓ 1 file(s) updated          # 与原生成文件逐字节一致（diff 为空）

$ # 删掉 app/build.gradle.kts 的标记行，并加一个用户依赖
$ andx build
✗ the project files are out of date with andx.toml
  Why: app/build.gradle.kts lost its andx:managed-begin/end markers
  andx can fix this automatically: yes (rewrites the managed regions, restores deleted ones and keeps your own code)
  Next step: andx init --sync
[exit 1]

$ andx init --sync && grep -c 'andx:managed-' app/build.gradle.kts
2                            # 标记回来了
$ grep okhttp app/build.gradle.kts
    implementation("com.squareup.okhttp3:okhttp:5.0.0")   # 用户依赖保留
```

`andx_version` 刷新（模拟老项目，`andx.toml` 里带用户注释）：

```text
$ andx build
! this project was generated by andx 0.0.9 (current 0.1.1)
run `andx init --sync` to refresh the managed configuration

$ andx init --sync
andx_version = "0.1.1" in andx.toml
✓ project files are already up to date

$ andx build            # 提示消失，循环关闭
```

`andx.toml` 的 diff 只有版本那一行，`# my own note` 原样保留。

测试：228 单元 + 20 CLI（新增「删除受管文件后 build 报错」「删除标记后 build 报错」「sync 还原被删文件」「sync 还原标记并保留 dependencies」「sync 刷新 andx_version 且保留注释」等用例）。

### v0.2.0 `andx init .` 导入已有项目（2026-12-03）

Phase 2 的第一项：让 andx 接管**执行**，而不是接管项目文件。

关键设计决定是引入 `mode`：`managed`（`andx init <name>` 生成，andx 拥有受管区域）与 `imported`（`andx init .` 导入，Gradle 仍是事实源）。导入只写一个文件，且**不把版本抄进 manifest**——否则用户第一次改 Gradle，manifest 就开始悄悄过期。构建时重新读取，因此改 Gradle 永远不需要 `--sync`。

| 行为 | managed | imported |
|---|---|---|
| 漂移检测 | 三种（见 v0.1.2 节） | 不执行 |
| `init --sync` | 重写受管区域 | 没有受管内容 |
| release 签名提示 | 指向 `andx.toml` | 指向项目自己的 `signingConfig` |

真实项目验证（`app` 模块改名为 `mobile`，删除原有 `andx.toml` 模拟已有项目）：

```text
$ andx init .
✓ imported /tmp/…/hello (…/andx.toml)
application module: mobile
app id: com.example.hello
compileSdk 37.2
AGP 9.5.3
Gradle 9.9.3
mode: imported (your Gradle files are not modified)
✓ next step: andx build

$ andx build
BUILD SUCCESSFUL in 15m 52s
✓ built …/mobile/build/outputs/apk/debug/mobile-debug.apk
```

这轮实测暴露了两个自身缺陷，都已修复：

| 缺陷 | 现象 | 修复 |
|---|---|---|
| 单行 DSL 块读不到 | `android { compileSdk = 36 }` 写在一行时探测失败 | `assignment()` 改为全文按整词搜索键 + `=`，不再要求键在行首 |
| `versionCode` 被当成插件版本 | `plugin_version()` 用 `find("version")` 命中 `versionCode`，会把 AGP 读成 `Code` | 只接受 `version "x"` / `version("x")`，其余一律跳过 |
| APK 路径写死 `app` | AGP 按**模块名**命名产物，`mobile` 模块产出 `mobile-debug.apk` | `debug_apk()/release_apk()` 按模块派生（`lib:core` → `lib/core/…/core-debug.apk`） |

另发现一个与 Phase 2 后续命令相关的真实风险：删除 `toolchains/gradle/<v>` 时若该版本 Gradle daemon 仍在运行，daemon 持有已删分发的 classpath，下一次构建会报 `NoSuchFileException`。已记入下方 Phase 2 清单，`cache clean`/`sdk uninstall` 必须先停 daemon。

### v0.2.0 缓存与 SDK 删除（2026-12-03）

Phase 2 的日常管理部分。两条命令的共同原则：**只删自己拥有的东西，并且在并发时拒绝。**

| 命令 | 作用范围 | 拒绝的情况 |
|---|---|---|
| `andx cache clean` | `downloads/`、`cache/metadata`、`cache/dlcache`、`tmp/` 的**内容**；保留 `toolchains/`、`state/`、`tmp/locks` | 有 andx 进程持锁（退出码 1） |
| `andx sdk uninstall <pkg>` | 单个 platform / build-tools / system image 目录 | 非 andx 管理的 SDK（`ANDROID_HOME`、系统路径）；`platform-tools` / `emulator`；未加 `--yes` |

设计取舍：

- **不做保留期策略**：缓存按定义可重建（cache.md §3），默认清空全部内容，行为可预测，也不会出现“清完还剩一堆”。
- **保留目录骨架**：清理后重新 `ensure_layout`，避免下一条命令因目录缺失而报错。
- **并发保护**落成可复用的 `AndxHome::active_locks()`：用 `try_lock_exclusive` 探测每个锁文件，持有者存在即拒绝。这同时是未来任何删除类命令的护栏。
- **`sdk uninstall` 不删除共享包**：`platform-tools` 与 `emulator` 是所有构建和 andx 自身的前提，删除后 `doctor`、`run` 都会坏，因此直接拒绝并说明原因。
- 删除前打印**确切路径与占用大小**，把不可撤销的操作暴露在用户眼前。

真实命令输出：

```text
$ andx cache clean
cache root: /home/user/.andx
✓ removed 3 entries (412.7 MB)
kept: toolchains/ and state/

$ andx sdk uninstall 36
SDK root: /home/user/.andx/toolchains/android-sdk
remove:   …/platforms/android-36
size:     81.4 MB
✗ confirm removing Android platform 36
  Why: this deletes the package directory and cannot be undone
  andx can fix this automatically: runs the removal without asking
  Next step: andx sdk uninstall 36 --yes
[exit 1]
```

测试：255 单元 + 29 CLI（新增缓存清理、锁占用拒绝、包名解析、非 andx SDK 拒绝、共享包拒绝、未安装包幂等）。

### wrapper 分发预置（2026-12-04）

Phase 2 的最后一项体验缺口：`andx build` 用 andx 管理的 Gradle，项目里的 `./gradlew` 却会重新下载同一份分发包——网络差或离线时表现为「andx 能构建、`./gradlew` 卡住」。

实现只做一件事：把已校验的压缩包放到 wrapper 自己查找的位置，其余交给 Gradle。

| 决定 | 理由 |
|---|---|
| 只放 zip，不写 `.ok`、不解压 | 解压、标记、加锁都是 Gradle 的职责；andx 中途被打断时，wrapper 不会把半成品当成已完成的安装 |
| 路径 `<GRADLE_USER_HOME>/wrapper/dists/gradle-<v>-bin/<MD5-base36(URL)>/` | 这是 `PathAssembler` 的命名规则，用机器上真实的目录 `gradle-8.9-bin/90cnw93cvbtalezasaz0blq0a` 反查确认 |
| 同文件系统用硬链接 | 压缩包 135 MB，实测与 `cache/dlcache/` 共享 inode，额外占用 0 字节；跨设备才退化为原子复制 |
| 目标 home 取 `GRADLE_USER_HOME` 或 `~/.gradle` | `./gradlew` 不认识 `andx.toml`，只有环境变量与用户主目录能决定它的 home |
| 失败只警告，`--sync` 也尽力预置 | 走到这一步项目已经可用，预置只是优化；已有项目无需重建即可受益 |

验收证据：

```text
$ andx init hello
✓ Gradle wrapper generated
✓ pre-placed Gradle 9.9.3 for ./gradlew

$ ls ~/.gradle/wrapper/dists/gradle-9.9.3-bin/*/
gradle-9.9.3-bin.zip          # 链接数 2，与 cache/dlcache 同一 inode

$ unshare -n ./gradlew --version     # 无网络、无 DNS
Gradle 9.9.3 … exit 0

$ unshare -n ./gradlew --version     # 同一工程，不预置
org.gradle.wrapper.Install.forceFetch … exit 1
```

顺带发现一处文档与实现的分歧：`andx build` 注入的 `GRADLE_USER_HOME` 是 `$ANDX_HOME/gradle`，因此 `./gradlew` 与 `andx build` 只共享**分发**，不共享依赖缓存（`~/.andx/gradle` 实测 923 MB，切换后需重新下载 AGP/Compose 依赖）。已作为已知差距记入 cache.md §7，并在下一节关闭。

测试：265 单元 + 29 CLI。

### Gradle home 统一（2026-12-04）

写预置文档时核对 cache.md §7，发现设计早就写明了、实现却没跟上：中英两版文档与 toolchain.md §5.3 都说"默认复用 `~/.gradle`"，`GlobalConfig::gradle_user_home()` 也一直存在，**但没有任何调用方**——`Environment::env_pairs()` 注入的是 `$ANDX_HOME/gradle`。

后果可测量：`~/.andx/gradle` 923 MB、`~/.gradle` 489 MB，两份互不相干；`andx build` 之后改跑 `./gradlew` 要重新下载约 500 MB 依赖（冷启动 8–16 分钟）。上一轮的预置只解决了其中 135 MB 的分发包。

解析顺序定为 **`GRADLE_USER_HOME` 环境变量 → `[gradle] user_home` → `~/.gradle`**：

- 环境变量优先是刻意的：只要 shell 里导出了它，`andx build` 与 `./gradlew` 必然指向同一份缓存。这条不变量比"配置文件永远最高优先级"更值钱。
- `[gradle] user_home` 因此是"环境没设时的兜底"，适合把 home 固定在配置里。
- `andx info` 打印生效值与来源（`GRADLE_USER_HOME` / `[gradle] user_home` / `default`），不用猜到底用了哪个。

迁移与回收：

```text
$ andx cache clean
✓ removed 3 entries and the old andx Gradle cache (1.1 GB)
kept: toolchains/ and state/
Gradle now uses /home/rwen/.gradle for every build, shared with ./gradlew
```

`cache clean` 会删除旧版遗留的 `$ANDX_HOME/gradle`，但**仅当它不等于当前生效的 Gradle home**——有人把 `[gradle] user_home` 指向那里时不删。本机实测回收 923 MB。

验收（真实构建，非 mock）：

```text
default 规则：HOME=/home/rwen/probe-home andx build --offline
              → /home/rwen/probe-home/.gradle/{caches,daemon,native,notifications}
env 规则：    GRADLE_USER_HOME=/home/rwen/probe-env-gradle andx build --offline
              → /home/rwen/probe-env-gradle/… 同样出现
旧 home：     ~/.andx/gradle 的 mtime 仍是 2026-12-03（未被触碰）
```

测试：269 单元 + 30 CLI（新增解析优先级 3 例、旧 home 回收与"在用则不删"各 1 例、`andx info` 报告来源 1 例）。

### `--json` 结构化输出（2026-12-04）

Phase 2 的第二项：让脚本可靠消费 andx。难点不在打印 JSON，而在**保证 stdout 只有一份文档**。

三个会让文档失效的地方，逐个处理：

| 风险 | 处理 |
|---|---|
| Gradle 任务日志直接写 stdout（`run_inherit`） | `--json` 下改为「管道 + 转发线程」，子进程 stdout 全部进 stderr；实测 `andx --json build` 的 stdout 恰好一行 |
| 人类可读的 `✓ / info` 行也在 stdout | `Ui` 在 json 模式直接不打印它们（进度、警告仍在 stderr） |
| 命令失败时只打印错误文本 | 失败也输出文档：`ok:false` + `error{kind,summary,why,fixable,fix,hint,exit_code}`，退出码不变 |

`doctor` 被重构成「先记录成数据，再渲染成文本」：每一行是 `{name,status,detail}`，所以文本与 JSON 不可能各说各话。失败时文档仍带 `data.checks`，脚本既知道失败也知道**哪几行**失败。

```text
$ andx --json info
{"command":"info","data":{"andx_home":"/home/user/.andx",…,"gradle_home":"/home/user/.gradle","gradle_home_source":"default"},"ok":true,"schema":1}

$ andx --json doctor --no-install        # 无 SDK
{"command":"doctor","data":{"checks":[…],"passed":false,"problems":["sdk"]},"error":{"exit_code":1,"kind":"environment",…},"ok":false,"schema":1}
[exit 1]
```

约定：`schema` 只在破坏性变更时递增；`command` 是顶层命令名；成功带 `data`、失败带 `error`，失败时 `data` 可缺省。尚未定义载荷的命令返回 `data:{}`，但结构化错误对它们同样生效。

测试：271 单元 + 34 CLI（新增单文档、`doctor` 失败仍带检查、stdout 无人类文本、失败文档四段式等用例）。

### `local.properties`：让 `./gradlew` 自己找到 SDK（2026-12-04）

上一轮验收无网络 `./gradlew assembleDebug` 时撞到的第一个错误不是依赖，而是：

```text
> SDK location not found. Define ANDROID_HOME or set sdk.dir at …/local.properties
```

`andx build` 靠注入 `ANDROID_HOME` 定位 SDK，Gradle 单独运行时读的却是 `local.properties` 的 `sdk.dir`。文件不存在，"删除 andx 仍可构建"就只对了一半。

实现只维护一行：

| 决定 | 理由 |
|---|---|
| 只写 `sdk.dir`，其余（注释、`ndk.dir`、空行）逐字保留 | 这是用户/Android Studio 的文件，andx 只是在里面记一个路径 |
| 值已匹配就不重写 | 反复构建不该改动 mtime；`--sync` 连跑两次实测文件未变 |
| 首次出现的位置保持不变，重复的 `sdk.dir` 合并 | Gradle 只认一行，残留的行只会误导人 |
| 值按 Java properties 转义（`\`、`:`） | Windows 的 `C:\Users\…\Sdk` 不转义会解析错 |
| 只在 SDK 已可用时写 | 创建项目不该为了写一行而下载 SDK |
| 写入失败只警告 | 此时项目已可构建，这是便利而非前提 |

SDK 选择逻辑也顺手统一了：`init` 原先用 `android_sdk::detect()` 的**第一个候选**（可能是 `~/Android/Sdk`），而 `andx build` 用的是 `ANDROID_HOME` 或 andx 管理的那份（`select()` 的排序不同）。现在两者共用 `toolchain::sdk_root()`，写进 `local.properties` 的必然是构建真正使用的那份——否则 wrapper 会用另一份 SDK，问题更隐蔽。

验收（真实构建，非 mock）：

```text
$ andx init hello            # SDK 已装
sdk.dir:    /home/rwen/.andx/toolchains/android-sdk (local.properties)

$ rm local.properties && env -u ANDROID_HOME ./gradlew assembleDebug
> SDK location not found …                              # 反证：确实需要这个文件

$ andx build                 # 恢复 sdk.dir，保留用户原有的 ndk.dir 与注释
$ env -u ANDROID_HOME ./gradlew assembleDebug
BUILD SUCCESSFUL in 1s

$ unshare -n … ./gradlew assembleDebug    # 无网络、无 ANDROID_HOME
BUILD SUCCESSFUL in 13s
```

测试：281 单元 + 34 CLI（新增 10 个 `local.properties` 用例：创建、保留用户键、原地替换、幂等、Windows 转义、无末尾换行、冒号写法、`sdk.dir.extra` 不被误认、重复合并、SDK 迁移后跟随）。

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

状态标注（2026-12-03 核对，避免重复实现）：

- ✅ 已在 Phase 1 交付：`andx sdk update`、`andx jdk uninstall`、镜像主机替换与回退（含 `strict_mirror`）、SOCKS5 代理解析
- ✅ `andx sdk uninstall <pkg>`（仅 andx 管理的 SDK；拒绝 platform-tools/emulator；需确认）
- ✅ `andx cache clean`（清空缓存内容、保留 `toolchains/` 与 `state/`；有活跃锁时拒绝）
  - ⚠️ 仍适用（本轮实测发现）：删除 `toolchains/gradle/<v>` 时若该版本的 Gradle **daemon 仍在运行**，后续构建会因 daemon 持有已删除分发的 classpath 而报 `NoSuchFileException: …/gradle-runtime-api-info-<v>.jar`。删除类命令必须先停掉对应 daemon（`gradle --stop`）或拒绝删除正在使用的工具链。
- ✅ `andx init .` 导入已有项目（生成 6 行 `andx.toml`，Gradle 仍是事实源；本轮交付）
- ✅ wrapper dists 预置（`andx init`/`--sync` 把已校验分发放进 wrapper 的 home；离线 `./gradlew` 实测通过）
- ✅ **`./gradlew` 缺少 SDK 定位**（2026-12-04 验收发现，同日修复）：`andx init` 不写 `local.properties`，`andx build` 靠注入 `ANDROID_HOME` 才能定位 SDK。因此脱离 andx 直接跑 `./gradlew assembleDebug` 会报 `SDK location not found`——与"删除 andx 仍可独立构建"的承诺仍有差距。建议在 `andx build`/`--sync` 解析出 SDK 后写入 `local.properties` 的 `sdk.dir`（保留用户其它键），init 时若 SDK 已存在也写，避免为了写文件而触发下载。
- ✅ `--json` 结构化输出（`info`/`doctor`/`build`/`jdk list`/`sdk list`/`emulator list` 有载荷；所有命令都有结构化错误；stdout 保证单文档）
- ✅ 兼容矩阵在线补充元数据（**策略 A，2026-12-04 交付**）：保留内置已验证基线；已知组合零网络，只有超出内置覆盖范围的显式 AGP/Gradle 版本才按需查询固定 URL；失败按「有效缓存 → 固定 URL（10s、单次）→ 过期缓存 → 内置基线」降级，失败后 1 小时内退避。远程数据不覆盖已知行、不改变模板默认版本。同时修掉两处缺陷：未知 AGP 曾跳过 Gradle/JDK 独立约束；字符串前缀匹配曾让 `9.50.0` 命中 `9.5`。`doctor` 现在也会把无法解析的 `andx.toml` 报为失败项（此前当成“不是项目”略过，问题因此隐形）。`andx build`/`run` 与 `doctor` 共用同一校验，`doctor --json` 暴露 `source`/`snapshot`/`stale`。详见 toolchain.md §1.1（评审结论 16 的 Phase 2 复核结果）
- ✅ **`doctor` 对导入项目校验的是默认版本**（2026-12-04 修复，v0.4.0）：`andx init .` 写出的 `andx.toml` 不记录版本，Gradle 文件才是事实源；`build` 每次都重新读取，`doctor` 却一直校验默认值（9.5.3/9.9.3），于是报告了一个项目根本不用的组合。现在 doctor 复用 `effective_manifest`，并顺带修正了其中的提示语：Gradle/JDK 的修法改为引用规则自身的下限/上限（在线规则可能要求高于默认值的版本），compileSdk 超限时提示改为降低 `compile_sdk` 而不是安装一个旧平台。读不出真实版本时报告为失败项，而不是静默回退到默认值。
- ✅ **首次安装 JDK 必然失败**（2026-12-04 用户报障，同日修复，v0.4.2）：两个缺陷叠在一起，都只在"机器上没有任何 JDK"时才暴露。①`extract_auto` 按文件名后缀判断归档格式，而下载到的归档存放在 `cache/dlcache/<hash>`（没有扩展名），于是解压前就失败——`unsupported archive format: fa348fb24ac7b275`；已改为按魔数判定（`PK\x03\x04`、`1f 8b`），未知格式会打印实际读到的首字节。②修好①之后立刻撞上第二个：解压器**一律拒绝**符号链接/硬链接，而 Temurin tarball 里有 `legal/<module>/ADDITIONAL_LICENSE_INFO -> ../../LICENSE` 这类链接；现在只拒绝越界目标，链接延后到普通条目全部解压完成再创建（security.md §4）。这个路径能一路活到 v0.4.0，是因为 e2e 镜像预装了 `openjdk-21-jdk-headless`——**CI 从未走过 JDK 下载路径**；镜像已移除该包，cold-e2e 现在必须让 andx 自己装出 JDK（脚本断言 `toolchains/jdk/*/bin/java` 存在），否则失败。
- ✅ cold-e2e 失败信息对外可见（v0.4.2）：工作流日志需要带鉴权的 token（公开 API 返回 403），失败原因只有仓库成员看得到。现在把容器输出的尾部作为 `::error` **注解**发布——注解是公开的，这一轮正是靠它定位到"拒绝符号链接"。
- ✅ 下载进度不再刷屏（v0.4.1）：终端上单行原地刷新（`JDK 21: 47% (94/198 MB)`）；非终端（CI、管道、重定向）只在开始与完成各打印一行。此前每 10% 一行，一个 200 MB 的 JDK 会刷 11 行，且首行与后续行的标签不一致（`JDK 21 (OpenJDK21U-….tar.gz): 0%` 紧跟 `JDK 21: 0%`）。
- ✅ **代理只到 andx 自己为止**（2026-12-07 修复）：`[proxy]`/`*_PROXY` 原先只作用于 andx 的 HTTP 客户端，于是 `andx build` 时 Gradle 拉 AGP/Compose 依赖仍直连并失败。实测确认 Gradle **完全不读** `HTTP(S)_PROXY`（导出后依赖解析照样直连成功），只认 JVM 系统属性；因此把生效代理以 `-Dhttps.proxyHost`/`-D…nonProxyHosts` 注入每次 Gradle 调用（含 `andx init` 的 `gradle wrapper`），凭据走 `GRADLE_OPTS` 以免进入 argv/日志；同时把 `HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY` 导出给子进程，`android sdk` 也因此走同一条代理。`no_proxy` 会转成 Java 的 `|` 分隔 + `*.` 通配写法（端口后缀被去掉、CIDR 被丢弃，已写入文档）。`andx info`/`doctor` 显示生效代理与来源，并隐去凭据。遗留：旧版 `sdkmanager`（Java，无注入点）与手动运行的 `./gradlew`（需自己配 `gradle.properties`）。
- ⬜ **下载没有读超时**（2026-12-04 验证时发现）：HTTP 客户端设的是 `timeout(None)`，对端静默挂住连接时会永久等待——实测 Adoptium 限速后 `.part` 停止增长而进程不退出（只能手动 kill）。reqwest 的 blocking API 不暴露 `read_timeout`，需要「每轮尝试总时限 + 续传」，或把传输放进带看门狗的工作线程。属于网络层语义改动，单独评估，不与本次 hotfix 混发。
- ✅ **`compileSdk = 37` 装了一个不存在的平台**（2026-12-07 真实使用报障，同日修复）：三个缺陷叠在一个症状后面——`andx build` 与 `andx sdk install 37` 都只报 `the SDK CLI reported success but Android platform 37 is still missing`。①版本被翻译成 `platforms;android-37`，而这个包已经不存在：从 API 37 起基座平台本身就带 minor（`android-37.0`、`-37.1`、`-37.2`），AGP 把 `compileSdk = 37` 解析成哈希串 `android-37.0`——逐个层级构建、读 AGP 的 `Failed to find target with hash string ...` 实测（34/35/36 不带点，`36.1`，`37 → 37.0`，`38 → 38.0`；`android-36.0` 从未发布过）。名字现在按这条规则生成（`MINOR_VERSIONED_API_LEVEL`），并有测试钉住。②`android sdk` 找不到包时会打印 `Package platforms/android-37 not found.` 却返回 **0**，退出码因此什么都证明不了，文案又把原因藏住了；现在先查目录，再把 CLI 原文（缩进在原因列下）如实带出来。③`doctor` 曾显示 `✓ Platform android-37.2`——已装目录里字典序最后的一个——紧接着就是 `! SDK components missing Android platform 37`，读起来自相矛盾；有项目时该行改为显示 AGP 要找的平台，并把已装的作为上下文列出（v0.5.1）。
- ⬜ **AAR metadata 失败原样交给 AGP**（2026-12-07）：项目声明的 `compileSdk` 低于依赖要求时（例如 `compileSdk = 37` 而 compose-ui 1.13.0 要求 ≥ 37.1），会停在 `checkDebugAarMetadata`。AGP 的文案给了补救值，但修改跨两处——`andx.toml` 的 `compile_sdk` 与受管区块。建议：识别该失败并打印确切修改与 `andx init --sync`。
- ⬜ 真实企业代理环境验证（当前只有本地 mock server 覆盖）

## 5. Phase 3 — 可复现性与依赖 UX

- Gradle dependency verification（`gradle dependencies --write-locks` + metadata）作为官方 lockfile 机制接入，决策记录在 project-format.md §5
- `andx add <dependency>`（写 version catalog + app 依赖块）
- 依赖冲突报告（调用 Gradle 报告，不自行解析）
- 发布管道：安装脚本与二进制签名（GPG/cosign；Phase 1 已有 sha256 校验的 install.sh）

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
| R1 | ~~AGP 9 内置 Kotlin / compose 插件版本匹配细节未知~~ **已关闭** | — | 实测：AGP 9.5.3 内置 KGP 2.2.10，compose 插件 2.2.10，构建成功 |
| R2 | 首次构建下载量数 GB、耗时长 | 验收体验差 | 进度显示、缓存复用、重试；验收机预缓存 |
| R3 | SDK license 哈希、cmdline-tools checksum 来源细节 | 自动接受可能失效 | 实现时以真实工具输出核实（security.md §10） |
| R4 | 无设备时 `andx run` 无路可走 | MVP 验收卡住 | emulator 已提前到 Phase 1：`andx run` 无设备时交互引导创建/启动模拟器；无 KVM 等 emulator 不可用环境输出设备选项指引并以退出码 1 结束（不阻塞、不算失败） |
| R5 | 网络环境无法直连 Google | 下载失败 | 镜像机制 Phase 1 就位（networking.md §7） |
