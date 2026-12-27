//! CCNM `kind=remote` 成员转发、写会话句柄与远端错误分类。

#[cfg(not(feature = "ccnm-bridge"))]
mod disabled {
    use super::super::*;

    pub(in crate::hub) struct Connections;

    impl Connections {
        pub(in crate::hub) fn new() -> Self {
            Self
        }

        pub(in crate::hub) fn holds_member(&self, _key: &str) -> bool {
            false
        }

        pub(in crate::hub) fn revoke_grant_writers(&self, _grant_id: &str) {}

        pub(in crate::hub) fn before_member_snapshot(&self) -> u64 {
            0
        }

        pub(in crate::hub) fn reconcile_members(
            &self,
            _before: u64,
            _keep: impl Fn(&CcnmMember) -> bool,
        ) {
        }

        pub(in crate::hub) fn close_all(&self) {}
    }

    pub(in crate::hub) struct RemoteTool;

    pub(in crate::hub) fn is_remote_session_tool(_name: &str) -> bool {
        false
    }

    pub(in crate::hub) fn find_remote_tool(_name: &str) -> Option<&'static RemoteTool> {
        None
    }

    pub(in crate::hub) fn remote_tool_definitions(_any_coding: bool) -> Vec<Value> {
        Vec::new()
    }

    pub(in crate::hub) fn remote_tool_names(_with_coding: bool) -> Vec<&'static str> {
        Vec::new()
    }

    impl Hub {
        pub(in crate::hub) fn ccnm_write_access(
            &self,
            _auth: &AuthContext,
            _member: &CcnmMember,
        ) -> Result<(), (&'static str, &'static str)> {
            Err((
                "CAPABILITY_UNAVAILABLE",
                "CCNM remote bridge is disabled in this build (feature `ccnm-bridge` is off).",
            ))
        }

        pub(in crate::hub) fn call_remote(
            &self,
            _auth: &AuthContext,
            _tool: &'static RemoteTool,
            member: &CcnmMember,
            _args: &Value,
        ) -> Value {
            ccnm_disabled(member)
        }

        pub(in crate::hub) fn coding_session(
            &self,
            _auth: &AuthContext,
            _tool: &str,
            member: &CcnmMember,
            _args: &Value,
        ) -> Value {
            ccnm_disabled(member)
        }
    }

    fn ccnm_disabled(member: &CcnmMember) -> Value {
        plain_result(tool_err(WorkspaceError::ToolDetails {
            code: "CAPABILITY_UNAVAILABLE",
            message: format!(
                "Remote workspace {} cannot be reached because CCNM bridge is disabled in this build (feature `ccnm-bridge` is off).",
                member.name
            ),
            category: "capability",
            retryable: false,
            details: json!({ "workspace": { "id": member.id, "name": member.name } }),
        }))
    }
}

#[cfg(not(feature = "ccnm-bridge"))]
pub(super) use disabled::*;

#[cfg(feature = "ccnm-bridge")]
pub(super) use enabled::*;

#[cfg(feature = "ccnm-bridge")]
mod enabled {
    use super::super::*;

    pub(in crate::hub) use crate::bridge::session::Connections;

    pub(in crate::hub) fn is_remote_session_tool(name: &str) -> bool {
        remote_tools::is_session_tool(name)
    }

