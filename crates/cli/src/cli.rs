//! clap 定义。帮助文本是给第一次接触的人看的：每个子命令都说明它做什么、
//! 什么时候用、常见的下一步是什么。
//!
//! 命令面在 RFC-0004 收过一次：只有一个 MCP 服务，项目挂在它下面，增删改查
//! 都是顶层的一个词。老命令（`ws`、`destroy`、`hub`、`ps`、`tunnel`、`gateway`、
//! 各处的 `show`）还认，只是不进帮助。

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

const AFTER_HELP: &str = "\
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

更多：docs/cli.md（完整命令参考）、docs/daemon.md（后台进程说明）";

/// `gld --version` 的那一行：版本号后面带构建提交，`gld 0.8.3 (4a6d0983a19b)`。
///
/// 版本号只在发版时改，没发版的构建全报同一个号，光看它分不清跑的是哪份代码
/// （2026-10-18 换了二进制，用户看 `gld --version` 没变，问是不是没换上，审查 §35）。
/// 不知道提交（从 tarball 编译）就只有版本号。`scripts/package.sh` 认这两种写法。
fn version_text() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| match gld_core::BUILD_COMMIT {
        Some(commit) => format!("{} ({commit})", env!("CARGO_PKG_VERSION")),
        None => env!("CARGO_PKG_VERSION").to_string(),
    })
}

#[derive(Debug, Parser)]
#[command(
    name = "gld",
    version = version_text(),
    about = "把本地项目变成 AI 可通过 MCP 直接开发的工作区：一个服务，多个项目，常驻后台",
    long_about = "gld 在后台跑一个 MCP Streamable HTTP 服务，把登记进来的项目目录都挂在它下面：\
客户端只配一条连接，AI 每次调用用 workspace 参数选项目，项目之间互不串。\
需要时能通过 FRP / Cloudflare 隧道暴露到公网。\n\n\
服务运行在一个后台守护进程里：第一次执行 gld start 时自动拉起，之后关闭终端也不受影响；\
gld daemon status 可以随时查看它是否在跑。",
    after_help = AFTER_HELP,
    propagate_version = true,
    disable_help_subcommand = true
)]
pub struct Cli {
    #[command(flatten)]
    pub global: GlobalOpts,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Args)]
