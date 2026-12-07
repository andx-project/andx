# andx 网络设计

> 状态：Phase 0 评审通过（2026-12-02）
> 关联文档：[cache.md](cache.md)、[security.md](security.md)

## 1. 目标

网络访问是**一等公民**。Android 开发环境重度依赖网络（Google Maven、Maven Central、dl.google.com、Adoptium、services.gradle.org），且不能假设用户能直连 Google。

所有组件（JDK/Gradle/SDK/元数据）**只通过一个统一的 Downloader** 获取内容。

## 2. 技术选型

- **HTTP 客户端：`reqwest`（blocking 模式）+ `rustls`**。
  - MVP CLI 是串行流程，无需 tokio；blocking 接口显著降低复杂度。
  - rustls 避免 OpenSSL 系统依赖（静态链接友好，跨平台一致）。
  - features：`blocking`、`rustls-tls`、`socks`（SOCKS5 支持）、`json`（Adoptium API）。
- 依赖仅此一处发网络请求，方便单点做代理/重试/校验/测试替身。

## 3. Downloader API

```rust
pub struct DownloadOptions<'a> {
    pub url: &'a str,
    pub expected_sha256: Option<&'a str>,  // 或 sha1
    pub destination: &'a Path,             // 最终文件路径（.part 由实现管理）
    pub label: &'a str,                    // 进度显示名
    pub max_retries: u32,                  // 默认 3
}

pub struct Downloader {
    client: reqwest::blocking::Client,
    cache: PathBuf,                        // ~/.andx/cache/dlcache
    progress: Arc<dyn ProgressReporter>,   // ui 模块注入
}
```

行为：

1. 命中 `cache/dlcache/<hash>` 且校验通过 → 直接复制，零网络（离线可复用）。
2. 否则下载到 `downloads/<hash>.part`（`.part` 后缀，避免误认完成）。
3. 重试时若 `.part` 已存在，发送 `Range: bytes=<已下载>-` 请求续传；服务器返回 200（不支持 Range）则从头下载。emulator 系统镜像（1GB+）场景下续传是默认路径。
4. 下载完成后校验 checksum → 移入 `cache/dlcache/` → 返回缓存路径。
5. 校验失败 → 删除 `.part`，抛出 `NetworkError(ChecksumMismatch)`（附期望值/实际值）。

## 4. 代理

- **显式读取环境变量**并构造 `reqwest::Proxy`（reqwest 默认不自动读取，必须手动装配）：
  - `HTTP_PROXY` / `http_proxy`
  - `HTTPS_PROXY` / `https_proxy`
  - `ALL_PROXY` / `all_proxy`（通用，含 SOCKS5：`socks5://host:port`）
  - `NO_PROXY` / `no_proxy`（域名列表，逐条映射为 `Proxy::no_proxy`；**只在配置了代理时生效**）
- 大小写都读，小写优先（Linux 惯例；macOS/Windows 通常只大写，两者都支持无害）。
- **选择规则**：固定顺序 `HTTPS_PROXY` → `HTTP_PROXY` → `ALL_PROXY`，取第一个非空值，**与目标 URL 的协议无关**。理由是 andx 只走 https，而仍有很多环境只导出 `HTTP_PROXY`；按协议严格匹配会让这类用户突然失去代理。`andx info` 与 `andx doctor` 打印的就是这条规则的执行结果（含来源），所以报告与真实行为不会各说各话。
- 全局配置可显式覆盖：`[proxy] http` / `https` / `socks5` / `no_proxy` / `ca_cert`，**逐字段**覆盖，未设置的字段保留环境值。`ca_cert` 是**追加**信任的根证书，对直连与代理同样生效。

### 4.1 代理覆盖哪些子进程

andx 不只自己用代理，还会把它交给子进程。Java 工具（Gradle、`sdkmanager`）**完全不读** `HTTP(S)_PROXY`（实测：导出后依赖解析照样直连），只认 JVM 系统属性，所以两条路径分别处理：

