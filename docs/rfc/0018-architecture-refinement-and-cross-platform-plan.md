# RFC-0018：整体架构重审、代码优雅化与四端跨平台演进计划（Windows / Linux / macOS / Android）

日期：2026-12-27。

本文记录去微信化之后对 `gld` 整体工程架构的系统审视、现有代码的结构性问题诊断、更优雅的解耦方案，以及面向 **Windows、Linux、macOS 与未来 Android 端** 的分阶段按需开发计划。本文不替代唯一的排队状态入口 [task_plan.md](../../task_plan.md)；已上线工具契约仍以 [concepts.md](../concepts.md) 为准，当前模块职责见 [architecture.md](../architecture.md)。

## 1. 产品边界重定锚：不做聊天机器人，专注跨平台执行控制平面

移除微信 iLink 桥接与未接线的内置会话存储后，`gld` 的职责边界收敛为一句话：

> **把本机与多台设备上的项目工作区、受控命令、编码 Agent 委派与可选系统能力，收敛在同一个可审计的授权与任务证据平面下，通过标准协议开放给任意外部 AI 客户端。**

明确归属与不做的事：

- **归外部客户端（ChatGPT、Claude、Gemini、Codex、shun 等）**：聊天入口、多轮自然语言上下文、语音或 IM 消息交互、模型推理编排。`gld` 不再内置任何聊天渠道桥接或平行对话摘要库。
- **归 `gld` Hub 与节点**：
  1. **身份与授权（`gld-policy` + `core::auth`）**：统一的 `Grant`、`CallerId`、动态或指定项目范围、显式写权限与服务能力、即时撤销与重连对账。
  2. **工作区确定性执行（`gld-runtime`）**：跨平台路径边界保护、有界文件读取/搜索、带版本前置校验的事务补丁、受策略约束的子进程会话与有界输出。
  3. **本机编码 Agent 委派与任务证据（`gld-agent` + `core::planning/harness`）**：非沙箱全权编码 Agent 的提议、本机拍板、工作树 Git 快照 diff 与只认本机实测证据的任务收尾。
  4. **单连接跨机原生节点（`gld-transport` + `gld-host` + `core::nodes`）**：每台设备一条出站 WSS JSON-RPC 2.0 连接、Hub Ed25519 公钥钉住与逐条签名、与本机一致的工具契约（[RFC-0013](0013-native-machines-and-desktop.md)、[RFC-0016](0016-modular-node-capabilities-and-shun.md)）。

## 2. 现有架构与代码优雅度审视：六处结构性问题与改进设计

D17（[RFC-0014](0014-trust-boundary-crates.md)）已经打下了 `policy → protocol → transport → runtime → agent → core → host → daemon → cli` 的单向依赖骨架，并由 `crate_boundaries` 测试守住。但在跨平台一致性、模块粒度与运行时机制上，当前代码仍存在六处明显拧巴或脆弱的设计。

### 2.1 平台原语散落三处，同类能力重复实现且口径分裂

- **现状与根因**：
  - `crates/core/src/platform/` 定义了一套面向守护进程与隧道管理的 `Platform` trait（端口监听查询、进程探活、进程树终止、`PATH` 查找）。
  - `crates/runtime/src/exec/` 与 `crates/runtime/src/session/process_control.rs` 维护了第二套可执行文件解析（含 `executable_paths` 与 `PATHEXT`）、Windows `.cmd`/`.bat`/`.ps1` 包装及进程组信号逻辑。
  - `crates/daemon/src/{ipc,lifecycle}.rs` 又维护了第三套 Unix socket / Windows Named Pipe 与 `setsid` / 后台脱离原语。
  - 多处各自造轮子直接引发了真实故障：此前 `tools::agent` 自己写了一份只查系统 `PATH` 的 `on_path`，导致 `launchd` / `systemd` / Windows 计划任务拉起的守护进程无视用户配好的 `executable_paths`，把已安装的编码 Agent 全部误报为未安装；`core::platform::paths` 也曾手写切分 `PATH` 而在 Windows 上漏掉 `.cmd` / `.bat`。
