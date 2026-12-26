//! 本地工作区工具上下文缓存、`workspace_context` 与本地成员分发。

use super::*;

impl Hub {
    /// 本地成员：和分型之前一模一样，只多带一个调用方主体。
    pub(super) fn call_local(
        &self,
        auth: &AuthContext,
        canonical: &str,
        member: &WorkspaceProfile,
        args: &Value,
        settings: &AppSettings,
        routed: &mut Option<Routed>,
    ) -> Result<Value, Value> {
        let context = match self.context_for(member, settings) {
            Ok(context) => context,
            Err(message) => {
                return Ok(plain_result(tool_err(WorkspaceError::ToolDetails {
                    code: "WORKSPACE_UNAVAILABLE",
                    message: format!("Workspace {} cannot be opened: {message}", member.name),
                    category: "runtime",
                    retryable: false,
                    details: json!({ "workspace": local_ref(member) }),
                })))
            }
        };
        *routed = Some(Routed {
            workspace_id: member.id.clone(),
            context: Some(context.clone()),
        });

        // 项目关了 confine-reads 时，读工具能读整台机器（数据目录除外）。那是操作员给自己
        // 开的方便，不该跟着开给 grant：grant 用这个项目一律拒，说清楚怎么办（RFC-0007）。
        if auth.grant().is_some() && !member.runtime.confine_reads {
            let result = plain_result(tool_err(WorkspaceError::ToolDetails {
                code: "GRANT_NEEDS_CONFINED_READS",
                message: format!(
                    "Workspace {} lets its read tools reach outside its directory (confine-reads=false), so connections that came in with a grant cannot use it. The operator turns it back on with `gld set {} confine-reads=true`.",
                    member.name, member.name
                ),
                category: "permission",
                retryable: false,
                details: json!({ "workspace": local_ref(member) }),
            }));
            return Ok(result);
        }

        let structured = if matches!(self.members, Members::Node { .. })
            && matches!(canonical, "patch_check" | "apply_patch")
            && (self.node_project_read_only(member) || !auth.may_write_project())
        {
            tool_err(WorkspaceError::Tool {
                code: "NODE_PROJECT_READ_ONLY",
                message: "File patching is not allowed on this node project.".into(),
                category: "permission",
                retryable: false,
            })
        } else if canonical == WORKSPACE_CONTEXT {
            self.workspace_context(member, &context, auth)
        } else if (native::runs_commands(canonical)
            || (auth.is_node_project_call() && canonical == "read_output"))
            && !self.node_project_runs_commands(member)
        {
            native::commands_not_allowed(canonical, member)
        } else if !exposed_tool_names(&context.tool_profile).contains(&canonical) {
            tool_not_in_workspace(canonical, member, &context.tool_profile)
        } else if canonical == "exec_command" && auth.is_node_project_call() {
            native::run_project_test(&context, auth, args)
        } else if canonical == "server_info" {
            let mut info = call_tool_as(&context, auth, canonical, args);
            // 成员的 server_info 按项目工具集报 tools；只读 grant 调不了其中写和执行的那些，
            // 照报的话模型会去试（审查 D07）。
            if auth.read_only() {
                if let Some(tools) = info.get_mut("tools").and_then(Value::as_array_mut) {
                    tools.retain(|name| name.as_str().is_some_and(read_only_allows));
                    let count = tools.len();
                    info["tool_count"] = json!(count);
                }
            }
            self.restrict_node_surface(&mut info, member, auth);
            self.with_connection_surface(info, auth)
        } else {
            call_tool_as(&context, auth, canonical, args)
        };
        let result = wrap_mcp_tool_result(canonical, args, tag_workspace(structured, member));
        context.record_context_block("tool_return", &result);
        Ok(result)
    }

