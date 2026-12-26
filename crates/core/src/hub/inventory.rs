//! Hub 成员快照、可见性过滤、选择器解析与 `list_workspaces` 目录。

use super::*;

impl Hub {
    /// 当前成员（按加入顺序，跳过已经不存在的 id）和这一刻的全局设置。
    ///
    /// 一个 id 先在本地工作区里找，找不到再去远端成员里找。两边的 id 撞上
    /// 是配置错误，不是这里该兜的事——本地 id 是 32 位十六进制，远端 id 由
    /// 操作员起，撞上得手动改。
    pub(super) fn snapshot(&self) -> Result<(Vec<Member>, AppSettings), String> {
        let (profiles, remotes, settings) = match &self.members {
            Members::DataFile => DataStore::read_file(|data| {
                Ok((
                    data.profiles.clone(),
                    data.ccnm_members.clone(),
                    AppSettings::from_data(data),
                ))
            })
            .map_err(|error| error.to_string())?,
            Members::Node { access, .. } => self.node_snapshot(&access.shared)?,
            #[cfg(test)]
            Members::Fixed(fixed) => {
                let fixed = fixed.lock().expect("fixed members").clone();
                (fixed.profiles, fixed.remotes, fixed.settings)
            }
        };
        let mut members: Vec<Member> = settings
            .hub
            .members
            .iter()
            .filter_map(|id| {
                profiles
                    .iter()
                    .find(|profile| &profile.id == id)
                    .cloned()
                    .map(Member::Local)
                    .or_else(|| {
                        remotes
                            .iter()
                            .find(|remote| &remote.id == id)
                            .cloned()
                            .map(Member::Remote)
                    })
            })
            .collect();
        if !matches!(self.members, Members::Node { .. }) {
            members.extend(self.node_members()?.into_iter().map(Member::Native));
        }
        Ok((members, settings))
    }

    /// 被移出 hub 或已经 destroy 的成员：丢掉上下文，收掉它的命令和远端连接。
    ///
    /// 远端那半是 RFC-0002 5.1「成员删除/权限收紧/配置变化须使对应旧会话
    /// 失效」——操作员把成员摘出去了，正在开着的 bridge 不能还留着。
    pub(super) fn forget_departed(
        &self,
        members: &[Member],
        before: u64,
    ) -> Result<(), WorkspaceError> {
        let departed: Vec<CachedContext> = {
            let mut contexts = self
                .contexts
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // 在 context 锁内读取完整登记：并发 start 不能在过期快照之后插入一个
            // context，紧接着就被别的请求误判为离开。此处绝不按调用方过滤。
            let managed = self.work_store()?.live()?;
            let gone: Vec<String> = contexts
                .keys()
                .filter(|id| {
                    !members.iter().any(|member| member.id() == id.as_str())
                        && !managed.iter().any(|record| &record.id == *id)
                })
                .cloned()
                .collect();
            gone.iter().filter_map(|id| contexts.remove(id)).collect()
        };
        // 只收经 hub 起的：操作员收回的是"经这个入口访问它"的权限，那个工作区
        // 自己的监听器和命令行起的命令不在这次收回的范围里。节点入口按配对 Hub 区分：
        // 项目移除后调用方连 kill_session 都调不到它了，这里不收就没人收。
        let scope = self.session_scope();
        for cached in departed {
            cached.context.runtime.terminate_sessions_in_scope(scope);
        }
        self.connections.reconcile_members(before, |held| {
            members
                .iter()
                .any(|member| matches!(member, Member::Remote(remote) if remote == held))
        });
        Ok(())
    }
}

