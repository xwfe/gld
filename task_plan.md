# gld 当前任务与后续规划

更新日期：2026-12-27。**本文件是当前排队与认领入口**；每个待办的目标、要求和验收标准在
[goals.md](docs/goals.md)，审查与验收过程保留在
[生命周期审查](docs/reviews/2026-09-23-lifecycle-and-docs-audit.md)，用户用法见
[项目开发生命周期](docs/project-lifecycle.md)。已完成项怎么做、怎么验的在审查和 git 历史里，这里不再留勾选清单。
沿用 D / L 原有归属，不新增平行的 Goal、Task 或执行状态系统。

## 当前基线

2026-12-27 在线核验了本机换装至 `128d72da34fb`（守护进程协议 **23**）的无感 OAuth 平滑升级运行基线，并在本地 `main` 完成离线撤销 grant 的运行中测试重连回收验收（`c15d7c8`，收口 D18-C）、本机真人 CLI 决策与 AI 子进程执行边界隔离（`76dd9e8`，收口 §182/§184）、`gld-core` `node-core` Cargo 特性模块化（`f5d08ed`，RFC-0018 P2.3）、Windows Job Object / 8.3 短路径 / IPv6 端口 PID 查询（`707a775`，RFC-0018 P1），以及在 **Windows 11 测试机（Build 26200）** 真机跑通全仓 9 个 crate 共 **1,106 条单元测试（0 失败）** 与 `gld.exe` Windows Named Pipe 真人决策边界端到端验收，并修复真机暴露的 Windows 文件锁争用（`06f7422`）、`workdir` 根相对/盘符相对路径越界（`6da621f`）、`\\?\` verbatim 展示路径（`871e3b5`）及跨平台单测隔离/断言问题（`a6399e5`）（审查 §196–§197）。

| 对象 | 本轮核对结果 |
| --- | --- |
| 源码 | 在线节点按发行方回收会话（§161），重连先核对离线撤销并回收断网期间运行中的测试会话（§163、§196），节点桥接与宿主转发错误码统一收口至 `NODE_*`（§195）；本机真人 CLI 拍板与 AI 子进程执行边界已按进程谱系与实例令牌硬隔离且在 macOS 与 Windows 11 Named Pipe 均实测通过（§196–§197）；`gld-core` 已支持 `node-core` 最小特性集裁剪，Windows Job Object、8.3 短路径、IPv6 端口 PID 查询、文件锁争用与 `workdir` 越界防护均已在 Windows 11 测试机真机跑通（§197）；原生文件协议仍为 2，daemon 协议为 **23** |
| 正式发布 | `v0.10.1` = `15a7bb1`，守护进程协议 **17**，见审查 §106 和[发布说明](docs/releases/v0.10.1.md) |
| 本机运行 | `server_info` 2026-12-27 实测 **0.10.1 / `128d72da34fb`**（源码构建，守护进程协议 **23**，已连续在线验证协议 22 → 23 换装重启后既有 OAuth 连接器零重授权无感续用，§194–§196）；本地 `main` 领先 `origin/main` 的 `c15d7c8..a6399e5` 保持协议 **23** 不变（待按需换装） |
| 连接工具表 | 实测 **35 项**，指纹 `034ee25dff245260`；记录时 OAuth 连接器直接可用 |
| 项目与节点 | §124 核对为 **25 个项目，全部为 local**，没有 node 成员；历史 M3 临时节点已清理（§106），本轮未变动项目或节点配置，也未重跑三平台节点验收 |

0.9.0 已发布稳定宿主基础及 M0/M1（§100），0.10.0 已发布安装接入能力（§102）。
旧版本的改动与发布过程保留在审查和发布说明，本表只列当前核对基线；本轮 F4 宿主迁移见 §133–§137，F3 执行代装配见 §131–§132，节点连接所有权 F2 见 §130，D18-A 实现与验证见 §139、设计决定见 §138、初版规划见 §129，宿主依赖梳理与 F1 见 §128，Agent 拆分见 §127，命令与会话执行拆分见 §126，文件执行拆分与授权收尾见 §124–§125，协议拆分见 §123，首批授权/传输拆分见 §122，之前交付对账见 §114。

- 本机部署配置：2026-11-03 23:29 换上 `1717aaf`（§113）。D15、D10-W0/W1、D16-M0/M1 和工作区交接代码均已随版本部署；默认关闭的功能不因此自动启用。
  **守护进程归 launchd 管**（`~/Library/LaunchAgents/dev.gld.daemon.plist`，带 `HTTPS_PROXY`、`HTTP_PROXY`）。§113 已验证图形会话和录屏授权；项目尚未放行 `screencapture`，不能据此把完整桌面能力标为完成。
  升级用 `gld daemon stop --if-idle && launchctl kickstart gui/$(id -u)/dev.gld.daemon`（`--if-idle` 已合并进 main，PR #10；换上带它的二进制那一次起可用，新命令行对着旧守护进程也能查），换完跑 `gld desktop authorize`。全局可执行路径是交互 shell 的 PATH（61 个目录）。
  §113 实测守护进程不带 `CLAUDE*` 变量；已点名注入 `~/.codex/AGENTS.md`。测试 grant 的撤销记录见 §69，本轮没有重读或修改凭据配置。
  临时项目 `delegation-test`（`~/xdw/gld-delegation-test`，`agent-delegation=ask`，测试时临时开过 `command-policy=all`、`agent-approval=self`，
  §62 测完已改回 guarded / all；工作区里故意留着前几轮委派没提交的改动）还挂在服务上，不要了就 `gld rm delegation-test`。
  回滚用 `~/.local/opt/gld-0.10.1-20261103-2319`（换之前那版，协议 17）和 `gld-config-20261103-2319.tgz`（0600，有明文凭据），退回时先 `launchctl bootout gui/$(id -u)/dev.gld.daemon`；再往前是 `gld-0.10.0-20261101-1752`（协议 16）和 `gld-config-20261101-1752.tgz`（0600，有明文凭据）；再往前是 `gld-fef936d-20261101-1537` 和 `gld-config-20261101-1537.tgz`；再往前是 `gld-7959dfc-20261031-1220`（协议 10）和 `gld-config-20261031-1220.tgz`；
  另有官方 0.8.3 包 `gld-0.8.3-20261009-2336`。更早的二进制和数据备份 2026-10-31 按用户要求删了，要那些版本得从 tag 或提交重新构建。
- 另一台 Mac、Linux 服务器的普通账号和 root：2026-11-05 从 `fba39d0` / 0.8.3 换成 `1717aaf`，和本机是同一提交。另一台 Mac 直接拷本机那份二进制（SHA-256 一致），Linux 在服务器上构建后装给两个账号（同一文件）；
  三处 `gld --version` 都是 `0.10.1 (1717aaf41685)`。两台都没起守护进程、没加项目，只验了能运行。换下来的旧版留在各账号的 `~/.local/opt/gld-fba39d0-20261105-*`。
- 本轮 D18-B1 回归：2026-11-15 在 macOS、隔离 `GLD_HOME` 下，全仓 **1459 passed / 0 failed / 0 ignored**（73 个目标），严格 Clippy 与格式检查通过，见 §142。真实旧写者、daemon 18↔19、generation 1↔2 拒绝及备份副本回退已演练。网络 MCP 和旧原生节点转发仍明确拒绝，客户端未接通；B/C 的正向恢复矩阵见 RFC-0015 §7.1。Windows 交叉检查与跨平台真机缺口沿用 §137。

**集成与 CI：**CCNM、原生文件与在线会话回收的本地提交通过 [PR #18](https://github.com/xwfe/gld/pull/18) 集成，以对应提交的检查结果为准；不包含机器部署。

**D18-B1 历史推送记录：**当时继续 D18 的起点比本地 `origin/main` 超前 17 个提交；补双向握手、当前授权读取端、隔离演练与文档，未新增依赖、改变锁文件或改动 CI。按用户要求只提交，未推送、未触发远端 CI、未部署。最近有明确记录的 CI 是 `00c59bf` 的 8 项全绿（2026-11-02）；历史合并和发布见 §96–§113。

**2026-11-22 auth/host 集成：**在 `devin/1795314717-integrate-auth-host-refactor` 上以 merge commit `2797f65` 合并 `origin/main` 与 `origin/local/auth-host-refactor`，保留重构分支原有 25 个提交。隔离 GLD_HOME 全仓测试为 75 个目标、1502 passed；严格 Clippy、格式检查通过，CLI 文档生成成功，详见审查 §147。按用户要求不创建 PR，推送后不等待或监看 CI。

**2026-11-12 用户新增 D17：按信任边界逐片拆分 crate。** 已完成纯授权模型、通信机制、协议/配置 DTO、工作区文件/命令/会话执行，以及 Agent 适配与进程生命周期边界；后续仍按下面的依赖顺序推进；产品主线继续保持日用稳定与场景验收。
D17 纯拆分与 D18 OAuth 升级均遵循[安装 · 升级](docs/install.md#升级)的无痛无感知原则：保留既有连接器 `client_id`、`oauth_password`（自动迁入 `hub-oauth`）、历史限定范围 OAuth grant、已签发 OAuth 令牌和标准服务地址（§194–§195）；仅无前缀静态 `bearer_token`、`noauth` 与旧 `/mcp/browser/…` 地址停用并改走统一 `gld grant`，具体边界见 [RFC-0015](docs/rfc/0015-unified-client-access.md)。

## 已交付，不重新立项

| 范围 | 当前结论 | 保留的边界 |
| --- | --- | --- |
| U0–U5、G1–G3、RFC-0004/0005/0006 | 工具可靠性、单服务多项目、Skills、Notebook、MCP 转发已落地 | 具体客户端/远端链路仍按实际证据判断，不重复造功能 |
| D01–D03、D11 | 正式验收、基线复核接纳、命令终态传播、任务存储并发与损坏处理已修 | 退出 0 不证明测试充分；暂停不等于停止已有命令；不是强断电持久性保证 |
| D04–D06、D14 | 工具表核对、结果保真、文档门禁、Git 文件清单已修 | 当前连接的旧 schema 缺失已消除；其他客户端不能直接外推 |
| D07–D08 | 最小项目 grant 和真实安全标注已交付；ChatGPT 上用 grant 口令授权实测过（审查 §9） | grant 默认只读；`--write` 只给可信主体，不是 OS 隔离，能委派给本机 Agent（§67）；grant 无本机 MCP/远端写能力 |
| D09 | 结局与有界输出落盘，重启后可按已知 id 读取；`list_runs` 只列自己的（0.8.1） | 不恢复进程、不重放；跨重启旧结果不自动成为有效验收证据 |
| D10 | Rust、Web、gld 自身三轮实测（审查 §10–§12）；`list_project_commands` 与 `ci_steps`、装依赖要 `confirm`（0.8.2，§13–§17）；服务模式与浏览器配法（0.8.3，§19–§21） | 就绪只到端口连得上，不验业务；浏览器的截图和 console 记录不进项目、不绑任务 |
| D12–D13 | 0.9.0、0.10.0、0.10.1 发布、校验和、来源证明及兼容验证已有记录（§100、§102、§106） | 下载包验收必须匹配版本；Windows 下载包的版本输出不等于完整节点验收；协议回退不是全面支持新协议 |
| 一键安装与 `gld update` | 一键安装 URL、`gld update` 换版/重启/指纹核对已合并；未发版，真机没测（审查 §177） | 连接器 client_id、授权和地址不变；工具表变了才需 Refresh；手动步骤保留作 fallback |
| Agent 委派（RFC-0009） | `agent_manage`、`gld agent`、`agent-delegation=off/ask/auto`、`agent-approval=all/self`、Agent 名单与默认模型 / 强度、按文件分页读 diff、`--write` grant 委派都已换上，ChatGPT 真机发起、审核、撤销都测过（审查 §42–§69）；2026-10-24 用户定收尾 | 内置六份档案只有 codex 真跑通；qwen、agy、pi、kimi、claude 卡在各家登录（§65）；OpenCode、Qoder CLI、DeepSeek Harness 只给了 `agents.toml` 写法、没装。真要用哪家再装、再调，全局安装先问 |

`gld tool call` 的 CLI 退出码表示工具调用是否成功，这是已确认的契约，**不要再次当缺陷改掉**；
命令结果看 `command_ok` / `exit_code`。

## 当前待办队列

**D17-F、D18-A、D18-B、D18-C 与 D18-D 统一 CLI 均已完成源码实现与隔离 HTTP / 节点集成验收（§139–§166、§169、§194–§196）。其中 D18-C 最后一项断网期间撤销 grant 的运行中测试重连回收与跨主体隔离已在 `c15d7c8` 补齐（§196）。下一步推进 D18-E 其余真实客户端（token / URL / 隧道）工具往返留证。**
依据 [RFC-0014](docs/rfc/0014-trust-boundary-crates.md)；当前结构见 [架构](docs/architecture.md)，F4 证据见审查 §133–§137，F3 见 §131–§132，F2 见 §130，F1 见 §128，E 见 §127，D2 见 §126，D1 见 §124–§125，A/B 与 C 分别见 §122、§123。
执行机制已分别归入 `gld-runtime` 与 `gld-agent`；core 显式传入存储、项目 ID、环境和执行参数，保留授权、审批、任务账本与换代组合。
本机回归与依赖检查通过；远端 CI、真实部署及跨平台运行仍按各自证据判断。

| 归属 | 状态 / 依赖 | 完成标准 |
| --- | --- | --- |
| D17-A 纯授权模型 | 已完成拆分；类型由 D18-A 更新 | `gld-policy` 承载 Grant、AuthContext、CallerId 与文件写入分类；凭据、存储、时钟仍在适配侧；旧 Caller/Principal 已在 D18-A 删除 |
| D17-B 传输机制 | 已实现；首批回归通过 | `gld-transport` 承载 Peer/Transport/ChildTransport 和 Offered/RemoteGeneration；CCNM 与原生节点共用，租约、路由和权限仍由各自调用侧负责；依赖检查随全仓测试运行 |
| D17-C 协议与配置 DTO | 已实现；§123 回归通过 | `gld-protocol` 承载配置、daemon/执行代消息及纯规则，仅依赖 serde/serde_json；进程探测、随机 ID、身份/资源/错误转换与管道 I/O 留 core；固定 JSON 与 browser 权限回归通过，旧类型路径保持，Rust 方法入口调整见架构 |
| D17-D1 工作区文件执行 | 已实现；本机回归与 CI 入口同步完成 | `gld-runtime` 已承载路径、文件/图片/Notebook 和事务补丁；保护目录由 core 显式传入，纯参数范围归 protocol；保留同目录共享锁、调用方版本链与原有错误/JSON；69 个目标 1428 条通过，见 §124 |
| D17-D2 命令与会话执行 | 已实现；本机回归与 CI 入口同步完成 | exec/session/output/runs/WorkspaceRuntime 及唯一 Tokio、脱敏实现归 runtime；core 注入存储/项目 ID、持有授权与账本、组合 Agent；69 个目标 1430 条通过，见 §126 |
| D17-E Agent 适配 | 已实现；本机回归通过 | `gld-agent` 承载 profile/store/run 与唯一进程注册表，复用 runtime；core 保留授权、审批、互斥、换代组合和验收；委派/撤销/环境注入与 70 个目标 1431 条回归通过，见 §127 |
| D17-F 宿主收口 | 源码与隔离本机兼容已验证；线上待授权 | `gld-host` 持有对外监听、OAuth、网关、原生节点连接和 Router/Link，daemon 显式装配；core 保留应用编排与持久存储并禁止反向依赖 |

D17-F 按实际依赖分片，顺序与原因见 RFC-0014：

1. **F1 请求归属与路由输入：已完成。** HTTP 入口计算 ExecutionRoute，Router 消费结果；root_key 共享且旧导入保持，§128。
2. **F2 原生节点连接所有权：已完成。** HubRuntime 创建/关闭唯一 Nodes，同表注入 Router、监听器和 NodeBridge；关闭顺序、重连和同连接换代回归通过，§130。
3. **F3 daemon 装配：已完成。** App 与 ListenerManager 分开并显式创建；daemon 用同一 Router 装配工具、委派、撤销、Planning 与退出，本地路径明确标名，§131–§132。
4. **F4 宿主实现迁移：源码与本机已验。** Router/Link、HTTP/OAuth 与监听凭据、网关、Hub/节点服务端、工作区监听管理五片各自验证（§133–§137）；不将隔离本机测试当作线上连接器或跨机验收。

每片保持可运行并提交验证结果。纯 Rust 归属调整保持工具行为、协议形状、配置和身份不变；新行为另行说明并验证。
D17 源码拆分收口，应用编排和现有凭据存储继续留 core；线上验收不阻塞 D18 的源码任务。

### D18：统一客户端授权与动态项目范围

**2026-11-15 完成 D18-A 模型、新存储与消费者（§139）；2026-12-26 按用户无痛无感知升级要求补齐 OAuth 平滑续接（§194）：已有服务级 `oauth_password`（`hub-oauth`）、历史限定范围 OAuth grant 与已签发 OAuth access/refresh 令牌在升级后自动接入统一 `AccessStore` 并无感续用，仅在用户主动更新口令或撤销 grant 时轮换/作废；无前缀静态 `bearer_token`、`noauth` 与旧 `/mcp/browser/…` 继续停用。**
依据 [RFC-0015](docs/rfc/0015-unified-client-access.md)，OAuth、API token、URL 共用 Grant、稳定 CallerId 与生命周期。
默认 API token、动态包含 Hub 当前及以后登记的全部项目；点名项目才固定范围。
写权限与服务级能力分别显式授予，全部项目不附赠管理员身份，也不包含其他主体的托管空间。

不保留 `grant browser` / `grant ls --reveal` 别名、无前缀静态 `bearer_token`、`noauth` 或旧 `/mcp/browser/…` 入口。
所有外部 MCP 入口，包括专用隧道和单工作区监听，都必须绑定明确 grant；可信本机操作员单独建模。
用户级 Prompt、本机 MCP、托管工作区通过显式 `--service-access` 保留；三种创建凭据统一轮换，OAuth 轮换使旧 access/refresh 失效。
既有 OAuth 连接器（`oauth_password` / `hub-oauth`、历史 OAuth grant 及升级前已签发 OAuth access/refresh 令牌）升级后自动摘要迁入并无感续用（已在 2026-12-27 本机在线验证，§194–§195）；无前缀静态 Bearer 与旧浏览器 URL 凭据按统一 `gld grant` 重建。
当前源码与 CLI 已打通 `token`、`oauth`、`url` 三类凭据签发、运行中在线轮换、`--service-access`、`--origin`（URL 默认放行 Chrome 商店版 SuperAssistant）以及 `bind-tunnel` / `unbind-tunnel` 在线绑定（守护进程协议 **23**，§195）；已撤销 grant 的委派任务在重启接管与本机放行前均执行持久复核（§195）。

**代码顺序：D18-A → B → C → D → E；D17-F 源码前置已完成。**
D18 源码开发不等待线上部署或 D16-M2/M3 的长线真机收尾，真实客户端与切换演练在 E 分别留证。
下面是唯一的阶段状态表，详细契约与验收矩阵在 RFC-0015。

| 阶段 | 状态 / 依赖 | 完成标准 |
| --- | --- | --- |
| D18-A 模型与新存储 | 已完成；§139；双向握手补漏 §140；OAuth 平滑迁入 §194 | AllProjects / Selected、稳定 CallerId（含 Actions 工作区）、显式服务能力；单一新 schema 与单写者；先保存后发布；既有 OAuth 一次性摘要迁入、全新安装保持零授权；严格 wire 与版本拒绝 |
| D18-B 认证与生命周期 | 已完成（§141–§152、§194–§195） | OAuth/token/URL 同服务共存；隧道和单项目入口纳入统一授权；三类凭据签发/轮换/撤销与用途隔离；支持升级前 OAuth 令牌无感续用与刷新换发 v3 |
| D18-C 动态范围与远端 | 已完成源码与隔离集成验收（§141、§156–§166、§195–§196）：本机动态范围、CCNM 写槽/撤销、原生节点读写补丁与在线回收/重连对账、离线 Cargo 测试断网恢复/防重放/断网撤销重连回收与跨 grant 隔离（`c15d7c8`）、节点 `NODE_*` 错误契约收口均已通过 | 新增、删除、重加成员按当前策略生效；CCNM 按 CallerId 隔离唯一写槽，Selected/All 使用同一写权限；节点转发保留身份与权限上限，错误码统一为 `NODE_*` / `MACHINE_*`，版本不支持明确拒绝 |
| D18-D 命令与接入文档 | 已完成源码、文档同步与真实 daemon HTTP 集成验收（§169、§194–§195） | 统一 `gld grant add/ls/rotate/rm` 与 `bind-tunnel`/`unbind-tunnel`（支持 `--via token|oauth|url`、`--service-access`、`--origin`）；删除 `grant browser`、`grant ls --reveal` 及旧创建 IPC DTO（协议 23）；保留 `gld secret` 维护 `oauth_password` 无痛兼容；`docs/cli.md` 与用户接入文档一致 |
| D18-E 集成与切换准备 | 本机 OAuth 连接器无感升级已在线验证（§195），历史隔离演练已验（§142）；待补 token/URL/隧道真实客户端工具往返留证 | 新权限、会话、撤销、格式与版本拒绝矩阵及全仓检查通过；三类真实客户端完成工具往返；隔离切换演练保留原件，未实测项据实列出 |

B / C / D 已落地关键边界：

1. **B1–B2 已完成：**core 每请求验证凭据当前材料、状态和期限；三种材料共用用途/期限与原子提交，创建默认 `token`/All/只读/无服务能力，Selected 共用 Hub 解析稳定 ID 并校验读取限制，秘密仅在签发/轮换时单次交付（§141–§144）。
2. **B3 与 D18-D CLI 已闭环（§145–§152、§169、§194–§195）：**运行中 daemon 下通过 `gld grant add/rotate` 与 `gld grant bind-tunnel/unbind-tunnel` 在线创建、轮换与绑定三类凭据及隧道均已由 CLI 真实 HTTP 集成测试覆盖（`token_grant_cli`、`oauth_connector_flow`、`browser_grants`、`openai_tunnel`）；服务级 `hub-oauth` 在 `gld grant rotate` 下明确引导走 `gld secret regen oauth_password`，避免 `profiles.json` 与 `grants.json` 分叉。
3. **已完成（§153、§189、§195）：**Hub、工作区 MCP 与 Actions 监听器的 OAuth 发现地址及 OpenAPI `servers` 均按当前配置实时重算；`run_health_checks` 已改用 `auth::discovery` 探测根路径 `/.well-known/…` 客户端发现地址（收口 §178）。
4. **剩余限制（按需处理）：**同一 OAuth 监听器已授权动态客户端上限仍为 50 个（需有效确认口令才能注册落盘，匿名 pending 独立限额 10 个且 24 小时自动淘汰）；真遇到占满场景再补客户端列表清理命令。
5. **已完成（D18-C，§195）：**重定义节点错误契约。`crates/core/src/{hub/mod.rs,generation/child.rs}` 与 `crates/host/src/generation/{router,link}.rs` 已移除笼统的 `NODE_RESULT_UNKNOWN`，与 `Nodes::call` 及 `docs/concepts.md` 统一：请求发出前认证拒绝报 `NODE_AUTH_REQUIRED`（`retryable: false`），桥接未就绪或写管道前断开报 `NODE_REGISTRY_UNAVAILABLE`（`retryable: true`），请求发出后管道超时/EOF 报 `NODE_OUTCOME_UNKNOWN`（`retryable: false`）。
6. **待办（D/E 定）：**D18 之后单工作区 MCP 监听器没有 CLI 启动入口（原 `gld start` 只起 Hub 入口，审查 §153 注记）；是否补、补成什么形状留给 D/E 决定。

### 产品功能与真实场景验收

**产品验收入口仍是 D16-M2 的真机收尾，再完成 D16-M3 的同一公网入口验收。**
M0/M1 的实现、发布和本机部署均已完成；Hub 公钥钉住与逐条签名已按用户选择 A＋B 实现（§92），命令运行/查询/停止也已完成，不重新立项。
M2 的安装脚本、自启动、诊断和代理已发布；Linux/macOS 有部分真实证据，但还不能据此宣布三平台完成。

按下列顺序认领，每次记录 Hub 与节点的实际版本和 `build_commit`，沿用已有验收矩阵，不另造状态系统：

1. **Windows 普通账号完整 M2。**用生成命令安装固定发布包、配对、设置三级项目权限，验证计划任务、登录与整机重启回连、doctor、停用和 leave；校验和错误、升级失败保留旧配置和用户文件。结束条件是安装到退出的整条链路通过，不能只用 `--version` 代替。
2. **干净 Mac 与真实开机。**在没有旧 gld 的环境走完整安装/配对/launchd 链路，核对 Mac 和 Linux 整机重启后回连与身份保持；验证 Linux 自动开启 linger 及失败提示。现有 systemd 账号预先开了 linger，enabled 状态不等于已做开机验收。
3. **单一公网入口的三平台 M3。**Windows、macOS、Linux 经同一固定 HTTPS/WSS 入口，由一个真实连接器复用 §103 的路由、读写、命令输出、权限/路径负测、每机单连接、断线及升级矩阵；补真实直连/CONNECT 场景和两个真实 OAuth 主体的结果隔离。三类节点的矩阵均通过并留存对应版本证据后，才进入 L0。

没有对应设备或执行授权时保留具体缺口，继续可独立完成的准备；不以跨平台编译、SSH 隧道或同机节点代替未完成的真机项。
原生项目开发路线不以 CCNM 为前置。后续以不安装 CCNM 也能完成「读文件 → 改代码 → 跑项目测试 → 读结果」作为验收；已有 CCNM 适配保留，是否接其他工具等有明确需求再定。

产品顺序保持 **M0 → M1 → M2 → M3 → L0 → L1**。并行维护线先验真实连接器跨执行代的读写、长命令与身份保持，再考虑 RFC-0008 的宿主更替；它不成为 M2/M3 前置。

`~/.agents/prompts` 和项目级 `.agents/prompts` 已随 D15-P1 部署，不自动执行或注入 Prompt；授权边界见
[RFC-0012](docs/rfc/0012-agent-prompts.md)。D15-P2 只补指定 Prompt 的实际读取，无需再次安排换装。

| 归属 | 状态 | 下一步与完成标准 |
| --- | --- | --- |
| D15-P1 本机 Prompt 读取 | 已实现、验证并部署 | `prompt_manage` list/read 已落地；用户级仅完整认证可见，项目级按原授权；模块与权限负测已通过。实际说明见 concepts/security，设计见 RFC-0012 |
| D15-P2 真机与连接器验收 | 真实连接器 list 已通过；还缺指定内容读取 | §99 已用原 OAuth 身份调通 `prompt_manage action=list`；文件名 `debug.md`、`refactor.md`、`review.md` 已核对，正文未读。下一步读取一份用户指定 Prompt，不重做部署或 OAuth 授权 |

**2026-10-28 用户调整范围：**基础桌面功能保持轻量并跨平台；不要求每个用户安装 ccnm、Cua，
也不要求每台目标机各配一条穿透。一个 Hub 对外提供同一连接，目标机安装 gld 后主动连回，
用户通过生成的安装/加入命令完成接入。方案与验收以
[RFC-0013](docs/rfc/0013-native-machines-and-desktop.md) 为准，替代 RFC-0011 的默认路线与排期；
[RFC-0011](docs/rfc/0011-computer-use.md) 保留为历史选型和已实现 probe 的依据。

**追加约定：每台机器只建一条 WSS 连接，直接承载标准 JSON-RPC 2.0。**不做 RFC 8441/HTTP2 WebSocket、
自定义 resume/ack/消息重放协议或每项目/每主体连接池。复用 `bridge/peer.rs::Peer<Transport>` 与
现有 `handle_request`；普通退避重连已在 M1 接通（§87），发送后结果未知不自动补发，运行查询继续使用现有 session/output 工具。
M0/M1 已接通并发布配对、持久身份、可信调用方、项目读写及命令生命周期，详见 §85–§100。
这些能力已随当前本机版本部署；三平台安装与公网验收仍按 M2/M3 收口。
桌面采用 XCap、Enigo、按需 Arboard/open 的方向保留，但推迟到多机项目链路全部验收后；本阶段不引入桌面依赖。
ccnm 的 remote_* 接法继续兼容，浏览器继续复用 Playwright。OpenAI 专用 MCP 隧道不是通用节点入口，
需要另有一个节点可达地址；默认新用户只在 Hub 配一次稳定 HTTPS/WSS 入口。
三平台能力按真实会话/权限报告，Wayland 单独验证，不以跨平台编译代替真机截图和输入。

| 归属 | 状态 | 下一步与完成标准 |
| --- | --- | --- |
| D10-W0 通用任务空间 | 代码已部署；默认关闭，真实连接器启用场景待验 | `work_session` start/status/list、持久登记、旧工具路由、主体归属和 prune 保护已完成；隔离 HTTP/重启证据见 §78。本轮不改变默认开关 |
| D10-W1 产物与回收 | 代码已部署；随 W0 使用，真实连接器场景待验 | 有界启动扫描、持久游标、停止收回与关闭后图片预览已有回归（§81）；不提供周期定时器、硬配额或外置 provider 资源管理 |
| D16-M0 原生节点窄链路 | 已验证、随 0.9.0 发布并部署 | 专用凭据、持久身份、显式共享、每机单连接及只读路由已完成（§85）；保留为既有能力，不重新立项 |
| D16-M1 配对与项目执行 | 已验证、随 0.9.0 发布并部署 | 文件写入、公钥钉住与逐条签名、超大回包、超时、`--run`、会话查询/停止和权限修复已完成（§91–§97）；真实双 OAuth 主体 HTTP 验收放入 M3 补项，远端非项目空间后续复用 W0/W1 |
| D16-M2 一条命令安装接入 | 实现已发布进 0.10.0；真机验收未完成 | 邀请、安装脚本、自启动、doctor、CONNECT 已有集成及真实 launchd/systemd 证据；Windows CI 仅装包跑版本。当前收尾入口是上面的 Windows 完整链路、干净 Mac 和整机重启验收（§101–§102） |
| D16-M3 单入口三平台项目验收 | 部分通过；不依赖桌面 | §103 的 Linux/macOS 75 项走 SSH 隧道；§104 的真实 TLS、CONNECT、ChatGPT 读写命令只覆盖同机节点。剩 Windows 节点、两台远端同一公网入口及完整三平台矩阵；§106 已删临时节点，本轮未重跑这些测试 |
| D10-L0 轻量桌面观察与打开 | 排在 M3 后；正式桌面工具未实施 | macOS 的 doctor/authorize 已部署、系统录屏前置已验证，项目命令放行仍须按需选择（§109、§111、§113）。后续才实现 status/targets/screenshot/open 与对应平台验收，不将前置工具算作 L0 完成 |
| D10-L1 基础输入与远端桌面 | 排在 L0 之后；未实施 | Enigo 输入、按需剪贴板；中文/换行/快捷键、DPI/显示变化、两任务争用、停止/断线负测；不做录像或长动作队列 |
| D10-C0 旧 Cua 路线 | 默认路线暂停；既有 probe 保留 | 已有协议预检9项回归、全仓1142项通过的事实保留，见审查 §82；不再继续默认安装或扩建，不作为 L0/M0 前置，不回滚 W0/W1 |
| D10-C2 / W2 托管浏览器 | 后续按实际需要，沿用 Playwright | 任务级 profile、下载/截图、产物与资源回收；不影响旧 browser 转发，不排在基础桌面与原生多机之前 |
| D10-C6 Android 按需演进 | P0 平台原语加固、P2.1–P2.3 内核解耦与 `node-core` Cargo 特性裁剪（`f5d08ed`）、P1 Windows Job Object / 8.3 短路径 / IPv6 端口 PID 查询及 Windows 11 测试机全仓 9 个 crate 真机单测（1,106 passed / 0 failed）与跨平台缺陷修复（`06f7422`、`6da621f`、`871e3b5`、`a6399e5`）均已完成（审查 §192–§197）；Android NDK 交叉门禁、Termux 节点与宿主 App 内嵌 SDK 按需触发 | 设计与 P1–P4 分步计划见 [RFC-0018](docs/rfc/0018-architecture-refinement-and-cross-platform-plan.md)；不引入 Appium，排在桌面三端 M2/M3 之后按需认领；iOS 本机自动化不纳入 |
| 补丁失败的原因分布 | 10-24 又数了一次（审查 §72），维持逐字比对 | 10-18 之后 287 次补丁失败 10 次（3.5%），诊断里 `anchor_not_found` 12、`context_not_found` 5、`context_ambiguous` 3、`context_drifted` 1，缩进、行尾空白、标点 0；10-18 那次 30 个原因里缩进 2 个。再攒一阵，`indentation` 等明显变多再议 |
| 用户规则送到 ChatGPT | 已部署（2026-10-18，审查 §32） | `gld context -w gld` 里全局规则和仓库 `AGENTS.md` 都打 ✓。看 ChatGPT 下一轮经 gld 开发：提交说明有没有类型前缀和正文、文档有没有照规则写、撞到 gld 的毛病有没有写出来。没改善再考虑工具层提醒（比如回包里报未提交改动量）。见审查 §26。10-24 复核（§72）：这一周 ChatGPT 没在 gld 仓库里开发，没法验；别的仓库里 9 个提交 2 个带正文 |
| 零中断升级（RFC-0008） | 稳定宿主基础与工作区交接代码已部署；工作区交接尚未进入正式发布包，仍非零中断 | §107 的隔离换代、读写和交互命令测试已过；真实连接器跨执行代、在线 `gld daemon upgrade`、Linux/Windows 仍缺证据。先补现有能力的实际验收，再考虑宿主更替；`host_handoff=false`、`zero_interruption=false` 的边界保留 |
| 任务收尾与大输入回传 | 10-18 随 `4a6d098` 换上（审查 §32、§33），没从连接器专门验 | `8fb5e31`、`63719bc`：收尾可只读重试、附加摘要失败不覆盖终态、命令回显有界；新增 8 条回归先失败后通过，全仓 test / clippy / fmt 通过，见审查 §27，复核见 §28。是预防性修复，记录里没见过 `finish` 被重试；等 ChatGPT 真重试一次 `finish` 或撞到命令回显截断时再看回包 |
| Claude Code 插件带的 skill | 已推送、三台已装（2026-10-22，审查 §38） | `02e1afb`：Skill 自动发现认 Claude Code 开着的、装着的插件里的 skill，名字带插件前缀（`exa:search`），不扫 `marketplaces/`。新增 6 条单元测试先红后绿，开发机真实主目录上 94 → 97 个，见审查 §37；扫哪些目录现在写在 concepts.md「本机和项目里的 Skill」。复核后补了市场清单只读一次（`f282abe`）；三台换成 `fba39d0`，本机 `gld context -w gld` 已多出 `exa:exa-agent`、`exa:search`、`frontend-design:frontend-design`。managed 策略、插件 `commands/`、claude.ai 同步的插件没做，真遇到再加 |
| 经 gld 开发时的摩擦（§28、§72、§85、§89、§114、§115、§116、§123、§126、§196–§197） | §196–§197 发现 `exec_command` 执行 `python3 -c` 时字符串字面量含系统工具路径易触发解释器写路径启发式误判 `WORKSPACE_PATH_PROTECTED`（改用 `argv: ["python3", "-u", "-"]` 经 `stdin` 传脚本可稳定规避）；`gld tool call` 的 `key=@file` 仅按字符串注入（传 JSON 数组/对象需用 `key:=json` 或 `--args-json`）；历史 `workspace_context` 偶发 `-32603` 沿用原记录 | 忽略文件引起的基线误报已有 `e32023c` 修复记录（§72–§73）；旧 glob 过滤已修复（PR #3，见 §116）；解释器只读调用外部可执行文件路径与外部写入路径的词法区分留待按需精化 |
| 一键放行全部命令 | 10-23 22:34 已换上（审查 §60、§61） | `6a840e2`：`gld set <项目> command-policy=all` 放开白名单和 `confirm=true` 这些限制类关卡，删 `.git` 等照拦；本机 `gld set` / `gld ls` 提示风险，AI 那边初始化说明、`list_workspaces`、`workspace_context` 告知、绕过关卡的命令回包带 `policy_bypassed`。ChatGPT 没被提示就从 `list_workspaces` 看到并转告了风险，两条绕过关卡的命令它都认出来（§62）。GPT Actions 侧已补 `actions.command-policy`，已合并进 main（PR #4，审查 §117）；本机还没换装，装着的二进制里还没有这个字段 |
| `gh` 三层分级与白名单增删 | 已合并进 main（PR #9，审查 §120），本机未换装 | 按用户 2026-11-21 确认的方案 A：`gh` 分只读直接放行、日常写 `confirm=true`（配 `gh:write` 免确认）、高危/凭据与 `--` 透传/`--admin`/`--visibility` 硬拒（原因码改名 `github_command_not_allowed`）；`gld set` 的 `allowed-commands` 与 `actions.allowed-commands` 支持 `+=` / `-=` 并在锁内原子更新 |
| 重启前等空闲 | `restart` 的检查本机已换上、实测通过（2026-10-22，审查 §40、§41）；`gld daemon stop --if-idle` 已合并进 main（PR #10，审查 §121），本机未换装 | `825b74a`：守护进程起的命令还在跑时 `gld daemon restart` 不重启、按项目列出来，`--force` 照旧；读盘上的运行记录，换装前用新命令行对着旧守护进程实测拦住了。另外两台换装时用的就是新检查。launchd / systemd 那条路径用 `gld daemon stop --if-idle && launchctl kickstart …`，查的是同一段（命令和委派的 Agent 都看），集成测试已过；真实 launchd 下还没跑过，下次本机换装时实测。不带 `--if-idle` 的 `gld daemon stop`、`gld restart`（服务重启）没加检查，真有需要再说 |

所有部署、grant 创建/撤销、CI 推送、本机升级和发布仍须取得对应授权。

## D19 模块化节点与 shun；D20 可选自主推进

2026-11-22 用户要求：每个执行环境有轻量节点，按需提供截图、命令、打开应用等系统能力，
支撑 shun 与适合的 Herdr / ocra 类能力，并将实施任务落成 Markdown。
设计、30 个子任务及验收条件见 [RFC-0016](docs/rfc/0016-modular-node-capabilities-and-shun.md)。
本节是唯一状态入口；RFC 不再维护完成清单。最初研究、独立审查与文档验证记录见审查 §150；
各模块已实施范围以下表为准，shun 的实现状态仍由其自身任务文件维护。

2026-12-26 用户决定停止微信接入并移除微信 ClawBot / iLink 桥接（原 D21）与未接线的内置主控 Bot 会话存储（原 D20-B `conversation` 模块及 RFC-0017）；`list_workspaces` 返回的 `caller` 身份元数据与 D20-A 确定性完成证据／委派恢复契约保留。同轮完成编码 Agent 委派合成 `executable_paths` 与 Windows 进程树接线、Linux/Android 平台原语加固、`list_workspaces` 缺失目录 `available=false` 标记、Cloudflare 临时隧道控制面域名误提取与提前退出假就绪修复，以及 [RFC-0018](docs/rfc/0018-architecture-refinement-and-cross-platform-plan.md) 首轮优雅化切片（`gld_runtime::path_clean` Windows `\\?\` 与 UNC 路径还原、系统可执行文件查找去重、`gld-agent` 条件变量事件驱动唤醒、`hub/mod.rs` 按职责拆分子模块、无 CCNM 成员时按需隐藏 `kind=remote` 双轨说明，见审查 §192–§193）。

2026-11-30 已用 Archify 交付[架构图集](docs/architecture-atlas.md)；2026-12-26 已删除已退役视图并更新 `runtime.json`、`records.json`（已同步到 A1.3/A1.4），对应 `runtime.svg`、`records.svg` 待下一次本机 Archify 导出刷新。

**已完成（§188）：**§181 的 check 命令落盘明文已修复；声明时先脱敏，旧命令只读回包脱敏、下次写入替换明文。本机未换装。

**已完成（§196，`76dd9e8`）：**收口 §182 / §184 的本机真人 CLI 决策与 AI 子进程执行边界隔离（本机未换装）。`gld planning mode|goal|plan` 与 `gld agent approve|deny|dismiss` 在守护进程 IPC 侧按对端进程凭据 PID 加进程祖先链（`Platform::process_lineage`）核对是否源自 `gld` 派生的 `exec_command` 或编码 Agent 子进程，在 `--no-autostart` 直连侧按 `GLD_AI_SUBPROCESS` 实例令牌与落盘 `active_pids` 祖先链双重拦截（防清空环境变量绕过），命中一律拒绝并返回 `HUMAN_OPERATOR_REQUIRED`；同步修复 macOS `PROC_PIDT_SHORTBSDINFO` 64 字节结构体 ABI 错配。

当前优先完成 D18 的远端授权与切换，进度以[上面的阶段表](#d18统一客户端授权与动态项目范围)为准。
M0 → M1 → M2 → M3 → L0 → L1 的顺序不变。D19 可先完善协议样例与局部设计；
D20 无桌面路径可在自身前置完成后并行推进，不必等待所有 GUI 后端。

| 归属 | 状态 | 子任务与完成标准 |
| --- | --- | --- |
| D19-A 模块与授权基础 | A1 契约样例已落（§155），A2-A4 未实施 | A1 能力 / 身份契约样例只进 protocol/core，未接运行时、CLI 或工具表；A2 模块装配与退出；A3 同用户 GUI helper；A4 显式能力授权。关掉可选模块不影响连接器和无关命令；AllProjects / service-access 不自动扩权 |
| D10-L0 观察与打开细分 | 沿用上表状态，未实施正式桌面工具 | L0.1 状态 / 目标；L0.2 截图 / 坐标 / 产物；L0.3 类型明确的打开；L0.4 三平台真机闭环。仍排在 M3 后，不另起桌面项目 |
| D10-L1 输入细分 | 沿用上表状态，未实施 | L1.1 租约 / 目标；L1.2 输入 / 停止；L1.3 显式剪贴板。过期画面、断线、撤权与会话切换不继续输入 |
| D19-S 会话 provider | 已落规划，按真实需要实施 | S1 统一观察契约；S2 复用 SSH/tmux/Agent；S3 Herdr TUI；S4 Herdr Core；S5 确认 ocra 项目后决定适配。TUI 与 Core 分开；provider done 不完成 Goal |
| D19-T 终端契约 | 条件研究，未恢复内建 PTY 开发 | T1 实际场景与已有 provider 能力矩阵；T2 字节流 / 背压 / owner / detach 验证。先复用 shun SSH/tmux；仅在有可复现缺口时另定内建 PTY 范围 |
| D19-C shun 消费契约 | 已落规划，未实施；shun 当前队列不变 | C1 只读 API 样例；C2 身份 / RoutePlan / 终端；C3 截图与打开；C4 任务控制。GLD 提供接口与联调证据，shun 在其 R54 等任务下维护自身实现状态 |
| D19-Q 独立性与交付 | 随模块实施，尚无本轮产品验收 | Q1 故障 / 权限矩阵；Q2 打包 / 升级 / 资源预算。编译与样例不替代真机证据；分别标明 PASS / FAIL / NOT_RUN / BLOCKED |
| D20-A 自主项目推进 | A1.1 源码与隔离验收完成（§172–173）；A1.2 已合并（PR #28，§180）；A1.3 已合并（PR #29，§181）；A1.4 已合并（§182，修复见 §183，真人/AI CLI 边界收口见 `76dd9e8` / §196）；A3.1 已合并（PR #32，§184），A3.1b 审查补修见 §186，A3.1c 叫停竞态见 §191；A3.2 待 M3；A2、A4–A6 待实施 | A1 完成证据；A2 managed worktree / 跨机输入；A3.1 本机委派的派发记录、幂等与失联对账；A3.2 跨机租约；A4 事件 / 预算；A5 一个真实项目闭环；A6 按需 provisioner。复用既有 Task / Plan 记录，未知副作用不盲目重试 |

### D20 当前实施顺序

| 工作项 | 当前状态 | 前置与交付点 |
| --- | --- | --- |
| A1.1 只读完成检查 | 已完成；定向回归、全仓 78 目标 / 1609 测试、严格 Clippy 与格式通过；非法 action 记账缺陷另已修复（§172–173） | Goal / Plan 结构、显式任务与验证记录引用；不自动判定完成，不改人工验收 |
| A1.2 任务与检查关联 | 已合并（PR #28，§180） | 显式必需任务／检查／审查／产物／豁免，沿用现有存储和归属 |
| A1.3 当前快照证据；A1.4 完成接线 | A1.3 已合并（PR #29，§181）；A1.4 已合并进 main（PR #30，§182），后续修复见 §183，本机真人 CLI 与 AI 子进程硬隔离已在 `76dd9e8` 收口（§196） | 过期、失败、未知或未运行均不能通过；正式完成与人工批准分开，AI 子进程不可自审或自批 |

首个集成目标是 shun 能查看授权机器、workspace、任务和已有会话，并回到原终端继续。
桌面观察 / 打开随后独立交付，再增加输入。Herdr adapters 按实际使用选择；
ocra 的具体项目尚未确定，只阻塞其 adapter，不阻塞通用能力。
managed worktree 已进入 D20-A2；不再作为无归属的远期待办。普通 exec 与真 PTY 的边界继续保留。

## 等遇到再做

不排进默认开发，条件出现了再认领。

| 项 | 什么时候做 / 怎么做 |
| --- | --- |
| SuperAssistant 当前版本网页实测 | 已有 browser URL 功能已实现并换上（§23–§25），实际配置仍按 [接入文档](docs/connect-clients.md#deepseek-网页与-superassistant)；地址由用户在终端创建。这里仅保留现行网页链路的实际排障，新统一入口、API token 与动态全部项目已进入 D18，不再留在“等遇到再做” |
| OpenAI Secure MCP Tunnel | 代码已实现（`b4bb400`，审查 §70），10-24 15:59 已换上（§71），没连过真隧道。真要用时：Platform 建隧道（关联要用的 ChatGPT 工作区）和有 Tunnels Read + Use 的 Runtime Key，`brew install openai/tools/tunnel-client`，`gld share --tunnel openai:<隧道 ID>`。会顶掉现在的自建公网地址，切之前用户定。遇到问题再修，结果记审查 |
| Windows CI 下一组测试 | 改到 Windows 相关代码时，从 `run_records.rs`、按 cwd 找项目（8.3 短路径）里挑 |
| ChatGPT grant 的两处没验 | 真实共享场景时：删了 grant 用同名重建、逐字核对 ChatGPT 拿到的回包（审查 §9） |
| 经 ccnm 的真实 SSH 场景 | 接入远端项目时：真实 SSH、会话寿命、节点归属；RFC-0005 远端用户级 Skill 附件先查有没有后续证据，没有再补。本机管道测试不替代它 |
| 远端参数能力协商 | 真实远端需求出现时：`bridge::session::Offered` 现在只比工具名和顶层参数名，可以改成也认 `additionalProperties`，多带的参数在本地就拦住；租约可见性/续租同理。不把远端后台命令升级成永久 Job |
| 项目命令确实要某个密钥 | 有真实需要时再设计显式放行（按项目、按名字）；现在名字像密钥的一律扣下，要密钥的测试让用户自己跑 |
| 单项目监听器的内部代码 | 删之前先确认 GPT Actions 等没有别的消费者（RFC-0004） |
| 代码签名、公证/平台信任体验 | 面向普通用户分发、取得账号与证书后；构建来源证明已完成，不和代码签名混成"未做" |
| frp 假客户端测试偶发失败 | 审查 §175 记录：全量跑时 `tunnel::frp::client::tests::an_frpc_older_than_the_toml_format_is_rejected_with_the_reason` 失败过一次（假 frpc 返回 Ok），单独重跑 5/5 通过、原因未查；再出现时查并发下假 frpc 的状态残留 |
| D13 新一代协议、动态工具变更通知 | 有明确目标客户端需要且已有兼容用例时；不因版本日期新就迁移 |
| grant 原地调整范围、服务端审批 | 三种凭据的期限/轮换、统一入口与动态项目范围已进入 D18；在线调整范围、服务端审批仍等明确场景，不扩建角色系统或旧授权转换机制 |
| Harness 锁等待上限、断电耐久性、记录清理/配额可配置 | 出现长时阻塞、恢复或磁盘需求时；当前缺口见审查 §7，不能宣称已有严格上限/强耐久保证 |
| 文件版本号在 Linux 上分不清几毫秒内的等长改动 | 版本号是大小加修改时间，Linux 时间戳 4 毫秒一格（审查 §33）。真遇到漏检，或者要做脚本高频改文件的场景时，和 ccnm 一起把 inode 之类加进版本号（两边的 `version_of` 必须一字不差，不能只改 gld）。要不要做由用户定 |
| 语义导航、CI/PR 写操作 | 有真实用例和授权后分别接入；managed worktree 已进入 D20-A2，按工作树文件与共享 Git 元数据两级协调，见 RFC-0016 |

**用户定了不做：**让调用方传环境变量（`exec_command` 不收 `env`，审查 §16；和"项目命令拿不到像密钥的变量"是两件事）、`migrate` 角色（§15）。
内建真实 PTY 仍不纳入默认开发；D19-T 先验证已有 provider 的终端契约，有实际缺口再单独定范围。
另起单项目 MCP 主服务、第二套 Goal/Plan/Task、完整 IDE/部署平台也不纳入；
没有必要为了补齐旧路线 L0–L6 的所有格子而无限扩展产品。

## D10 往下走的原则

- **复用现有执行器。**服务模式就是 `exec_command` 加一个参数，不引入第二个执行器；gld 自己的 MCP 服务就绪，
  和被开发项目的业务服务就绪，是两个不同对象。
- **浏览器和本机 MCP 不继承项目沙箱。**不默认接管个人登录态、不公开 dev 端口；证据要留就存成项目文件并关联任务，
  不先造通用上传下载平台。修代码后旧证据失效；截图不能替代错误检查。
- **任务发现只认已声明的入口。**Makefile、pyproject、go.mod 等等真实项目要用时再解析；发现不执行、不自动装依赖。

## 旧路线如何归并

旧路线 L0–L6 的定义见 [hub 路线](docs/reviews/2026-09-19-hub-development-roadmap.md)。L0 的原工具修复收口；L1 的最小
grant / Runtime 所有权已落地但不代表多租户强隔离；L2 已有验收、运行记录和 `list_runs`；L3 的浏览器流程靠本机 MCP 转发加
隔离配法；L4 的 Skills/Notebook/MCP 已做，语义导航按需；L5 的 gld 自身发布流程已有证据，不等于能代管任意项目的发布；
L6 仍是经 ccnm 的可选委派，不是基础版本门禁。

每次接手先读本文件当前队列、审查里目标 D 项的最新一节、当前源码与 diff；认领一个可验收的小项，不按旧缺陷标题批量开工。
当前状态只改本文件；审查追加事实和证据，不再维护另一张独立待办表。版本号由实际交付和兼容性变化决定，
不先许诺一次做完"0.9 全生命周期"。
