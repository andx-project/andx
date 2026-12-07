# andx 安全设计

> 状态：Phase 0 评审通过（2026-12-02）
> 关联文档：[networking.md](networking.md)、[cache.md](cache.md)

## 1. 威胁模型

| 威胁 | 攻击路径 | 防护 |
|---|---|---|
| 下载内容被篡改 | 中间人 / 恶意镜像 / DNS 劫持 | HTTPS + 独立来源的 checksum |
| 安装损坏的组件 | 断网中断、磁盘错误 | 归档校验 + 解压后验证 |
| 安装包被覆盖/部分写入 | 崩溃、并发 | 原子安装协议（cache.md §5） |
| 解压路径穿越（zip slip） | 恶意 zip 归档 | 解压时拒绝 `..` 与绝对路径 |
| 供应链投毒 | 依赖的 crate 或下载源被替换 | 依赖最小化、锁定源、校验和 |
| 兼容元数据被篡改或损坏 | 错误拦截/放行版本组合，或诱导下载攻击者内容 | 数据专用 schema、内置已知行不可覆盖、禁止下载 URL/命令、大小与字段校验、原子缓存、内置基线兜底 |

## 2. 传输安全

- 所有工具链下载强制 **HTTPS**；`http://` 一律拒绝（测试除外，需显式 `insecure` 配置）。
- TLS 使用 rustls + webpki-roots（内置 Mozilla 根 + 系统根），不受发行版证书管理影响。
- 企业环境自定义 CA：全局配置 `[proxy] ca_cert` 支持。

## 3. Checksum 策略

| 下载物 | checksum | 与下载源的独立性 |
|---|---|---|
| JDK (Adoptium) | sha256，来自 `v3/assets` JSON | 同一主机，但 JSON 与二进制端点独立（API 层） |
| Gradle | sha256 旁挂文件 | 与 zip 同源分发，标准做法 |
| cmdline-tools | repository2-3.xml 中的 checksum | 与 zip 同源仓库（repository XML 独立于 zip 文件本身） |
| SDK 组件 | sdkmanager 自带 | 信任 sdkmanager 官方行为 |

- 强制校验：缺失 checksum 时**拒绝安装**并报 `NetworkError`（宁可不装，不可装错）。
- 校验失败：删除 `.part`，按 networking.md 重试策略重试 1 次后报错。

## 4. 归档解压安全

- 支持的归档：`.zip`（SDK/JDK/Gradle 官方均为 zip；JDK 另有 `.tar.gz` 可作备选）。
- **格式按内容判定，不按文件名**：已校验的归档存放在 `cache/dlcache/<hash>`，没有扩展名。曾按后缀分派，导致所有需要下载的 JDK 安装在解压前就失败（`unsupported archive format: fa348fb24ac7b275`）；现在读取魔数（`PK\x03\x04`/`1f 8b`），未知格式的错误会打印实际首字节。
- 解压实现（`zip` crate）逐条目检查：
  - 路径规范化后不得包含 `..` 前缀或绝对路径前缀；
  - 总大小上限保护（防 zip bomb，按组件类型设定阈值，如 2× 期望大小）。
- **链接的处理**（2026-12-04 修正）：此前**一律拒绝**任何符号链接/硬链接，与本节原意（只拒绝"指向解压目录之外"）不符，后果是官方 JDK tarball 装不上——Temurin 里有 `legal/<module>/ADDITIONAL_LICENSE_INFO -> ../../LICENSE` 这类链接。现在的规则：
  - 目标必须是相对路径，且逐段解析后仍位于解压目录内（允许 `..`，只要不越界）；
  - 所有链接在**全部普通条目解压完成后**才创建，因此归档无法用自己创建目录链接把后续条目写穿出去——这也是"文本校验 + 延后创建"足以替代复杂解析的原因；
  - 绝对路径目标、越界的 `..`、以及 zip 内的链接（Windows 创建符号链接需要额外权限）仍然拒绝。
- 解压到 `$ANDX_HOME/tmp/` 下的新目录，**不覆盖**已有内容。

## 5. 原子安装协议

严格遵循 cache.md §5 六步流程：

```text
download(.part) → verify → promote(cache/dlcache) → extract(tmp/) → validate → rename(target)
```