/// 现在还算数的工作区归属键。不在里面的说明项目已经删了、work_session 已经收尾，
/// 不用再占着旧代。读不出来时报错，宁可多留也不能误判。
pub fn known_owner_keys() -> Result<std::collections::HashSet<String>, String> {
    let (mut keys, _) = DataStore::read_file(|data| {
        let mut keys = std::collections::HashSet::new();
        for profile in &data.profiles {
            keys.insert(crate::generation::root_key(std::path::Path::new(
                &profile.path,
            )));
        }
        for remote in &data.ccnm_members {
            keys.insert(remote.id.clone());
        }
        Ok((keys, ()))
    })
    .map_err(|error| error.to_string())?;
    keys.insert(MACHINE_MCP_ROUTE.to_string());
    let home = crate::home::data_home().map_err(|error| error.to_string())?;
    let live = crate::managed_workspaces::Store::new(home)
        .live()
        .map_err(|error| error.message())?;
    keys.extend(live.into_iter().map(|record| record.id));
    Ok(keys)
}

/// 这个成员的工作区状态归谁管。节点上的状态在节点那台机器上，这边哪一代转发都一样。
pub(super) fn member_route(member: &Member) -> ExecutionRoute {
    match member {
        Member::Local(profile) => ExecutionRoute::Owned(crate::generation::root_key(
            std::path::Path::new(&profile.path),
        )),
        Member::Remote(remote) => ExecutionRoute::Owned(remote.id.clone()),
        Member::Native(_) => ExecutionRoute::Unbound,
    }
}

/// 没执行，重试一次就对了：重试时两边读到的是同一份配置。
pub(super) fn route_changed(selector: &str) -> Value {
    tool_err(WorkspaceError::Tool {
        code: "WORKSPACE_ROUTE_CHANGED",
        message: format!(
            "The workspace list changed while routing this call to {selector}. Nothing ran; call again."
        ),
        category: "runtime",
        retryable: true,
    })
}

/// 这把凭据看得到的成员（RFC-0007）。范围外的当成不存在：不列、不进任何报错的候选，
/// 按名字或 id 去调报的也是 `WORKSPACE_NOT_IN_HUB`。
pub(super) fn visible_for(
    members: Vec<Member>,
    auth: &AuthContext,
    hub_profile: &str,
) -> Vec<Member> {
    let mut native_ceiling = None;
    members
        .into_iter()
        .filter(|member| {
            auth.allows_project(member.id())
                && (!matches!(member, Member::Native(_))
                    || auth.is_local_operator()
                    || (auth.scope() == HUB_SCOPE && auth.grant().is_some()))
        })
        .map(|mut member| {
            if let Member::Native(node) = &mut member {
                node.limit_access(*native_ceiling.get_or_insert_with(|| {
                    if auth.grant().is_some() && auth.may_write_project() {
                        native::profile_project_access(hub_profile)
                    } else {
                        gld_protocol::node::ProjectAccess::ReadOnly
                    }
                }));
            }
            member
        })
        .collect()
}

/// 按 id、名称、不分大小写的名称、id 前缀（≥4 位）的顺序找成员。
///
/// 不复用命令行的 `-w` 解析：那边还认路径、报错教人跑 `gld workspace list`，
/// 而这里的读者是模型，候选列表只能来自 hub 成员——漏出其他工作区的名字就是泄露。
pub(super) fn resolve_member<'a>(
    members: &'a [Member],
    selector: &str,
) -> Result<&'a Member, Value> {
    // 已发出的原生句柄只能按 ID 解析。摘掉节点或过滤授权后，不能落到碰巧同名的本机目录。
    if selector
        .strip_prefix("n_")
        .is_some_and(crate::nodes::config::valid_id)
    {
        return members
            .iter()
            .find(|m| matches!(m, Member::Native(_)) && m.id() == selector)
            .ok_or_else(|| workspace_not_in_hub(selector, members));
    }
    if let Some(found) = members.iter().find(|member| member.id() == selector) {
        return Ok(found);
    }
    let rules: [&dyn Fn(&Member) -> bool; 3] = [
        &|member| member.name() == selector,
        &|member| member.name().eq_ignore_ascii_case(selector),
        &|member| selector.len() >= 4 && member.id().starts_with(selector),
    ];
    for rule in rules {
        let matched: Vec<&Member> = members.iter().filter(|member| rule(member)).collect();
        match matched.as_slice() {
            [] => continue,
            [only] => return Ok(only),
            several => {
                return Err(tool_err(WorkspaceError::ToolDetails {
                    code: "WORKSPACE_AMBIGUOUS",
                    message: format!(
                        "\"{selector}\" matches several workspaces in this hub; pass the full id instead: {}",
                        describe(several.iter().copied())
                    ),
                    category: "validation",
                    retryable: false,
                    details: json!({ "candidates": several.iter().map(|member| member_ref(member)).collect::<Vec<_>>() }),
                }))
            }
        }
    }
    Err(workspace_not_in_hub(selector, members))
}