pub struct GlobalOpts {
    /// 目标项目：id、id 前缀（≥4 位）、名称或路径；省略时按当前目录推断
    #[arg(
        short = 'w',
        long,
        global = true,
        env = "GLD_WORKSPACE",
        value_name = "WS"
    )]
    pub workspace: Option<String>,

    /// 以 JSON 输出结果（脚本友好；提示信息仍走 stderr）
    #[arg(long, global = true)]
    pub json: bool,

    /// 守护进程未运行时不要自动拉起（需要它时以退出码 3 报错）
    #[arg(long, global = true)]
    pub no_autostart: bool,

    /// 等待守护进程响应的秒数（默认 30，启动服务 / 隧道类为 180）
    #[arg(long, global = true, value_name = "SECS")]
    pub timeout: Option<u64>,

    /// 数据目录（等价于环境变量 GLD_HOME，默认 ~/.config/gld）
    #[arg(long, global = true, env = "GLD_HOME", value_name = "DIR")]
    pub home: Option<PathBuf>,

    /// 关闭彩色输出（也可设置环境变量 NO_COLOR）
    #[arg(long, global = true)]
    pub no_color: bool,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// 启动 MCP 服务；给了目录（或当前目录就是项目）会顺带把它加进来
    ///
    ///   gld start                          起服务；当前目录是项目、或者还一个项目都没有时，顺带加当前目录
    ///   gld start ~/code/api               起服务，并把这个目录加进来
    ///   gld start --tunnel cf:mcp.example.com
    ///                                      顺带配好公网入口，起完直接打印连接信息
    ///
    /// 守护进程没在跑会自动拉起，之后关掉终端服务也照常在。
    /// -s actions 起的是这个项目的 GPT Actions（自定义 GPT 用），它还是一个项目一个。
    #[command(verbatim_doc_comment)]
    Start(StartArgs),

    /// 停止服务（项目、配置、凭据都不动）
    ///
    ///   gld stop              MCP 服务，连同各项目的 GPT Actions
    ///   gld stop -s actions   只停当前项目的 GPT Actions
    ///
    /// 连守护进程一起退出用 gld daemon stop；要删项目用 gld rm。
    #[command(verbatim_doc_comment)]
    Stop(StopArgs),

    /// 重启服务
    ///
    /// 改端口 / 认证 / 凭据不需要它——upgrade 和 secret set 会自己重启服务。
    /// 用得上它的场景：改了全局设置（gld cfg runtime），或服务卡住了想踢一脚。
    #[command(verbatim_doc_comment)]
    Restart(ServiceArgs),

    /// 服务、公网入口和项目的一览
    #[command(alias = "ps")]
    Status,

    /// 客户端要填的地址、凭据，和所有项目；给项目名就看这个项目的配置
    ///
    ///   gld ls                  服务的地址、凭据（脱敏）和项目表
    ///   gld ls api              项目 api 的配置
    ///   gld ls --reveal         凭据显示明文（OAuth 授权页填 oauth_password；API token 用 gld grant add 创建）
    #[command(verbatim_doc_comment, visible_alias = "ls")]
    List(ListArgs),

    /// 加项目：登记目录并加入服务（服务在跑就立即生效，不用重启）
    ///
    ///   gld add                 当前目录
    ///   gld add ~/code/api ~/code/web
    ///   gld add . --name api    起个名字（默认是目录名）
    ///   gld add api ~/code/api  名字写在前面也行（那个词不是目录时）
    ///
    /// 给了几个目录，先全部核对存在再加；有一个不存在就一个都不加。
    /// 另一台机器上 ccnm 管着的项目用 gld remote add。
    #[command(verbatim_doc_comment)]
    Add(AddArgs),

    /// 删项目：从服务里拿掉，并删掉它在 gld 这边的配置和凭据（项目文件一个字节都不动）
    ///
    ///   gld rm api              按名称 / 路径 / id 指定，可以一次给多个
    ///   gld rm                  当前目录对应的项目
    ///   gld rm --all -y         全部项目，不询问
    ///
    /// 远端项目（gld remote add 加的）也用它删。
    #[command(verbatim_doc_comment, visible_alias = "rm", alias = "destroy")]
    Remove(RemoveArgs),

    /// 清理：删掉目录已经不在的项目，和已删项目留在数据目录里的日志、记录
    ///
    ///   gld prune             列出来，确认后删（-y 不问）
    ///   gld prune --dry-run   只列，不删
    ///
    /// 只是搬了目录、还要这个项目：先 gld upgrade <项目> --path <新目录>，它就不算了。
    /// 里面还有命令或 Agent 在跑的那几项这次不动；项目文件本身一个都不碰。
    #[command(verbatim_doc_comment)]
    Prune(PruneArgs),

    /// 改项目配置：gld set api tool-profile=read-only（字段见 gld fields）
    ///
    ///   gld set tool-profile=read-only              当前目录对应的项目
    ///   gld set api allowed-commands+=gh            追加白名单命令（-= 移除，= 整值替换）
    ///
    /// 下一次调用就生效，不用重启。服务本身的端口、认证、公网入口用 gld upgrade / gld share。
    #[command(verbatim_doc_comment)]
    Set(SetArgs),

    /// 列出 set 支持的项目字段及取值（--all 连 GPT Actions 那条线路一起列）
    Fields {
        /// 连 actions.* 一起列出
        #[arg(long)]
        all: bool,
    },

    /// 给服务拿一个公网 HTTPS 地址（ChatGPT 只能连公网，127.0.0.1 填进去连不上）
    ///
    /// 它把「配公网入口 → 起服务 → 查连接信息」三步合成一步：
    ///   gld share                             沿用已配好的入口；一个都没配就用 Cloudflare 临时地址
    ///   gld share --tunnel cf:mcp.example.com Cloudflare 固定域名，要 Tunnel Token（没配过会当场问）
    ///   gld share --tunnel frp:公司           FRP 固定域名，子域名默认 gld
    ///   gld share --tunnel openai:tunnel_…    OpenAI 隧道，ChatGPT 按隧道 ID 连（要 Runtime Key，没配过会当场问）
    ///   gld share --tunnel https://x.com/mcp  已经有公网地址（自建反代等），只登记不起隧道
    ///   gld share --off                       关掉公网入口，只留本地地址
    ///
    /// 公网入口意味着"在你电脑上跑命令"这件事对外可达，而且一把凭据能进全部项目。
    /// 开之前请读 docs/security.md。
    #[command(verbatim_doc_comment)]
    Share(ShareArgs),

    /// 改服务配置（端口 / 认证 / 工具集 / 公网入口），改完自动重启；也能改项目的目录和名称
    ///
    ///   gld upgrade --port 30001                          服务的端口
    ///   gld upgrade --tunnel https://new.example.com/mcp  换公网地址
    ///   gld upgrade --off                                 关掉公网入口
    ///   gld upgrade api --path ~/code/api-v2              项目搬了目录
    ///
    /// 项目的其余字段见 gld fields 与 gld set。换 gld 版本用 gld update。
    #[command(verbatim_doc_comment)]
    Upgrade(UpgradeArgs),
    /// 换 gld 版本：下载对应 Release 的安装脚本，核对、替换，按需重启守护进程
    ///
    ///   gld update                  装最新发布
    ///   gld update --version v0.11.0  装指定版本
    ///   gld update --check          只看当前和最新版本
    ///
    /// ChatGPT 连接器不用删，也不用重新授权；工具表变了才需要在连接器里点一次 Refresh。
    #[command(verbatim_doc_comment, disable_version_flag = true)]
    Update(UpdateArgs),

    /// 远端项目：另一台机器上由 ccnm 管着的 workspace，经 ccnm mcp bridge 访问
    #[command(subcommand)]
    Remote(RemoteCmd),

    /// 原生节点：登记机器，用一条出站连接共享指定项目（默认只读）
    #[command(subcommand)]
    Node(NodeCmd),

    /// 用一次性邀请配对，生成目标机的私有节点配置
    Join(JoinArgs),
    /// 让目标机退出 Hub：删除本机节点配置和凭据，不碰项目文件；Hub 上的登记由操作员撤销
    Leave(LeaveArgs),

    /// 专用 API token：默认动态全部项目、只读，可指定范围并随时轮换或撤销
    ///
    ///   gld grant add mobile                  当前及以后登记的全部项目，只读
    ///   gld grant add client api --write      只开 api，可写；先运行 gld start 以当前目录解析项目
    ///   gld grant rotate mobile --ttl 30d     立即替换秘密，保持 grant 和会话身份
    ///   gld grant ls                          范围、权限和期限，不显示秘密
    ///   gld grant rm alice                    立即作废，并停掉它起的命令和委派的 Agent
    ///
    /// 创建和轮换成功时只输出一次 token；客户端在标准 /mcp 地址使用 Bearer token。
    /// OAuth/URL 的创建命令尚未接通。--write 仍受项目配置限制，不是操作系统沙箱。
    ///
    /// 写入和命令以服务账号执行，项目范围不是操作系统沙箱；项目工具、命令策略和
    /// Agent 委派配置仍然生效。只给可信客户端显式开启 --write。
    #[command(subcommand, verbatim_doc_comment)]
    Grant(GrantCmd),

    /// 委派给本机 Agent 的任务：看、放行、拒绝、停、解除未知结局（AI 用 agent_manage 发起）
    ///
    ///   gld agent ls              所有项目的委派：跑到哪、哪些等你放行、哪些等审核
    ///   gld agent show 3f2a       一个任务的提示、recap、改了哪些文件、这次的 diff
    ///   gld agent approve 3f2a    ask 档下放行（任务 id 给前 4 位以上就行）
    ///   gld agent deny 3f2a       拒掉
    ///   gld agent stop 3f2a       停掉在跑的
    ///   gld agent dismiss 3f2a    在本机检查项目和进程后，解除未知结局造成的委派阻塞
    ///
    /// 项目要先开：gld set <项目> agent-delegation=ask（或 auto）。Agent 是全权跑的
    /// （能动你账号能动的一切），做完交回 AI 审核。怎么用、风险在哪见
    /// docs/concepts.md「把活委派给本机 Agent」和 docs/security.md。
    #[command(subcommand, verbatim_doc_comment)]
    Agent(AgentCmd),

    /// 本机装好的 MCP server：看装了哪些、开哪几个经服务转给 AI、试着起一个
    ///
    ///   gld mcp ls                     ~/.claude.json 和 ~/.codex/config.toml 里装了哪些、开了哪些
    ///   gld mcp on context7 deepwiki   开：连上服务的 AI 用 list_mcp_tools / call_mcp_tool 调它们
    ///   gld mcp off context7           关（--all 全关）
    ///   gld mcp test context7          在守护进程里起一次：起不起得来、有哪些工具
    ///
    /// 默认一个都不开。AI 经服务调它们，和你在本机 Claude Code 里调一样：Filesystem、
    /// desktop-commander 这类能读写整个主目录。服务挂了公网入口时尤其想清楚再开。
    #[command(subcommand, verbatim_doc_comment)]
    Mcp(McpCmd),

    /// 本机桌面执行器预检；不接入现有守护进程、不安装或公开控制工具
    #[command(subcommand)]
    Computer(ComputerCmd),

    /// 桌面能力的准备工作：提前办好系统授权，AI 用的时候才不会卡在没人点的弹框上
    #[command(subcommand)]
    Desktop(DesktopCmd),

    /// 查看服务日志尾部，或用 -f 持续跟随（-w 看某个项目自己的请求日志）
    // 隐藏别名：git 是 log、docker 是 logs，两边习惯的人都不该被一句
    // "unrecognized subcommand" 拦住。不用 visible_alias 是因为它只防手滑，
    // 不值得占帮助里的一行。
    #[command(alias = "log")]
    Logs(LogsArgs),

    /// 逐项检查本地 / 公网端点与 OAuth 元数据是否可达
    Health(HealthArgs),

    /// 体检：检查配置是否自洽，并给出每个问题的修复命令
    Doctor {
        /// 再实地探一次本地 / 公网端点和 OAuth 元数据（同 gld health）；不加它一个网络请求都不发
        #[arg(long)]
        probe: bool,
        /// 再让守护进程试着截 1 个像素，查 AI 跑的命令能不能截屏（macOS）；项目放行了 screencapture 时不加也查；没授权时系统可能弹授权框
        #[arg(long)]
        desktop: bool,
    },

    /// 直接调用工具内核：不接 AI 客户端也能验证 Agent 会看到什么
    #[command(subcommand)]
    Tool(ToolCmd),

    /// 服务的凭据：看 / 自己定 / 重新生成（Bearer Token、OAuth 口令、Tunnel Token…）
    #[command(subcommand)]
    Secret(SecretCmd),

    /// 管理 FRP 服务器配置（--tunnel frp:<配置名> 引用它）
    #[command(subcommand)]
    Frp(FrpCmd),

    /// 全局设置：出站代理、局域网访问、启动时恢复、全局 Agent 说明
    #[command(subcommand, visible_alias = "cfg")]
    Settings(SettingsCmd),

    /// Goal / Plan 规划状态与人工验收（按项目）
    #[command(subcommand)]
    Planning(PlanningCmd),

    /// 列出项目的历史会话档案（docs/history-session）
    History,

    /// 查看本次守护进程运行期间的请求次数与 Token 估算
    Usage,

    /// 查看会注入给 Agent 的说明文件与 Skill（--global 看用户级来源）
    Context(ContextArgs),

    /// 管理后台守护进程（启动 / 停止 / 状态 / 日志）
    #[command(subcommand)]
    Daemon(DaemonCmd),

    /// 生成 shell 补全脚本
    #[command(alias = "completion")]
    Completions {
        /// bash | zsh | fish | powershell | elvish
        shell: clap_complete::Shell,
    },

    // ---- 以下是 RFC-0004 之前的命令，还认，不进帮助 ----
    /// 管理项目（旧写法；现在是顶层的 add / ls / set / rm / fields）
    #[command(subcommand, alias = "ws", hide = true)]
    Workspace(WorkspaceCmd),

    /// 服务本身的旧命令组（现在是顶层的 start / stop / ls / upgrade / remote）
    #[command(subcommand, hide = true)]
    Hub(HubCmd),

    /// GPT Actions 的隧道（MCP 服务的公网入口用 gld share）
    #[command(subcommand, hide = true)]
    Tunnel(TunnelCmd),

    /// 全局共享公网入口（旧：多个单项目服务共用一个域名）
    #[command(subcommand, alias = "gw", hide = true)]
    Gateway(GatewayCmd),
}

