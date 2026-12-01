# gld 仓库约定

给在这个仓库里干活的 AI（经 gld 连进来的 ChatGPT、Codex 等）。通用规则在用户的全局说明里，这里只写 gld 自己的。

## 先看哪里

- 排队和认领只看 `task_plan.md`；动手前再看审查 `docs/reviews/2026-09-23-lifecycle-and-docs-audit.md` 里相关的最新一节。
  每个待办的目标、要求和验收标准在 `docs/goals.md`，接手先读它。
- 已经写下的决定不要自己推翻。觉得不对，先拿依据问用户。

## 当前目标、要求与验收标准

目标：让一个 gld 宿主稳定服务多项目和连接器，按授权接入节点和微信，并让任务完成有可复核的证据。先 `git fetch origin`、`git status --short --branch`、`git rev-parse HEAD`；只从 [task_plan.md](task_plan.md) 认领一个可验收的小步，范围与命令见 [goals.md](docs/goals.md)，证据追加到审查，不另开状态表。

- **D18 授权收口。** 先读 [RFC-0015](docs/rfc/0015-unified-client-access.md)。C 剩余验收是节点断连期间撤销 grant，再重连；隔离环境中的真实运行测试进程须被回收，其他 grant 与本机操作者不受影响。D/E 按计划推进统一 CLI 和切换验证：改帮助先跑 `scripts/gen-cli-docs.sh`；新旧凭据、版本拒绝与真实连接器按 RFC 矩阵分别验收。破坏性授权切换不能当成普通升级。
- **D20-A1.2 是下一段 Planning 源码。** 在现有 Plan/Goal 存储关联任务与检查，按 [RFC-0017](docs/rfc/0017-main-bot-and-channel-orchestration.md) 补回读、跨项目/主体拒绝、重复绑定幂等及旧/损坏记录处理；跑 `cargo test -p gld-core --lib --locked -- planning::`，相关用例须执行且 0 失败。当前快照核验和正式完成接线等 A1.2 后续分片，不把执行退出 0 当作完成。D19 节点与 shun 按 [RFC-0016](docs/rfc/0016-modular-node-capabilities-and-shun.md) 的依赖拆开；D16-M2/M3、D10-W0/W1 与桌面场景按 [真实场景验收队列](docs/goals.md#b-产品验收队列task_planmd产品功能与真实场景验收) 留实际平台和连接器证据，M3 前不把 L0 标为完成。
- **D21 微信桥接。** #23 已合入 main，不重复实现；本人微信真实接通仍待明确授权、部署安排和本人登录。Node ≥22.13，隔离环境跑 `npm test --prefix integrations/wechat`，构建后跑 `GLD_TEST_BIN="$PWD/target/debug/gld" npm run test:gld --prefix integrations/wechat`；两者均须 0 失败。真实验收按 [微信接入](docs/connect-wechat.md)：`/help` 回复实际到达手机，项目和任务结果能查，重启不重复派发；API 接受不等于手机送达。
- **验证分层。** 本地文档改动跑 `cargo test --locked -p gld --test docs_have_no_home_paths --test docs_links_resolve` 和 `git diff --check`，要求测试 0 失败、无空白错误。运行服务相关测试使用每次新建的隔离 `GLD_HOME`；推送前（含仅文档）仍跑 [完整回归](docs/goals.md#推送前门禁)。源码合并、真实场景验证和部署分别报告。

## 需求、部署

- 用户说的"无痛 / 无感知升级"指：ChatGPT 等连接器不用删、不用重新授权、地址不变。做法是换二进制再
  `gld daemon restart`（断开零点几秒，先查没有在跑的命令），见 `docs/install.md` 的「升级」。
  它不是零中断交接；那是没实现的 RFC-0008，不能拿来挡升级。
- 把需求的意思放大或缩小（比如把"别让连接器失效"变成"一秒都不能断"）、决定不部署、推翻已有做法：先问用户，
  不要自己定成规则写进文档。
- 换本机二进制、重启守护进程、建或撤 grant、推送、发版，都要用户点头。浏览器 grant 的地址就是凭据，让用户自己在终端建。

## 改代码

- 每做完一个能单独验证的小步就提交，一个提交一件事，说明写"为什么"。别攒一大片不提交的改动。
  三个行为改动（比如重试、报错降级、新提示字段）是三个提交，不是一个。
- 提交说明照仓库历史的格式：标题 `类型(范围): 一句话`，类型用 `fix` / `feat` / `docs` / `test`；空一行写
  为什么改、怎么验的。只有一行标题的提交，过几周没人看得懂当时为什么这么改。
- 所有 PR 描述与提交信息都要简洁直接，避免冗长密集。
- 改了工具的行为或回包字段，同一个提交里改 `docs/concepts.md` 对应那一节（工具规则只写在那里）；
  `docs/project-lifecycle.md` 只写做法、链过去，不再抄一份字段说明。
- 改了守护进程 `Request` / `Response` 的形状，把 `PROTOCOL_VERSION` 加一；改了命令行帮助，跑 `scripts/gen-cli-docs.sh`
  （门禁不比对内容，忘了跑不会报错）。
- 测试用隔离的 `GLD_HOME`，别碰 `~/.config/gld`。收尾跑 `cargo test --workspace --all-targets --locked`、
  `cargo clippy --workspace --all-targets --locked -- -D warnings`、`cargo fmt --all -- --check`。
- 写进注释和提交说明的事实（"某 SDK 会怎样"）先核对源码或实测；没核对就写明没核对。
- 你是经 gld 在开发 gld：gld 自己的工具报错、逼你绕路、让你多调好几次，都是这个项目的缺陷。绕过去可以，
  但要在交付说明里写出来（哪个工具、什么报错、你怎么绕的），最好追加进审查。2026-10-18 那轮撞到了
  `WORKSPACE_PATH_PROTECTED` 误判和每次提交后要两次 `refresh_baseline`，都只绕没报（审查 §28）。

## 写文档

- 读者是新手：先写怎么做，再写为什么，写清出错会怎样。别写"候选、门禁、激活"这类空词，别堆"不能……不能……"。
- 仓库公开：不写本机绝对路径（用 `~/` 或仓库内相对路径）、个人域名、主机名、邮箱。路径有测试拦，其余靠自己。
- 当前状态只改 `task_plan.md`；审查只追加事实和证据，不改旧节。
