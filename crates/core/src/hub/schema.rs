//! Hub 的 MCP 握手信息、连接指令与授权工具表合成。

use super::*;

/// 经 hub 不暴露的工具：它们改的是所有对话共享的服务端状态，见模块说明第 1 条。
pub(super) const HIDDEN_TOOLS: &[&str] = &["set_default_cwd", "get_default_cwd"];

pub(super) const INSTRUCTIONS_BASE: &str = "This server is a gld hub: one connection to several workspaces. Every workspace tool call must include `workspace` (a project id or name returned by list_workspaces, or the exact managed ID returned by work_session). Listing projects, work_session start/list and machine MCP relay calls do not need a workspace. The server keeps no current workspace, so pass it again on every workspace call and never rely on the workspace of an earlier call. Workspaces are isolated from each other: paths are relative to the selected workspace root, command sessions and output_ref values only exist in the workspace that created them, and planning mode, permissions and tool sets are enforced per workspace. Before working in a workspace for the first time in a conversation, call workspace_context for it and follow only that workspace's instructions; never apply one workspace's instructions or skills to another. Planning mode is controlled exclusively by the gld CLI, and only the human operator can accept Goal or Plan reviews. If an operation returns DANGEROUS_OPERATION_REQUIRES_CONFIRMATION, retry the same tool with confirm=true only when the user's request already clearly authorizes it; otherwise ask the user. A workspace listed with kind=node is on a native gld machine: use its exact hub workspace id with the normal tools; offline nodes never fall back to this machine.";

/// 仅在当前连接可见至少一个 `kind=remote`（ccnm）成员时追加，和 `list_tools_for`
/// 按需暴露 `remote_*` 工具保持同一口径，避免纯本机/原生节点连接浪费上下文解释不存在的双轨工具。
pub(super) const INSTRUCTIONS_REMOTE: &str = " A workspace listed with kind=remote is managed by ccnm and is reached only through the tools named remote_*, which it lists; the hub's own tools do not work on it and the remote_* tools do not work on a local workspace. The two sets are different contracts even where the names look alike, so never substitute one for the other, and read a remote workspace only through its own tools rather than assuming anything about it from a local one.";

impl Hub {
    #[cfg(feature = "machine-mcp")]
    pub(super) fn installed_mcp(&self) -> Installed {
        #[cfg(test)]
        if let Some(installed) = &self.installed {
            return installed.clone();
        }
        machine_mcp::read_installed()
    }

    #[cfg(not(feature = "machine-mcp"))]
    pub(super) fn relay_definitions(&self, _settings: &AppSettings) -> Vec<Value> {
        Vec::new()
    }

    /// 开着而且装着的 MCP server 转给 AI 的那三个工具；一个都没有、或者服务是
    /// read-only 时不列（转过去的工具能做什么由 server 决定，只读管不住它）。
    #[cfg(feature = "machine-mcp")]
    pub(super) fn relay_definitions(&self, settings: &AppSettings) -> Vec<Value> {
        if self.tool_profile == "read-only" || settings.relayed_mcp_servers.is_empty() {
            return Vec::new();
        }
        let installed = self.installed_mcp();
        let offered = machine_mcp::relay::offered(&settings.relayed_mcp_servers, &installed);
        if offered.is_empty() {
            return Vec::new();
        }
        Relay::definitions(&offered)
    }