#[derive(Debug, Subcommand)]
pub enum NodeCmd {
    /// 生成十分钟有效的一次性邀请和目标机要跑的命令；替换同名未使用邀请，只在本机输出
    Invite {
        /// 配对成功后使用的机器展示名称
        name: String,
        /// 目标机连 Hub 用的 HTTPS 基地址；默认用服务的固定公网入口，没有或是临时地址时必须给
        #[arg(long, value_name = "URL")]
        hub: Option<String>,
    },
    /// 在 Hub 登记预置节点凭据；从 stdin 读取，输出 Hub ID、Hub 公钥、机器 ID 和名称
    Register {
        /// 机器展示名称，不能含路径分隔符
        name: String,
        /// 可选的机器 ID，32 位小写十六进制；省略时随机生成
        #[arg(long)]
        id: Option<String>,
        /// 从 stdin 接收独立随机凭据；不要把凭据写在命令行参数中
        #[arg(long, required = true)]
        credential_stdin: bool,
    },
    /// 撤销节点凭据并关闭其连接；保留机器身份和项目目录
    Revoke {
        /// 登记返回的完整机器 ID
        machine_id: String,
    },
    /// 删除已撤销机器在 Hub 上的登记和项目目录，名称可以再用；还没撤销的会拒绝
    #[command(visible_alias = "rm")]
    Remove {
        /// 完整机器 ID 或机器名称
        machine: String,
    },
    /// 更换专用凭据并关闭旧连接；恢复已撤销节点，保留原机器与项目句柄
    RotateCredential {
        /// 登记返回的完整机器 ID
        machine_id: String,
        /// 从 stdin 接收新的独立随机凭据
        #[arg(long, required = true)]
        credential_stdin: bool,
    },
    /// 查看目标机共享权限；传入 --share 完整替换，修改前须停止该配置的节点进程
    Shares {
        /// 节点配置；只加入过一个 Hub 时可省略。运行中也可查看
        #[arg(long)]
        config: Option<PathBuf>,
        /// 新的完整共享名单，接受项目完整 ID 或唯一名称；可重复，至少保留一个项目；省略则只查看
        #[arg(long = "share")]
        workspaces: Vec<String>,
        /// 允许文件写入的项目，须同时在 --share 中；可重复；替换时省略则全部只读，不授权命令或管理工具
        #[arg(long = "write", value_name = "PROJECT", requires = "workspaces")]
        writable_workspaces: Vec<String>,
        /// 允许跑命令的项目（自带文件写入），须同时在 --share 中；可重复；能调用 Hub 的人等于拿到这个账号
        #[arg(long = "run", value_name = "PROJECT", requires = "workspaces")]
        runnable_workspaces: Vec<String>,
    },
    /// 在目标机前台运行节点；网络断线退避重连，凭据或身份校验失败退出
    Run {
        /// 节点配置；只加入过一个 Hub 时可省略。格式见 docs/concepts.md
        #[arg(long)]
        config: Option<PathBuf>,
        /// 自启动定义里用：日志写文件，网络和证书错误隔一分钟重试，不退出
        #[arg(long, hide = true)]
        service: bool,
    },
    /// 在目标机上查这台机器为什么连不上；握手一次 Hub，每项失败都给修法
    Doctor {
        /// 节点配置；只加入过一个 Hub 时可省略
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// 把节点交给系统服务管理器：开机或登录后自动连 Hub，不要管理员权限
    #[command(subcommand)]
    Autostart(AutostartCmd),
}

#[derive(Debug, Subcommand)]
pub enum AutostartCmd {
    /// 配置并立刻在后台启动；已配过的重启一次，换完二进制跑它就换上新版
    Enable {
        /// 节点配置；只加入过一个 Hub 时可省略
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// 停掉并删除自启动配置；节点配置和项目文件不动
    Disable {
        /// 节点配置；只加入过一个 Hub 时可省略
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// 查看有没有配置、节点在不在跑
    Status {
        /// 节点配置；只加入过一个 Hub 时可省略
        #[arg(long)]
        config: Option<PathBuf>,
    },
}

// ---------------------------------------------------------------- daemon

#[derive(Debug, Args)]
pub struct LeaveArgs {
    /// 要删除的节点配置，只加入过一个 Hub 时可省略；节点须已停止
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// 确认删除，供非交互调用使用
    #[arg(long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct JoinArgs {
    /// Hub 的 HTTPS 基地址，保留 /hub 等路径前缀
    #[arg(long)]
    pub hub: String,
    /// 要创建的私有节点配置，已有文件不会被覆盖；默认放在数据目录的 nodes 下
    #[arg(long)]
    pub config: Option<PathBuf>,
    /// 要共享的目录，或已登记项目的名称、完整 ID；可重复。没登记过的目录会先登记
    #[arg(long, required = true)]
    pub share: Vec<String>,
    /// 允许文件写入的项目名称或完整 ID，须同时在 --share 中；可重复；默认只读，不授权命令或管理工具
    #[arg(long = "write", value_name = "PROJECT", requires = "share")]
    pub writable_workspaces: Vec<String>,
    /// 允许跑命令的项目（自带文件写入），须同时在 --share 中；可重复；能调用 Hub 的人等于拿到这个账号
    #[arg(long = "run", value_name = "PROJECT", requires = "share")]
    pub runnable_workspaces: Vec<String>,
    /// 从管道或文件接收一次性邀请，不将其放入 argv
    #[arg(long, required = true)]
    pub invite_stdin: bool,
    /// 显式信任的 DER CA 证书；仍核验 TLS 主机名
    #[arg(long)]
    pub ca_certificate: Option<PathBuf>,
    /// 配对成功后配置开机自启并在后台连接 Hub（同 gld node autostart enable）
    #[arg(long)]
    pub autostart: bool,
    /// 确认所显示的 Hub、执行账号和共享项目，供非交互调用使用
    #[arg(long)]
    pub yes: bool,
}

#[cfg(test)]
mod node_share_tests {
    use super::*;

    #[test]
    fn file_write_flags_require_a_complete_share_selection() {
        let error = Cli::try_parse_from([
            "gld",
            "node",
            "shares",
            "--config",
            "node.json",
            "--write",
            "api",
        ])
        .unwrap_err();
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
        let parsed = Cli::try_parse_from([
            "gld",
            "node",
            "shares",
            "--config",
            "node.json",
            "--share",
            "api",
            "--share",
            "web",
            "--write",
            "api",
            "--write",
            "web",
        ])
        .unwrap();
        let Command::Node(NodeCmd::Shares {
            workspaces,
            writable_workspaces,
            ..
        }) = parsed.command
        else {
            panic!("expected node shares");
        };
        assert_eq!(workspaces, ["api", "web"]);
        assert_eq!(writable_workspaces, ["api", "web"]);
    }

    #[test]
    fn command_flags_require_a_complete_share_selection() {
        let error = Cli::try_parse_from([
            "gld",
            "node",
            "shares",
            "--config",
            "node.json",
            "--run",
            "api",
        ])
        .unwrap_err();
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::MissingRequiredArgument
        );
        let parsed = Cli::try_parse_from([
            "gld",
            "join",
            "--hub",
            "https://example.invalid",
            "--config",
            "node.json",
            "--share",
            "api",
            "--run",
            "api",
            "--invite-stdin",
        ])
        .unwrap();
        let Command::Join(join) = parsed.command else {
            panic!("expected join");
        };
        assert_eq!(join.runnable_workspaces, ["api"]);
    }

    #[test]
    fn pairing_and_share_replacement_default_to_read_only() {
        let parsed = Cli::try_parse_from([
            "gld",
            "join",
            "--hub",
            "https://example.invalid",
            "--config",
            "node.json",
            "--share",
            "api",
            "--invite-stdin",
        ])
        .unwrap();
        let Command::Join(join) = parsed.command else {
            panic!("expected join");
        };
        assert!(join.writable_workspaces.is_empty());
        assert!(join.runnable_workspaces.is_empty());
        for extra in [Vec::new(), vec!["--share", "api"]] {
            let mut args = vec!["gld", "node", "shares", "--config", "node.json"];
            args.extend(extra);
            let parsed = Cli::try_parse_from(args).unwrap();
            let Command::Node(NodeCmd::Shares {
                writable_workspaces,
                ..
            }) = parsed.command
            else {
                panic!("expected node shares");
            };
            assert!(writable_workspaces.is_empty());
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum DaemonCmd {
    /// 在后台启动守护进程（已在运行则什么都不做）
    Start,
    /// 请求守护进程退出，并等待它停掉所有服务
    Stop {
        /// 超时后强制结束进程树
        #[arg(long)]
        force: bool,
        /// 有在跑的命令时不停，列出来（launchd / systemd 管着守护进程、换完二进制要停它时用）
        #[arg(long, conflicts_with = "force")]
        if_idle: bool,
        /// 等待退出的秒数
        #[arg(long, default_value_t = 20, value_name = "SECS")]
        wait: u64,
    },
    /// 停止后重新启动（换完二进制用它）；服务断开片刻。有在跑的命令时不重启，列出来
    Restart {
        /// 有在跑的命令也重启（会停掉它们）；守护进程 20 秒内不退就强制结束进程树
        #[arg(long)]
        force: bool,
    },
    /// 显示守护进程是否在运行、pid、运行时长、日志位置
    Status,
    /// 在前台运行守护进程（给 systemd / launchd 或排障用；Ctrl-C 优雅退出）
    Run {
        /// 不恢复上次运行的服务
        #[arg(long)]
        no_restore: bool,
    },
    /// 查看守护进程自身日志
    Logs {
        /// 显示最后 N 行
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
        /// 持续跟随
        #[arg(short = 'f', long)]
        follow: bool,
    },
    /// 不重启守护进程换工具实现（还不是零中断，见 docs/rfc/0008-continuous-upgrades.md）
    #[command(subcommand)]
    Upgrade(DaemonUpgradeCmd),
    /// 内部用：执行代进程，由守护进程拉起，通过管道和它说话
    #[command(hide = true)]
    Generation,
}

#[derive(Debug, Subcommand)]
pub enum DaemonUpgradeCmd {
    /// 只读：现在有几代、谁是当前代、在途请求和命令数、旧代为什么还不能退
    Status,
    /// 起新版本并验证它能用，不动在线服务；失败时旧服务不受影响
    Prepare {
        /// 新版本的 gld 二进制（放在按版本命名的目录里，别指向会被覆盖的路径）
        exe: std::path::PathBuf,
        /// 等它就绪的秒数
        #[arg(long, default_value_t = 15, value_name = "SECS")]
        timeout: u64,
    },
    /// 切到准备好的新版本：闲着的项目马上搬过去，在跑命令的等跑完再搬，命令不会被停
    Switch,
    /// 放弃准备好的新版本，在线服务不受影响
    Abort,
}

// ------------------------------------------------------------- workspace

#[derive(Debug, Subcommand)]
pub enum WorkspaceCmd {
    /// 登记一个项目目录并加入服务（同 gld add）
    Add {
        /// 项目根目录（默认当前目录）
        #[arg(value_name = "PATH", default_value = ".")]
        path: PathBuf,
        /// 显示名称（默认目录名）
        #[arg(long)]
        name: Option<String>,
        /// MCP 端口（默认从 28766 起找空闲）
        #[arg(long, value_name = "PORT")]
        mcp_port: Option<u16>,
        /// Actions 端口（默认从 8787 起找空闲）
        #[arg(long, value_name = "PORT")]
        actions_port: Option<u16>,
    },
    /// 列出所有项目（同 gld ls）
    #[command(visible_alias = "ls")]
    List,
    /// 显示一个项目的配置（同 gld ls <项目>）
    Show,
    /// 删除项目（同 gld rm）
    #[command(visible_alias = "rm")]
    Remove {
        /// 不询问，直接删除
        #[arg(short = 'y', long)]
        yes: bool,
    },
    /// 修改项目字段（同 gld set）
    Set {
        /// KEY=VALUE，可多个
        #[arg(value_name = "KEY=VALUE", required = true)]
        assignments: Vec<String>,
    },
    /// 列出 set 支持的字段及取值（默认只列 MCP 侧，--all 连 Actions 一起列）
    Fields {
        /// 连 actions.* 一起列出
        #[arg(long)]
        all: bool,
    },
    /// 记住一个“最近使用”的工作区（供脚本或习惯用）
    Use,
}

// --------------------------------------------------------------- service

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ServiceArg {
    Mcp,
    Actions,
    All,
}

#[derive(Debug, Args)]
pub struct ServiceArgs {
    /// 操作哪个服务；stop / restart 默认 all
    #[arg(short = 's', long, value_enum)]
    pub service: Option<ServiceArg>,
}

#[derive(Debug, Args)]
pub struct StopArgs {
    /// 停哪个：mcp（服务）| actions（当前项目的 GPT Actions）| all（默认，全部）
    #[arg(short = 's', long, value_enum)]
    pub service: Option<ServiceArg>,

    /// 旧写法（停所有工作区的服务），现在不带它也是全部停
    #[arg(short = 'a', long, hide = true)]
    pub all: bool,
}

#[derive(Debug, Args)]
pub struct StartArgs {
    /// 顺带加进来的项目目录；不给时见上面的说明
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,

    /// 公网入口：https://… | cf | cf:<域名> | frp:<配置名> | openai:<隧道 ID> | off
    #[arg(long, value_name = "TUNNEL")]
    pub tunnel: Option<TunnelSpec>,

    /// cf:<域名> 的 Cloudflare Tunnel Token，或 openai:<隧道 ID> 的 OpenAI Runtime Key；
    /// 不给先看环境变量（TUNNEL_TOKEN / CONTROL_PLANE_API_KEY），再没有就当场问
    #[arg(
        long = "token",
        alias = "tunnel-token",
        value_name = "TOKEN",
        requires = "tunnel"
    )]
    pub tunnel_token: Option<String>,

    /// FRP 子域名（配合 --tunnel frp:<配置名>）；不给则是 gld
    #[arg(long, value_name = "SUB")]
    pub subdomain: Option<String>,

    /// 服务的本地端口；Cloudflare 固定隧道需与云端回源端口一致（不会自动修改云端配置）
    #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u16).range(1..))]
    pub port: Option<u16>,

    /// 起哪个：mcp（默认，服务）| actions（这个项目的 GPT Actions）| all
    #[arg(short = 's', long, value_enum)]
    pub service: Option<ServiceArg>,
}

/// `--tunnel` 的取值：一句话说清"公网地址从哪来"。
///
/// 以前这里是四个互斥选项（`--url` / `--named` / `--frp` / `--off`），
/// 每加一种入口就多一个开关，而它们表达的是同一件事的不同取值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelSpec {
    /// 已经有公网地址：只登记，不起隧道。
    Url(String),
    /// Cloudflare：临时地址（quick）或固定域名（named）。
    ///
    /// named 模式必须知道对外域名——它要写进 OAuth 元数据和 OpenAPI 文档，
    /// cloudflared 那边也拿它建 ingress。`domain` 是这次顺带把域名定下来，
    /// `None` 表示沿用工作区里已经配好的那个。
    Cloudflare { named: bool, domain: Option<String> },
    /// FRP，带一个 `gld frp list` 里的配置名或 id。
    Frp { profile: String },
    /// OpenAI 的 Secure MCP Tunnel，只有服务能用（GPT Actions 要公网地址）。
    /// `tunnel_id` 是 `None` 表示沿用已经配好的那个。
    OpenAi { tunnel_id: Option<String> },
    /// 关掉公网入口。
    Off,
}

impl std::str::FromStr for TunnelSpec {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let value = raw.trim();
        let lower = value.to_ascii_lowercase();
        if value.starts_with("http://") || value.starts_with("https://") {
            return Ok(Self::Url(value.to_string()));
        }
        // cloudflare 全称也收：字段表里写的是 mcp.tunnel=cloudflare，
        // 两处对不上会让人以为自己记错了。
        let (head, tail) = lower.split_once(':').unwrap_or((lower.as_str(), ""));
        match head {
            "off" | "none" => Ok(Self::Off),
            "cf" | "cloudflare" => match tail {
                "" | "quick" => Ok(Self::Cloudflare {
                    named: false,
                    domain: None,
                }),
                // 光写 named 表示"用工作区里已经配好的那个域名"。
                "named" => Ok(Self::Cloudflare {
                    named: true,
                    domain: None,
                }),
                // cf:<域名> 一步到位。域名可能含大写，取原串而不是小写化的那份。
                candidate if looks_like_domain(candidate) => Ok(Self::Cloudflare {
                    named: true,
                    domain: Some(value[head.len() + 1..].trim().to_string()),
                }),
                other => Err(format!(
                    "cf 后面只能跟 quick、named 或一个固定域名，收到「{other}」。\n  \
                     cf                       临时地址（每次重启都会变）\n  \
                     cf:mcp.example.com       固定域名，顺手把它配上\n  \
                     cf:named                 固定域名，沿用已经配好的那个"
                )),
            },
            "frp" if !tail.is_empty() => Ok(Self::Frp {
                // 配置名可能有大小写和中文，不能用小写化之后的那份。
                profile: value[head.len() + 1..].trim().to_string(),
            }),
            "frp" => {
                Err("frp 要带配置名，例如 --tunnel frp:公司（`gld frp list` 看有哪些）".into())
            }
            "openai" if tail.is_empty() => Ok(Self::OpenAi { tunnel_id: None }),
            "openai" => {
                let id = value[head.len() + 1..].trim();
                if gld_core::tunnel::openai::is_tunnel_id(id) {
                    Ok(Self::OpenAi {
                        tunnel_id: Some(id.to_string()),
                    })
                } else {
                    Err(format!(
                        "openai: 后面跟隧道 ID（tunnel_ 开头，Platform → Tunnels 里复制），收到「{id}」。\n  \
                         Runtime Key（sk-…）不写在这里，用 --token 给或者等它当场问"
                    ))
                }
            }
            _ => Err(format!(
                "看不懂的公网入口「{value}」。可用写法：\n  \
                 https://mcp.example.com/mcp   已有的公网地址\n  \
                 cf                            Cloudflare 临时地址\n  \
                 cf:mcp.example.com            Cloudflare 固定域名\n  \
                 frp:<配置名>                  FRP（gld frp list 看有哪些）\n  \
                 openai:tunnel_…               OpenAI 隧道（只给 ChatGPT，没有公网地址）\n  \
                 off                           关掉公网入口"
            )),
        }
    }
}

/// `cf:` 后面这一段像不像域名。
///
/// 只认带点的（`mcp.example.com`）和带协议头的。这样 `cf:nmaed` 这种手滑
/// 会撞上"只能跟 quick、named 或域名"的报错，而不是被当成域名默默存进去，
/// 等到起隧道时才由 cloudflared 报一个不知所云的错。
fn looks_like_domain(value: &str) -> bool {
    value.starts_with("http://")
        || value.starts_with("https://")
        || (value.contains('.') && !value.ends_with('.'))
}

#[derive(Debug, Args)]
pub struct LogsArgs {
    /// mcp：服务的日志（给了 -w 就是那个项目的请求日志）| actions：项目的 GPT Actions
    #[arg(short = 's', long, value_enum, default_value = "mcp")]
    pub service: LogService,
    /// 显示最后 N 行
    #[arg(short = 'n', long, default_value_t = 40)]
    pub lines: usize,
    /// 持续跟随（Ctrl-C 退出）
    #[arg(short = 'f', long)]
    pub follow: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LogService {
    Mcp,
    Actions,
}

#[derive(Debug, Default, Args)]
pub struct ListArgs {
    /// 只看这个项目的配置（名称、id、id 前缀或路径）
    #[arg(value_name = "PROJECT")]
    pub project: Option<String>,

