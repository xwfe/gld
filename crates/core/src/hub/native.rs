//! 节点模式只复用项目分发，不启动第二个 Hub 监听器。

use super::*;

pub(super) use crate::nodes::config::runs_commands;

#[cfg(test)]
#[path = "native_file_tests.rs"]
mod file_tests;

#[cfg(all(test, unix))]
#[path = "native_command_tests.rs"]
mod command_tests;

pub(super) fn profile_project_access(profile: &str) -> gld_protocol::node::ProjectAccess {
    use gld_protocol::node::{ProjectAccess, APPLY_PATCH, PATCH_CHECK};
    let tools = exposed_tool_names(profile);
    let files = if !tools.contains(&APPLY_PATCH) {
        ProjectAccess::ReadOnly
    } else if tools.contains(&PATCH_CHECK) {
        ProjectAccess::FileWrite
    } else {
        ProjectAccess::ApplyOnly
    };
    files.with_tests(
        ["exec_command", "read_output", "kill_session"]
            .iter()
            .all(|name| tools.contains(name)),
    )
}

impl Hub {
    pub fn for_node(hub_id: &str, access: NodeAccess) -> Result<Self, String> {
        access.validate()?;
        let shared_count = access.shared.len();
        let hub = Self::with_members(
            &HubConfig {
                // 从完整定义取 schema，再用节点上限筛选，保留原只读工具而不开放命令。
                tool_profile: "advanced".into(),
                ..HubConfig::default()
            },
            Members::Node {
                access,
                issuer_scope: crate::nodes::identity::issuer_scope(hub_id)?,
            },
            Connections::new(),
        );
        let (members, _) = hub.snapshot()?;
        if members.len() != shared_count
            || members.iter().any(|member| match member {
                Member::Local(profile) => !profile.runtime.confine_reads,
                _ => true,
            })
        {
            return Err("节点共享项目必须是已登记的本机项目，且全部开启 confine-reads。".into());
        }
        Ok(hub)
    }

    pub(crate) fn node_project_catalog(
        &self,
        project_tests: bool,
    ) -> Result<gld_protocol::node::Catalog, String> {
        use gld_protocol::node::ProjectAccess;
        if !matches!(self.members, Members::Node { .. }) {
            return Err("Not a native node".into());
        }
        let (members, _) = self.snapshot()?;
        let projects = members
            .into_iter()
            .filter_map(|m| match m {
                Member::Local(p)
                    if p.runtime.confine_reads
                        && exposed_tool_names(&p.runtime.tool_profile).contains(&"read_file") =>
                {
                    let access = if self.node_project_read_only(&p) {
                        gld_protocol::node::ProjectAccess::ReadOnly
                    } else {
                        profile_project_access(&p.runtime.tool_profile).intersection(
                            ProjectAccess::FileWrite
                                .with_tests(project_tests && self.node_project_runs_commands(&p)),
                        )
                    };
                    let name = if gld_protocol::node::valid_project_name(&p.name) {
                        p.name
                    } else {
                        p.id.clone()
                    };
                    Some(gld_protocol::node::Project {
                        access,
                        id: p.id,
                        name,
                    })
                }
                _ => None,
            })
            .collect();
        Ok(gld_protocol::node::Catalog {
            version: gld_protocol::node::VERSION,
            projects,
        })
    }

    /// 只给节点接收层的测试用：跳过本机项目登记检查，不读数据目录。
    #[cfg(test)]
    pub(crate) fn for_node_tests(hub_id: &str, shared_ids: Vec<String>) -> Self {
        Self::with_members(
            &HubConfig {
                tool_profile: "advanced".into(),
                ..HubConfig::default()
            },
            Members::Node {
                issuer_scope: crate::nodes::identity::issuer_scope(hub_id).unwrap(),
                access: NodeAccess {
                    shared: shared_ids,
                    ..NodeAccess::default()
                },
            },
            Connections::new(),
        )
    }

