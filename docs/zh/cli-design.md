# andx CLI 设计

> 状态：Phase 0 评审通过（2026-12-02）
> 关联文档：[architecture.md](architecture.md)

## 1. 原则

- **convention over configuration**：`andx init hello`、`andx build`、`andx run` 全部零交互。
- 命令少、默认值合理、错误可行动（actionable）。
- 输出稳定可脚本化：进度走 stderr，结果走 stdout；颜色只在 TTY 下启用。

## 2. 命令树

```text
andx
├── init [name]        创建新项目；`init .` 导入当前目录已有的 Android 项目
│   └── --sync         按 andx.toml 重新生成 Gradle 文件（managed 项目专用）
├── build              构建 debug APK
│   └── --release      构建 release
├── run                构建 + 安装 + 启动（默认 debug）
│   └── --device <serial>  指定设备（多设备时必需）
├── doctor             环境与项目健康检查
├── info               打印 andx 版本、缓存目录、配置来源
├── sdk
│   ├── list           列出已安装/可用 SDK 组件
│   ├── install <api>  安装 platform、build-tools、platform-tools（build-tools 取 AGP 默认版本，非 `<api>.0.0`）
│   ├── uninstall <pkg> 删除已安装的 platform / build-tools / system image（仅 andx 管理的 SDK，需确认）
│   ├── update         更新已安装组件
│   └── doctor         SDK 完整性检查（licenses、关键组件）
├── cache
│   └── clean          删除 downloads/、cache/、tmp/ 内容与旧版遗留的 gradle/；保留 toolchains/ 与 state/
├── jdk
│   ├── list           列出可用/已安装 JDK
│   ├── install <v>    安装指定版本 JDK
│   └── uninstall <v>  卸载（Phase 2）
└── emulator
    ├── list           列出 AVD
    ├── create <name>  创建 AVD（自动安装 system-image，检测 KVM）
    └── start <name>   启动并等待 boot 完成
```

通用全局选项：

```text
--offline           禁止网络
--verbose / -v      详细日志（透传子进程输出）
--no-install        不自动安装缺失组件，直接报错
--color <auto|always|never>
--yes / -y          自动接受所有提示
```

## 3. 各命令默认行为

| 命令 | 默认行为 |
|---|---|
| `init hello` | 在当前目录创建 `hello/`；模板 + `andx.toml` + `gradle wrapper`，并把已校验的 Gradle 分发放进 wrapper 的 home（`./gradlew` 因此不再下载）；若目标已存在且非空 → 报错（除非 `--force`，Phase 2） |
| `build` | `assembleDebug`；自动确保 JDK/SDK/Gradle，并把 SDK 路径写进 `local.properties` 的 `sdk.dir`（让 `./gradlew` 脱离 andx 也能定位 SDK）；APK 输出路径打印到 stdout（按约定路径 `app/build/outputs/apk/debug/app-debug.apk` 定位，不解析 Gradle 输出）；`--release` 需要 andx.toml `[signing]` 配置（见 project-format.md §2），未配置时报错而非静默降级；产物必须通过 build-tools 的 `apksigner verify`，未签名即失败 |
| `run` | 构建后按同一约定路径定位 APK；恰好一台设备 → `adb install -r` + `aapt dump badging` 解析 launcher Activity + `am start`；多台设备 → 列出设备并提示 `--device <serial>`，退出码 1；无设备 → 交互引导创建/启动模拟器（`--yes` 自动创建默认 AVD），emulator 不可用（无 KVM）时打印设备选项并退出码 1 |
| `doctor` | 按 toolchain.md §7 检查表逐项报告；缺失项附修复命令；最后输出整体 PASS/FAIL 摘要 |
| `info` | 版本、`ANDX_HOME`（或默认 `~/.andx`）位置、生效配置来源（项目/全局/默认）、关键路径；含实际生效的 Gradle home 及其来源（环境变量/配置/默认） |

## 4. 错误消息规范

任何错误输出必须包含四要素：

```text
✗ 发生了什么：Android SDK platform-36 未安装
  为什么：andx.toml 声明 compileSdk = 36，但 SDK 中不存在 platforms/android-36
  andx 可以自动修复：是（需要下载约 60 MB）
  下一步：运行 andx build（自动安装）或 andx sdk install 36
```

格式细则：

- 第一行 `✗ <一句话>`；后续行缩进两个空格。
- "为什么"尽量带证据（路径、版本号、命令退出码）。
- "andx 可以自动修复"永远是显式的是/否 + 修复动作简述。
- "下一步"给出**可复制粘贴的命令**。
- 成功路径输出 `✓ 完成 ...` 一行到 stdout；进度与警告到 stderr。

## 5. 退出码

