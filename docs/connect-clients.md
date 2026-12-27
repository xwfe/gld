# 连接 AI 客户端

> **本页按当前源码写：**授权已统一为 grant 模型。API token、OAuth 确认口令、URL 连接地址的签发/轮换命令（`gld grant add --via token|oauth|url` / `gld grant rotate`）以及 OpenAI 隧道绑定命令（`gld grant bind-tunnel` / `unbind-tunnel`）均已接通（要求 CLI / daemon 同为协议 23）。
> 已发布旧版本的接入步骤不同，见 [v0.10.1 的 connect-clients.md](https://github.com/xwfe/gld/blob/v0.10.1/docs/connect-clients.md)。

**快速签发：**使用匹配协议 23 的 CLI / daemon，在本机按客户端接入方式创建：
`gld grant add <名称> [项目...] [--via token|oauth|url] [--write] [--service-access] [--ttl 30d]`；更换秘密用 `gld grant rotate <名称或完整 ID>`。
完整范围和默认值见[统一授权](concepts.md#统一授权gld-grant)，升级续接规则见[升级说明](install.md#升级)。

gld 只有**一个 MCP 服务**，你的项目都挂在它下面。客户端里只配这一条连接，AI 每次调用
用 `workspace` 参数（项目名或 id）选项目：

```bash
gld start ~/code/api       # 起服务，并把这个目录加进来
gld add ~/code/web         # 再加一个项目，服务在跑就立即生效
gld ls                     # 地址、凭据项、项目表
```

> 名词看不懂（工具集、公网入口、Planning…）先翻 [concepts.md](concepts.md)；授权模型细则见
> [统一授权](concepts.md#统一授权gld-grant) 与 [RFC-0015](rfc/0015-unified-client-access.md)。

## 四种凭据来源

每个网络 MCP 请求都必须由某条 grant 的一种凭据通过，匿名和旧服务凭据一律拒绝：

| 凭据来源 | 客户端怎么填 | 适用 |
| --- | --- | --- |
| API token | 请求头 `Authorization: Bearer <gld_token_v1.…>` | 能设请求头的客户端和程序（Claude Code、Codex、Cursor） |
| OAuth | 客户端不带凭据连 `/mcp`，按 401 里的发现信息注册并打开授权页，填服务 `oauth_password`（`gld ls --reveal`）或 `gld_oauth_v1.` 开头的确认口令 | ChatGPT 等走标准 OAuth 的客户端 |
| URL | 连接地址直接填 `…/mcp/connect/<gld_url_v1.…>` | 只能填 Server URI 的客户端（SuperAssistant 类） |
| OpenAI 隧道绑定 | ChatGPT 里按隧道 ID 连，不填凭据 | 只给 ChatGPT；隧道须显式绑定到一条 token 用途 grant |

三种凭据均用 `gld grant add [--via token|oauth|url]` 签发、用 `gld grant rotate` 轮换，OpenAI 隧道用 `gld grant bind-tunnel <grant名称>` 绑定；已有安装升级上来的服务级 `oauth_password` 与历史限定范围 OAuth grant 会自动纳入 `access/v1/grants.json`（升级前后已授权 OAuth 连接器无感续用；全新安装也可随时用 `gld grant add <名称> --via oauth` 创建独立确认口令，或用 `gld secret set` / `gld secret regen` 设置服务级 `oauth_password`）。
`gld grant ls` 只列元数据（不返回秘密），`gld grant rm` 撤销后下一次请求立即 401。

**旧静态 Bearer 与匿名模式不再接入。** 无前缀的静态 `bearer_token` 和 `noauth` 不再能通过任何 MCP 入口（改用 `gld grant add` 签发 `gld_token_v1.…`）；`noauth` 在任何监听地址上（包括 127.0.0.1）都被 `AUTH_REQUIRED` 拒绝。服务 `oauth_password` 仅在 OAuth 授权页确认使用，只有在你主动执行 `gld secret set` / `gld secret regen` 更新 `oauth_password` 或 `gld grant rm` 撤销时才会轮换/作废。

## 出错时返回什么

| 响应 | 含义 |
| --- | --- |
| `401 / AUTHENTICATION_FAILED` | 没带凭据，或凭据不对、过期、被撤销。`/mcp` 的 401 带 OAuth 发现信息；URL 和隧道入口的 401 不带 |
| `400 / INVALID_ORIGIN` | URL 入口的 `Origin` 头重复、为空或不是有效文本 |
| `403 / ORIGIN_NOT_ALLOWED` | URL 凭据对，但 `Origin` 不在创建时列出的名单里；`Origin: null` 永远不通过 |
| `403 / PROJECT_ACCESS_DENIED` | 凭据对，但 grant 不覆盖这个项目，或单工作区入口的项目没开 `confine-reads` |
| `403 / TUNNEL_NOT_BOUND` | 隧道密钥对，但这条隧道没绑定到可用的 grant（没绑、grant 已轮换/撤销/到期） |
| `503 / AUTH_NOT_READY` | 新授权文件还没初始化（一台 grant 都没建过）。建过又全部撤销是 401，不是 503 |
| `400 / CONFLICTING_CREDENTIAL_SOURCES` | 同一请求带了多个认证来源（如 Bearer 加隧道头） |

同一凭据来源内不会混用：OAuth 值不会当成 API token 重试，URL 秘密放到 `Authorization` 头也一样是 401。

## 本机客户端（Claude Code、Cursor、Codex 等）

用**本地地址** `http://127.0.0.1:<端口>/mcp`（默认端口 28764，`gld ls` 里那一行）。
能设请求头的客户端用 API token，走标准 OAuth 的客户端也可以先 `gld grant add <名称> --via oauth` 再不带凭据直接连（自动打开授权页时填入输出的 `gld_oauth_v1.` 确认口令）。

`gld grant add <名称> [项目...] [--write] [--ttl 30d]` 签发（省略项目=动态全部项目，默认只读、30 天），
token 只在创建时输出一次。拿到 API token 之后的配置：

Claude Code（`--scope user` 让所有目录都能用；不加的话只在当前目录生效，换个项目目录就看不到 gld）：

```bash
claude mcp add --transport http --scope user gld http://127.0.0.1:28764/mcp \
  --header "Authorization: Bearer <API token>"
```

Codex（令牌从环境变量读，启动 Codex 的那个 shell 里没有这个变量就连不上）：

```bash
export GLD_API_TOKEN=<API token>     # 写进 ~/.zshrc 才会一直生效
codex mcp add gld --url http://127.0.0.1:28764/mcp --bearer-token-env-var GLD_API_TOKEN
```

Cursor（写进全局的 `~/.cursor/mcp.json`；项目里的 `.cursor/mcp.json` 只对那一个项目生效）：

```json
{
  "mcpServers": {
    "gld": {
      "url": "http://127.0.0.1:28764/mcp",
      "headers": { "Authorization": "Bearer <API token>" }
    }
  }
}
```

连上后发给 AI：

> 先调用 list_workspaces，再分别对 api 和 web 调用 git_status，告诉我两个项目各自的分支和路径。

两个结果路径不同就是通了。报错对照见 [troubleshooting.md](troubleshooting.md) 和上面那张错误表。

## 只能填地址的客户端（DeepSeek 网页 + SuperAssistant）

DeepSeek 网页自己没有 MCP 连接器，靠 Chrome 扩展
[MCP SuperAssistant](https://chromewebstore.google.com/detail/mcp-superassistant/kngiafgkdnlkgmefdafaibkibegkcaef)。
这类客户端只有 Connection Type 和 Server URI 两栏，填不了请求头也不走 OAuth——用 **URL 凭据**：
把形如 `http://127.0.0.1:28764/mcp/connect/<gld_url_v1.…>` 的整串地址填进 Server URI，
**Connection Type 选 Streamable HTTP**（默认的 SSE 不行）。

在本机创建一条 URL 授权（省略 `--origin` 时默认只允许 Chrome 网上应用店版 SuperAssistant，默认有效期 8 小时）：

```bash
gld grant add superassistant --via url --ttl 8h
```

地址就是凭据，规则见 [security.md](security.md#浏览器专用地址也是凭据)：
预检 OPTIONS 同样核对秘密和 `Origin`；`Origin` 的比对在 HTTP 解析剥掉头值前后空白之后逐字符进行。拿到整串地址的人就能用，别贴进聊天或截图。更换地址运行 `gld grant rotate superassistant --ttl 8h`；旧 `/mcp/browser/…` 地址不再保留别名。

## ChatGPT（MCP 连接器）

ChatGPT 在 OpenAI 的服务器上，必须通过**公网 HTTPS** 地址访问，`127.0.0.1` 填进去会连不上；
唯一的例外是办法五的 OpenAI 隧道，它不要公网地址。

`gld share` 负责整件事：给服务配好公网入口、把服务拉起来、起隧道、打印地址和凭据。
公网入口用一个 `--tunnel` 参数表达，底下五种走法选一种，同时只能有一种：换成别的会停掉原来那条隧道、
清掉原来登记的地址，ChatGPT 里按旧地址建的连接器就连不上了。

（这五种写法在 `gld start` 和 `gld upgrade` 上完全一样：
启动时就想连公网用 `gld start --tunnel …`，之后要换地址用 `gld upgrade --tunnel …`。）

**`gld share` 不带 `--tunnel` 时沿用已经配好的入口**；一个都没配过才用 Cloudflare 临时地址。

### 办法一：Cloudflare 临时地址（零配置，先试试用）

```bash
brew install cloudflared   # Windows: winget install Cloudflare.cloudflared
gld share                  # 公网地址形如 https://xxx.trycloudflare.com/mcp（等价 --tunnel cf）
```

**每次服务重启地址都会变**，ChatGPT 里的连接器改不了地址，只能删了重建。适合试用，不适合长期。重复敲
`gld share` / `gld start` 不会重启服务，地址不会因此变；会重启服务、换地址的有：`gld restart`、`gld upgrade`
改任何一项、`gld daemon restart`、重启电脑。

### 办法二：Cloudflare 固定域名

需要一个 Cloudflare 账号和一条已创建的 Named Tunnel（固定隧道）。还没有的话：在 Cloudflare Zero Trust 控制台的
Networks → Tunnels 新建一条 Cloudflared 隧道，页面给的安装命令里 `--token` 后面那一长串就是 Tunnel Token
（不用照页面把 cloudflared 装成服务，gld 会自己拿 token 起它）；再在这条隧道的 Public Hostname 里把
`mcp.example.com` 指到 `http://127.0.0.1:<端口>`，端口填 `gld ls` 本地地址里那个，下文的回源端口就天然对齐。
控制台改版后菜单名可能不同。

有了隧道，把域名一起给：

```bash
gld share --tunnel cf:mcp.example.com
```

token 没配过的话，这条命令会当场问你要（输入不显示）。不想交互——比如写在
脚本里——放环境变量 `TUNNEL_TOKEN`（和 cloudflared 自己认的同名），或者用 `--token` 带上：

```bash
TUNNEL_TOKEN="$(cat ~/.config/cf-tunnel-token)" gld share --tunnel cf:mcp.example.com
gld share --tunnel cf:mcp.example.com --token <隧道 token>
```

两个都给时用 `--token` 的。给过一次 gld 就存下来，以后不用再给；环境变量里的会覆盖已经存着的那份，
所以 gld 用到它时会在终端提示一句。只有 `--tunnel cf:<域名>` 才读这个变量，临时地址、FRP、自建地址不受影响。

`--token` 写在命令行里，命令跑着的时候本机别的账号用 `ps` 看得到，也会进 shell 历史；
上面那样从文件或密码管理器读进环境变量就没有这两处。gld 起 cloudflared 时也是经环境变量把 token 交给它，
不放在它的命令行里。

**域名必须给。** 固定域名模式下 gld 不像 quick 那样能从 cloudflared 的输出里
读回地址——这个地址要写进 OAuth 元数据，cloudflared 那边也拿它建 ingress。
所以不给的话会当场报错告诉你怎么写，而不是等隧道起不来。

域名配过一次之后，`--tunnel cf:named` 就是"沿用已经配好的那个"；
`gld upgrade --tunnel cf:<新域名>` 换一个。写不写 `https://` 都行。

#### 云端的回源端口要和服务端口一致

固定隧道把请求转到本机哪个端口（回源地址），是 **Cloudflare 云端那份配置**说了算。
Tunnel Token 只用来连上隧道，gld 不会、也没法替你把云端的端口改成服务的端口。
假设云端回源填的是 `http://127.0.0.1:28767`，把服务端口对齐：

```bash
gld upgrade --port 28767
```

`--port` 只改本地监听端口，不动云端；已经连着的本机客户端也要跟着换端口。
两边对不上时，隧道进程照样在跑，公网却是 502——看着像 gld 坏了，
其实是云端把请求转到了一个没人监听的端口。

所以固定隧道起来之后 gld 会自己访问一次公网地址：不通就返回非零退出码，并在报错里
写出它预期的回源地址。已经起来的服务和隧道会留着，方便你改完云端配置直接复查。
两点别误会：公网有响应不等于 OAuth 全流程能走通；要确认就跑 `gld health`。

`start`、`share`、`upgrade` 三个命令给 token 都用 `--token` 或环境变量 `TUNNEL_TOKEN`；
旧写法 `--tunnel-token` 仍然认。

### 办法三：FRP 固定域名（自己有公网机器）

需要一台有公网 IP 的机器跑 frps，本机装 frpc（**要求 frp ≥ 0.52**，
gld 生成的是 TOML 配置，更早的版本只认 INI）：

```bash
brew install frpc          # Windows / Linux 见 https://github.com/fatedier/frp/releases
gld frp add --name 公司 --server frp.example.com --port 7000 --token <frps-token>
gld share --tunnel frp:公司   # 子域名默认 gld，要指定就加 --subdomain mcp
```

公网地址是 `https://<子域名>.<frps 域名>/mcp`。`frp:` 后面填的是上一步的名称（也认 id）。
填了不存在的名字会当场报错并列出已有的配置。

gld 生成的是 HTTP 类型的代理加子域名，所以 `frps.toml` 至少要有 `subDomainHost = "frp.example.com"` 和
`vhostHTTPPort = 8080`（少了后者代理注册不上），再把 `*.frp.example.com` 解析到 frps，由前面的反向代理
（Caddy / Nginx）终结 HTTPS、转到 8080。其他配置见 frp 官方文档。
**两台机器上的 gld 连同一台 frps 时，子域名要错开**（都用默认的 gld 会撞）。

### 办法四：已经有公网地址（自建反向代理）

自己用 Caddy / Nginx 把 `https://mcp.example.com` 转到服务的本地端口时，gld 不需要起隧道，
只要知道对外地址是什么（它要写进 OAuth 元数据）：

```bash
gld share --tunnel https://mcp.example.com/mcp
```

地址末尾那个 `/mcp` 写不写都行：存下来的是基地址，端点是拼出来的，
所以从客户端复制过来的完整地址可以直接粘，不会变成 `…/mcp/mcp`。
反代要把根级的 `/.well-known/oauth-authorization-server/` 和 `/.well-known/oauth-protected-resource/`
也转过来，否则 OAuth 客户端找不到授权页。公网地址带路径前缀时，well-known 在前缀之前
（比如 `/.well-known/oauth-protected-resource/hub/mcp`），只转 `<前缀>/` 不够。

### 办法五：OpenAI 隧道（不要域名、不开端口，只给 ChatGPT）

OpenAI 官方的 [Secure MCP Tunnel](https://developers.openai.com/api/docs/guides/secure-mcp-tunnels)：
本机跑一个 `tunnel-client`，它只往外连 OpenAI，把 ChatGPT 发来的请求取回来交给 gld。
没有公网地址，互联网上找不到这台机器。

先在 OpenAI Platform 做两件事，gld 替不了：

1. 组织设置的 Tunnels 里建一条隧道，**关联上你要用的 ChatGPT 工作区**（只属于 Platform 组织不够，
   ChatGPT 里会选不到），记下 `tunnel_` 开头的隧道 ID。建隧道要 Tunnels Read + Manage 权限。
2. 准备一把 Runtime Key（`sk-…`），要有 Tunnels Read + Use 权限。新分配的权限最长 30 分钟才生效。

```bash
brew install openai/tools/tunnel-client     # Windows / Linux：发布页下 zip，把 tunnel-client-runtime 放进 PATH
gld share --tunnel openai:tunnel_0123…       # Runtime Key 没配过会当场问（输入不显示）
```

不想交互就放环境变量 `CONTROL_PLANE_API_KEY`（和 tunnel-client 自己认的同名），或者 `--token <key>`；
给过一次就存成服务凭据 `openai_runtime_key`。gld **不认** `OPENAI_API_KEY`：那多半是你调 API 的 key，不是隧道的。
发布页是 <https://github.com/openai/tunnel-client/releases>；macOS 上直接下的 zip 没做公证，会被系统拦，所以用 brew。

ChatGPT 里：Plugins → `+` → Add custom MCP server，**Connection 选 Tunnel**，选这条隧道（或贴隧道 ID），
认证选不需要认证的那项。`gld ls` 最后一行也写着这句。

**怎么认证的。**gld 自己生成一把服务凭据 `openai_tunnel_key`，起 tunnel-client 时让它给每个转发进来的请求加上
请求头 `X-Gld-Tunnel-Key`。这把密钥只证明"请求是这条隧道转来的"，本身不带权限：
隧道必须**显式绑定**到一条 token 用途的 grant，能做哪些项目、能不能写，完全取所绑 grant 当前的权限。
绑定记在 `access/v1/grants.json` 的 `tunnel_bindings` 里，授权细则见
[新隧道授权边界](security.md#openai-隧道需要显式授权绑定) 和 [统一授权](concepts.md#统一授权gld-grant)。
换隧道密钥：`gld secret regen openai_tunnel_key`（服务和隧道一起重启，ChatGPT 那边不用动；换了密钥绑定的隧道 ID 也要重新绑）。

启动隧道前先创建一条 token 类型的 grant 并绑定到隧道（已配过隧道 ID 时 `--tunnel` 可省略）：

```bash
gld grant add chatgpt-tunnel --write
gld grant bind-tunnel chatgpt-tunnel --tunnel tunnel_0123…
gld share --tunnel openai:tunnel_0123…
```

没绑定（或所绑 grant 轮换、撤销、到期）时，`gld share` 会报 `403 / TUNNEL_NOT_BOUND` 并提示运行 `gld grant bind-tunnel`（轮换 token 后重跑一次 `gld grant bind-tunnel chatgpt-tunnel` 即可同步新修订号并保留会话身份）；解除绑定用 `gld grant unbind-tunnel`。

**官方限制：**单个请求从排队到回包最长 120 秒，请求或回包最大 10 MiB，每条隧道每分钟 600 次。
gld 单次调用最多等 30 秒（经目标机的调用最多 60 秒）、回包最大 1 MiB，都在范围内。

**起不来时**，`gld share` 的报错里附着 tunnel-client 日志的最后几行，完整的在
`~/.config/gld/logs/hub/tunnel-client.log`（`gld logs` 也有）。gld 只等它在本机就绪：它的 `/readyz` 回 200，
说明它带着请求头连得上服务。它的启动探测被服务拒绝时 `/readyz` 回 503，gld 会再用同一把请求头问一次服务，
如果原因是隧道没绑定 grant 就直接这样报出来。连 OpenAI 那一段（隧道 ID 不对、Runtime Key 不对或权限不够）不在这个检查里，
`gld share` 成功了 ChatGPT 还是选不到、连不上，就看这份日志。

这一节是对着 tunnel-client v0.0.18 的源码写的，还没在真的 OpenAI 隧道上跑过（审查 §70）。

### 关掉公网入口

```bash
gld share --off            # 停隧道、清掉公网地址，本地地址照常可用
```

### 在 ChatGPT 里配置

1. 设置 → 账户安全与登录（Security and login）→ 打开“开发人员模式”（Developer mode，允许添加未验证的 MCP 连接器）。
2. 左侧“插件” → `+` 新建 → 选 MCP，粘贴 `gld ls` 里的**公网地址**（以 `/mcp` 结尾）。
3. 认证走标准 OAuth：ChatGPT 支持动态注册，通常不用填 Client ID / Secret；
   先在本机运行 `gld grant add chatgpt --via oauth --write`（需要用户级 Prompt、本机 MCP 或托管空间再加 `--service-access`），
   保存连接器后进入授权页，输入一次性输出的确认口令（`gld_oauth_v1.` 开头；已有升级环境也可继续填原服务 `oauth_password`）。填哪条 grant 的口令，这个客户端就绑到哪条 grant。
4. 新建一个启用了该插件的对话，发送：
   “请先调用 list_workspaces，再对其中一个项目调用 git_status，告诉我它的目录和 Git 状态。”

看不到新增工具时，要点一次 Refresh，只开新对话没用，见下面
[装好的连接器什么时候要动](#装好的连接器什么时候要动)。连不上先跑 `gld health`，
它会分别告诉你本地 `/mcp`、公网 `/mcp`、OAuth 元数据哪一项不通。

### 装好的连接器什么时候要动

ChatGPT 的连接器（网页上叫"插件"）建好之后，大多数操作都碰不到它。会碰到的分三档，从轻到重：
**点 Refresh**、**重新授权**、**删了重建**。先看你要做的事在哪一档。

**什么都不用做**：

- 升级 gld，而且升级前后 `gld tool list --served` 的指纹没变（怎么比见[安装 · 升级](install.md#升级)；
  包括跨越统一授权版本的升级，原有 OAuth 口令与已签发令牌均自动无感延续）
- `gld restart`、`gld stop` + `gld start`、守护进程重启——固定公网地址下没影响（服务断开零点几秒，在跑的命令会被停掉，
  见[安装 · 升级](install.md#升级)）
- 重启电脑：配了[开机自启](daemon.md#开机自启)就什么都不用管；没配的话守护进程不会自己回来，期间
  ChatGPT 只报连不上，**连接器不用删**，`gld daemon start` 一次（上次 `gld start` 过的服务会跟着回来）
  就好了
- `gld add` / `gld rm` / `gld set`（改项目，包括项目自己的 `tool-profile`）——服务每次调用都重新读项目表；
  项目的工具集只在调用时生效，服务发给客户端的工具表不变
- 建别的 grant——已经连好的连接器不受影响，它绑的还是自己那条 grant

**要点 Refresh**——服务发给客户端的工具表变了。ChatGPT 只在建连接器和点 Refresh 时拉工具表
（`tools/list`），开新对话、gld 重启都不会让它重拉：

| 操作 | 工具表怎么变 |
| --- | --- |
| 升级 gld，升级前后指纹不一样 | 新版加了、删了工具或参数，或者改了说明 |
| `gld mcp on` 开第一个 / `gld mcp off` 关掉最后一个 | 多出 / 少了 `list_mcp_tools` 这三个 |
| `gld remote add` 加第一个远端项目 / 删掉最后一个；有了第一个 / 没了最后一个能写的远端项目（默认就能写，`--mode read` 的不算） | 多出 / 少了 `remote_*` 那几个 |
| `gld upgrade --tool-profile …` | 整张表换了 |

不刷新的后果：新工具、新参数 AI 看不见；已经没有的工具 AI 还会去调，拿到 `Unknown tool`。怎么刷：

1. 打开 <https://chatgpt.com/plugins>（要先开开发人员模式：设置 → 账户安全与登录（Security and login）→ 开发人员模式（Developer mode）），
   点进 gld 这条连接，点 **Refresh**。**不用删，授权也不用重来。**
2. 开一个新对话：旧对话继续用旧表。
3. 核对刷新真的到了 gld：`gld logs -n 50` 里依次有 `method=server/discover`（回 Method not found，正常，
   见[排障](troubleshooting.md#客户端连不上)）、`method=initialize`、`method=tools/list`，`auth=` 后面是
   这条连接器自己的 `caller-v1:…` 主体标记。
4. 核对 ChatGPT 手上的表：在新对话里问它**它自己看到的**工具定义里有没有这次新加的东西，要它逐条答有或
   没有。别拿 `server_info` 里的 `connection.tools_fingerprint` 当证据：那是 gld 按自己发出去的表算的，
   ChatGPT 用旧表时它照样对得上（详见[排障 · 核对客户端拿到的工具表](troubleshooting.md#核对客户端拿到的工具表)）。

每条 grant 连的连接器看到的是它那一份（只读的更少），要刷也是各刷各的。

**要重新授权，但连接器留着**——ChatGPT 会自己提示重新连接，在授权页输一次口令即可：

| 操作 | 为什么 | 授权页填什么 |
| --- | --- | --- |
| 主动改了服务 `oauth_password`（`gld secret set` / `gld secret regen`）或轮换了这条 grant 的凭据 | 旧修订号的 access、refresh 和旧口令一起作废（常规版本升级不会触发） | 新口令 |
| 超过 90 天没用过 | 刷新令牌也过期了 | 当前 `oauth_password` 或这条 grant 的确认口令 |
| `gld grant rm` 之后又重新启用或新建了一条给同一个客户端 | 旧 grant 的令牌全部作废 | 新口令 |

**要删了重建**：

| 操作 | 为什么 |
| --- | --- |
| 公网地址变了：用 `--tunnel cf` 临时地址时服务一重启、`gld upgrade --tunnel cf:新域名`、换 frp 子域名 | ChatGPT 的连接器改不了地址 |
| 数据目录没了（删了 `~/.config/gld`、换了 `GLD_HOME`、换了台机器又没带备份） | 授权存储、签名密钥、ChatGPT 注册的客户端都在里面，没有第二份 |
| `gld grant rm` 之后不再给这个客户端开 | 它的令牌 401，留着也用不了 |

**所以长期用就选固定地址**（`cf:mcp.example.com`、frp 固定子域名、自建反代），别动数据目录。
改端口（`gld upgrade --port …`）不在此列：公网地址没变，连接器照常能用，但隧道那边的回源端口要跟着改，否则是连不上（502），不是认证问题。

## 另一台机器上的项目

项目在另一台机器上、并且那台机器用 [ccnm](https://github.com/xwfe/ccnm) 管着时，
把它作为远端项目加进同一个服务，客户端那边什么都不用改：

```bash
gld remote add prod          # prod 是 ccnm 里的项目名；默认能改能跑，只读加 --mode read
```

远端项目的工具是另一套（`remote_*`），怎么用、多台机器时怎么点名、有什么限制见
[concepts.md](concepts.md#成员还可以在别的机器上)。

## 自定义 GPT（GPT Actions）

不支持 MCP 连接器的场景（自定义 GPT 的 Actions），用 OpenAPI 网关。**它还是一个项目一个**：
自定义 GPT 导入的是一个项目的 OpenAPI 文档，服务没有 OpenAPI 版。

```bash
gld start -s actions       # 在项目目录里；起的是这个项目的 GPT Actions
gld ls <项目>              # 看 “GPT Actions” 段的 OpenAPI 地址与 API Key
```

在 GPT 编辑器的 Actions 页面 “Import from URL” 粘贴 OpenAPI 地址；
认证选 API Key（Bearer），值为 `gld secret ls actions_api_key --reveal -w <项目>`。

Actions 也要公网地址时，`gld share` 加 `-s actions`（上面五种走法都适用，这条隧道属于那个项目）：

```bash
gld share -s actions
```

Actions 那条线路的字段（端口、认证、隧道）写成 `actions.<字段>`：`gld fields --all`。
Actions 的身份和授权独立于 MCP 的 grant 模型，不受统一接入影响。

## 老配置：经全局入口挂公网

以前服务（那时叫聚合入口 hub）上公网还有一条路：经全局入口，地址是
`<入口域名>/hub/mcp`。这样配过的老配置照旧能用（`gld ls` 的"公网入口"一行会写
"经全局入口"），但它不再出现在帮助里：服务现在有自己的隧道，`gld share --tunnel …`
一条命令就够，地址也更短。要换过去：

```bash
gld share --tunnel frp:公司     # 或 cf:<域名>、https://…；会同时关掉经全局入口那条路
```

换了公网地址，ChatGPT 里的连接器要删了重建（见上面那张表）。