    /// 节点复用真实的只读工具表，再单独允许文件补丁和跑命令；策略分类表还含会执行命令的检查。
    /// 这里只按工具名判断整台节点开不开，具体项目在 `call_local` 里再判一次。
    pub(super) fn node_tool_allowed(&self, name: &str) -> bool {
        let Members::Node { access, .. } = &self.members else {
            return true;
        };
        matches!(name, LIST_WORKSPACES | WORKSPACE_CONTEXT)
            || read_only_allows(name)
            || (!access.writable.is_empty() && matches!(name, "apply_patch" | "patch_check"))
            || (!access.runnable.is_empty() && runs_commands(name))
    }

    pub(super) fn node_project_read_only(&self, member: &WorkspaceProfile) -> bool {
        let Members::Node { access, .. } = &self.members else {
            return true;
        };
        !access.writable.contains(&member.id)
            || !member.runtime.confine_reads
            || !exposed_tool_names(&member.runtime.tool_profile).contains(&"apply_patch")
    }

    /// 不是节点时恒为真：本机服务的命令权限走项目工具档和 grant，不走这里。
    pub(super) fn node_project_runs_commands(&self, member: &WorkspaceProfile) -> bool {
        let Members::Node { access, .. } = &self.members else {
            return true;
        };
        access.runnable.contains(&member.id)
            && !self.node_project_read_only(member)
            && exposed_tool_names(&member.runtime.tool_profile).contains(&"exec_command")
    }

    fn node_profile(&self, member: &WorkspaceProfile) -> &'static str {
        if self.node_project_read_only(member) {
            "read-only"
        } else if self.node_project_runs_commands(member) {
            "commands"
        } else {
            "file-write"
        }
    }

    pub(super) fn node_catalog(&self, members: &[Member], auth: &AuthContext) -> Value {
        let mut listed = list_workspaces(members, |remote| {
            self.ccnm_write_access(auth, remote).is_ok()
        });
        if matches!(self.members, Members::Node { .. }) {
            if let Some(items) = listed["workspaces"].as_array_mut() {
                for (member, item) in members.iter().zip(items) {
                    if let Member::Local(member) = member {
                        // 发现调用没有 workspace，不能拿它的只读 grant 代替目标机实际权限。
                        item["read_only"] = json!(self.node_project_read_only(member));
                        item["commands"] = json!(self.node_project_runs_commands(member));
                        item["tool_profile"] = json!(self.node_profile(member));
                    }
                }
            }
        }
        listed
    }

    /// 项目能力展示与硬发调用共用同一个上限，避免借写授权宣告命令或管理工具。
    pub(super) fn restrict_node_surface(
        &self,
        info: &mut Value,
        member: &WorkspaceProfile,
        auth: &AuthContext,
    ) {
        if !matches!(self.members, Members::Node { .. }) {
            return;
        }
        let Some(tools) = info.get_mut("tools").and_then(Value::as_array_mut) else {
            return;
        };
        let runs = self.node_project_runs_commands(member);
        let shown = |name: &str| self.exposes(name, auth) && (runs || !runs_commands(name));
        tools.retain(|name| name.as_str().is_some_and(shown));
        let read_only = !tools.iter().any(|name| name == "apply_patch");
        let count = tools.len();
        if info.get("tool_count").is_some() {
            info["tool_count"] = json!(count);
        }
        info["read_only"] = json!(read_only);
        info["commands"] = json!(runs);
        info["tool_profile"] = json!(self.node_profile(member));
        if let Some(aggregate) = info
            .get_mut("tool_api")
            .and_then(|api| api.get_mut("aggregate_tools"))
            .and_then(Value::as_array_mut)
        {
            aggregate.retain(|name| name.as_str().is_some_and(shown));
        }
    }

    pub(super) fn node_snapshot(
        &self,
        shared_ids: &[String],
    ) -> Result<(Vec<WorkspaceProfile>, Vec<CcnmMember>, AppSettings), String> {
        DataStore::read_file(|data| {
            let mut settings = AppSettings::from_data(data);
            settings.hub.members = shared_ids.to_vec();
            settings.hub.work_sessions = false;
            settings.relayed_mcp_servers.clear();
            settings.global_ai_instructions.clear();
            settings.global_custom_instruction_paths.clear();
            settings.global_custom_skill_paths.clear();
            settings.global_instruction_sources = vec!["custom".into()];
            settings.global_skill_sources = vec!["custom".into()];
            Ok((data.profiles.clone(), Vec::new(), settings))
        })
        .map_err(|error| error.to_string())
    }
}

