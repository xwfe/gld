# GLD WeChat Bridge / 微信桥接

## 简介 / Overview

按微信官方 ClawBot iLink 协议，把本人微信私聊接到已授权的 GLD HTTP MCP。
独立 Node.js 适配器，零 npm 依赖；GLD 继续管理项目、授权和 Agent 任务。

An optional, dependency-free Node.js bridge between Weixin iLink and an explicitly authorized GLD MCP endpoint.

## 场景 / Use cases

在微信查看项目和任务；显式开启执行后，向选定的本机项目派发任务并接收状态变化。
文本私聊接入，完整范围见[使用文档](../../docs/connect-wechat.md)。

## 用法 / Usage

需要 Node.js ≥ 22.13.0。从仓库根目录运行：

```bash
node integrations/wechat/src/cli.mjs login
# 配好 GLD_MCP_URL 与独立 GLD_MCP_TOKEN 后：
node integrations/wechat/src/cli.mjs run
```

在微信发送 `/help`、`/projects`、`/use <完整项目名或 ID>`。
派发任务需 `run --allow-run`；默认仅查询，默认 Agent 为 `codex`。

## 注意 / Notes

- **专用 API token 是接入前置。**本次源码基线的 `gld grant add` 返回 `AUTH_NOT_READY`；签发入口见 [D18-D / D21 任务状态](../../task_plan.md)。没有有效专用 token 时，先完成该前置。
- `login` 展示官方登录链接，按[接入步骤](../../docs/connect-wechat.md)在本人手机确认；登录材料只保存在本机。
- 当前范围、异常恢复和真实账号验收步骤均在[使用文档](../../docs/connect-wechat.md)；自动化测试使用隔离数据与模拟 HTTP，不代表手机端已收到消息。

```bash
npm test --prefix integrations/wechat
```
