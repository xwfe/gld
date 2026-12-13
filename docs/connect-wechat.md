# 从微信使用 GLD

微信桥接位于 `integrations/wechat`，通过微信官方 ClawBot 的 iLink 接口接收本人私聊，
再用独立 API token 调用 GLD 的 HTTP MCP。它适合在手机上查看项目、派发一段明确任务、查看结果和停止指定任务。
项目授权、Agent 审批和任务记录仍由 GLD 管理；适配器保存收发所需的绑定、游标和回执。

当前接入进度和未验项目只在 [task_plan.md 的 D21](../task_plan.md#d21微信-clawbot--ilink-桥接) 维护。
技术行为以[微信桥接契约](concepts.md#微信-ilink-桥接)为准。

## 消息如何流转

先看[消息与授权时序图](architecture-atlas.md#3-微信消息与授权)，可逐步追踪接收、授权、批准与结果回传。

当前使用**直连命令模式**。本人私聊消息经 iLink 到达微信适配器，适配器解析命令，
再按需通过 HTTP MCP 调用 GLD。`/help` 在适配器内返回；`/projects`、`/tasks`、`/status` 等查询
读取 GLD 已有的项目或任务信息，**查询本身不发起新的模型请求**。已在执行的任务仍按原流程运行。

`/run <任务描述>`，以及开启 `--allow-run` 后的普通文本，会请求 GLD 向已配置的 Agent 派发任务。
只有桥接开启执行、当前 grant 和项目策略允许、所需审批通过后，GLD 才会启动该 Agent。
模型调用由这个 Agent 的配置和执行流程决定；发送一次 `/run` 并不保证发生远程模型调用，
实际执行情况以 Agent 的任务记录为准。未开启 `--allow-run` 时，普通文本只返回帮助。

GLD 返回任务 ID、状态和可用摘要，适配器将它们整理为文本，再经 iLink 回复绑定者。
“等待本机批准”“等待审核”等状态仍照实回传。微信传输层不保存模型凭据；
模型接入由 Agent 自身配置，微信 Bot 凭据和 GLD API token 分别用于消息收发与 GLD 授权调用。

后续主控模式见 [RFC-0017：主控 Bot 与渠道编排](rfc/0017-main-bot-and-channel-orchestration.md)。
以下区分现有能力与规划中的职责：

| 范围 | 当前直连命令模式 | 将来主控模式 |
| --- | --- | --- |
| 项目与任务理解 | `/projects` 查看项目，`/use` 设置默认目标，明确描述任务后派发 | 自然语言项目发现、任务规划、模型路由和记忆由 D20 主控负责 |
| 微信消息收发 | D21 通过 iLink 接收本人私聊、发送回复并保存游标和回执 | 微信仍归 D21，承接主控的消息输入与结果输出 |
| 授权与执行边界 | GLD 检查 grant、项目策略和审批，维护任务归属与状态 | 主控通过 GLD 执行，继续遵守同一授权和任务边界 |

该规划不会改变当前 `/use` 的默认项目含义，也不会替代现有审批流程。
下面的配置和操作步骤仍适用于当前命令模式。

## 1. 先准备 Node 和专用授权

需要 Node.js **22.13.0 或更高版本**。适配器使用 Node 内置模块，直接运行即可，不需要 `npm install`。
以下命令均从 GLD 仓库根目录执行：

```bash
node --version
npm test --prefix integrations/wechat
```

测试使用临时状态目录和模拟 HTTP 服务，验证协议、权限分支与恢复行为；
它不代表已经登录微信，也不代表消息已经出现在手机上。

**连接 GLD 需要已经签发且仍有效的独立 API token。**格式为
`gld_token_v1.<凭据 ID>.<秘密>`，授权须包含准备访问的项目。

创建命令来自本次源码构建，**CLI 与运行中的 daemon 都须使用协议 21**。
旧发布包及在用的旧 daemon 不具备这组新入口。源码 token 命令接通不表示已经部署，
也不表示已有 OAuth / URL 客户端都能直接切换；服务升级与授权切换按
[升级说明](install.md#升级)和 [D18 计划](../task_plan.md#d18统一客户端授权与动态项目范围)处理。
以下 `gld` 均指这份匹配版本的命令；尚未安装源码构建时，使用对应构建产物路径调用。

微信作为统一入口，默认连接 Hub 当前和以后登记的全部项目。用于派发任务时，创建一份专用写授权，
**不在命令后填写项目名**：

```bash
gld grant add wechat --write --ttl 30d
```

这份 token 使用动态 AllProjects；之后在 GLD 登记或移除项目，微信侧自动跟随，
不需要再发 token、重新登录或修改桥接配置。每个项目的工具、命令和 Agent 委派设置仍分别生效。
只有主动要求固定范围时，才在 `grant add` 后点名项目；Selected 要求协议 20 的 Hub 已运行并登记这些项目。

仅列出和选择项目时，可以省略 `--write`：

```bash
gld grant add wechat-view --ttl 30d
```

需要 Agent 名单、任务查询或委派时，当前 GLD 会要求工具列表包含 `agent_manage`；
**只读 grant 会隐藏整个工具，连查询动作也不可用。**全部项目范围和写权限分别控制；
服务能力默认为空，完整规则见[统一授权](concepts.md#统一授权gld-grant)。
创建成功只显示一次秘密，把它提供给第 3 步的 `GLD_MCP_TOKEN`。`gld grant ls` 只显示元数据，不能找回秘密。
需要更换时运行：

```bash
gld grant rotate wechat
```

也可以用完整 Grant ID，或加 `--ttl 7d` 改期限；省略期限时沿用原有效时长，从轮换时重新计时。
轮换后更新桥接环境变量并重启 `run`。不再使用时，`gld grant rm <名称或完整 ID>` 撤销授权并按既有规则回收归属任务。
OAuth / URL、service-access 和隧道绑定命令仍按 D18-D 继续实现；此适配器只接受独立 token。

## 2. 绑定本人微信

```bash
node integrations/wechat/src/cli.mjs login
```

终端展示微信官方返回的登录链接，即 `qrcode_img_content`。这是二维码承载的登录内容，
不是可以直接下载的二维码图片；当前命令不会在终端绘制二维码。
在**本人手机微信**打开该链接并确认。若需要扫描显示器，可以用本机二维码工具把该链接编码成二维码；
登录链接具有授权作用，勿转发，也不要提交到第三方在线二维码网站。

微信要求验证时，在交互终端输入手机显示的数字验证码。
适配器处理 `need_verifycode` 和 `confirmed_but_need_verifycode`；二维码过期或验证被阻止时会有限次换码。
登录完成才保存凭据，失败保留原状态。

默认数据目录是 `~/.config/gld-wechat`，优先级为 `--home`、`GLD_WECHAT_HOME`、默认目录。
例如把这一份绑定放到单独目录，之后每条命令都使用相同目录：

```bash
node integrations/wechat/src/cli.mjs login --home ~/.config/gld-wechat-personal
node integrations/wechat/src/cli.mjs status --home ~/.config/gld-wechat-personal
```

同一个 Bot 和扫码用户重新登录时，保留原游标、消息回执和任务引用，只更新绑定材料。
换微信账号或 Bot 时使用另一个 `--home`，避免把两份身份的记录混在一起。
此版本只做本人绑定，不处理绑定他人 ClawBot 的实名流程。

## 3. 启动收发

为当前终端配置 MCP 地址和专用 token。地址必须以 `/mcp` 结束，使用 HTTPS；
仅 `localhost`、`127.0.0.1`、`::1` 回环地址允许 HTTP。地址中不携带用户名、密码、查询参数或片段。

下面第二行会等待输入；粘贴专用 token 后按回车，输入不会回显：

```bash
export GLD_MCP_URL='http://127.0.0.1:28764/mcp'
read -r -s GLD_MCP_TOKEN
export GLD_MCP_TOKEN
node integrations/wechat/src/cli.mjs run --allow-run --agent codex
```

上面显式开启派发和停止。只查询时，使用 `node integrations/wechat/src/cli.mjs run`；
查询范围仍取决于 token 所能看到的工具。带 write 的专用 token 配合不加 `--allow-run` 的启动方式，
可以查询 Agent 任务，同时保持桥接的派发入口关闭。
终端显示启动成功后，在微信与已绑定的 ClawBot 私聊中发送 `/help`。
桥接通过出站 HTTPS 长轮询收消息，不需要为微信配置入站 webhook 或另开公网监听。

首次使用状态目录（包括从旧版桥接升级）时，请先确认配置的是要绑定的 grant 的 token。
桥接会从 GLD 查询稳定的授权 ID 并保存到状态文件，再开始收消息。新版保存的状态不能用旧版桥接打开。
同一 grant 轮换后，只需更新 token 再启动；撤销后用同名重建是另一个 grant，不能直接沿用该目录启动。

`--agent` 默认是 `codex`，名称来自项目 `/agents` 返回的名单。
`--allow-run` 开启桥接侧的派发与停止入口；GLD 的当前授权、项目策略和本机批准仍会逐次检查。
它不会替你创建 grant、开启项目委派或批准 Agent。运行命令会一直占用终端；
按 **Ctrl+C** 停止微信桥接，已经在 GLD 中运行的任务继续由 GLD 管理。

## 4. 在微信里操作

| 发送内容 | 用途 |
| --- | --- |
| `/help` | 查看命令 |
| `/projects` | 实时查看当前 token 可访问的项目；默认全部当前项目 |
| `/use <完整项目名或 ID>` | 设置后续消息的默认目标，不改变授权范围；同名项目使用完整 ID |
| `/agents` | 查看所选项目的 Agent 名单与安装探测提示；需当前授权提供 `agent_manage` |
| `/tasks` | 查看所选项目中此调用方创建的任务；需当前授权提供 `agent_manage` |
| `/status [任务 ID]` | 查看指定任务；省略 ID 时查看此会话最近选择的任务；需当前授权提供 `agent_manage` |
| `/run <任务描述>` | 向配置的 Agent 派发任务；需要 `--allow-run` |
| `/stop <任务 ID>` | 请求停止明确指定的任务；需要 `--allow-run` |

开启 `--allow-run` 后，普通文本也作为任务描述处理；未开启时普通文本返回帮助。
任务派发仅支持列表中 `kind=local` 的项目。原生节点和 CCNM 远端项目不会被静默转成本机任务。
`/use` 会重新取得授权范围并读取项目上下文，每个后续项目调用都明确携带项目 ID。

**一个微信绑定可以操作多个项目。**`/use` 是会话的默认目标，不是“一次只能运行一个项目”。
例如先给项目甲派发任务，再切到项目乙继续派发；甲的任务仍运行，状态变化仍会回传：

```text
/projects
/use 项目甲
/run 检查当前失败的测试，给出原因和改动建议
/use 项目乙
/run 检查构建失败的原因
```

当前命令式入口的每条派发仍归属一个明确项目；切回相应项目后，使用 `/tasks` 或 `/status <任务 ID>` 查询。
它没有把一条自然语言请求自动拆成跨项目计划的能力。多个任务能否同时实际执行，仍由 GLD 和 Agent 的并发策略决定。

项目的增删统一在 GLD 完成。新增项目会出现在下一次 `/projects` 并可直接 `/use`；移除后从列表消失，
旧项目 ID 不能继续派发。若移除的正是当前默认项目，再给后续任务指定一个仍存在的目标即可；
不用修改 token、重新绑定微信或手动同步项目列表。这里的自动纳入指 GLD 已登记的项目，不扫描任意新建文件夹。

若项目配置为 `agent-delegation=ask`，仍需在本机执行相应的 `gld agent approve`；
桥接会保留“等待本机批准”状态。

“Agent 已交回结果，等待审核”对应 `awaiting_review`，不表示整个项目已经完成。
需要核对改动、运行相关测试，再由现有 GLD 审核流程决定是否接受；微信桥接不自动接受结果。
运行任务的 `/stop` 回包可能暂时仍是“执行中”，停止是异步过程，继续查 `/status` 观察终态。

桥接观察活动任务的状态变化并尝试回传摘要。两轮任务观察至少间隔 10 秒，
还会受微信最长 35 秒长轮询及网络请求耗时影响，因此不是固定 10 秒送达。
耗时任务回传使用最近保存的会话上下文；如果微信拒绝该上下文，在微信发送新的 `/status <任务 ID>` 获取结果。

## 5. 查看状态与恢复

本机状态查询可与运行中的桥接并行执行：

```bash
node integrations/wechat/src/cli.mjs status
```

输出只包含是否绑定、是否需要重新登录、已绑定的 GLD 授权 ID（`gldGrantId`）、所选项目、各类消息回执数量和任务 ID/状态，
不展示 Bot token、会话上下文、消息正文或登录链接。
回执中的 `sent` 表示发送 API 已接受请求，不代表手机已经收到或用户已读。

| 现象或错误码 | 如何处理 |
| --- | --- |
| `LOGIN_REQUIRED`、`REAUTH_REQUIRED` | 停止桥接，在同一个数据目录重新运行 `login`，再启动 `run` |
| `INVALID_MCP_TOKEN`、`MCP_UNAUTHORIZED` | 核对独立 v1 token；有效授权更换秘密用 `gld grant rotate`，已撤销的授权需重新创建，再更新环境变量并重启桥接 |
| `GLD_IDENTITY_UNAVAILABLE` | 确认 GLD 支持在项目列表里返回调用方身份，并检查专用 token |
| `GLD_IDENTITY_CHANGED` | 用原 grant 的有效 token 启动，或为新 grant 用另一状态目录；要沿用微信绑定和游标，按下文切换 |
| `ACTIVE_JOBS_REMAIN` | 先核对列出的任务 ID；确定不再由桥接跟踪这些任务时，加 `--discard-jobs` 再切换 |
| `MCP_TOOL_UNAVAILABLE` | 当前授权的工具列表没有所需工具；只读 grant 也不能查询 Agent 名单或任务，核对 `agent_manage` 是否可见 |
| `MCP_FORBIDDEN`、`AGENT_DELEGATION_NOT_ALLOWED` | 检查该 token 的项目权限、写权限与项目委派配置；在本机处理授权 |
| `PROJECT_NOT_FOUND` | 重新发送 `/projects`，使用仍有权限的完整名称或 ID 选择项目 |
| `RUN_DISABLED` | 需要派发时，在本机用 `run --allow-run` 启动 |
| `REMOTE_AGENT_UNSUPPORTED` | 当前派发入口只支持本机项目，选择支持的项目 |
| `CONTEXT_REQUIRED` 或回传失败 | 在微信发送一条新的文字消息或 `/status`；桥接不会无限重发旧回复 |
| `outcome_unknown` | 先通过 `/tasks` 和 `/status` 对账；可能已经执行或发送，不要直接重复原任务 |
| `STORE_LOCKED` | 同一目录已有进程或遗留锁，先检查原进程 |

要在同一目录切换到另一个 GLD grant，请按 **Ctrl+C** 停止桥接，按[启动收发](#3-启动收发)配置新 grant 的地址和 token，然后运行：

```bash
node integrations/wechat/src/cli.mjs rebind-gld
```

切换后再运行 `run`，在微信用 `/projects` 和 `/use` 重新选择项目。原任务引用会清空，待处理或正在执行的消息不会在新授权下重跑。
微信绑定、游标和已有回执保留。`--discard-jobs` 只丢弃桥接中的任务引用，不会取消 GLD 中的任务。

确认原桥接已经退出后，可清理它留下的锁：

```bash
node integrations/wechat/src/cli.mjs unlock
```

`unlock` 仅在原 PID 明确不存在时解除锁；进程仍在、权限不足或锁记录损坏都会拒绝。
如果 `unlock` 自身被强制终止，可能留下 `.unlock` 并返回 `STORE_UNLOCK_BUSY`。
此时先确认没有解除锁操作仍在运行，再仅清理这个恢复锁并重试；保留 `state.json` 和消息记录用于核对。

## 6. 使用范围与验收

本适配器只接收绑定者的**文本私聊**，其他发送者和群消息不进入任务派发。
图片、语音、视频、文件、群聊、他人实名绑定和定时广播不在此版本范围。
微信官方插件自身有更多媒体能力，不能据此认为 GLD 适配器也已经实现。

官方协议没有在本次核对来源中承诺 `context_token` 固定有效时长或主动消息额度，
这里不设“24 小时”“10 条”等未经确认的规则，也不通过反复拉取消息声称能续期。
接口成功与实际到达手机应分开验收。

拿到有效专用授权并完成本人登录后，依次验证：

1. 微信发送 `/help`，核对手机确实收到回复。
2. 发送 `/projects` 与 `/use`，核对项目范围和所选项目。
3. 开启执行后派发一项范围明确的任务，核对本机批准、任务 ID、结果摘要和审核状态。
4. 停止、重新启动桥接，用原任务 ID 查询；确认不会自动重复派发之前的任务。
5. 对耗时任务验证完成摘要是否实际送达；未送达时用新的 `/status` 消息取回。

每一步记录实际版本与结果；源码测试通过不能替代这组真实账号验收。
部署、grant 操作和发布仍按项目已有授权流程执行，当前进度只更新 [task_plan.md](../task_plan.md)。

## 官方来源与核对基线

核对日期：**2026-11-29**；腾讯官方 `Tencent/openclaw-weixin` 的 `package.json` 基线版本为
**3.0.0-beta-1**。桥接使用 `3.0.0-beta-1/gld-0.10.1` 作为 channel version，
不把 GLD 自身版本当成微信插件版本。以下 `main` 链接会继续变化，升级时应重新核对协议与源码：

- [官方协议说明](https://github.com/Tencent/openclaw-weixin/blob/main/docs/protocol.md)
- [扫码、验证码与绑定状态实现](https://github.com/Tencent/openclaw-weixin/blob/main/src/auth/login-qr.ts)
- [HTTP API 与请求头实现](https://github.com/Tencent/openclaw-weixin/blob/main/src/api/api.ts)
- [消息字段与类型定义](https://github.com/Tencent/openclaw-weixin/blob/main/src/api/types.ts)
- [官方 README 与能力说明](https://github.com/Tencent/openclaw-weixin/blob/main/README.md)
- [渠道能力声明](https://github.com/Tencent/openclaw-weixin/blob/main/src/channel.ts)
- [插件版本元数据](https://github.com/Tencent/openclaw-weixin/blob/main/package.json)