- **优雅重构方案**：
  - 将跨平台操作系统适配统一收敛到 `gld-runtime` 底层的窄能力接口（或独立零业务依赖的 `gld-platform` crate），废除大而全的单一 `Platform` 胖 trait，按正交能力拆成四组小接口：
    1. `ExecutableResolver`：唯一基于社区成熟库 `which` + 显式传入的 `search_path` 解析程序，天然处理 Unix `0o111` 权限位与 Windows `PATHEXT`。
    2. `ProcessGroupHandle`：封装子进程启动与整树回收（Unix 进程组 + `/proc` 后代兜底；Windows Job Object）。
    3. `PortDiagnostics`：最佳努力（best-effort）查询端口监听者，受限沙箱（Android / 无权容器）统一返回 `Ok(None)` 而不中断主流程。
    4. `LocalIpcTransport`：封装本机守护进程通信端点（Unix Domain Socket / Windows Named Pipe / 嵌入式进程内直连通道）。

### 2.2 Windows 进程树依赖外部 `taskkill.exe`，Unix 生命周期依赖 `200ms` 睡眠轮询与裸分离线程

- **现状与根因**：
  - `crates/runtime/src/session/process_control.rs` 在 Windows 上靠启动 `taskkill /T /F /PID` 清理子进程树：每次停止都要额外派生系统外部进程，且一旦 `gld` 守护进程自身崩溃或被强杀，子进程树就会彻底失联成孤儿进程（例如残留 `node.exe`、开发服务器或编译器锁住工作区目录导致无法删除文件）。
  - `crates/agent/src/run.rs` 的 `watch` 线程每 `200ms` 睡眠轮询一次 `child.try_wait()` 和磁盘文件 `metadata().len()`；`crates/core/src/app/grant.rs` 撤销授权后直接 `std::thread::spawn` 睡 35 秒再清一次，守护进程在窗口期内重启就会丢失第二次清理。