- `validate` 步骤因组件而异：
  - JDK：`bin/java -version` 可执行且输出符合预期 major 版本
  - Gradle：`bin/gradle --version` 可执行
  - cmdline-tools：`cmdline-tools/latest/bin/sdkmanager` 存在且可执行
- rename 前对文件做 `fsync`（数据落盘后再切目录），防止断电导致目录结构不一致。

## 5.1 构建产物校验

- `andx build --release` 在报告成功前调用 build-tools 的 `apksigner verify` 校验产物签名。文件名不作为证据：未签名文件即使叫 `app-release.apk` 也会被拒绝。
- 本次构建新写出的 `*-unsigned.apk` 直接判失败，避免上一次的已签名产物掩盖本次未签名构建。
- 校验工具来自已安装的 build-tools（与 AGP 使用的版本一致），不联网、不下载额外组件。

## 6. 权限与文件属性

- 解压后显式设置可执行位（`bin/java`、`bin/gradle`、`sdkmanager`、`adb` 等）；zip 常丢失 exec 位。
- 工具链目录权限：`755`；license 与 state 目录：`700`。
- 安装过程遵循当前 umask，不主动放宽。

## 7. SDK License 处理

- **首次安装 SDK 前交互确认一次**：向用户说明将代表其接受 Android SDK License（附官方条款链接），确认后写入 `$SDK_ROOT/licenses/android-sdk-license` 等文件（内容为接受哈希）以跳过 `sdkmanager --licenses` 后续交互；`--yes` 跳过确认，非 TTY 环境未带 `--yes` 时报错提示。
- 接受的哈希**从真实 `sdkmanager --licenses` 输出核实**后硬编码，并记录到本文件附录；变更时走版本发布。
- 在 `state/licenses-accepted.json` 记录已接受时间与版本，供 `andx sdk doctor` 检查与撤销（`andx sdk licenses reset`，Phase 2）。

## 8. 供应链最小化

- 依赖 crate 数量控制在候选清单内（AGENTS.md），新增必须论证。
- 下载源固定为官方：Adoptium、services.gradle.org、dl.google.com；镜像仅用于替换主机，checksum 规则不变。
- andx 自身发布物：Phase 1 起提供 GitHub Releases 静态 musl 二进制 + install.sh，安装脚本强制校验 sha256（checksum 与二进制分离发布）；GPG/cosign 签名在 Phase 3 发布管道补齐。
- 兼容矩阵在线元数据（策略 A，2026-12-04 交付）只允许声明版本约束、验证日期和审计来源，不允许携带下载地址、命令或模板默认值，因此不能重定向工具链下载或改变 `andx init` 的产物。客户端限制文档大小并严格校验 schema/版本/字段范围，校验通过后原子替换缓存；任何获取或解析失败都退回旧缓存和内置基线。在线数据不能覆盖内置已知行，避免远端内容静默改变已发布二进制的既有判定。

## 9. 日志与隐私

- `state/last-error.log` 记录失败诊断；默认**不**记录网络请求 URL 的查询参数与代理凭据。
- 代理密码也不进入**命令行**：注入 Gradle 时 `proxyUser`/`proxyPassword` 走 `GRADLE_OPTS`（环境变量），因此不会出现在 `ps` 与他人可见的 `command:` 行里；`andx info`/`doctor` 打印代理时隐去凭据，只显示 `scheme://host:port`（`ProxyConfig::for_java` 也把凭据放进 secret 一半，不进 argv）。
- 代理 URL 中若含密码，写入日志前脱敏。
- 不上报任何遥测。

## 10. 附录：SDK License 接受哈希（实现时核实后填写）

```text
android-sdk-license:
  8933bad161af4178b1185d1a37fbf41ea5269c55
  d56f5187479451eabf01fb78af6dfcb131a6481e
  24333f8a63b6825ea9c5514f83c2829b004d1fee

android-sdk-preview-license:
  84831b9409646a918e30573bab4c9c91346d8abd
  504667f4c0de7af1a06de9f4b1727b84351f2910
```

> 以上为已知公开哈希，Phase 1 实现时以本机真实 `sdkmanager --licenses` 输出为准重新核实。
