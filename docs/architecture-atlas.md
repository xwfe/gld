# GLD 架构图集

先看运行架构，再按需要打开编译依赖、微信链路、数据归属或主控演进。文档直接展示 SVG；下载或在本机打开同名 HTML，可以缩放、查看组件说明和源码引用，并在相关图之间跳转。

本组图由 [Archify](https://archify.si/) 生成，源码证据固定在 GLD 提交 `adf5b507fe3783915ff518fab2d29c61d4d48a6b`（2026-11-30）。图描述该提交的代码和已记录的设计；运行服务的部署与验收进度统一见 [task_plan](../task_plan.md)。文字架构说明见[架构](architecture.md)。

## 怎么读

| 视图 | 回答的问题 | 范围 |
| --- | --- | --- |
| [运行架构](#1-运行架构) | 谁接收请求，在哪个进程执行，怎样到达本机或远端项目？ | 源码中的进程与信任边界 |
| [crate 依赖](#2-rust-crate-依赖) | 哪些职责可独立维护，依赖往哪个方向走？ | 编译期的直接内部依赖 |
| [微信消息流](#3-微信消息与授权) | 微信消息何时调用 GLD，何时可能调用模型，结果怎样返回？ | 当前命令模式 |
| [数据归属](#4-规划任务证据与恢复记录) | Goal、Plan、两类 Task、命令记录与微信回执分别由谁保存？ | 既有记录及 A1.1 的读取边界 |
| [主控与多机演进](#5-主控-bot-与多机目标架构) | 自然语言、多项目规划、模型路由和持续推进怎样接入？ | RFC-0016 / 0017 的目标职责 |

图中的状态文字分别表示“源码已实现”“仅契约样例”“规划”或“条件研究”。角色颜色表示组件类型，不能代替实施状态。箭头上的授权、审批、项目类型和 provider 条件都是实际分支的一部分。

## 1. 运行架构

[打开交互图](diagrams/gld-architecture/runtime.html) · [查看可编辑源文件](diagrams/gld-architecture/runtime.json)

![GLD 运行架构与项目路由](diagrams/gld-architecture/runtime.svg)

同一个 `gld` 二进制可以作为 CLI、常驻宿主、执行代或原生节点运行。常驻宿主持有监听器、配置写入口、授权事实源、节点连接和执行代路由；执行代通过私有管道接收经过鉴权的请求，承载 Hub、工具和工作区执行资源。crate 名称不表示独立服务。

项目工具调用到达 Hub 后仍需指定工作区，并按当次授权选择三类出口；列出项目和部分服务级操作另有入口：

| 项目类型 | 实际路径 | 阅读限制 |
| --- | --- | --- |
| Local | 当前机器的工作区工具与执行资源 | 继续检查路径、工具表、Planning 和执行策略 |
| Native | 执行代经宿主 NodeBridge / Nodes，使用节点已有的上行连接 | 当前验收覆盖限定项目读取、补丁和离线 Cargo 会话；其他能力分别验收 |
| CCNM Remote | 通过 CCNM 的 stdio MCP bridge 适配远端工具 | 是另一条接入路径，不是原生节点的必经层 |

Agent 委派和机器 MCP relay 也有各自的授权与配置条件。网络调用不能声明 `LocalOperator`；`gld-runtime` 的工作区路径和命令策略不等于操作系统级沙箱。CLI 的进程内直连与常驻 daemon 共享应用用例，但进程寿命和内存会话不同。

来源：[入口与进程说明](architecture.md)、[crate 边界设计](rfc/0014-trust-boundary-crates.md)、[统一授权](rfc/0015-unified-client-access.md)。各组件的具体代码位置保存在交互图及 JSON 的 `sources` 中。

## 2. Rust crate 依赖

[打开交互图](diagrams/gld-architecture/crates.html) · [查看可编辑源文件](diagrams/gld-architecture/crates.json)

![GLD Rust crate 的直接依赖](diagrams/gld-architecture/crates.svg)

箭尾组件依赖箭头指向的组件，图中只画直接编译依赖。CLI、daemon、host 负责入口与宿主装配；core 负责应用编排；policy、protocol、transport、runtime、agent 分别承担纯规则、数据契约、通信资源、工作区执行和 Agent 进程管理。进程通信见运行架构。

`gld-policy` 不做 I/O；`gld-protocol` 不拥有凭据存储或 provider SDK。runtime 与 agent 的执行资源和生命周期按职责分开；底层 crate 不反向依赖 core。共享 `toexec-*` 属于库依赖，未画成外部服务。本图只展示 workspace 内部依赖，第三方库以各 `Cargo.toml` 为准。

来源：[现有 crate 职责表](architecture.md#按信任边界组织-crate)与各 crate 的 Cargo 清单。

## 3. 微信消息与授权

[打开交互图](diagrams/gld-architecture/wechat.html) · [查看可编辑源文件](diagrams/gld-architecture/wechat.json)

![微信命令、授权与结果回传](diagrams/gld-architecture/wechat.svg)

当前适配器接收绑定本人私聊，把命令映射为已授权的 HTTP MCP 请求。`/projects`、`/use` 查询当前目录；默认 AllProjects 自动跟随 GLD 登记项目的增删。`/use` 只设置后续消息的默认目标，每次实际派发仍有明确的项目 ID。

执行需要同时满足桥接的 `--allow-run`、GLD 写入授权和项目既有委派／审批策略。当前微信 Agent 派发只支持 Local 项目。查询本身不会新增模型请求；实际 Agent CLI 是否调用模型取决于所选 provider 和配置。

| 材料或状态 | 所有者与用途 |
| --- | --- |
| 微信 bot / context 材料 | iLink 登录、收发与回复关联 |
| 专用 GLD API token | HTTP MCP 调用方认证，每次请求重新检查授权 |
| 模型凭据与 provider 会话 | 实际 Agent / 模型适配，留在获准工作机 |
| inbox / cursor / 发送回执 | 微信传输恢复，不替代项目任务记录 |

收到消息、成功派发、执行完成、人工验收和送达手机是不同事件。崩溃时已经进入 processing / sending 的操作可能成为 `outcome_unknown`；恢复先对账，不盲目重放。iLink API 接受回复也不能直接证明手机已经显示。

使用方法与错误处理见[微信接入](connect-wechat.md)。真实隔离 GLD 联调与真实手机收发的验收范围，分别在 task_plan 的 D21-B / D21-C 记录。

## 4. 规划、任务、证据与恢复记录

[打开交互图](diagrams/gld-architecture/records.html) · [查看可编辑源文件](diagrams/gld-architecture/records.json)

![GLD 规划、执行和微信恢复数据的归属](diagrams/gld-architecture/records.svg)

“复用既有任务记录”不要求把所有数据合并成一个数据库。下面几个记录拥有不同的职责：

| 记录 | 保存位置或归属 | 用途 |
| --- | --- | --- |
| 项目配置与成员目录 | `GLD_HOME/data/profiles.json` | 项目登记、设置和路由输入 |
| Grant 与凭据元数据 | `GLD_HOME/access/v1/grants.json` | 当前授权事实源；凭据秘密不进入图或提示词 |
| Goal / Plan / ExecutionLedger | 项目内 `.gld/planning/state.json` | 规划、显式关联及最近一次执行记录 |
| Harness Task | `GLD_HOME/harness/` | 工作区任务、事件、步骤及验证引用 |
| AgentTask | `GLD_HOME/agents/` | 委派进程、审批、报告、diff 与输出 |
| 命令运行记录 | `GLD_HOME/runs/` | 命令结局与保留输出，不等于进程可恢复 |
| 微信 state | 适配器配置的私有状态文件 | 绑定、游标、回执、默认项目和 job 引用 |

A1.1 从 `Plan.task_ids` 读取的是 **Harness Task**，不是 AgentTask；它不会拿 `ExecutionLedger.task_id` 这个最近任务字段补出完整关联。当前报告只检查结构和记录引用，即使结构满足，也返回“证据尚未评估”。

任务／检查的完整关联、当前快照证据和正式完成入口继续由 A1.2–A1.4 交付。未来会话记忆仅保存有限历史、摘要和实体引用；跨项目协调、attempt、租约和预算沿 GLD 的既有存储演进。说明见[完成结构查询](concepts.md#只读检查-goal--plan-的完成结构)与 [RFC-0017 数据所有权](rfc/0017-main-bot-and-channel-orchestration.md#43-数据所有权)。

## 5. 主控 Bot 与多机目标架构

[打开交互图](diagrams/gld-architecture/orchestration.html) · [查看可编辑源文件](diagrams/gld-architecture/orchestration.json)

![GLD 主控 Bot、多项目与多机的目标职责](diagrams/gld-architecture/orchestration.svg)

这一视图描述可选主控的目标职责。主控负责可信会话上下文、自然语言澄清、结构化提案、模型选择和多项目协调；实际执行仍经过 GLD 当前授权、项目策略和批准流程。关闭主控停止新调度，已有任务由实际所有者管理。

模型和 provider 凭据留在允许访问模型服务的工作机，执行节点只接收当前工作所需输入。主控与 Hub 同机时可复用宿主装配；分机时需使用已验收的授权路由。图中的职责模块不要求一一创建进程或 crate。

持续推进按“证据检查 → 独立审查 → 恢复与预算判断 → 后续提案”闭合。完整 A1 是后续 A3/A4 的前置；B5 的持久化跨项目协调依赖 A3。截图、provider 的 done 或命令退出码 0，都不足以单独完成 Goal。

桌面 helper、会话 provider、shun 消费接口和自治推进按各自计划实施。D19-A1 的协议／纯规则样例不意味着桌面工具已开放；内建 PTY、部分 adapter 和自动资源供应仍按实际需求研究。详细任务分别见 [RFC-0016](rfc/0016-modular-node-capabilities-and-shun.md)、[RFC-0017](rfc/0017-main-bot-and-channel-orchestration.md)和唯一状态入口 [task_plan](../task_plan.md)。

## 维护与重新生成

每张图保留三份产物：JSON 是可编辑输入，HTML 是自包含交互页面，SVG 用于 Markdown。更新事实时先改 JSON 的语义、源码引用和固定提交，再重新生成 HTML / SVG；不要直接修改导出文件。

本次使用 Archify 3.3.2，生成器提交为 `fe63737a0e06dc59db4d4e0f11e44bd4c0ff6ffd`。官方 HTML / SVG 中的软件、字体和第三方许可原样保留。生成需要 Node、Git 和可用的 Chrome / Chromium / Edge；成品可离线打开，中文显示由系统字体补齐。

`meta.repository.link_mode: local-only` 保留仓库、提交、路径和行号，但不生成可能尚未推送的源码网页链接。源码引用仍须验证。使用 SSH 主机别名的开发副本，可另建独立的本地证据 clone，仅在副本设置规范公开 origin；不要修改开发仓库的 remote，也不要用共享 remote 配置的 worktree 代替。

以仓库根目录为工作目录，使用已获取的指定版本 Archify，逐图运行：

```bash
node <archify-dir>/bin/archify.mjs finalize <type> \
  docs/diagrams/gld-architecture/<name>.json \
  docs/diagrams/gld-architecture/<name>.html \
  --repo-root <evidence-clone> \
  --out-dir target/archify-review/<new-review> \
  --quality showcase --json

node <archify-dir>/bin/export-svg.mjs \
  docs/diagrams/gld-architecture/<name>.html \
  target/archify-review/<new-review>/<name>.svg light

node <archify-dir>/bin/archify.mjs visual-check \
  docs/diagrams/gld-architecture/<name>.html \
  --out-dir target/archify-review/<new-review>/visual \
  --summary --require-provenance
```

`wechat` 的 type 为 `sequence`，其余为 `architecture`。SVG 导出目标需要是新文件；检查后将其原字节复制到文档目录。修改输入后使用新的 review 目录，让旧证据继续对应旧产物。

检查覆盖 JSON 与引用、路由与标签布局、交付文件一致性以及浏览器视口；它不证明运行时行为或部署已经通过。交付前还需按文档列宽查看实际图片，检查中文、箭头、分支条件和返回路径。

HTML 旁的 `*.delivery.json` 收据包含本机路径，不提交到公开仓库；它需保留到严格验证和截图检查结束。其他原始收据与截图放在 `target/archify-review/`。另一台机器重新生成自己的收据，不能把旧机器的收据当作新的验证结果。
