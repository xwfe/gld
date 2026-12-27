//! 统一授权（API token / OAuth / URL / OpenAI 隧道绑定）的创建、轮换与元数据管理；秘密只在成功签发时交付。

use gld_core::app::{
    CreateGrantSpec, GrantDto, GrantRemoved, GrantViaDto, TunnelBindingDto, TunnelUnboundDto,
};
use gld_core::auth::{CredentialKind, GrantStatus, ProjectScope};
use gld_daemon::Request;
use serde::{Deserialize, Serialize};

use super::Ctx;
use crate::cli::{GrantCmd, GrantViaArg};
use crate::error::CliResult;

pub async fn run(ctx: &mut Ctx, command: GrantCmd) -> CliResult {
    match command {
        GrantCmd::Add {
            name,
            projects,
            all,
            via,
            write,
            service_access,
            ttl,
            origin,
        } => {
            let issued = ctx
                .backend
                .call_typed(Request::CreateGrant {
                    spec: CreateGrantSpec {
                        name,
                        projects,
                        all,
                        via: match via {
                            GrantViaArg::Token => GrantViaDto::Token,
                            GrantViaArg::OAuth => GrantViaDto::OAuth,
                            GrantViaArg::Url => GrantViaDto::Url,
                        },
                        write,
                        service_access,
                        ttl,
                        allowed_origins: origin,
                    },
                })
                .await?;
            present_issued(ctx, issued, false)
        }
        GrantCmd::Rotate { selector, ttl } => {
            let issued = ctx
                .backend
                .call_typed(Request::RotateGrant { selector, ttl })
                .await?;
            present_issued(ctx, issued, true)
        }
        GrantCmd::BindTunnel { selector, tunnel } => bind_tunnel(ctx, selector, tunnel).await,
        GrantCmd::UnbindTunnel { tunnel } => unbind_tunnel(ctx, tunnel).await,
        GrantCmd::List => list(ctx).await,
        GrantCmd::Remove { name } => remove(ctx, name).await,
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct IssuedCredential {
    grant: GrantDto,
    secret: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    local_endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public_endpoint: Option<String>,
}

fn present_issued(ctx: &Ctx, issued: IssuedCredential, rotated: bool) -> CliResult {
    if ctx.out.json_or(&issued) {
        return Ok(());
    }
    let verb = if rotated { "轮换" } else { "创建" };
    let kind_label = kind_text(issued.grant.credential.kind);
    ctx.out.line(format!(
        "已{verb} {kind_label} 授权「{}」。",
        issued.grant.name
    ));
    ctx.out.line(format!(
        "项目：{}；权限：{}",
        projects_text(&issued.grant),
        access_text(&issued.grant)
    ));
    match issued.grant.credential.kind {
        CredentialKind::Token => {
            print_mcp_endpoints(ctx, &issued);
            if rotated {
                ctx.out.line("旧 token 已失效，grant 和会话身份保持不变。");
            }
            ctx.out
                .line("API token 只在本次成功操作中显示，请存入客户端私有配置：");
            ctx.out.line(issued.secret);
        }
        CredentialKind::OAuth => {
            print_mcp_endpoints(ctx, &issued);
            if rotated {
                ctx.out.line(
                    "旧确认口令及旧修订号签发的 access/refresh 均已失效；客户端重新授权后会话身份保持不变。",
                );
            }
            ctx.out
                .line("OAuth 授权确认口令只在本次成功操作中显示，请在客户端打开的授权页输入：");
            ctx.out.line(issued.secret);
        }
        CredentialKind::Url => {
            if rotated {
                ctx.out
                    .line("旧连接地址已失效，grant、Origin 白名单和会话身份保持不变。");
            }
            let prefix = issued
                .public_endpoint
                .as_deref()
                .filter(|url| !url.is_empty())
                .unwrap_or(&issued.local_endpoint);
            ctx.out.line(
                "连接地址只在本次成功操作中显示（SuperAssistant 选 Streamable HTTP，整串填入 Server URI）：",
            );
            if prefix.is_empty() {
                ctx.out.line(format!("/mcp/connect/{}", issued.secret));
            } else {
                ctx.out.line(format!(
                    "{}/{}",
                    prefix.trim_end_matches('/'),
                    issued.secret
                ));
            }
        }
    }
    Ok(())
}

fn print_mcp_endpoints(ctx: &Ctx, issued: &IssuedCredential) {
    match (
        !issued.local_endpoint.is_empty(),
        issued
            .public_endpoint
            .as_deref()
            .filter(|url| !url.is_empty()),
    ) {
        (true, Some(public_url)) => ctx.out.line(format!(
            "服务地址：{}（本机：{}）",
            public_url, issued.local_endpoint
        )),
        (true, None) => ctx.out.line(format!("服务地址：{}", issued.local_endpoint)),
        (false, Some(public_url)) => ctx.out.line(format!("服务地址：{public_url}")),
        (false, None) => {}
    }
}

async fn bind_tunnel(ctx: &mut Ctx, selector: String, tunnel: Option<String>) -> CliResult {
    let bound: TunnelBindingDto = ctx
        .backend
        .call_typed(Request::BindTunnel { selector, tunnel })
        .await?;
    if ctx.out.json_or(&bound) {
        return Ok(());
    }
    ctx.out.line(format!(
        "已将隧道「{}」绑定到 grant「{}」（ID：{}，凭据修订：{}）。",
        bound.tunnel, bound.grant_name, bound.grant_id, bound.credential_revision
    ));
    ctx.out
        .line("该 grant 轮换凭据后需再次运行 gld grant bind-tunnel 更新修订号。");
    Ok(())
}

async fn unbind_tunnel(ctx: &mut Ctx, tunnel: Option<String>) -> CliResult {
    let unbound: TunnelUnboundDto = ctx
        .backend
        .call_typed(Request::UnbindTunnel { tunnel })
        .await?;
    if ctx.out.json_or(&unbound) {
        return Ok(());
    }
    if unbound.removed {
        ctx.out
            .line(format!("已解除隧道「{}」的 grant 绑定。", unbound.tunnel));
    } else {
        ctx.out
            .line(format!("隧道「{}」当前没有绑定记录。", unbound.tunnel));
    }
    Ok(())
}

async fn list(ctx: &mut Ctx) -> CliResult {
    let grants: Vec<GrantDto> = ctx.backend.call_typed(Request::ListGrants).await?;
    if ctx.out.json_or(&grants) {
        return Ok(());
    }
    if grants.is_empty() {
        ctx.out
            .line("新授权存储中没有 grant；网络 MCP 不会因此获得任何权限。");
        return Ok(());
    }
    let rows: Vec<Vec<String>> = grants
        .iter()
        .map(|grant| {
            vec![
                grant.id.clone(),
                grant.name.clone(),
                kind_text(grant.credential.kind).to_string(),
                projects_text(grant),
                access_text(grant),
                match grant.status {
                    GrantStatus::Active => "有效",
                    GrantStatus::Revoked => "已撤销",
                }
                .to_string(),
                grant.credential.revision.to_string(),
                grant
                    .credential
                    .expires_at_unix_secs
                    .map(expiry_text)
                    .unwrap_or_else(|| "不限期".into()),
            ]
        })
        .collect();
    ctx.out.table(
        &["ID", "名称", "类型", "项目", "权限", "状态", "修订", "到期"],
        &rows,
    );
    Ok(())
}

fn kind_text(kind: CredentialKind) -> &'static str {
    match kind {
        CredentialKind::OAuth => "OAuth",
        CredentialKind::Token => "API token",
        CredentialKind::Url => "URL",
    }
}

async fn remove(ctx: &mut Ctx, name: String) -> CliResult {
    let removed: GrantRemoved = ctx
        .backend
        .call_typed(Request::RemoveGrant { selector: name })
        .await?;
    if ctx.out.json_or(&removed) {
        return Ok(());
    }
    ctx.out.line(format!(
        "已撤销「{}」；旧凭据不能再次授权。",
        removed.grant.name
    ));
    if removed.stopped_commands > 0 {
        ctx.out.line(format!(
            "停掉了它起的 {} 条命令。",
            removed.stopped_commands
        ));
    }
    if removed.stopped_agent_tasks > 0 {
        ctx.out.line(format!(
            "停掉了它委派的 {} 个 Agent 任务。",
            removed.stopped_agent_tasks
        ));
    }
    Ok(())
}

fn projects_text(grant: &GrantDto) -> String {
    match &grant.scope {
        ProjectScope::AllProjects => "当前及以后登记的全部项目".into(),
        ProjectScope::Selected(ids) => ids.join("、"),
    }
}

fn access_text(grant: &GrantDto) -> String {
    let mut permissions = vec![if grant.permissions.write {
        "可写"
    } else {
        "只读"
    }];
    let service = &grant.permissions.service;
    if service.user_prompts {
        permissions.push("用户 Prompt");
    }
    if service.machine_mcp {
        permissions.push("本机 MCP");
    }
    if service.managed_workspaces {
        permissions.push("托管空间");
    }
    permissions.join(" / ")
}

fn expiry_text(expires_at: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let remaining = expires_at.saturating_sub(now);
    if remaining == 0 {
        "已过期".into()
    } else {
        format!(
            "{}小时{}分{}秒后",
            remaining / 3600,
            remaining % 3600 / 60,
            remaining % 60
        )
    }
}
