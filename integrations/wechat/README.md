# GLD WeChat Bridge / 微信桥接

## 简介 / Overview

按微信官方 ClawBot iLink 协议，把本人微信私聊接到已授权的 GLD HTTP MCP。
独立 Node.js 适配器，零 npm 依赖；GLD 继续管理项目、授权和 Agent 任务。

An optional, dependency-free Node.js bridge between Weixin iLink and an explicitly authorized GLD MCP endpoint.

## 场景 / Use cases

一份微信绑定操作 GLD 的动态全部项目，项目增删自动跟随；显式开启执行后，向本机项目派发任务并接收状态变化。
文本私聊接入，完整范围见[使用文档](../../docs/connect-wechat.md)。

## 用法 / Usage

需要 Node.js ≥ 22.13.0。从仓库根目录运行：

```bash
node integrations/wechat/src/cli.mjs login
# 配好 GLD_MCP_URL 与独立 GLD_MCP_TOKEN 后：
node integrations/wechat/src/cli.mjs run
```

在微信发送 `/help`、`/projects`、`/use <完整项目名或 ID>`；`/use` 只设置后续消息的默认目标，其他项目的任务继续运行。
派发任务需 `run --allow-run`；默认仅查询，默认 Agent 为 `codex`。
Agent 名单和任务查询也要求 GLD 授权提供 `agent_manage`；只读 token 可列项目和选择项目。

## 注意 / Notes

- **专用 API token 是接入前置。**使用匹配协议 20 的源码 CLI / daemon，通过 `gld grant add wechat --write --ttl 30d` 创建默认全部项目的任务授权；仅查项目可省略 `--write`。旧运行服务先按既有升级与 D18 切换安排处理，[完整步骤](../../docs/connect-wechat.md)说明权限和执行开关。
- `login` 展示官方登录链接，按[接入步骤](../../docs/connect-wechat.md)在本人手机确认；登录材料只保存在本机。
- 当前范围、异常恢复和真实账号验收步骤均在[使用文档](../../docs/connect-wechat.md)；自动化测试的微信侧使用模拟响应，不代表手机端已收到消息。

## 验证 / Verification

默认套件使用隔离状态和模拟服务，不连接真实微信或在用 GLD：

```bash
npm test --prefix integrations/wechat
```

另有真实 GLD 集成测试，显式使用当前源码构建的二进制。测试自行创建临时 GLD_HOME、项目和独立回环端口，通过正常 CLI 签发、轮换和撤销测试 token；微信侧仍为模拟服务，不调用真实 Agent：

```bash
cargo build --locked
GLD_TEST_BIN="$PWD/target/debug/gld" npm run test:gld --prefix integrations/wechat
```