| 谁在下载 | 怎么拿到代理 |
|---|---|
| andx 自己 | `[proxy]` / `*_PROXY` |
| Gradle（AGP / Compose 依赖） | andx 用 `-Dhttps.proxyHost`/`-Dhttps.proxyPort`/`-D…nonProxyHosts` 注入 |
| `android sdk`（cmdline-tools 23+） | andx 把 `HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY` 导出给子进程 |
| 旧版 `sdkmanager`（Java） | ❌ 既不读环境变量，也无法注入（已知限制） |
| 你手动跑的 `./gradlew` | ❌ 不经过 andx，需要自己配 `gradle.properties` |

细节：

- `no_proxy` 会转换成 Java 的 `nonProxyHosts` 格式：`|` 分隔、前导点变成 `*.` 通配（`.corp.example` → `*.corp.example`）；**带端口的条目会去掉端口，CIDR 条目会被丢弃**（Java 不支持这两种写法）。
- 代理 URL 里带凭据时（`http://user:pass@host:port`），`proxyUser`/`proxyPassword` 走 `GRADLE_OPTS` 而不是命令行，避免密码出现在 `ps` 与失败时打印的 `command:` 行里。
- SOCKS5 对 Gradle 是**尽力而为**：Java 只有一个 `socksProxyHost`，是否生效取决于 Gradle 的 HTTP 客户端。
- 只有**自己手动**跑 `./gradlew` 时才需要：

```properties
# ~/.gradle/gradle.properties
systemProp.https.proxyHost=proxy.corp.example
systemProp.https.proxyPort=8080
systemProp.https.nonProxyHosts=localhost|*.corp.example
systemProp.http.proxyHost=proxy.corp.example
systemProp.http.proxyPort=8080
```

MITM 代理还要让 **JDK** 信任企业 CA（`[proxy] ca_cert` 只影响 andx）：用 `keytool -importcert` 导入 JDK 的 `cacerts`，或给 Gradle 加 `-Djavax.net.ssl.trustStore=...`。

## 5. 超时与重试

- 连接超时：30s（可配置）。
- 整体读取超时：不设硬上限（大文件如 SDK zip 约 200MB），依赖总限时与重试上限控制。
- 重试：默认 3 次，指数退避（1s → 2s → 4s），仅对可重试错误生效（连接失败、超时、5xx、校验失败重建）。
- 校验失败也重试（最多重试 1 次，防止无限循环）。
- 进度：超过 5MB 的文件显示进度条（indicatif 可选接入；MVP 先输出百分比行，避免新依赖）。

## 6. 离线模式

- 触发：`--offline` 命令行标志 或 `ANDX_OFFLINE=1` 环境变量。
- 行为：跳过一切网络请求；`cache/dlcache` 命中的直接用。
- 工具链缺失时**快速失败**，错误消息明确区分"缓存有但校验失败"与"从未下载过"。
- `andx doctor` 在离线时只报告本地状态，标注 `OFFLINE`。

## 7. 镜像

镜像作用域：

- `jdk` / `gradle`：**仅全局配置**（`~/.andx/state/config.toml`）。工具链获取属于环境行为，不随项目走。
- `maven`：**全局或项目级**，项目级写在 `andx.toml` 的 `[mirror] maven`。它作用于生成的 settings.gradle.kts 仓库列表，必须随项目可复现。

```toml
# 全局 config.toml
[mirror]
jdk = "https://mirror.example.com/adoptium"
gradle = "https://mirror.example.com/gradle-dist"
maven = "https://mirror.example.com/maven/google"
```