    /// 明文显示密钥（默认脱敏）
    #[arg(long)]
    pub reveal: bool,

    /// 旧写法（在工作区目录里也列全部），现在不带它也是全部
    #[arg(short = 'a', long, hide = true)]
    pub all: bool,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// 项目目录，可以一次给多个（默认当前目录）
    #[arg(value_name = "PATH")]
    pub paths: Vec<PathBuf>,

    /// 显示名称（默认目录名；只给一个目录时能用）
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Debug, Args)]
pub struct RemoveArgs {
    /// 要删的项目：名称 / 路径 / id，可以一次给多个（默认按当前目录推断）
    #[arg(id = "target", value_name = "PROJECT")]
    pub projects: Vec<String>,

    /// 删掉全部本地项目
    #[arg(short = 'a', long, conflicts_with = "target")]
    pub all: bool,

    /// 不询问，直接删
    #[arg(short = 'y', long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct PruneArgs {
    /// 只列出来，什么都不删
    #[arg(long, conflicts_with = "yes")]
    pub dry_run: bool,

    /// 不询问，直接删
    #[arg(short = 'y', long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct SetArgs {
    /// [项目] KEY=VALUE…：第一个不带 = 的是项目，其余是要改的字段
    #[arg(value_name = "ARG", required = true)]
    pub args: Vec<String>,
}

#[derive(Debug, Args)]
pub struct HealthArgs {
    /// mcp（默认）：服务 | actions：当前项目的 GPT Actions
    #[arg(short = 's', long, value_enum, default_value = "mcp")]
    pub service: TunnelService,
}

#[derive(Debug, Args)]
pub struct ShareArgs {
    /// 顺带加进来的项目目录（可选，规则同 gld start）
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,

