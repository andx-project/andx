# andx 缓存与目录布局设计

> 状态：Phase 0 评审通过（2026-12-02）
> 关联文档：[architecture.md](architecture.md)、[security.md](security.md)、[networking.md](networking.md)

## 1. 设计目标

- 不要求用户设置 `JAVA_HOME` / `ANDROID_HOME` 等环境变量。
- 多项目共享一份工具链与下载缓存，避免重复下载。
- 明确区分：cache（可删、可重建）、用户状态（不可随意删）、版本隔离（可并存、可升级）。
- 所有安装遵循原子协议，任何时刻目录都是完整可用的（见 §5）。

## 2. 目录布局

根目录默认 `~/.andx`，可用环境变量 `ANDX_HOME` 覆盖（全平台一致）。所有路径必须从该根派生，禁止硬编码 `~/.andx`；测试与隔离环境依赖此变量获得 hermetic 布局。

```text
${ANDX_HOME:-~/.andx}/
├── toolchains/                      # 版本隔离的已安装工具（可删，重装成本 = 重新下载）
│   ├── jdk/
│   │   └── 21/                      #   bin/java
│   ├── gradle/
│   │   └── 9.7.1/                   #   bin/gradle
│   └── android-sdk/                 #   SDK 根（ANDROID_HOME 指向这里）
│       ├── cmdline-tools/latest/
│       ├── platform-tools/
│       ├── platforms/android-36/
│       └── build-tools/36.0.0/
├── downloads/                       # 下载归档（可删）
│   └── <sha256(url)[:12]>.part      #   .part 表示未完成/未校验
├── cache/                           # 非工具缓存（可删）
│   ├── metadata/                    #   repository XML、catalog JSON、compat-v1.json 等
│   └── dlcache/                     #   已校验归档的最终位置
├── state/                           # 用户状态（不要随意删）
│   ├── licenses-accepted.json       #   已接受的 SDK license 记录
│   ├── config.toml                  #   全局配置（镜像/代理/离线偏好）
│   └── last-error.log               #   最近一次失败诊断信息
└── tmp/                             # 原子安装的临时区（崩溃后残留可安全删除）
```

> 根目录下**没有** `gradle/`：Gradle 自己的 home 与 `./gradlew` 共用 `~/.gradle`（§7）。旧版本曾把它放在这里，`andx cache clean` 会清理。

## 3. 分类规则

| 目录 | 性质 | 可删除？ | 说明 |
|---|---|---|---|
| `toolchains/` | 安装产物 | 可删，但删后需重装 | 按版本隔离，支持并存与原子升级 |
| `downloads/` | 传输中间态 | 可删 | 断点重试的基础；校验通过后移入 cache |
| `cache/` | 纯缓存 | 可删 | 任何时刻删除都不影响正确性 |
| `state/` | 用户状态 | 不可随意删 | license 接受记录、全局配置；删除会导致重新接受 license |
| `tmp/` | 临时 | 可删 | 崩溃清理目标 |

## 4. 版本隔离与升级

- 所有工具目录带完整版本号：`jdk/21`、`gradle/9.7.1`、`build-tools/36.0.0`。
- **不使用符号链接指向"当前版本"**：避免悬空链接；andx 始终按解析出的具体版本路径执行（resolve 阶段产出确切的绝对路径）。
- 升级 = 安装新版本目录，旧版本保留。`andx jdk uninstall 17` / `andx sdk uninstall ...`（Phase 2）负责清理。
- Android SDK 的特殊性：sdkmanager 自身管理 `platforms/android-36` 等目录，且 `cmdline-tools/latest` 是 sdkmanager 硬性约定的目录名。SDK 的"版本隔离"由 sdkmanager 的包命名承担（`platforms/android-36` 天然并存），andx 不干预其内部布局。

## 5. 原子安装协议

任何工具（JDK/Gradle/cmdline-tools/SDK 组件）的安装一律遵循：

```text
1. 下载到 downloads/<hash>.part
2. 校验 checksum（失败 → 删除 .part，报错/重试）
3. 校验通过 → 移动到 cache/dlcache/<hash>
4. 解压到 tmp/install-<name>-<version>-<pid>/
5. 验证解压产物（bin/java 存在、sdkmanager 可执行等）
6. rename 到目标版本目录（同一目标上的 rename 是原子的）
```

要点：

- 目标目录存在时视为"已安装"，直接跳过（幂等）。
- 解压/验证全部在 `tmp/` 完成，**绝不**向活动安装目录增量写入。
- `rename` 在 POSIX 上为原子操作；Windows 使用 `fs::rename` 的覆盖语义或 `MoveFileEx`（实现时验证，见 roadmap）。
- 每个工具目录持有 fs2 排他锁：防止两个 `andx` 进程同时安装同一版本。

## 6. 并发与锁