- **优雅重构方案**：
  - **Windows 引入原生 Win32 Job Object**（已在 `707a775` 复用现有 `windows` crate 的 `Win32_System_JobObjects` 与 `Win32_System_Diagnostics_ToolHelp` 落地，零新增第三方重依赖）：
    - 为每个 `exec_command` 会话与 `gld-agent` 委派子进程创建匿名 Job Object，开启 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK`。
    - 主动停止时调用 `TerminateJobObject` 原子终止整棵进程树（附加无句柄场景的纯 Win32 Toolhelp32 BFS 自底向上清理兜底）；`gld` 意外崩溃时由 Windows 内核在句柄关闭瞬间自动清场，彻底淘汰外部 `taskkill.exe` 调用。
  - **事件驱动替代轮询与裸延时线程**：
    - `gld-agent` 受 `crate_boundaries` 约束不引入 Tokio，其子进程退出与叫停通知由每任务的 `Condvar` + 专用 `child.wait()` 收割线程 + 全局 `LIVE_CHANGED` 条件变量驱动（已在 `f0cf87c` / `9ced177` 落地）：`request_stop` 与子进程退出均毫秒级即时唤醒，无输出超时按截止时刻精确等待，彻底移除 `200ms` / `50ms` 固定睡眠轮询（对笔记本与未来的 Android 端尤为关键）。
    - 已撤销 grant 的委派任务持久对账已在 `c42e196` 落地：`Generation::configure_hub(..., sweep=true)` 启动接管时通过无锁快照 `AccessStore::read_snapshot_in` 执行 `agents::sweep_revoked_grants` 清扫遗留非终态委派任务，且 `agents::approve_with` 在本机拍板启动前复核 grant 仍为 `Active` 且具备写权限，无需额外落盘游标文件即可堵住 35 秒复查窗口内重启或竞态放行的缺口。

### 2.3 `gld-core` 承担过多正交子域，`hub/mod.rs` 单文件近五千行，阻碍轻量节点与移动端裁剪

- **现状与根因**：
  - `crates/core` 目前同时塞入了：工作区配置存储、统一授权存储、MCP 工具注册表、4800+ 行的 `hub/mod.rs`、本机 MCP 子进程中继（`machine_mcp`）、外网隧道进程监督（`tunnel`：`frpc` / `cloudflared` / OpenAI tunnel）、CCNM 兼容桥（`bridge`）、原生节点客户端（`nodes`）、Planning / Harness 账本与应用门面 `App`。
  - 这导致哪怕只想在远端 Linux 容器或 Android 设备上编译一个只负责“连回 Hub、读写本地工作区”的轻量节点，也必须把 `image`、`yaml-rust2`、`toexec-mcp`、隧道管理等全部依赖一起编进去。
- **优雅重构方案**：
  1. **先行模块内拆分（零对外 API 破坏，已在 `dbfd2ca` 落地）**：已将 4863 行的 `crates/core/src/hub/mod.rs` 按边界拆分为 `hub/schema.rs`（MCP 握手指令与授权工具表合成）、`hub/inventory.rs`（成员快照、归属路由、可见性过滤、选择器解析与 `list_workspaces`）、`hub/local.rs`（本地工作区 `ToolContext` 缓存与分发）、`hub/remote.rs`（CCNM 远端转发与写会话句柄）和 `hub/tests/mod.rs`，`hub/mod.rs` 收敛至 760 余行入口与生命周期胶水。
  2. **按运行角色划分 Cargo Feature（已在 `f5d08ed` 落地）**：已在 `gld-core` 建立最小 `node-core` 特性集（仅保留原生节点上行连接、Ed25519 验签、文件/补丁/受控命令适配），将 `app-facade`、`machine-mcp`、`tunnels`、`ccnm-bridge`、`image-preview`（联动 `gld-runtime/image-preview`）与 `ci-workflows` 拆为 `full` 默认开启的可选特性，并由 `crate_boundaries::node_core_feature_excludes_heavy_optional_dependencies` 锁定最小依赖树。桌面/服务器发行版开全特性；轻量节点与 Android 嵌入版只开 `node-core`。

### 2.4 跨平台路径规范化与文件乐观锁版本号存在平台盲区

- **现状与根因**：
  - Windows 的 `std::fs::canonicalize` 会产出 `\\?\C:\...` 扩展长度路径（UNC verbatim 前缀），很多外部构建工具（`cmd.exe`、部分 Node/Python 工具链）不认识该前缀，现有代码只能在几处零散手工 `strip_prefix("\\\\?\\")`，且对大小写不敏感文件系统（Windows NTFS、默认 macOS APFS）及 Windows 8.3 短路径（如 `RUNNER~1`）缺少统一的目录等价键。
  - `apply_patch` 的 `expected_versions` 目前采用 `字节数-修改时间毫秒`；在 Linux 低精度时间戳或自动化脚本同一毫秒内做等长替换时会漏检并发修改。
- **优雅重构方案**：
  - 统一 Windows 扩展路径前缀还原（已在 `94bcdbf` 落地 `gld_runtime::path_clean`）：集中将 `\\?\C:\...` 还原为常规盘符路径、将 `\\?\UNC\server\share\...` 还原为标准 UNC 路径 `\\server\share\...`，保留 `\\?\Volume{...}` 设备命名空间，收口 `Workspace::root_display`、Windows 批处理命令行拼装、自启动、frpc 配置与进程路径比对；后续在 Windows 真机遇到超 `MAX_PATH` 或保留设备名边界时再按需评估引入 `dunce`。
  - **保持 `WorkspaceRuntime` 以 canonical `PathBuf` 为唯一映射键的既有设计契约**（见 `crates/runtime/src/workspace_runtime.rs` 注释）：目录被 `rm -rf && mkdir` 或重新 `git clone` 重建后 Unix `(dev, ino)` 会改变，若改用 inode 作键会导致同一路径分裂出两个 `WorkspaceRuntime` 实例（破坏单写者互斥）；而 `std::fs::canonicalize` 在 Windows（底层 `GetFinalPathNameByHandleW`）与 macOS 上本就会解开软链接并规范化 8.3 短文件名与真实大小写，因此继续沿用 canonical `PathBuf` 作为互斥键，仅在 Windows 真机补齐 8.3 短路径与大小写变体同目录互斥单测。
  - 文件版本号在下一轮协议窗口升级为高速内容哈希（推荐社区成熟的 **`blake3`**，对常见源码文件耗时微秒级；超大文件先比 `(size, mtime_ns, file_id)` 再按需哈希），彻底消除毫秒内等长改写的 ABA 漏检。

### 2.5 双轨远端模式（`kind=node` vs `kind=remote`）抬高客户端认知成本

- **现状与根因**：
  - 原生节点（`kind=node`）复用普通工作区工具（`read_file`、`apply_patch`、`exec_command`），而历史 CCNM 成员（`kind=remote`）单独暴露一套 `remote_*` 工具，契约相似却不兼容，迫使每次连接都在 `instructions` 中耗费上下文向模型解释两套路由规则。
- **优雅重构方案**：
  - 明确**原生节点（`kind=node`）为唯一长期跨机架构**。`bridge`（CCNM）进入冻结维护态：不再为其新增能力，后续将其置于可选 feature `ccnm-bridge` 下；无可见 CCNM 成员时按需隐藏 `kind=remote` / `remote_*` 说明与 `list_workspaces` 提示已在 `74c0303` 落地，默认保持单轨心智模型。

### 2.6 自举狗粮（经 `gld` 开发 `gld`）策略可用性摩擦

- **现状与根因**：
  - `guarded` 策略禁止执行 `env`（防止借 `env` 拉起未授权程序），同时 `exec_command` 明确不开放任意环境变量入参；但仓库开发文档推荐 `export GLD_HOME="$(mktemp -d)"` 跑测试，不走 shell 的 AI 客户端第一次照做就会撞上 `POLICY_REJECTED: Command is not allowlisted: env`。
- **优雅重构方案**：
  - 保持“`exec_command` 不收任意环境变量、不放开 `env` 命令”的安全边界不变；在 `list_project_commands` 与开发文档中统一提供无 shell 直跑范式（如 `cargo --config 'env.GLD_HOME="/tmp/..."' test --workspace --all-targets --locked`），让策略边界与工具自举方式严丝合缝。

## 3. 四端跨平台架构矩阵（Windows / Linux / macOS / Android）

要让同一套 Rust 代码在桌面/服务器三端跑通，并平滑延伸到 Android 端，各层必须针对操作系统真实边界做显式设计，而不是假设“到处都是桌面 POSIX”：

| 架构维度 | macOS | Linux（桌面 / 云机） | Windows | Android（未来按需接入） |
| --- | --- | --- | --- | --- |
| **目标三元组** | `aarch64-apple-darwin`、`x86_64-apple-darwin` | `x86_64-unknown-linux-gnu/musl`、`aarch64-unknown-linux-gnu/musl` | `x86_64-pc-windows-msvc`、`aarch64-pc-windows-msvc`（开发机已跑通 `-msvc` 全仓 `clippy -D warnings` 交叉检查） | `aarch64-linux-android`、`x86_64-linux-android`（模拟器验证） |
| **配置与状态目录** | `~/.config/gld`（或 `GLD_HOME`），私有文件 `0600` | `~/.config/gld`（或 `GLD_HOME`），私有文件 `0600` | `~/.config/gld`（兼容 `GLD_HOME`），目录与私钥走当前用户 DACL | Termux 形态：`~/.config/gld`；App 内嵌形态：`Context.filesDir/gld`（系统级应用 UID 沙箱隔离） |
| **本机 IPC 与锁** | Unix Domain Socket + `fs2`（`flock`） | Unix Domain Socket + `fs2`（`flock`） | Named Pipe + `fs2`（`LockFileEx`） | Termux 形态：私有目录 UDS + `flock`；App 内嵌形态：**进程内直调 `InProcessChannel`**，不暴露跨 App 本地端口 |
| **可执行文件查找** | `executable_paths` + 系统 `PATH`，`which` 校验 `0o111` | `executable_paths` + 系统 `PATH`，`which` 校验 `0o111` | `executable_paths` + 系统 `PATH`，`which` 按 `PATHEXT` 解析 `.exe/.cmd/.bat`，`.ps1` 走 PowerShell 包装 | Termux 形态：含 `$PREFIX/bin`；App 内嵌形态：**受 SELinux W^X（`noexec`）约束，默认关闭任意外部进程启动** |
| **进程树生命周期** | `process_group(0)` + `-pgid` 分级信号（`INT/TERM → KILL`） | `process_group(0)` + `-pgid` 信号 + `/proc` 快照 BFS 兜底（容忍 `ENOENT` / `hidepid`） | `CREATE_NEW_PROCESS_GROUP \| CREATE_NO_WINDOW` + **Win32 Job Object（`KILL_ON_JOB_CLOSE`）** | Termux 形态：同 Linux（容忍 SELinux `/proc` 限制并回退 `kill(pid, 0)`）；App 内嵌形态：无子进程，规避 Android 12+ Phantom Process Killer |
| **端口占用诊断** | `lsof` / `libproc` 最佳努力查询 | `/proc/net/tcp` + `/proc/net/tcp6` 双表扫描 | `GetExtendedTcpTable`（IPv4 + IPv6） | `/proc/net/tcp*` 被 SELinux 拒绝时优雅返回 `Ok(None)`，不阻断业务 |
| **后台常驻与保活** | `launchd` LaunchAgent（`gui/<uid>`，天然具备同用户 GUI 会话权限） | `systemd --user` + `loginctl enable-linger` | Windows Task Scheduler（当前普通用户登录触发，避免 Session 0 隔离） | Termux：`termux-services`（`runit`）+ WakeLock；App 内嵌：Android `ForegroundService` + `ConnectivityManager` 网络切换事件驱动重连 |
| **TLS 与出站网络** | `rustls` + `webpki-roots`（可选内网 DER CA），支持 HTTP/CONNECT 代理 | 同左，纯静态无 OpenSSL 动态库依赖 | 同左 | 同左（`rustls` 完全避开 Android 系统 BoringSSL NDK 符号限制，支持 Wi-Fi ↔ 蜂窝 IPv4/IPv6 双栈无缝切换重连） |
| **桌面 / 设备操作** | 同用户进程或 helper：`screencapture` / `xcap` + `enigo`（需录屏与辅助功能权限） | X11 直连；Wayland 走 XDG Desktop Portal（ScreenCast / RemoteDesktop）；云机返回 `desktop_unavailable` | 用户桌面会话 helper（锁屏与 UAC 提权桌面明确拒绝，不伪造成功） | 不编译桌面 `xcap`/`enigo`；按需通过宿主 App 显式授权对接 SAF 文档目录、系统分享与剪贴板 |

## 4. Android 端专项架构：同源内核、双形态按需落地

Android 不是换了壳的桌面 Linux。从 Android 10（API 29）起，应用沙箱有三条不可绕过的系统铁律：

1. **SELinux W^X（可写目录禁止执行）**：普通 APK 的 `filesDir` / `cacheDir` 均以 `noexec` 挂载，不能在运行时下载 `git`、`cargo`、`frpc` 或脚本直接 `execve`。
2. **`/proc` 与系统套接字隔离**：普通应用只能看到自身 UID 下的受限 `/proc` 视图，无权读取 `/proc/net/tcp*` 或枚举其他进程。
3. **后台生命周期与幻影进程查杀（Android 12+ Phantom Process Killer & Doze）**：后台过多子进程或固定高频轮询定时器会被系统强杀或冻结。

如果在 Android App 里硬套桌面版“后台常驻守护进程 + 派生外部 CLI 工具”的模式，既过不了系统安全策略，又会频繁掉线耗电。因此 `gld` 在 Android 端采用**同源 Rust 内核、按目标场景分两种形态交付**：

```mermaid
flowchart TB
    Hub["远端或局域网 GLD Hub"]
    subgraph Android_Dev["形态 A：Android Termux / Linux 终端环境"]
        CLI["gld 原生 CLI 二进制 (aarch64-linux-android)"]
        Tools["Termux 工具链: git / rust / node / python"]
        CLI --> Tools
    end
    subgraph Android_App["形态 B：Android 原生 / Flutter 宿主应用 (如 shun)"]
        FG["Kotlin ForegroundService + 网络状态监听"]
        FFI["gld-ffi (UniFFI / flutter_rust_bridge)"]
        NodeCore["gld-core (feature = node-core) + gld-runtime"]
        FG --> FFI --> NodeCore
    end
    CLI -- "单条 WSS (Ed25519 验签)" --> Hub
    NodeCore -- "单条 WSS (Ed25519 验签)" --> Hub