    /// 公网入口：https://… | cf | cf:<域名> | frp:<配置名> | openai:<隧道 ID> | off（默认沿用已配好的，没有就 cf）
    #[arg(long, value_name = "TUNNEL", conflicts_with = "off")]
    pub tunnel: Option<TunnelSpec>,

    /// cf:<域名> 的 Cloudflare Tunnel Token，或 openai:<隧道 ID> 的 OpenAI Runtime Key；
    /// 不给先看环境变量（TUNNEL_TOKEN / CONTROL_PLANE_API_KEY），再没有就当场问
    #[arg(
        long = "token",
        alias = "tunnel-token",
        value_name = "TOKEN",
        requires = "tunnel"
    )]
    pub tunnel_token: Option<String>,

    /// FRP 子域名，公网地址为 https://<子域名>.<frps 域名>；不给则是 gld
    #[arg(long, value_name = "SUB")]
    pub subdomain: Option<String>,

    /// 关掉公网入口，只留本地地址（等价 --tunnel off）
    #[arg(long)]
    pub off: bool,

    /// 暴露哪个：mcp（默认，服务）| actions（当前项目的 GPT Actions）
    #[arg(short = 's', long, value_enum, default_value = "mcp")]
    pub service: TunnelService,
}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// 装这个版本（v0.11.0 或 0.11.0）；不写就查最新发布
    #[arg(long, value_name = "VERSION")]
    pub version: Option<String>,

    /// 只打印当前和最新版本，不下载安装
    #[arg(long)]
    pub check: bool,

    /// 只换二进制，不重启守护进程
    #[arg(long)]
    pub no_restart: bool,

    /// 版本相同也重装；低于当前版本时允许降级
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct UpgradeArgs {
    /// --path / --name 改的是哪个项目：目录 / 名称 / id（默认按当前目录推断）
    #[arg(id = "target", value_name = "PROJECT")]
    pub workspace: Option<String>,

    /// 把项目根目录换成这个（要已存在）；挑哪个项目用上面的 PROJECT 或 -w，不是它
    #[arg(long, value_name = "DIR")]
    pub path: Option<PathBuf>,

    /// 换公网入口：https://… | cf | cf:<域名> | frp:<配置名> | openai:<隧道 ID> | off
    #[arg(long, value_name = "TUNNEL", conflicts_with = "off")]
    pub tunnel: Option<TunnelSpec>,

    /// cf:<域名> 的 Cloudflare Tunnel Token，或 openai:<隧道 ID> 的 OpenAI Runtime Key；
    /// 不给先看环境变量（TUNNEL_TOKEN / CONTROL_PLANE_API_KEY），再没有就当场问
    #[arg(
        long = "token",
        alias = "tunnel-token",
        value_name = "TOKEN",
        requires = "tunnel"
    )]
    pub tunnel_token: Option<String>,

    /// FRP 子域名（配合 --tunnel frp:<配置名>）
    #[arg(long, value_name = "SUB")]
    pub subdomain: Option<String>,

    /// 关掉公网入口（等价 --tunnel off）
    #[arg(long)]
    pub off: bool,

    /// 换项目的显示名称
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// 换服务的端口
    #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u16).range(1..))]
    pub port: Option<u16>,

    /// 换项目的 GPT Actions 端口
    #[arg(long, value_name = "PORT")]
    pub actions_port: Option<u16>,

    /// 换 gld ls 列出的服务凭据项：oauth | bearer | noauth（统一授权下不再决定 MCP 入口怎么认客户端；noauth 已被拒绝）
    #[arg(long, value_name = "AUTH")]
    pub auth: Option<String>,

    /// 换服务列给客户端的工具集；项目自己的工具集照样生效，两边取交集
    #[arg(long, value_name = "PROFILE")]
    pub tool_profile: Option<String>,

    /// 开/关无需建项目的通用任务空间（默认关）；仅完整鉴权连接可用，支持保存产物和安全收尾
    #[arg(long, value_name = "true|false", hide_possible_values = true)]
    pub work_sessions: Option<bool>,

    /// 通用任务在用空间数上限（默认 512）；关闭回执不占在用名额
    #[arg(long, value_name = "COUNT", value_parser = clap::value_parser!(u32).range(1..=8192))]
    pub work_max_active: Option<u32>,

    /// 通用任务含归档的总记录上限（默认 8192）；达到上限不自动删回执
    #[arg(long, value_name = "COUNT", value_parser = clap::value_parser!(u32).range(1..=8192))]
    pub work_max_records: Option<u32>,

    /// work 与 artifacts 的逻辑字节预算（默认 10 GiB）；限制新建和复制，不是子进程硬配额
    #[arg(long, value_name = "BYTES", value_parser = clap::value_parser!(u64).range(1..))]
    pub work_max_bytes: Option<u64>,

    /// --tunnel / --off 改哪个：mcp（默认，服务）| actions（项目的 GPT Actions）
    #[arg(short = 's', long, value_enum, default_value = "mcp")]
    pub service: TunnelService,
}

#[derive(Debug, Args)]
pub struct ContextArgs {
    /// 扫描用户主目录下各 IDE / Agent 的全局说明与 Skill 来源
    #[arg(long)]
    pub global: bool,
}

// ------------------------------------------------------------------ tool