/// 只接受目标项目的离线 Cargo 测试；显式固定根目录，避免沿用一次本地调用留下的默认 cwd。
pub(super) fn run_project_test(
    context: &SharedToolContext,
    auth: &AuthContext,
    args: &Value,
) -> Value {
    if args["argv"] != json!(["cargo", "test", "--locked", "--offline"])
        || args.get("workdir").is_some_and(|dir| dir != ".")
        || !args.as_object().is_some_and(|obj| {
            obj.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "argv"
                        | "workdir"
                        | "timeout_ms"
                        | "max_output_bytes"
                        | "yield_time_ms"
                        | "confirm"
                )
            })
        })
    {
        return tool_err(WorkspaceError::Tool {
            code: "NODE_TEST_COMMAND_REQUIRED",
            message: "Use cargo test --locked --offline as argv at the project root. Shell, stdin and service options are not supported.".into(),
            category: "permission", retryable: false,
        });
    }
    for path in ["Cargo.toml", "Cargo.lock"] {
        if !context
            .workspace
            .resolve_existing(path)
            .is_ok_and(|p| p.path.is_file())
        {
            return tool_err(WorkspaceError::Tool {
                code: "NODE_CARGO_PROJECT_REQUIRED",
                message: format!("A shared Cargo project needs {path} at its root."),
                category: "validation",
                retryable: false,
            });
        }
    }
    let mut args = args.clone();
    args["workdir"] = json!(".");
    call_tool_as(context, auth, "exec_command", &args)
}

pub(super) fn commands_not_allowed(tool: &str, member: &WorkspaceProfile) -> Value {
    tool_err(WorkspaceError::ToolDetails {
        code: "NODE_COMMANDS_NOT_ALLOWED",
        message: format!(
            "{tool} is not allowed in {}: the operator of this machine has not enabled commands for this project. Nothing ran.",
            member.name
        ),
        category: "permission",
        retryable: false,
        details: json!({ "workspace": local_ref(member) }),
    })
}