- 锁文件位于 `$ANDX_HOME/tmp/<name>.lock`（fs2 排他锁）。
- 锁的粒度 = 具体工具版本（`jdk-21.lock`、`gradle-9.7.1.lock`、`sdk.lock`）。
- 只锁"写"路径（ensure 阶段）；读路径（检测）不锁。

## 7. Gradle 缓存（GRADLE_USER_HOME）的取舍

- **默认复用系统 `~/.gradle`**：Gradle 依赖缓存、daemon、wrapper dists 都在这。理由：
  1. 与其他工具（Android Studio、手动 gradlew）共享，避免重复下载数 GB 依赖；
  2. 生成的项目保持"普通 Gradle 项目"语义；
  3. daemon 复用，构建更快。
- 全局配置提供 `gradle.user_home` 覆盖项（CI、隔离环境使用）。
- 注意：`~/.gradle` 属于**用户状态 + 缓存混合**，andx 不负责清理，doctor 仅检测可用性。
- ✅ **已统一（2026-12-04）**：`andx build`/`run` 注入的 `GRADLE_USER_HOME` 与 `./gradlew` 使用的是同一个 home，按 **`GRADLE_USER_HOME` 环境变量 → `[gradle] user_home` 全局配置 → `~/.gradle`** 的顺序解析；`andx info` 会打印生效值与来源。
  - 环境变量优先是刻意的：只要 shell 里导出了它，`andx build` 与 `./gradlew` 必然一致，不会各自维护一份依赖缓存。
  - 迁移：旧版本把 Gradle 的 home 放在 `$ANDX_HOME/gradle`。该目录已不再使用，`andx cache clean` 会顺带删除（本机实测回收 923 MB）；若 `[gradle] user_home` 恰好指向它，则不删。
  - 可测量的收益：`andx build` 下过的 AGP/Compose 依赖，`./gradlew` 直接复用——在同一台机器上以无网络命名空间运行 `./gradlew assembleDebug` 实测通过（此前需要重新下载约 500 MB、8–16 分钟）。

## 8. 磁盘用量与清理

- `andx cache clean`（v0.2.0 已交付）：清空 `downloads/`、`cache/metadata`、`cache/dlcache` 与 `tmp/`（保留 `tmp/locks`）的**全部内容**，保留 `toolchains/` 与 `state/`，并报告释放的字节数。实现会保留目录骨架，因此清理后布局仍然完整。
  - 策略 A 的兼容矩阵在线缓存位于 `cache/metadata`，可随清理删除。最后一份有效缓存允许过期使用，新文档只有完整校验后才原子替换它；缓存缺失或损坏时始终回退到二进制内置矩阵，不影响默认项目的正确性。同目录的 `compat-v1.attempt` 只是上次刷新失败的标记（用于 1 小时退避），删除后最多让下一次构建多尝试一次。
  - 并发保护：清理前检查 `tmp/locks/*.lock`，若有其他 andx 进程持有锁则直接拒绝（退出码 1），避免删掉别人正在写的 `.part` 或正在解压的 staging。
  - 不做保留期策略：默认清空所有可重建数据，行为可预测。
  - 顺带删除旧版本遗留的 `$ANDX_HOME/gradle`（Gradle 曾经的 home）：它已不再使用，但只有在它不等于当前生效的 Gradle home 时才删（见 §7）。
- ⚠️ 删除**工具链**（`toolchains/gradle/<v>` 等）不在 `cache clean` 范围内，且必须谨慎：若该版本 Gradle daemon 仍在运行，daemon 持有已删除分发的 classpath，后续构建会报 `NoSuchFileException`。未来任何删除工具链的命令都应先 `gradle --stop` 或拒绝删除在用工具链。
- `andx sdk doctor` 可报告 SDK 占用与未使用平台包。
- `andx sdk uninstall <pkg>`（v0.2.0 已交付）：删除指定 platform / build-tools / system image。仅对 **andx 管理的 SDK** 生效（`ANDROID_HOME` 或系统路径下的 SDK 属于用户或 Android Studio，一律拒绝）；`platform-tools` 与 `emulator` 拒绝删除（每次构建与 andx 自身都依赖）；需 `--yes` 确认，执行前打印确切路径与占用大小。
- MVP 不做自动配额管理，但下载前检查剩余磁盘空间，分场景阈值：基础工具链（JDK/Gradle/SDK）剩余 < 5GB 警告；涉及 emulator 系统镜像时 < 10GB 警告。

## 9. 多用户 / 多机器（Phase 3 展望）

- 工具链是用户级共享（`~/.andx`），不打算做系统级安装（不做 `/usr/local/andx`）。
- 可复现性由 andx.toml + 版本固定保证，缓存本身不需要跨机器同步（CI 场景由 CI 缓存机制承担）。