#[derive(Debug, Subcommand)]
pub enum ToolCmd {
    /// 列出当前项目暴露给 AI 的工具（取决于它的 tool-profile）
    #[command(visible_alias = "ls")]
    List {
        /// 改看正在跑的服务此刻给客户端的 tools/list（参数、指纹、构建提交），用来查客户端是否缓存了旧表
        #[arg(long)]
        served: bool,
    },
    /// 显示某个工具的完整定义与参数 Schema
    Schema {
        /// 工具名，例如 read_file
        name: String,
    },
    /// 调用一个工具，打印结构化结果
    ///
    /// 参数三种写法：
    ///   key=value    字符串；true / false / null / 数字 / [ 或 { 开头会按 JSON 解析
    ///   key:=json    强制按 JSON 解析，例如 limit:=100
    ///   key=@文件    读取文件内容作为字符串，适合 apply_patch 的补丁正文
    ///
    /// 例：
    ///   gld tool call read_file path=src/main.rs
    ///   gld tool call exec_command cmd='cargo test' timeout_ms:=120000
    ///   gld tool call git_status
    ///
    /// 工具返回 ok=false 时退出码为 1，结构化结果照常打印，可以接 jq。
    /// exec_command 跑的命令自己失败（退出非零、超时）不算 ok=false，退出码仍是 0：
    /// 脚本要判断命令结果，读结果里的 command_ok / exit_code。
    /// 没有守护进程时命令在这个命令行进程里跑，命令行退出前会停掉还在跑的
    /// （不停就成了谁都管不着的孤儿）；下一次调用照样读得到它的结局和输出（运行记录），
    /// 只是进程已经停了。要命令在后台一直跑，先 gld daemon start。
    Call {
        /// 工具名
        name: String,
        /// 参数，见上面三种写法
        #[arg(value_name = "ARG")]
        args: Vec<String>,
        /// 直接给一段 JSON 对象作为参数，与上面的写法合并（这个优先）
        #[arg(long, value_name = "JSON")]
        args_json: Option<String>,
    },
}

// ---------------------------------------------------------------- tunnel

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TunnelService {
    Mcp,
    Actions,
}

#[derive(Debug, Args)]
pub struct TunnelArgs {
    /// 哪个服务的隧道
    #[arg(short = 's', long, value_enum, default_value = "mcp")]
    pub service: TunnelService,
}

/// 旧命令组：项目自己的隧道。MCP 服务的公网入口用 `gld share`，这里现在只对
/// `-s actions` 还有意义。
#[derive(Debug, Subcommand)]
pub enum TunnelCmd {
    /// 启动隧道（服务启动时通常已自动启动，这里用于单独重连）
    Start(TunnelArgs),
    /// 停止隧道
    Stop(TunnelArgs),
    /// 重启隧道（FRP 会原子替换线路，失败自动回滚配置）
    Restart(TunnelArgs),
    /// 验证隧道配置：拿到公网地址即通过；本地服务没在跑则测完自动断开
    Test(TunnelArgs),
    /// 查看隧道状态与公网地址
    Status(TunnelArgs),
    /// 打印这个工作区的完整 frpc 配置（存成 frpc.toml 就能自己跑）
    Snippet {
        #[command(flatten)]
        service: TunnelArgs,
        /// 输出真实的 frps token（默认是占位符，避免贴聊天窗口时泄露）
        #[arg(long)]
        reveal: bool,
    },
}

// --------------------------------------------------------------- gateway

#[derive(Debug, Subcommand)]
pub enum GatewayCmd {
    /// 显示全局入口配置与运行状态
    #[command(visible_alias = "ls", alias = "show")]
    List,
    /// 修改配置（只改给出的项）
    Set(GatewaySetArgs),
    /// 启动全局入口（含它的隧道）
    Start,
    /// 停止全局入口
    Stop,
    /// 检查本地与公网 /health
    Health,
}

#[derive(Debug, Args)]
pub struct GatewaySetArgs {
    /// 是否启用
    #[arg(long, value_name = "true|false")]
    pub enabled: Option<bool>,
    /// 本地端口
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,
    /// 隧道类型：cf（Cloudflare 临时地址，重启就变）| frp（固定子域名）| off（配合 --public-url 用现成地址）
    #[arg(long, value_name = "TYPE")]
    pub tunnel: Option<String>,
    /// 手动公网地址（tunnel=none 时使用）
    #[arg(long, value_name = "URL")]
    pub public_url: Option<String>,
    /// FRP 服务器配置：名称、id 或 id 前缀（≥4 位），见 gld frp list
    #[arg(long, value_name = "配置名|id")]
    pub frp_profile: Option<String>,
    /// FRP 子域名
    #[arg(long, value_name = "SUB")]
    pub frp_subdomain: Option<String>,
    /// 隧道是否套用全局代理
    #[arg(long, value_name = "true|false")]
    pub use_proxy: Option<bool>,
}

// --------------------------------------------------------------- desktop

#[derive(Debug, Subcommand)]
pub enum DesktopCmd {
    /// 让守护进程申请 macOS 录屏授权，打开系统设置并等到真能截屏为止
    Authorize {
        /// 最多等多少秒
        #[arg(long, default_value_t = 180)]
        wait: u64,
    },
}

// --------------------------------------------------------------- computer

#[derive(Debug, Subcommand)]
pub enum ComputerCmd {
    /// 检查 Cua Driver；默认只找文件与摘要，--connect 才做私有 MCP 握手/列工具
    Probe {
        /// 已安装的可执行文件路径或 PATH 中的名称；不会下载
        #[arg(long, default_value = "cua-driver", value_name = "PATH")]
        binary: String,
        /// 显式启动 mcp --direct；只握手/列工具，不调用截图、输入或授权工具
        #[arg(long)]
        connect: bool,
        /// 已核实安装的可执行文件 SHA-256（不是压缩包摘要）；连接时必填
        #[arg(long, value_name = "HEX")]
        sha256: Option<String>,
        /// 与上次已审查的工具目录指纹比较；不一致时报错
        #[arg(long, value_name = "HEX", requires = "connect")]
        tools_sha256: Option<String>,
        /// 握手和工具分页合计的截止时间；进程停止与清理另计
        #[arg(long, default_value_t = 10000, value_parser = clap::value_parser!(u64).range(100..=30000))]
        timeout_ms: u64,
    },
}

// ------------------------------------------------------------------- mcp

#[derive(Debug, Subcommand)]
pub enum McpCmd {
    /// 装了哪些、开了哪些（读 ~/.claude.json 的 mcpServers 和 ~/.codex/config.toml 的 mcp_servers）
    #[command(visible_alias = "ls")]
    List,
    /// 开：经服务转给 AI，下一次调用就生效，不用重启服务
    On {
        /// gld mcp ls 里的名字，区分大小写，可以一次给多个
        #[arg(value_name = "NAME", required = true)]
        names: Vec<String>,
    },
    /// 关：正开着的连接在下一次调用时收掉
    Off {
        /// 要关的名字，可以一次给多个
        #[arg(value_name = "NAME", required_unless_present = "all")]
        names: Vec<String>,
        /// 全关
        #[arg(long, conflicts_with = "names")]
        all: bool,
    },
    /// 在守护进程里起一次、握手、列工具（用的是服务起它时的 PATH 和环境变量）
    Test {
        #[arg(value_name = "NAME")]
        name: String,
    },
}

// ------------------------------------------------------------------- hub

#[derive(Debug, Subcommand)]
pub enum HubCmd {
    /// 显示状态、地址、认证、凭据和成员（同 gld ls）
    #[command(visible_alias = "ls", alias = "show")]
    List {
        /// 凭据显示明文
        #[arg(long)]
        reveal: bool,
    },
    /// 把工作区加进 hub：下一次调用立即生效，不用重启
    Add {
        /// 工作区：id、id 前缀（≥4 位）、名称或路径，可以一次给多个；不给就是当前目录所属的工作区
        #[arg(value_name = "WS")]
        workspaces: Vec<String>,
    },
    /// 把工作区移出 hub：下一次调用起就访问不到（工作区本身和项目文件都不动）
    #[command(visible_alias = "rm")]
    Remove {
        /// 工作区：id、id 前缀（≥4 位）、名称或路径；不给就是当前目录所属的工作区
        #[arg(value_name = "WS")]
        workspaces: Vec<String>,
    },
    /// 修改配置（只改给出的项）；hub 正在运行则自动重启
    Set(HubSetArgs),
    /// 启动（已在运行则按当前配置重启）；之后守护进程重启会自动恢复
    Start,
    /// 停止；配置、成员和凭据都保留，守护进程重启后不再自动拉起
    Stop,
    /// 重新生成凭据并返回新值；hub 在跑会自动重启
    ///
    ///   bearer_token         bearer 认证用的 token，客户端里要换成新值
    ///   oauth_password       服务 OAuth 授权口令，主动更换会使旧口令及旧口令签发的令牌失效（连接器不用删，重新授权即可）
    ///   oauth_token_secret   令牌签名密钥，换了所有已授权的客户端都要重新授权
    ///   oauth_client_id      静态 Client ID，只影响手填了它的客户端
    #[command(visible_alias = "regen", verbatim_doc_comment)]
    Regenerate { key: String },
    /// 远端成员（同 gld remote）
    #[command(subcommand)]
    Remote(RemoteCmd),
}

