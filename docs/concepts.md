# 这些名词到底是什么意思

gld 里有十来个概念，名字看着都认识，但**默认值和边界**跟直觉常常不一样。
这篇只讲"它是什么、什么时候该用、用错了会怎样"，具体怎么配大多在各自的文档里（浏览器那节例外，配置步骤就写在这里）。

> **新授权的客户端接入仍在分步实现。**统一身份、授权存储和内核权限边界已落地；
> HTTP MCP 的 API token、OAuth access/refresh 和 URL 入口（`/mcp/connect/<secret>`）已在宿主接通；未绑定隧道仍拒绝；原生节点可以按项目授权读取和修改文件。
> 三类凭据的材料签发与轮换内核已具备；专用 API token 的创建与轮换 CLI 已接通，要求 CLI / daemon 同为协议 21。
> OAuth / URL 签发、service-access 和隧道绑定命令仍待完成；完整客户端切换继续按 D18 分步验收。
> Actions 的独立认证仍支持。后续接入顺序见 [RFC-0015](rfc/0015-unified-client-access.md)，本页不代表已上线。

各节都能单独看，按需跳：

- [服务和项目](#服务和项目) · [别的机器上的项目](#成员还可以在别的机器上) · [为什么不会串](#为什么不会串) · [默认全部项目的边界](#默认全部项目的边界) · [统一授权](#统一授权gld-grant)
- [不属于项目的任务](#不属于项目的任务work_session)
- [微信 iLink 桥接](#微信-ilink-桥接)
- [父目录当一个项目](#父目录当一个项目) · [GPT Actions 是另一条线路](#gpt-actions-是另一条线路)
- [拿公网地址的方式](#拿公网地址的方式) · [工具集 tool-profile](#工具集tool-profile)
- [权限模式 permission-mode](#权限模式permission-mode) · [Planning 三种模式](#planning-三种模式)
- [历史会话档案](#历史会话档案与-history-context) · [Durable Task 的工作区基线](#durable-task-的工作区基线)
- [本机装好的 MCP server](#本机装好的-mcp-server) · [项目怎么构建、怎么测](#项目怎么构建怎么测list_project_commands) · [装东西的命令要你点头](#装东西的命令要你点头)
- [dev server 这类要一直开着的](#dev-server-这类要一直开着的service_port) · [用浏览器验页面](#用浏览器验页面单独配一个隔离的-playwright-mcp)
- [命令的输出能读多久](#命令的输出能读多久stdin-怎么关) · [参数名写错了会被拒](#参数名写错了会被拒不会按默认值跑) · [一次读几段](#一次读几段read_file-的-ranges) · [读文件：超长的一行](#读文件一行比-max_bytes-还长的时候)
- [文件版本：别盖掉别人的改动](#文件版本别让补丁盖掉别人的改动) · [补丁对不上：报错和日志](#补丁对不上报错里有什么日志里留了什么) · [Jupyter notebook](#jupyter-notebook按-cell-读按-cell-改)

---

## 服务和项目

**gld 只有一个 MCP 服务，你的项目都挂在它下面。** 客户端里只配这一条连接；AI 每次调用
带一个 `workspace` 参数（项目名或 id）选项目，不共享可变的当前项目。
这里的分离指路由、配置与部分状态，不代表进程沙箱；网络客户端的项目范围和能力由 [grant](#统一授权gld-grant) 明确授予。

```bash
gld start ~/code/api         # 起服务，并把这个目录加进来（服务起在 http://127.0.0.1:28764/mcp）
gld add ~/code/web           # 再加一个；服务在跑就立即生效，不用重启
gld ls                       # 服务和项目配置；专用 token 用 gld grant add 创建
gld ls api                   # 某个项目的配置
gld set web tool-profile=read-only   # 改某个项目（字段见 gld fields）
gld rm web                   # 删掉一个项目（项目文件不动）
gld stop                     # 停服务；项目、配置、凭据都留着
```

具体怎么接 Claude Code / ChatGPT 见 [connect-clients.md](connect-clients.md)。

> 2026-09-22 之前（[RFC-0004](rfc/0004-one-service-many-projects.md)）gld 有两种用法：
> 每个项目自己起一个 MCP 服务，或者用"聚合入口 hub"把几个项目聚到一条连接上。
> 现在只剩后一种，而且它就是默认——命令行里不再出现 hub 这个词，内部名字没改
> （MCP 回报的 `serverInfo.name` 仍是 `gld-hub`，日志目录是 `logs/hub/`）。

**一个项目 = 一个本地目录 + 它自己的一套规矩**：工具集、命令白名单、读限制、Planning、
历史档案。文件工具默认只读写这个目录；读限制可显式放宽。
**执行命令的工作目录在项目内，不代表子进程只能访问项目内**，详见 [security.md](security.md)。

**登记就是加入。** `gld add <目录>` 或 `gld start <目录>` 把目录登记进来，AI 立刻就能用。
没有"登记了但 AI 看不见"这种状态——老版本留下的例外会在 `gld ls` 里标成"不在服务里"，
`gld start` 会把它们加进来并逐个说出名字。

**停和删是两回事。** `gld stop` 只是让服务不再跑，`gld start` 立刻还能用；`gld rm` 把
这个项目从服务里拿掉，删掉它的配置和凭据（含 OAuth 客户端注册）。两者都不会碰项目文件，所以
存在项目里的 Planning（`.gld/`）和历史档案（`docs/history-session/`）都还在。数据目录里还留着
几样：任务记录（`harness/`，按目录记，同一个目录再加回来还接得上）、命令的运行记录（`runs/`，
同样按目录记，过了 7 天由下一次起命令的 gld 清掉）、委派记录（`agents/`）和日志（`logs/<项目 id>`）。
删之前默认要确认一次（`-y` 跳过）。

**清掉这些，以及目录已经不在了的项目，用 `gld prune`：**

```bash
gld prune --dry-run   # 只列：哪些项目的目录不在了、哪些数据对不上任何留下的项目、各多大
gld prune             # 列完问一次，确认后删（-y 不问）
```

目录不在了的项目会从服务里删掉（和 `gld rm` 一样，项目文件本来就不在了），`gld ls` 里这种项目的路径后面
标着"目录不在了"。只是搬了目录、还要这个项目的，先 `gld upgrade <项目> --path <新目录>`，它就不算了；
外接盘没插上时，盘上的项目也会被列进来，看清单再确认。里面还有命令或 Agent 在跑的那几项这次不动。
确认之后只删你看到的那份清单里、删的那一刻还对不上的：中间把目录加回来了的、新冒出来的，都不碰。
清掉之后，同一个目录再加回来就从头记起。`write-locks/` 里每个目录一个 0 字节的锁文件，不管它。

**`gld start` 不带目录时**：当前目录本来就是（或在）一个项目里，就用它；一个项目都还没有，
默认把当前目录加进来；已开启下节的通用任务空间时则只起服务。其余情况**只起服务，不登记当前目录**——只剩一个服务之后，`gld start`
也是"把服务拉起来"的那条命令，在主目录里随手敲一下，不该把整个主目录交给 AI。
真想加就 `gld add .`。

**大多数改项目的命令不用写项目名：**

1. 你写了项目名（`gld set api …`、`gld ls api`）或 `-w <id | id 前缀(≥4位) | 名称 | 路径>` —— 用它；
2. 没写，就看**当前目录**属于哪个项目（嵌套时取最深的那个）；
3. 还定不了，但你**总共只有一个**项目 —— 就用它。

> 名称重复时会报"匹配到多个项目"并列出来，改用 id 前缀即可。

**服务的端口是固定的**（默认 28764），改用 `gld upgrade --port 30000`。项目登记时也会分到
一个"MCP 端口"，那是以前单项目服务留下的字段，现在没有东西监听它，不用管。

### AI 那边看到什么

- `list_workspaces`：列出服务里的项目（名称、id、路径、工具集）。`caller` 标识本次已认证的调用方：
  MCP grant 返回 `kind: "mcp"`、稳定的 `grant_id` 和 `credential` 类型（`token`、`oauth`、`url` 或 `tunnel`）；
  本机操作员只返回 `kind: "local_operator"`。只读 grant 同样能查询；回包不含凭据 ID 或秘密。
- 工作区工具都有**必填**参数 `workspace`，填项目的名称或 id；服务级的
  `list_mcp_tools` / `call_mcp_tool` / `read_mcp_result` 不带它：

  ```text
  read_file  workspace=api  path=src/main.rs    读的是 api 项目的 src/main.rs
  read_file  workspace=web  path=src/main.rs    读的是 web 项目的 src/main.rs
  read_file  path=src/main.rs                   报 WORKSPACE_REQUIRED，报错里列出能填什么
  ```

- `workspace_context`：取某个项目自己的说明文件、Skill、历史摘要和 Planning 模式。
  服务会提示 AI 第一次进一个项目前先调它。

名称重复时填名称会报 `WORKSPACE_AMBIGUOUS`，要求改填 id——不会挑一个猜。

### 不属于项目的任务：work_session

转换文件、整理临时资料等任务没有代码项目时，可以让 gld 创建专用执行目录，复用已有文件和命令工具。
用户不用 `gld add`、新建 Git 仓库，也不用给每次任务单独配置连接器。
**此能力默认关闭。**网络创建入口已接通：它要求调用方的 grant 带 `managed_workspaces` 服务能力和 write，
且服务开关打开；不满足就是普通的拒绝（未初始化授权时是 `503 / AUTH_NOT_READY`）。配置仍由本机操作员管理：

```bash
gld upgrade --work-sessions true    # 由本机操作者开启；沿用现有 upgrade 配置与服务重启流程
gld start                         # 没有项目也能只起服务，不把当前目录登记进去
```

关闭用 `gld upgrade --work-sessions false`，只关闭入口，不删除已生成的文件。MCP 的 noauth 配置不再允许。
权限模型要求 AllProjects grant 显式具有 `managed_workspaces` 服务能力和 write，并满足服务开关与工具档限制；
默认 grant、URL 凭据和 Actions 均不获得此能力。启用服务开关不会自动给任何客户端授权。
这是 **MCP 服务级**入口，不是一个普通项目工具，不通过 `gld tool call -w <项目>` 创建。
空间归属继续按稳定 CallerId 隔离，AllProjects 不让客户端看见别人的托管空间。

| 调用 | 当前实现 |
| --- | --- |
| `work_session action=start client_request_id=<本次任务唯一标识> purpose=<可选简短用途>` | 自动创建目录，返回完整 `workspace` ID；同主体同请求重试返回同一空间，不覆盖已有文件。用途变化需换请求 ID |
| `work_session action=list` | 只列当前调用方的托管空间；默认 20 条，`limit` 为 1–100，下一页传回 `next_cursor` 作为 `cursor` |
| `work_session action=status workspace=<返回的完整ID>` | 检查归属和目录，返回创建/最近使用时间、记录状态及策略；不宣称文件已经交付或所有进程已经结束 |

创建后先调 `workspace_context workspace=<返回的完整ID>`，再让 `read_file`、`apply_patch`、
`exec_command` 等普通工具带上同一 ID。**不沿用隐式的“当前项目”，不带 workspace 仍报错。**
托管空间只认完整 `work-…` ID，不按名称或前缀猜测；`list_workspaces` 继续只列用户项目，并给出通用入口提示。
两个聊天应各用不同的 `client_request_id`；共用同一条凭据属于同一个调用主体，不是两个安全账户。

任务文件落在实际 `GLD_HOME/work/<id>/`，登记元数据在同级 `managed-workspaces/<id>.json`，
不会出现在可编辑的任务根。文件读写仍限对应目录，命令使用 guarded 策略，委派默认关闭；
不继承任意业务项目的规则，也不把工作目录当 OS 沙箱。目录或登记被替换成链接时拒绝访问；
已完成创建的目录丢失时拒绝并保留记录，不偷偷新建一个空目录冒充原任务。

**保留结果：**`work_session action=retain workspace=<ID> keep_paths=["result.txt"]`
将明确选中的普通文件复制到 `GLD_HOME/artifacts/<workspace>/`，核对大小和 SHA-256 后登记。
不删除源文件；相同路径/内容的重复保存返回原 ID，内容改变会保留新的版本，不覆盖旧产物。
每个空间至多保留 32 个文件版本，单文件最多 256 MiB；目录、软链、Unix 硬链接、隐藏路径和越界路径拒绝。
`work_session action=artifact artifact_id=<ID>` 返回文件名、大小、校验值、类型和保存位置；
加 `include_content=true`（或 `output=text`）返回最多 64 KiB 的 UTF-8 原文；默认 `output=metadata` 只返回元信息。
使用 `output=mcp_image` 则返回真正的 MCP 图像内容，可在临时目录关闭后继续查看；不能同时要求 `include_content=true`。
按真实文件内容识别 PNG、JPEG、GIF、WebP，原始输入最多 16 MiB、每边不超过 16384、总像素不超过 4000 万。
预览取首帧并编码成 PNG，最长边至多 2000，只缩小不放大；编码后最多 2 MiB，必要时进一步缩小。
回包 `image` 说明原图和预览尺寸、大小及是否缩小；图像数据只放在 image 内容块中，不重复塞进结构化字段或文本。
预览会丢弃原件附加元数据，不改动已保存原件；格式错误、损坏、超出限制均明确拒绝，不改为返回未经核验的内容。
其他二进制或更大的原件仍使用保存位置另行交付，本接口不是通用下载地址。
其他主体不能凭产物 ID 读取。保存和文件调用共用逐空间的操作锁，但不是对同一系统账号的 OS 沙箱。

**结束任务：**`work_session action=finish workspace=<ID> keep_paths=["result.txt"]`
先保存所选文件并校验，再持久化收尾方案，最后删除临时目录。`keep_paths` 必须明确给出，空数组表示
不额外保留文件；此前已保存的产物不删除。重复 finish 必须使用相同路径集合，完成后返回原收尾结果，
不会重建工作目录。复制或校验失败时原目录保留；删除中断时状态为 `closing`，再次调用继续，
不能把它当成已清理。`closed` 后通过 `artifact` 继续取结果，普通文件与命令调用不再进入旧目录。

`status` 返回 `resources`：活跃命令、未结清/终态不明命令及未结束委派阻止清理。
有派发时间但结局未知的委派也会阻止清理；先在本机检查项目和进程，再用 `gld agent dismiss` 解除阻塞。
命令发出前会持久化资源意图，缺失或已过期的日志不会自动清掉这个阻塞。仅在跨进程锁确实可用时删除目录。
旧 W0 记录缺少这份执行历史，也不直接视为可删除，先保留产物并由操作员核对现场。
覆盖范围是 gld 管理的命令；外置 MCP provider、任意程序自行脱离管理的进程与其缓存仍属于后续 W2，
不能声称这套检查提供了 OS 沙箱或已经管理所有桌面资源。

**保留期与到期清理：**新空间默认在 7 天没有实际文件/命令调用后到期；普通工作区调用或重复 start
会刷新期限，`status` / `list` 查询本身不延期。`finish outcome=failed keep_paths=[...]` 保存所选结果，
原目录继续保留 24 个空闲小时，返回 `closed=false`，不把失败说成已清理。
`retain retention_hours=48` 调整空闲保留时长（1～8760 小时）；`retain retain_forever=true`
明确保留整个过程目录，不参与到期清理。两种设置不能同时给出。

创建和收尾后会检查当前主体至多 8 个到期空间；也可以显式调用 `work_session action=sweep`。
每次 `limit` 为 1～16（默认 8），通过 `next_cursor` 继续，阻塞项在 `blocked` 中说明原因。
到期空间也必须经过与 finish 相同的锁、资源检查和产物核验；保留的最终产物不受这类期限影响。
每次 MCP 监听器实际启动后，也会独立检查至多 16 个到期空间，不需要客户端再发清理请求，
且不阻塞监听器就绪。只有通用任务开关已开、服务有认证且不是只读档时运行；
内部按登记主体逐项核验，跨主体汇总不通过工具返回别人的任务内容。
扫描位置与计数保存在 `managed-workspaces/.startup-sweep`，日志只记汇总及错误码；下一次启动从该位置继续并绕回，
避免前面的受阻任务长期挡住后续项。停止服务时取消尚未开始的项，并等待正在进行的单项核验/删除结束。
坏登记、坏扫描记录或无法拿锁时保留未核实目录，不阻止服务本身启动；所属主体可用 status/sweep 排查。
当前没有周期定时器；启动检查也不是清空全部历史，仍不承诺到点立即删除。
未登记目录不在扫描范围内；外部缓存也不在自动清理范围内。

**关闭回执单独归档。** 已关闭回执存入 `managed-workspaces/closed/`，ID 定位索引在
`managed-workspaces/closed-ids/`；任务原 ID、创建请求 ID、产物清单与收尾方案保持不变。
同请求再次 start 返回已关闭记录，不重建工作目录。旧版本尚在主登记目录的 closed 回执在下一次 start 时迁移，
归档中断保留可重试的完整回执；相互冲突的记录报错，不覆盖其中任何一份。
普通工具路由和到期扫描不重复加载全部历史，显式列表仍包含调用方的已关闭任务。

**容量默认值：**每个数据目录最多有 512 个在用空间，关闭回执不占这个名额；在用和归档合计最多
8192 条；`work/` 与 `artifacts/` 的文件逻辑字节预算为 10 GiB。用
`work_session action=capacity` 查看全服务汇总的 `limits`、`usage`，不返回其他主体的名称或文件列表。
容量开关只能由本机操作员配置；以下命令属于配置操作，服务在运行时按现有升级流程生效：

```bash
gld upgrade --work-max-active 128 --work-max-records 4096 --work-max-bytes 5368709120
```

要求 `1 <= 在用上限 <= 总记录上限 <= 8192`，字节预算大于零。降低上限不删已有记录，也不妨碍
读取产物、重试同请求、查询状态或不新增复制的收尾。达到上限时新建或新增产物复制被拒，原文件保留；
可以先保存/导出重要结果，显式收尾或 sweep 符合期限的临时空间，再重试。
所有服务直接进行的产物复制共用预算锁，防止两个保存同时各自花掉同一份余额。

这是**新建/保存的准入预算，不是硬磁盘配额**：不会拦截任意命令自行写文件，也不计服务日志、配置、
回执元数据或外部缓存。统计 work/artifacts 下普通文件的逻辑大小，不跟随链接；未知目录中的普通文件也计入
占用但不因此删除。最多扫描 100000 个文件/目录项，读不了或超出扫描范围就报使用量无法确认，不按零处理。
如需限制子进程持续写满磁盘，应另配操作系统或容器配额。列表状态 `active` 表示已建好可访问，不等于有命令正在运行。
`gld prune` 会保留已登记空间的 Harness、运行和委派记录，即使任务目录暂时不在也不会当成垃圾；
登记损坏时先报错、停止清理。命令输出本身仍遵循原有运行记录保留规则，不因托管空间无限延长。
关闭回执和产物不会为了腾出名额被静默删除；图片回传只提供有界预览，不替代原件交付。
归档布局改变后，不应直接回退到只识别主登记目录的旧二进制，否则旧程序看不到关闭回执；升级与回退先备份数据。
设计见 [RFC-0010](rfc/0010-managed-work-sessions.md)。

### 桌面执行器预检：computer probe

这是已经提供的 **Cua 专用研究预检**，不是使用 gld 基础功能的必经步骤。
AI 现在看得到网页（[Playwright 截图](#用浏览器验页面单独配一个隔离的-playwright-mcp)），想看整个桌面只能走 macOS 的 `screencapture`，要先[办好授权](daemon.md#让-ai-能截屏macos)。轻量桌面仍按 [RFC-0013](rfc/0013-native-machines-and-desktop.md) 后续实施；原生节点项目读取见下节。
它不要求 Cua 或 ccnm。本节保留已有命令用法，只有明确选择研究 Cua 时才在执行器所在机器运行：

```bash
gld computer probe
gld computer probe --binary ./cua-driver
```

默认只找已安装的可执行文件、读取大小与 SHA-256，**不运行执行器**。没有文件就返回
`PROVIDER_NOT_FOUND`，不会下载、安装、开启 MCP 转发或拉起 gld 守护进程。
这个命令直接在本机执行，不通过 Backend；现有服务尚未换装也可以用新编译的 CLI 做预检。

先按执行器的发行流程核验来源、归档校验值和签名，再用已安装**可执行文件**的摘要显式连接：

```bash
gld computer probe --binary ./cua-driver --connect --sha256 <SHA256>
```

下载压缩包与解压后的可执行文件摘要不同；`probe` 给出的摘要本身也不证明来源可信。
当前接入研究基线固定为 `cua-driver-rs-v0.38.0`（预发布版），握手须报告 `cua-driver`、`0.38.0`
和 MCP `2025-06-18`。连接固定使用 `mcp --direct`，只发送握手、初始化通知和工具列举，
**不调用工具**，不读取窗口、截图或用户 Skill，不将执行器的 instructions 当成系统指令。
实际安装和 macOS 的应用授权归属另按 [RFC-0011](rfc/0011-computer-use.md#43-c0-协议预检基线) 验证。

`--json` 返回 `mode`、`binary`、`protocol`、`process_started`、清理结果和失败代码。
`ok=true` 只说明对应的文件检查或协议检查通过，`desktop_verified` 始终为 false；
权限、图像、元素树、中文输入、动作核验与桌面停止仍未被这条命令验证。
成功发现的工具目录生成 `tools_sha256`，可用 `--tools-sha256 <SHA256>` 与上次已审查的目录比较；
名称重复、非法输入 schema、目录过大或指纹变化均明确报错，不静默适配。

显式连接使用新建的私有临时目录，HOME、XDG、Cua 状态和临时路径都指向其中；只继承 PATH 和必要的
Windows 启动变量，不继承用户 API 密钥或现有执行器配置，并设置关闭执行器遥测的环境变量。
这只是启动环境约束，不是 OS 沙箱，也不证明执行器不会自行联网。gld 不提供模型 API、不联网安装组件。
握手与分页共享 `--timeout-ms` 总期限（100～30000，默认10000）；停止进程和删除目录的时间另计。
结束或失败后关闭本次 stdio 进程，清理本次目录；清理失败会返回保留位置，不扫描其他缓存或接管常驻 App。
本机进程退出不等于桌面输入停止已通过验收，公开 `computer_manage/observe/act` 仍未提供。

### 原生 gld 节点：项目读写与凭据管理

> D18 源码已支持原生节点文件读取、补丁预检和提交。Hub 和节点均需支持节点授权协议 2，不需要 CCNM、SSH 或其他执行工具；旧节点不能按“缺字段等于只读”接入。

目标机主动连回 Hub。文件协议 2 继续可用；两端另外协商了项目测试和会话回收时，写 grant 才能在目标机明确 `--run` 的项目上[跑 Cargo 测试](#让目标机跑命令)。
已有预置凭据也可继续使用。设计见 [RFC-0013](rfc/0013-native-machines-and-desktop.md)。

#### 接入一台新机器

在 Hub 的本机终端生成邀请：

```bash
gld node invite build-machine
```

它打印 Hub 入口、邀请，以及目标机要跑的两行命令（macOS / Linux 和 Windows PowerShell 各一份）。到目标机粘贴，
把示例路径换成要共享的目录。第一行装 gld，已经装了的跳过；第二行长这样：

```bash
printf %s '<邀请>' | "$HOME/.local/bin/gld" join --hub https://hub.example.com/hub --share /path/to/project --invite-stdin --autostart
```

它显示 Hub ID、执行账号、共享目录和逐项目权限，终端确认一次后配对，配上开机自启，节点就在后台连上了。
要确认连上了，跑 `gld node doctor`。第一行的安装脚本见[安装](install.md#一条命令安装)。

**邀请里的地址从哪来。** 目标机把这个地址存进配置，之后一直连它，所以必须是固定的。默认用服务的公网入口；
Cloudflare 临时地址、OpenAI 隧道和没有入口都会报错，不生成邀请：临时地址下配对能成，Hub 一重启全部节点掉线，
OpenAI 隧道则根本没有节点能连的地址。配固定入口（`gld share --tunnel cf:<域名>`、`frp:<配置名>`、`https://<已有反代的地址>`），
或者用 `gld node invite <名称> --hub <地址>` 直接指定。地址要是 HTTPS；只有回环 IP 能用明文 HTTP。

**邀请。** 邀请最后一段是 Hub 公钥，目标机配对时存进配置，之后每次连接和 Hub 发来的
每条消息都用它核验，原理见 [security.md](security.md#原生节点目标机认-hub-靠钉住的公钥不只靠证书)。邀请十分钟有效，只能建立一个节点；相同名称的新邀请
替换尚未使用的旧邀请，已经登记的机器应使用原配置或轮换凭据。Hub 只存邀请摘要，
最多保留64个待配对邀请，每个邀请在八次错误秘密尝试后失效；重新生成可恢复配对。
邀请只能交给要加入的目标机，不作为 MCP、OAuth 或节点长连接的凭据。

**`gld join` 的参数。**

- `--share` 可重复，写目录或已登记项目的名称、完整 ID。没登记过的目录会先登记，这一步只写本机记录、不拉起守护进程，
  配对取消也不撤销。项目须开启 `confine-reads`，新登记的默认就是开的。写 `--share ~/code/x/src` 而 `~/code/x` 已登记时，共享的是
  `~/code/x`，确认时显示的路径才算数。
- `--write`、`--run` 可重复，选中的项目必须同时在 `--share` 里。省略时全部只读。本机项目的工具档须允许写入或命令，否则报错，不会代改项目配置。
  文件写入授权不包含命令执行或配置管理权限。
- `--config` 默认放在数据目录的 `nodes/<Hub ID>.json`。这台机器只接了一个 Hub 时，后面的 `gld node run`、`gld node shares`、`gld node doctor`、
  `gld node autostart`、`gld leave` 都不用写它；接了多个 Hub 时不写会报错并列出路径。配置不能放进共享项目。
- `--autostart` 配对后配上开机自启。自启动配不上时（比如容器里没有 systemd）配对照样算成功，改用 `gld node run`。
- `--yes` 用于非交互调用，代替终端确认。`read_only=false` 表示允许文件写入，`commands=true` 表示能跑命令（见下面[让目标机跑命令](#让目标机跑命令)）。
- `--ca-certificate <DER文件>` 用于私有 CA，TLS 主机名仍需匹配。

确认前不会发送邀请或创建含凭据的配对状态。目标端不会为配对启动本机 daemon。

目标机在第一次请求前将随机机器 ID、独立节点凭据和共享设置保存到同目录的
`node.json.pending`，成功后发布为 `node.json`。Hub 把登记和消费邀请一起保存；
响应丢失时，用相同配置路径、Hub、共享和权限设置及邀请重跑原命令，会恢复同一登记。
已消费或过期邀请无法登记第二台机器；恢复还须原节点凭据有效、未撤销且未轮换。
参数变化、已有正式配置或配对身份不符会报错并保留原文件；不自动覆盖另一绑定。
若正式配置已经发布，只因清理 pending 失败而报错，配置仍可用于 `node run`。

配对使用基地址下 `/nodes/v1/pair`，反代须同时转发这条 HTTP 路由和下面的 WebSocket 路由；
旧 `/hub` 前缀通过现有网关转发。HTTP 请求限十秒、响应限16 KiB，拒绝重定向；
失败保留 pending，命令不回显永久凭据。
配置与 pending 在 Unix 使用属主检查及私有权限；Windows 创建时指定当前账号独占的受保护 DACL，
读取时核对同一文件句柄，无法确认 ACL 的卷拒绝保存。配置操作以稳定文件锁互斥，
文件在私有写入后无覆盖发布。`node.json` 及同目录的 pending、锁文件须一直保留在共享项目之外。

#### 查看和修改目标机共享项目

在目标机的上述私有目录查看这份配置的共享名单和文件写入权限；节点正在运行时也可以查看：

```bash
gld node shares --config node.json
```

要修改权限，先结束节点（前台按 Ctrl-C；配了自启动的跑 `gld node autostart disable`，改完再 `enable`），再列出要保留的全部共享项目和全部可写项目。
例如保留 `api`、`web`，只允许修改 `api`：

```bash
gld node shares --config node.json --share api --share web --write api
gld node run --config node.json
```

要把两项都恢复只读，结束节点后执行：

```bash
gld node shares --config node.json --share api --share web
```

不传 `--share` 是查看；传入一个或多个 `--share` 会完整替换共享和可写名单。
替换时省略 `--write` 会撤回全部文件写入权限，新加入的共享项目也不会继承旧权限；
`--write` 不能单独使用，且所选项目必须在本次 `--share` 名单中。
名单须保留1～256个明确项目。重复、未知、名称歧义、未开启 `confine-reads`，
或对本机只读工具档的项目请求写入时拒绝修改，原文件保留。
节点进程在在线、断线等待和重连期间都持有这份配置的锁；须结束进程后再改。
修改只更新目标机文件，重新运行节点并完成项目发现后 Hub 才更新目录；剩余项目句柄保持不变，
被移除的项目不再接受调用。修改保留 Hub 地址和身份、机器 ID、节点凭据及 CA 信任设置。

#### 让目标机退出 Hub

在目标机执行：

```bash
gld leave
```

它先撤掉自启动（配过的话，撤不掉就报错，什么都不删），再删掉节点配置和没配对完的 `.pending` 文件，凭据随之消失，这台机器之后连不上 Hub，要回来得重新邀请和配对。
项目文件和运行记录不动，空的 `.lock` 文件留着。节点在前台跑时报 `Node configuration is in use`，先按 Ctrl-C。

Hub 上的登记不会跟着消失，显示离线：节点凭据只能用来连接，不能调 Hub 的管理操作。
不再用这台机器就在 Hub 上执行 `gld node revoke <机器 ID>`，再 `gld node remove <机器 ID>`，机器 ID 在 `gld leave` 的输出里。

#### 让节点一直在线

```bash
gld node autostart enable
```

它把节点交给系统的服务管理器并立刻在后台启动，不要管理员权限。前台 `gld node run` 还开着时会报错，先按 Ctrl-C。
`gld node autostart status` 查看，`gld node autostart disable` 停掉并删除，节点配置不动。

| 系统 | 用的是什么 | 什么时候回来 |
| --- | --- | --- |
| macOS | `~/Library/LaunchAgents/dev.gld.node.<机器 ID 前 12 位>.plist` | 这个账号登录后。SSH 进来配、没人登录桌面时也能起，但重启后要有人登录才回来 |
| Linux | `~/.config/systemd/user/dev.gld.node.<…>.service`，同时开 `loginctl enable-linger` | 开机后，不用登录。linger 开不了时会提示，那样退出登录节点就停 |
| Windows | 当前账号的登录计划任务 `dev.gld.node.<…>`（没在 Windows 真机跑过） | 这个账号登录后 |

- **换了二进制重跑一次 `enable`** 就换上新版，它会先停旧的。
- **环境是开启时的快照：** `PATH`、`GLD_HOME`、语言和代理变量记进服务定义。服务管理器给的 PATH 很短（launchd 只有 `/usr/bin:/bin:/usr/sbin:/sbin`），
  不记的话 AI 跑命令会报 `Program not found on PATH`。装了新工具或换了代理，重跑 `enable`。Windows 的计划任务记不了环境，`GLD_HOME`、代理和 PATH 都用账号自己的环境变量。
- **日志在配置旁边：** `<配置>.log`，超过 4 MiB 轮转一次，只保留一代。`gld node doctor` 会带上最后 5 行。
- **出错时和前台不一样：** 前台遇到证书失败、入口 404 这类错误会退出让人看；自启动下没人看，每隔 60 秒重试，
  否则笔记本遇到公共 Wi-Fi 的认证页面就会一直离线。启动时项目目录还没挂载、数据文件读不了也一样等着。
  - 收到 401（凭据被撤销，或入口的反代加了自己的认证，节点分不清）：停掉它起的命令，每 10 分钟再试一次。真被撤销的话要重新加入。
  - Hub 身份对不上：退出，退出码 0，服务管理器不再拉起。节点凭据在对方证明身份之前就发出去了，不能反复送给可能的冒充者。
  - 配置文件没了：同样退出。
- **崩溃或断电后：** 进程由服务管理器在 10 秒内拉回。Hub 那边的旧连接还没释放的话，
  新进程收到 409，退避重试，正常几秒内接上；一分钟还不行就改成每分钟试一次，日志里会写，这时多半是别处在用同一份配置。
- **命令照样跟着节点走：** `autostart disable` 或重跑 `enable` 都会停掉这个节点起的命令，见下面[让目标机跑命令](#让目标机跑命令)。
- **`disable` 只在节点真停下后才算成功。** 从 `su` 切来的会话连不上用户服务时会报错，定义留着，换正常登录的会话再跑。

#### 连不上时查什么

```bash
gld node doctor
```

它用和节点相同的代理、证书和身份校验握手一次 Hub 就断开，把配置、共享项目、节点进程、代理、网络和握手结果逐项列出来，
每项失败都给修法，有 ✗ 时退出码 1。输出不含凭据和代理密码，可以直接发给别人看。常见结果见[排错](troubleshooting.md#目标机节点)。

#### 只能经代理出网的机器

设好环境变量就行，配对和长连接用同一份判断：

```bash
export HTTPS_PROXY=http://proxy.example.com:8080
```

- 按 `HTTPS_PROXY`、`https_proxy`、`ALL_PROXY`、`all_proxy` 的顺序取第一个非空的。`NO_PROXY`、`no_proxy` 列的不走代理（逗号分隔，支持 `*`、域名后缀、IP、CIDR）。
- 只支持 HTTP CONNECT 代理。写成 `socks5://`、`https://` 时启动就报错，不会落成连接超时。账号密码写进地址：`http://用户:密码@host:port`。
- Hub 是回环 IP 时不走代理。`localhost` 不算，要直连就写进 `NO_PROXY`。
- CONNECT 隧道里 TLS 仍是端到端的，代理看不到节点凭据。代理本身解密 HTTPS 时证书校验会失败，导出它的根证书（DER 格式）用 `--ca-certificate` 加入。
- 自启动不继承终端的环境，改了代理要重跑 `gld node autostart enable`。

#### 让目标机跑命令

先在目标机点名允许跑测试的项目。`gld join` 和 `gld node shares` 都用 `--run`：

```bash
gld node shares --config node.json --share api --share web --run api
gld node run --config node.json
```

这样 `api` 可以写文件和跑项目测试，`web` 只读。`--run` 自带文件写入，不用再写 `--write`：能跑命令就能改任何文件，
没有“能跑不能写”这一档。注意和 `gld grant` 不一样，那边 `--write` 就包含跑命令；节点这边 `--write` 不开放命令工具
（有一种例外，见 [security.md](security.md#原生节点目标机认-hub-靠钉住的公钥不只靠证书)）。

**只对信任的项目和写 grant 开 `--run`。** 测试和构建脚本以目标机账号运行；`--offline` 约束 Cargo 获取依赖，不限制脚本联网或访问账号文件。需要隔离时，给节点单独的系统账号。

- **跑一次测试：**在 `list_workspaces` 找到项目的稳定 `id`，确认 `tools` 里有 `exec_command`。向它传 `{"workspace":"<id>","argv":["cargo","test","--locked","--offline"],"yield_time_ms":0}`。当前只支持这组参数在项目根运行；目标机须装好 Rust 工具链，项目根须有 `Cargo.toml` 和 `Cargo.lock`，依赖必须已缓存。不能传 shell、stdin、服务端口或自选命令。
- **看输出或停止：**保存返回的 `session_id`，用同一 grant、项目和主体调用 `read_output` 或 `kill_session`。目前没有网络 `write_stdin`、`list_runs` 或委派入口。
- **目标机说了算：**本机项目的 `command-policy` 和工具档照样管用，默认 guarded 下不在白名单的命令报 `POLICY_REJECTED`；
  目标机把项目工具档改成只读后立刻生效，不用重启节点。
- **只有自己看得到：**命令按 Hub 上的调用方分开，别人拿着 `session_id` 也只会收到 `SESSION_NOT_FOUND`。
  同一 grant 下不同 OAuth client_id 分开；共用同一 token 或 URL 凭据的客户端算同一个调用方。
  要分开就分别签发 grant，或使用不同的 OAuth 客户端。
- **断线不重跑：**连接断了命令继续跑，拿到过会话 ID 就在重连后用 `read_output` 看结果。
  调用时断线会收到 `NODE_OUTCOME_UNKNOWN`，这时命令可能已经起来了；没有会话 ID 就请目标机操作员核实，别再启动一次。
- **节点退出命令就停：**按 Ctrl-C、系统发 SIGTERM、关终端或 SSH 断开（SIGHUP，用 `nohup` 起的不算）、
  机器被 `gld node revoke` 撤销（前台节点退出，自启动的节点不退出但一样停命令），它起的命令都会被停掉，本机运行记录记 `interrupted`。
  项目从目标机移除后，它上面的命令也会停。节点进程被 `kill -9` 或崩溃时没人收，命令会继续跑（`timeout_ms` 也是节点在管，节点没了就不生效），
  得到目标机上手动停；节点再起来后记录显示 `unknown`。systemd 管着的节点例外：它按 cgroup 把命令一起收了。
- **等命令时机器是忙的：**`exec_command` 的 `yield_time_ms` 等多久，这台机器的连接就占多久（最多 30 秒），
  别的调用（包括 `kill_session`）等 5 秒还轮不到就收到 `MACHINE_BUSY`，再调一次就行。长命令传 `yield_time_ms: 0` 或一个小值，
  再用 `read_output` 查，别让它占着。

`--json` 输出 `hub_url`、`hub_id`、`machine_id`、`config_path` 和 `workspaces`，不输出凭据或 CA 路径。
每个项目有 `id`、仍可取得的 `name` / `path`、`available` 和 `read_only`。
只有配置明确允许文件写入、项目仍有登记且开启 `confine-reads`、本机工具档也允许文件写入时，
`read_only` 才为 `false`；具体补丁仍须通过目标项目的其他检查。
`available` 只表示本机仍有项目登记且开启了 `confine-reads`；在线状态或目录是否可访问须另行判断。
失去登记的项目仍保留 ID，`available=false`，缺失的名称和路径省略，方便操作员修正名单。
查看和修改都在目标机本地执行，不会启动 daemon。

#### 使用预置凭据或管理已登记节点

先在目标机用已有 `gld add` 登记要共享的目录，再从 `gld --json ls` 取得确切项目 ID。
目标机不必启动 MCP 服务；项目必须开启 `confine-reads`。在 Hub 用一个独立随机凭据登记机器：

```bash
gld --json node register build-machine --credential-stdin < node-credential.txt
```

凭据文件由操作员事先准备，至少32个字符，仅含英文字母、数字、`_`、`-`；
应使用至少256位的安全随机值。命令从 stdin 读取，只返回 `hub_id`、`hub_public_key`、`machine_id`、展示名称和 `revoked` 状态。
Hub 只保存节点凭据的 SHA-256 摘要，节点凭据应独立生成；登记仍校验活动节点与服务、项目配置中的凭据冲突。
旧 grants 字段仅保留原值，不参与节点凭据验证，也不作为新的 MCP 授权来源。
登记复用现有 CLI/守护进程的配置写入口；正在运行的守护进程协议过旧时会要求先升级。

要停止某台机器的访问，在 Hub 使用登记返回的完整机器 ID：

```bash
gld --json node revoke <machine_id>
```

撤销会先保存失效状态，再关闭旧连接；成功返回时旧连接已收回，其他节点照常服务。
已有调用可在原期限内完成，撤销不会回滚已经执行的动作；后续调用返回 `MACHINE_REVOKED`。
机器身份和项目目录保留，重复撤销返回相同状态，所以它还会以离线、`revoked` 的样子出现在 `list_workspaces` 里。确定不要了就删掉：

```bash
gld node remove <机器 ID 或名称>
```

只能删已撤销的机器，没撤销的会报 `Node ... is still active`，什么都不改。删除后 AI 手里这台机器的旧句柄报 `WORKSPACE_NOT_IN_HUB`，名称可以给新机器用；
要恢复只能重新邀请，会得到新的机器 ID 和项目句柄。Hub 自己的身份不变，其他目标机不受影响。
目标机上的配置和文件没动，它还在跑的话会继续收到 401，到那边跑 `gld leave` 清掉。

要更换凭据或恢复已撤销的机器：

```bash
gld --json node rotate-credential <machine_id> --credential-stdin < new-node-credential.txt
```

新凭据须独立生成，不能与任一节点当前凭据或服务、项目配置中的凭据相同；校验失败不会关闭健康连接。
成功后旧凭据失效、旧连接关闭，`revoked` 变为 `false`。在目标机的私有配置中替换 `credential`
并重新运行节点，Hub ID、机器 ID 和项目句柄保持不变。这里管理的是节点专用凭据，现有 MCP/OAuth 授权保持不变。

在目标机所有共享项目之外的私有目录，准备仅执行账号可读的 JSON 文件，例如 `node.json`。
下面只授权其中一项共享项目写入；只读配置省略 `writable_workspaces`。要跑命令时再加
`"runnable_workspaces": ["<项目ID>"]`，这些项目必须也在 `writable_workspaces` 里：

```json
{
  "hub_url": "https://hub.example.com/hub",
  "hub_id": "<登记返回的32位Hub ID>",
  "hub_public_key": "<登记返回的64位Hub公钥>",
  "machine_id": "<登记返回的32位机器ID>",
  "credential": "<与登记时相同的专用随机凭据>",
  "workspaces": ["<允许文件写入的本机项目ID>", "<只读共享的本机项目ID>"],
  "writable_workspaces": ["<允许文件写入的本机项目ID>"]
}
```

`workspaces` 是完整共享名单；`writable_workspaces` 是其中允许文件写入的项目完整 ID，必须去重且为其子集。
旧 JSON 和旧 pending 没有这个字段时继续全部只读；空列表保存时也省略该字段。
配对恢复会核对原共享与写入范围，不会因重试把旧只读配置升级成可写。
只有目标机本地操作员可扩大这份范围，Hub 调用参数或内部身份字段不能代替本机授权。

配置文件须位于每个共享项目根目录之外；共享根也须与 gld 控制数据目录（`GLD_HOME`，
默认 `~/.config/gld`）分开，不能包含它或位于它里面。否则项目文件权限可能触及节点凭据、
项目登记或下一次启动的授权。`gld join` 在保存 pending 和发送请求前检查，`gld node shares` 在替换前检查，
`gld node run` 在建立连接前检查。检查使用实际目录，解析配置父目录、项目目录和控制目录的符号链接；
目录无法解析时明确拒绝。

`hub_url` 是基地址，保留已有 `/hub` 等前缀，不填 `/mcp`。
节点连接的是基地址下 `/nodes/v1/connect/<machine_id>`；同一入口的反向代理须转发这条
WebSocket 路由。节点验证 TLS 证书、主机名、Hub ID，以及 Hub 用私钥对本次连接随机数的签名；
连上后 Hub 发来的每条消息也要带对得上顺序的签名。任何一项不符，节点直接退出，不执行那条消息，
报错写的是 `could not prove the pinned Hub key` 或 `Hub message signature or order is invalid`。
前者多半是 `hub_url` 指向了别的 Hub、`hub_public_key` 填错，或 Hub 的节点私钥换过（这时要重新配对）；
后者说明链路上有东西改过消息。没有 `hub_public_key` 的旧配置读不出来，要重新 `gld join` 或按登记输出补上。
旧全局网关的 `/hub` 节点路由也连接同一登记表，并继续受 `use_global_gateway` 开关约束。
使用私有 CA 时可在配置增加 `ca_certificate`，指向不超过64 KiB的 DER CA证书；
这是显式信任该 CA，仍验证主机名。HTTP/WS 只允许显式的回环 IP，用于本机隔离测试，
不用于跨机器连接，TLS 失败也不会退回明文。

Unix 上配置文件须设为仅当前账号可读写（例如 `chmod 600 node.json`），然后运行：

```bash
gld node run --config node.json
```

此进程只建立出站连接，前台保持运行；不启动本机入站 MCP、OAuth、隧道或 ccnm。
每台机器到该 Hub 只有一条连接，所有共享项目和已认证调用方共用；
初次重复接入会退出，原连接继续服务。网络暂时不可用、连接断开或超时后，节点按1、2、4、8、16秒
逐步增加等待，随后在最多30秒内重试，并加入小幅随机错开；实际连接稳定一分钟后才重置等待。
重新连接会重新鉴权、初始化、列项目，同一个节点进程保留原调用方和项目运行时，不重放任何旧请求。
若断线时工具仍在执行，会先等这一条调用收尾并丢弃旧响应，再建立下一条连接。

凭据被拒绝（HTTP401/403）、Hub 身份不符、TLS 验证失败或永久协议错误会退出，修正后再运行。
重接时旧连接名额尚未释放，连续 HTTP409 最多等待60秒；期间出现真正的网络故障则继续普通退避，
不会把网络停机当成重复节点。Hub 关停返回 HTTP503，可重试。Ctrl-C 可中断连接、退避和收尾等待，
退出节点连接进程；这不表示已开始的同步工具被强制取消，也不回滚已经执行的动作。

先在 Hub 调 `list_workspaces`，找到 `kind: node` 的项目，用它的 `id` 调 `read_file`，例如 `{"workspace":"<节点项目句柄>","path":"README.md"}`。不要传目标机的路径或本地项目 ID。完整的 `n_` 节点句柄不按名称匹配；就算本机项目恰好同名，也须用那个项目自己的 ID 访问。本地显示名为空白、含控制字符或超过 256 字节时，节点只在对外目录中用项目 ID 代替该名称，不改本地登记。节点句柄由机器和项目的稳定 ID 决定，同名项目不能互换；离线后仍可识别，但不会改在 Hub 本机或经 CCNM 读取。

先看该成员的 `tools`。只读 grant 或只读成员只有 `read_file`。项目在 grant 范围内、grant 允许写入、目标机已用 `--write` 或 `--run` 放行，且两侧工具档允许时，才可用 `patch_check` 和 `apply_patch`。工具档支持提交但不提供独立预检时，目录显示 `apply-only` 或 `apply-only-tests`：可以用 `apply_patch` 的 `dry_run: true` 预检。离线目录不授予写入权；在线目录是握手时的上限，目标机每次调用还要核对当前项目配置。

先预检并保存回包里的 `observed_versions`，再用同一补丁提交，将这张表原样传为 `expected_versions`。预检不会落盘；若有外部修改导致 `FILE_VERSION_CONFLICT`，先读回目标文件，再决定如何改。同批其他文件也不会因这次冲突被部分修改。版本条件沿用[文件版本规则](#文件版本别让补丁盖掉别人的改动)，不传并不等于已检查预检之后的外部修改。

签名只授权本次操作和单个项目，预检签名不能拿来提交。客户端传的 `_meta` 不作为身份。回包的 `_meta["gld/workspace"]` 标明实际节点项目。要运行[项目测试](#让目标机跑命令)，需另外取得执行权限；文件写入不能授权测试或 Agent 委派。

| 返回代码 | 含义与处理 |
| --- | --- |
| `NODE_PROTOCOL_UNSUPPORTED`（HTTP 426） | 节点授权版本缺失或不匹配；使用相互支持的版本，不降级重试 |
| `NODE_TOOL_NOT_ALLOWED` | 该项目或调用方无权使用这个操作，或它不是协议支持的文件工具 |
| `MACHINE_ALREADY_CONNECTED`（HTTP 409） | 这台机器已有连接，先关闭原节点；不会把原连接挤掉 |
| `MACHINE_OFFLINE` | 没有可用连接，本次未发送；不会改用 Hub 本机或另一个同名项目 |
| `MACHINE_REVOKED` | 该机器的专用凭据已撤销，本次未发送；须由操作员轮换为新凭据后恢复 |
| `NODE_TEST_COMMAND_REQUIRED` | 当前只支持[项目测试](#让目标机跑命令)的固定 argv；没有启动命令 |
| `NODE_CARGO_PROJECT_REQUIRED` | 共享项目根缺少可访问的 `Cargo.toml` 或 `Cargo.lock`；没有启动命令 |
| `MACHINE_BUSY` | 这台机器的连接忙了 5 秒还没空出来，本次未发送；稍后显式再调 |
| `NODE_REQUEST_TOO_LARGE` | 请求超出节点消息上限，在写入网络前拒绝 |
| `NODE_RESPONSE_TOO_LARGE` | 读结果超过 8 MiB，连接保留；减小读取范围再试 |
| `NODE_OUTCOME_UNKNOWN` | 已进入发送/等待阶段，但未收到有效回复；本次结果未知，不自动补发 |
| `NODE_RESULT_UNKNOWN` | Hub 经节点桥没有拿到结果（如服务没在跑）；调用可能已在节点上执行过，不自动重发 |
| `NODE_TOOL_UNSUPPORTED` | 这个节点不提供该工具；未发送 |
| `NODE_ARGUMENT_UNSUPPORTED` | 节点不接受所给的某个参数；未发送 |
| `NODE_PROJECT_READ_ONLY` | 该节点项目只读（目标机只读共享或 grant 没有 write）；补丁未执行 |

断线不会重放请求。如果提交补丁后得到 `NODE_OUTCOME_UNKNOWN`，它可能已经落盘；重连后先读回文件核实，不要直接重发。

Hub 等一次回包最多 60 秒（工具自己最多等 30 秒，回包在路上再给 30 秒），调用一回包就返回。超过 60 秒才算超时，
这时连接会被关、节点自动重连，调用方拿到 `NODE_OUTCOME_UNKNOWN`。单条消息写出去最多 30 秒，发满 8 MiB 至少要约 2.2 Mbps 的上行，
再慢就同样断线。一次调用占着这台机器的连接，它没回完时，别的调用最多等 5 秒，
所以并行发几个读请求没问题；等不到才收到 `MACHINE_BUSY`。

撤销或轮换这台机器的凭据、停服务时，在途调用最多再等 2 秒，之后被切断，调用方拿到 `NODE_OUTCOME_UNKNOWN`，
所以 `gld daemon stop` 不会被卡住的调用拖过它 20 秒的等待。

初始化、读写、消息大小与单次工具等待均有上限；空闲期处理标准 WebSocket Ping/Pong 和关闭，
旧连接确认关闭后才释放名额。一个机器的等待不占全局连接表锁，其他机器可独立处理请求。
已有 CCNM 的 `remote_*` 是可选的另一条链路，不参与原生测试会话。

### 成员还可以在别的机器上

下面是已有的 ccnm 远端项目接法，连接与 remote_* 工具保持不变，不需要为了原生节点重配。

如果项目在另一台机器上、并且那台机器用 [ccnm](https://github.com/xwfe/ccnm) 管着，
可以把它也加进服务：

```bash
gld remote add prod
```

`prod` 是 **ccnm 里的项目名**，不是 host 也不是路径——在那台机器上跑 `ccnm workspace list`
能看到有哪些。gld 里也叫这个名字，重名时用 `--name` 另起一个。默认能改能跑（`coding`），
只想让 AI 看的加 `--mode read`；对面那个项目没开放 coding 的话，ccnm 会在 AI 第一次
`remote_coding_begin` 时拒绝，不会悄悄降成只读。本机 ccnm 配了不止一台机器时加 `--node <机器名>`，
只配了一台不用填，ccnm 自己认。以前的写法 `gld remote add <名字> --node … --remote-workspace <项目名>` 照样能用。

前提：本机装了 `ccnm`，并且它能连到那台机器。gld 起的是公开命令
`ccnm mcp bridge`，SSH 连接、凭据和对面的目录全由 ccnm 自己管，gld 不碰。

**远端项目的工具是另一套，名字带 `remote_` 前缀。**只读的七个，任何远端项目都有：

```text
remote_workspace_info  workspace=prod                     对面项目的名字、git 状态、平台
remote_read_file       workspace=prod  path=src/main.rs   读对面的文件
remote_list_files      workspace=prod  path=src           列对面的目录
remote_search_text     workspace=prod  query=TODO         在对面搜，只有命中结果过网络
remote_load_skill      workspace=prod                     对面项目自带的 skill，不带名字就是列表
remote_view_image      workspace=prod  path=shots/a.png   看对面的图（PNG/JPEG/GIF/WebP）
remote_read_notebook   workspace=prod  path=a.ipynb       按 cell 读对面的 Jupyter notebook
```

先看 `list_workspaces`：远端项目的 `mode` 和 `tools` 是**这次连接**可用的模式和工具，而不是管理员配置的上限。项目必须仍在授权范围内，grant 有写权限、Hub 不是只读、成员也允许 coding，才会显示 `mode: coding`。指定项目按稳定 ID 匹配，删掉再同名添加不会继承授权；全部项目授权则能访问后来登记的成员。这里不需要 `--service-access`，远端 ccnm 仍可拒绝写入。
写入被拒时，`GRANT_CANNOT_WRITE_REMOTE` 看调用方的项目写权限，`HUB_IS_READ_ONLY` 看 Hub 工具配置，`REMOTE_IS_READ_ONLY` 看成员模式。范围外项目按不存在处理。

**能写的远端项目**多六个工具，先用 `remote_coding_begin` 拿句柄，再调用：
`remote_apply_patch`（改文件，含整文件覆盖和改 notebook 的 cell）、`remote_exec_command`
（跑命令，`cmd` 是 argv、`shell` 是一行 bash）、`remote_read_output`（分页读输出）、
`remote_stop_command`（停掉后台命令）、`remote_call_mcp_tool`（用那台机器上的 MCP server：项目 `.mcp.json` 里声明的、执行账号装的，对面的 ccnm 有可转的才有）、`remote_coding_end`（关会话、放写锁）。

同一调用方在会话还开着时重复 `remote_coding_begin`，会拿回原句柄，原来的输出和后台命令不变。
一个成员一次只有一个写者。写槽被别的调用方占用或正在关闭时，Hub 返回 `REMOTE_WRITE_LOCK_BUSY`
（`details.reason: writer_busy`），等它释放后再开。移除成员或把成员改成只读，Hub 核对成员名单后会收回旧句柄；再开放写入也要重开会话。旧句柄不能调用或关闭新会话。只读连接不占写槽。

**长命令往后台放。**服务对一次远端调用最多等 60 秒，超了这条连接会被丢掉、coding 会话
跟着结束（对面还会把这个会话起的命令一起停掉）。所以前台命令在这边封顶 50 秒：不给
`timeout_ms` 就替你填上，要更久会被拒——那不是小气，是**替你躲开一次连坐**：一条跑过
头的前台命令会把同一个会话里所有后台任务一起带走。跑得久的给 `remote_exec_command` 加
`run_in_background: true`，马上拿到 `output_ref`，再用 `remote_read_output` 加
`wait_ms`（最多 50000）等它，或者 `remote_stop_command` 停掉它。

后台命令活不过这个 coding 会话：`remote_coding_end` 会停掉它们；没人调用的会话也会被
收掉，**挂着后台命令时是十分钟，没挂着是两分钟**。十分钟不是"可以一直跑"——会话占着
那台机器上这个项目的写锁。真要长活的服务（dev server 之类），交给那台机器上的
systemd / launchd，ccnm 只负责起它。

**对面的 ccnm 太老会明说。**gld 在连上时读一次对面有哪些工具，对面没有的工具、不收的
参数，在 gld 这边就报 `REMOTE_TOOL_UNSUPPORTED`，不发过去——老版本 ccnm 遇到不认识的
参数是**默默忽略**，那样 `run_in_background` 会变成前台跑，模型却以为起了后台命令。
遇到这个错就去那台机器升级 ccnm。

**这个错会告诉你对面现在是哪一版**，否则"升级 ccnm"这句话没法执行——你不知道
自己升过没有，也不知道是不是连错了机器：

```text
remote_exec_command on remote workspace prod: the ccnm on that machine does not
take run_in_background on exec_command … It reports itself as ccnm 0.7.1 with
11 tool(s). Upgrade ccnm on that machine, or call exec_command without
run_in_background

details.remote_capabilities = {
  server_name: "ccnm", server_version: "0.7.1",
  tool_count: 11, tools_digest: "3f9a2c1d8b7e4056"
}
```

`tools_digest` 是那份工具表（工具名加各自的参数名）的摘要：版本号一样而摘要不一样，
说明对面装的是同一版号的不同构建。对面没报 `serverInfo` 就写 `unknown`——**说不知道，
不编一个版本号出来**。只有这一种错带这份信息，别的错发生在核对之前，那时还没有
依据可言。

为什么不直接复用本地那几个同名工具：因为**不是同一个契约**。gld 本机也有
`search_text` 和 `list_files`，但两边的分页、参数和错误码都不一样。混用的话，
AI 以为自己在读 A，实际读的是 B。所以用错了直接报错：

```text
read_file         workspace=prod  → TOOL_IS_LOCAL_ONLY（并告诉你该用哪个 remote_*）
remote_read_file  workspace=api   → TOOL_IS_FOR_REMOTE_WORKSPACES
```

两种情况都**不会退而求其次在另一边执行**。

`list_workspaces` 里远端项目带 `kind: "remote"`，没有 `path`——那是对面机器上的
目录，gld 不知道，编一个比不报更糟。`gld ls` 里那一列显示的是 `node:workspace`。

删掉用 `gld rm prod`（`gld remote rm prod` 也行）。远端项目除了这份配置没有别的东西。

连接是**用到才建**：第一次调用才起 `ccnm mcp bridge`，之后复用；只读连接闲 5 分钟收掉，
coding 会话采用前述 2 分钟 / 挂后台命令 10 分钟的规则。
`gld stop` 时正常关闭（让对面读到 EOF 而不是直接杀，否则远端的写锁会留下
标记要人工恢复）。

### 为什么不会串

和[父目录当一个项目](#父目录当一个项目)那条路逐条对比：

| | 父目录当一个项目 | 每个项目单独加进来 |
| --- | --- | --- |
| "当前在哪个项目" | 没有这回事：AI 写的路径就是相对父目录的，`proj-a/src/x.rs` | **服务端不记**，每次调用自己带 `workspace`；两个对话同时各干各的也不会串 |
| 边界 | 父目录，兄弟项目互相读得到 | 每个项目自己的根目录，`..` 和绝对路径的规则和单独一个项目一样 |
| 命令会话 | 共用一张表 | 按"项目 + 谁在调"分：api 里起的命令，拿它的 `session_id` 去 web 读报 `SESSION_NOT_FOUND`；**另一个客户端在 api 里读也一样报它**，见下面第四条 |
| Planning / History / Durable Task | 都以父目录作为同一个项目 | Planning 在项目 `.gld/`，History 在项目 `docs/history-session/`；Durable Task 在 `GLD_HOME/harness/workspaces/<id>/`，按项目分开 |
| 说明文件、Skill | 只读父目录那份 | 按项目单独取，api 的 `AGENTS.md` 不会拿去指导 web |
| 工具集、命令白名单、读限制 | 父目录一套 | 用每个项目自己的。服务的工具集只收紧不放宽：web 是 `read-only`，经服务也写不了（报 `TOOL_NOT_ALLOWED_IN_WORKSPACE`） |

另外四条：

- **所有网络 MCP 调用都需要明确的 grant。** 单工作区、loopback 和隧道都没有“缺少 grant 就全权”的例外。
  项目自己的 Actions 凭据不会变成 MCP 授权；授权文件未初始化时 MCP 网络入口统一返回 `503 / AUTH_NOT_READY`，
  初始化后缺 grant、凭据不对都是 401。
- **不在服务里的项目，AI 看不见。** 填它的名字和填一个不存在的名字，报错一模一样，
  `list_workspaces` 里也没有它。
- **日志各记各的。** 对 api 的请求记在 api 自己的请求日志里（带 `[hub]` 前缀，
  `gld logs -w api` 看得到），web 的日志里没有；服务自己的日志（`gld logs`）记全部。
- **命令会话还按稳定 CallerId 再分一层。** 不同 grant、同一 OAuth grant 的不同 client_id，
  以及不同工作区的 Actions 主体互不可见；拿别人的 `session_id` 读输出或停止命令，返回 `SESSION_NOT_FOUND`。
  同一 grant 的 API token 或 URL 被多人共用时仍代表同一主体；需要隔离就使用独立 grant。
  更改名称、项目范围或 write 不会新建一份身份，也不能绕过更新后的权限。

### 工具跑在子进程里，它挂了会怎样

服务分两个进程。`gld daemon run` 拿着端口、隧道、OAuth 和配置，工具和命令在它起的子进程 `gld daemon generation` 里跑（这个子进程叫执行代，见 [RFC-0008](rfc/0008-continuous-upgrades.md) §3.4）。平时看不出区别，`gld ps` 和 `gld daemon status` 报的 pid 都是前者。

宿主与执行代必须使用匹配的协议和状态格式。版本不匹配时，准备换代报错，项目仍由原执行代处理；
新执行代会在读取项目配置前拒绝不匹配的宿主握手，排队的工具不会执行。

子进程意外退出时，端口、地址、已发的 token 和连接器的授权都不动，服务自动起一个新的，下一次调用接着用。受影响的只有这些：

- **正在跑的那次调用**收到 JSON-RPC 错误，`error.data.reason` 是 `generation_lost`，`retryable` 是 `false`：调用可能已经产生了副作用，结果未知，gld 不替你重放。先用 `list_runs` 之类查清现状，再决定要不要重来。
- **新代还没起来时进来的调用**最多等 10 秒，等不到就收到 `generation_unavailable`，`retryable` 是 `true`：这种确定没执行，直接重试就行。
- **调用在子进程里出了别的错**（panic、回包太大），`reason` 是 `worker_failed`，`retryable` 同样是 `false`，工具可能已经跑完了，也先查再说。
- **换代期间项目名单正好变了**，工具结果是 `WORKSPACE_ROUTE_CHANGED`：没执行，再调一次。
- **它起的命令**不会跟着停，但也没人管了：`session_id` 查到的是 `unknown`，进程还在跑就要自己收。

反过来，守护进程本身被 `kill -9` 时，子进程会把命令停掉（记成 `interrupted`）再退出，不留孤儿。

### 改了什么要不要重启

| 操作 | 服务要不要重启 |
| --- | --- |
| `gld add` / `gld rm`、`gld set`（改项目） | **不用**，下一次调用就生效。服务每次请求都重新读项目表和项目配置 |
| `gld upgrade`（端口、认证、工具集、公网入口）、`gld secret set` / `regen` | 服务在跑就自动重启 |
| 重复敲 `gld start` / `gld share` | 跑着就什么都不做——不掉连接，Cloudflare 临时地址也不换 |
| 守护进程重启 | 服务自己回来（不看 `restore-on-launch` 开关）；`gld stop` 过的不回来 |

删除项目和确认执行的 Prune 会先按原登记目录清理实际所属执行代的资源，再删除配置与凭据；
这包括该目录的本地 CLI 命令，不再等下一次网络请求。清理失败时保留登记和凭据，
Prune 会记录失败项并继续处理其余项目；dry-run 不清理资源。
有派发时间但结局未知的委派记录会列为忙碌，`gld agent dismiss` 后才可清理。

**改了配置的项目不会被停命令。** 服务会按新配置重建它的上下文，但正在跑的命令和
它的 `session_id` 都还在——改一行 AI 说明就把跑着的 `npm run dev` 杀掉，那是以前的
毛病。要停命令用 `gld stop`（停整个服务经手的），或者让 AI 调 `kill_session`。

### 默认全部项目的边界

新授权模型默认使用 `AllProjects`：涵盖当前及之后登记到服务的项目，不是在创建 grant 时抄一份项目名单。
因此新建并登记项目后不需要重新给每个 AllProjects grant 添加项目；任意未登记路径不会自动变成项目。

内核每次发现和调用都按当前 Hub 成员判断，成员移除后立即不可见；空服务以后加入项目也适用。
某个新成员关闭了 confine-reads 时，该项目返回 `GRANT_NEEDS_CONFINED_READS`，其他合法项目仍可调用。

**全部项目只是项目范围，默认仍只读、没有服务能力。** write、用户级 Prompt、本机 MCP 和托管空间分别受权限检查，
AllProjects 也不会共享别人的命令会话或托管空间。实际工具还要与项目配置、工具档、读取边界和远端上限相交；
这些动态远端检查和租约接线仍有 C 阶段工作。

项目的文件、Task、History、Planning 是获准客户端共同使用的项目数据；“调用方会话隔离”不把它们变成私人副本。
write 可以带来以执行账号运行命令的能力，项目范围不是操作系统沙箱；相关边界见 [security.md](security.md)。

### 只开几个项目：gld grant

需要固定范围时使用 `Selected`，按稳定项目 ID 保存；删除后重新登记得到新 ID，旧 Selected 不会自动扩大。
它与 AllProjects 共用下面的统一授权和凭据生命周期；项目名称不作为权限归属标识。
从 Hub 移出后重新加入同一项目 ID，原 Selected 仍有效；项目改名也不改变范围。
创建用例与 Hub 运行时共用选择器：完整 ID、名称、不区分大小写的名称、至少四位 ID 前缀，
按这个顺序解析；重复点名同一 ID 只保存一次。路径、非 Hub 成员和歧义选择不会生成授权。
点名本地项目还要求 `confine-reads=true`；All 创建不展开成员表，成员是否可读在实际请求时逐项检查。

### 统一授权：gld grant

Grant 表示“允许谁访问哪些项目、做哪些操作”，凭据表示“客户端如何证明自己”。
GrantId 是授权主体的稳定 ID，轮换凭据不会改变它；撤销后用同名重新创建的是新主体。
`gld_token_v1` 中间段是凭据 ID，不是 GrantId；客户端要识别主体，应读取 `list_workspaces` 的 `caller.grant_id`。
模型统一为一套 grant 与三种 `CredentialKind`。专用 API token 已有创建和轮换命令，其他方式按各自入口继续完成接入：

| 接入方式 | 用途 | 当前阶段 |
| --- | --- | --- |
| OAuth | 支持浏览器授权的标准 MCP 客户端；同一 grant 的不同 client_id 独立隔离 | 授权页、access/refresh 签发和 `/mcp` 逐请求验证已接通，轮换和撤销立即生效；签发确认口令的 CLI 待 D；Actions 独立 OAuth 仍支持 |
| API token | 能设置 Authorization header 的客户端和程序；当前创建命令默认使用它 | `grant add / rotate` 已接通；HTTP Bearer 逐次验证当前授权，范围外项目、失效 token 和未约束读取的单项目拒绝 |
| URL | 只能填写 Server URI 的客户端，如图示 SuperAssistant；短期 capability URL | `/mcp/connect/<secret>` 已逐请求核对秘密、期限、grant 和 Origin，轮换和撤销立即生效；创建地址的 CLI 和默认 Origin 待 D |

**以下 token 命令要求源码构建的 CLI 与 daemon 都使用协议 21。**旧发布包和正在运行的旧 daemon
不因此获得新入口；安装与切换分别按[升级说明](install.md#升级)和 [D18 计划](../task_plan.md#d18统一客户端授权与动态项目范围)安排。

```bash
gld grant add client
gld grant add project-client api web --write --ttl 30d
gld grant ls
gld grant rotate client
gld grant rotate project-client --ttl 7d
gld grant rm client
```

`add NAME [PROJECT...] [--all] [--write] [--ttl <期限>]` 默认创建 token、动态 AllProjects、只读、
无服务能力，期限 30 天。点名项目时选择 Selected，要求 Hub 已运行并已登记这些项目；
`--all` 与点名项目互斥。`rotate` 接受名称或完整 Grant ID，省略 `--ttl` 时沿用先前有效时长并从轮换时重新计时。
创建与轮换只在持久保存成功后交付一次秘密，`ls` 只列元数据，`ls --reveal` 继续拒绝；秘密丢失用 `rotate` 取得新值。
`rm` 复用既有撤销和归属任务回收。此片只开放 token 创建与轮换，OAuth / URL、`service-access` 和隧道绑定命令仍待完成。
旧 IPC 创建、`grant browser`、服务总口令和 `--reveal` 不作为新凭据入口。
HTTP token 目前由宿主对每次请求重新核验，不缓存已认证身份；未知、撤销、轮换后的秘密返回 401，
并提供 Bearer 认证挑战。单项目入口会额外限制当前授权范围和 `confine-reads`，范围不符返回 403。
三类客户端的完整切换仍按 D/E 验收，不以 token 命令完成代替其他入口的验收。

OAuth 客户端这样接入（`/mcp` 上和 API token 并存）：

1. 客户端不带凭据请求 `/mcp`，收到 401，回包的 `WWW-Authenticate` 指向发现文档；它据此动态注册并打开授权页。
2. 在授权页的口令框里填 OAuth 用途 grant 的**确认口令**（`gld_oauth_v1.` 开头）。填哪条 grant 的口令，
   这个客户端就绑到哪条 grant；页面上没有别的选择步骤。服务口令、API token、URL 凭据和已轮换的旧口令都不被接受，
   页面只显示同一句「Invalid authorization credential」，不说明是哪一项不对。
3. 授权通过后客户端用 PKCE 换到 access（30 天）和 refresh（90 天）。两者都记着 GrantId、client_id 和
   签发时的凭据修订号。

动态注册先落为 pending：同时最多保留 10 个未完成授权的 client，超过时淘汰最旧的 pending；
pending 从注册时间算 24 小时，过期按不存在处理。授权码兑换校验 client、PKCE 和 grant/确认口令后，
才把 client 落盘为 authorized 并签发 token；这期间被淘汰或过期的 client 兑换会得到 invalid_client，
重新注册即可。已授权客户端最多 50 个且不回收，占满后注册继续 503；到达这个状态需要有效确认口令，
不是匿名刷注册能触发，剩余清理属 D 的撤销/清理命令。

401 里的发现链接、well-known 元数据、授权页和 token 端点的地址，每次请求都按当前配置重算：
手填公网地址、FRP、命名 Cloudflare 和全局入口都以配置为准，`gld gateway start` 换了入口地址或关掉入口后，
不用重启服务，发现链接就指向新地址（算不出来时按请求的 Host 生成，直连时是 127.0.0.1 加端口）。
注意顺序：`gateway set --public-url` 或 `frp update` 改完配置后要 `gateway start`（或重启隧道）新地址才对外可用，
中间这段发现链接已经指向新地址。地址要等隧道起来才知道的（Cloudflare 临时隧道、OpenAI 隧道）例外，用启动时或隧道写回的运行时地址。

每次 `/mcp` 请求和每次 refresh，宿主都重新核对签名、用途、受众、期限、client 是否仍已注册，
并对照当前授权：grant 必须有效，修订号必须和 token 里的一致。任何一项不符就是 401（refresh 是 `invalid_grant`），
不会把这串 Bearer 再当成 API token 或别的凭据去试。出错时会怎样：

- **轮换了 grant**：旧 access、旧 refresh 和旧确认口令同时作废。客户端用新口令重新走一次授权页即可，
  动态注册的 client_id 不用重建，CallerId 也不变。
- **撤销了 grant**：下一个请求就是 401，refresh 和重新授权都不行；需要新建 grant。
- **服务重启**：注册表和签名密钥都在磁盘上，已签发的 token 继续有效，不用重新授权。
- **同一修订号内 refresh 可以重复使用**，直到 90 天到期；怀疑 refresh 泄露时轮换或撤销 grant。
- 授权文件未初始化时（一台 grant 都没建过的机器），`/mcp` 和 URL 入口对所有来源返回 `503 / AUTH_NOT_READY`；建过又全部撤销后是 401。隧道密钥不对同样是 401，见下。

OpenAI 隧道转发进来的请求带请求头 `X-Gld-Tunnel-Key`。这把隧道密钥只证明"请求是这条隧道转来的"，本身不带任何权限。
隧道要先**绑定**到一个 token 用途的 grant，绑定记在同一份授权文件（`access/v1/grants.json` 的 `tunnel_bindings`）里：
隧道标识 `openai:<隧道 ID>`、GrantId、绑定时的凭据修订号和一个绑定 ID，不存任何秘密。每次请求宿主按这个顺序核对：

1. 入口必须是公网入口配成 OpenAI 隧道的 Hub，请求头里的密钥必须等于当前的 `openai_tunnel_key`（常量时间比较）。
   否则 `401 / AUTHENTICATION_FAILED`，不带 OAuth 发现信息。单工作区入口、没配 OpenAI 隧道的服务一律是这个回包。
2. 这条隧道必须有绑定，所绑 grant 有效、凭据没到期，且 grant 当前的修订号等于绑定时记下的那个。
   否则 `403 / TUNNEL_NOT_BOUND`；四种原因对外不区分，具体是哪一种只写进 `mcp-requests.log` 的 `reason=`。
3. 通过后调用方是这条隧道自己的身份（`McpSubject::Tunnel`，带绑定 ID），和直接拿同一个 grant 的 token 来调用是两个 CallerId。

隧道能做什么完全由所绑 grant 决定：项目范围、读写、委派和服务能力都取 grant 当前的值，下一次请求就生效。
RFC-0015 说的"与隧道来源能力取交集"在这里的意思是：隧道来源只是入口上限，不带来任何 grant 之外的东西。
它只能进 Hub 入口，不会成为本机操作员，绑定记录里也没有额外的权限开关。隧道头和 `Authorization` 同时出现是 400。出错时会怎样：

- **轮换了 grant**：绑定停在旧修订号，不会自动跟到新凭据，隧道请求变成 403，直到重新绑定。重新绑定同一个 grant 时绑定 ID 和 CallerId 不变。
- **撤销了 grant**：隧道请求是 403。绑定记录留在文件里（文件照常加载），要改绑到别的 grant 才能恢复；改绑会换一个新的绑定 ID。
- **换了隧道 ID、隧道密钥或隧道类型**：服务按新配置重建监听器，旧密钥立刻是 401；绑定是按隧道 ID 记的，
  换了 ID 要给新 ID 重新绑定，不会自动迁移。
- 一条隧道只有一个绑定；一个 grant 可以被多条隧道绑定。

**当前还没有绑定的命令**，只有内核接口；命令会随统一的 grant 命令一起提供。在那之前新配的 OpenAI 隧道起不来，
`gld share` / `gld start` 会报"隧道还没有绑定到 grant"，本地服务和其它入口不受影响。

Actions 的 OAuth token 和 MCP 的互不通用，即使签名密钥相同。

只能填一个地址的客户端用 URL 入口：把创建 URL 用途 grant 时得到的秘密（`gld_url_v1.` 开头）接在
`/mcp/connect/` 后面，整串地址填进客户端，用 POST 发 MCP 请求。每次请求宿主按这个顺序核对：

1. 地址里的秘密必须是 URL 用途、在有效期内、所属 grant 有效，否则 `401 / AUTHENTICATION_FAILED`。
   回包不带 OAuth 发现信息，也不说明是哪一项不对。
2. 请求带了 `Origin` 头时，它必须和创建时列出的某一项**逐字符相同**，否则 `403 / ORIGIN_NOT_ALLOWED`。
   不做大小写、端口或尾斜杠的换算；`Origin: null` 永远不通过；名单为空时只有不带 Origin 的请求能通过。
   这一步只在秘密通过后才做，所以秘密不对时无论 Origin 是什么都是 401。
3. 请求没带 `Origin`（命令行等非浏览器客户端）时只凭秘密通过。Origin 是附加限制，不是凭据。
4. 之后和 API token 一样受项目范围、写权限约束；单项目入口范围不符或未约束读取返回 403。

出错时会怎样：

- **同时带了别的凭据**（`Authorization` 头或隧道头）：`400 / CONFLICTING_CREDENTIAL_SOURCES`，不挑一个来用。
  把秘密放进查询串或当作 Bearer 发到 `/mcp` 也不被接受。
- **Origin 头重复或为空**：`400 / INVALID_ORIGIN`。
- **浏览器跨源访问**：只有通过上面核对的请求，响应才带 `Access-Control-Allow-Origin: <它自己的 Origin>`
  和 `Access-Control-Expose-Headers: mcp-session-id, mcp-protocol-version`，从不返回 `*`，也不允许带 cookie。
  预检（OPTIONS）同样核对地址里的秘密和 Origin，通过才返回允许的方法和请求头
  （`content-type`、`accept`、`mcp-session-id`、`mcp-protocol-version`、`last-event-id`）；
  不通过时是一个不带任何 CORS 头的 204，浏览器会拦下后面的请求。预检不执行工具。
- **GET / DELETE**：秘密有效时是 `405`（`Allow: POST, OPTIONS`），这个入口不开 SSE 流。
- **到期、轮换或撤销**：下一个请求就是 401。轮换后的新地址沿用原来的 Origin 名单和 CallerId。
- 所有响应都带 `Cache-Control: no-store`、`Referrer-Policy: no-referrer` 和 `Vary: Origin`。
  被拒的请求在 `mcp-requests.log` 里记一行状态码、Origin 和来源线索，不记地址。

URL 用途的 grant 目前只能由内核用例创建，创建地址的命令和商店版 SuperAssistant 的默认 Origin
要等 D；在那之前没有给真实客户端用的创建办法。

三种创建凭据共用严格期限解析：`s`、`m`、`h`、`d` 表示秒、分、时、天，数值必须是正整数。
token 默认 30 天，显式 `none` 表示不限期；URL 默认 8 小时、最多 24 小时；OAuth 确认口令拒绝 TTL 参数。
创建和轮换仅在保存成功后返回新秘密，存储只留摘要。秘密丢失后用轮换取得新值，列表无法找回。
轮换保留 GrantId、公开凭据 ID 和 CallerId，在同一写锁内递增修订号；不指定期限时沿用原有效时长并重新计时。
并发轮换逐个提交，只有最后一次提交的秘密有效；保存失败仍使用原凭据，撤销后的授权不能轮换或复活。

已落地的权限约束：

- `Grant` 必须显式保存 id、name、scope、permissions、status；缺字段不会获得默认权限。
  创建用例默认 token、AllProjects、write=false、服务能力为空；零成员也可创建，只有显式点名才保存 Selected。
  `--all` 与点名项目互斥；Selected 必须有明确的项目 ID，存储中的空名单不能代表全部项目。
- 服务能力只有 `user_prompts`、`machine_mcp`、`managed_workspaces`，只允许 AllProjects grant 显式携带。
  查看机器 MCP 工具需要对应能力，实际调用还需要 write；管理托管空间也需要对应能力与 write，并继续检查空间归属。
- URL 凭据不能有服务能力，也不能委派 Agent；Token / OAuth 委派仍要求 write 和项目既有审批规则。
  URL 有效期必须明确且不超过 24 小时，不能因无限期 token 的规则变成无限期 URL。
- CallerId 使用稳定 Grant ID 与凭据主体，OAuth 另外区分 client_id；名称、范围、write、服务能力和凭据修订不进入身份键。
  Actions 使用自己的工作区和主体，不因没有 MCP grant 变成本机操作员。
- 所有网络 MCP 都必须走验证后的 McpClient；可信本机应用 / IPC 才能构造 LocalOperator。
  网络字段缺失、旧结构和不匹配身份不会回落到本机权限。
- CCNM 使用[远端项目的写会话](#成员还可以在别的机器上)。取得句柄不代替项目授权；远端项目工具也不授予 Hub 本机的 MCP 或 Agent 委派权限。

新授权独立保存到 `<数据目录>/access/v1/grants.json`，单写端先保存再发布共享快照；
列表只返回授权和凭据元数据，不含秘密或摘要。撤销先提交 revoked，再按 GrantId 清理命令、Agent 和 CCNM 写会话；首次清理后等 35 秒，再按原 ID 复查。
`gld grant rm` 也按 GrantId 删除它的会话记忆；清理失败会记日志，已撤销的授权不会恢复。
执行代收到撤销后，该 grant 下所有客户端的写句柄立即失效；正在握手的会话不会发出句柄。已经发往远端的单次调用可以收尾，连接关闭时远端会停掉依附它的后台命令。
其他 grant 的原句柄和后台命令不受影响。同名重建使用新的 ID，旧 ID 不复活。

对于已协商会话回收能力的在线原生节点，Hub 先询问自己名下仍有进程的 GrantId；只有命中才发送该 ID 的签名撤销请求。节点按配对的 HubId 和 GrantId 精确停止会话。不在线、未协商或没有回包的节点不能算作确认停止。忙碌节点的回收排在连接上已有的请求之后，不打断其他 grant 的调用。超过本次等待期限仍在后台处理；`stoppedCommands` 只累加已确认的停止数，不把排队或连接条数当命令数。这条管理路径不提供启动命令的权限。

这类节点重连时，Hub 在允许项目调用之前再查一次会话清单。已撤销的 grant 要先回收，并从复查清单中消失；仅轮换或凭据到期，不会因此杀掉已接受的命令。清单仍有已撤销或无法识别的 ID、控制请求失败，节点就保持离线。未协商会话控制的旧节点仍只走原文件协议。

稳定身份不等于固定权限：token 的 core 验证入口每次取得已提交的当前权限。
权限收紧后，下一次调用的项目列表、上下文和实际操作同步受限；改名、轮换和重开存储仍使用原 CallerId。
旧 caller 的运行和 Agent 记录保留原归属，不映射给新授权；同名新 GrantId 也不能继承前一份记录。
三种凭据的 HTTP 入口见[客户端接入](connect-clients.md)；原生节点的授权转发与 CCNM 写会话是两条不同的路径。

旧 `profiles.json` 里的 grants 仅原样保留内容，缺省不会新建字段；不读取它进行认证，也不自动导入。
新授权文件缺失而旧授权非空时，管理读取、轮换和撤销明确返回 `AUTH_REBUILD_REQUIRED`，要求新建 grant 并让客户端重新授权。
首次显式创建仍可提交；成功后按新存储读取，旧授权原件保留。已有合法空新文件按空授权处理，
不会因为旧数据仍在就重新导入或持续提示。新存储拒绝旧结构和坏数据，失败不会覆盖原件或回退成空授权。
后续完整切换需要重新授权；
旧服务令牌和旧 grant 不继续享有全权。

存储与执行代边界见 [架构](architecture.md#授权存储与撤销)，
后续 B/C/D 的切换条件见 [RFC-0015](rfc/0015-unified-client-access.md)。
[RFC-0007](rfc/0007-scoped-grants.md) 只解释历史实现，不定义新的授权契约。

### 目前没有的

- **GPT Actions 版。** 服务只有 MCP；自定义 GPT 用的 Actions 还是一个项目一个，见下面。

---

## 本机和项目里的 Skill

**先看 AI 拿到了哪些：**

```bash
gld context -w api
```

Skill 那一段每行是 `[来源/作用域] 名字  路径`。`✓` 进了给 AI 的目录；`·` 扫到了、目录里放不下（compact 有字数上限，见[上面](#compact-还会砍掉注入给-ai-的说明skill-目录只给一段)），AI 调 `list_skills` 照样拿得到；`◦` 只在用户点名时用；`✗` 没收进来，原因写在后面。

AI 那边：连上时拿到的说明里、`workspace_context` 的结果里都带一段目录，`list_skills query="debug test"` 按词查，`get_skill name=<名字>` 读正文，`get_skill` 加 `file` 读 skill 目录里的脚本、参考文件。**gld 不替 AI 跑 skill 里的脚本**，只给它读。

### 从哪些目录找

默认（`--skill-sources` 没设，或设成 `auto`）下表全扫，每个目录往下看 4 层；另外项目里任何位置的 `SKILL.md` 也算（往下 8 层，跳过 `.git`、`node_modules`、`target`、`dist`、`vendor`、`.venv` 这类目录）。

| 来源 | 主目录里 | 项目里 |
| --- | --- | --- |
| codex | `~/.agents/skills`、`~/.codex/skills` | `.agents/skills`、`.codex/skills` |
| claude | `~/.claude/skills`、`~/.agents/skills`，加上开着的 [Claude Code 插件](#claude-code-插件带的-skill)里的 | `.claude/skills`、`.agents/skills` |
| cursor | `~/.cursor/skills`、`~/.agents/skills` | `.cursor/skills`、`.agents/skills` |
| copilot | `~/.github/skills`、`~/.claude/skills`、`~/.agents/skills` | 同左的相对目录 |
| opencode | `~/.opencode/skills`、`~/.config/opencode/skills`、`~/.claude/skills`、`~/.agents/skills` | `.opencode/skills`、`.claude/skills`、`.agents/skills` |
| zcode | `~/.zcode/skills` | `.zcode/skills` |
| reasonix | `~/.reasonix/skills`、`~/.agents/skills`、`~/.agent/skills`、`~/.claude/skills` | 同左的相对目录 |

- **只要某几家**：`gld cfg runtime --skill-sources claude,codex`。这时只扫列出来的几行，项目里别处的 `SKILL.md` 不再扫；主目录里 skill 的附件反而能读了（明确配置的来源才给，见[读附件](#skill-里的脚本和参考文件)）。
- **再加几个目录**：`gld cfg runtime --custom-skill-paths ~/team-skills`（逗号分隔，传 `""` 清空）。默认的自动发现下直接生效；设了 `--skill-sources` 的话要把 `custom` 也列进去。
- **一个都不要**：`gld cfg runtime --skill-sources disabled`。

**同一个 skill 出现好几次是正常的。**`~/.agents/skills` 同时算好几家，同一个文件只算一次；不同文件内容一字不差的（skills CLI 装进 `~/.codex/skills` 和 `~/.claude/skills` 的同一份），只留先扫到的那份（按上表从上往下，插件的排在所有目录后面），其余打 `✗` 写 "same content as"——不是坏了。

### 主目录里链到别处的 skill

**也算**（`~/.claude/skills/x -> ~/code/skills/x`，自己写的 skill 常这么放，skills CLI 也把每个都从 `~/.agents/skills` 链进来）：2026-09-22 之前 gld 扫描不跟链接，这种 skill 整个看不见，原生客户端却看得见。项目里的链接照旧不跟：仓库里一个指到外面的链接，不该让 gld 替它读项目外的文件。

### Claude Code 插件带的 skill

**也算，但只算开着的。**想看哪些插件开着：`claude plugin list`，`enabled: true` 的那些里带的 skill gld 都认。规则和 Claude Code 自己一样：

- 开没开看 `enabledPlugins` 里是不是 `true`：先看 `~/.claude/settings.json`，项目里的 `.claude/settings.json`、`.claude/settings.local.json` 能把它盖掉（后者优先）。所以在项目里关掉的插件，这个项目里 gld 也不给。
- 装在哪看 `~/.claude/plugins/installed_plugins.json`。只给某个项目装的（scope 是 project / local），只在那个项目里算。
- 读插件里的 `skills/<名字>/SKILL.md`，加上插件 `plugin.json` 和市场条目里 `skills` 点名的目录。插件依赖（`node_modules` 里）自带的 SKILL.md 不算。
- 名字照 Claude Code 的叫法带插件名：`exa:search`、`frontend-design:frontend-design`。`gld context` 里记成 `claude/global`，路径在 `~/.claude/plugins/cache/…` 下；`--hidden-skills` 要写这个全名。
- 和主目录 skills 目录里内容一字不差的，只留主目录那份，插件那份打 `✗`。附件照主目录 skill 的规矩。

不算的：关掉的、装了但从没开过的（`claude plugin list` 里 `enabled: false`）、`~/.claude/plugins/marketplaces/` 里的（那是市场上所有**能装**的插件，不是你装了的）。还没读的：企业 managed 策略里的开关（策略强关的插件，你自己设置里开着的话 gld 照样给）、插件的 `commands/`（老式斜杠命令，不是 SKILL.md）、从 claude.ai 同步来的插件。

**Claude 桌面版里看得到、gld 不给的**，多半是桌面版在 `~/.claude/settings.json` 以外开的：这台开发机上 `chrome-devtools-mcp`、`sourcegraph` 在 `settings.json` 里是 `false`，桌面版会话照样列出它们的 skill；gld 照 `settings.json` 算关（2026-10-22 核对，审查 §38）。想让 gld 也给，在 `settings.json` 里把它设成 `true`。

> 2026-10-21 之前 gld 一个插件 skill 都不认。这台开发机 `~/.claude/plugins/` 下有 71 个 SKILL.md，可绝大多数在 `marketplaces/`（没装）、关掉的插件、插件依赖里；Claude Code 真正加载的只有开着的 exa、frontend-design 带的 3 个，gld 看不见（审查 §37）。

### 写坏了的、只给用户点名用的

写坏了的 SKILL.md（引号没闭合、没写描述、描述超过 1024 字符）不进目录，但也不会悄悄消失：`gld context` 打 `✗` 并写出原因，AI 调 `list_skills` 也在 `skipped` 里看得到。

frontmatter 写了 `disable-model-invocation: true`（`yes`、`on`、`1` 也算）的 skill，**不进目录，AI 不会自己用它**；你在对话里点它的名字（"用 deploy 那个 skill"），AI 才去 `get_skill` 加载，正文前面还带一句"用户点名才照做"。`gld context` 里打 `◦`。

为什么不像原生 Claude Code 那样整个藏起来：原生是靠你敲 `/deploy` 启动的，gld 没有斜杠命令（ChatGPT、Codex 也没有），藏起来就谁都用不了了。`user-invocable` 管的正是那个斜杠菜单，gld 里没有这个菜单，所以它不起作用。

### Skill 里的脚本和参考文件

AI 用 `get_skill` 加 `file` 读，只限这个 skill 自己的目录。项目里的直接能读；主目录里的（含插件带的）默认只给正文、不给文件，AI 会拿到 `filesUnavailable` 和原因。要给：`gld cfg runtime --skill-sources claude`（换成它实际的来源）明确配置，或者 `gld set <项目> confine-reads=false`。边界见[安全](security.md)那一节。

### 藏掉某个装好的 skill

`gld cfg runtime --hidden-skills pdf,pptx`（按 `gld context` 里显示的名字，不分大小写；传 `""` 清空）。藏掉的和没装一样：目录里没有、`list_skills` 不列、`get_skill` 拿不到，`skipped` 里也不提。只管主目录和自定义路径里的，项目自己的 skill 由项目决定。

## 本机和项目里的 Prompt

`~/.agents/skills` 已由前述 `list_skills` / `get_skill` 支持；
`~/.agents/prompts` 里的 Markdown Prompt 模板使用新的只读工具 `prompt_manage`。
Prompt 不是 `SKILL.md`，不会自动注入会话、执行命令或替换 `$ARGUMENTS`。

| MCP 调用 | 结果 |
| --- | --- |
| `prompt_manage action=list` | 返回可读取的 Prompt 名称、来源、描述和 ID，不返回正文 |
| `prompt_manage action=list query=debug` | 按名称或描述筛选，不搜索模板正文 |
| `prompt_manage action=read name=debug` | 读取唯一匹配的 Prompt 原始 Markdown |
| `prompt_manage action=read id=<列表中的 ID>` | 同名时指定一份；也可带 `scope=workspace` |

仅扫描两处第一层 `*.md`：当前项目 `.agents/prompts` 和用户级
`~/.agents/prompts`。全局模板只给本机操作员，或显式有 `user_prompts` 服务能力的 grant；
默认 grant、URL 与 Actions 只能读取其获准工作区内的 Prompt。MCP 新网络接入仍受 D18-A 的阻断约束。
请求不允许的 `scope=global` 返回 `PROMPT_SCOPE_FORBIDDEN`；重名要求用 ID 或 scope 指明。
文件修改后再次列举/读取即可拿到新版内容和 `contentSha256`。

隐藏文件、符号链接、目录、空文件、非法 UTF-8 或超过 128 KiB 的模板不给正文，
其他不合法的 `*.md` 在 `skipped` 说明原因。工具不允许任意路径，也不扫描
Codex 旧版 `~/.codex/prompts`、注册斜杠菜单或展开模板变量。
详见 [RFC-0012](rfc/0012-agent-prompts.md)。

新工具在 compact/core/advanced/read-only 档都可用；**升级运行服务后**客户端可能需要
Refresh 工具表，不需要删除连接器或重新授权。源码测试通过不表示旧服务已拥有这个工具。

---

## 本机装好的 MCP server

在 Claude Code、Codex 里装好的 MCP server（context7、deepwiki、exa……），gld 可以经服务
转给连上来的 AI——ChatGPT 这类只能连一个公网地址的客户端，这是它用上它们的唯一办法。
本机的 Claude Code、Codex 自己就连得上，用不着这个。

```bash
gld mcp ls                        # 装了哪些、开了哪些
gld mcp test context7             # 在守护进程里起一次：起不起得来、有哪些工具
gld mcp on context7 deepwiki      # 开（名字区分大小写，照 ls 里的抄）
gld mcp off context7              # 关；--all 全关
```

**装了哪些**直接读 `~/.claude.json` 的 `mcpServers` 和 `~/.codex/config.toml` 的
`[mcp_servers.*]`，不用在 gld 里再配一遍。两边同名时用 `~/.claude.json` 那份。
项目级的（项目里的 `.mcp.json`）不算。

**默认一个都不开**，要你点名。原因是服务可能挂在公网上，而 Filesystem、
desktop-commander 这类能读写整个主目录；gld 也分不出谁"只走网络"——context7 在很多
机器上就是 `npx` 起的本机进程，配置里和 Filesystem 长得一样。

**AI 那边看到三个工具**，开了至少一个才出现，都不带 `workspace`：

```text
list_mcp_tools                              开着的 server 和状态
list_mcp_tools  server=context7             它的工具、参数表、它自己给 AI 的说明
call_mcp_tool   server=context7  tool=query-docs  arguments={...}
read_mcp_result ref=r1a2…  offset=65520     读一个大结果的后面部分
```

不把每个 server 的工具直接列进工具表，是因为那样每次列工具都得把它们全起起来，工具表
也会胀（playwright 一家就 25 个工具、21 KB），ChatGPT 每开一个新的还得重建连接。

**大段文字可续读，结构化结果不丢，但有明确上限。** 一次最多交 64 KiB 文字，多的有界保留
10 分钟，单条最多 16 MiB、总计 64 MiB；超限和续读位置会说明。历史实测 deepwiki 的
407 KB 文字分三次读全。上游回的 `structuredContent` 只在确定是正文的副本时省掉（某段文字
解析出来就是它，或者是 FastMCP 的 `{"result": 正文}` 包装——deepwiki 就是这种）；不是副本的
转成一段 JSON 文字跟在后面，长了一样分段续读。单张图片超过 5 MiB 换成说明。
结果过期（`MCP_RESULT_GONE`）不能证明上游操作没执行；有副作用的调用应先核对实际状态，
不能自动重发。

**什么时候生效。** 开关不用重启服务，下一次调用就按新名单来；但 ChatGPT 只在连上时读
一次工具表，**开第一个的时候要在它的连接器设置里刷新一下**，才看得见这三个工具。

**server 怎么起、活多久。** 用到才起，按"server + 哪个客户端"各起一份（有状态的
playwright 不会两个客户端共用一个浏览器），闲 5 分钟收掉，`gld stop` 全收，连它下面起的
进程一起。起的时候 `PATH` 是 `gld cfg runtime --executable-paths` 加上守护进程自己的，
工作目录是主目录（`~/.codex/config.toml` 里写了 `cwd` 的用它，相对路径按主目录算）。能读文件的 server 常把工作目录
当允许范围，浏览器就是这样，见[用浏览器验页面](#用浏览器验页面单独配一个隔离的-playwright-mcp)。

**哪些用不了**：要 OAuth 登录的远端 server（令牌在 Claude Code 自己那里，gld 拿不到）、
老的 HTTP+SSE 传输（`type: "sse"`）、配置里用了守护进程环境里没有的变量的——`gld mcp ls`
会逐个写出原因。起不来怎么查见 [troubleshooting.md](troubleshooting.md#本机-mcp-server)。

服务的工具集是 `read-only` 时一个都不转：转过去的工具能做什么由 server 决定，只读管不住。
设计取舍和实测数字见 [RFC-0006](rfc/0006-machine-mcp.md)。

---

## 父目录当一个项目

能，但它就只是**一个项目**：把 `~/code` 加进来，AI 在里面看到的是整棵树，写
`proj-a/src/main.rs` 这样的路径去读写子项目。好处是一条 `gld add` 就够。代价：

**1. 没有边界。** 子项目之间互相读得到、写得到，真正的边界只有父目录。

**2. 说明文件只读父目录那一份。** `AGENTS.md` / `CLAUDE.md` 只在父目录里找，
不往子目录递归，proj-a 自己的 `CLAUDE.md` 不会注入。

**3. Planning 和 History 全混在一起。** `.gld/planning/state.json` 和
`docs/history-session/` 都落在父目录根上，十个项目的 Goal 和会话档案堆成一堆。

**4. [Durable Task](#durable-task-的工作区基线) 的指纹是整棵树扫。**
子项目一多，每次写操作前都要重扫一遍父目录，明显变慢。

以前单项目服务的年代还有一个 `set_default_cwd` 工具可以"切到子项目"，服务里不暴露它：
它改的是所有对话共享的状态，两个对话同时开着就会互相把对方切走。

**建议：每个项目单独 `gld add`。** 客户端里仍然只有一条连接（服务只有一个），
上面四条一条都不沾。父目录那条路只留给"一堆自己的小脚本，不在乎上面四条"。

---

## GPT Actions 是另一条线路

MCP 服务之外，gld 还能给**某个项目**起一个 OpenAPI 网关，给只能导入 OpenAPI 文档的
自定义 GPT（GPT Actions）用。它和 MCP 服务是两回事：

| | MCP 服务 | GPT Actions |
| --- | --- | --- |
| 协议 | MCP Streamable HTTP（JSON-RPC） | OpenAPI 3.1 + REST |
| 给谁用 | ChatGPT 连接器、Claude Code、Cursor、Codex | 自定义 GPT |
| 几个 | **一个**，项目都挂在它下面 | **一个项目一个**（GPT 导入的是一个项目的文档） |
| 默认端口 | 28764 | 8787 起，每个项目一个 |
| 认证 | 统一 grant 下的 OAuth / Token / URL；token 已有创建与轮换 CLI，其他方式的签发命令按 D18 推进 | api_key 默认，独立 OAuth 仍支持 |
| 怎么起 | `gld start` | 在项目目录里 `gld start -s actions` |

Actions 的身份明确包含所配置的 workspace_id 和认证主体。同一 OAuth client_id 或 API key 主体跨工作区时不会混用命令会话，
同一工作区调整只读/写权限则不改变身份。它只能访问自己的工作区，不继承 MCP 的服务能力，也不能委派 Agent。
Actions 的独立 OAuth 不依赖 MCP grant 的签发流程；其 OAuth 发现地址（well-known、授权页和 token 端点）
以及 `/openapi.json` 里的 `servers` 与 OAuth 端点同样在每次请求时按当前配置重算（未配公网地址时 OpenAPI 回落本机回环地址），
换入口地址或停用全局入口后不用重启 Actions 监听器，之前签发的 access token 也继续有效。

**绝大多数人只用 MCP。** Actions 是给"只能导入 OpenAPI 文档"的自定义 GPT 准备的
退路，不需要就一直让它停着——它不启动不占任何资源，`gld ls <项目>` 里也不显示它。

Actions 的字段都带 `actions.` 前缀：

```bash
gld set api actions.port=9000      # 改这个项目的 Actions 端口
gld fields --all                   # 看全部字段（默认只列项目通用的那些）
```

Actions 的凭据属于项目：`gld secret ls actions_api_key --reveal -w api`。多个项目的
Actions 想共用一把 Key，可以勾 `actions.shared-secrets=true`，它们读的是同一个
"共享密钥池"（`gld secret shared …`，不进帮助）——代价是一把 Key 泄露，勾了的项目一起沦陷。

---

## 拿公网地址的方式

ChatGPT 跑在 OpenAI 的服务器上，只能连公网 HTTPS，`127.0.0.1` 填进去连不上。
公网入口属于**服务**，一条命令配好：

| `--tunnel` | 地址长什么样 | 谁在转发 | 什么时候选 |
| --- | --- | --- | --- |
| `cf` | `https://xxx.trycloudflare.com/mcp`，**服务每次重启都变** | 本机跑的 cloudflared 子进程 | 零配置，先试试 |
| `cf:<域名>` | `https://<域名>/mcp`，固定 | 本机跑的 cloudflared（Named Tunnel，要 token） | 有 Cloudflare 账号和域名 |
| `frp:<配置名>` | `https://<子域名>.<frps 域名>/mcp`，固定（子域名默认 gld） | 本机跑的 frpc | 自己有一台跑 frps 的公网机器 |
| `https://…` | 你自己定 | 你自己的 Caddy / Nginx | 已经有公网机器和反代，不需要 gld 打洞 |
| `openai:<隧道 ID>` | 没有地址，ChatGPT 按隧道 ID 连 | 本机跑的 tunnel-client，只往外连 OpenAI | 只接 ChatGPT、不想要域名和公网端口（[怎么配](connect-clients.md#办法五openai-隧道不要域名不开端口只给-chatgpt)） |

要装 `cloudflared`、`frpc` 或 `tunnel-client` 的那几种，gld 不代管，PATH 里有就自动认。

```bash
gld share                              # 沿用已配好的入口；一个都没配过就是 cf
gld share --tunnel cf:mcp.example.com  # Cloudflare 固定域名
gld share --tunnel frp:公司            # FRP 固定域名
gld share --tunnel https://x.com/mcp   # 已有的公网地址
gld share --off                        # 关掉
```

同样的 `--tunnel` 写法在 `gld start`（启动时一起配）和 `gld upgrade`（事后换）上通用。
隧道起不来时服务照样在本地跑（本机客户端不受影响），`gld ls` 会写出原因，
`gld share` 会以非零退出码报错。

**cloudflare quick 和 named 的区别：** quick 零配置但**服务每次重启地址都会变**，
ChatGPT 的连接器改不了地址，只能删了重建（哪些操作会重启见 [connect-clients.md](connect-clients.md)），适合试用；named 要你在 Cloudflare 建一条隧道拿到 token，
地址固定，用 `gld share --tunnel cf:<你的域名>` 一次把域名定下来——token
没配过会当场问，脚本里放环境变量 `TUNNEL_TOKEN` 或用 `--token <token>` 给（[两种给法的区别](connect-clients.md#办法二cloudflare-固定域名)）。

以前还有一个"全局入口"（多个单项目服务共用一个域名，服务经它挂在 `/hub/mcp`），
老配置照旧能用，不再出现在帮助里，见
[connect-clients.md](connect-clients.md#老配置经全局入口挂公网)。

**开公网入口前请读 [security.md](security.md)。** 那不是客套话——它等于把
"以你的身份在你电脑上跑命令"这件事对外开放了，而且是**全部项目**。

---

## 工具集（tool-profile）

决定 **AI 能看到哪些工具**。这是服务端强制的：不在集合里的工具，客户端硬发
`tools/call` 也只会得到 `Unknown tool`，不靠客户端自觉。

```bash
gld set api tool-profile=read-only
gld tool list -w api                # 看这个项目实际暴露了什么
```

服务自己也有一个工具集（`gld upgrade --tool-profile …`，默认 compact），和项目的取**交集**：
服务写 advanced 也放不开一个 read-only 的项目。

| 取值 | 工具数 | 说明 |
| --- | --- | --- |
| `compact` | 30 | **默认值**。把同类操作聚合成一个带 `action` 参数的稳定 API（`history_manage` / `planning_manage` / `task_manage`），描述也更短——工具列表本身要占 token，条目少意味着每次对话省一截 |
| `core` | 42 | compact 的聚合工具 + 拆开的旧工具名并存。客户端认旧工具名时用它 |
| `advanced` | 56 | 全部工具都暴露 |
| `read-only` | 23 | 去掉 `exec_command` / `apply_patch` / `write_stdin` / `kill_session`，只剩读和 Git 查询 |

以前还有个 `compat-readonly-all`，已经退役，见[下面](#compat-readonly-all-已退役)。

上面的数字是本地工具内核的 profile 口径，会随版本变；以命令输出为准。
它不是客户端实际拿到的表：服务还会加上 `list_workspaces` 等服务级工具、远端和中继工具，
去掉 `get/set_default_cwd`，每个工具多一个 `workspace` 参数；客户端还可能缓存旧表。
客户端实际拿到的那张用 `gld tool list --served` 看，核对办法见
[troubleshooting.md 核对客户端拿到的工具表](troubleshooting.md#核对客户端拿到的工具表)。

### compact 还会砍掉注入给 AI 的说明，Skill 目录只给一段

省 token 不只体现在工具条数上。`compact` 下：

- **说明文件只注入项目里的 `AGENTS.md`（或 `AGENTS.override.md`）一份，加上你点名的文件**（经 `workspace_context` 给 AI）；
  自动扫到的 `.cursorrules`、`CLAUDE.md`、各工具的全局说明都不进去；
- **Skill 目录有字符上限**（约 1200 字符）。项目自己的 skill 带描述（每条截到 120 字符）；
  主目录里装给所有项目用的**只列名字**，几十个都装得下，放不下的在末尾写明"还有几个"。
  描述用 `list_skills query="debug test"` 按词查（名字或描述里有就算，对上的词多的排前面），
  `get_skill name=<名字>` 加载正文。不带 `query` 的 `list_skills` 列全部。

> Skill 这一条 2026-09-19 改过。以前 compact 下 Skill **整个不可用**：目录一条
> 不给，两个工具也不暴露。结果是项目把用法写进了 `.claude/skills/`，默认档下的
> AI 却完全不知道有这回事。现在的折中是"给一段带上限的目录"——模型至少知道
> 这里有东西，剩下的自己去问。
>
> 目录里**项目自己的 skill 排在前面**，主目录里那批装给所有项目用的排后面：
> 上限挤掉谁，得是通用的那些。
>
> 2026-10-18 又改了一次：以前主目录的也带描述，1200 字符只装得下按扫描顺序排的前 5 个。本机装了 94 个，
> gld 这个 Rust 项目拿到的 5 个全是前端、设计类，剩下的模型不会自己想起来（审查 §28）。

**想让 ChatGPT 也守你给 Codex / Claude 写的那份规则**，把它点名：

```bash
gld settings runtime --custom-instruction-paths ~/.codex/AGENTS.md
```

多份用逗号隔开，可以写 `~/`；传 `""` 清空。点名的文件在任何工具集下都整份注入，所以别点太长的。
改完不用重启，下一次 `workspace_context` 就带上，在跑的命令不受影响；`gld context` 里它打 `✓`。
不点名就拿不到：连 gld 开发 gld 的 ChatGPT 就是这样，一条用户规则都没收到，提交和写文档全按它自己的习惯来（审查 §26）。
点名只在 `--instruction-sources` 留空（默认，自动发现）或里面写了 `custom` 时生效。

`gld context` 会把这件事标出来——打 `✓` 的才真的进去，打 `·` 的只是扫到了：

```text
说明文件（扫到 3，实际注入 1）
  ✓ [codex/workspace] AGENTS.md  11 字
  · [claude/global] ~/.claude/CLAUDE.md  888 字
  · [cursor/workspace] .cursorrules  11 字
Skill（扫到 14，目录里列了 9）
  ✓ [claude/workspace] release  .claude/skills/release/SKILL.md
  · [claude/global] brainstorm  ~/.claude/skills/brainstorm/SKILL.md
```

Skill 那几行里另外两种标记（`◦` 用户点名才用、`✗` 没收进来），以及 gld 从哪些目录找 skill，见[本机和项目里的 Skill](#本机和项目里的-skill)。

要让它们全部进去：`gld set <项目> tool-profile=advanced`。
代价是工具从 30 个涨到 56 个，加上多出来的说明和完整 Skill 目录，
每次对话的固定开销明显变大。

### `compat-readonly-all` 已退役

它暴露的工具和 `advanced` 一样多（能写能执行），却把每个都标成 `readOnlyHint: true`、
`destructiveHint: false`。ChatGPT 这类客户端拿这两个标注决定要不要让你确认，于是
改文件、跑命令都不再问你——等于替你把那道真人确认关了，服务端一个能力都没减。

现在：

- `gld set … tool-profile=compat-readonly-all`、`gld upgrade --tool-profile compat-readonly-all`
  直接报错，说明换成什么。
- 配置里已经写着它的，升级后按 `advanced` 读：工具一个不少，标注照实给。**客户端会开始
  在改文件、跑命令前问你**，这是有意的。下次保存配置时写成 `advanced`。
- 想让 AI 只看不动，用 `read-only`。

---

## 权限模式（permission-mode）

`trusted`（默认）和 `dangerous` 两个值。

**先说结论：这两个值现在行为完全一样，你不需要动它。** 字段留着是为了老配置照样能读。

- 写入边界一样——都只能写工作区内，绝对路径和 `..` 一律拒（`ABSOLUTE_PATH_DENIED`）；
- 危险命令（`rm -rf` 那类）和[装东西的命令](#装东西的命令要你点头)一样要 `confirm=true`，`dangerous` 不会替你跳过；
- 命令白名单一样生效；
- 读取限制（`confine-reads`）一样生效。

> 以前 `dangerous` 会让一个不对客户端暴露的遗留工具 `request_permissions` 回"已授权"，
> 还附一句"需要许可的操作都自动放行"。那句话是假的：确认门一个都没放。现在它在
> 任何模式下都回"做不到"（`ELICITATION_UNSUPPORTED`）。

> 曾经有个说法是 `dangerous` 会"额外放开全局临时目录写入"。那是错的：
> 写入路径解析压根拿不到 permission-mode，从来就没放开过。
> `check_exec_environment` 以前会把这个不存在的能力报给模型，模型照着去写
> `/tmp` 只会撞 `ABSOLUTE_PATH_DENIED` 然后反复重试。现在报的是实话，
> 并且有测试把"报告的能力"和"实际行为"绑在一起，两边同时改才可能过。

真要收紧能力，用 [security.md](security.md) 里那四条（关隧道 / 换只读工具集 /
`only:` 收窄白名单 / 限制 grant 的范围与能力），不是靠这个字段。反过来想全部放开，用
[`command-policy=all`](#一键放行全部命令command-policyall)，也不是这个字段。

---

## Planning 三种模式

给"让 AI 改代码之前先说清楚要干什么"用的闸门。状态存在项目里的
`.gld/planning/state.json`。
命令行和工具进程用同一个 `.gld/planning/state.lock` 排队写入，避免互相覆盖。
读取不拿文件锁；规划目录不存在时，只读查询不会创建它。工作区指纹不计入 `.gld/`。

**这个目录默认不进版本库**：gld 第一次建 `.gld/` 时会在里面放一个只忽略它自己的
`.gitignore`（内容就一行 `*`），免得 AI 每动一次 Planning，你的 `git status`
里就多一条改动。它不碰项目根的 `.gitignore`。

想让团队共享 Goal / Plan，把 `.gld/.gitignore` 删掉即可——它只在目录被创建的
那一刻写一次，之后不会再补回来。只提交状态文件，不要提交 `state.lock`。

```bash
gld planning mode plan      # 切换
gld planning ls             # 看当前模式、Goal、Plan、执行台账
```

| 模式 | AI 能做什么 | 什么时候用 |
| --- | --- | --- |
| `direct` | 什么都能做（默认） | 日常。你自己盯着 |
| `plan` | **只读**。写文件、跑命令一律被拒（`PLAN_MODE_READ_ONLY`），但能读代码、能创建 Goal / Plan | 让 AI 先调研 + 出方案，你看过再放行 |
| `goal` | 必须有一个**你已聚焦且状态为 active 的 Goal** 才能改项目内容，否则拒 | 多轮长任务，防止 AI 跑偏去改无关的东西 |

`goal` 模式的典型流程：

```bash
gld planning goal create --title "重构鉴权" --objective "把 session 换成 JWT" \
  --criterion "旧接口保持兼容" --criterion "测试全绿"
gld planning goal update <id> --focus true    # 聚焦它，AI 才能开始写
gld planning mode goal
# …AI 干活…
gld planning goal accept <id>                 # 人工验收通过并归档
gld planning goal reject <id> --feedback "兼容性没做"
```

**没聚焦 Goal 就切到 goal 模式，AI 不能改项目内容**并反复报
`GOAL_CONTEXT_REQUIRED`——这是设计如此，但第一次遇到很容易以为是坏了。

MCP 的 `planning_manage` 必须提供精确匹配支持列表的 `action`。缺失、类型错误或未知动作
返回 `INVALID_ARGUMENT`，不会因此创建规划文件、推进 revision 或改写执行账本和 Goal
checkpoint；拒绝审计保留，原有工具可见性与授权规则不变。

### 只读检查 Goal / Plan 的完成结构

通过 MCP 查询一个明确的 Goal 或 Plan：

```json
{"action":"completion","goal_id":"<goal-id>"}
```

上例传给 `planning_manage`；检查 Plan 时将 `goal_id` 换成 `plan_id`。两者必须且只能提供
一个，不自动选择聚焦 Goal，也不接受更新标题、步骤等写操作参数。目标不在当前项目时返回
`PLANNING_TARGET_NOT_FOUND`。该查询不会更新规划 revision、执行账本或任务状态，也不会启动
Agent 或模型。

已有 `planning_state` 工具可见的调用方，也可以传 `{"goal_id":"<goal-id>"}` 或
`{"plan_id":"<plan-id>"}`，在原回包中取得同一份 `completion`；不传目标时仍返回原来的
`storage_path` 和 `state`。工具集与授权边界保持：只读 grant 通过它原本可见的
`planning_state` 查询，不能因此调用整个 `planning_manage`；默认 compact 工具集没有新增
`planning_state`。

当前检查规划结构，并在**当前工作区快照**上核对显式关联的任务、check、artifact 和 review 证据；
证据成立本身不是正式完成，正式完成只来自本机人工验收。
每次评估只扫描一次工作区，不写规划状态、执行账本或任务记录，不刷新 baseline，也不替你跑命令：

| 返回内容 | 含义 |
| --- | --- |
| `evaluation_only: true`、`state_changed: false` | 本次仅评估，不改变状态；`evaluation_scope` 为 `planning_structure_and_current_snapshot_evidence` |
| `assessment: structure_blocked` | criteria、Goal→Plan 关联、步骤、任务关联或任务记录存在未满足项；具体原因见 `blockers` |
| `assessment: evidence_blocked` | 结构满足，但有必需证据在当前快照上不成立；原因见 `blockers` |
| `assessment: evidence_satisfied` | 结构满足，所有必需证据在当前快照上 `pass`；不等于 Goal 已验收 |
| `acceptance` | 人工验收进度：`state` 是 `not_requested`、`awaiting_human`、`accepted` 或 `rejected`；`review_request` 是提请记录；`current` 说明提请时的摘要和证据现在是否仍成立（`digest_matches`、`evidence_matches`、`codes` 里是 accept 会报的 `REVIEW_*` 码）。不查 grant，授权只在本机 accept 时复核 |
| `formal_completion`、`formal_completion_note` | 只有目标已归档且带 `acceptance`（本机人工验收通过），且验收时的要求摘要仍与当前一致时为 `true` |
| `snapshot` | 本次评估时的 `branch`、`head`、`fingerprint`，所有证据都对它核对；`complete` 说明这次扫描读到了每个文件，`unreadable_count` 和 `unreadable`（最多前 20 条）列出没读到的 |
| `tasks[].evidence`、`requirements[].evidence` | 证据结论：`pass`、`fail`、`not_run`、`blocked`、`unknown`，非 `pass` 带 `code`；要求的 `verified` 只在 `pass` 时为 `true` |
| `evidence_assessment.verification_refs` | 显式关联任务的已有验证记录 ID |
| `evidence_assessment.status`、`gaps` | `satisfied` 或 `blocked`；`gaps` 列出仍没覆盖的项：没声明 check 时 `required_checks_not_declared`，有没批准或批准已过期的 waiver 时 `waivers_not_approved`，有 review 时 `review_not_assessed` |

Goal 检查验收条目及显式关联的 Plan；Plan 检查步骤及未撤销的 task 关联，不会拿执行账本里的
“最近任务”代替关联。读取任务前验证 ID 格式，读取后核对任务 ID 与 workspace ID；缺失、
损坏、身份不符、未完成、`completed_unverified`、仍有待执行步骤或没有验证引用，都明确
列为阻塞；`required: false` 的任务照常报告状态并带 `required`，未完成、待执行步骤或缺验证引用
不算阻塞，记录缺失、损坏或身份不符仍阻塞。一次评估最多读取 100 个任务记录，超出部分同样返回阻塞，不静默跳过。

显式关联保存在同一份 `.gld/planning/state.json` 的顶层 `links` 里，schema 版本为 3。
v3 比 v2 只多几个可选字段：Goal / Plan 的 `review_request`、`acceptance`、`last_rejection`，
waiver 关联的 `approval`；v2 文件读进来直接当 v3 用，字段都为空。
v1 文件里的 `Plan.task_ids` 只在内存迁移成 task 关联：id 由 Plan 和任务稳定派生，
`created_at` 取 Plan 的 `updated_at`，同一 Plan 内重复任务只迁一条。v1、v2 都只有下一次写入
才落成 v3，`state` / `completion` 查询不回写。schema 2 或 3 文件若仍带非空 `task_ids`、版本号不支持、
字段未知或 JSON 损坏，读取直接报错且不改文件；这类 schema 问题保留
`PLANNING_SCHEMA_UNSUPPORTED` 错误码。关联校验失败返回具体错误码（如
`LINK_TARGET_NOT_FOUND`、`LINK_CRITERION_NOT_FOUND`、`TASK_RECORD_MISMATCH`、
`LINK_LIMIT_REACHED`、`PLANNING_LINK_NOT_FOUND`、`PLANNING_LINK_KIND_MISMATCH`、
`LINK_REQUIREMENT_NOT_FOUND`、`INVALID_ARGUMENT`），不再统一包成 `PLANNING_STORE_ERROR`。

`link_task` / `unlink_task` 绑定 Plan 和 Harness 任务，`declare_requirement` /
`revoke_requirement` 声明或撤销 check、review、artifact、waiver 要求。目标只能是同一项目里
已存在的 Plan 或 Goal（可带 Goal 的 criterion）；`link_task` 先校验任务 ID 格式（不合格式返回
`TASK_RECORD_MISMATCH`，不读任何文件）再读 Harness 记录；写入前核对引用，重复声明同一内容幂等且不再
推进 revision；同键但 `required` 或 `reason` 不同返回 `LINK_ALREADY_DECLARED`，要改先撤销再声明，
撤销后同键再声明会新建记录。这四个动作不写执行账本（`execution`），重复或失败的
声明不改 `state.json`。`required` 只接受布尔，waiver 不接受该字段。
artifact 的 `path` 只做词法校验：必须是 `/` 分隔的相对路径，拒绝绝对路径、盘符/UNC、`..`、
空段和任何一段里的 `:`，统一存成规范相对路径，不要求文件或父目录已存在。waiver 的 `requirement_id` 必须指向
同一 target 下未撤销的 check、review 或 artifact 关联。`source` 由调用方身份推导，调用方不能
自带 `source`；waiver 经 MCP 只能申请，批准只能在本机命令行做（见下文「批准 waiver」）。

completion 回包每个 Plan 仍给 `task_ids`，但只从未撤销的 task 关联推导；另给 `requirements`
列表（每项带 `evidence`，`verified` 只在 `pass` 时为 `true`）。关联目标后来被删或 criterion 不存在时，读时返回
`LINK_TARGET_NOT_FOUND` / `LINK_CRITERION_NOT_FOUND`，Plan 已归档或取消仍照常报告并带
`target_status`；`plan_revision` 只记录供后续核验，不因 Plan 更新自动判过期。waiver 带
`requirement_status`，所豁免的要求已撤销或不存在时为 `revoked`，并返回阻塞
`LINK_REQUIREMENT_NOT_FOUND`。

任务证据取任务 `latest_verification_id` 指向的那条已接受记录，在当前快照上重新核对：任务未
`completed` 或仍有待执行步骤报 `blocked`；没有验证引用报 `not_run`；事件日志里找不到这条记录报
`blocked`（`VERIFICATION_RECORD_NOT_FOUND`）；事件日志有读不了的行报 `unknown`
（`EVIDENCE_LOG_UNREADABLE`），不当成没有证据。找到的记录命令为空报 `EVIDENCE_COMMAND_EMPTY`，
失败或退出码不是 0 报 `EVIDENCE_FAILED`，之后改了文件、换了分支或 HEAD 往回走报
`EVIDENCE_STALE`，都是 `fail`；只多了提交、文件没变照样 `pass`，和 `finish` 的规则一致。
`changed_during_run` 原样报告，不拒收。必需任务的证据不是 `pass` 时进 `blockers`（结构上已报的
问题不重复报）；`required: false` 的任务照常报告结论，不阻塞。

check 要求只按处理后的命令文本（去掉首尾空白后完全相同）匹配目标下关联任务已接受的验收记录，completion
不替你跑命令：Plan 目标看该 Plan 的 task 关联，Goal 目标看它各个 Plan 的 task 关联。只写
`title` 没写 `command` 报 `unknown`（`CHECK_COMMAND_UNDECLARED`）；有一条在当前快照上仍成立的
匹配记录就 `pass`（取最新那条）；匹配到的都不成立报 `fail`，`code` 取最新一条的原因；涉及的任务
记录或事件日志读不了报 `unknown`；没有匹配记录报 `not_run`（`CHECK_NOT_RUN`）。`finish` 拒收的
命令（非零退出、运行期间 gld 写过工作区）没有验收记录，所以匹配它的 check 只会是 `not_run`。
验收记录的命令先截到 500 个字符再脱敏（像口令、token 的值换成 `[REDACTED]`）。声明的
`command` 最多 500 个字符，按同样规则脱敏后才写入 `state.json` 和回包，匹配验收记录时也用这份文本。
像 `"PASSWORD=foo bar"` 这种整段带引号的赋值，空格后的口令也会一并抹掉。
对 `sh`、`bash`、`zsh`、`dash`、`ksh`、`ash` 的 `-c` 脚本（含 `-lc` 等组合），
开头的赋值按普通赋值脱敏，保留后续脚本内容。其他解释器（包括 Windows 的 `cmd /c`）仍可能把
整段引号内的赋值当作一个值抹掉，使不同脚本的脱敏文本相同。
在 `-c` 脚本之外，如果旧验收事件只抹掉了带引号口令的第一个词，相关 check 需要重新运行。
匹配时不会回退到旧的脱敏文本，旧验收事件里残留的口令也不会被改写。
用 shell 的相邻引号片段写入口令中的单引号时，也会抹掉整个值。
同目标、同标题的 check 用脱敏后的命令判断是否重复，只差在被抹掉的部分会被当成同一条。
重复脱敏时，`Bearer --pwd=[REDACTED]` 里已脱敏的参数不会再被当成 Bearer token。
旧记录的 check 命令在回包前也会脱敏。读 `state` 或 `completion` 不改文件或 `revision`；
下一次实际写入规划状态时，会一并把旧命令替换成脱敏后的文本。
必需 check 不是 `pass` 时进 `blockers`，`required: false` 只报告。

这次扫描有读不到的文件（权限不够等）时，`snapshot.complete` 为 `false`，指纹不覆盖那些文件，
所以本来会 `pass` 的 task 和 check 证据改报 `unknown`（`SNAPSHOT_INCOMPLETE`），必需项进 `blockers`，
`required: false` 只报告；本来就是 `fail` 的（空命令、执行失败、`EVIDENCE_STALE`）照原样报。
artifact 直接看文件本身，不受影响。`finish` 遇到读不到的文件照旧只给警告；把文件权限恢复后，
那时记的指纹和现在对不上，证据会变成 `EVIDENCE_STALE`，在当前内容上重跑验收即可。

artifact 要求看现在工作区里那个相对路径：不存在报 `ARTIFACT_MISSING`；路径上任何一段是符号链接
（不跟随，指向哪里都一样）报 `ARTIFACT_OUTSIDE_WORKSPACE`，所以工作区外的文件存在与否不会影响结论；`state.json` 里的路径若有盘符、反斜杠、`.`/`..` 或空段（手改或旧版本写的），不论在哪个平台也报 `ARTIFACT_OUTSIDE_WORKSPACE`；不是普通文件（比如目录）报
`ARTIFACT_NOT_FILE`，都是 `fail`；读不了元数据报 `unknown`；工作区内存在的普通文件 `pass`，
带 `bytes`。不读文件内容，也不判断它是谁生成的。必需 artifact 不是 `pass` 时进 `blockers`，
`required: false` 只报告。

review 要求暂时都报 `unknown`（`REVIEW_NOT_ASSESSABLE`）：审查记录还没有来源，说不出它对应哪份
快照，必需 review 因此一直阻塞。waiver 只有在本机批准、且批准时的要求摘要和现在一致时才抵掉
被豁免要求的阻塞（见下文「批准 waiver」）。现有人工
Harness `finish` 行为保持；提请和验收的门槛见下文。本能力是
[RFC-0017 的 A1.1–A1.4](rfc/0017-main-bot-and-channel-orchestration.md)。

验收要比对的“要求”用一个要求摘要（SHA-256）表示，只覆盖要做成什么：Goal 的 `objective`、按原顺序的 `constraints`、
验收条目（`id`、`text`、`completed`）和 `plan_ids`；目标图里每个 Plan 的 `objective` 和步骤
（`id`、`title`、`status`）；目标图里所有未撤销关联的 `kind`、`target`、`required`、`task_id`、
`command`、`path`、`requirement_id`、`reason`。Goal 的目标图是它自己加 `plan_ids` 里的 Plan，Plan
的目标图只有它自己。时间戳、Goal / Plan 状态、审查字段、执行账本、`revision` 和 waiver 批准都
不算，所以只是跑命令、提请或被批准不会让摘要变；改 Goal 约束、改步骤状态、增删关联、改验收条目文字、增减 Plan 会变。

升级后，即使约束为空，按旧摘要提请的待验收 Goal 也要重新提请；直接验收会报
`REVIEW_REQUIREMENTS_CHANGED`。以 Goal 摘要批准的 waiver 会变为 `stale`，需要重新批准。
这是有意收紧：旧摘要没有核对 Goal 的约束。Plan 的摘要不变。

check 命令用脱敏后的文本算要求摘要。不含疑似密钥的旧命令不改变摘要；旧命令有内容被抹掉时，
按旧摘要提请的待验收目标要重新提请，直接验收会报 `REVIEW_REQUIREMENTS_CHANGED`。受影响的 waiver
需要重新批准；受影响的已归档目标保留历史验收记录，但不再算 `formal_completion`。
这是有意收紧，不再沿用按含密钥的原文核对的结果。

### 批准 waiver

AI 用 `declare_requirement` 申请的 waiver 只能在本机命令行批准或驳回，MCP 没有这两个动作。
能跑 `gld` 命令行的本机进程都能做这一步，包括 `exec_command` 和以同一系统用户运行的委派 agent；A1.4 分不出操作的是人还是 AI，所以这只是不经 MCP，不保证是人点的。

```bash
gld planning waiver approve <link-id>                  # 批准，绑定当前要求摘要
gld planning waiver reject <link-id> --reason "要真测"  # 驳回：以 operator 身份撤销
```

批准在 waiver 上写 `approval`（`source: {authority: operator}`、`approved_at`、
`requirements_digest`）。摘要取 waiver 所在目标（Plan 或 Goal）当前的要求摘要；同一摘要下重复
批准不改文件。waiver 已撤销返回 `PLANNING_LINK_REVOKED`，被豁免的要求已撤销返回
`LINK_REQUIREMENT_NOT_FOUND`，不是 waiver 返回 `PLANNING_LINK_KIND_MISMATCH`。驳回就是撤销，
`revoked_source` 带 operator 和 `--reason`，之后被豁免的要求照旧要证据。

completion 里 waiver 的 `approval_status`：没批准是 `pending`；批准时的摘要和现在一致是
`approved`（`approved: true`）；之后要求变了（比如又声明了一条 check、改了步骤）是 `stale`，
需要重新批准。只有 `approved` 的 waiver 让被豁免要求不进 `blockers`，该要求照常报告原来的
`evidence.status`，加 `waived_by`（waiver id），`verified` 仍只在 `pass` 时为 `true`。

### 提请验收

`request_goal_review` / `request_plan_review` 先在当前快照上跑一次 completion：

- 目标图里有任何未撤销的关联（task、check、review、artifact、waiver），completion 必须是
  `evidence_satisfied`，否则返回 `REVIEW_EVIDENCE_NOT_SATISFIED`，`details` 带当时的 `assessment`
  和 `blockers`。先按 `blockers` 补证据再提请。
- 一个关联都没有的旧目标照旧直接提请，记 `gate: legacy_not_declared`。

提请失败时，无论用独立工具还是 `planning_manage`，都不写 `state.json` 或执行账本，revision 不变。

提请成功时 Goal / Plan 进入 `awaiting_acceptance`，清掉上次的 `review_feedback`，并写
`review_request`：`requested_at`、`source`（由调用方身份推导，经 grant 调用时带 `grant_id`，
不能自带 `source`）、`requirements_digest`、`gate`（`evidence_satisfied` 或
`legacy_not_declared`）、`assessment` 和 `snapshot`（`branch`、`head`、`fingerprint`）。回包顶层也给
同一份 `review_request`。再次提请会覆盖它。Goal 模式下，即使聚焦的 Goal 正待验收，
也可以通过独立工具或 `planning_manage` 重新提请；改项目内容仍须有聚焦的 active Goal。

### 人工验收和驳回

MCP 没有验收和驳回动作，只能在本机命令行做。能跑 `gld` 命令行的本机进程都能做这一步，包括 `exec_command` 和以同一系统用户运行的委派 agent；A1.4 分不出操作的是人还是 AI，所以这只是不经 MCP，不保证是人点的。

`gld planning goal|plan accept <id>` 先在当前快照上复核，依次检查：

1. 目标图有关联却没有 `review_request`（A1.4 之前提请的）：`REVIEW_REQUEST_STALE`，让 AI 重新提请。
   没有任何关联的旧目标照旧能验收和驳回。
2. 要求摘要和提请时不同（改了步骤、增删关联、改了验收条目）：`REVIEW_REQUIREMENTS_CHANGED`。
3. 提请来自 grant 时，这个 `grant_id` 必须还在且有效，否则 `REVIEW_AUTHORIZATION_CHANGED`；
   轮换凭据不换 `grant_id`，不受影响。grant 权限缩小目前查不出来。
4. 提请时 `gate` 是 `evidence_satisfied` 的，现在的 completion 也必须是，否则
   `REVIEW_EVIDENCE_STALE`，消息里带当前 `blockers`（比如提请后又改了文件）。

任何一项不过，目标保持 `awaiting_acceptance`，`state.json` 不改。都过了才归档，并写
`acceptance`：`accepted_at`、`source`（operator）、提请时的 `review_request`、当前的
`requirements_digest`、`snapshot` 和 `assessment`。验收 Goal 时一起归档的 Plan 也写
`acceptance`，`via_goal_id` 指向那个 Goal，摘要是该 Plan 自己的。
Goal 或 Plan 改为非归档状态就清掉自己的 `acceptance`，包括随 Goal 一起验收归档的 Plan。
此前的 `last_rejection` 保留；只改回归档不会恢复正式完成，必须重新提请并验收。

`reject` 照旧把目标改回 `active`、聚焦它并保存反馈，另外清掉 `review_request`，写
`last_rejection`（`rejected_at`、`feedback`、当时的 `requirements_digest`）。已批准的 waiver
保留，仍只在摘要一致时有效。

已知限制：旧版 gld（v1 代码）读 v2 文件会忽略 `links`，再写一次就可能丢掉关联；降级到
旧版本二进制前先确认没有需要保留的关联，必要时先升级回当前版本。只认 v2 的二进制读 v3 文件
直接报 `PLANNING_SCHEMA_UNSUPPORTED`，不会改文件。

---

## 历史会话档案与 history-context

AI 可以把"这轮对话干了什么"写成检查点，存进项目的 `docs/history-session/`，
一个会话一个编号。开关是 `history-recording`（默认开）。

```bash
gld history                  # 列出已有档案：编号、标题、更新时间、文件
```

**这些档案默认不会自动喂给 AI。** 新对话是干净的。要让某几份在**每次新会话
初始化时**注入，得显式点名：

```bash
gld set history-context=1,3        # 只注入 1 号和 3 号档案的有界摘要（当前目录对应的项目）
gld set history-context=           # 清空，恢复"什么都不注入"
```

注入的是**有界摘要**（标题 + 片段），不是全文——档案可能很长，整段塞进去
会把上下文吃光。

**代价是每次新会话都要付这些 token。** 只点名真正需要跨会话记住的那一两份，
不要把所有档案都列上。

---

## Durable Task 的工作区基线

**Durable 指任务元数据持久化，不是命令进程持久化。** 任务、事件存于
`GLD_HOME/harness/`，Planning 存于项目 `.gld/`，历史档案存于项目 `docs/history-session/`。
命令的结局和最后一段输出另有运行记录（`GLD_HOME/runs/`），gld 重启后读得到，但进程不会被
恢复，见[命令的输出能读多久](#命令的输出能读多久stdin-怎么关)。
它们不能互相代替，也没有因为用了 Task 就自动得到验证证据、任务回滚或发布审批。

### 任务怎么收尾：带证据才算 completed

```text
exec_command cmd='cargo test'                         → 记下它回的 session_id
task_manage action=finish task_id=<id> evidence_session_ids=["<session_id>"]
```

`finish` 不会替你跑测试。它只收**这个任务期间用 `exec_command` 起的、退出 0 的命令**当证据，
而且要求：命令跑的时候 gld 没往工作区写过东西，跑完之后工作区也没再变（比的是逐文件
SHA-256 指纹和 HEAD）。只多了提交不算变：分支没换、文件没变、HEAD 只往前走，"跑测试 → 提交 → `finish`"
照样认，回包 `warnings` 会写一句它跑在提交之前；HEAD 往回走（`reset`）、换了分支要重跑。全部满足才进 `completed`，证据记进 `change_summary.verification`
（命令原文、退出码、当时的指纹）。有一条不满足就整个拒收，报 `VERIFICATION_REJECTED`，
任务状态不动，`details.rejected` 逐条说原因：

| `code` | 意思 | 怎么办 |
| --- | --- | --- |
| `EVIDENCE_FAILED` | 退出非零、超时、被杀；gld 重启前没跑完的（`interrupted`、`unknown`）也算 | 修好再跑 |
| `EVIDENCE_NOT_FINISHED` | 命令还在后台跑，或结束后还没人读到 | `read_output` 读到它结束（读到那一刻才记进任务；gld 重启过也读得到，从运行记录读） |
| `EVIDENCE_STALE` | 跑的时候或跑完之后文件变了，测的不是现在的内容；或者 gld 重启过，说不清它跑完之后 gld 有没有改过文件 | 重跑一次 |
| `EVIDENCE_NOT_FOUND` | 不是这个任务期间起的命令，或 id 写错 | 用 `details.evidence_candidates` 里列的 |

`finish` 可以带一段 `summary`（做了什么、还剩什么），记成一条 `task_summary` 任务事件，脱敏、最多 2000 字符，
交接时 `task_manage action=events` 看得到；证据被拒时不记。做完的步骤要先用 `action=update` 的 `completed_steps` 记：
`task_manage` 的每个动作只收自己的参数，`finish` 带 `completed_steps` 会报 `INVALID_ARGUMENT` 并指出该用哪个动作，
不会像以前那样收下不用。

不带证据调 `finish` 进 `verifying`，回包的 `evidence_candidates` 列出现在就能用的命令；
`verifying` 里仍可跑测试、改文件（改了之前的证据自然作废）。确认放弃正式验收才用
`allow_unverified=true`，收成 `completed_unverified`——它只说明没有被接受的证据，
不代表没测过。

**看回包的 `finished` 判断结没结束**：`true` 是已经收成 `completed` 或 `completed_unverified`，
把结果和 `warnings` 报给用户就行，别再调 `finish`、别轮询；`false` 加 `verification_required: true`
是还在 `verifying`，等你带证据再来。`pending_steps` 里还有没做完的步骤也能收尾，`warnings` 会提一句，
gld 不会替你把它们算成做完了。回包里的 `change_summary` 是精简版：改了几个文件、前 50 个的路径和状态、验收记录、风险；
每个文件的哈希、大小和任务事件调 `action=change_summary` 看。

**回包丢了可以重试**：对已经结束的任务再调一次 `finish`（不带证据，或带当初被接受的那几个
`session_id`），回 `already_finished: true` 和存着的结局，不再记事件，也不碰之后开的新任务。
这时的 `change_summary` 按**现在**的工作区算：收尾后又改过文件，`risks` 会写"最后一次验收之后工作区又变了"，
重试不替后来的改动做验收。重试时换验收方式（`completed` ↔ `completed_unverified`）或带新证据报
`INVALID_TASK_TRANSITION`；后来的改动要验，开新任务。第一次的 `summary` 没写进去（或没带），重试带上会补写一次；已经有了就不再追加。

**状态存上了、附带的没存上**：`summary` 写失败或改动摘要读不出来时，任务照样是结束状态，
回包 `summary_recorded: false` / `change_summary_available: false` 并在 `warnings` 里说原因。
这时 `change_summary` 是 `null`，意思是"没读到"，不是"没改动"；要细节再调 `action=change_summary`。

证据能证明"这条命令在现在这份文件上跑过、退出 0"，证明不了这条命令测到了该测的东西：
`true` 也退出 0。所以记录里留着命令原文，给看的人判断。命令运行时自己改了文件
（测试缓存、快照）照样收，但回包 `warnings` 和 `change_summary.risks` 会点名是哪些文件。

**暂停就是停写**：`pause` 之后 `exec_command` / `apply_patch` 报 `TASK_PAUSED`，`resume` 之后
恢复；暂停的任务仍占着任务位，开不了下一个。它不会替你停掉已经在跑的命令。
完整使用边界见 [项目开发生命周期](project-lifecycle.md)。

### 工作区指纹

开了 Durable Task（`task_manage action=start`）之后，写类工具（`exec_command`、
`apply_patch`）每次执行前会比一次**工作区指纹**：任务开始时记一份，之后每次工具
自己写完再记一份。对不上就拒绝执行并报 `FILE_CHANGED_EXTERNALLY`——意思是
"有人在 AI 的记账之外改了文件，它手上的认知已经过期了"。

不计入指纹的：`.git/`、`node_modules/`、`target/`、`dist/`、`build/`、`.venv/`、
`__pycache__/`、`.next/`、`coverage/`、Playwright 默认输出的 `test-results/`、`playwright-report/`、`blob-report/`
这类构建产物和依赖缓存，工作区指到用户目录时才会
碰到的 `Library/`、`AppData/`，以及 **gld 自己在项目里的状态目录 `.gld/`**（Planning
状态存在这儿，而它每次工具调用都可能被写）。这些目录里的改动任务发现不了。
名单只对**目录**生效，任意一层都算；叫 `build` 的脚本、叫 `dist` 的文件照样计入。
History 档案（`docs/history-session/`）计入指纹，但 history 工具写完会自动把指纹记上账。

**项目是 Git 仓库时，被 `.gitignore` 忽略、又没被跟踪的文件和目录也不计入**（`.gitignore`、`.git/info/exclude`、
全局 excludes 都算，就是 `git ls-files --others --ignored --exclude-standard` 列出来的那些）。为什么：测试转到后台
继续跑时，回包之后才写出、删掉的 `.data/`、`.pytest_cache/` 这类产物算不到那条命令头上，以前下一次写就报
`FILE_CHANGED_EXTERNALLY`，AI 得先看、再接纳；2026-10-18 起一周里 13 次 `refresh_baseline` 有 11 次只因为它们（审查 §72）。

代价，和上面那张名单一样：

- 任务期间有人改了被忽略的文件（比如本地的 `.env`），任务发现不了。
- 任务的改动清单（`action=change_summary`、`finish` 回包）里没有被忽略的文件，AI 改了也不列；要看就在项目里
  `git status --ignored`。
- 验收证据跑完之后只动了被忽略的文件，证据照样作数。

不受影响的：已经被跟踪的文件哪怕匹配忽略规则也照算（`git add -f` 进去的）；`apply_patch` 按单个文件比的版本冲突照旧。
项目是别的仓库里的一个子目录时，按那个仓库的规则算。不是 Git 仓库、没装 git、git 报错时，只按上面那张目录名单。

读不到的文件（没权限、遍历出错）不在指纹里，内容变了也看不出来。它们不会被当成
"不存在"悄悄略过：`task_manage action=status` 回 `baseline_complete: false` 和
`unreadable_paths`，验收时回包 `warnings` 也会点名。

**任务里用 `exec_command` 提交，不用再接纳**：写前检查除了指纹还比分支和 HEAD。`git commit` 回包时，
如果 HEAD 只是在原分支上往前走了、文件和上次记账一样，gld 把新 HEAD 直接记上账，下一次写照常进行；
任务事件（`task_manage action=events`）里多一条 `head_advanced`，记着是哪条命令（`session_id`、命令原文）
把 HEAD 从哪挪到哪。`git add` 只动暂存区，不算改文件，分两条跑没关系。下面这些照旧报 `BASELINE_STALE`，
按下一段先看再接纳：

- 不是经 gld 提交的：你在终端里提交、别的工具提交。
- 一条命令里 HEAD 和文件一起变了：`git pull`、`git merge`、`git reset --hard`，或者提交钩子顺手格式化了文件。
- 换了分支（`git checkout -b`、`git switch`），或者改写了历史（`--amend`、`reset --soft`、`rebase`）。
- 命令转了后台、回包之后才提交的（`yield_time_ms` 默认 1 秒，钩子跑得久就会这样）。想省这一步，提交时把
  `yield_time_ms` 给够，让它在回包前跑完。

gld 分不清"这条命令跑的那几秒里别人也提交了"：那次提交也会记在这条命令头上，拿 `head_advanced` 里的命令原文核对。

**报了 `FILE_CHANGED_EXTERNALLY` / `BASELINE_STALE` 之后怎么恢复**：先看，再接纳。

```text
task_manage action=refresh_baseline task_id=<id>
    → changes：从任务上次记账到现在变了哪些文件；current.fingerprint：现在的指纹。什么都不改
task_manage action=refresh_baseline task_id=<id> accept_fingerprint=<current.fingerprint> reason="用户手改了 README"
    → 把现在的工作区接纳为新基线，记一条带 reason 的事件
```

看过之后工作区又变了，接纳会报 `BASELINE_CHANGED_SINCE_REVIEW`，得重新看——这是为了
不把没看过的改动一起吞进去。不属于这个任务的改动，先恢复原样再接纳。
升级前开的任务没存"上次记账时的逐文件清单"，第一次看到的是相对任务开始时的全部改动
（`compared_with: task_start`），会比实际外部改动多。

指纹要把剩下的每个文件完整读一遍算 SHA-256。实测工作区里有一个 511 MB 的文件时，
每次写操作前多等约 1.8 秒（内存不涨）。大文件放进上面哪个目录里，或者这种工作区别开
任务。没开任务时不算指纹。

> 这两条都是 0.3.0 修的。之前它们都算进指纹，而工具自己就会写它们——
> 结果是一开任务，第一次写操作就被判成"外部修改"，任务模式整个用不了。

### 任务数据坏了会怎样

任务数据在 `GLD_HOME/harness/workspaces/<id>/`（默认 `~/.config/gld/harness/…`）。正常使用不会坏：
任务文件是先写临时文件、落盘、再改名换上去的，写到一半被杀只会留下不算数的 `*.json.tmp.*`；
同一个项目上开任务、改任务、收尾是排队的，两个客户端同时 `start`，只有一个开成，
另一个报 `TASK_ALREADY_ACTIVE`。

真坏了（手改过、磁盘出错），gld 不删也不改写读不出来的文件，按下表处理：

| 坏的是 | gld 怎么做 | 你怎么办 |
| --- | --- | --- |
| `tasks/<任务>.json`，而且没有别的没结束的任务 | `status`、写工具（`exec_command`、`apply_patch`）、`start` 都报 `STORE_CORRUPT`，消息里带文件路径；读文件的工具照常 | 修好；或者 `mv <文件> <文件>.corrupt` 挪开（不是 `.json` 就不当任务读），等于放弃这个任务的记账 |
| 同上，但另有一个没结束的任务 | 不挡路，`status` 的 `unreadable_task_files` 列出来 | 同上，不急 |
| `events/<任务>.jsonl`、`operations.jsonl` 里的某几行 | 跳过坏行，后面的照读；`events`、`operation_log` 回 `unreadable_lines`（行号从 1 数，带解析错误），`context` 回 `unreadable_line_count`，`finish` 的 `warnings`、`change_summary.risks` 会提 | 不处理也能继续。坏行只会让证据变少（找不到就拒收），不会让不该过的验收通过 |
| `state.json`、`expected/<任务>.json` | 这两个是从任务文件推出来的索引，坏了就按任务文件重算；`refresh_baseline` 退回到和任务开始时比（`compared_with: task_start`） | 不用管，下次记账时重写 |

日志最后一行写到一半（进程被杀、磁盘满）不会连累下一条：下次追加先补一个换行把它隔开，
它成了一条报得出行号的坏行。

为什么任务文件坏了要停写：以前读不出来的任务文件被悄悄跳过，项目就成了"没有任务"，
写入不再查基线，还能再开一个任务——任务模式本来要守的东西悄悄没了。

---

## 项目怎么构建、怎么测：`list_project_commands`

AI 刚接手一个项目、不知道该跑什么时，先调它：

```bash
gld tool call list_project_commands               # 从项目根往下找
gld tool call list_project_commands path=web      # 只看 monorepo 里的一个子项目
```

它读 `Cargo.toml`、`.cargo/config.toml` 的 `[alias]` 和 `package.json` 的 `scripts`，每条命令给出能原样交给
`exec_command` 的 `argv` + `workdir`，外加：

- `source`：从哪来，比如 `web/package.json scripts.test`、`cargo built-in (Cargo.toml)`；`declared` 说是不是项目自己写的。
- `role`：**按名字猜的**用途（`test`、`build`、`dev_server`、`lint`、`install`、`deploy`、`hook`……），只用来提醒，不拿来放行。
  正文里有 `deploy`、`publish`、`release`、`--remote`、`--prod` 这类整词的，不管名字叫什么都标 `deploy`：
  `db:migrate` 的正文可能是 `wrangler d1 execute … --remote`，改的是线上数据库。
- `long_running`：会一直跑的（dev server、`--watch`）。`exec_command` 到 `timeout_ms`（最多 10 分钟）照样停掉它；
  dev server 带上 [`service_port`](#dev-server-这类要一直开着的service_port) 能开到 1 小时。
- `exec`：交给 `exec_command` 会不会放行，和 `check_command` 对同一组参数的判定一字不差。只说能不能跑，不说会不会成功。
- 每个项目的包管理器和依据（`packageManager` 字段 > 锁文件，几个锁文件同时在的写进 `ambiguities`）、
  `node_modules` 在不在（`dependencies_installed`）、Rust 工具链和 Node 版本要求。依赖没装时多列一条
  `pnpm install` 之类的命令：它要联网，还会跑依赖包自己的安装脚本，`exec_command` 要[你点头](#装东西的命令要你点头)才跑。
- `may_install: true`：依赖没装的 pnpm 包，它的 `pnpm run …` 和 CI 里同目录的 pnpm 步骤都带这一格。pnpm 跑脚本前
  会先把缺的依赖装上（12.8.1 实测是默认行为），所以和 `pnpm install` 一样要你点头。npm 跑脚本不会自己装，不标；
  yarn、bun 没实测，也不标。

**CI 实际怎么验，单独列在 `ci_steps`。**清单说的是"项目声明了哪些入口"，CI 说的是"项目实际怎么验"，两样不混：
`.github/workflows/*.yml` 里每个 job 的 `run:` 步骤各一条，给出命令原文、`workdir`（步骤的 `working-directory` >
job 的 `defaults` > 工作流的 `defaults`，`./web/` 写成 `web`）、`env`（只给变量名，值常是 `${{ secrets.X }}`）、
按命令内容猜的 `role`、`source`（如 `.github/workflows/ci.yml jobs.web.steps[1]`）。单行、不带 `${{ }}` 的步骤也有 `exec`
判定；多行脚本和用了表达式的是 `null`，要拆开或改写才能交给 `exec_command`。CI 里的 `pnpm install`、`npm ci` 这类
标 `install`，同样要**先问用户**：2026-10-07 ChatGPT 实测就是照着 CI 直接装了依赖、没问人（审查 §14）。
这个标记按关键词认（`install`、`npm ci`、`uv sync` 这类），和 `exec_command` [真正拦的](#装东西的命令要你点头)不是同一份名单：
`make install` 会标但不拦，`cargo fetch`、`go get`、`npx 没装的包` 不标但会拦。能不能直接跑，看同一条的 `exec`。
`uses:` 的 action、矩阵、`if:` 条件不摘，原文要 AI 自己读。用了 YAML 别名（`*name`）或嵌套超过 64 层的工作流不解析，
写进 `problems`：别名展开能让几 KB 的文件撑出几十 GB 内存，而仓库内容是不可信的。

**它什么都不跑**：不起进程、不装依赖，也不跑 `cargo metadata`（会去拉索引）。项目还要哪些测试隔离、参数，常写在
开发文档里——回包的 `other_sources` 列出仓库里有的这类文件（工作流原文、`AGENTS.md`、`CONTRIBUTING.md`、`Makefile`……）。
Makefile、pyproject、go.mod 这些这一版不解析，只报在不在。

扫描跳过点开头的目录、`node_modules`、`target`、`dist` 这些（和 `list_files` 一样），往下最多 6 层、
最多 100 个清单（浅的优先，超了从最深处截）、150 条命令；超了 `truncated: true`，用 `path` 指到更深处。
CI 步骤从扫描起点和工作区根两处的 `.github/workflows` 各取按名字排的前 10 个文件，最多 60 步。脚本正文和 CI 命令截到 200 字符，过一遍和 `list_runs` 一样的脱敏。
坏掉的清单或工作流写进 `problems`，不影响别的。回包大小参考：带 CI 的单个项目 7～9 KB，40 个 Cargo 成员加
20 个前端包的 monorepo 约 30 KB。

## 装东西的命令要你点头

AI 跑下表里的命令时，gld 先拦下，报 `DANGEROUS_OPERATION_REQUIRES_CONFIRMATION`。AI 问过你、你同意了，它带
`confirm=true` 再发一次才会跑。`check_command` 和 `list_project_commands` 的 `exec` 对这些命令给 `needs_approval`。

| 生态 | 拦的（主要的，完整名单在 `crates/core/src/tools/project_commands/installs.rs`） |
| --- | --- |
| npm / pnpm / yarn / bun | `install`、`i`、`add`、`ci`（npm 还有 `clean-install`）、不带子命令的 `yarn`（等于 `yarn install`）；依赖没装时除查询外的 pnpm 命令（见上面 `may_install`） |
| 一次性运行器 | `npx`、`npm exec`、`bunx`、`bun x` 跑**项目里没装**的包（往上找不到 `node_modules/.bin/<名字>`），或写了版本号（`create-vite@latest`）；`pnpm dlx`、`yarn dlx`、`uvx`、`pipx run` 一律拦 |
| 浏览器 | `playwright install`、`playwright install-deps`，经 `npx`、`pnpm exec` 跑还是直接跑都算：要往用户缓存目录下载几百 MB 的浏览器 |
| Python | `pip install` / `download` / `wheel`（含 `python -m pip …`）；`uv sync` / `add` / `pip install` / `pip sync` / `tool install` / `tool run`，还有没有 `.venv` 时的 `uv run`；`pipx install` / `inject`；`poetry install` / `add` / `update` / `sync`；`pipenv install` / `sync` / `update`；`conda`、`mamba`、`micromamba` 的 `install` / `create` |
| Rust / Go | `cargo install`、`cargo binstall`、`cargo add`、`cargo fetch`；`go install`、`go get`、`go mod download` |
| 其他 | `gem install` / `update`、`bundle install` / `update` / `add`、`dotnet add package` / `restore` / `tool install` / `workload install`、`deno install` / `add`、`composer install` / `require` / `update`、`brew install` / `reinstall` / `upgrade`、`apt` / `apt-get` / `dnf` / `yum install`、`apk add` |

**只拦专门用来装东西的命令，构建时顺手下载依赖的不拦。**`cargo build`、`go build`、`go mod tidy`、`mvn install`、`gradle build`、
`dotnet build` 也会下载声明过的依赖，但拦了每次构建都要问，问多了只会闭眼点同意。只认子命令，所以
`grep install README.md`、`git commit -m "pip install"` 不会被拦。

表里不少程序默认不在命令白名单里（`pip`、`uv`、`gem`……），要先 `gld set <项目> allowed-commands+=pip` 追加进去才跑得了，
加进去之后装东西照样要你点头。默认就在白名单里的 `python`、`cargo`、`go`、`npx` 不用加：`python -m pip install`、
`cargo install` 直接就会被拦下来问你。

**被拒后看 `check_command` 的 `resolved_by`，它说的是什么能解开，别看 `needs_user_authorization`：**

| `resolved_by` | 怎么办 | 例子 |
| --- | --- | --- |
| `confirm` | 问过用户，带 `confirm=true` 重发 | `git reset --hard`、`pnpm install`、配了 `gh` 时的 `gh repo create` / `gh pr create` / `gh run rerun`（配 `allowed-commands+=gh:write` 可免确认） |
| `config_change` | `confirm=true` 解不开。让用户在本机跑回包 `config_command` 给的命令，再重新预检 | 不在白名单的程序；老配置留下的 `permission-mode=safe` 挡住的联网命令 |
| `other` | 这条拒绝 gld 给不出配置解法，按 `suggestion` 换做法 | shell 语法、`gh auth token` / `gh secret set` / `gh repo delete` / `gh api`、`gh repo clone`/`fork` 带 `--` 透传、`gh pr merge --admin`、`gh repo edit --visibility`、`ssh`（走已登记的远端成员） |

`needs_user_authorization` 只表示"得用户出面"，白名单拒绝也是 `true`，而带 `confirm=true` 复查照样是 `deny`（审查 §108 踩过）。字段没改语义，老调用方不受影响。

`rm -rf` 这种可能两道都要：`rm` 默认不在白名单，所以回 `decision: needs_approval` 的同时 `resolved_by: config_change`。先改配置，再预检一次才轮到 `confirm`。

`config_command` 对白名单字段给的是 `+=`（如 `allowed-commands+=pip`），直接在现有配置后去重追加，不会冲掉以前配过的 `rg` 等项，也不会破坏已有的 `only:` 前缀；想移除某一项用 `-=`（如 `allowed-commands-=rg`）。只有 `=` 才是整值替换，手动用 `=` 改 `only:` 项目时别忘了保留前缀。

**为什么要拦，而不是在回包里提醒：**2026-10-07 实测过两次，只提醒拦不住。一次 AI 照提醒没跑 `pnpm install`，可 `pnpm run test`
自己把依赖装上了；另一次它把"按 CI 全跑一遍"当成你同意了，没问就跑了 `pnpm install`。`confirm=true` 仍是 AI 自己填的，
服务端看不到你点没点头（见[安全](security.md)），它管的是让 AI 在动手前停下来问你。

---

## 一键放行全部命令：`command-policy=all`

嫌一条条加白名单、一次次点头太烦，可以把一个项目整个放开：

```bash
gld set api command-policy=all       # 打开，会打出风险提示
gld set api command-policy=guarded   # 改回默认
```

打开后 AI 跑命令不再看白名单，装依赖、`rm -rf` 这类也不再停下来问你，`gh` 写操作、`ssh` 都放行。命令照旧以**你的账号**跑，
能读写你账号碰得到的一切，不只是项目目录。

还拦的只剩这几条：删 `.git` / `.github`（几乎从来不是想要的）、`workdir` 写到工作区外、`cmd` 形式里写管道和重定向
（那不是 shell，要用就 `argv: ["sh", "-c", "…"]`）、调用方自己塞环境变量、超时超过上限。

**AI 那边会被告知，要它转告你。**ChatGPT、Grok、Gemini、DeepSeek 这些网页自己不弹警告，所以 gld 在这几处写给 AI 看：

- 连上时的说明里，这个项目后面标着 `command-policy=all`；
- `list_workspaces`、`workspace_context` 回 `command_policy: "all"` 和一段 `risk`，要它进项目时先跟你说一声、动手前说清要跑什么；
- 某条命令要是按默认关卡会被拦，回包里多一个 `policy_bypassed`（哪条规则、为什么），要它把跑了什么告诉你。

本机这边：打开时 `gld set` 打出风险和怎么改回来；`gld ls` 在项目后面标「命令全放行」，`gld ls <项目>` 的"跑命令"一行写着 `all`。

GPT Actions 是另一条线路，默认仍走 guarded；要放开它用 `gld set api actions.command-policy=all`，风险相同，改回来写 `actions.command-policy=guarded`。它的 `exec_command` 回包同样带 `policy_bypassed`。风险见 [security.md](security.md#一键放行全部命令等于把账号交给-ai)。

---

## dev server 这类要一直开着的：`service_port`

AI 要起一个 dev server（`pnpm dev`、`vite` 这类开发时跑的本地网页服务），再拿浏览器或测试去连它时，`exec_command`
带上 `service_port`，填服务要听的端口。**这个参数只告诉 gld 去等哪个端口，不会替服务换端口**，端口还得写进命令本身：

```bash
# 命令行复现时这么写；AI 那边传的是同样的参数
gld tool call exec_command cmd='pnpm dev --port 5179 --strictPort' workdir=web service_port=5179
```

`--strictPort` 是 Vite 的参数：端口被占就报错退出，不自动换到下一个端口——不加的话它悄悄换到 5180，gld 还在等 5179。

回包里多一格 `service`。下面说的"回环地址"就是只有本机自己连得上的地址：127.0.0.1（IPv4）和 ::1（IPv6）。

- `ready`：回环地址上这个端口连得上，命令也还在跑。只连 TCP、不发请求：连得上说明在听，页面对不对是测试的事。
  回包顶层的 `command_summary` 会直说 `service is up` 或 `nothing answers on port … yet`。
- `listening_on`：哪几个回环地址答话。只有 `::1` 时 `note` 会提醒：Vite 默认就这样，连 127.0.0.1 的工具
  （`curl 127.0.0.1`、Playwright 的 `webServer.url`）会一直等不到，改用 `http://localhost:端口`，或给服务加 `--host 127.0.0.1`。
- `reachable_from_network`：`true` 是从本机的网卡地址也连得上，说明它听在所有网卡上（`--host`、`0.0.0.0`），同一网络里的
  机器都能访问。gld 不替它改，只说出来。`null` 是还没 ready，或者本机没联网、查不了。

和普通命令不一样的地方：

| | 普通命令 | 带 `service_port` |
| --- | --- | --- |
| 起之前 | 直接起 | 端口上已经有东西在听，就**什么都不起**，报 `PORT_IN_USE`；占着的是你这个客户端自己起的另一条服务时，报错的 `details.own_session_id` 就是它的 `session_id` |
| 这次调用等多久 | `yield_time_ms`，默认 1 秒 | 端口一答话就返回；没给 `yield_time_ms` 时最多等 30 秒 |
| `timeout_ms` | 默认 30 秒，最多 10 分钟 | 默认 30 分钟，最多 1 小时 |

**为什么端口必须空着：**已经有东西在听，就分不清待会儿答话的是这条命令还是别人——另一个 dev server、你手动起的、
gld 自己的端口。实测碰到过：排查时手动起的 Vite 一直占着端口，AI 以为答话的是自己刚起的那个。

**用完要停：**让 AI 调 `kill_session`。回包的 `command_summary` 写 `service stopped`，`command_ok` 是 `false`（因为它不是
自己退出的）——这是正常结局，不算失败；到 `timeout_ms` 停掉的也这样写。服务自己崩了才写 `command FAILED`。AI 忘了停的，
最多再占一小时端口；`gld daemon stop`、升级重启也会把它停掉（运行记录里是 `interrupted`）。`read_output` 每次都现查一遍端口，
`list_runs` 的 `service_port` 认得出哪条是服务。`check_command` 也收 `service_port`，但只是让超时上限按 1 小时判，不查端口有没有被占。

**`ready: false` 怎么办：**命令还在跑的，多半是还在编译，或者服务没用你给的端口——看输出里打印的地址，把端口写进命令
（见上面的 `--strictPort`）。命令已经退出的，看 `exit_code` 和 stderr。

**不管的：**不开端口的长命令（`tsc --watch` 这类）没有服务模式，仍是最多 10 分钟。就绪只到"端口连得上"，业务能不能用
（数据库连上没有、页面报不报错）要测试或浏览器去验。跑 E2E 也可以继续让测试框架自己起停服务（Playwright 的 `webServer`
加 `reuseExistingServer: true`），就绪和收尾都归它。

---

## 用浏览器验页面：单独配一个隔离的 Playwright MCP

服务起好之后，要让 AI 打开页面、点按钮、看 console 报错（浏览器开发者工具里"控制台"那一栏的报错）、截图，用的是
[本机 MCP 转发](#本机装好的-mcp-server)出去的 Playwright MCP（微软出的、让 AI 操作浏览器的 MCP server，npm 包
`@playwright/mcp`）。**给它单独配一条，别直接开你已经装的那个 `playwright`。**照着做：

1. 在 `~/.codex/config.toml` 里加一条。要写在 Codex 的配置里，因为 `~/.claude.json` 没有 `cwd` 这一项；没装 Codex 也照样
   建这个文件，gld 会读。**名字别和 `~/.claude.json` 里已有的重名**：重名时 gld 用那边的，这份隔离配置就白写了。

   ```toml
   [mcp_servers.browser]
   command = "npx"
   args = [
     "@playwright/mcp@latest",
     "--isolated",        # 浏览器配置只放内存：不存盘，不带任何登录状态
     "--headless",        # 不弹窗口
     "--allowed-origins", "http://localhost:*;http://127.0.0.1:*",   # 只开本机的页面
   ]
   cwd = ".cache/gld-browser"   # 相对主目录。页面能碰到的文件只限这里，截图、快照也存这里
   enabled = false              # 只给 gld 用，Codex 自己不加载它（gld 不看这个开关，只认 gld mcp on）
   disabled_tools = ["browser_run_code_unsafe"]   # 能以你的身份跑任意代码，必须关，见下
   ```

2. 建目录、试起一次、打开：

   ```bash
   mkdir -p ~/.cache/gld-browser      # 不先建，gld 进不了这个工作目录，server 起不来
   gld mcp test browser                # 应列出 24 个左右 browser_* 工具，最后一行"配置里不放的：browser_run_code_unsafe"
   gld mcp on browser
   ```

   这是开的第一个本机 MCP 的话，ChatGPT 要在连接器设置里刷新一次。它默认用本机装好的 Google Chrome（`--browser` 可换）。

AI 那边的流程：`exec_command` 带 `service_port` 起服务 → `call_mcp_tool server=browser tool=browser_navigate
arguments={"url":"http://127.0.0.1:5179/"}` → `browser_snapshot` 给出页面结构，每个元素带一个 `ref` 值 → 把这个值填进
`browser_click` 的 `target` 参数（0.0.83 起叫 `target`，更早的版本是 `element` 加 `ref`）→ `browser_console_messages` 看报错 →
`browser_take_screenshot`（图片直接回到对话里）→ 用完 `kill_session`。参数名跟着 Playwright MCP 的版本变，先用
`list_mcp_tools server=browser tool=browser_click` 看一眼再调，不然报 `Invalid arguments`。

**为什么不直接用已经装的那个：**
- gld 起本机 MCP 时工作目录是你的主目录，而 Playwright MCP 默认允许页面读到工作目录下的文件。2026-10-08 实测，不写 `cwd`
  时它报的允许范围就是整个主目录（`.ssh`、`.config` 里的都算），AI 经网页上一个文件框就能把它们传出去。
- 它自带一个 `browser_run_code_unsafe`，自己的说明写着"executes arbitrary JavaScript in the Playwright server process and is
  RCE-equivalent"：开着它，AI 能以你的身份跑任意代码，gld 的命令白名单、`confirm`、上面的 `cwd` 全都拦不住。
  `disabled_tools` 里写了它，gld 列工具时不给、AI 按名字直接调也拒。
- 不带 `--isolated` 的话浏览器配置会存盘，下次带着登录状态。

**以下是 D18-A 收口前的历史验证，不代表当前 HTTP 接入已开放。**
**实测（2026-10-08，Playwright MCP 0.0.83，经 gld 的 `/mcp`）：**打开服务模式起的页面、点按钮、读到 console 里的报错、
截图（PNG 直接回到对话里）都通；`https://example.com` 被拦（`ERR_BLOCKED_BY_CLIENT`），`file:///etc/hosts` 被拦，上传 `cwd`
以外的文件被拒。2026-10-18 在 `4a6d098` 上用同一个 Playwright MCP 版本复测一遍：经 `/mcp` 走 `list_mcp_tools`（24 个，没有 `browser_run_code_unsafe`）→ 起服务 → 打开页面 → 点按钮 → console 读到 `ReferenceError` → 截图，都通；按名字调 `browser_run_code_unsafe` 报 `MCP_TOOL_UNKNOWN`（审查 §34）。

**管不到的：**
- `--allowed-origins` 不是安全边界，Playwright 自己的说明写着它不管重定向；它防的是 AI 手滑打开外网。
- `browser_evaluate` 还在：它在页面里跑 JavaScript，受浏览器自己的沙箱和上面的 origin 限制，不在 Playwright 进程里。
- 这条 server 属于整台机器，不属于哪个项目；新授权要求显式 `machine_mcp` 服务能力，实际调用还要求 write。
  默认 [grant](#统一授权gld-grant)、URL 和 Actions 均不获得它；带 `machine_mcp` 和 write 的 grant 可经网络调用。
  它拿到的是守护进程的全部环境变量，不像项目命令那样扣掉像密钥的。
- 截图、快照存在 `cwd` 那个目录里，不在项目里，要留作证据得另存。截图不证明 console 没报错，要看 `browser_console_messages`。
- `@latest` 每次起都会去 npm 查一次新版本（要联网）；想固定版本就写成 `@playwright/mcp@0.0.83` 这样。新版本可能加新的
  危险工具，升级后跑一次 `gld mcp test browser` 看看工具表。

---

## 命令的输出能读多久，stdin 怎么关

**每条命令都留一份运行记录**（审查 D09）：`exec_command` 起的进程，结局和输出落在
`GLD_HOME/runs/<项目 id>/<session_id>/`，结束那一刻就记下，不等谁来读。所以下面这些情况
`read_output` 照样读得到，用的还是原来那个 `session:<id>:stdout`：

- 命令结束超过 5 分钟，或者被 `kill_session`、切 plan 模式停掉了；
- 守护进程重启过：`gld daemon stop` / `restart`、升级换二进制、机器重启、被 `kill -9`；
- 直连模式下是上一条 `gld tool call` 起的。

从记录读到的回包多三格：`source: "run_record"`、`pid`（命令的）、`started_by_gld_pid`（起它的那个
gld 进程的），其余字段和平时一样。它只是记录：**命令不会被重新接上，也不会被重跑**。`write_stdin`
报 `SESSION_CLOSED`；`kill_session` 不发信号，只如实说它怎样了。

**不知道 `session_id` 时用 `list_runs` 找**：换了对话、gld 重启过、当初没把 id 转述出来，都一样。
它列出**这个客户端自己**在这个项目里起过的命令，新的在前，每条给脱敏的命令、`termination_reason`、
退出码、起止时间、每个流写了多少字节，和能直接交给 `read_output` 的 `output_refs`；不带输出正文。

```bash
gld tool call list_runs status:='["running","unknown"]'     # 还在跑的、结局不明的
gld tool call list_runs started_within_minutes:=60 limit:=5  # 最近一小时的 5 条
```

- 每页默认 20 条、最多 64 条，`next_cursor` 原样交回 `cursor` 翻下一页。翻页中途又起了新命令，新的排在
  第一页前面，后面的页不重也不漏。翻页时 `status`、`started_within_minutes` 保持不变；改了条件就不带游标从头翻，
  带着旧游标换条件不会报错，只会给出另一组结果。
- 只看得到自己的：别的主体起的命令不列、也不算进 `total`。"自己"由稳定 CallerId 定义：入口、grant 与客户端主体参与隔离，
  OAuth 的 client_id 变化会得到新身份；Actions 还包含 workspace_id，因此同一个客户端跨项目不会混用会话。
  同一 token / URL grant 的多人使用仍是同一主体。名称、权限和凭据修订不进入身份键。
  本机操作员也没有运行记录的跨主体"管理员视图"；HTTP MCP 是否可接入以上面的阶段说明为准。
- 只读：不停命令、不发信号、不重跑。起它的 gld 已经不在、记录还停在 `running` 的，列出来是 `unknown`
  （和读输出时一样会写回记录）。
- 列出来不等于还能当任务证据：看 `workspace_writes_since_start`，`null`（gld 重启过）就要重跑。
- 列不到的：没落盘的命令（`kept_on_disk: false`）、结束超过 7 天的、`run.json` 读不出来的。64 条的配额是这个项目
  **所有主体共用**的，在下一次有人起命令时才清：清之前超出的照样列得出来；别人起得多，你的旧记录也会被挤掉。

重启之后看 `termination_reason`：

| `termination_reason` | 意思 | 下一步 |
| --- | --- | --- |
| `exited` / `timeout` / `killed` | 和平时一样，gld 亲眼看到的结局 | 照常 |
| `interrupted` | gld 退出时自己停掉的（先 TERM，1.5 秒不走再 KILL）：守护进程停了（不管命令是经服务还是 `gld tool call` 起的），或直连模式下命令行退出。`command_ok: false` | 它没跑完。会改东西的先核对做到了哪一步，再决定要不要重跑 |
| `unknown` | gld 没来得及记下结局就没了：被 `kill -9`、崩溃、断电。`command_ok: null` | 命令可能跑完了、失败了，**也可能还作为孤儿在跑**。看 `pid_in_use`：`false` 是那个进程组已经没了；`true` 是还有进程用着这个号——可能是它，也可能号已经给了别的程序，先 `pgrep -l -g <pid>` 看清楚再决定要不要手动停。gld 不替你杀 |

记录留多少、留多久：

- 每个流在盘上留最后 **1～2 MiB**（按 1 MiB 分段、只留最新两段）。偏移按整条流算，前面没留下的
  `read_output` 报 `dropped_bytes`，和读内存时一样。
- 每个项目留最近 **64 条已经结束**的，最长 **7 天**，起新命令时顺手清；每个 gld 进程第一次起命令时
  把所有项目扫一遍，删掉的项目也清。还在跑的不动。最坏一个项目占 64 × 2 流 × 2 MiB = 256 MiB。
- 输出**原样**存，不脱敏：命令打印了密钥，密钥就在盘上待到被清掉。目录 0700、文件 0600，
  和凭据在同一个数据目录里。
- 盘写不进去（满了、没权限）时命令照常跑，只是不留记录，结果里 `kept_on_disk: false`，这时只剩
  内存里那份（下面说的 5 分钟）。写到一半写不进去的，从记录读时 `warnings` 会说那个流从哪儿开始缺。
- 记录只数 gld 自己往工作区写过几次；编辑器、`git checkout` 这些 gld 以外的改动它不知道，任务验收
  那边按文件指纹查。从记录读到的 `workspace_writes_since_start` 是起跑到**现在**的次数，只有同一个 gld
  进程算得出来；gld 重启过就是 `null`，所以**重启前起的命令能读结局，但不能当任务验收证据**，要重跑。
  `run.json` 里的 `workspace_writes_during_run` 是起跑到结束的次数，给人看的。

**内存里那份还是 5 分钟、32 条**：从进程结束那一刻算起，和 `timeout_ms` 无关；每条会话的
stdout / stderr 各留最后 1 MiB；超了 32 条先收结束得最早的，还在跑的一条都不动。落了盘的会话，
过了这 5 分钟 `read_output` 就改从记录读，照样有输出，所以回包里 `kept_on_disk: true` 时
`expires_in_ms` / `retention_ms` 是 `null`——盘上那份按条数和天数清，没有固定的倒计时。
没落盘（`kept_on_disk: false`）的才是老样子：`expires_in_ms` 是还剩多久，`retention_ms` 是总共多久。

再拿一个 `session_id` 报 `SESSION_EXPIRED`，是内存和盘上都没了（超了 64 条或 7 天，或者当初就没写进盘）。
它表示输出取不回来，**不表示命令没执行、失败或可以安全重跑**，有副作用的命令必须先核对实际结果。
`SESSION_NOT_FOUND` 只表示当前主体找不到该引用，也可能是记录被清掉、服务重启前内存里的回收记录也没了，
或者主体不同，不能断言它从未存在。`details.reason` 说的是内存里那份怎么没的：

| `reason` | 意思 |
| --- | --- |
| `expired` | 内存保留期到了 |
| `evicted_over_quota` | 结束的会话太多，它是最早那条 |
| `terminated` | 被停掉了：`kill_session`、切到 plan 模式、项目被删掉、服务停了 |

（**另一个客户端**拿你的 `session_id` 来读，报的仍然是 `SESSION_NOT_FOUND`，运行记录也一样——
会话和记录都按"项目 + 谁在调"分，它连"有过这么一条"都不该知道。同一个客户端重连、守护进程重启
之后还是同一个主体，读得到自己的。）

**stdin 有三种状态**，`exec_command` 的 `stdin_mode` 说了算：

| `stdin_mode` | 什么时候是默认 | 行为 |
| --- | --- | --- |
| `close` | 没给 `stdin` | 起来就关。`cat`、`grep foo` 这种读标准输入的命令立刻拿到 EOF 正常结束，**不会挂到超时** |
| `once` | 给了 `stdin` | 写进去，然后关 |
| `interactive` | 给了 `tty: true` | 写进去，留着不关，后面用 `write_stdin` 接着喂 |

三种都在这次调用返回**之前**就安排好，所以 `yield_time_ms: 0`（起了就转后台）
也不会丢掉初始输入。

`tty: true` 是 `stdin_mode=interactive` 的老名字，它**不给命令一个终端**：底下
是管道，认 TTY 才肯工作的程序（`less`、要密码的 `ssh`、带颜色的 REPL）不会因为
它变得可用。结果里的 `pty` 永远是 `false`。

**真 PTY 不做**（2026-09-21 定）。要它就得引入平台相关的伪终端实现或第三方
依赖，而换来的能力很窄：需要终端才肯工作的程序大多有非交互开关（`--yes`、
`--no-color`、从环境变量读密码）。所以这里只保证一件事——`pty` 恒为 `false`，
**不会有哪个版本偷偷把它变成 `true`**，你可以照着这个前提写代码。

`write_stdin` 最多等 **5 秒**。管道缓冲是有限的（Linux 64 KiB，macOS 更小），
对面不读的话写满就卡住；到点报 `STDIN_WRITE_TIMEOUT`，并**说清写进去了多少
字节**（`details.bytes_written`）——"写了一半"和"一个字节都没写"，接下来该做的
事不一样。

### 命令行多长算太长

`cmd`（或 `argv` 拼起来）最长 **4000 字节**，超了不执行，报 `POLICY_REJECTED`、`details.reason: command_too_long`，消息里写着这条有多少字节。
中文一个字占 3 字节，emoji 占 4 字节，一段 1500 字的中文就超了。别把几千字节的脚本塞进 `python3 -c`：

- 脚本：先 `apply_patch` 存成项目里的文件，再 `exec_command argv=["python3","scripts/x.py"]`。
- 数据：用 `exec_command` 的 `stdin` 喂，比如 `argv=["python3","scripts/x.py"]` 加 `stdin="<数据>"`。

回包里的 `command` 只是回显给人看的，超过 2048 字节会截短、末尾带 `... [truncated]`；`command_bytes`
是原文多少字节，`command_truncated` 说截没截。截的只是回显，真正执行的是完整命令。`check_command` 也一样，
所以拿超长命令去预检，回包不会跟着变大。

## 参数名写错了会被拒，不会按默认值跑

工具只收自己 schema 里写了的参数。多给一个，这次调用直接报
`INVALID_ARGUMENT`，**什么都不做**：

```text
exec_command cmd="cargo build" timeout=600000
→ INVALID_ARGUMENT
  exec_command does not take timeout. It takes: argv, cmd, confirm, cwd,
  filesystem_scope, max_output_bytes, reason, service_port, stdin,
  stdin_mode, timeout_ms, tty, workdir, yield_time_ms
  details.unknown_arguments = ["timeout"]
  details.executed = false
```

超时参数叫 `timeout_ms`。以前写成 `timeout` 这条调用会**成功**，用默认的
30 秒跑——你以为给了 10 分钟，命令在第 30 秒被杀掉，返回值里没有一个字提过
那个 `timeout` 被扔了。看着像"这条命令莫名其妙超时"，实际是参数根本没生效。
这类错误最难查，因为它长得像成功。

两个例外：

- **`env` 另有说法。**报的是"服务端不让调用方设环境变量"，而不是"没有这个
  参数"——它不是拼错了，是被策略挡的，这两句话的下一步不一样。
- **下划线开头的键**（`_host_session_key`）是服务端自己往参数里塞的，本来就不
  在 schema 里，不拒。

预检收的参数和真跑的一样。`patch_check` 现在也收 `confirm` 和
`notebook_edits`：想先试一遍那次带确认的 workflow 改动，就得能把 `confirm`
一起传进去，否则预检回答的是另一个问题。只有 `dry_run` 不收——那是
`patch_check` 自己定死的 `true`，收进来只会让人以为能关掉。

---

## 找文件、搜内容的 glob：按工作区根算

`list_files` 的 `patterns` / `exclude_patterns` 和 `search_text` 的 `include_globs` / `exclude_globs`
用同一套 glob，**比的是工作区根下的相对路径，不是 `path`**：

```text
search_text path=crates include_globs=["**/tests/*.rs"]
```

- `**/` 匹配零到多层目录：上面这条能命中 `crates/core/tests/x.rs`，也能命中根下的 `tests/x.rs`。
- 在 `path=crates` 底下写 `exec.rs` 什么都匹配不到，要写 `**/exec.rs` 或带上前缀的 `crates/**/exec.rs`。
- `*` 会跨 `/`：`tests/*.rs` 也能命中 `tests/a/b.rs`（glob crate 的默认行为，原有如此）。
- 模式以目录名结尾时，目录下的文件都算命中：`**/foo` 能命中 `a/foo/b.txt`；include 和 exclude 同一套规则。
- `exclude_patterns` / `exclude_globs` 同一套规则，命中的从结果里去掉。
- `node_modules`、`target`、`dist` 这类名字的目录在遍历时就整棵跳过，到不了 glob；给它们写 exclude 没有效果。

## 一次读几段：`read_file` 的 `ranges`

要看好几个文件、或者同一个文件的几段，一次调用就行，别一个文件调一次，也别绕去 `python3 -c` 读：

```text
read_file ranges=[{"path": "src/a.rs", "start_line": 10, "end_line": 80}, {"path": "src/b.rs"}]
```

- 每一项按一次单独的 `read_file` 读（同样的 `max_bytes`），结果按顺序放在 `results` 里，各带自己的 `version`。
- 一项读不了（不存在、在 Workspace 外面）只在那一项里报 `ok: false`，别的照常给。
- 最多 20 项、加起来最多 256 KiB；读满了，后面的项标 `skipped: true`，分开再读。
- 给了 `ranges` 就别再给顶层的 `path` / `start_line` / `end_line`，两种一起给报 `INVALID_ARGUMENT`。

## 读文件：一行比 `max_bytes` 还长的时候

`read_file` 按行翻页：拿返回的 `next_start_line` 再调一次，直到它变成 `null`。
**只有一种情况这样翻会丢字节**——某一行本身就比 `max_bytes` 长。这时这一页只
给了这行的前半截，`next_start_line` 指向下一行，中间那段谁都没读到。

压缩过的 JS、一行导出的 JSON 就长这样。以前只有一句 warning 说"剩下的跳过
了"，没有任何办法把它捞回来；翻到文件末尾 `next_start_line` 变成 `null`，
看着就像全读完了。

现在这一页会多给两个字段：

```text
read_file path=bundle.js max_bytes=32768
→ next_start_line  = 2          ← 按行翻页会跳到下一行
  skipped_bytes    = 199901     ← 跳过这么多字节
  next_start_byte  = 32768      ← 想读它们，从这个字节接着读
```

```text
read_file path=bundle.js start_byte=32768
→ read_mode = "bytes"
  content   = …（接上的那一段）
  next_start_byte = 65536       ← null 表示读到文件尾了
```

给了 `start_byte` 就是**按字节读**：不数行，所以 `start_line`、`total_lines`
这些一律是 `null`——不是 0，是"没算"。要数行就得从文件头再扫一遍，而这个入口
存在的理由正是不去扫。

两个常见报错：

- `start_byte 落在一个字符中间`：UTF-8 里一个汉字 3 个字节，自己算的偏移容易
  切在中间。用上一次返回的 `next_start_byte`，它一定在边界上。
- `start_byte 超过文件末尾`：文件在这期间被改短了，重新读一次头。

平常读代码用不上这个参数：`skipped_bytes` 是 0、`next_start_byte` 是 `null`
就说明按行翻页没丢东西。

---

## 文件版本：别让补丁盖掉别人的改动

`read_file` 和 `patch_check` 会回一个 `version`，`apply_patch` 收
`expected_versions`。AI 改文件的正常流程因此是：

```text
read_file notes.md            → version "412-18d6b0…"
（照着读到的内容做补丁）
apply_patch patch=… expected_versions={"notes.md": "412-18d6b0…"}
```

中间要是有人（你在编辑器里、另一个 AI 会话、`git checkout`）写过这个文件，
这次补丁会被拒，报 `FILE_VERSION_CONFLICT`，**一个字节都不落盘**。没有这道
门的时候，AI 会拿着已经过期的内容把你的改动无声盖掉——它自己也不知道。

新建文件的前置条件写成 `null`，意思是"这个路径上应当什么都没有"。

**接着改同一个文件**，用上一次 `apply_patch` 回包 `file_versions` 里的新版本号。忘了换、还带着自己改之前的那个，
gld 不拒：从那个版本到现在只有**你自己经 gld 的写入**时，照常落盘，`warnings` 里说一句。中间别人写过
（换了调用方）、gld 之外有人改过、gld 重启过（这份记录只在内存里），照旧报 `FILE_VERSION_CONFLICT`。
这条是照记录加的：记下来的 9 次版本冲突全是 AI 自己几分钟前刚改过同一个文件。

`version` 是**文件大小 + 修改时间**，不是内容 hash。`read_file` 是流式的，
读 2 GB 文件的前 200 行不必碰后面；要算 hash 就得每次把整个文件读一遍。
代价：文件从备份恢复、或者连时间戳一起复制过来，内容没变也会报成变了——
虚惊一场。反过来，内容被等长替换且修改时间被保留时也可能漏检，因此不能把这个版本令牌
称为内容身份或强 CAS；验收证据应另外绑定被测内容的摘要。

**Linux 上还有一种漏检**：文件时间戳按内核时钟节拍走，不是纳秒。Debian 13（内核 6.12，`CONFIG_HZ=250`）
上 4 毫秒一格，同一格里的两次等长写入，版本号一模一样（2026-10-18 在一台 Debian 13 服务器上实测，审查 §33）。
AI 和人交替改同一个文件，间隔都远大于 4 毫秒，碰不上；一个脚本在几毫秒里连改好几遍才会。Mac（APFS）的时间戳记到纳秒，同一条测试在 Mac 上没挂过；没在 Mac 上专门测过最小间隔。
版本号格式没为它改：它必须和 ccnm 的 `version_of` 一字不差，要改得两边一起改。

### 三道门，和它们各自管不到的地方

| 门 | 管什么 | 管不到什么 |
| --- | --- | --- |
| `expected_versions` | 你读文件到提交补丁之间，别人写过它 | 调用方不传就没有这道门（它是可选参数，不传时行为和以前一样） |
| 落盘前复核（自动，不用传任何参数） | 这一次调用里，算完补丁到写下去之间文件变了 | 复核到 rename 之间仍有竞态窗口；不承诺跨编辑器的原子 CAS |
| 工作区写协调（自动） | 同进程共用写锁；同一 `GLD_HOME` 下的 gld 进程还经文件锁协调 | 不同 `GLD_HOME`、编辑器等未参与的写者；命令转后台之后也不持续持锁 |

**这不是跨编辑器的强 CAS。** 三道门合起来把窗口压到很小，并且任何一道发现
不对都是拒绝、不是覆盖；但操作系统层面没有"比对通过就锁住直到我写完"这种
东西，另一个进程仍然可能刚好插在最后那几微秒里。要真正互斥，得让写方都走
同一个 gld。

---

## 补丁对不上：报错里有什么，日志里留了什么

AI 的补丁对不上时，gld **一个字节都不写**（报错里 `files_changed: false`），把每个对不上的地方
列在 `details.diagnostics` 里，AI 照着重读、重做那一段就行。你这边想知道它为什么老失败，看日志：

```bash
# 最近几次补丁失败，各是什么原因（每次失败一行）
grep '\[patch\]' ~/.config/gld/logs/hub/mcp-requests.log

# 攒了一阵之后，数"差在哪"各有几次
grep -ho '"near_miss":{[^}]*}' ~/.config/gld/harness/workspaces/*/operations.jsonl | grep -o '"kind":"[a-z_]*"' | sort | uniq -c | sort -rn

# 数原因码。别写成 [a-z_]：notebook_not_utf8 带数字，会被漏掉
grep -ho '"reason_code":"[a-z0-9_]*"' ~/.config/gld/harness/workspaces/*/operations.jsonl | sort | uniq -c | sort -rn
```

`[patch]` 那一行长这样：

```text
[patch] id=1 tool=apply_patch operation_id=a9cba8eac4334a0c925119503d4a75d6 code=PATCH_FAILED reasons=context_drifted:trailing_whitespace
```

`reasons` 是每个对不上的地方一条，用逗号隔开：冒号前是原因码（`reason_code`），冒号后是"差在哪"
（`near_miss`，算了的才有）。补丁本身就坏了、没走到逐段比对的，只有一个原因码。

0.9.0 起才记；更早的补丁失败在 operations 里只有 `error_code`。

### 原因码和下一步

| `reason_code` | 意思 | 下一步 |
| --- | --- | --- |
| `context_not_found` | 这一段的上下文在文件里哪儿都找不到 | 重读文件，照现在的内容重写这一段 |
| `context_drifted` | 上下文的第一行还在，后面对不上：文件改过，或者 AI 拿的是旧内容 | 按诊断里的 `suggested_read_range` 重读那一段再改 |
| `context_out_of_order` | 上下文在文件里，但在上一段的前面 | 同一个文件的几段按文件里的先后顺序写 |
| `context_ambiguous`（错误码 `PATCH_AMBIGUOUS`） | 会删改行的一段，没写行号也没写锚点，上下文对得上好几处。gld 不猜，挑错一处就是改错地方 | 多带几行上下文，或者写成 `@@ -行号,行数 @@` |
| `anchor_not_found` | `@@ 某一行` 写的那一行找不到 | 换一行确实存在的当锚点 |
| `file_not_found`（错误码 `NOT_FOUND`） | 要改的文件不存在 | 新建文件用 `*** Add File:` |
| `file_already_exists` | `*** Add File:` 的文件已经在了。Add 只新建，不覆盖 | 改用 `*** Update File:` |
| `deleted_earlier_in_patch` | 同一个补丁前面删了它，后面又去改 | 删了重建用 Add |
| `file_changed_since_read`（错误码 `FILE_VERSION_CONFLICT`） | 读它之后文件被写过，见[文件版本](#文件版本别让补丁盖掉别人的改动)。算完补丁、写下去之前那一刻才发现变了的（落盘前复核），错误码一样但没有原因码，`[patch]` 行里是 `reasons=-` | 重读再改 |
| `hunk_count_mismatch` | `@@ -a,b @@` 里的 b 和这一段实际的旧行数（上下文加删除行）对不上 | 改对数字，或者写成不带数字的 `@@` |
| `envelope_not_closed` | 有 `*** Begin Patch` 没有 `*** End Patch`，补丁可能半路被截断了 | 整个补丁重发 |
| `unsupported_directive` | 用了 gld 不支持的 `***` 指令，比如 `*** Move to:` | 只用 Add / Update / Delete；挪文件就删了再建 |
| `no_file_headers` | 一个文件头都没认出来，报错消息只有一句 `No files were modified.` | 检查补丁格式 |
| `file_unreadable` | 读不出要改的文件：没权限，或者它不是 UTF-8 文本（二进制文件、GBK 编码的文件） | 补丁只改 UTF-8 文本。这类文件让 AI 用项目里的命令处理，或者你自己改 |
| `backup_unreadable`、`staging_failed`、`write_failed_rolled_back` | 写盘时出错（权限、磁盘满），补丁本身没问题 | 看报错消息里的系统错误。`write_failed_rolled_back` 已经全部回滚 |
| `notebook_edit_failed`、`notebook_not_utf8` | notebook 的 cell 编辑没成 | 看报错消息 |

还有两种情况不在上表：

- 回滚也没做完的，错误码是 `PATCH_ROLLBACK_INCOMPLETE`：项目里有文件可能已经是补丁改过的样子。
  先去看报错里点名的文件，别直接重试。
- 同一个文件前一段失败了，后面几段不再检查（它们要看见前一段的结果才判得准），列在 `details.not_checked`，
  原因是 `earlier_failure_in_same_file`。这些段**不算通过**。

`hunk_index` 从 0 数；报错消息里写的 `hunk #1` 是从 1 数的，说的是同一段。

### 差在哪：`near_miss`

gld 比对上下文是**逐字**的，差一个行尾空格也算对不上。`context_not_found` 和 `context_drifted` 这两种，
gld 会放宽规则再找一次，结果写在那条诊断的 `near_miss` 里。它只是说明，**gld 不会按放宽的结果替你打上补丁**，
补丁照样被拒。

| `kind` | 意思 |
| --- | --- |
| `trailing_whitespace` | 去掉行尾空白，整段就对上了 |
| `indentation` | 再去掉行首空白才对上：缩进不一样，或者 tab 和空格混着用 |
| `punctuation` | 再把花引号 `“ ” ‘ ’`、长短破折号、不换行空格这类换成普通字符才对上 |
| `partial` | 放宽了也对不上，内容确实不一样 |

前三种带 `start_line`、`end_line`，是对上的那一处在文件里的行号。`partial` 带的是最像的那一处：
`matched_lines` / `compared_lines` 是对上几行、一共比了几行（空行不算，空行到处都对得上），
`start_line` 是那一处从文件第几行开始，`first_differing_line` 是这一段的旧内容（上下文加删除行）
从第几行开始不一样。一行都对不上时 `start_line` 是 `null`。

文件很大、这一段又很长（文件行数 × 这一段的行数超过 200 万）时不算，`near_miss` 不出现。

**数这个是为了什么：**前三种占得多，说明模型其实写对了，是 gld 比得太严，该让比对放宽；`partial` 占得多，
说明补丁真写错了，或者文件在 AI 读过之后变了，放宽比对也救不了。

### 日志里记了什么，没记什么

| 在哪 | 记什么 |
| --- | --- |
| 请求日志 `logs/hub/mcp-requests.log`；每个项目自己那份 `logs/<项目 id>/mcp-requests.log` 也有，时间后面多一个 `[hub]` | 失败时一行 `[patch]`：工具名、`operation_id`、错误码、`reasons`。成功的不记 |
| `harness/workspaces/<哈希>/operations.jsonl` | 每次 `apply_patch` / `patch_check` 一行，`result_summary.patch` 里有补丁写法（`codex` 或 `unified`；只有 notebook 编辑时是 `none`）和字节数，成功的也记，才算得出失败率。失败时再加原因码、对不上几处，以及每处的文件、第几段、行号、`near_miss`、版本号 |

**补丁正文、文件内容、报错消息、原文摘录（`actual_excerpt`）都不记。**operations 的记录会经
`task_manage` 的 `operation_log` 回给 AI，规矩是只记码不记内容。代价是：日志能告诉你差在哪一类、
哪个文件第几行，但复现不了当时那个补丁。

拿 `[patch]` 行里的 `operation_id` 找完整记录：

```bash
grep -h a9cba8eac4334a0c925119503d4a75d6 ~/.config/gld/harness/workspaces/*/operations.jsonl
```

容易踩的几处：

- **请求日志每行开头是 UTC 时间**（`2026-10-18T02:05:54Z`，本机 +9 区就加 9 小时）。这之前的版本没有，
  老日志里要知道时间，用 `operation_id` 到 operations.jsonl 里看 `created_at`（毫秒时间戳）。
- **请求日志超过 4 MiB 就轮转，只留一代**（见[日志有多大](daemon.md#日志有多大)），早一点的 `[patch]` 行会没了。
  operations.jsonl 不轮转，数长期分布用它。
- **`gld tool call` 调的补丁不出 `[patch]` 行**：那一行只在 MCP 的 HTTP 入口记，operations 照记。
  拿命令行试的时候别以为是没记上。

---

## Jupyter notebook：按 cell 读，按 cell 改

`.ipynb` 是一份 JSON，一个带输出的 notebook 几万行很常见。AI 拿着那份 JSON
手搓补丁，改对的概率很低。所以有两个专门的入口：

```text
read_notebook path=analysis.ipynb        每个 cell 一段，带 id、类型和输出
apply_patch notebook_edits=[{path, cells:[{cell_id, new_source}]}]
```

`cell_id` 就是 `read_notebook` 显示的那个。没有 id 的老 notebook（nbformat
4.5 之前）用 `cell-0`、`cell-1` 这样的序号，和 Claude Code 的规则一样。

`edit_mode` 三种：`replace`（默认）、`insert`（插在 `cell_id` 之后，不给
`cell_id` 就插在最前面）、`delete`。**替换一个代码 cell 会清空它的输出**——
旧输出配新代码是骗人的。

### 三件要知道的事

**`read_file` 没变。**对 `.ipynb` 它照旧返回磁盘上那份 JSON。已经有人照着那段
文本用普通补丁改 notebook，换成 cell 视图等于让那些补丁全部失效。两个入口
并存，各用各的。

**cell 编辑和普通补丁在同一次事务里。**一次 `apply_patch` 可以既改几个源文件
又改 notebook 的 cell，任何一处失败全都不落盘。版本前置条件（上一节）一样管着
notebook。

**输出里的图片不会发给 AI**，只标注"有一张 image/png，大约多少字节"。gld 的
工具结果是单块的，发不了图文交错。经服务连远端 ccnm 项目时那边会发图片——
同一个模型在两种成员上看到的 notebook 因此略有不同，这是已知差异。

## 把活委派给本机 Agent：`agent_manage`

AI 可以把一段说得清楚的活交给你本机装的编码 Agent（Codex、Claude Code……）去做，自己等 recap、审改动。
默认关着，要按项目打开：

```bash
gld set api agent-delegation=ask    # 每次要你在本机点头；auto 是直接起，off 是关（默认）
gld set api agent-approval=self      # Agent 自行判断、自行批准；all（默认）是一键批准它做任何操作
gld set api agents=codex,claude       # AI 只能委派给这几家（填你有订阅、登过录的）；不设就是全部档案
gld agent ls                         # 发起了哪些、哪些在等你放行、哪些在等审核
gld agent approve 3f2a               # 放行（任务 id 给前 4 位以上就行）；deny 拒掉，stop 停掉
gld agent approve 3f2a --agent claude --effort high   # 放行时换 Agent、模型（--model）、推理强度
gld agent dismiss 3f2a --note "已检查项目和进程"      # 解除未知结局造成的委派阻塞（--note 可省）
```

一次委派是这样走的：

1. AI 调 `agent_manage action=start agent=codex prompt=…`（可以带 `brief` 写背景和验收标准，`model`、`effort` 提议模型和推理强度）。
   ask 档停在"等你放行"：`gld agent show` 看它提议了哪家、什么模型和强度、做什么，照着放行，或者用 `--agent`、`--model`、`--effort`
   当场改。换了 Agent 就用新那家的默认模型和强度，除非一起改；改了什么记进任务的 `approval_changes`，AI 等结果时看得到。
   你换谁都行，不受 `agents` 名单限制（那份名单管的是 AI 能选谁）。
2. gld 先把任务记为 `dispatching`（派发中），存下 `dispatched_at_ms`（派发时间，毫秒），再在项目目录里用命令行起这个 Agent 的无交互模式。
   如果连派发记录都写不下，回 `AGENT_STATE_UNAVAILABLE`，Agent 不会启动，可以重试放行。auto 档用同一个 `client_request_id`
   重试只会取回仍在等放行的原任务，不会自动启动；用本机的 `gld agent approve` 接着跑。放权按项目的 `agent-approval`（见下面
   [能用哪些 Agent、怎么放权](#能用哪些-agent怎么放权)）：默认 `all` 用它"全放开"的参数，**能动你账号能动的一切**，
   不只是项目目录；`self` 用它自己的自动审批模式。gld 在提示后面加一段：交接目录在哪、结尾写四段 recap、别 git commit。
3. 派发中和在跑时，gld 对这个项目的 `apply_patch`、`exec_command` 回 `AGENT_TASK_RUNNING`，同一个项目同时只许一个委派。
   派发中可以用 `gld agent stop` 叫停：进程还没开始起就不再启动，任务记为 `stopped`；正好在起进程时叫停，会等它起来后立即停掉，同样记为 `stopped`，Agent 可能已经跑了极短的一会儿。
   总时长默认 30 分钟（最长 2 小时），5 分钟没有任何输出按卡住停掉。
4. 跑完进入"等审核"：AI 自己看这次的 diff、跑测试，再 `action=review verdict=accept|reject`。
   **Agent 说"测试都过了"不算数**，验收照旧只认 gld 跑的命令（[任务怎么收尾](#任务怎么收尾带证据才算-completed)）。

| 委派状态 | 怎么做 |
| --- | --- |
| `waiting_local_approval`（等你放行） | 在本机用 `gld agent approve` 放行，或用 `gld agent deny` 拒绝。 |
| `dispatching`（派发中）、`running`（在跑） | 用 `agent_manage action=wait` 等结果，不用再放行。 |
| `awaiting_review`（等审核） | 检查改动、跑测试，再给审核结论。 |
| `unknown`（结局不知道） | 起它的 gld 已中断，Agent 可能仍在跑。不要重起同一工作；先在本机检查项目和进程，再用 `gld agent dismiss <id>`。 |

有派发时间、还没处理的 `unknown` 任务会挡住这个项目的新委派和放行，也不能用 `agent_manage action=review` 审掉。
用原请求 ID 重试只会取回原任务，不会再起进程；没有派发时间的旧记录仍可审核，不挡新委派。
`dismiss` 把结局未知的任务记为 `rejected`，把检查意见写到交接目录的 `review.md`；交接目录不在时只改本机记录。
如果无法访问交接目录或写入意见，`dismiss` 会报 `AGENT_HANDOFF_UNAVAILABLE`，任务仍是 `unknown`；修好后可以重试。
它不会停止进程。
MCP 没有 dismiss 动作；但本机命令行区分不了人和 AI，任何能运行 `gld` 的本机进程（包括 `exec_command` 和委派 Agent）也能执行 dismiss。

重试同一次 `agent_manage action=start` 时，带上原来的 `client_request_id`。同一个项目里，同一个调用方用同一个 ID 和同样的参数重试，
只会拿到原任务，并发提交也一样。提示只比较去掉首尾空白后的文字；模型、推理强度和超时按你提交的值比较，没填的字段不会受档案默认值变化影响。
请求内容变了就换一个 ID；没有保存请求摘要的旧任务仍按原 ID 返回。不带 ID 的请求每次都按新的委派处理。

| 报错 | 怎么做 |
| --- | --- |
| `AGENT_REQUEST_CONFLICT` | 这个 ID 已用于不同内容，没有创建新任务。重试请用原参数；要发起不同的委派就换一个 ID。 |
| `AGENT_TASK_UNKNOWN` | 委派结局未知，Agent 可能仍在跑。按报错里的任务 ID 先在本机检查项目和进程，再执行 `gld agent dismiss <id>`。 |

### 交回审核时，AI 拿到什么

| 字段 | 是什么 |
| --- | --- |
| `recap`、`report` | Agent 最后一条消息（最多 32 KB）；它写在交接目录的详细报告（有的话，最多 64 KB） |
| `changed_files`、`file_stats` | 改了哪些文件；`file_stats` 每个文件一项：增删几行（二进制是 `null`），和它在完整 diff 里从第几个字节起、多长（`diff_offset`、`diff_bytes`） |
| `diff` | **这次任务自己的 diff**，不超过 64 KB 时整份附上。超过的不附（`null`），`diff_truncated` 为真、`diff_next_offset` 为 0：照 `file_stats` 挑文件读，见下面的 `action=diff` |
| `before_tree`、`after_tree` | 跑前、跑后把整个工作区写成的两棵 git 树；在项目里 `git diff <before_tree> <after_tree>` 就是这份 diff |
| `head_moved` | 为真说明 Agent 被叮嘱别提交，还是提交了。改动照样在 diff 里 |

diff 超过 64 KB 时不附，是因为文件按路径排序，生成的数据常排在代码前面：两轮实测（[审查 §50、§54](reviews/2026-09-23-lifecycle-and-docs-audit.md)）
附上的第一页全是 CSV，一次回包 143 KB，对审代码没用。`review` 的回包也不带 diff；要再看用 `status`，或者下面的 `action=diff`。

给 AI 的回包里没有提示原文，也没有发起人、进程号、项目哈希这些 gld 本机记账的字段：提示是 AI 自己写的，每次原样回去最多 2 KB、
线上还要翻倍；`action=list` 里留着前 200 字，够它认出是哪个任务。

你在本机 `gld agent show` 看到的比 AI 多：提示、这些记账字段都有；diff 超过 64 KB 时照样打出前 64 KB，再告诉你全文在哪个文件。

### diff 太长怎么读：`action=diff`

- **从头翻**：`action=diff task_id=…`（`offset` 不给就是 0），每页最多 64 KB、截在整行上；再按每页回的 `next_offset`
  往下读，读到它是 `null` 为止。
- **只看一个文件**：`action=diff task_id=… path=<file_stats 里的路径>`，从这个文件那一段的开头读到结尾，比一页长照样分页
  （下一页带同一个 `path`）。生成的数据按路径排在代码前面时，先读代码不用先翻完数据。
- **只瞄一眼开头**：加 `max_bytes=4096`（最小 1 KB、最大也是默认 64 KB，给小了按 1 KB 算），一页就只有这么多，照样截在整行上。
  看一个大数据文件的格式，开头几百字节就够，不用收一整页。

`offset` 一直是**整份 diff 里的字节位置**，给了 `path` 也一样，不是从这个文件开头数。所以不给 `offset` 时，带 `path` 是从这个
文件的 `diff_offset` 读起；接着读就照抄每页回的 `next_offset`，不用自己算。

读不了时的报错：

| 报错 | 什么时候 |
| --- | --- |
| `INVALID_ARGUMENT` | offset 超过总长，或者不在 `path` 那个文件那一段里；`path` 不是这次改了的文件 |
| `AGENT_TASK_STATE` | 任务还没跑完 |
| `AGENT_DIFF_UNAVAILABLE` | 任务没跑过（被拒、过期）；项目不是 git 仓库，没算出 diff；早于记文件位置的旧任务用了 `path`（改用 offset 读） |

### 这份 diff 是怎么算出来的

跑之前、跑完各把整个工作区写成一棵 git 树，两棵一比。所以之前没提交的改动、没跟踪的文件不会混进来——`git_diff` 跟 HEAD 比
就会混（上一轮委派没提交时撞过）。

记树用的是任务目录里的临时 index，不碰你自己的暂存区和工作区；代价是往仓库的对象库里写了没人引用的对象，过期后 `git gc`
会清掉。树被清掉后 `git diff <before_tree> <after_tree>` 会报 `bad object`，不要紧：diff 全文另存在任务记录里
（`gld agent show` 截断时会打出它在哪）。

### 能用哪些 Agent、怎么放权

两个开关分开管：`agent-delegation` 管**谁来放行**（`ask` 每次你在本机点头，`auto` AI 直接起），`agent-approval` 管
**放行以后 Agent 能做多少**：

| `agent-approval` | 意思 |
| --- | --- |
| `all`（默认） | 一键批准 Agent 做任何操作：用这家"全放开"的参数，不进沙箱、不停下来问 |
| `self` | Agent 自行判断、自行批准：用这家自己的自动审批模式，它的分类器或审查模型放行安全的、拦下有风险的，拦下的它换办法接着干，不会卡住等人。没有这一档的 Agent 起不来（`AGENT_APPROVAL_UNSUPPORTED`），**不会退回全放开** |

`self` 不是安全边界：分类器会看走眼，它判成"安全"的命令照样以你的账号跑。AI 用 `action=agents` 能看到当前是哪一档、
每家有没有 `self`（`self_approval`）；任务记录和 `gld agent show` 里写着这次按哪一档跑的。

**只给 AI 看你有订阅的几家：**`gld set <项目> agents=codex,claude`。gld 查得出装没装，查不准订阅和登录（装了却没登录的，委派出去才报错、
还可能花掉时间），所以名单由你来列。列了以后 `action=agents` 只列这几家，起别的回 `AGENT_NOT_ALLOWED`；名单里写了却没有档案的，
`action=agents` 的 `listed_without_profile` 里会列出来（多半是名字写错）。`agents=` 清空就是全部档案。`gld ls <项目>` 的"可委派的 Agent"一行写着现在的名单。

内置档案的参数都在本机 `--help` 或安装包的参数定义里核过，但**真跑过的只有 Codex**，别的还没花额度跑过，第一次用先拿临时项目试：

| Agent | 档案名 | `all` 用的参数 | `self` 用的参数 | 要知道的 |
| --- | --- | --- | --- | --- |
| Codex | `codex` | `--dangerously-bypass-approvals-and-sandbox` | `--approve-for-me`（审查模型自动批或拒，工作区可写的沙箱） | 真跑过 |
| Claude Code | `claude` | `--dangerously-skip-permissions` | `--permission-mode auto --permission-prompts none` | 按官方文档，auto 模式要较新的模型（Opus / Sonnet 4.6 以上），Team / Enterprise 管理员能关掉 |
| Qwen Code | `qwen` | `--yolo` | `--approval-mode auto` | 这两个参数 0.19.12 的顶层帮助里不显示，参数定义里有 |
| Antigravity | `agy` | `--dangerously-skip-permissions` | 没有（本机 1.1.28 的 `--mode` 只有 accept-edits、plan） | 已知打印完结果进程不退（官方 issue #1313），会拖到总时长被停、记成 `timeout`，结果照样取得到 |
| Pi | `pi` | 本来就没有审批 | 没有 | |
| Kimi Code | `kimi` | `-p` 本身就是全放开 | 没有（`-p` 下加 `--auto` / `--yolo` 会报错） | 本机 0.29.1 比最新的 2.x 旧很多，升级后参数可能变 |

**模型和推理强度：**不设就用这家自己配置里的（比如 `~/.codex/config.toml` 的 `model`、`model_reasoning_effort`）。
AI 发起时可以提议（`action=start … model=… effort=…`），`action=agents` 里每家写着默认值、能不能选（`model_choice`、`effort_choice`）、
强度能取哪些值（`efforts`）。提议了这家没有的参数、或者取值不在列表里，起之前就回 `INVALID_ARGUMENT`，不白花额度。
想换某一家的默认，在 `agents.toml` 里只写这两项就行，不写 `command` 就是在内置档案上改：

```toml
[agents.codex]
model = "gpt-5.4"
effort = "high"
```

| Agent | 模型参数 | 推理强度参数 | 强度能取的值 |
| --- | --- | --- | --- |
| Codex | `-m` | `-c model_reasoning_effort=…` | 帮助里没列，gld 不核对，写错了 Codex 自己报错 |
| Claude Code | `--model` | `--effort` | low、medium、high、xhigh、max |
| Antigravity | `--model` | `--effort` | low、medium、high |
| Pi | `--model` | `--thinking` | off、minimal、low、medium、high、xhigh |
| Qwen Code、Kimi Code | `-m` | 没有 | |

**别的 Agent 在数据目录的 `agents.toml` 里加**（同名的会整条换掉内置的）。写坏了 `action=agents` 会报出哪一行；字段的意思见
[RFC-0009 第 4.1 节](rfc/0009-agent-delegation.md#41-agent-档案一张配置表)。下面三家本机没装，是照官方文档写的，**没跑过**，
用之前先拿它的 `--help` 对一下：

```toml
# OpenCode：没有"自行判断"那一档；--auto 批准所有没被显式 deny 的请求。stdout 会打出每一段文字，不只最后一条。
[agents.opencode]
command = ["opencode", "run", "--auto", "--dir", "{workdir}", "{prompt}"]
result = { from = "stdout" }

# Qoder CLI：self 用它的两阶段分类器。不在它信任的目录里时，非默认模式会悄悄退回默认（--yolo 失效），先在交互模式里信任项目目录。
[agents.qoder]
command = ["qodercli", "-p", "{prompt}", "-w", "{workdir}", "--yolo"]
self_command = ["qodercli", "-p", "{prompt}", "-w", "{workdir}", "--permission-mode", "auto"]
result = { from = "stdout" }

# DeepSeek Harness（dsh，官方还在 developer preview）：全放开没有命令行参数，要先在 dsh 的 headless 配置里把预设设成
# danger-full-access；它只认环境变量里的 key，变量名按 dsh 文档写进 env_pass（gld 默认去掉名字像密钥的变量）。
[agents.dsh]
command = ["dsh", "--profile", "headless", "-"]
result = { from = "stdout" }
env_pass = ["DEEPSEEK_API_KEY"]
```

### 交接文件、谁能发起

交接文件在项目里的 `.gld/handoff/<任务 id>/`：`brief.md`（AI 写的背景）、`report.md`（Agent 写的详细报告）、
`review.md`（审核意见）。`.gld/handoff/` 自带一个只写 `*` 的 `.gitignore`，这些文件不会出现在 git status 里；
你为了共享 Planning 删掉了 `.gld/.gitignore` 也一样（委派不会把它补回来）。
gld 自己的记录（提示全文、Agent 的原样输出）在数据目录的 `agents/` 下，`gld agent show` 看得到。

**谁能发起**：本机操作员，以及拥有 write 的 OAuth / Token grant；仍需项目开启 Agent 委派并满足现有审批规则，
Plan 模式下不能启动。只读 grant、URL 凭据（即使带 write）和 Actions 都没有委派权限。
工具内权限检查的错误码是 `AGENT_DELEGATION_NOT_ALLOWED`；工具不可见时会先由目录或路由拒绝。
专用 token 可通过协议 20 的创建命令接入；OAuth 确认口令签发 CLI 仍待完成。
只读 grant 的工具列表隐藏整个 `agent_manage`，包括 Agent 名单和任务查询；
需要查询这些信息时也必须由当前授权实际提供该工具。

- **外部客户端只看得见同一 CallerId 发起的任务**：不同 grant、同一 OAuth grant 的不同 client_id 均隔离。
  别人的任务按 id 查询、审核或停止返回 `AGENT_TASK_NOT_FOUND`。只有本机操作员可管理项目内各主体的 Agent 任务，
  旧服务主凭据不再提供网络管理员身份。
- **本机看得出是谁要跑**：`gld agent ls` 在 Agent 后面标"（grant 名字）"，`gld agent show` 的"发起人"写着哪把 grant。
  ask 档放行前看一眼，不认得就 `deny`。
- **撤销就停**：`gld grant rm` 把这把 grant 委派的任务一起收掉，在跑的叫停、等放行的作废，回显"停掉了它委派的 N 个 Agent 任务"。

**风险**见 [security.md](security.md#委派出去的-agent-是全权跑的)。

**还没有的**：打回之后接着同一个会话改（现在要重新起一个，把审核意见写进提示）、中途补充指令、Windows。

---

## 微信 iLink 桥接

`integrations/wechat` 是可选的独立消息适配器：微信 iLink 负责收发，适配器将文字命令交给
已授权的 GLD HTTP MCP。它使用一个专用 API token，所以所有请求属于同一个稳定调用方；
只有该目录绑定的 Bot 和扫码用户的私聊进入处理，其他用户不会共享这份 GLD 身份。
项目与任务仍由 GLD 按当前 grant 和项目策略检查，不经本机操作员入口代替网络授权。

微信桥接沿用统一授权的默认动态 AllProjects，覆盖 Hub 当前和以后登记的项目；
只有创建 grant 时明确点名项目才使用 Selected。桥接不保存另一份项目白名单，
`/projects`、`/use` 和每次派发均读取当前目录；GLD 的项目登记或移除自动反映到同一 token，
无需在微信侧同步项目、重新绑定或为新增项目另发凭据。
`/use` 只设置后续消息的默认目标，不收窄授权范围。每次项目工具请求带准确的 `workspace` ID，
不同项目的任务可以同时存在，活动任务按各自原项目 ID 查询；派发前以完整 ID 核对当前目录，
项目失效时拒绝派发，不会为旧指令猜测另一个目标。项目范围不改变写权限、Agent 能力或项目自己的策略。
桥接默认关闭派发和停止，但这是客户端开关，不改变 grant 的权限。
只读 token 可列项目、选择项目；Agent 名单、任务查询和观察也要求服务实际提供 `agent_manage`。
任务派发还需显式开启 `--allow-run`，只支持 `local` 项目；Agent 的 `installed` 是探测提示，
是否可执行仍由 GLD 判断。项目 `ask` 保留本机批准，`awaiting_review` 保留人工审查，
桥接不自动批准、接受任务或另建一套任务账本。命令与接入步骤见[从微信使用 GLD](connect-wechat.md)。

### 收发与恢复

- 入站信封按 [RFC-0017 §4.2](rfc/0017-main-bot-and-channel-orchestration.md#42-通道消息信封) 记录通道、Bot 账号、私聊、发送者、消息 ID、请求 ID、正文和回复引用；
  微信的 `context_token` 只放在回复引用里，不进入正文。
- iLink `message_id` 按字符串保留 uint64 精度；去重和委派幂等键由 Bot、扫码用户、消息 ID 派生。
  新入站记录与下一游标在同一状态文件中原子保存，之后才执行消息。
- 最近 256 条普通终态回执参与本地去重；待处理记录和 `outcome_unknown` 不因这一数量限制被淘汰。
  这不是任意历史消息永久去重，也不承诺外部动作恰好执行一次。
- 执行 GLD 命令前写 `processing`，调用发送 API 前写 `sending`。
  重启发现这两种记录时改为结果未知，不自动重放任务或回复；使用 `/tasks`、`/status` 核对。
- 回复携带对应私聊的 `context_token`；文本按 4000 字符分块。发送失败不自动重发，
  发送 API 接受请求与手机实际收到消息是不同结果。未知有效期或额度不写死为服务端契约。
- 活动任务由原项目 ID 和任务 ID 查询，切换聊天项目不改变已有任务归属。
  Ctrl+C 停止桥接的收发和观察，不停止 GLD 已有任务。

绑定材料、游标和回执保存在独立状态目录：默认 `~/.config/gld-wechat`，
由 `--home` 或 `GLD_WECHAT_HOME` 覆盖，不读取 GLD 的授权存储来寻找凭据。
POSIX 目录权限为 `0700`、状态及锁文件为 `0600`；Windows 仍按实际文件系统权限管理。
同一目录只能由一个收取进程写入，`status` 只读原子快照并显示非秘密的 `gldGrantId`；换微信账号使用另一目录。
桥接在收发或恢复消息之前查询已认证的 `caller.grant_id`。首次启动（包括从 v1 状态升级）信任并绑定当前 token 对应的 GrantId，
保存 v2 状态，旧桥接会拒绝读取。轮换同一 grant 的凭据不影响绑定；GLD 不返回 grant 身份或换了主体时，桥接拒绝启动。
显式运行 `rebind-gld` 才能在原目录切换主体；同一 GrantId 不改文件。切换会清空所选项目和任务引用，
把 `pending` 标成 `failed`（`GLD_IDENTITY_CHANGED`）；执行中被打断的 `processing` 标成 `outcome_unknown`，不会交给新授权重放。
切换保留微信绑定、游标、回复上下文、已完成回执和未知结果。
活动任务需要 `--discard-jobs` 才能放弃本地引用；这不会停止 GLD 上的任务。
状态文件承担传输恢复，不是 GLD 任务完成证据。当前实现与真实账号验收状态只看 [D21](../task_plan.md#d21微信-clawbot--ilink-桥接)。

## 还有这些，在别的文档里

一件事只写一处，下面这几个概念的完整说明不在本页：

| 概念 | 去哪看 |
| --- | --- |
| OAuth / API token / URL 的统一授权及接入阶段 | [RFC-0015](rfc/0015-unified-client-access.md) · [客户端接入](connect-clients.md) |
| `confine-reads` —— 读能不能出项目目录 | [security.md](security.md) |
| `allowed-commands` 和 `only:` 前缀 —— 命令白名单为什么"写了等于没写" | [security.md](security.md) |
| 守护进程是怎么回事、文件放哪、开机自启 | [daemon.md](daemon.md) |
| 各种客户端具体怎么接 | [connect-clients.md](connect-clients.md) |
| 每个凭据名分别是干什么的 | `gld secret keys` |
| 每个项目字段的取值 | `gld fields`（`--all` 含 Actions 那条线路） |
