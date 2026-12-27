//! 统一授权的应用入口；创建默认值只作用于显式新建，不解释旧授权。

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::App;
use crate::auth::{
    openai_tunnel_name, AccessRecord, CredentialKind, CredentialTtl, GrantCreation,
    GrantPermissions, GrantStatus, IssuedAccess, IssuedSecret, ProjectScope, ServiceCapabilities,
    HUB_OAUTH_GRANT_ID,
};
use crate::error::{AppError, AppResult};
use crate::hub::{self, Hub};

pub use gld_protocol::daemon::{CreateGrantSpec, GrantViaDto};

/// URL 授权省略 `--origin` 时默认允许的 Chrome 网上应用店版 MCP SuperAssistant 扩展源。
pub const DEFAULT_SUPERASSISTANT_ORIGIN: &str =
    "chrome-extension://kngiafgkdnlkgmefdafaibkibegkcaef";

/// 可信应用入口的创建参数；wire/CLI 适配不在此处猜测缺失权限。
#[derive(Debug)]
pub struct GrantCreate {
    pub name: String,
    pub projects: Vec<String>,
    pub all: bool,
    pub via: CredentialKind,
    pub write: bool,
    pub service_access: bool,
    pub ttl: Option<CredentialTtl>,
    pub allowed_origins: Vec<String>,
}

impl GrantCreate {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            projects: Vec::new(),
            all: false,
            via: CredentialKind::Token,
            write: false,
            service_access: false,
            ttl: None,
            allowed_origins: Vec::new(),
        }
    }
}

/// 只由成功创建/轮换返回；列表和存储没有恢复该秘密的接口。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantIssued {
    pub grant: GrantDto,
    pub secret: IssuedSecret,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub local_endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_endpoint: Option<String>,
}

impl GrantIssued {
    pub fn with_endpoint_bases(mut self, local_base: &str, public_base: Option<&str>) -> Self {
        let suffix = match self.grant.credential.kind {
            CredentialKind::Url => "/mcp/connect",
            CredentialKind::Token | CredentialKind::OAuth => "/mcp",
        };
        let local_trimmed = local_base.trim().trim_end_matches('/');
        if !local_trimmed.is_empty() {
            self.local_endpoint = format!("{local_trimmed}{suffix}");
        }
        self.public_endpoint = public_base
            .map(str::trim)
            .map(|base| base.trim_end_matches('/'))
            .filter(|base| !base.is_empty())
            .map(|base| format!("{base}{suffix}"));
        self
    }
}