/// 远端项目：另一台机器上由 ccnm 管着的 workspace。
///
/// 前提：那台机器上已经装好并配好 ccnm，本机也装了 ccnm（gld 起的是
/// `ccnm mcp bridge`，SSH 连接由 ccnm 自己管，gld 不碰凭据）。
#[derive(Debug, Subcommand)]
pub enum RemoteCmd {
    /// 把 ccnm 管着的一个项目加进服务（立即生效，不用重启）
    ///
    ///   gld remote add server              gld 里也叫 server，能改能跑（coding）
    ///   gld remote add server --node work  本机 ccnm 配了不止一台机器时点名
    ///
    /// server 是 **ccnm 里的项目名**（那台机器上 ccnm workspace list 看得到），
    /// 不是 host 也不是路径。
    #[command(verbatim_doc_comment)]
    Add {
        /// ccnm 里的项目名
        #[arg(value_name = "PROJECT")]
        project: String,
        /// gld 里叫什么（默认和 ccnm 里的项目名一样，重名时才要）
        #[arg(long, value_name = "NAME", conflicts_with = "remote_workspace")]
        name: Option<String>,
        /// ccnm 配置里的哪台机器；本机 ccnm 只配了一台时不用填
        #[arg(long, value_name = "NODE")]
        node: Option<String>,
        /// 旧写法：gld remote add <名字> --remote-workspace <项目名>，给了它，前面那个就当名字
        #[arg(long = "remote-workspace", value_name = "WS", hide = true)]
        remote_workspace: Option<String>,
        /// 本机 ccnm 可执行程序（默认用 PATH 里的 ccnm）
        #[arg(long, value_name = "PATH")]
        ccnm: Option<String>,
        /// coding（默认）：能改文件、跑命令、用那台机器上的 MCP server；read：只看文件、搜索、看 git
        #[arg(long, value_name = "MODE")]
        mode: Option<String>,
    },
    /// 删掉一个远端项目（按名字、id 或 id 前缀；gld rm 也能删）
    #[command(visible_alias = "rm")]
    Remove {
        #[arg(value_name = "NAME")]
        selector: String,
    },
}

#[derive(Debug, Args)]
pub struct HubSetArgs {
    /// 本地端口（默认 28764）
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,
    /// gld ls 列出的服务凭据项：oauth | bearer | noauth（统一授权下不再决定 MCP 入口怎么认客户端；noauth 已被拒绝）
    #[arg(long, value_name = "TYPE")]
    pub auth: Option<String>,
    /// 列给客户端的工具集；成员自己的工具集照样生效，两边取交集
    #[arg(long, value_name = "PROFILE")]
    pub tool_profile: Option<String>,
    /// 已有的公网地址（自建反代回源到本地端口），不带 /mcp；给空串清掉
    #[arg(long, value_name = "URL")]
    pub public_url: Option<String>,
    /// 经全局入口暴露为 <入口公网地址>/hub/mcp（全局入口要先启用）
    #[arg(long, value_name = "true|false")]
    pub global_gateway: Option<bool>,
}

// ----------------------------------------------------------------- agent

#[cfg(test)]
mod agent_tests {
    use super::*;

    #[test]
    fn dismiss_parses_a_task_id_and_optional_note() {
        let base = ["gld", "agent", "dismiss", "3f2a"];
        for note in [None, Some("checked locally")] {
            let cli = Cli::try_parse_from(
                base.into_iter()
                    .chain(note.into_iter().flat_map(|note| ["--note", note])),
            )
            .unwrap();
            let Command::Agent(AgentCmd::Dismiss { task, note: parsed }) = cli.command else {
                panic!("expected agent dismiss");
            };
            assert_eq!(task, "3f2a");
            assert_eq!(parsed.as_deref(), note);
        }
        assert!(Cli::try_parse_from(["gld", "agent", "dismiss"]).is_err());
    }
}

#[derive(Debug, Subcommand)]
pub enum AgentCmd {
    /// 所有项目的委派任务，新的在前
    #[command(visible_alias = "ls")]
    List,
    /// 一个任务的详情：提示、recap、改了哪些文件（各增删几行）、这次的 diff、交接报告、最后的输出
    Show {
        /// 任务 id，给前 4 位以上就行
        #[arg(value_name = "TASK")]
        task: String,
    },
    /// 放行一个等你点头的任务（项目开的是 ask 档）；可以顺手换 Agent、模型、推理强度
    ///
    ///   gld agent approve 3f2a                          照 AI 的提议跑
    ///   gld agent approve 3f2a --agent claude           换一家（模型、强度用它的默认）
    ///   gld agent approve 3f2a --model gpt-5.4 --effort high
    #[command(verbatim_doc_comment)]
    Approve {
        #[arg(value_name = "TASK")]
        task: String,
        /// 换成这家 Agent（档案名；不受项目 agents 名单限制，那份名单只管 AI 能选谁）
        #[arg(long)]
        agent: Option<String>,
        /// 用这个模型（这家得支持指定模型）
        #[arg(long)]
        model: Option<String>,
        /// 用这个推理强度（这家得有推理强度参数，取值见 gld agent show 或 docs/concepts.md）
        #[arg(long)]
        effort: Option<String>,
    },
    /// 拒掉一个等你点头的任务
    Deny {
        #[arg(value_name = "TASK")]
        task: String,
    },
    /// 在本机检查项目和进程后，解除未知结局造成的委派阻塞；不会停止进程
    Dismiss {
        #[arg(value_name = "TASK")]
        task: String,
        /// 记录检查结果
        #[arg(long)]
        note: Option<String>,
    },
    /// 停掉在跑的（或作废还在等放行的）
    Stop {
        #[arg(value_name = "TASK")]
        task: String,
    },
}

// ----------------------------------------------------------------- grant

#[derive(Debug, Subcommand)]
pub enum GrantCmd {
    /// 创建专用 API token：省略项目为动态全部项目，默认只读、有效期 30 天
    Add {
        /// 名字，在 ls / rm 里用它认这一把
        name: String,
        /// 指定项目的完整名称、ID 或唯一 ID 前缀；先启动 Hub 解析当前项目目录
        #[arg(value_name = "PROJECT", conflicts_with = "all")]
        projects: Vec<String>,
        /// 显式开放当前及以后登记的全部项目；与指定项目互斥
        #[arg(long)]
        all: bool,
        /// 按项目配置开放文件写入、命令和 Agent 委派；命令以服务账号执行，并非 OS 沙箱
        #[arg(long)]
        write: bool,
        /// 有效期：正整数加 s/m/h/d，或 none 表示不限期；省略为 30d
        #[arg(long, value_name = "DURATION", value_parser = parse_grant_ttl)]
        ttl: Option<String>,
    },
    /// 轮换专用 API token：旧秘密立即失效；不停止已经接受的任务
    Rotate {
        /// grant 名称或完整 ID
        selector: String,
        /// 新有效期；省略时沿用之前的有效时长并从轮换时重新计时
        #[arg(long, value_name = "DURATION", value_parser = parse_grant_ttl)]
        ttl: Option<String>,
    },
    /// 已停用：后续统一由 grant add --via url 创建，不再签发旧浏览器地址
    Browser {
        /// 名字，在 ls / rm 里用它认这一把
        name: String,
        /// 开放的项目，至少一个；要全开就用 --all
        #[arg(
            value_name = "PROJECT",
            required_unless_present = "all",
            conflicts_with = "all"
        )]
        projects: Vec<String>,
        /// 开放服务里现有的全部项目。之后新加的项目不在里面，要用就删了重建
        #[arg(long)]
        all: bool,
        /// 有效期：正整数加 s/m/h，默认 8h，最长 24h；到期后重新创建
        #[arg(long, default_value = "8h", value_name = "DURATION", value_parser = parse_browser_ttl)]
        ttl: u64,
        /// 允许的请求 Origin，可重复；省略时允许 Chrome 商店版 SuperAssistant
        #[arg(long, value_name = "ORIGIN")]
        origin: Vec<String>,
        /// 能写文件、能跑命令（委派给本机 Agent 不行：地址谁拿到谁能用）。命令以你的账号执行，等于全权：只给你信得过的
        #[arg(long)]
        write: bool,
    },
    /// 列出新授权的范围、能力、状态和凭据元数据，不返回秘密或摘要
    #[command(visible_alias = "ls")]
    List {
        /// 已停用；新存储不保存可恢复的秘密明文
        #[arg(long)]
        reveal: bool,
    },
    /// 作废：下一次请求起它的令牌就不能用，刷新也换不来新的；它起的命令和委派的 Agent 一起停掉
    #[command(visible_alias = "rm")]
    Remove { name: String },
}