    pub(super) fn initialize_result(&self, auth: &AuthContext) -> Value {
        let snapshot = self
            .snapshot()
            .map(|(members, settings)| (visible_for(members, auth, &self.tool_profile), settings));
        let has_remote = snapshot.as_ref().is_ok_and(|(members, _)| {
            members
                .iter()
                .any(|member| matches!(member, Member::Remote(_)))
        });
        let catalog = match &snapshot {
            Ok((members, settings)) if members.is_empty() => {
                if self.work_sessions_offered(settings, auth) {
                    "No user projects are registered. For a non-project task use work_session action=start; no gld add or Git repository is needed.".into()
                } else {
                    "No workspaces are in this hub yet; the operator adds them from the gld CLI."
                        .into()
                }
            }
            Ok((members, _)) => {
                let lines = members
                    .iter()
                    .map(|member| match member {
                        // 一键放行的项目在连上的第一眼就标出来，workspace_context 里再给全文。
                        Member::Local(local) if local.runtime.command_policy == "all" => format!(
                            "- {} (id {}, command-policy=all: every command is allowed there; tell the user it is on and what you will run before anything risky)",
                            member.name(),
                            member.id()
                        ),
                        Member::Local(_) => format!("- {} (id {})", member.name(), member.id()),
                        Member::Native(native) => format!("- {} (id {}, native node, online={}; use this hub's workspace tools)", native.name, native.id, native.online),
                        Member::Remote(_) => format!(
                            "- {} (id {}, remote: use the remote_* tools)",
                            member.name(),
                            member.id()
                        ),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                format!(
                    "Workspaces in this hub when the connection was made (call list_workspaces for the current list):\n{lines}"
                )
            }
            Err(error) => format!("The workspace list is unavailable right now: {error}"),
        };
        let relayed = match &snapshot {
            Ok((_, settings))
                if auth.may_use_machine_mcp() && !self.relay_definitions(settings).is_empty() =>
            {
                machine_mcp_relayed_notice()
            }
            _ => String::new(),
        };
        let remote_note = if has_remote { INSTRUCTIONS_REMOTE } else { "" };
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {
                "tools": { "listChanged": false },
                "logging": {}
            },
            "serverInfo": {
                "name": SERVER_NAME,
                "title": "hub · gld",
                "version": env!("CARGO_PKG_VERSION")
            },
            "instructions": format!("{INSTRUCTIONS_BASE}{remote_note}\n\n{catalog}{relayed}")
        })
    }

    /// 本机操作员看到的工具表。
    pub fn list_tools(&self) -> Vec<Value> {
        self.list_tools_for(&AuthContext::local_operator())
    }

    /// 这条连接被授权的工具表；项目权限、服务能力和节点上限取交集。
    pub(super) fn list_tools_for(&self, auth: &AuthContext) -> Vec<Value> {
        let read_only = auth.read_only();
        let mut tools = vec![list_workspaces_definition(), workspace_context_definition()];
        tools.extend(
            list_tools_for_profile(&self.tool_profile)
                .into_iter()
                .filter(|tool| {
                    tool.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| {
                            !HIDDEN_TOOLS.contains(&name)
                                && self.node_tool_allowed(name)
                                && (!read_only || read_only_allows(name))
                        })
                })
                .map(|mut tool| {
                    require_workspace(&mut tool["inputSchema"]);
                    tool
                }),
        );
        // 有远端成员才报远端工具。一个只有本地成员的 hub 列出四个永远调不通
        // 的 `remote_*`，只会引着模型去试；`listChanged` 是 false，但这里本来
        // 就以 list_workspaces 为准，跟成员名单一个口径。
        //
        // coding 那几个同理，再窄一层：要有成员的上限真的到 coding 才列。
        // 全是只读成员时列出 `remote_coding_begin`，模型只会得到一个必然
        // 失败的调用。
        if let Ok((members, settings)) = self.snapshot() {
            if self.work_sessions_offered(&settings, auth) {
                tools.push(work_sessions::definition());
            }
            if auth.may_use_machine_mcp() {
                tools.extend(
                    self.relay_definitions(&settings)
                        .into_iter()
                        .filter(|tool| {
                            !tool["name"].as_str().is_some_and(is_machine_mcp_call_tool)
                                || auth.may_call_machine_mcp()
                        }),
                );
            }
            let members = visible_for(members, auth, &self.tool_profile);
            let remotes: Vec<&CcnmMember> = members
                .iter()
                .filter_map(|m| match m {
                    Member::Remote(remote) => Some(remote),
                    Member::Local(_) | Member::Native(_) => None,
                })
                .collect();
            if !remotes.is_empty() {
                let any_coding = remotes
                    .iter()
                    .any(|r| self.ccnm_write_access(auth, r).is_ok());
                tools.extend(remote_tool_definitions(any_coding));
            }
        }
        tools
    }

    /// server_info 里补上**这条连接**的 tools/list 实际给出的工具表（审查 D04）。
    ///
    /// 成员自己的 server_info 报的是成员工具集那一份：含 hub 隐藏掉的
    /// get/set_default_cwd，不含 list_workspaces、远端和中继工具，也没有参数。
    /// 拿它跟客户端看到的表对，对不上也说明不了问题。
    pub(super) fn with_connection_surface(&self, mut info: Value, auth: &AuthContext) -> Value {
        if let Some(object) = info.as_object_mut() {
            let mut surface = crate::tools::registry::surface_digest(&self.list_tools_for(auth));
            surface["note"] = json!(
                "The tool list this connection's tools/list returns right now. If your own tool list lacks any of these tools or parameters, the client is using a cached older list: refresh the connector's tools (ChatGPT: connector settings → refresh) instead of guessing arguments or asking for permissions."
            );
            object.insert("connection".into(), surface);
        }
        info
    }

    /// 和 [`Self::list_tools_for`] 一个口径：表里没有的，硬发 `tools/call` 也是 Unknown tool。
    pub(super) fn exposes(&self, name: &str, auth: &AuthContext) -> bool {
        if !self.node_tool_allowed(name) {
            return false;
        }
        let read_only = auth.read_only();
        name == LIST_WORKSPACES
            || name == WORKSPACE_CONTEXT
            || (name == work_sessions::TOOL && auth.may_manage_workspaces())
            || (auth.may_use_machine_mcp()
                && is_machine_mcp_tool(name)
                && (!is_machine_mcp_call_tool(name) || auth.may_call_machine_mcp()))
            || find_remote_tool(name).is_some()
            || is_remote_session_tool(name)
            || (!HIDDEN_TOOLS.contains(&name)
                && exposed_tool_names(&self.tool_profile).contains(&name)
                && (!read_only || read_only_allows(name)))
    }
}