/// 仅管理元数据，不能用于重新交付或验证秘密。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantCredentialDto {
    pub id: String,
    pub kind: CredentialKind,
    pub revision: u64,
    pub issued_at_unix_secs: u64,
    pub expires_at_unix_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantDto {
    pub id: String,
    pub name: String,
    pub scope: ProjectScope,
    pub permissions: GrantPermissions,
    pub status: GrantStatus,
    pub credential: GrantCredentialDto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantRemoved {
    pub grant: GrantDto,
    pub stopped_commands: usize,
    pub stopped_agent_tasks: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelBindingDto {
    pub id: String,
    pub tunnel: String,
    pub grant_id: String,
    pub grant_name: String,
    pub credential_revision: u64,
    pub bound_at_unix_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelUnboundDto {
    pub tunnel: String,
    pub removed: bool,
}

impl App {
    pub fn create_grant(&self, mut spec: GrantCreate, hub: Option<&Hub>) -> AppResult<GrantIssued> {
        if spec.via != CredentialKind::Url && !spec.allowed_origins.is_empty() {
            return Err(AppError::Message("--origin 只适用于 --via url。".into()));
        }
        if spec.via == CredentialKind::OAuth && spec.ttl.is_some() {
            return Err(AppError::Message(
                "--ttl 不适用于 --via oauth；OAuth 确认口令不设期限，签发令牌的期限由 OAuth 流程管理。"
                    .into(),
            ));
        }
        if spec.via == CredentialKind::Url && spec.service_access {
            return Err(AppError::Message(
                "--service-access 不适用于 --via url。".into(),
            ));
        }
        if !spec.projects.is_empty() && spec.service_access {
            return Err(AppError::Message(
                "--service-access 只适用于开放全部项目的 token 或 OAuth grant。".into(),
            ));
        }
        if spec.via == CredentialKind::Url && spec.allowed_origins.is_empty() {
            spec.allowed_origins = vec![DEFAULT_SUPERASSISTANT_ORIGIN.to_string()];
        }
        let scope = match hub {
            Some(hub) => hub.grant_scope(&spec.projects, spec.all)?,
            // 动态 All 不解析目录，首次创建无需为了发 token 启动监听器。
            None if spec.projects.is_empty() => ProjectScope::AllProjects,
            None => return Err(AppError::Message(
                "HUB_NOT_RUNNING: 创建指定项目授权前请先运行 gld start，以当前 Hub 目录解析项目。"
                    .into(),
            )),
        };
        let permissions = GrantPermissions {
            write: spec.write,
            service: ServiceCapabilities {
                user_prompts: spec.service_access,
                machine_mcp: spec.service_access,
                managed_workspaces: spec.service_access,
            },
        };
        // 首次创建不经过重建提示：这是从旧授权切换后建立新授权的入口。
        let issued = self.access_store()?.create_grant(
            GrantCreation {
                name: spec.name,
                scope,
                permissions,
                kind: spec.via,
                ttl: spec.ttl,
                allowed_origins: spec.allowed_origins,
            },
            now_unix_secs()?,
        )?;
        Ok(self.attach_configured_endpoints(issued.into()))
    }

    pub fn rotate_grant(
        &self,
        selector: &str,
        ttl: Option<CredentialTtl>,
    ) -> AppResult<GrantIssued> {
        let selector = selector.trim();
        let store = self.access_store()?;
        self.require_current_authorization(&store)?;
        {
            let current = store.snapshot()?;
            let record = current
                .by_grant_id(selector)
                .or_else(|| current.by_name(selector))
                .ok_or_else(|| {
                    AppError::Message("找不到指定 grant，请先运行 gld grant ls。".into())
                })?;
            if record.grant.id == HUB_OAUTH_GRANT_ID {
                return Err(AppError::Message(
                    "服务级 OAuth 口令请用 gld secret regen oauth_password（或 gld secret set oauth_password）更新，保持服务凭据与授权存储一致。"
                        .into(),
                ));
            }
            if record.credential.kind == CredentialKind::OAuth && ttl.is_some() {
                return Err(AppError::Message(
                    "--ttl 不适用于 OAuth grant；OAuth 确认口令不设期限。".into(),
                ));
            }
        }
        let issued: GrantIssued = store.rotate_grant(selector, ttl, now_unix_secs()?)?.into();
        Ok(self.attach_configured_endpoints(issued))
    }

    pub fn list_grants(&self) -> AppResult<Vec<GrantDto>> {
        let current = self.access_reader()?.snapshot()?;
        Ok(current.records().iter().map(grant_dto).collect())
    }

    pub fn bind_tunnel(&self, selector: &str, tunnel: Option<&str>) -> AppResult<TunnelBindingDto> {
        let tunnel_name = self.resolve_openai_tunnel_name(tunnel)?;
        let store = self.access_store()?;
        self.require_current_authorization(&store)?;
        let binding = store.bind_tunnel(&tunnel_name, selector, now_unix_secs()?)?;
        let grant_name = store
            .snapshot()?
            .by_grant_id(&binding.grant_id)
            .map(|record| record.grant.name.clone())
            .unwrap_or_default();
        Ok(TunnelBindingDto {
            id: binding.id,
            tunnel: binding.tunnel,
            grant_id: binding.grant_id,
            grant_name,
            credential_revision: binding.credential_revision,
            bound_at_unix_secs: binding.bound_at_unix_secs,
        })
    }

    pub fn unbind_tunnel(&self, tunnel: Option<&str>) -> AppResult<TunnelUnboundDto> {
        let tunnel_name = self.resolve_openai_tunnel_name(tunnel)?;
        let store = self.access_store()?;
        self.require_current_authorization(&store)?;
        let removed = store.unbind_tunnel(&tunnel_name)?;
        Ok(TunnelUnboundDto {
            tunnel: tunnel_name,
            removed,
        })
    }

    fn resolve_openai_tunnel_name(&self, tunnel: Option<&str>) -> AppResult<String> {
        let candidate = match tunnel.map(str::trim).filter(|value| !value.is_empty()) {
            Some(explicit) => explicit
                .strip_prefix("openai:")
                .unwrap_or(explicit)
                .to_string(),
            None => {
                let configured = self.hub_config()?.openai_tunnel_id;
                let trimmed = configured.trim();
                if trimmed.is_empty() {
                    return Err(AppError::Message(
                        "当前服务还没有配置 OpenAI 隧道 ID；请加 --tunnel <tunnel_...> 指定，或先用 gld share --tunnel openai:<tunnel_...> 配置隧道。"
                            .into(),
                    ));
                }
                trimmed.to_string()
            }
        };
        openai_tunnel_name(&candidate).ok_or_else(|| {
            AppError::Message(
                "隧道标识格式无效：请传 tunnel_ 开头的 OpenAI 隧道 ID（如 tunnel_0123... 或 openai:tunnel_0123...）。"
                    .into(),
            )
        })
    }

    fn attach_configured_endpoints(&self, issued: GrantIssued) -> GrantIssued {
        let Ok(settings) = self.settings() else {
            return issued;
        };
        let local_base = format!("http://127.0.0.1:{}", settings.hub.local_port);
        let public_base = hub::public_base_url(&settings);
        issued.with_endpoint_bases(&local_base, Some(public_base.as_str()))
    }

    pub fn remove_grant_local(&self, selector: &str) -> AppResult<GrantRemoved> {
        self.remove_grant_with_cleanup(selector, |grant_id, data_home| {
            (
                crate::tools::workspace_runtime::terminate_grant_sessions(grant_id),
                data_home.map_or(0, |home| crate::agents::stop_for_grant(home, grant_id)),
            )
        })
    }

    /// 提交撤销后才回收任务，失败的保存不能伪装成撤销成功。
    pub fn remove_grant_with_cleanup(
        &self,
        selector: &str,
        cleanup: impl Fn(&str, Option<&Path>) -> (usize, usize) + Send + 'static,
    ) -> AppResult<GrantRemoved> {
        let selector = selector.trim();
        let store = self.access_store()?;
        self.require_current_authorization(&store)?;
        let current = store.snapshot()?;
        let record = current
            .by_grant_id(selector)
            .or_else(|| current.by_name(selector))
            .ok_or_else(|| {
                AppError::Message(format!(
                    "没有叫「{selector}」的 grant。看看有哪些：gld grant ls"
                ))
            })?;
        let grant_id = record.grant.id.clone();
        let mut dto = grant_dto(record);
        dto.status = store.revoke(&grant_id)?.status;
        drop(current);

        let data_home = crate::home::data_home().ok();
        let (stopped_commands, stopped_agent_tasks) = cleanup(&grant_id, data_home.as_deref());
        // 已接受的调用可能仍在等待执行锁；沿用现有二次回收，始终绑定原 GrantId。
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(35));
            cleanup(&grant_id, data_home.as_deref());
        });
        Ok(GrantRemoved {
            grant: dto,
            stopped_commands,
            stopped_agent_tasks,
        })
    }
}

pub(super) fn now_unix_secs() -> AppResult<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|_| AppError::Message("系统时钟早于 Unix 起点，无法签发凭据。".into()))
}

impl From<IssuedAccess> for GrantIssued {
    fn from(issued: IssuedAccess) -> Self {
        Self {
            grant: grant_dto(&issued.record),
            secret: issued.secret,
            local_endpoint: String::new(),
            public_endpoint: None,
        }
    }
}

fn grant_dto(record: &AccessRecord) -> GrantDto {
    GrantDto {
        id: record.grant.id.clone(),
        name: record.grant.name.clone(),
        scope: record.grant.scope.clone(),
        permissions: record.grant.permissions,
        status: record.grant.status,
        credential: GrantCredentialDto {
            id: record.credential.id.clone(),
            kind: record.credential.kind,
            revision: record.credential.revision,
            issued_at_unix_secs: record.credential.issued_at_unix_secs,
            expires_at_unix_secs: record.credential.expires_at_unix_secs,
        },
    }
}
