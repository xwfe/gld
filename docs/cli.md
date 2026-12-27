# gld 命令参考

> 本文件由 `scripts/gen-cli-docs.sh` 从 `gld --help` 自动生成，请勿手改；改帮助文本请改 `crates/cli/src/cli.rs`。

退出码：0 成功；1 操作失败；2 参数错误；3 守护进程未运行；4 守护进程版本与命令行不一致。

RFC-0004 之前的命令（`ws`、`destroy`、`hub`、`ps`、`tunnel`、`gateway`、各处的 `show`）还能敲，只是不进帮助，这里也不列；新旧对照见 [RFC-0004](rfc/0004-one-service-many-projects.md) 第 2 节。

## 目录

- [gld](#gld)
- [gld start](#gld-start)
- [gld stop](#gld-stop)
- [gld restart](#gld-restart)
- [gld status](#gld-status)
- [gld list](#gld-list)
- [gld add](#gld-add)
- [gld remove](#gld-remove)
- [gld prune](#gld-prune)
- [gld set](#gld-set)
- [gld fields](#gld-fields)
- [gld share](#gld-share)
- [gld upgrade](#gld-upgrade)
- [gld update](#gld-update)
- [gld remote](#gld-remote)
- [gld remote add](#gld-remote-add)
- [gld remote remove](#gld-remote-remove)
- [gld join](#gld-join)
- [gld node](#gld-node)
- [gld node invite](#gld-node-invite)
- [gld node register](#gld-node-register)
- [gld node revoke](#gld-node-revoke)
- [gld node remove](#gld-node-remove)
- [gld node rotate-credential](#gld-node-rotate-credential)
- [gld node shares](#gld-node-shares)
- [gld node run](#gld-node-run)
- [gld node doctor](#gld-node-doctor)
- [gld node autostart](#gld-node-autostart)
- [gld node autostart enable](#gld-node-autostart-enable)
- [gld node autostart disable](#gld-node-autostart-disable)
- [gld node autostart status](#gld-node-autostart-status)
- [gld mcp](#gld-mcp)
- [gld mcp list](#gld-mcp-list)
- [gld mcp on](#gld-mcp-on)
- [gld mcp off](#gld-mcp-off)
- [gld mcp test](#gld-mcp-test)
- [gld computer](#gld-computer)
- [gld computer probe](#gld-computer-probe)
- [gld grant](#gld-grant)
- [gld grant add](#gld-grant-add)
- [gld grant rotate](#gld-grant-rotate)
- [gld grant bind-tunnel](#gld-grant-bind-tunnel)
- [gld grant unbind-tunnel](#gld-grant-unbind-tunnel)
- [gld grant list](#gld-grant-list)
- [gld grant remove](#gld-grant-remove)
- [gld agent](#gld-agent)
- [gld agent list](#gld-agent-list)
- [gld agent show](#gld-agent-show)
- [gld agent approve](#gld-agent-approve)
- [gld agent deny](#gld-agent-deny)
- [gld agent dismiss](#gld-agent-dismiss)
- [gld agent stop](#gld-agent-stop)
- [gld logs](#gld-logs)
- [gld health](#gld-health)
- [gld doctor](#gld-doctor)
- [gld tool](#gld-tool)
- [gld tool list](#gld-tool-list)
- [gld tool schema](#gld-tool-schema)
- [gld tool call](#gld-tool-call)
- [gld secret](#gld-secret)
- [gld secret list](#gld-secret-list)
- [gld secret set](#gld-secret-set)
- [gld secret regenerate](#gld-secret-regenerate)
- [gld secret keys](#gld-secret-keys)
- [gld frp](#gld-frp)
- [gld frp list](#gld-frp-list)
- [gld frp add](#gld-frp-add)
- [gld frp update](#gld-frp-update)
- [gld frp remove](#gld-frp-remove)
- [gld settings](#gld-settings)
- [gld settings list](#gld-settings-list)
- [gld settings proxy](#gld-settings-proxy)
- [gld settings runtime](#gld-settings-runtime)
- [gld planning](#gld-planning)
- [gld planning list](#gld-planning-list)
- [gld planning mode](#gld-planning-mode)
- [gld planning goal](#gld-planning-goal)
- [gld planning goal create](#gld-planning-goal-create)
- [gld planning goal update](#gld-planning-goal-update)
- [gld planning goal accept](#gld-planning-goal-accept)
- [gld planning goal reject](#gld-planning-goal-reject)
- [gld planning plan](#gld-planning-plan)
- [gld planning plan create](#gld-planning-plan-create)
- [gld planning plan update](#gld-planning-plan-update)
- [gld planning plan accept](#gld-planning-plan-accept)
- [gld planning plan reject](#gld-planning-plan-reject)
- [gld history](#gld-history)
- [gld usage](#gld-usage)
- [gld context](#gld-context)
- [gld daemon](#gld-daemon)
- [gld daemon start](#gld-daemon-start)
- [gld daemon stop](#gld-daemon-stop)
- [gld daemon restart](#gld-daemon-restart)
- [gld daemon status](#gld-daemon-status)
- [gld daemon run](#gld-daemon-run)
- [gld daemon logs](#gld-daemon-logs)
- [gld completions](#gld-completions)

## gld

```text
gld 在后台跑一个 MCP Streamable HTTP 服务，把登记进来的项目目录都挂在它下面：客户端只配一条连接，AI 每次调用用 workspace 参数选项目，项目之间互不串。需要时能通过
FRP / Cloudflare 隧道暴露到公网。

服务运行在一个后台守护进程里：第一次执行 gld start 时自动拉起，之后关闭终端也不受影响；gld daemon status 可以随时查看它是否在跑。

Usage: gld [OPTIONS] <COMMAND>

Commands:
  start        启动 MCP 服务；给了目录（或当前目录就是项目）会顺带把它加进来
  stop         停止服务（项目、配置、凭据都不动）
  restart      重启服务
  status       服务、公网入口和项目的一览
  list         客户端要填的地址、凭据，和所有项目；给项目名就看这个项目的配置 [alias: ls]
  add          加项目：登记目录并加入服务（服务在跑就立即生效，不用重启）
  remove       删项目：从服务里拿掉，并删掉它在 gld 这边的配置和凭据（项目文件一个字节都不动） [alias: rm]
  prune        清理：删掉目录已经不在的项目，和已删项目留在数据目录里的日志、记录
  set          改项目配置：gld set api tool-profile=read-only（字段见 gld fields）
  fields       列出 set 支持的项目字段及取值（--all 连 GPT Actions 那条线路一起列）
  share        给服务拿一个公网 HTTPS 地址（ChatGPT 只能连公网，127.0.0.1 填进去连不上）
  upgrade      改服务配置（端口 / 认证 / 工具集 / 公网入口），改完自动重启；也能改项目的目录和名称
  update       换 gld 版本：下载对应 Release 的安装脚本，核对、替换，按需重启守护进程
  remote       远端项目：另一台机器上由 ccnm 管着的 workspace，经 ccnm mcp bridge 访问
  node         原生节点：登记机器，用一条出站连接共享指定项目（默认只读）
  join         用一次性邀请配对，生成目标机的私有节点配置
  leave        让目标机退出 Hub：删除本机节点配置和凭据，不碰项目文件；Hub 上的登记由操作员撤销
  grant        客户端访问授权（API token / OAuth / URL）：默认动态全部项目、只读，可随时轮换或撤销
  agent        委派给本机 Agent 的任务：看、放行、拒绝、停、解除未知结局（AI 用 agent_manage 发起）
  mcp          本机装好的 MCP server：看装了哪些、开哪几个经服务转给 AI、试着起一个
  computer     本机桌面执行器预检；不接入现有守护进程、不安装或公开控制工具
  desktop      桌面能力的准备工作：提前办好系统授权，AI 用的时候才不会卡在没人点的弹框上
  logs         查看服务日志尾部，或用 -f 持续跟随（-w 看某个项目自己的请求日志）
  health       逐项检查本地 / 公网端点与 OAuth 元数据是否可达
  doctor       体检：检查配置是否自洽，并给出每个问题的修复命令
  tool         直接调用工具内核：不接 AI 客户端也能验证 Agent 会看到什么
  secret       服务的凭据：看 / 自己定 / 重新生成（Bearer Token、OAuth 口令、Tunnel Token…）
  frp          管理 FRP 服务器配置（--tunnel frp:<配置名> 引用它）
  settings     全局设置：出站代理、局域网访问、启动时恢复、全局 Agent 说明 [alias: cfg]
  planning     Goal / Plan 规划状态与人工验收（按项目）
  history      列出项目的历史会话档案（docs/history-session）
  usage        查看本次守护进程运行期间的请求次数与 Token 估算
  context      查看会注入给 Agent 的说明文件与 Skill（--global 看用户级来源）
  daemon       管理后台守护进程（启动 / 停止 / 状态 / 日志）
  completions  生成 shell 补全脚本

Options:
  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version

快速上手：
  gld start ~/code/api          启动 MCP 服务，并把这个目录加进来（守护进程自动在后台拉起）
  gld add ~/code/web            再加一个项目；服务在跑就立即生效
  gld ls                        客户端要填的地址和凭据，和所有项目
  gld share                     要接 ChatGPT 时用：给服务拿一个公网 HTTPS 地址
  gld set web tool-profile=read-only   改某个项目的配置（字段见 gld fields）
  gld rm web                    删掉一个项目（只删 gld 这边的配置，项目文件不动）
  gld stop                      停服务；项目、配置和凭据都留着

只有一个服务：客户端里只配一条连接，AI 每次调用带 workspace 参数（项目名或 id）选项目。
拿到服务凭据就能访问全部项目——只想单独给出去的项目别加进来。

公网入口（--tunnel 在 start / share / upgrade 里通用）：
  --tunnel https://mcp.example.com/mcp    已有公网地址（自建反代等），只登记不起隧道
  --tunnel cf                             Cloudflare 临时地址，零配置，重启会变
  --tunnel cf:mcp.example.com             Cloudflare 固定域名，要 Tunnel Token（没配过会当场问）
  --tunnel frp:公司                       FRP 固定域名，子域名默认 gld
  --tunnel openai:tunnel_…                OpenAI 隧道：不要域名、不开端口，只给 ChatGPT 用，要 Runtime Key
  --tunnel off                            关掉公网入口，只留本地地址

项目定位：
  改项目的命令接受项目名（或 -w <id|id前缀|名称|路径>）。不给时按当前目录归属推断；
  只有一个项目时直接使用它。

数据目录：
  默认 ~/.config/gld，可用 --home 或环境变量 GLD_HOME 覆盖。里面有配置、密钥、日志，
  以及守护进程的 socket 与 pid 文件。frpc / cloudflared / tunnel-client 由你自己安装，gld 从 PATH 里找。

更多：docs/cli.md（完整命令参考）、docs/daemon.md（后台进程说明）
```

## gld start

```text
启动 MCP 服务；给了目录（或当前目录就是项目）会顺带把它加进来

  gld start                          起服务；当前目录是项目、或者还一个项目都没有时，顺带加当前目录
  gld start ~/code/api               起服务，并把这个目录加进来
  gld start --tunnel cf:mcp.example.com
                                     顺带配好公网入口，起完直接打印连接信息

守护进程没在跑会自动拉起，之后关掉终端服务也照常在。
-s actions 起的是这个项目的 GPT Actions（自定义 GPT 用），它还是一个项目一个。

Usage: gld start [OPTIONS] [PATH]

Arguments:
  [PATH]
          顺带加进来的项目目录；不给时见上面的说明

Options:
      --tunnel <TUNNEL>
          公网入口：https://… | cf | cf:<域名> | frp:<配置名> | openai:<隧道 ID> | off

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --token <TOKEN>
          cf:<域名> 的 Cloudflare Tunnel Token，或 openai:<隧道 ID> 的 OpenAI Runtime Key；
          不给先看环境变量（TUNNEL_TOKEN / CONTROL_PLANE_API_KEY），再没有就当场问

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --subdomain <SUB>
          FRP 子域名（配合 --tunnel frp:<配置名>）；不给则是 gld

      --port <PORT>
          服务的本地端口；Cloudflare 固定隧道需与云端回源端口一致（不会自动修改云端配置）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

  -s, --service <SERVICE>
          起哪个：mcp（默认，服务）| actions（这个项目的 GPT Actions）| all

          [possible values: mcp, actions, all]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld stop

```text
停止服务（项目、配置、凭据都不动）

  gld stop              MCP 服务，连同各项目的 GPT Actions
  gld stop -s actions   只停当前项目的 GPT Actions

连守护进程一起退出用 gld daemon stop；要删项目用 gld rm。

Usage: gld stop [OPTIONS]

Options:
  -s, --service <SERVICE>
          停哪个：mcp（服务）| actions（当前项目的 GPT Actions）| all（默认，全部）

          [possible values: mcp, actions, all]

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld restart

```text
重启服务

改端口 / 认证 / 凭据不需要它——upgrade 和 secret set 会自己重启服务。
用得上它的场景：改了全局设置（gld cfg runtime），或服务卡住了想踢一脚。

Usage: gld restart [OPTIONS]

Options:
  -s, --service <SERVICE>
          操作哪个服务；stop / restart 默认 all

          [possible values: mcp, actions, all]

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld status

```text
服务、公网入口和项目的一览

Usage: gld status [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld list

```text
客户端要填的地址、凭据，和所有项目；给项目名就看这个项目的配置

  gld ls                  服务的地址、凭据（脱敏）和项目表
  gld ls api              项目 api 的配置
  gld ls --reveal         凭据显示明文（OAuth 授权页填 oauth_password；API token 用 gld grant add 创建）

Usage: gld list [OPTIONS] [PROJECT]

Arguments:
  [PROJECT]
          只看这个项目的配置（名称、id、id 前缀或路径）

Options:
      --reveal
          明文显示密钥（默认脱敏）

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld add

```text
加项目：登记目录并加入服务（服务在跑就立即生效，不用重启）

  gld add                 当前目录
  gld add ~/code/api ~/code/web
  gld add . --name api    起个名字（默认是目录名）
  gld add api ~/code/api  名字写在前面也行（那个词不是目录时）

给了几个目录，先全部核对存在再加；有一个不存在就一个都不加。
另一台机器上 ccnm 管着的项目用 gld remote add。

Usage: gld add [OPTIONS] [PATH]...

Arguments:
  [PATH]...
          项目目录，可以一次给多个（默认当前目录）

Options:
      --name <NAME>
          显示名称（默认目录名；只给一个目录时能用）

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld remove

```text
删项目：从服务里拿掉，并删掉它在 gld 这边的配置和凭据（项目文件一个字节都不动）

  gld rm api              按名称 / 路径 / id 指定，可以一次给多个
  gld rm                  当前目录对应的项目
  gld rm --all -y         全部项目，不询问

远端项目（gld remote add 加的）也用它删。

Usage: gld remove [OPTIONS] [PROJECT]...

Arguments:
  [PROJECT]...
          要删的项目：名称 / 路径 / id，可以一次给多个（默认按当前目录推断）

Options:
  -a, --all
          删掉全部本地项目

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

  -y, --yes
          不询问，直接删

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld prune

```text
清理：删掉目录已经不在的项目，和已删项目留在数据目录里的日志、记录

  gld prune             列出来，确认后删（-y 不问）
  gld prune --dry-run   只列，不删

只是搬了目录、还要这个项目：先 gld upgrade <项目> --path <新目录>，它就不算了。
里面还有命令或 Agent 在跑的那几项这次不动；项目文件本身一个都不碰。

Usage: gld prune [OPTIONS]

Options:
      --dry-run
          只列出来，什么都不删

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

  -y, --yes
          不询问，直接删

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld set

```text
改项目配置：gld set api tool-profile=read-only（字段见 gld fields）

  gld set tool-profile=read-only              当前目录对应的项目
  gld set api allowed-commands+=gh            追加白名单命令（-= 移除，= 整值替换）

下一次调用就生效，不用重启。服务本身的端口、认证、公网入口用 gld upgrade / gld share。

Usage: gld set [OPTIONS] <ARG>...

Arguments:
  <ARG>...
          [项目] KEY=VALUE…：第一个不带 = 的是项目，其余是要改的字段

Options:
  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld fields

```text
列出 set 支持的项目字段及取值（--all 连 GPT Actions 那条线路一起列）

Usage: gld fields [OPTIONS]

Options:
      --all             连 actions.* 一起列出
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld share

```text
给服务拿一个公网 HTTPS 地址（ChatGPT 只能连公网，127.0.0.1 填进去连不上）

它把「配公网入口 → 起服务 → 查连接信息」三步合成一步：
  gld share                             沿用已配好的入口；一个都没配就用 Cloudflare 临时地址
  gld share --tunnel cf:mcp.example.com Cloudflare 固定域名，要 Tunnel Token（没配过会当场问）
  gld share --tunnel frp:公司           FRP 固定域名，子域名默认 gld
  gld share --tunnel openai:tunnel_…    OpenAI 隧道，ChatGPT 按隧道 ID 连（要 Runtime Key，没配过会当场问）
  gld share --tunnel https://x.com/mcp  已经有公网地址（自建反代等），只登记不起隧道
  gld share --off                       关掉公网入口，只留本地地址

公网入口意味着"在你电脑上跑命令"这件事对外可达，而且一把凭据能进全部项目。
开之前请读 docs/security.md。

Usage: gld share [OPTIONS] [PATH]

Arguments:
  [PATH]
          顺带加进来的项目目录（可选，规则同 gld start）

Options:
      --tunnel <TUNNEL>
          公网入口：https://… | cf | cf:<域名> | frp:<配置名> | openai:<隧道 ID> | off（默认沿用已配好的，没有就 cf）

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --token <TOKEN>
          cf:<域名> 的 Cloudflare Tunnel Token，或 openai:<隧道 ID> 的 OpenAI Runtime Key；
          不给先看环境变量（TUNNEL_TOKEN / CONTROL_PLANE_API_KEY），再没有就当场问

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --subdomain <SUB>
          FRP 子域名，公网地址为 https://<子域名>.<frps 域名>；不给则是 gld

      --off
          关掉公网入口，只留本地地址（等价 --tunnel off）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

  -s, --service <SERVICE>
          暴露哪个：mcp（默认，服务）| actions（当前项目的 GPT Actions）

          [default: mcp]
          [possible values: mcp, actions]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld upgrade

```text
改服务配置（端口 / 认证 / 工具集 / 公网入口），改完自动重启；也能改项目的目录和名称

  gld upgrade --port 30001                          服务的端口
  gld upgrade --tunnel https://new.example.com/mcp  换公网地址
  gld upgrade --off                                 关掉公网入口
  gld upgrade api --path ~/code/api-v2              项目搬了目录

项目的其余字段见 gld fields 与 gld set。换 gld 版本用 gld update。

Usage: gld upgrade [OPTIONS] [PROJECT]

Arguments:
  [PROJECT]
          --path / --name 改的是哪个项目：目录 / 名称 / id（默认按当前目录推断）

Options:
      --path <DIR>
          把项目根目录换成这个（要已存在）；挑哪个项目用上面的 PROJECT 或 -w，不是它

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --tunnel <TUNNEL>
          换公网入口：https://… | cf | cf:<域名> | frp:<配置名> | openai:<隧道 ID> | off

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --token <TOKEN>
          cf:<域名> 的 Cloudflare Tunnel Token，或 openai:<隧道 ID> 的 OpenAI Runtime Key；
          不给先看环境变量（TUNNEL_TOKEN / CONTROL_PLANE_API_KEY），再没有就当场问

      --subdomain <SUB>
          FRP 子域名（配合 --tunnel frp:<配置名>）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --off
          关掉公网入口（等价 --tunnel off）

      --name <NAME>
          换项目的显示名称

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

      --port <PORT>
          换服务的端口

      --actions-port <PORT>
          换项目的 GPT Actions 端口

      --auth <AUTH>
          换 gld ls 列出的服务凭据项：oauth | bearer | noauth（统一授权下不再决定 MCP 入口怎么认客户端；noauth 已被拒绝）

      --tool-profile <PROFILE>
          换服务列给客户端的工具集；项目自己的工具集照样生效，两边取交集

      --work-sessions <true|false>
          开/关无需建项目的通用任务空间（默认关）；仅完整鉴权连接可用，支持保存产物和安全收尾

      --work-max-active <COUNT>
          通用任务在用空间数上限（默认 512）；关闭回执不占在用名额

      --work-max-records <COUNT>
          通用任务含归档的总记录上限（默认 8192）；达到上限不自动删回执

      --work-max-bytes <BYTES>
          work 与 artifacts 的逻辑字节预算（默认 10 GiB）；限制新建和复制，不是子进程硬配额

  -s, --service <SERVICE>
          --tunnel / --off 改哪个：mcp（默认，服务）| actions（项目的 GPT Actions）

          [default: mcp]
          [possible values: mcp, actions]

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld update

```text
换 gld 版本：下载对应 Release 的安装脚本，核对、替换，按需重启守护进程

  gld update                  装最新发布
  gld update --version v0.11.0  装指定版本
  gld update --check          只看当前和最新版本

ChatGPT 连接器不用删，也不用重新授权；工具表变了才需要在连接器里点一次 Refresh。

Usage: gld update [OPTIONS]

Options:
      --version <VERSION>
          装这个版本（v0.11.0 或 0.11.0）；不写就查最新发布

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --check
          只打印当前和最新版本，不下载安装

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --no-restart
          只换二进制，不重启守护进程

      --force
          版本相同也重装；低于当前版本时允许降级

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')
```

## gld remote

```text
远端项目：另一台机器上由 ccnm 管着的 workspace，经 ccnm mcp bridge 访问

Usage: gld remote [OPTIONS] <COMMAND>

Commands:
  add     把 ccnm 管着的一个项目加进服务（立即生效，不用重启）
  remove  删掉一个远端项目（按名字、id 或 id 前缀；gld rm 也能删） [alias: rm]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld remote add

```text
把 ccnm 管着的一个项目加进服务（立即生效，不用重启）

  gld remote add server              gld 里也叫 server，能改能跑（coding）
  gld remote add server --node work  本机 ccnm 配了不止一台机器时点名

server 是 **ccnm 里的项目名**（那台机器上 ccnm workspace list 看得到），
不是 host 也不是路径。

Usage: gld remote add [OPTIONS] <PROJECT>

Arguments:
  <PROJECT>
          ccnm 里的项目名

Options:
      --name <NAME>
          gld 里叫什么（默认和 ccnm 里的项目名一样，重名时才要）

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --node <NODE>
          ccnm 配置里的哪台机器；本机 ccnm 只配了一台时不用填

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --ccnm <PATH>
          本机 ccnm 可执行程序（默认用 PATH 里的 ccnm）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --mode <MODE>
          coding（默认）：能改文件、跑命令、用那台机器上的 MCP server；read：只看文件、搜索、看 git

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld remote remove

```text
删掉一个远端项目（按名字、id 或 id 前缀；gld rm 也能删）

Usage: gld remote remove [OPTIONS] <NAME>

Arguments:
  <NAME>

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld join

```text
用一次性邀请配对，生成目标机的私有节点配置

Usage: gld join [OPTIONS] --hub <HUB> --share <SHARE> --invite-stdin

Options:
      --hub <HUB>                        Hub 的 HTTPS 基地址，保留 /hub 等路径前缀
  -w, --workspace <WS>                   目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --config <CONFIG>                  要创建的私有节点配置，已有文件不会被覆盖；默认放在数据目录的 nodes 下
      --json                             以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart                     守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --share <SHARE>                    要共享的目录，或已登记项目的名称、完整 ID；可重复。没登记过的目录会先登记
      --timeout <SECS>                   等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --write <PROJECT>                  允许文件写入的项目名称或完整 ID，须同时在 --share 中；可重复；默认只读，不授权命令或管理工具
      --home <DIR>                       数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --run <PROJECT>                    允许跑命令的项目（自带文件写入），须同时在 --share 中；可重复；能调用 Hub 的人等于拿到这个账号
      --invite-stdin                     从管道或文件接收一次性邀请，不将其放入 argv
      --no-color                         关闭彩色输出（也可设置环境变量 NO_COLOR）
      --ca-certificate <CA_CERTIFICATE>  显式信任的 DER CA 证书；仍核验 TLS 主机名
      --autostart                        配对成功后配置开机自启并在后台连接 Hub（同 gld node autostart enable）
      --yes                              确认所显示的 Hub、执行账号和共享项目，供非交互调用使用
  -h, --help                             Print help
  -V, --version                          Print version
```

## gld node

```text
原生节点：登记机器，用一条出站连接共享指定项目（默认只读）

Usage: gld node [OPTIONS] <COMMAND>

Commands:
  invite             生成十分钟有效的一次性邀请和目标机要跑的命令；替换同名未使用邀请，只在本机输出
  register           在 Hub 登记预置节点凭据；从 stdin 读取，输出 Hub ID、Hub 公钥、机器 ID 和名称
  revoke             撤销节点凭据并关闭其连接；保留机器身份和项目目录
  remove             删除已撤销机器在 Hub 上的登记和项目目录，名称可以再用；还没撤销的会拒绝 [alias: rm]
  rotate-credential  更换专用凭据并关闭旧连接；恢复已撤销节点，保留原机器与项目句柄
  shares             查看目标机共享权限；传入 --share 完整替换，修改前须停止该配置的节点进程
  run                在目标机前台运行节点；网络断线退避重连，凭据或身份校验失败退出
  doctor             在目标机上查这台机器为什么连不上；握手一次 Hub，每项失败都给修法
  autostart          把节点交给系统服务管理器：开机或登录后自动连 Hub，不要管理员权限

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld node invite

```text
生成十分钟有效的一次性邀请和目标机要跑的命令；替换同名未使用邀请，只在本机输出

Usage: gld node invite [OPTIONS] <NAME>

Arguments:
  <NAME>  配对成功后使用的机器展示名称

Options:
      --hub <URL>       目标机连 Hub 用的 HTTPS 基地址；默认用服务的固定公网入口，没有或是临时地址时必须给
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld node register

```text
在 Hub 登记预置节点凭据；从 stdin 读取，输出 Hub ID、Hub 公钥、机器 ID 和名称

Usage: gld node register [OPTIONS] --credential-stdin <NAME>

Arguments:
  <NAME>  机器展示名称，不能含路径分隔符

Options:
      --id <ID>           可选的机器 ID，32 位小写十六进制；省略时随机生成
  -w, --workspace <WS>    目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --credential-stdin  从 stdin 接收独立随机凭据；不要把凭据写在命令行参数中
      --json              以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart      守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>    等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>        数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color          关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help              Print help
  -V, --version           Print version
```

## gld node revoke

```text
撤销节点凭据并关闭其连接；保留机器身份和项目目录

Usage: gld node revoke [OPTIONS] <MACHINE_ID>

Arguments:
  <MACHINE_ID>  登记返回的完整机器 ID

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld node remove

```text
删除已撤销机器在 Hub 上的登记和项目目录，名称可以再用；还没撤销的会拒绝

Usage: gld node remove [OPTIONS] <MACHINE>

Arguments:
  <MACHINE>  完整机器 ID 或机器名称

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld node rotate-credential

```text
更换专用凭据并关闭旧连接；恢复已撤销节点，保留原机器与项目句柄

Usage: gld node rotate-credential [OPTIONS] --credential-stdin <MACHINE_ID>

Arguments:
  <MACHINE_ID>  登记返回的完整机器 ID

Options:
      --credential-stdin  从 stdin 接收新的独立随机凭据
  -w, --workspace <WS>    目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json              以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart      守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>    等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>        数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color          关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help              Print help
  -V, --version           Print version
```

## gld node shares

```text
查看目标机共享权限；传入 --share 完整替换，修改前须停止该配置的节点进程

Usage: gld node shares [OPTIONS]

Options:
      --config <CONFIG>     节点配置；只加入过一个 Hub 时可省略。运行中也可查看
  -w, --workspace <WS>      目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json                以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --share <WORKSPACES>  新的完整共享名单，接受项目完整 ID 或唯一名称；可重复，至少保留一个项目；省略则只查看
      --no-autostart        守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --write <PROJECT>     允许文件写入的项目，须同时在 --share 中；可重复；替换时省略则全部只读，不授权命令或管理工具
      --run <PROJECT>       允许跑命令的项目（自带文件写入），须同时在 --share 中；可重复；能调用 Hub 的人等于拿到这个账号
      --timeout <SECS>      等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color            关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help                Print help
  -V, --version             Print version
```

## gld node run

```text
在目标机前台运行节点；网络断线退避重连，凭据或身份校验失败退出

Usage: gld node run [OPTIONS]

Options:
      --config <CONFIG>  节点配置；只加入过一个 Hub 时可省略。格式见 docs/concepts.md
  -w, --workspace <WS>   目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json             以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart     守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>   等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>       数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color         关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help             Print help
  -V, --version          Print version
```

## gld node doctor

```text
在目标机上查这台机器为什么连不上；握手一次 Hub，每项失败都给修法

Usage: gld node doctor [OPTIONS]

Options:
      --config <CONFIG>  节点配置；只加入过一个 Hub 时可省略
  -w, --workspace <WS>   目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json             以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart     守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>   等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>       数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color         关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help             Print help
  -V, --version          Print version
```

## gld node autostart

```text
把节点交给系统服务管理器：开机或登录后自动连 Hub，不要管理员权限

Usage: gld node autostart [OPTIONS] <COMMAND>

Commands:
  enable   配置并立刻在后台启动；已配过的重启一次，换完二进制跑它就换上新版
  disable  停掉并删除自启动配置；节点配置和项目文件不动
  status   查看有没有配置、节点在不在跑

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld node autostart enable

```text
配置并立刻在后台启动；已配过的重启一次，换完二进制跑它就换上新版

Usage: gld node autostart enable [OPTIONS]

Options:
      --config <CONFIG>  节点配置；只加入过一个 Hub 时可省略
  -w, --workspace <WS>   目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json             以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart     守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>   等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>       数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color         关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help             Print help
  -V, --version          Print version
```

## gld node autostart disable

```text
停掉并删除自启动配置；节点配置和项目文件不动

Usage: gld node autostart disable [OPTIONS]

Options:
      --config <CONFIG>  节点配置；只加入过一个 Hub 时可省略
  -w, --workspace <WS>   目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json             以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart     守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>   等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>       数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color         关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help             Print help
  -V, --version          Print version
```

## gld node autostart status

```text
查看有没有配置、节点在不在跑

Usage: gld node autostart status [OPTIONS]

Options:
      --config <CONFIG>  节点配置；只加入过一个 Hub 时可省略
  -w, --workspace <WS>   目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json             以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart     守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>   等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>       数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color         关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help             Print help
  -V, --version          Print version
```

## gld mcp

```text
本机装好的 MCP server：看装了哪些、开哪几个经服务转给 AI、试着起一个

  gld mcp ls                     ~/.claude.json 和 ~/.codex/config.toml 里装了哪些、开了哪些
  gld mcp on context7 deepwiki   开：连上服务的 AI 用 list_mcp_tools / call_mcp_tool 调它们
  gld mcp off context7           关（--all 全关）
  gld mcp test context7          在守护进程里起一次：起不起得来、有哪些工具

默认一个都不开。AI 经服务调它们，和你在本机 Claude Code 里调一样：Filesystem、
desktop-commander 这类能读写整个主目录。服务挂了公网入口时尤其想清楚再开。

Usage: gld mcp [OPTIONS] <COMMAND>

Commands:
  list  装了哪些、开了哪些（读 ~/.claude.json 的 mcpServers 和 ~/.codex/config.toml 的 mcp_servers） [alias: ls]
  on    开：经服务转给 AI，下一次调用就生效，不用重启服务
  off   关：正开着的连接在下一次调用时收掉
  test  在守护进程里起一次、握手、列工具（用的是服务起它时的 PATH 和环境变量）

Options:
  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld mcp list

```text
装了哪些、开了哪些（读 ~/.claude.json 的 mcpServers 和 ~/.codex/config.toml 的 mcp_servers）

Usage: gld mcp list [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld mcp on

```text
开：经服务转给 AI，下一次调用就生效，不用重启服务

Usage: gld mcp on [OPTIONS] <NAME>...

Arguments:
  <NAME>...  gld mcp ls 里的名字，区分大小写，可以一次给多个

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld mcp off

```text
关：正开着的连接在下一次调用时收掉

Usage: gld mcp off [OPTIONS] [NAME]...

Arguments:
  [NAME]...  要关的名字，可以一次给多个

Options:
      --all             全关
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld mcp test

```text
在守护进程里起一次、握手、列工具（用的是服务起它时的 PATH 和环境变量）

Usage: gld mcp test [OPTIONS] <NAME>

Arguments:
  <NAME>

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld computer

```text
本机桌面执行器预检；不接入现有守护进程、不安装或公开控制工具

Usage: gld computer [OPTIONS] <COMMAND>

Commands:
  probe  检查 Cua Driver；默认只找文件与摘要，--connect 才做私有 MCP 握手/列工具

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld computer probe

```text
检查 Cua Driver；默认只找文件与摘要，--connect 才做私有 MCP 握手/列工具

Usage: gld computer probe [OPTIONS]

Options:
      --binary <PATH>            已安装的可执行文件路径或 PATH 中的名称；不会下载 [default: cua-driver]
  -w, --workspace <WS>           目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --connect                  显式启动 mcp --direct；只握手/列工具，不调用截图、输入或授权工具
      --json                     以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart             守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --sha256 <HEX>             已核实安装的可执行文件 SHA-256（不是压缩包摘要）；连接时必填
      --timeout <SECS>           等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --tools-sha256 <HEX>       与上次已审查的工具目录指纹比较；不一致时报错
      --home <DIR>               数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --timeout-ms <TIMEOUT_MS>  握手和工具分页合计的截止时间；进程停止与清理另计 [default: 10000]
      --no-color                 关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help                     Print help
  -V, --version                  Print version
```

## gld grant

```text
客户端访问授权（API token / OAuth / URL）：默认动态全部项目、只读，可随时轮换或撤销

  gld grant add mobile                      默认 API token，当前及以后登记的全部项目，只读
  gld grant add chatgpt --via oauth --write 浏览器 OAuth 确认口令，可写（不覆盖既有 oauth_password）
  gld grant add ext --via url               网页扩展专用地址（默认放行 Chrome 商店版 SuperAssistant）
  gld grant rotate mobile --ttl 30d         立即替换秘密，保持 grant 和会话身份
  gld grant bind-tunnel mobile              将 OpenAI 隧道绑定到一条有效的 token grant
  gld grant ls                              范围、权限和期限，不显示秘密
  gld grant rm alice                        立即作废，并停掉它起的命令和委派的 Agent

创建和轮换成功时只输出一次秘密（token / OAuth 确认口令走标准 /mcp，URL 走 /mcp/connect/<秘密>）。
用户级 Prompt、本机 MCP 转发与托管工作区需额外显式传入 --service-access。

写入和命令以服务账号执行，项目范围不是操作系统沙箱；项目工具、命令策略和
Agent 委派配置仍然生效。只给可信客户端显式开启 --write。

Usage: gld grant [OPTIONS] <COMMAND>

Commands:
  add            创建授权：默认 API token、动态全部项目、只读；支持 --via token|oauth|url
  rotate         轮换凭据：保留 Grant ID 与会话身份，旧秘密（及 OAuth 旧修订令牌）立即失效
  bind-tunnel    将 OpenAI 隧道绑定到一条有效的 token 类型 grant（记录当前凭据修订号）
  unbind-tunnel  解除 OpenAI 隧道的 grant 绑定
  list           列出新授权的范围、能力、状态和凭据元数据，不返回秘密或摘要 [alias: ls]
  remove         作废：下一次请求起它的令牌就不能用，刷新也换不来新的；它起的命令和委派的 Agent 一起停掉 [alias: rm]

Options:
  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld grant add

```text
创建授权：默认 API token、动态全部项目、只读；支持 --via token|oauth|url

Usage: gld grant add [OPTIONS] <NAME> [PROJECT]...

Arguments:
  <NAME>
          名字，在 ls / rm 里用它认这一把

  [PROJECT]...
          指定项目的完整名称、ID 或唯一 ID 前缀；先启动 Hub 解析当前项目目录

Options:
      --all
          显式开放当前及以后登记的全部项目；与指定项目互斥

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --via <KIND>
          接入方式：token（默认）| oauth | url

          Possible values:
          - token: 专用 API token（请求头 Authorization: Bearer <token>，默认 30 天）
          - oauth: OAuth 授权页确认口令（标准 OAuth 连接器使用，不设口令期限）
          - url:   短期专用连接地址（/mcp/connect/<secret>，默认 8 小时、最长 24 小时）

          [default: token]

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --write
          按项目配置开放文件写入、命令和 Agent 委派；命令以服务账号执行，并非 OS 沙箱

      --service-access
          显式开放服务级能力（用户级 Prompt、本机 MCP、托管工作区）；仅限开放全部项目的 token 或 oauth

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --ttl <DURATION>
          有效期：正整数加 s/m/h/d，或 token 可用的 none；token 默认 30d，url 默认 8h（最长 24h），oauth 不适用

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

      --origin <ORIGIN>
          仅 --via url 适用：允许的精确请求 Origin，可重复；省略时默认允许 Chrome 商店版 SuperAssistant

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld grant rotate

```text
轮换凭据：保留 Grant ID 与会话身份，旧秘密（及 OAuth 旧修订令牌）立即失效

Usage: gld grant rotate [OPTIONS] <SELECTOR>

Arguments:
  <SELECTOR>  grant 名称或完整 ID

Options:
      --ttl <DURATION>  新有效期（仅 token 与 url 适用）；省略时沿用之前的有效时长并从轮换时重新计时
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld grant bind-tunnel

```text
将 OpenAI 隧道绑定到一条有效的 token 类型 grant（记录当前凭据修订号）

Usage: gld grant bind-tunnel [OPTIONS] <GRANT>

Arguments:
  <GRANT>  目标 token grant 的名称或完整 ID

Options:
      --tunnel <TUNNEL_ID>  OpenAI 隧道 ID（tunnel_...）；省略时使用当前服务已配置的隧道 ID
  -w, --workspace <WS>      目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json                以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart        守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>      等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color            关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help                Print help
  -V, --version             Print version
```

## gld grant unbind-tunnel

```text
解除 OpenAI 隧道的 grant 绑定

Usage: gld grant unbind-tunnel [OPTIONS]

Options:
      --tunnel <TUNNEL_ID>  OpenAI 隧道 ID（tunnel_...）；省略时使用当前服务已配置的隧道 ID
  -w, --workspace <WS>      目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json                以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart        守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>      等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color            关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help                Print help
  -V, --version             Print version
```

## gld grant list

```text
列出新授权的范围、能力、状态和凭据元数据，不返回秘密或摘要

Usage: gld grant list [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld grant remove

```text
作废：下一次请求起它的令牌就不能用，刷新也换不来新的；它起的命令和委派的 Agent 一起停掉

Usage: gld grant remove [OPTIONS] <NAME>

Arguments:
  <NAME>

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld agent

```text
委派给本机 Agent 的任务：看、放行、拒绝、停、解除未知结局（AI 用 agent_manage 发起）

  gld agent ls              所有项目的委派：跑到哪、哪些等你放行、哪些等审核
  gld agent show 3f2a       一个任务的提示、recap、改了哪些文件、这次的 diff
  gld agent approve 3f2a    ask 档下放行（任务 id 给前 4 位以上就行）
  gld agent deny 3f2a       拒掉
  gld agent stop 3f2a       停掉在跑的
  gld agent dismiss 3f2a    在本机检查项目和进程后，解除未知结局造成的委派阻塞

项目要先开：gld set <项目> agent-delegation=ask（或 auto）。Agent 是全权跑的
（能动你账号能动的一切），做完交回 AI 审核。怎么用、风险在哪见
docs/concepts.md「把活委派给本机 Agent」和 docs/security.md。

Usage: gld agent [OPTIONS] <COMMAND>

Commands:
  list     所有项目的委派任务，新的在前 [alias: ls]
  show     一个任务的详情：提示、recap、改了哪些文件（各增删几行）、这次的 diff、交接报告、最后的输出
  approve  放行一个等你点头的任务（项目开的是 ask 档）；可以顺手换 Agent、模型、推理强度
  deny     拒掉一个等你点头的任务
  dismiss  在本机检查项目和进程后，解除未知结局造成的委派阻塞；不会停止进程
  stop     停掉在跑的（或作废还在等放行的）

Options:
  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld agent list

```text
所有项目的委派任务，新的在前

Usage: gld agent list [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld agent show

```text
一个任务的详情：提示、recap、改了哪些文件（各增删几行）、这次的 diff、交接报告、最后的输出

Usage: gld agent show [OPTIONS] <TASK>

Arguments:
  <TASK>  任务 id，给前 4 位以上就行

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld agent approve

```text
放行一个等你点头的任务（项目开的是 ask 档）；可以顺手换 Agent、模型、推理强度

  gld agent approve 3f2a                          照 AI 的提议跑
  gld agent approve 3f2a --agent claude           换一家（模型、强度用它的默认）
  gld agent approve 3f2a --model gpt-5.4 --effort high

Usage: gld agent approve [OPTIONS] <TASK>

Arguments:
  <TASK>


Options:
      --agent <AGENT>
          换成这家 Agent（档案名；不受项目 agents 名单限制，那份名单只管 AI 能选谁）

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --model <MODEL>
          用这个模型（这家得支持指定模型）

      --effort <EFFORT>
          用这个推理强度（这家得有推理强度参数，取值见 gld agent show 或 docs/concepts.md）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld agent deny

```text
拒掉一个等你点头的任务

Usage: gld agent deny [OPTIONS] <TASK>

Arguments:
  <TASK>

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld agent dismiss

```text
在本机检查项目和进程后，解除未知结局造成的委派阻塞；不会停止进程

Usage: gld agent dismiss [OPTIONS] <TASK>

Arguments:
  <TASK>

Options:
      --note <NOTE>     记录检查结果
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld agent stop

```text
停掉在跑的（或作废还在等放行的）

Usage: gld agent stop [OPTIONS] <TASK>

Arguments:
  <TASK>

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld logs

```text
查看服务日志尾部，或用 -f 持续跟随（-w 看某个项目自己的请求日志）

Usage: gld logs [OPTIONS]

Options:
  -s, --service <SERVICE>  mcp：服务的日志（给了 -w 就是那个项目的请求日志）| actions：项目的 GPT Actions [default: mcp]
                           [possible values: mcp, actions]
  -w, --workspace <WS>     目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json               以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
  -n, --lines <LINES>      显示最后 N 行 [default: 40]
  -f, --follow             持续跟随（Ctrl-C 退出）
      --no-autostart       守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>     等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>         数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color           关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help               Print help
  -V, --version            Print version
```

## gld health

```text
逐项检查本地 / 公网端点与 OAuth 元数据是否可达

Usage: gld health [OPTIONS]

Options:
  -s, --service <SERVICE>  mcp（默认）：服务 | actions：当前项目的 GPT Actions [default: mcp] [possible values:
                           mcp, actions]
  -w, --workspace <WS>     目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json               以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart       守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>     等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>         数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color           关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help               Print help
  -V, --version            Print version
```

## gld doctor

```text
体检：检查配置是否自洽，并给出每个问题的修复命令

Usage: gld doctor [OPTIONS]

Options:
      --probe           再实地探一次本地 / 公网端点和 OAuth 元数据（同 gld health）；不加它一个网络请求都不发
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --desktop         再让守护进程试着截 1 个像素，查 AI 跑的命令能不能截屏（macOS）；项目放行了 screencapture 时不加也查；没授权时系统可能弹授权框
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld tool

```text
直接调用工具内核：不接 AI 客户端也能验证 Agent 会看到什么

Usage: gld tool [OPTIONS] <COMMAND>

Commands:
  list    列出当前项目暴露给 AI 的工具（取决于它的 tool-profile） [alias: ls]
  schema  显示某个工具的完整定义与参数 Schema
  call    调用一个工具，打印结构化结果

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld tool list

```text
列出当前项目暴露给 AI 的工具（取决于它的 tool-profile）

Usage: gld tool list [OPTIONS]

Options:
      --served          改看正在跑的服务此刻给客户端的 tools/list（参数、指纹、构建提交），用来查客户端是否缓存了旧表
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld tool schema

```text
显示某个工具的完整定义与参数 Schema

Usage: gld tool schema [OPTIONS] <NAME>

Arguments:
  <NAME>  工具名，例如 read_file

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld tool call

```text
调用一个工具，打印结构化结果

参数三种写法： key=value    字符串；true / false / null / 数字 / [ 或 { 开头会按 JSON 解析 key:=json    强制按 JSON 解析，例如
limit:=100 key=@文件    读取文件内容作为字符串，适合 apply_patch 的补丁正文

例： gld tool call read_file path=src/main.rs gld tool call exec_command cmd='cargo test'
timeout_ms:=120000 gld tool call git_status

工具返回 ok=false 时退出码为 1，结构化结果照常打印，可以接 jq。 exec_command 跑的命令自己失败（退出非零、超时）不算 ok=false，退出码仍是 0：
脚本要判断命令结果，读结果里的 command_ok / exit_code。 没有守护进程时命令在这个命令行进程里跑，命令行退出前会停掉还在跑的
（不停就成了谁都管不着的孤儿）；下一次调用照样读得到它的结局和输出（运行记录）， 只是进程已经停了。要命令在后台一直跑，先 gld daemon start。

Usage: gld tool call [OPTIONS] <NAME> [ARG]...

Arguments:
  <NAME>
          工具名

  [ARG]...
          参数，见上面三种写法

Options:
      --args-json <JSON>
          直接给一段 JSON 对象作为参数，与上面的写法合并（这个优先）

  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断

          [env: GLD_WORKSPACE=]

      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）

      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）

      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）

      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）

          [env: GLD_HOME=]

      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）

  -h, --help
          Print help (see a summary with '-h')

  -V, --version
          Print version
```

## gld secret

```text
服务的凭据：看 / 自己定 / 重新生成（Bearer Token、OAuth 口令、Tunnel Token…）

Usage: gld secret [OPTIONS] <COMMAND>

Commands:
  list        列出凭据（默认脱敏，--reveal 明文）；给了 KEY 只看那一项 [alias: ls]
  set         自己定一项凭据（记得住的授权口令、Cloudflare Tunnel Token）；服务在跑会自动重启
  regenerate  重新生成一项凭据并返回新值；服务在跑会自动重启 [alias: regen]
  keys        列出所有凭据名及用途

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld secret list

```text
列出凭据（默认脱敏，--reveal 明文）；给了 KEY 只看那一项

Usage: gld secret list [OPTIONS] [KEY]

Arguments:
  [KEY]

Options:
      --reveal
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld secret set

```text
自己定一项凭据（记得住的授权口令、Cloudflare Tunnel Token）；服务在跑会自动重启

Usage: gld secret set [OPTIONS] <KEY> <VALUE>

Arguments:
  <KEY>
  <VALUE>

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld secret regenerate

```text
重新生成一项凭据并返回新值；服务在跑会自动重启

Usage: gld secret regenerate [OPTIONS] <KEY>

Arguments:
  <KEY>

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld secret keys

```text
列出所有凭据名及用途

Usage: gld secret keys [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld frp

```text
管理 FRP 服务器配置（--tunnel frp:<配置名> 引用它）

Usage: gld frp [OPTIONS] <COMMAND>

Commands:
  list    列出 FRP 服务器配置 [alias: ls]
  add     新增
  update  修改（只改给出的项）
  remove  删除（还被工作区引用时会拒绝，除非加 --force） [alias: rm]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld frp list

```text
列出 FRP 服务器配置

Usage: gld frp list [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld frp add

```text
新增

Usage: gld frp add [OPTIONS] --name <NAME> --server <SERVER>

Options:
      --name <NAME>
  -w, --workspace <WS>   目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json             以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --server <SERVER>  frps 地址，例如 frp.example.com
      --no-autostart     守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --port <PORT>      [default: 7000]
      --timeout <SECS>   等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --token <TOKEN>    frps token（保存在数据目录，不会出现在 list 输出里）
      --home <DIR>       数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color         关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help             Print help
  -V, --version          Print version
```

## gld frp update

```text
修改（只改给出的项）

Usage: gld frp update [OPTIONS] <ID>

Arguments:
  <ID>

Options:
      --name <NAME>
  -w, --workspace <WS>   目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json             以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --server <SERVER>
      --no-autostart     守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --port <PORT>
      --timeout <SECS>   等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --token <TOKEN>
      --home <DIR>       数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color         关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help             Print help
  -V, --version          Print version
```

## gld frp remove

```text
删除（还被工作区引用时会拒绝，除非加 --force）

Usage: gld frp remove [OPTIONS] <ID>

Arguments:
  <ID>

Options:
      --force           照删不误，留下悬空引用（那些工作区下次 start 会报"引用的 FRP 配置不存在"）
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld settings

```text
全局设置：出站代理、局域网访问、启动时恢复、全局 Agent 说明

Usage: gld settings [OPTIONS] <COMMAND>

Commands:
  list     显示全部全局设置 [alias: ls]
  proxy    全局出站代理（隧道进程使用）；不带参数时显示当前值
  runtime  运行时全局项：局域网访问、启动时恢复、可执行路径、全局 Agent 说明 [alias: set]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld settings list

```text
显示全部全局设置

Usage: gld settings list [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld settings proxy

```text
全局出站代理（隧道进程使用）；不带参数时显示当前值

Usage: gld settings proxy [OPTIONS]

Options:
      --mode <MODE>     none | system | manual
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --url <URL>       manual 模式的代理地址，例如 http://127.0.0.1:7890
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld settings runtime

```text
运行时全局项：局域网访问、启动时恢复、可执行路径、全局 Agent 说明

Usage: gld settings runtime [OPTIONS]

Options:
      --lan-access <true|false>
          允许服务 / Actions / 全局入口监听 0.0.0.0（默认只监听 127.0.0.1） [possible values: true, false]
  -w, --workspace <WS>
          目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json
          以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --restore-on-launch <true|false>
          守护进程启动时恢复上次运行的 GPT Actions（MCP 服务不看它：没被 gld stop 过就恢复） [possible values: true, false]
      --executable-paths <EXECUTABLE_PATHS>
          全局可执行文件搜索路径（换行或分号分隔）
      --no-autostart
          守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --ai-instructions <AI_INSTRUCTIONS>
          注入给所有项目 Agent 的全局说明
      --timeout <SECS>
          等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>
          数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --instruction-sources <INSTRUCTION_SOURCES>
          全局说明文件来源，逗号分隔（如 cursor,claude,codex）
      --no-color
          关闭彩色输出（也可设置环境变量 NO_COLOR）
      --skill-sources <SKILL_SOURCES>
          全局 Skill 来源，逗号分隔
      --custom-instruction-paths <PATHS>
          点名注入给所有项目的说明文件，逗号或换行分隔，可写 ~/；任何工具集都注入，传 "" 清空
      --custom-skill-paths <PATHS>
          额外的 Skill 目录，逗号或换行分隔，可写 ~/；传 "" 清空
      --hidden-skills <NAMES>
          本机装的 Skill 里不交给 AI 的，按名字，逗号分隔；传 "" 清空。项目自己的不受影响
  -h, --help
          Print help
  -V, --version
          Print version
```

## gld planning

```text
Goal / Plan 规划状态与人工验收（按项目）

Usage: gld planning [OPTIONS] <COMMAND>

Commands:
  list    显示当前模式、Goal / Plan 与执行台账 [alias: ls]
  mode    切换模式：direct（自由改）| plan（只读，AI 先出计划）| goal（写操作须绑定 Goal）
  goal
  plan
  waiver  人工批准或驳回 AI 申请的 waiver（豁免某条要求）

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld planning list

```text
显示当前模式、Goal / Plan 与执行台账

Usage: gld planning list [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld planning mode

```text
切换模式：direct（自由改）| plan（只读，AI 先出计划）| goal（写操作须绑定 Goal）

Usage: gld planning mode [OPTIONS] <MODE>

Arguments:
  <MODE>

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld planning goal

```text
Usage: gld planning goal [OPTIONS] <COMMAND>

Commands:
  create
  update
  accept  人工验收通过并归档
  reject  驳回验收，Goal 回到 active

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld planning goal create

```text
Usage: gld planning goal create [OPTIONS] --title <TITLE> --objective <OBJECTIVE>

Options:
      --title <TITLE>
  -w, --workspace <WS>            目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json                      以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --objective <OBJECTIVE>
      --criterion <CRITERIA>      可多次给出
      --no-autostart              守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --constraint <CONSTRAINTS>
      --timeout <SECS>            等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>                数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color                  关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help                      Print help
  -V, --version                   Print version
```

## gld planning goal update

```text
Usage: gld planning goal update [OPTIONS] <GOAL_ID>

Arguments:
  <GOAL_ID>

Options:
      --title <TITLE>
  -w, --workspace <WS>            目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json                      以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --objective <OBJECTIVE>
      --no-autostart              守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --status <STATUS>           active | paused | completed | awaiting_acceptance | archived |
                                  cancelled
      --constraint <CONSTRAINTS>
      --timeout <SECS>            等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --done <DONE>               已完成的验收项 id，逗号分隔
      --home <DIR>                数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --focus <FOCUS>             [possible values: true, false]
      --no-color                  关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help                      Print help
  -V, --version                   Print version
```

## gld planning goal accept

```text
人工验收通过并归档

Usage: gld planning goal accept [OPTIONS] <GOAL_ID>

Arguments:
  <GOAL_ID>

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld planning goal reject

```text
驳回验收，Goal 回到 active

Usage: gld planning goal reject [OPTIONS] <GOAL_ID>

Arguments:
  <GOAL_ID>

Options:
      --feedback <FEEDBACK>
  -w, --workspace <WS>       目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json                 以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart         守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>       等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>           数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color             关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help                 Print help
  -V, --version              Print version
```

## gld planning plan

```text
Usage: gld planning plan [OPTIONS] <COMMAND>

Commands:
  create
  update
  accept
  reject

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld planning plan create

```text
Usage: gld planning plan create [OPTIONS] --title <TITLE> --objective <OBJECTIVE>

Options:
      --title <TITLE>
  -w, --workspace <WS>         目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json                   以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --objective <OBJECTIVE>
      --goal <GOAL>
      --no-autostart           守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --step <STEPS>           可多次给出
      --timeout <SECS>         等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>             数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color               关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help                   Print help
  -V, --version                Print version
```

## gld planning plan update

```text
Usage: gld planning plan update [OPTIONS] <PLAN_ID>

Arguments:
  <PLAN_ID>

Options:
      --status <STATUS>  draft | active | paused | completed | awaiting_acceptance | archived |
                         cancelled
  -w, --workspace <WS>   目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json             以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --step <STEPS>     STEP_ID=STATUS[:备注]，可多次；STATUS 为
                         pending|in_progress|completed|blocked|skipped
      --focus <FOCUS>    [possible values: true, false]
      --no-autostart     守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>   等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>       数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color         关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help             Print help
  -V, --version          Print version
```

## gld planning plan accept

```text
Usage: gld planning plan accept [OPTIONS] <PLAN_ID>

Arguments:
  <PLAN_ID>

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld planning plan reject

```text
Usage: gld planning plan reject [OPTIONS] <PLAN_ID>

Arguments:
  <PLAN_ID>

Options:
      --feedback <FEEDBACK>
  -w, --workspace <WS>       目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json                 以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart         守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>       等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>           数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color             关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help                 Print help
  -V, --version              Print version
```

## gld history

```text
列出项目的历史会话档案（docs/history-session）

Usage: gld history [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld usage

```text
查看本次守护进程运行期间的请求次数与 Token 估算

Usage: gld usage [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld context

```text
查看会注入给 Agent 的说明文件与 Skill（--global 看用户级来源）

Usage: gld context [OPTIONS]

Options:
      --global          扫描用户主目录下各 IDE / Agent 的全局说明与 Skill 来源
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld daemon

```text
管理后台守护进程（启动 / 停止 / 状态 / 日志）

Usage: gld daemon [OPTIONS] <COMMAND>

Commands:
  start    在后台启动守护进程（已在运行则什么都不做）
  stop     请求守护进程退出，并等待它停掉所有服务
  restart  停止后重新启动（换完二进制用它）；服务断开片刻。有在跑的命令时不重启，列出来
  status   显示守护进程是否在运行、pid、运行时长、日志位置
  run      在前台运行守护进程（给 systemd / launchd 或排障用；Ctrl-C 优雅退出）
  logs     查看守护进程自身日志
  upgrade  不重启守护进程换工具实现（还不是零中断，见 docs/rfc/0008-continuous-upgrades.md）

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld daemon start

```text
在后台启动守护进程（已在运行则什么都不做）

Usage: gld daemon start [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld daemon stop

```text
请求守护进程退出，并等待它停掉所有服务

Usage: gld daemon stop [OPTIONS]

Options:
      --force           超时后强制结束进程树
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --if-idle         有在跑的命令时不停，列出来（launchd / systemd 管着守护进程、换完二进制要停它时用）
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --wait <SECS>     等待退出的秒数 [default: 20]
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld daemon restart

```text
停止后重新启动（换完二进制用它）；服务断开片刻。有在跑的命令时不重启，列出来

Usage: gld daemon restart [OPTIONS]

Options:
      --force           有在跑的命令也重启（会停掉它们）；守护进程 20 秒内不退就强制结束进程树
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld daemon status

```text
显示守护进程是否在运行、pid、运行时长、日志位置

Usage: gld daemon status [OPTIONS]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld daemon run

```text
在前台运行守护进程（给 systemd / launchd 或排障用；Ctrl-C 优雅退出）

Usage: gld daemon run [OPTIONS]

Options:
      --no-restore      不恢复上次运行的服务
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld daemon logs

```text
查看守护进程自身日志

Usage: gld daemon logs [OPTIONS]

Options:
  -n, --lines <LINES>   显示最后 N 行 [default: 50]
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
  -f, --follow          持续跟随
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld completions

```text
生成 shell 补全脚本

Usage: gld completions [OPTIONS] <SHELL>

Arguments:
  <SHELL>  bash | zsh | fish | powershell | elvish [possible values: bash, elvish, fish, powershell,
           zsh]

Options:
  -w, --workspace <WS>  目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断 [env: GLD_WORKSPACE=]
      --json            以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
      --no-autostart    守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
      --timeout <SECS>  等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
      --home <DIR>      数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld） [env: GLD_HOME=]
      --no-color        关闭彩色输出（也可设置环境变量 NO_COLOR）
  -h, --help            Print help
  -V, --version         Print version
```

## gld set 支持的字段

```text
字段                      取值                                   说明
name                      文本                                   显示名称
path                      已存在的目录                           项目根目录；换目录后服务会重启到新目录（旧目录里的历史档案留在原地）
tool-profile              compact | core | advanced | read-only  暴露给客户端的工具集（compact 为稳定聚合 API；core / advanced 保留兼容旧工具名）
permission-mode           trusted | dangerous                    工具权限模式；两个值现在行为完全一样（留着是为了老配置照样能读），见 docs/concepts.md
history-recording         true | false                           是否允许把会话检查点写入 docs/history-session
history-context           逗号分隔的编号，或空                   新会话注入哪些历史档案（有界快照）
allowed-commands          逗号分隔（支持 += 追加、-= 移除）      在默认白名单之外追加的命令（如 rg、gh、gh:write）；写成 only:cargo,git 则表示只允许这些。可用 allowed-commands+=gh 追加、-=rg 移除而不覆盖已有项。见 docs/security.md
confine-reads             true | false                           读工具只许读 Workspace 内（默认 true；关掉才能读隔壁仓库等外部路径）
command-policy            guarded | all                          AI 跑命令要过哪些关：guarded（默认）照白名单、装东西和危险命令要它先问你；all 一律放行，AI 能以你的账号跑任何命令，见 docs/security.md
agent-delegation          off | ask | auto                       AI 能不能把活委派给本机 Agent（codex、claude……，做完交回审核）：off 不能（默认）；ask 每次要你在本机 gld agent approve；auto 直接起
agent-approval            all | self                             委派出去的 Agent 怎么放权：all（默认）一键批准所有操作，能动你账号能动的一切；self 由 Agent 自行判断、自行批准（codex、claude、qwen 有这一档，别的起不来）
agents                    逗号分隔的档案名，或空                 AI 能委派给哪几家 Agent，填你有订阅、登过录的（如 codex,claude）；空表示所有档案都给它看
executable-paths          路径列表（换行或分号分隔）             额外的可执行文件搜索路径
ai-instructions           文本                                   注入 Agent 的工作区级说明
actions.port              1-65535                                Actions 本地监听端口
actions.auth              api_key | oauth | none                 Actions 认证方式
actions.oauth-client-id   文本                                   Actions OAuth Client ID
actions.shared-secrets    true | false                           Actions 使用共享密钥池
actions.confine-reads     true | false                           Actions 侧同上（默认 true）
actions.allowed-commands  逗号分隔（支持 += 追加、-= 移除）      Actions 侧同上（追加；only: 前缀表示只允许这些；可用 += / -= 增删而不覆盖）
actions.command-policy    guarded | all                          Actions 侧的命令关卡：guarded（默认）照白名单、装东西和危险命令要它先问你；all 一律放行，风险和 MCP 侧相同，见 docs/security.md
actions.tunnel            frp | cf | none                        Actions 公网隧道类型（cf 即 cloudflare）
actions.frp-profile       FRP 配置的名称或 id，或空              Actions 使用的 FRP 服务器配置
actions.frp-subdomain     子域名（小写字母 / 数字 / 连字符）     Actions FRP 子域名
actions.cloudflare-mode   quick | named                          Actions Cloudflare 隧道模式
actions.public-url        https:// 开头的 URL，或空              Actions 手动公网地址
actions.use-proxy         true | false                           Actions 隧道是否套用全局代理
actions.global-gateway    true | false                           Actions 通过全局共享入口暴露

用法：gld set <项目> tool-profile=read-only allowed-commands=rg,gh
服务本身的端口、认证、公网入口不在这里：gld upgrade --port / --auth，gld share --tunnel
```

## gld secret keys 密钥名一览

```text
凭据名                       属于        用途
oauth_password               服务        OAuth 授权页输入的口令
oauth_client_id              服务        OAuth 静态 Client ID（ChatGPT 这类自动注册的客户端用不到）
oauth_token_secret           服务        签发访问令牌的密钥；换了所有已授权的客户端都要重新授权
bearer_token                 服务        认证方式为 bearer 时客户端携带的 Token
cloudflare_token             服务        Cloudflare 固定域名的 Tunnel Token（只能 set，不能 regen）
openai_runtime_key           服务        OpenAI 隧道的 Runtime Key，tunnel-client 拿它连 OpenAI（只能 set，不能 regen）
openai_tunnel_key            服务        tunnel-client 转发请求时带的请求头，gld 自己生成、自己核对，不用填进 ChatGPT
actions_api_key              项目（-w）  Actions 认证方式为 api_key 时的 Key
actions_oauth_client_secret  项目（-w）  Actions OAuth Client Secret
actions_oauth_password       项目（-w）  Actions OAuth 授权口令
actions_oauth_token_secret   项目（-w）  签发 Actions Token 的密钥
actions_cloudflare_token     项目（-w）  Actions Named Cloudflare Tunnel 的 token
actions_frp_token            项目（-w）  覆盖 Actions 隧道使用的 frps token

服务的：gld secret ls|set|regen <KEY>     项目的 GPT Actions：gld secret ls|set|regen <KEY> -w <项目>
```