pub(super) fn workspace_not_in_hub(selector: &str, members: &[Member]) -> Value {
    tool_err(WorkspaceError::ToolDetails {
        code: "WORKSPACE_NOT_IN_HUB",
        message: format!(
            "No workspace \"{selector}\" in this hub. Available: {}",
            describe(members.iter())
        ),
        category: "validation",
        retryable: false,
        details: json!({ "available": members.iter().map(member_ref).collect::<Vec<_>>() }),
    })
}

pub(super) fn workspace_required(tool: &str, members: &[Member]) -> Value {
    tool_err(WorkspaceError::ToolDetails {
        code: "WORKSPACE_REQUIRED",
        message: format!(
            "{tool} needs a `workspace` argument: this hub serves several workspaces and keeps no current one. Available: {}",
            describe(members.iter())
        ),
        category: "validation",
        retryable: false,
        details: json!({ "available": members.iter().map(member_ref).collect::<Vec<_>>() }),
    })
}

pub(super) fn list_workspaces(members: &[Member], can_code: impl Fn(&CcnmMember) -> bool) -> Value {
    let has_remote = members
        .iter()
        .any(|member| matches!(member, Member::Remote(_)));
    let usage = if has_remote {
        "Pass one of these ids or names as `workspace` on every other tool call. A workspace with kind=node uses the normal workspace tools and its exact id, including when its machine is offline. A workspace with kind=remote uses only the remote_* tools it lists."
    } else {
        "Pass one of these ids or names as `workspace` on every other tool call. A workspace with kind=node uses the normal workspace tools and its exact id, including when its machine is offline."
    };
    tool_ok(json!({
        "workspaces": members
            .iter()
            .map(|member| match member {
                Member::Native(native) => native.listed(),
                Member::Local(local) => {
                    let mut entry = json!({
                        "id": local.id,
                        "name": local.name,
                        "kind": "local",
                        "path": local.path,
                        "tool_profile": normalize_tool_profile(&local.runtime.tool_profile),
                    });
                    if !std::path::Path::new(&local.path).is_dir() {
                        entry["available"] = json!(false);
                    }
                    if local.runtime.command_policy == "all" {
                        entry["command_policy"] = json!("all");
                        entry["risk"] = json!(crate::tools::policy::ALLOW_ALL_NOTICE);
                    }
                    entry
                }
                // 远端不报 path：那是对面机器上的目录，gld 这边根本不知道，
                // 报一个假的比不报更糟。也不报 node —— 模型路由只需要 id。
                Member::Remote(remote) => {
                    let coding = can_code(remote);
                    json!({
                        "id": remote.id,
                        "name": remote.name,
                        "kind": "remote",
                        "mode": if coding { "coding" } else { "read" },
                        "tools": remote_tool_names(coding),
                    })
                }
            })
            .collect::<Vec<_>>(),
        "count": members.len(),
        "usage": usage
    }))
}

pub(super) fn member_ref(member: &Member) -> Value {
    json!({ "id": member.id(), "name": member.name() })
}

pub(super) fn local_ref(member: &WorkspaceProfile) -> Value {
    json!({ "id": member.id, "name": member.name })
}

pub(super) fn describe<'a>(members: impl Iterator<Item = &'a Member>) -> String {
    let listed = members
        .map(|member| format!("{} (id {})", member.name(), member.id()))
        .collect::<Vec<_>>();
    if listed.is_empty() {
        "none".into()
    } else {
        listed.join(", ")
    }
}