```

### 4.1 形态 A：Termux / Android 15+ Linux Terminal 独立节点（开发者工作站模式）

- **适用场景**：用户在平板或手机的 Termux（或 Android 虚拟化框架 AVF Linux 终端）中安装了完整的 `git`、`cargo`、`node`、`python`，希望像操作一台随身 Linux 节点一样从 ChatGPT / Claude / `shun` 读写代码并跑命令。
- **架构要点**：
  - 直接交叉编译现有 `crates/cli` 为 `aarch64-linux-android` 单二进制。
  - 本轮已完成的前置加固：`crates/core/src/platform` 已将 `target_os = "android"` 接入加固后的 `LinuxPlatform`（`os_name = "android"`、`/proc` 权限与竞态容错、`kill(pid, 0)` 探活回退、`/proc/net/tcp6` 兼容及 `/proc/net` 受限降级、`$PREFIX/bin` 候选路径发现）。
  - 自启动与保活通过 Termux 标准的 `termux-services`（`sv-enable gld-node`）配合 `termux-wake-lock` 实现，不引入 Android Java 层复杂度。

### 4.2 形态 B：宿主 App 内嵌轻量节点（`gld-ffi` + `shun` 协同模式）

- **适用场景**：普通未 Root 的 Android 手机，作为 `shun` 等移动客户端的一部分运行——用户既能从手机查看和拍板所有桌面/云机节点上的 `gld` 任务，也能按需把手机上的指定工作目录（如笔记库、配置仓库、草稿项目）安全挂载为 Hub 上的一个 `kind=node` 轻量工作区。
- **架构要点**：
  - **社区成熟 FFI 绑定**：新建薄封装 `crates/ffi`，优先采用社区成熟的 **`uniffi`**（原生 Kotlin/Swift）或 **`flutter_rust_bridge`**（直通 Flutter/Dart，与 `shun` 技术栈一致），禁止手写大段裸 `JNIEnv` 指针胶水代码。
  - **进程内运行，零本地端口暴露**：在宿主 App 的 `ForegroundService` 内直接实例化 `node-core` 运行时，不拉起外部 `gld daemon` 子进程，不在手机本地监听 TCP 端口，仅维持一条出站加密 WSS 连接到用户的 Hub。
  - **诚实的能力协商**：节点握手时向 Hub 声明 `capabilities = { fs: true, patch: true, exec: false, desktop: false }`。AI 客户端可对该节点正常执行 `read_file`、`list_dir`、`grep_text`、`apply_patch` 与任务审批；调用 `exec_command` 时在 Hub 侧按能力表直接返回清晰的 `CAPABILITY_UNAVAILABLE`（引导走 `shun` 管理的远端 SSH 主机执行），从根源避开 Android `noexec` 与子进程查杀。
  - **移动网络弹性与零空转耗电**：移除固定毫秒轮询后，Rust 侧开放 `notify_network_changed()` 与 `set_power_save_mode(bool)` 给 Android `ConnectivityManager.NetworkCallback`：蜂窝与 Wi-Fi 切换时立即重置死连接重连，后台无活动任务时仅维持低频 WebSocket Ping/Pong。

## 5. 分阶段按需实施路线图（P0 – P4）

所有后续开发严格遵循“**按需触发、小步原子提交、每步独立可验收、真机证据说话**”的原则，不搞停工大重写：

### P0：去微信化与跨平台已知缺陷清理（本轮已完成）

- [x] **P0.1 彻底移除微信与未接线内置 Bot 层**：删除 `integrations/wechat/`、`crates/core/src/conversation/`、相关 CLI 示例、架构图与 RFC-0017，保留 `list_workspaces` 的 `caller` 身份元数据与 D20-A 确定性任务证据契约。
- [x] **P0.2 修复编码 Agent 委派路径盲区与 Windows 委派阻塞**：`agent_manage`（`agents` / `start`）与 `gld agent approve` 统一复用合成 `executable_paths` 并注入子进程、版本探测与 Git 快照；`gld-agent` 接入 `gld-runtime` 的 Windows `.cmd/.bat/.ps1` 包装与进程树清理。
- [x] **P0.3 加固 Linux / Android 平台原语**：`target_os = "android"` 接入平台层；修复 `/proc` 扫描 `ENOENT`/`EACCES` 中断进程树清理的竞态并改为邻接表 BFS；补齐 `/proc/net/tcp6` 与受限环境优雅降级；`platform::paths` 统一复用 `which`。
- [x] **P0.4 暴露本地缺失目录状态**：`list_workspaces` 对磁盘目录已不存在的本地工作区附加 `available: false`，避免客户端盲调撞错。
- [x] **P0.5 修复 macOS 生成脚本兼容性**：`scripts/gen-cli-docs.sh` 改用 POSIX BRE，消除 macOS BSD `sed` 残留行尾空白。
- [x] **P0.6 修复 Cloudflare 临时隧道误提取、提前退出假就绪与测试外网依赖**（`ff0dd53`）：`extract_trycloudflare_url` 排除控制面域名 `api.trycloudflare.com`；`stream_cloudflare_output` 在看到 `Registered tunnel connection` 前遇到 EOF 不再误报 `Ready`，并修复 `stderr` 为 `None` 时多克隆 `UnboundedSender` 引发的死锁；`actions_and_gateway` 注入离线快速退出的假 `cloudflared`。

### P1：跨平台运行时底座统一与 Windows Job Object（桌面三端稳固前置）

- **触发时机**：推进 Windows 真机 M2/M3 验收或下一轮 `gld-runtime` 维护时。
- **可验收交付项**：
  1. **P1.1 Windows Job Object 进程树托管**（已完成并真机实测）：[x] 已在 `707a775` 为 `gld-runtime`（`ExecSession`）与 `gld-agent`（`WatchJob`）实现 Win32 `ProcessJob` RAII 封装（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK`）及纯 Win32 Toolhelp32 BFS 兜底，彻底替换外部 `taskkill.exe` 调用；[x] 已在 Windows 11 测试机（Build 26200）直接跑通 `job_object_terminates_three_level_process_tree_and_reaps_on_drop` 真机单测（审查 §197）。
  2. **P1.2 跨平台路径规范化与同目录互斥验证**（已完成并真机实测）：[x] 已在 `94bcdbf` / `871e3b5` 统一还原 Windows `\\?\` 盘符与 `\\?\UNC\` 路径前缀并清理 Skill 与 CLI 人类可读输出，在 `06f7422` 兼容 Windows `LockFileEx` 锁争用错误码（`ERROR_LOCK_VIOLATION`），并在 `6da621f` 拦截 Windows `workdir` 根相对与盘符相对路径越界；[x] 已在 Windows 11 测试机（Build 26200）直接跑通 `windows_short_path_and_case_variants_share_one_single_writer_runtime` 及全仓 9 个 crate 全部 1,106 条单元测试（审查 §197）。
  3. **P1.3 收敛可执行文件与端口探测接口**（已完成并真机实测）：[x] 已在 `94bcdbf` 将 `core::platform::paths::resolve_from_path` 收口至 `gld_runtime::exec::resolve_system_program`，并在 `707a775` 为 `crates/core/src/platform/windows/net.rs` 补齐 `GetExtendedTcpTable` `AF_INET` + `AF_INET6`（`MIB_TCP6TABLE_OWNER_PID`）双栈查询与 `proc_parse::descendants_bfs`；[x] 已在 Windows 11 测试机（Build 26200）直接跑通 `finds_ipv4_and_ipv6_loopback_listener_pids` 与 Windows Named Pipe `GetNamedPipeClientProcessId` 真人决策边界端到端验证（审查 §197）。
  4. **P1.4 跨平台 CI 与交叉编译检查门禁**：[x] 已在 macOS 开发机跑通 `cargo clippy --target x86_64-pc-windows-msvc --workspace --all-targets --locked -- -D warnings`，并在 `c6a8d38` 将 `.github/workflows/ci.yml` 的 `windows-latest` 任务升级为全仓严格 Clippy（`--all-targets -D warnings`）、全量 `--workspace --lib` 单元测试、`crate_boundaries` 与跨平台真人边界 `daemon_lifecycle` 集成门禁，同时在 `lint` 任务补齐 `node-core` 最小特性门禁（审查 §198）；[ ] 待安装 Android 目标标准库与 NDK 后补齐 `aarch64-linux-android` 交叉检查。

### P2：内核解耦、事件驱动化与文件版本哈希升级（架构优雅化）

- **触发时机**：修改 `hub/mod.rs` 路由/工具表、优化长时运行功耗，或准备裁剪轻量节点体积时。
- **可验收交付项**：
  1. **P2.1 拆分 `crates/core/src/hub/mod.rs`**（已在 `dbfd2ca` 完成）：按 `schema`、`inventory`、`local`、`remote` 与 `tests/mod.rs` 拆成独立子模块，所有对外行为与 Hub 单元测试 100% 保持一致。
  2. **P2.2 事件驱动进程监督与持久撤销复查**（已完成）：[x] 已在 `f0cf87c` / `9ced177` 用每任务 `Condvar` + `child.wait()` 收割线程 + `LIVE_CHANGED` 替换 `gld-agent::run` 的 `200ms` / `50ms` 固定睡眠轮询（保持 `gld-agent` 零 Tokio 依赖边界）；[x] 已在 `c42e196` 补齐执行代启动时的 `agents::sweep_revoked_grants` 持久清扫与 `agents::approve_with` 放行前活跃/写权限复核。
  3. **P2.3 `gld-core` Feature 模块化与 CCNM 按需隐藏**（已完成）：[x] 已在 `74c0303` 实现无可见 CCNM 成员时按需隐藏 `initialize` 与 `list_workspaces` 中的 `kind=remote` / `remote_*` 说明；[x] 已在 `f5d08ed` 抽出 `gld-core` `node-core` 最小特性集并将 `app-facade`、`machine-mcp`、`tunnels`、`ccnm-bridge`、`image-preview`（联动 `gld-runtime/image-preview`）与 `ci-workflows` 设为可选 feature，由 `crate_boundaries` 测试强制校验最小依赖树不含 `toexec-mcp`、`image` 与 `yaml-rust2`。
  4. **P2.4（按需）`blake3` 文件版本指纹**：在需要与跨机协议同步升级时，为 `Workspace::version_of` 引入快速内容摘要，消除毫秒级等长写入漏检。

### P3：桌面三平台（Windows / Linux / macOS）授权收口与真机闭环

- **触发时机**：延续当前 `task_plan.md` 主线队列（D18-D/E → D16-M2/M3 → D10-L0/L1）。
- **可验收交付项**：
  1. [x] 已在 `8d32c04` 完成 D18-D 统一 `gld grant add/ls/rotate/rm` 与 `bind-tunnel`/`unbind-tunnel` CLI（守护进程协议 23）及本机 OAuth 连接器无感升级在线核验；[ ] 待推进 D18-E 其余真实客户端工具往返留证（[RFC-0015](0015-unified-client-access.md)）。
  2. 在 P1 的 Windows Job Object 与路径规范化底座上，完成 Windows 普通账号 M2 全链路、干净 macOS / Linux 重启回连，以及同一 HTTPS/WSS 入口的三平台 M3 矩阵验收。
  3. 按 [RFC-0016](0016-modular-node-capabilities-and-shun.md) 落地同用户 GUI helper（L0 观察/截图/打开 → L1 受租约保护的输入与剪贴板）。

### P4：Android 端按需落地（先 Termux 独立节点，后宿主 App 内嵌 SDK）

- **触发时机**：用户需要在 Android 平板/手机接入 `gld` 节点，或 `shun` 进入移动端本地工作区联动阶段（R54 后续）。
- **可验收交付项**：
  1. **P4.1 Android Termux 原生节点（形态 A）**：
     - 基于 Android NDK 构建 `aarch64-linux-android` 静态/自包含 `gld` 二进制；
     - 提供 Termux 安装与 `runit` 自启动脚本，实测配对连回 Hub、工作区文件读写、补丁与 Termux 内 `cargo`/`git` 命令会话及断网重连。
  2. **P4.2 Android 嵌入式节点 FFI 与 `shun` 集成（形态 B）**：
     - 基于 P2.3 的 `node-core` 新增 `crates/ffi`（采用 `flutter_rust_bridge` 或 `uniffi`），仅导出节点配对、启动/停止、网络变更通知、本地审批列表与拍板接口；
     - 在 Android `ForegroundService` 中验证 `exec=false` 文件/补丁节点契约、Wi-Fi ↔ 蜂窝双栈切换秒级重连、后台待机零轮询耗电及授权即时撤销。

## 6. 架构演进守则（防止腐化）

1. **边界只减不增**：底层 crate 依赖白名单继续由 `crates/core/tests/crate_boundaries.rs` 强制校验；新增平台能力优先复用成熟、轻量的主流社区库（`which`、`dunce`、`windows`、`rustls`、`blake3`、`uniffi` / `flutter_rust_bridge`），不手搓易碎的底层解析器或裸 FFI 胶水。
2. **能力诚实协商**：任何平台不支持或被系统策略禁止的能力（无 GUI 云机的桌面截图、Android App 沙箱的外部子进程执行、受限容器的端口 PID 反查），一律通过明确的能力位或结构化状态如实返回，绝不返回假成功或静默降级扩大权限。
3. **编译通过不等于跨平台交付**：交叉编译检查用于守住代码可移植性与零警告；任何平台（Windows、Linux Wayland、Android 真机）只有在留存真实环境端到端运行证据后，才能在 [task_plan.md](../../task_plan.md) 中标记为已验收。
