# 目标、要求与验收

这份文件回答一个问题：**接手的 AI 读完能不能直接干活。** 每个待办都写清目标、要求、验收三段；
已完成项怎么做、怎么验的不在这里，在审查和 git 历史里。

## 先读哪里

1. 本文件：当前全部待办的目标 / 要求 / 验收，以及硬性规则。
2. [task_plan.md](../task_plan.md)：**唯一的状态入口**。排队、认领、谁在做、做到哪一步只看它；
   这里只写目标和验收，不写状态。
3. 认领某一项前，再读 [生命周期审查](reviews/2026-09-23-lifecycle-and-docs-audit.md) 里该项对应的最新一节：
   设计取舍、证据、没验到的部分都在那里。审查只追加事实和证据，不改旧节。
4. 各 D 项的契约在对应 RFC（见 task_plan.md 里每项的「依据」列），设计与验收矩阵以 RFC 为准。

认领规则：一次只认领一个可验收的小项；当前状态只改 `task_plan.md`；本文件只在目标、要求或验收
本身变化时才改。两处都改时同一个提交里改，不要让它们对不上。

## 硬性规则

下面每一条都是硬约束，违反了返工，不商量。

### 推送与 PR

- **推送窗口**：xwfe 账号的 GitHub Actions 额度有限，全账号每 3 小时最多一次推送，窗口由协调方
  Poke（bot-873e6589ff244a71a4da3777707eb2b3）排定。窗口外只在本地提交、跑门禁、攒着，不推。
  一个窗口只推 Poke 点名的分支，一次 `git push`。
- **PR 数量**：同一时间只保留一个以 `main` 为目标的 PR。新工作在本地分支累积，随下一个窗口
  进入这一个 PR；不按功能拆 PR，不建堆叠 PR（目标分支一律 `main`）。
- **不做**：合并 PR、发布 Release、生产部署、换本机二进制、重启在用守护进程、建或撤真实
  grant、force-push、改写已推送历史——这些都要 xwfe 本人点头。合并另需 gld 审查会话
  `abfa47cbdd1d4e35a1c4975df8b19424` 的批准，且批准必须点名当前 head SHA；批准之后又推了
  新提交或 rebase 的，先回炉再审。
- `feat/wechat-ilink-bridge` 是 HTML 档案分支，永久保留，不推送、不删除。
- PR 合并后删除它的远端分支（`gh pr merge --delete-branch` 或 `git push --delete`）；
  CI 只在 main 和 v* tag 上跑，删分支不占 Actions 分钟。
- CI 探针不做成 ready PR：要在 CI 上跑临时探针就推分支或 `workflow_dispatch`，用完关 PR、删分支。
- 远端 CI 若因计费没启动（标注 "recent account payments have failed or your spending limit needs
  to be increased"），看一个任务的标注确认即可，不重跑、不反复查；以本地门禁为准，报告里写明
  MSRV / Windows / macOS 哪些没验。

### 提交

- 每做完一个能单独验证的小步就提交，一个提交一件事；三个行为改动是三个提交，不攒一大片。
- 提交说明照仓库历史：标题 `类型(范围): 一句话`，空一行写为什么改、怎么验的。
  类型用 `fix` / `feat` / `docs` / `test`。只有一行标题的提交没人看得懂当时为什么这么改。
- 改了工具行为或回包字段，同一个提交里改 `docs/concepts.md` 对应那一节；
  `docs/project-lifecycle.md` 只写做法、链过去，不抄字段说明。
- 改了 `Request` / `Response` 的形状，`PROTOCOL_VERSION` 加一；改了命令行帮助，跑
  `scripts/gen-cli-docs.sh` 重新生成 `docs/cli.md`。
- 经 gld 开发 gld：gld 自己的工具报错、逼你绕路、让你多调好几次，都是这个项目的缺陷。
  绕过去可以，但要在交付说明里写出来（哪个工具、什么报错、怎么绕的），最好追加进审查。

### 文档

- 仓库公开：**不写本机绝对路径**（用 `~/` 或仓库内相对路径）、个人域名、主机名、邮箱。
  有测试拦路径，其余靠自己。