    /// 拿成员的工具上下文；配置变了就按新配置重建。
    ///
    /// 不重建的后果是：`gld ws set allowed-commands=...` 收紧了白名单，
    /// 成员自己的监听器重启后已经生效，经 hub 却还能跑旧白名单里的命令。
    pub(super) fn context_for(
        &self,
        member: &WorkspaceProfile,
        settings: &AppSettings,
    ) -> Result<SharedToolContext, String> {
        let fingerprint = context_fingerprint(member, settings);
        let mut contexts = self
            .contexts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = contexts.get(&member.id) {
            if cached.fingerprint == fingerprint {
                return Ok(cached.context.clone());
            }
        }
        let mut context = build_tool_context(
            PathBuf::from(&member.path),
            &member.name,
            self.auth.clone(),
            &member.runtime,
            settings,
            self.usage.clone(),
        )?;
        if matches!(self.members, Members::Node { .. }) {
            // 节点不自动带出整机 Skill / 用户说明；项目根说明走受限文件读取。
            context.agent_context = None;
            context.ai_instructions = member.runtime.ai_instructions.clone();
            context.skills.clear();
        }
        let context = Arc::new(context);
        contexts.insert(
            member.id.clone(),
            CachedContext {
                fingerprint,
                context: context.clone(),
            },
        );
        // 这里**不收命令**。以前是收的，理由是"旧上下文里起的命令不会再有人来
        // 读，不收就是孤儿进程"——会话表跟着上下文走，上下文一换那些 session_id
        // 就查不到了。现在表归目录 + 主体所有，换上下文不影响，同一个客户端接着
        // 拿旧 session_id 读得到。
        //
        // 所以那个理由没了，而收命令的代价一直都在：指纹里有 AI 说明、可执行
        // 路径这些字段，改一行全局说明就会重建一次上下文，正在跑的 `npm run dev`
        // 被顺手杀掉。要停某个入口的命令有专门的办法，见 [`Hub::shutdown`]。
        Ok(context)
    }

    pub(super) fn workspace_context(
        &self,
        member: &WorkspaceProfile,
        context: &SharedToolContext,
        auth: &AuthContext,
    ) -> Value {
        let member_tools = exposed_tool_names(&context.tool_profile);
        let read_only = auth.read_only();
        let tools: Vec<&str> = exposed_tool_names(&self.tool_profile)
            .into_iter()
            .filter(|name| {
                !HIDDEN_TOOLS.contains(name)
                    && member_tools.contains(name)
                    && (!read_only || read_only_allows(name))
            })
            .collect();
        // 目录怎么给（compact 有字符预算）和单工作区 initialize 走同一个函数，
        // 两边口径不会漂。
        let skills =
            render_skill_catalog_for_profile(&context.current_skills(), &context.tool_profile).text;
        let mut out = json!({
            "name": member.name,
            "path": member.path,
            "tool_profile": context.tool_profile,
            "command_policy": context.policy.command_policy,
            "tools": tools,
            "planning_mode": PlanningService::new(context.workspace.root())
                .state()
                .ok()
                .map(|state| state.mode),
            "instructions": if matches!(self.members, Members::Node { .. }) {
                native::project_instructions(context)
            } else { context.current_ai_instructions() },
            "skills": skills,
            "history_context": crate::tools::history::context_snapshot(context).ok().flatten(),
            "scope": "These instructions and skills apply to this workspace only."
        });
        if context.policy.allows_all_commands() {
            out["risk"] = json!(crate::tools::policy::ALLOW_ALL_NOTICE);
        }
        self.restrict_node_surface(&mut out, member, auth);
        tool_ok(out)
    }
}

/// 决定成员上下文长什么样的全部输入。
///
/// 和 [`build_tool_context`] 读的字段一一对应：那边多读一个字段而这里没加，
/// 改了那个配置 hub 就会一直用旧的。不直接拿整份设置比，是因为里面有密钥、
/// hub 成员列表这些常变但无关的东西，每次变都重建会把正在跑的命令一起杀掉。
pub(crate) fn context_fingerprint(member: &WorkspaceProfile, settings: &AppSettings) -> String {
    serde_json::to_string(&(
        &member.path,
        &member.name,
        &member.runtime,
        &settings.global_executable_paths,
        &settings.global_ai_instructions,
        &settings.global_instruction_sources,
        &settings.global_skill_sources,
        &settings.global_custom_instruction_paths,
        &settings.global_custom_skill_paths,
        &settings.global_hidden_skills,
    ))
    .unwrap_or_default()
}

pub(super) fn tool_not_in_workspace(tool: &str, member: &WorkspaceProfile, profile: &str) -> Value {
    tool_err(WorkspaceError::ToolDetails {
        code: "TOOL_NOT_ALLOWED_IN_WORKSPACE",
        message: format!(
            "{tool} is not available in workspace {} (its tool profile is {profile}). The hub never widens a workspace's own tool set.",
            member.name
        ),
        category: "permission",
        retryable: false,
        details: json!({ "workspace": local_ref(member), "tool_profile": profile }),
    })
}

/// 在结果里注明是哪个工作区答的。
///
/// 单独用 `hub_workspace` 这个键：`server_info`、`check_exec_environment` 的结果里
/// 已经有一个表示根目录路径的 `workspace`，覆盖掉就丢了信息。
pub(super) fn tag_workspace(mut structured: Value, member: &WorkspaceProfile) -> Value {
    if let Some(object) = structured.as_object_mut() {
        object.insert("hub_workspace".into(), local_ref(member));
    }
    structured
}