// ---------------------------------------------------------------- secret

fn parse_grant_ttl(value: &str) -> Result<String, String> {
    value
        .parse::<gld_core::auth::CredentialTtl>()
        .map(|_| value.to_string())
        .map_err(|_| "有效期须为正整数加 s/m/h/d，或 none，例如 30d、8h。".to_string())
}

fn parse_browser_ttl(value: &str) -> Result<u64, String> {
    let invalid = || "有效期要写正整数加 s/m/h，且不超过 24h，例如 30m、8h".to_string();
    let value = value.trim();
    let unit = value.chars().last().ok_or_else(invalid)?;
    let factor = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        _ => return Err(invalid()),
    };
    let number = value.strip_suffix(unit).ok_or_else(invalid)?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    number
        .parse::<u64>()
        .ok()
        .and_then(|count| count.checked_mul(factor))
        .filter(|seconds| {
            *seconds > 0 && *seconds <= gld_core::auth::access_store::MAX_URL_TTL_SECONDS
        })
        .ok_or_else(invalid)
}

/// 不带 `-w` 是服务的凭据；带了 `-w` 是那个项目自己的（GPT Actions 用的那些）。
#[derive(Debug, Subcommand)]
pub enum SecretCmd {
    /// 列出凭据（默认脱敏，--reveal 明文）；给了 KEY 只看那一项
    #[command(visible_alias = "ls", alias = "show")]
    List {
        key: Option<String>,
        #[arg(long)]
        reveal: bool,
    },
    /// 自己定一项凭据（记得住的授权口令、Cloudflare Tunnel Token）；服务在跑会自动重启
    Set { key: String, value: String },
    /// 重新生成一项凭据并返回新值；服务在跑会自动重启
    #[command(visible_alias = "regen")]
    Regenerate { key: String },
    /// 旧的共享密钥池（多个单项目服务共用凭据时用）
    #[command(subcommand, hide = true)]
    Shared(SharedSecretCmd),
    /// 列出所有凭据名及用途
    Keys,
}

#[derive(Debug, Subcommand)]
pub enum SharedSecretCmd {
    #[command(visible_alias = "ls", alias = "show")]
    List {
        key: String,
        #[arg(long)]
        reveal: bool,
    },
    Set {
        key: String,
        value: String,
    },
    #[command(visible_alias = "regen")]
    Regenerate {
        key: String,
    },
}

// ------------------------------------------------------------------- frp

#[derive(Debug, Subcommand)]
pub enum FrpCmd {
    /// 列出 FRP 服务器配置
    #[command(visible_alias = "ls")]
    List,
    /// 新增
    Add {
        #[arg(long)]
        name: String,
        /// frps 地址，例如 frp.example.com
        #[arg(long)]
        server: String,
        #[arg(long, default_value_t = 7000)]
        port: u16,
        /// frps token（保存在数据目录，不会出现在 list 输出里）
        #[arg(long)]
        token: Option<String>,
    },
    /// 修改（只改给出的项）
    Update {
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        server: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        token: Option<String>,
    },
    /// 删除（还被工作区引用时会拒绝，除非加 --force）
    #[command(visible_alias = "rm")]
    Remove {
        id: String,
        /// 照删不误，留下悬空引用（那些工作区下次 start 会报"引用的 FRP 配置不存在"）
        #[arg(long)]
        force: bool,
    },
}

// -------------------------------------------------------------- settings

#[derive(Debug, Subcommand)]
pub enum SettingsCmd {
    /// 显示全部全局设置
    #[command(visible_alias = "ls", alias = "show")]
    List,
    /// 全局出站代理（隧道进程使用）；不带参数时显示当前值
    Proxy {
        /// none | system | manual
        #[arg(long)]
        mode: Option<String>,
        /// manual 模式的代理地址，例如 http://127.0.0.1:7890
        #[arg(long)]
        url: Option<String>,
    },
    /// 运行时全局项：局域网访问、启动时恢复、可执行路径、全局 Agent 说明
    #[command(visible_alias = "set")]
    Runtime(RuntimeSetArgs),
}

#[derive(Debug, Args)]
pub struct RuntimeSetArgs {
    /// 允许服务 / Actions / 全局入口监听 0.0.0.0（默认只监听 127.0.0.1）
    #[arg(long, value_name = "true|false")]
    pub lan_access: Option<bool>,
    /// 守护进程启动时恢复上次运行的 GPT Actions（MCP 服务不看它：没被 gld stop 过就恢复）
    #[arg(long, value_name = "true|false")]
    pub restore_on_launch: Option<bool>,
    /// 全局可执行文件搜索路径（换行或分号分隔）
    #[arg(long)]
    pub executable_paths: Option<String>,
    /// 注入给所有项目 Agent 的全局说明
    #[arg(long)]
    pub ai_instructions: Option<String>,
    /// 全局说明文件来源，逗号分隔（如 cursor,claude,codex）
    #[arg(long)]
    pub instruction_sources: Option<String>,
    /// 全局 Skill 来源，逗号分隔
    #[arg(long)]
    pub skill_sources: Option<String>,
    /// 点名注入给所有项目的说明文件，逗号或换行分隔，可写 ~/；任何工具集都注入，传 "" 清空
    #[arg(long, value_name = "PATHS")]
    pub custom_instruction_paths: Option<String>,
    /// 额外的 Skill 目录，逗号或换行分隔，可写 ~/；传 "" 清空
    #[arg(long, value_name = "PATHS")]
    pub custom_skill_paths: Option<String>,
    /// 本机装的 Skill 里不交给 AI 的，按名字，逗号分隔；传 "" 清空。项目自己的不受影响
    #[arg(long, value_name = "NAMES")]
    pub hidden_skills: Option<String>,
}

// -------------------------------------------------------------- planning

#[derive(Debug, Subcommand)]
pub enum PlanningCmd {
    /// 显示当前模式、Goal / Plan 与执行台账
    #[command(visible_alias = "ls", alias = "show")]
    List,
    /// 切换模式：direct（自由改）| plan（只读，AI 先出计划）| goal（写操作须绑定 Goal）
    Mode { mode: String },
    #[command(subcommand)]
    Goal(GoalCmd),
    #[command(subcommand)]
    Plan(PlanCmd),
    /// 人工批准或驳回 AI 申请的 waiver（豁免某条要求）
    #[command(subcommand)]
    Waiver(WaiverCmd),
}

#[derive(Debug, Subcommand)]
pub enum WaiverCmd {
    /// 批准 waiver：只对当前要求有效，要求再变就要重新批准
    Approve { link_id: String },
    /// 驳回 waiver：撤销它，被豁免的要求照旧要有证据
    Reject {
        link_id: String,
        #[arg(long)]
        reason: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum GoalCmd {
    Create {
        #[arg(long)]
        title: String,
        #[arg(long)]
        objective: String,
        /// 可多次给出
        #[arg(long = "criterion")]
        criteria: Vec<String>,
        #[arg(long = "constraint")]
        constraints: Vec<String>,
    },
    Update {
        goal_id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        objective: Option<String>,
        /// active | paused | completed | awaiting_acceptance | archived | cancelled
        #[arg(long)]
        status: Option<String>,
        #[arg(long = "constraint")]
        constraints: Option<Vec<String>>,
        /// 已完成的验收项 id，逗号分隔
        #[arg(long)]
        done: Option<String>,
        #[arg(long)]
        focus: Option<bool>,
    },
    /// 人工验收通过并归档
    Accept { goal_id: String },
    /// 驳回验收，Goal 回到 active
    Reject {
        goal_id: String,
        #[arg(long)]
        feedback: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum PlanCmd {
    Create {
        #[arg(long)]
        title: String,
        #[arg(long)]
        objective: String,
        #[arg(long)]
        goal: Option<String>,
        /// 可多次给出
        #[arg(long = "step")]
        steps: Vec<String>,
    },
    Update {
        plan_id: String,
        /// draft | active | paused | completed | awaiting_acceptance | archived | cancelled
        #[arg(long)]
        status: Option<String>,
        /// STEP_ID=STATUS[:备注]，可多次；STATUS 为 pending|in_progress|completed|blocked|skipped
        #[arg(long = "step")]
        steps: Vec<String>,
        #[arg(long)]
        focus: Option<bool>,
    },
    Accept {
        plan_id: String,
    },
    Reject {
        plan_id: String,
        #[arg(long)]
        feedback: Option<String>,
    },
}