    pub(in crate::hub) fn find_remote_tool(name: &str) -> Option<&'static RemoteTool> {
        remote_tools::find(name)
    }

    pub(in crate::hub) fn remote_tool_definitions(any_coding: bool) -> Vec<Value> {
        remote_tools::definitions(any_coding)
    }

    impl Hub {
        /// 远端成员：参数过白名单，经 bridge 转一次，结果原样带回来。
        ///
        /// 远端的 `content` / `structuredContent` / `isError` 一个字都不改
        /// （验收项 H04）——那是 ccnm 的契约，改了模型看到的就不是远端说的话。
        /// 是哪个成员答的放在 `_meta` 里，不往 ccnm 的结构化结果里塞字段。
        pub(in crate::hub) fn call_remote(
            &self,
            auth: &AuthContext,
            tool: &'static RemoteTool,
            member: &CcnmMember,
            args: &Value,
        ) -> Value {
            let missing = tool.missing_required(args);
            if !missing.is_empty() {
                return plain_result(tool_err(WorkspaceError::ToolDetails {
                    code: "MISSING_ARGUMENT",
                    message: format!("{} needs {}", tool.name, missing.join(", ")),
                    category: "validation",
                    retryable: false,
                    details: json!({ "missing": missing }),
                }));
            }
            // 超了 gld 这边上限的参数（现在只有 wait_ms）：在这边拒，不替调用方
            // 改小——改小它会以为自己等过了（见 remote_tools::MAX_WAIT_MS）。
            if let Some((argument, max)) = tool.over_limit(args) {
                return plain_result(tool_err(WorkspaceError::ToolDetails {
                code: "ARGUMENT_OUT_OF_RANGE",
                message: format!(
                    "{} takes {argument} up to {max} through this hub, which cuts a remote call off at {} seconds. Ask for less, and call again if the command is still running.",
                    tool.name,
                    crate::bridge::session::CALL_TIMEOUT.as_secs()
                ),
                category: "validation",
                retryable: false,
                details: json!({ "argument": argument, "max": max }),
            }));
            }
            // exec_command 的期限要分前台后台看：后台的期限是命令自己的事（调用
            // 立刻返回），前台的却要跟 hub 的调用预算比——远端那个 120000 的默认
            // 值本身就打得爆它，见 remote_tools::MAX_FOREGROUND_TIMEOUT_MS。
            let foreground = remote_tools::foreground_timeout(tool, args);
            if let remote_tools::ForegroundTimeout::TooLong { max } = foreground {
                return plain_result(tool_err(WorkspaceError::ToolDetails {
                code: "ARGUMENT_OUT_OF_RANGE",
                message: format!(
                    "{} takes timeout_ms up to {max} in the foreground through this hub, which cuts a remote call off at {} seconds; a longer call would end the coding session and stop every background command in it. Set run_in_background instead, then watch it with remote_read_output.",
                    tool.name,
                    crate::bridge::session::CALL_TIMEOUT.as_secs()
                ),
                category: "validation",
                retryable: false,
                details: json!({ "argument": "timeout_ms", "max": max }),
            }));
            }
            let mut forwarded = tool.forward_arguments(args);
            if let remote_tools::ForegroundTimeout::Fill(ms) = foreground {
                forwarded["timeout_ms"] = json!(ms);
            }
            if remote_tools::needs_coding(tool) {
                return self.call_coding(auth, tool, member, args, forwarded);
            }
            match self
                .connections
                .call(&auth.tag(), member, tool.remote_name, forwarded)
            {
                Ok(result) => tag_remote(result, member, Mode::Read),
                Err(error) => plain_result(remote_failure(tool.name, member, error)),
            }
        }

        /// 调用侧先按当前成员名单和稳定项目 ID 解析目标；这里判断该成员可否开写连接。
        pub(in crate::hub) fn ccnm_write_access(
            &self,
            auth: &AuthContext,
            member: &CcnmMember,
        ) -> Result<(), (&'static str, &'static str)> {
            if !auth.may_write_project() || (auth.grant().is_none() && !auth.is_local_operator()) {
                return Err((
                    "GRANT_CANNOT_WRITE_REMOTE",
                    "Remote writing requires a project write grant.",
                ));
            }
            if self.tool_profile == "read-only" {
                return Err(("HUB_IS_READ_ONLY", "The hub is configured read-only."));
            }
            if member.max_mode == Mode::Read {
                return Err(("REMOTE_IS_READ_ONLY", "The workspace is configured read-only. To allow writing, remove it and run `gld remote add <project>` again without --mode read."));
            }
            Ok(())
        }

        pub(in crate::hub) fn call_coding(
            &self,
            auth: &AuthContext,
            tool: &'static RemoteTool,
            member: &CcnmMember,
            args: &Value,
            forwarded: Value,
        ) -> Value {
            if let Err(why) = self.ccnm_write_access(auth, member) {
                return remote_write_denied(member, why);
            }
            let Some(handle) = args
                .get(remote_tools::HANDLE_ARG)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                return plain_result(tool_err(WorkspaceError::ToolDetails {
                    code: "MISSING_ARGUMENT",
                    message: format!(
                        "{} needs {}: call remote_coding_begin on {} first.",
                        tool.name,
                        remote_tools::HANDLE_ARG,
                        member.name
                    ),
                    category: "validation",
                    retryable: false,
                    details: json!({ "missing": [remote_tools::HANDLE_ARG] }),
                }));
            };
            match self.connections.call_coding(
                auth.id(),
                member,
                handle,
                tool.remote_name,
                forwarded,
            ) {
                Ok(result) => tag_remote(result, member, Mode::Coding),
                Err(error) => plain_result(coding_failure(tool.name, member, error)),
            }
        }

        /// `remote_coding_begin` / `remote_coding_end`。
        pub(in crate::hub) fn coding_session(
            &self,
            auth: &AuthContext,
            tool: &str,
            member: &CcnmMember,
            args: &Value,
        ) -> Value {
            if let Err(why) = self.ccnm_write_access(auth, member) {
                return remote_write_denied(member, why);
            }
            if tool == remote_tools::CODING_END {
                let handle = args
                    .get(remote_tools::HANDLE_ARG)
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.connections.end_coding(auth.id(), member, handle);
                // 幂等：句柄本来就没了也报成功。调用方重试一次关闭不该拿到失败，
                // 而"已经关了"和"刚刚关掉"对它是同一件事。
                return plain_result(tool_ok(json!({
                    "closed": true,
                    "workspace": remote_ref(member),
                    "note": "Only a matching session is closed and loses its output refs. An old or unrecognized handle does not release another session's write lock."
                })));
            }
            match self.connections.begin_coding(auth.id(), member) {
                Ok(handle) => plain_result(tool_ok(json!({
                    "coding_handle": handle,
                    "workspace": remote_ref(member),
                    "tools": remote_tools::CODING_TOOLS.iter().map(|t| t.name).collect::<Vec<_>>(),
                    "note": "This holds the write lock on that machine. Call remote_coding_end as soon as you are done; it also ends by itself after a few idle minutes, and its output_ref values do not survive that."
                }))),
                Err(error) => {
                    plain_result(coding_failure(remote_tools::CODING_BEGIN, member, error))
                }
            }
        }
    }

    pub(in crate::hub) fn remote_write_denied(
        member: &CcnmMember,
        (code, reason): (&'static str, &'static str),
    ) -> Value {
        plain_result(tool_err(WorkspaceError::ToolDetails {
            code,
            message: format!("{}: {reason}", member.name),
            category: "permission",
            retryable: false,
            details: json!({ "workspace": remote_ref(member) }),
        }))
    }

    /// hub 暴露的远端工具名，用在报错和 `list_workspaces` 里。
    pub(in crate::hub) fn remote_tool_names(with_coding: bool) -> Vec<&'static str> {
        let mut names: Vec<_> = remote_tools::READ_TOOLS.iter().map(|t| t.name).collect();
        if with_coding {
            names.extend([remote_tools::CODING_BEGIN, remote_tools::CODING_END]);
            names.extend(remote_tools::CODING_TOOLS.iter().map(|t| t.name));
        }
        names
    }

    pub(in crate::hub) fn remote_ref(member: &CcnmMember) -> Value {
        json!({ "id": member.id, "name": member.name })
    }

    /// 一次远端调用没走通，翻译成模型和操作员都能照着做事的错。
    ///
    /// 每种失败一个码：告诉模型「重试有没有用」，告诉操作员「该去看哪儿」。
    /// 合成一个 REMOTE_ERROR 的话，「ccnm 没装」和「网络抖了一下」看起来一样。
    ///
    /// `Closed` 会把远端 stderr 的最后一段带出来——ccnm 的 `CCNM_E_*` 诊断只在
    /// 那里，丢掉就只剩「连接断了」，没人查得下去。gld 从不往 bridge 传凭据，
    /// 这段文本里也就不会有。
    pub(in crate::hub) fn remote_failure(
        tool: &str,
        member: &CcnmMember,
        error: PeerError,
    ) -> Value {
        let (code, category, retryable) = match &error {
            // 本机根本没起来这个程序：装没装、路径对不对，是操作员的事。
            PeerError::Spawn { .. } => ("REMOTE_BRIDGE_NOT_STARTED", "runtime", false),
            PeerError::Write(_) => ("REMOTE_BRIDGE_CLOSED", "runtime", true),
            PeerError::Closed { stderr, .. } => classify_startup_failure(stderr),
            // 只读工具没有副作用，重试是安全的。写操作另走 coding_failure。
            PeerError::Timeout { .. } => ("REMOTE_TIMEOUT", "runtime", true),
            PeerError::Malformed { .. } => ("REMOTE_PROTOCOL_ERROR", "runtime", false),
            PeerError::Remote { .. } => ("REMOTE_REFUSED", "runtime", false),
            PeerError::Handshake(_) => ("REMOTE_PROTOCOL_MISMATCH", "runtime", false),
            // 远端那一版没这个工具 / 不收这个参数。**调用没发出去**，所以它跟
            // 「断在半路」是两回事：那边什么都没做，重试也没用，要升级 ccnm。
            PeerError::Unsupported { .. } => ("REMOTE_TOOL_UNSUPPORTED", "validation", false),
        };
        // 拒绝是照着对面哪一份能力做的，说出来才判断得了"我升过 ccnm 了吗"、
        // "是不是连错机器了"（跨仓评审 X10：能力代次不用另造，握手的 serverInfo
        // 加 tools/list 就是）。只有这一种错有这份依据——别的错发生在核对之前。
        let mut details = json!({ "workspace": remote_ref(member) });
        if let PeerError::Unsupported { remote, .. } = &error {
            details["remote_capabilities"] = remote.to_value();
        }
        // 远端的 ccnm 只在有 server 可转时才列 call_mcp_tool（P49），所以"没有这个
        // 工具"多半不是版本旧，而是那边没东西可转：说"升级 ccnm"会把人支错方向。
        let message = match &error {
        PeerError::Unsupported {
            argument: None,
            remote,
            ..
        } if tool == "remote_call_mcp_tool" => format!(
            "{tool} on remote workspace {}: the ccnm on that machine offers no MCP server to relay -- none is declared in the project's .mcp.json or installed for the account the runtime uses, [runtime_mcp] is off in its config, or it predates relaying MCP servers. It reports itself as {}; the call was not sent.",
            member.name,
            remote.label()
        ),
        _ => format!("{tool} on remote workspace {}: {error}", member.name),
    };
        tool_err(WorkspaceError::ToolDetails {
            code,
            message,
            category,
            retryable,
            details,
        })
    }

    /// 远端在 MCP 握手之前就失败了，从它 stderr 上那句话认出是哪一种。
    ///
    /// ccnm 的写锁有两种拿不到（协议第 7 节），**给调用方的指示完全相反**：
    ///
    /// - **busy**：别人正开着一个会话。等一会儿，或者改用只读。可重试。
    /// - **unknown**：锁的状态说不清（锁文件坏了、上次的持有者被打断留下了
    ///   `held`）。协议原话是「人去看现场，不要重试到它"好了"」——因为"好了"
    ///   的另一种可能是两个 Agent 同时在改一棵树。**绝不标可重试。**
    ///
    /// **只看消息的第一行。**ccnm 的 fixture 自己写着「第一行之后是给人的排查
    /// 指引，措辞会变」：busy 那条后面跟着三行"去哪儿找持有者"，里面也带着
    /// `held`、`guard` 这些词。在整段 stderr 上做包含匹配，ccnm 哪天改一句指引，
    /// 一个 busy 就会被读成 unknown。
    ///
    /// 认不出来按「连接断了、可以重试」走——那是原来的行为。但 unknown 的关键词
    /// 优先匹配：把 unknown 说成可重试才是危险的那一边。
    pub(in crate::hub) fn classify_startup_failure(
        stderr: &str,
    ) -> (&'static str, &'static str, bool) {
        let line = guard_message_line(stderr);
        if line.contains("state is unknown")
            || line.contains("state is incomplete or unknown")
            || line.contains("left held")
            || line.contains("refusing to transfer write authority")
        {
            return ("REMOTE_WRITE_LOCK_UNKNOWN", "runtime", false);
        }
        if line.contains("write guard is busy") {
            return ("REMOTE_WRITE_LOCK_BUSY", "runtime", true);
        }
        ("REMOTE_BRIDGE_CLOSED", "runtime", true)
    }

    /// ccnm 启动失败的 stderr 里，真正表示"哪一种失败"的那一行。
    ///
    /// 形状是固定的（协议 11.2）：第一行是 `CCNM_E_*:` 这个名字，第二行是消息，
    /// 再往后是给人看的排查步骤。所以取的是**跳过错误码名之后的第一行非空内容**。
    pub(in crate::hub) fn guard_message_line(stderr: &str) -> String {
        stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            // `CCNM_E_POLICY:` 这类名字本身不带信息量，跳过去看下一行。
            .find(|line| !(line.starts_with("CCNM_E_") && line.ends_with(':')))
            .unwrap_or_default()
            .to_ascii_lowercase()
    }

    /// coding 会话调用失败。
    pub(in crate::hub) fn coding_failure(
        tool_name: &str,
        member: &CcnmMember,
        error: CodingError,
    ) -> Value {
        let tool = tool_name;
        match error {
            // 握手失败时还没有发工具调用，不能把它报成写操作结果未知。
            CodingError::Peer(error) if tool == remote_tools::CODING_BEGIN => {
                remote_failure(tool, member, error)
            }
            CodingError::WriterBusy => tool_err(WorkspaceError::ToolDetails {
                code: "REMOTE_WRITE_LOCK_BUSY",
                message: format!("{tool} on {}: {error}", member.name),
                category: "runtime",
                retryable: true,
                details: json!({ "workspace": remote_ref(member), "reason": "writer_busy" }),
            }),
            CodingError::NoSuchSession => tool_err(WorkspaceError::ToolDetails {
                code: "REMOTE_CODING_HANDLE_UNKNOWN",
                message: format!("{tool} on {}: {error}", member.name),
                category: "validation",
                retryable: false,
                details: json!({ "workspace": remote_ref(member) }),
            }),
            // 同一个会话上还有调用在跑。这个可以重试——等前一个完事就行，
            // 跟"远端做没做不知道"完全是两回事。
            CodingError::Busy => tool_err(WorkspaceError::ToolDetails {
                code: "REMOTE_CODING_BUSY",
                message: format!("{tool} on {}: {error}", member.name),
                category: "runtime",
                retryable: true,
                details: json!({ "workspace": remote_ref(member) }),
            }),
            CodingError::SessionEnded => tool_err(WorkspaceError::ToolDetails {
                code: "REMOTE_CODING_SESSION_ENDED",
                message: format!("{tool} on {}: {error}", member.name),
                category: "runtime",
                // 可重试，但重试的是「重新 begin」，不是「再发一次这条」。
                retryable: false,
                details: json!({
                    "workspace": remote_ref(member),
                    "next": "remote_coding_begin"
                }),
            }),
            // 写操作断在半路：**远端做没做，这边不知道**。不标可重试——
            // 重发一次 apply_patch 或 exec_command 可能是第二次执行
            // （RFC-0002 5.4 / 验收项 H07）。
            // 远端没这个工具 / 不收这个参数：调用根本没发出去，远端什么都没做。
            // 绝不能报成 outcome unknown——那会让人去远端翻有没有半截的改动。
            CodingError::Peer(PeerError::Unsupported {
                tool,
                argument,
                remote,
            }) => remote_failure(
                tool_name,
                member,
                PeerError::Unsupported {
                    tool,
                    argument,
                    remote,
                },
            ),
            CodingError::Peer(peer) => {
                let unknown = matches!(
                    peer,
                    PeerError::Timeout { .. } | PeerError::Closed { .. } | PeerError::Write(_)
                );
                if unknown {
                    tool_err(WorkspaceError::ToolDetails {
                    code: "REMOTE_OUTCOME_UNKNOWN",
                    message: format!(
                        "{tool} on {} lost the connection mid-call, so whether the remote machine did it is unknown: {peer}. The coding session went with the connection, and so did anything it had running in the background there. Check the remote workspace before trying again; do not just resend.",
                        member.name
                    ),
                    category: "runtime",
                    retryable: false,
                    details: json!({
                        "workspace": remote_ref(member),
                        "outcome": "unknown",
                        "next": "remote_coding_begin, then look at the workspace"
                    }),
                })
                } else {
                    remote_failure(tool, member, peer)
                }
            }
        }
    }

    /// 在远端结果上标一句「谁答的、什么模式」。
    ///
    /// 放 `_meta` 不放 `structuredContent`：那是 ccnm 的契约，往里塞字段会跟
    /// 它自己的键撞（验收项 H04 要求原样保留）。
    pub(in crate::hub) fn tag_remote(mut result: Value, member: &CcnmMember, mode: Mode) -> Value {
        if let Some(object) = result.as_object_mut() {
            object.insert(
                "_meta".into(),
                json!({ "gld/workspace": remote_ref(member), "gld/mode": mode.as_str() }),
            );
        }
        result
    }
}