| 码 | 含义 | 典型场景 |
|---|---|---|
| 0 | 成功 | 一切正常 |
| 1 | 用户可解决的环境/配置错误 | 缺 SDK、版本不兼容、无设备 |
| 2 | 需要升级或修复 andx | 内部错误、已修复的 bug 触发 |
| 3 | 构建失败（Gradle 返回非零） | compile error、依赖解析失败 |
| 4 | 网络失败（且重试/镜像均失败） | 离线且无缓存、代理失效 |
| 130 | 用户中断（SIGINT） | Ctrl-C |

脚本可通过退出码区分错误类别；`--json`（§10）为脚本化提供结构化结果与错误。

## 6. 输出规范

- **stdout**：机器可读结果（APK 路径、版本号、列表）。禁止进度条/动画。
- **stderr**：进度、警告、错误、透传的子进程输出。
- 进度格式：`[1/4] 检查 JDK...` → `[2/4] 下载 Gradle 9.7.1 (128 MB)...`；长下载显示百分比。
- 颜色：仅 TTY 且非 `--color never`；成功绿、警告黄、错误红。
- 透传子进程输出：默认只透传 stderr 的尾部（失败时给出最后 N 行 + 完整日志路径 `~/.andx/state/last-error.log`）；`--verbose` 全量透传。

## 7. 交互策略

- **零交互为默认**：所有自动安装/接受动作默认执行（`andx build` 首次运行会自动下载 SDK）。
- 仅以下情况才询问（且都可被 `--yes` 绕过）：
  - 磁盘空间不足的确认（首次大下载前）
  - 覆盖已存在文件（`init --sync` 场景）
  - 首次接受 Android SDK license（交互确认一次，确认后由 andx 预写哈希文件自动处理后续安装，见 security.md §7）
- 帮助文本：每个子命令 2-3 行说明 + 示例，不罗列底层工具知识。

## 8. 文案语言

- 用户可见文案跟随**终端 locale**：`LANG=zh*` → 中文，否则英文（Phase 1 先实现英文 + 中文两套表，locale 探测为简单判断）。
- 代码注释与文档：中英双语（仓库规范）。

## 9. 后续版本演进（不阻塞 MVP）

- `andx add <dependency>`（Phase 3，写 version catalog + app/build.gradle.kts）
- `andx run --variant`


## 10. `--json` 输出（2026-12-04 交付）

`--json` 下 stdout 只承载**一份** JSON 文档，进度、警告与人类可读的错误块仍在 stderr。

```json
{"schema":1,"command":"build","ok":true,"data":{"apk":"/…/app-debug.apk","release":false}}
{"schema":1,"command":"sdk","ok":false,"error":{"kind":"environment","summary":"no Android SDK found","why":"…","fixable":true,"fix":"installs the SDK command-line tools automatically","hint":"andx build","exit_code":1}}
```

约定：

- `schema` 是文档布局版本，只有破坏性变更才递增，新增字段不递增。
- `command` 是**顶层**命令名（`sdk`，不是 `sdk list`）。
- 成功带 `data`，失败带 `error`；退出码与人类模式完全一致，脚本可以只看其中一个。
- 失败时也可能带 `data`（`doctor` 会附上逐项检查），解析时必须允许缺省。
- 子进程输出（Gradle 任务日志等）在 `--json` 下转发到 stderr，绝不污染 stdout。实测 `andx --json build` 的 stdout 恰好一行且可直接被 JSON 解析。

各命令的 `data` 载荷：

| 命令 | `data` |
|---|---|
| `info` | `version`、`andx_home`、`toolchains`、`cache`、`state`、`gradle_home`、`gradle_home_source`（`GRADLE_USER_HOME`/`[gradle] user_home`/`default`）、`proxy`（可空：`url`、`scheme`、`origin` 为 `environment`/`config`、`no_proxy`、`ca_cert`）、`project`（可空） |
| `doctor` | `passed`、`problems`、`checks[]{name,status,detail}`（`status` 为 `ok`/`warn`/`info`）、`compatibility`：`verified`，加 `source`（`builtin`/`cache`/`network`）、`snapshot`、`stale`、`unknown[]`；组合被拒时只有 `verified: false` 与 `violation`（拒绝可能来自任一来来源，具体在人类输出的 why 行里）、`proxy`（与 `info` 同形，直连为 `null`） |
| `build` | `apk`、`release` |
| `jdk list` | `jdks[]{major,version,source,home}` |
| `sdk list` | `sdks[]{label,root,platforms,build_tools,platform_tools,emulator,system_images,cli}` |
| `emulator list` | `avds[]{name,target}` |
| 其余命令 | `{}`：尚未定义载荷，但结构化**错误**对它们同样生效 |

`doctor` 的每一行都先被记录成数据再渲染，所以文本与 JSON 不可能各说各话。