- 读者是新手：先写怎么做，再写为什么，写清出错会怎样；不用"候选、门禁、激活"这类空词。
- 文件名用 kebab-case（如本文件 `goals.md`）。
- 写进注释和提交说明的事实（"某 SDK 会怎样"）先核对源码或实测；没核对就写明没核对。
- `docs_commands_exist.rs` 扫 README 和顶层 `docs/*.md` 里的命令，`docs_links_resolve.rs`
  查相对链接和锚点：改标题、挪文件、写错命令都会被测试点名。
- 测试用隔离的 `GLD_HOME`，不碰 `~/.config/gld`。收尾在干净 `GLD_HOME` 下跑全仓测试。
- `task_plan.md` 的条目按合并后的状态写（"已合并进 main（PR #N），本机未换装"），
  不写"待审 / 待推送"；审查节只追加事实与证据。

## 推送前门禁

推送前完整回归，**全部通过才推；任何一步失败就不推并说明原因**：

```bash
# 全部在隔离 GLD_HOME 下；复用旧 GLD_HOME 可能让 native_nodes 自启动用例误报
export GLD_HOME="$(mktemp -d)"

cargo test --workspace --all-targets --locked        # 报告套件数与通过/失败/忽略数
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo fmt --all -- --check
git diff --check
```

