# GLD 架构图集

先看运行架构，再按需要打开编译依赖或数据归属。文档直接展示 SVG；同名 JSON 是可编辑源文件。需要交互页面时按文末命令在本地生成 HTML，不提交。

本组图由 [Archify](https://archify.si/) 生成。运行服务的部署与验收进度统一见 [task_plan](../task_plan.md)，文字架构说明见[架构](architecture.md)。2026-12-26 起已移除已退役的微信桥接与内置主控 Bot 视图，`runtime.json` 与 `records.json` 已同步移除对应组件引用，SVG 待下一次本机 Archify 导出刷新。

## 怎么读

| 视图 | 回答的问题 | 范围 |
| --- | --- | --- |
| [运行架构](#1-运行架构) | 谁接收请求，在哪个进程执行，怎样到达本机或远端项目？ | 源码中的进程与信任边界 |
| [crate 依赖](#2-rust-crate-依赖) | 哪些职责可独立维护，依赖往哪个方向走？ | 编译期的直接内部依赖 |
| [数据归属](#3-规划任务与证据记录) | Goal、Plan、两类 Task 与命令记录分别由谁保存？ | 既有记录及完成检查的读取边界 |

图中的状态文字分别表示“源码已实现”“仅契约样例”“规划”或“条件研究”。角色颜色表示组件类型，不能代替实施状态。箭头上的授权、审批、项目类型和 provider 条件都是实际分支的一部分。

## 1. 运行架构

[查看可编辑源文件](diagrams/gld-architecture/runtime.json)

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

[查看可编辑源文件](diagrams/gld-architecture/crates.json)

![GLD Rust crate 的直接依赖](diagrams/gld-architecture/crates.svg)

箭尾组件依赖箭头指向的组件，图中只画直接编译依赖。CLI、daemon、host 负责入口与宿主装配；core 负责应用编排；policy、protocol、transport、runtime、agent 分别承担纯规则、数据契约、通信资源、工作区执行和 Agent 进程管理。进程通信见运行架构。

`gld-policy` 不做 I/O；`gld-protocol` 不拥有凭据存储或 provider SDK。runtime 与 agent 的执行资源和生命周期按职责分开；底层 crate 不反向依赖 core。共享 `toexec-*` 属于库依赖，未画成外部服务。本图只展示 workspace 内部依赖，第三方库以各 `Cargo.toml` 为准。

来源：[现有 crate 职责表](architecture.md#按信任边界组织-crate)与各 crate 的 Cargo 清单。

## 3. 规划、任务与证据记录

[查看可编辑源文件](diagrams/gld-architecture/records.json)

![GLD 规划与执行数据的归属](diagrams/gld-architecture/records.svg)

“复用既有任务记录”不要求把所有数据合并成一个数据库。下面几个记录拥有不同的职责：

| 记录 | 保存位置或归属 | 用途 |
| --- | --- | --- |
| 项目配置与成员目录 | `GLD_HOME/data/profiles.json` | 项目登记、设置和路由输入 |
| Grant 与凭据元数据 | `GLD_HOME/access/v1/grants.json` | 当前授权事实源；凭据秘密不进入图或提示词 |
| Goal / Plan / ExecutionLedger | 项目内 `.gld/planning/state.json` | 规划、显式关联及最近一次执行记录 |
| Harness Task | `GLD_HOME/harness/` | 工作区任务、事件、步骤及验证引用 |
| AgentTask | `GLD_HOME/agents/` | 委派进程、审批、报告、diff 与输出 |
| 命令运行记录 | `GLD_HOME/runs/` | 命令结局与保留输出，不等于进程可恢复 |

完成检查从 `Plan.task_ids` 读取的是 **Harness Task**，不是 AgentTask；它不会拿 `ExecutionLedger.task_id` 这个最近任务字段补出完整关联。说明见[完成结构查询](concepts.md#只读检查-goal--plan-的完成结构)与 [RFC-0016](rfc/0016-modular-node-capabilities-and-shun.md)。

## 维护与重新生成

每张图保留两份提交产物：JSON 是可编辑输入，SVG 用于 Markdown。仓库只提交 JSON（可编辑输入）和 SVG（文档用图）；HTML 是生成的中间物和本地交互页面，按下面的命令在本地生成，不提交。更新事实时先改 JSON 的语义、源码引用和固定提交，再重新生成 HTML / SVG；不要直接修改导出文件。

本次使用 Archify 3.3.2，生成器提交为 `fe63737a0e06dc59db4d4e0f11e44bd4c0ff6ffd`。官方 HTML / SVG 中的软件、字体和第三方许可原样保留。生成需要 Node、Git 和可用的 Chrome / Chromium / Edge；生成的 HTML 可离线打开，中文显示由系统字体补齐。

`meta.repository.link_mode: local-only` 保留仓库、提交、路径和行号，但不生成可能尚未推送的源码网页链接。源码引用仍须验证。使用 SSH 主机别名的开发副本，可另建独立的本地证据 clone，仅在副本设置规范公开 origin；不要修改开发仓库的 remote，也不要用共享 remote 配置的 worktree 代替。

以仓库根目录为工作目录，使用已获取的指定版本 Archify，逐图运行：

```bash
node <archify-dir>/bin/archify.mjs finalize architecture \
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

SVG 导出目标需要是新文件；检查后将其原字节复制到文档目录。修改输入后使用新的 review 目录，让旧证据继续对应旧产物。

检查覆盖 JSON 与引用、路由与标签布局、交付文件一致性以及浏览器视口；它不证明运行时行为或部署已经通过。交付前还需按文档列宽查看实际图片，检查中文、箭头、分支条件和返回路径。

HTML 旁的 `*.delivery.json` 收据包含本机路径，不提交到公开仓库；它需保留到严格验证和截图检查结束。其他原始收据与截图放在 `target/archify-review/`。另一台机器重新生成自己的收据，不能把旧机器的收据当作新的验证结果。