/// 不自动读取节点账号的全局说明/Skills。项目根说明沿用受限且有界的 read_file。
pub(super) fn project_instructions(context: &SharedToolContext) -> String {
    let mut parts = vec![context.ai_instructions.clone()];
    let primary = if context
        .workspace
        .resolve_read_path("AGENTS.override.md")
        .is_ok()
    {
        "AGENTS.override.md"
    } else {
        "AGENTS.md"
    };
    for path in [primary, "CLAUDE.md", "GEMINI.md"] {
        if let Ok(result) = crate::tools::file::read_file(
            &context.workspace,
            &json!({"path":path,"max_bytes":16384}),
        ) {
            if let Some(content) = result["content"].as_str() {
                parts.push(format!("## {path}\n{content}"));
                if result["truncated"] == true {
                    parts.push(format!(
                        "{path} was truncated; use read_file to continue before editing."
                    ));
                }
            }
        }
    }
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
const TEST_HUB: &str = "11111111111111111111111111111111";

/// 本地权限交集测试直接注入验证后的上下文；不经过或模拟尚未实现的节点转发协议。
#[cfg(test)]
fn verified_project_caller(who: &str, projects: Vec<String>, write: bool) -> AuthContext {
    verified_project_caller_from(TEST_HUB, who, projects, write)
}

#[cfg(test)]
fn verified_project_caller_from(
    hub_id: &str,
    who: &str,
    projects: Vec<String>,
    write: bool,
) -> AuthContext {
    use gld_policy::{
        CredentialKind, Grant, GrantPermissions, GrantStatus, McpSubject, ProjectScope,
    };
    AuthContext::verified_mcp(
        crate::nodes::identity::issuer_scope(hub_id).unwrap(),
        Grant {
            id: "node-policy-test".into(),
            name: "Node policy test".into(),
            scope: ProjectScope::Selected(projects),
            permissions: GrantPermissions {
                write,
                ..Default::default()
            },
            status: GrantStatus::Active,
        },
        CredentialKind::OAuth,
        McpSubject::OAuth {
            client_id: who.into(),
        },
    )
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native() -> Member {
        Member::Native(NativeMember {
            id: "n_example".into(),
            name: "machine/api".into(),
            machine_id: "machine".into(),
            remote_workspace_id: "project".into(),
            online: false,
            revoked: false,
            tool_profile: "read-only".into(),
        })
    }

    #[test]
    fn a_node_scoped_identity_cannot_forward_to_another_native_node() {
        let local = AuthContext::local_operator();
        assert_eq!(visible_for(vec![native()], &local, "advanced").len(), 1);
        let client = verified_project_caller("client", vec!["n_example".into()], true);
        assert!(visible_for(vec![native()], &client, "advanced").is_empty());
    }

    #[test]
    fn file_catalog_preserves_profile_and_grant_ceilings() {
        let grant = crate::auth::AuthContext::verified_mcp(
            HUB_SCOPE,
            crate::auth::Grant {
                id: "g".into(),
                name: "g".into(),
                permissions: crate::auth::GrantPermissions {
                    write: true,
                    ..Default::default()
                },
                status: crate::auth::GrantStatus::Active,
                scope: crate::auth::ProjectScope::AllProjects,
            },
            crate::auth::CredentialKind::Token,
            crate::auth::McpSubject::Token,
        )
        .unwrap();
        for (target, hub, expected) in [
            ("file-write", "read-only", "read-only"),
            ("file-write", "core", "apply-only"),
            ("apply-only", "advanced", "apply-only"),
            ("read-only", "advanced", "read-only"),
            ("file-write", "compact", "file-write"),
        ] {
            let Member::Native(mut n) = native() else {
                unreachable!()
            };
            n.tool_profile = target.into();
            let visible = visible_for(vec![Member::Native(n)], &grant, hub);
            let Member::Native(n) = &visible[0] else {
                unreachable!()
            };
            assert_eq!(n.tool_profile, expected);
            let tools = n.listed()["tools"].as_array().unwrap().clone();
            assert_eq!(
                tools.contains(&json!("patch_check")),
                expected == "file-write"
            );
            assert_eq!(
                tools.contains(&json!("apply_patch")),
                expected != "read-only"
            );
            assert!(!tools.contains(&json!("exec_command")));
        }
    }

    #[test]
    fn node_context_reads_only_bounded_project_instructions() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("AGENTS.md"), "old instruction").unwrap();
        std::fs::write(
            root.path().join("AGENTS.override.md"),
            "selected project instruction",
        )
        .unwrap();
        std::fs::write(root.path().join("CLAUDE.md"), "x".repeat(20000)).unwrap();
        let context = Arc::new(
            crate::tools::ToolContext::for_test(
                root.path().to_path_buf(),
                state.path().to_path_buf(),
            )
            .unwrap(),
        );
        let instructions = project_instructions(&context);
        assert!(instructions.contains("selected project instruction"));
        assert!(!instructions.contains("old instruction"));
        assert!(instructions.contains("was truncated"));
        assert!(instructions.len() < 18000);
    }

    #[cfg(unix)]
    #[test]
    fn node_context_never_follows_instructions_outside_the_project() {
        let root = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(state.path().join("private"), "outside-secret-marker").unwrap();
        std::os::unix::fs::symlink(state.path().join("private"), root.path().join("AGENTS.md"))
            .unwrap();
        let context = Arc::new(
            crate::tools::ToolContext::for_test(
                root.path().to_path_buf(),
                state.path().to_path_buf(),
            )
            .unwrap(),
        );
        assert!(!project_instructions(&context).contains("outside-secret-marker"));
    }
}