- `integrations/wechat` 的 Node 测试是门禁的一部分：`cd integrations/wechat && npm test && npm run test:gld`（需 Node ≥ 22.13）。
- 改了命令行帮助的，先跑 `scripts/gen-cli-docs.sh` 再进门禁。
- 只改文档的提交同样跑全门禁；测试数变了在报告里写新数。
- 推前 `git fetch`，确认目标分支未动；动了则 rebase 到最新 main 后重跑上述门禁。
- Windows 编译检查容易只在 CI 上暴露（`cfg(windows)` 下的 dead_code）：改了平台相关代码时，
  按 [development.md](development.md#在-mac--linux-上验-windows-那条编译检查) 用
  `x86_64-pc-windows-gnu` 目标本机 `cargo check` 先验。

## PR 描述必须写

头 SHA、推送时间（UTC）、门禁各项的实际数字（测试目标数、passed/failed/ignored）、
与上游或旧行为不一致且未声明的地方、已知限制（哪些平台/真机没验）。

## 发版与部署（都要 xwfe 点头）

正式发版由操作者确认后打并推送 `v<workspace.package.version>` 的 tag，完整步骤在
[development.md · 打包与发布](development.md#打包与发布)：先写 `docs/releases/v<版本>.md`
（必须有「从上一版升上来」一节，写明 ChatGPT 连接器要不要动），本机 `scripts/package.sh`
打一遍包，Actions 里手动空跑一次 Release 全绿再打 tag；发版后下载全部包和 `SHA256SUMS`
校验、逐包 `gh attestation verify` 验来源证明、能跑的包解压 `--version`。
换本机二进制、重启守护进程、建/撤 grant、部署，都是单独要 xwfe 授权的动作，
不因"升级无感"的说法而省略（[install.md · 升级](install.md#升级)）。

---

## 当前待办：目标 / 要求 / 验收

状态与认领只看 task_plan.md；这里按它的分组列全。括号里是审查节号，证据在那里。

### A. 在途工作（已有分支或会话在做）

#### A1. WeChat iLink 桥接（审查 §168–§174）

- **状态**：桥接源码已随 [#23](https://github.com/xwfe/gld/pull/23) 合入 main，不重复实现；真实接通按 [微信接入验收](connect-wechat.md#6-使用范围与验收) 单独验证。
- **目标**：微信 iLink 通道接入 gld，让本人私聊能驱动已授权的项目任务，任务结果回传到微信。
- **要求**：按官方 iLink 接入文本协议；专用 token 的签发与轮换；消息回执与游标原子保存；
  经授权 MCP 路由项目任务；默认全部项目、动态增删按现有 grant 语义；私聊只认授权本人；
  `integrations/wechat` 是独立 Node 包（≥22.13），不引入 Rust 依赖。
- **验收**：`integrations/wechat` 的 `npm test` 与 `npm run test:gld` 全过（含真实 GLD
  授权往返）；未授权身份、越权项目、重复回执都有负测。用法见 [connect-wechat.md](connect-wechat.md)，
  证据与未验边界见审查 §168–§174。

#### A2. D18 死代码与健康度清理（审查 §175）

- **目标**：D18 切换后清掉不再使用的代码和过期健康检查，降低后续维护面。
- **要求**：只删/收敛确认无引用的代码与失效检查；不改任何对外行为、协议形状、配置或
  错误码；每个删除能指出引用搜索为空；分支基于最新 main，审查节号按合并时的实际顺延。
- **验收**：全仓测试、严格 Clippy、fmt、diff --check 全过且测试数不因此减少（只减不增
  的用例要逐条说明）；审查追加一节记录删了什么、为什么安全；task_plan.md 相应行更新。

#### A3. D18 文档一致性 PR

- **目标**：让 concepts / security / project-lifecycle / install 等用户文档与 D18 合入后的
  实际行为一致，接手者不看旧描述就能用。
- **要求**：逐处核对文档断言与当前代码（授权模型、入口、命令、错误码）；只改文档，
  发现代码与文档矛盾但不确定哪个对时，列出来问审查方，不擅自改代码；不写本机绝对路径。
- **验收**：`docs_commands_exist.rs`、`docs_links_resolve.rs` 等文档门禁全过；每处改动
  能指出对应代码位置；全仓测试不因此失败；审查 §169（按实际顺延）记录核对范围。

#### A4. 一键安装与 `gld update`

- **目标**：用户一条命令装上 gld 并能自助升级，不再手动下包、解压、换路径、重启守护进程。
- **要求**：安装脚本（已有 `scripts/install.sh` / `install.ps1` 的延伸或新命令）覆盖
  macOS/Linux/Windows 常见形态；升级保留 `~/.config/gld`（口令、签名密钥、授权、项目表），
  不删连接器依赖的 client_id、地址和授权；升级路径仍是"换二进制 + `gld daemon restart`"
  的语义，不假装零中断；`gld update` 报版本、来源（Release 校验和/来源证明）与失败原因；
  失败时旧二进制和旧配置都保留。
- **验收**：至少在 macOS 与 Linux 真机各走一遍"安装 → 升级 → `server_info` 版本变化 →
  连接器不重建"；Windows 至少脚本级验证并在文档写明未验项；`docs/install.md` 更新；
  与发版流程（development.md 打包与发布）衔接，不绕过 tag/Release。

### B. 产品验收队列（task_plan.md「产品功能与真实场景验收」）

#### B1. D16-M2 Windows 普通账号完整安装验收

- **目标**：Windows 普通账号从生成命令安装到退出的整条链路通过。
- **要求**：用生成命令安装固定发布包、配对、设三级项目权限；验证计划任务、登录与整机
  重启回连、doctor、停用和 leave；校验和错误、升级失败保留旧配置和用户文件。
- **验收**：整条链路留证（版本、`build_commit`、每步结果）；不能只用 `--version` 代替。

#### B2. D16-M2 干净 Mac 与真实开机

- **目标**：没有旧 gld 的 Mac 走完整安装/配对/launchd 链路，Linux 整机重启回连。
- **要求**：干净环境安装与配对；核对 macOS 和 Linux 整机重启后回连与身份保持；验证
  Linux 自动开启 linger 及失败提示（systemd 账号预先开了 linger 的不算数）。
- **验收**：两平台重启回连证据；linger 自动开启与失败提示各有一次实测记录。

#### B3. D16-M3 单一公网入口三平台验收

- **目标**：Windows、macOS、Linux 经同一个固定 HTTPS/WSS 入口由一个真实连接器完成项目验收。
- **要求**：复用 §103 的路由、读写、命令输出、权限/路径负测、每机单连接、断线及升级矩阵；
  补真实直连/CONNECT 场景和两个真实 OAuth 主体的结果隔离；三类节点矩阵都留对应版本证据。
- **验收**：三平台矩阵全过且证据留存；这是进入 L0（桌面观察/打开）的前置。

#### B4. D10-W0 / W1 真实连接器场景验收

- **目标**：默认关闭的通用任务空间与产物回收，在真实连接器启用场景下验证。
- **要求**：W0：`work_session` start/status/list、持久登记、旧工具路由、主体归属、prune 保护；
  W1：有界启动扫描、持久游标、停止收回、关闭后图片预览。不提供周期定时器、硬配额或外置
  provider 资源管理。
- **验收**：真实连接器（非隔离 fixture）启用场景下的往返与负测记录；本轮不改默认开关。

#### B5. D10-L0 观察与打开（排在 M3 后）

- **目标**：桌面观察与打开应用，轻量、跨平台。
- **要求**：macOS doctor/authorize 已部署、系统录屏前置已验证；项目命令放行按需选择。
  L0.1 状态/目标、L0.2 截图/坐标/产物、L0.3 类型明确的打开、L0.4 三平台真机闭环，
  明细见 RFC-0016 §9.2；不将前置工具算作 L0 完成。
- **验收**：RFC-0016 §9.2 各项验收条件；macOS 先行，Wayland 单独验证，不以跨平台编译代替真机。

#### B6. D10-L1 基础输入与远端桌面（排在 L0 后）

- **目标**：Enigo 输入、按需剪贴板。
- **要求**：L1.1 租约/目标、L1.2 输入/停止、L1.3 显式剪贴板，明细见 RFC-0016 §9.3。
- **验收**：中文/换行/快捷键、DPI/显示变化、两任务争用、停止/断线负测；
  过期画面、断线、撤权与会话切换不继续输入。不做录像或长动作队列。

### C. D18 收尾

#### C1. D18-D 统一命令与接入文档

- **目标**：grant 生命周期收口成统一 CLI，文档与实现一致。
- **要求**：`grant add/ls/rotate/rm` 统一命令；默认 token/All，service-access 显式；
  删除旧命令/参数/DTO；Actions 监听器的 OAuth 发现地址和 OpenAPI `servers` 改为每次请求按
  当前配置重算（§153 同类问题，涉及 `crates/host/src/actions/`）；文本/JSON 输出、帮助和
  破坏性切换说明一致。
- **验收**：旧命令/参数在代码和文档中都不存在；新命令有正反用例；`gen-cli-docs.sh` 后
  `docs/cli.md` 与帮助一致；全仓门禁过。

#### C2. D18-E 集成与切换准备

- **目标**：新授权模型的完整切换演练。
- **要求**：新权限、会话、撤销、格式与版本拒绝矩阵及全仓检查通过；三类真实客户端
  （ChatGPT / 其他 OAuth 客户端 / URL 入口）完成工具往返；隔离切换演练保留原件；
  未实测项据实列出。
- **验收**：RFC-0015 §8 验收矩阵全过；真实客户端证据留档；旧授权不导入的边界有负测。

#### C3. D18-C 收尾：断网期间撤销的回收验证

- **目标**：用真实运行中的测试核对断网期间撤销 grant 的回收与隔离。
- **要求**：在已有 §164–§166 的原生节点测试链路上，覆盖节点离线/断连期间 grant 被撤销
  后，重连核对（§163）真正停掉存量进程；不以本机模拟代替真实运行中进程。
- **验收**：真实子进程在断连窗口内被撤销后回收，其他 grant 与本机操作员不受影响；
  结果追加进审查并更新 task_plan.md。

### D. D19 模块化节点与 shun（RFC-0016）

- **目标**：每个执行环境一个轻量节点，按需提供截图、命令、打开应用等系统能力，支撑
  shun 与 Herdr/ocra 类能力；契约与 30 个子任务验收条件见
  [RFC-0016](rfc/0016-modular-node-capabilities-and-shun.md) §9。
- **要求**：A1 契约样例已落（§155）；A2 模块装配与退出、A3 同用户 GUI helper、
  A4 显式能力授权按 RFC-0016 §9.1 推进；S/T/C/Q 各组按其依赖顺序；shun 侧实现由 shun
  自己的任务维护，gld 只提供接口与联调证据；编译与样例不替代真机证据。
- **验收**：每个子任务按 RFC-0016 §9 对应小节的验收条件；关闭可选模块不影响连接器和
  无关命令；AllProjects / service-access 不自动扩权；结果按 PASS / FAIL / NOT_RUN / BLOCKED 标明。

### E. D20-A 可选自主项目推进（RFC-0016 §9.8）

- **目标**：让 gld 在明确预算与验收契约下自主推进一个真实项目。
- **要求**：A1 完成证据契约 → A2 managed worktree/跨机输入（已进入）→ A3 attempt/租约/
  失联对账 → A4 事件/预算 → A5 一个真实项目闭环 → A6 按需 provisioner；
  复用一个 Task/Plan 账本，未知副作用不盲目重试。
- **验收**：每项按 RFC-0016 §9.8 的验收条件；A5 要求过程、输入、补丁、审查与最终证据
  可追溯，至少验证一次恢复和一次明确阻塞。
- **A1.2 定向回归**：按 [RFC-0017](rfc/0017-main-bot-and-channel-orchestration.md) 补齐关联用例后，运行
  `cargo test -p gld-core --lib --locked -- planning::`；相关用例必须实际执行且无失败。

### F. 条件触发项（满足条件才做，否则不排期）

| 项 | 触发条件 | 验收要点 |
| --- | --- | --- |
| SuperAssistant 网页实测 | 出现排障需要 | 按 connect-clients.md 现行配置走一遍，结果记审查 |
| OpenAI Secure MCP Tunnel | 用户要用 | Platform 建隧道 + Runtime Key + tunnel-client，`gld share --tunnel openai:<id>` 真连一次；会顶掉自建公网地址，切之前问用户 |
| Windows CI 下一组测试 | 改到 Windows 相关代码 | 从 run_records、按 cwd 找项目（8.3 短路径）里挑，先改 fixture 两边能跑 |
| ChatGPT grant 两处未验 | 真实共享场景 | 删 grant 同名重建、逐字核对回包（审查 §9） |
| 经 ccnm 真实 SSH 场景 | 接入远端项目 | 真实 SSH、会话寿命、节点归属；本机管道测试不替代 |
| 远端参数能力协商 | 真实远端需求 | `Offered` 认 `additionalProperties` 等，租约可见性/续租同理 |
| 项目命令确实要某个密钥 | 真实需要 | 显式放行设计（按项目、按名字）；不直接放宽 |
| 单项目监听器内部代码 | 确认无其他消费者 | 先查 GPT Actions 等消费者（RFC-0004）再删 |
| 代码签名/公证 | 面向普通用户分发、取得证书 | 与构建来源证明分开记，不混成"未做" |
| D13 新协议、动态工具通知 | 明确目标客户端 + 兼容用例 | 不因版本日期新就迁移 |
| grant 原地调范围、服务端审批 | 明确场景 | 不扩建角色系统或旧授权转换 |
| Harness 锁等待上限、断电耐久、清理配额 | 长时阻塞/恢复/磁盘需求 | 缺口见审查 §7，不宣称已有保证 |
| Linux 文件版本号毫秒内等长改动 | 真遇到漏检或脚本高频改文件 | 与 ccnm 一起把 inode 加进版本号，两边 `version_of` 一字不差；要不要做用户定 |
| 语义导航、CI/PR 写操作 | 真实用例和授权 | 分别接入；managed worktree 已在 D20-A2 |

### G. 明确不做 / 暂停

- `exec_command` 收 `env` 环境变量、`migrate` 角色：用户定了不做。
- 内建真实 PTY：D19-T 先验证已有 provider，有可复现缺口再单独定范围。
- 另起单项目 MCP 主服务、第二套 Goal/Plan/Task、完整 IDE/部署平台、Android/iOS：不纳入。
- D10-C0 旧 Cua 路线：默认路线暂停，probe 保留，不作为前置。
- D10-C2/W2 托管浏览器：按实际需要，沿用 Playwright，不排在桌面与原生多机之前。
- 为补齐旧路线 L0–L6 所有格子而无限扩展产品：不做。