fn machine_mcp_relayed_notice() -> String {
    #[cfg(feature = "machine-mcp")]
    {
        format!(
            "\n\nMCP servers installed on this machine are relayed too, outside any workspace: {} lists them and their tools, {} calls one.",
            machine_mcp::relay::LIST,
            machine_mcp::relay::CALL
        )
    }
    #[cfg(not(feature = "machine-mcp"))]
    {
        String::new()
    }
}

/// 只读 grant 能调的本地工具：就是 read-only 工具集那一份，和服务、项目自己的工具集
/// 再取交集。
pub(super) fn read_only_allows(name: &str) -> bool {
    exposed_tool_names("read-only").contains(&name)
}

pub(super) fn require_workspace(schema: &mut Value) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    let properties = object.entry("properties").or_insert_with(|| json!({}));
    if let Some(properties) = properties.as_object_mut() {
        properties.insert("workspace".into(), workspace_property());
    }
    let required = object.entry("required").or_insert_with(|| json!([]));
    if let Some(required) = required.as_array_mut() {
        required.insert(0, json!("workspace"));
    }
}

pub(super) fn workspace_property() -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "description": "Target project id/name from list_workspaces or exact managed workspace ID from work_session. Required on every workspace call; the hub keeps no current workspace."
    })
}

pub(super) fn list_workspaces_definition() -> Value {
    json!({
        "name": LIST_WORKSPACES,
        "title": "List workspaces",
        "description": "List the workspaces reachable through this hub. Pass one of their ids or names as `workspace` on every other tool call.",
        "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
        "annotations": {
            "title": "List workspaces",
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}

pub(super) fn workspace_context_definition() -> Value {
    let mut schema = json!({ "type": "object", "properties": {}, "additionalProperties": false });
    require_workspace(&mut schema);
    json!({
        "name": WORKSPACE_CONTEXT,
        "title": "Workspace context",
        "description": "Load one workspace's agent instructions, skills, selected history context, planning mode and available tools. Call it before working in a workspace for the first time; its instructions apply to that workspace only.",
        "inputSchema": schema,
        "annotations": {
            "title": "Workspace context",
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}