- 映射规则：Downloader 对 `jdk`/`gradle` 做**主机替换**（URL 的 host/前缀替换为镜像地址，路径尽量保持），保证 checksum 语义不变。
- 同时支持**扁平布局**的公共镜像（腾讯云、华为云等把文件放在 `<base>/<file>`，没有 `/distributions/` 这一层）：andx 在主机替换形式之后追加扁平候选，因此 `[mirror] gradle = "https://mirrors.cloud.tencent.com/gradle"` 可直接使用。`strict_mirror = true` 时只接受镜像形式，不回退官方源。
- 镜像不可用而回退到官方源时，andx 会打印一行提示（`mirror <url> unusable (<原因>); using the official host`），避免"配了镜像但实际没生效"却毫无感知。
- Maven 镜像比较特殊：作用于**生成项目**的 `pluginManagement`/`dependencyResolutionManagement` 仓库列表。选择镜像时 andx 负责检查其是否同时覆盖 Google Maven、Maven Central 与 Gradle Plugin Portal（生成项目的 `pluginManagement` 含 `gradlePluginPortal()`）；不覆盖 pluginPortal 时给出警告并说明后果（插件解析仍走官方源，可能被网络阻断）。
- 镜像不可用时自动回退官方源（除非配置 `strict_mirror = true`）。

## 8. 校验与元数据来源

| 下载物 | URL | checksum 来源 |
|---|---|---|
| JDK | `api.adoptium.net/v3/binary/...` | `v3/assets/...` JSON 的 `sha256` |
| Gradle | `services.gradle.org/distributions/gradle-X-bin.zip` | `-bin.zip.sha256` 旁挂文件 |
| cmdline-tools | `dl.google.com/android/repository/commandlinetools-linux_latest.zip` | `repository2-3.xml` 中对应构建的 checksum |
| SDK 组件 | sdkmanager 内部处理（`--sdk_root` 安装） | sdkmanager 自带校验，andx 信任其行为 |
| 元数据文件 | 各仓库 XML/JSON | 缓存按天 TTL，HTTP 层校验 |
| 兼容矩阵 `compat-v1.json` | andx 项目控制的唯一固定 HTTPS URL | schema/字段校验 + 原子缓存；内置基线兜底 |

### 8.1 兼容矩阵元数据（策略 A，2026-12-04 交付）

- 只有显式声明的 AGP 或 Gradle 超出内置覆盖范围时才读取或刷新这份元数据；默认项目和已知组合不增加网络请求。
- 只请求一个固定 URL（本仓库发布的 `compat/compat-v1.json`），复用统一 `Downloader` 的代理、企业 CA 与 `--offline` 语义；不增加镜像、官方源回退或其他候选地址。
- 与大型工具链归档不同，元数据请求有独立的 10s 超时、单次尝试、256 KiB 大小上限，并单独做 schema/字段校验。刷新失败不是构建错误，按 toolchain.md §1.1 的顺序退到最后有效缓存和内置基线。
- 失败后 1 小时内不再重试（`cache/metadata/compat-v1.attempt` 标记），避免离线但未加 `--offline` 的机器每次构建都白等超时。
- `--offline` 不请求网络，但允许读取未过期或过期的有效缓存；TTL 只控制刷新尝试，不使缓存失效。
- 元数据由维护者按 toolchain.md §1 的复核方式核对后更新并发布到本仓库；客户端不直接聚合多个上游元数据源（后续可由 GitHub Actions 起草 PR，仍需人工审核与真实构建验证）。
- 测试覆盖不可达、HTTP 错误、超时、截断 JSON、未知 schema、非法版本、重复行、超大文档、离线过期缓存、失败退避，以及 `cache clean` 后无缓存；每种情况都回退到内置基线且不会破坏旧缓存。

## 9. TLS 与证书

- rustls + webpki-roots：系统根证书 + 内置 Mozilla 根（不依赖系统证书目录，跨发行版一致）。
- 全局配置支持 `[proxy] ca_cert` 指向自定义 CA（企业代理场景）。
- 禁止裸 HTTP 下载工具链（`http://` 一律拒绝，除非显式配置 `insecure = true` 用于测试）。

## 10. 测试策略

- Downloader 单元测试用本地 `tiny_http`/`mockito` 服务器替身：
  - 代理 env 变量解析（含 NO_PROXY 匹配）
  - 断线重试、校验失败、超时
  - 离线命中缓存、镜像回退
  - checksum 正确/错误/缺失
- 集成测试（Phase 1 末尾）仅对真实可直连源跑一次端到端。
