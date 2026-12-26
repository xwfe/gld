//! 创建与轮换共用材料规则；秘密只随成功提交的结果离开写入用例。

use gld_policy::{
    CredentialKind, Grant, GrantPermissions, GrantStatus, ProjectScope, ServiceCapabilities,
};
use sha2::{Digest, Sha256};

use super::{invalid, AccessRecord, AccessStore, CredentialRecord, TunnelBinding};
use crate::auth::credential::{credential_lifetime, generate_secret, CredentialTtl, IssuedSecret};
use crate::error::AppResult;

/// 服务级 `oauth_password` 在统一授权存储中的固定 GrantId / CredentialId。
/// 保持 ID 稳定可确保无感升级与口令轮换前后同一 OAuth client_id 的 CallerId 不分裂。
pub const HUB_OAUTH_GRANT_ID: &str = "hub-oauth";
pub const HUB_OAUTH_GRANT_NAME: &str = "oauth";

/// 旧 `profiles.json` 中可无损迁入新存储的限定范围 OAuth grant。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyOAuthGrant {
    pub id: String,
    pub name: String,
    pub workspaces: Vec<String>,
    pub write: bool,
    pub oauth_password: String,
}

/// 已在应用层解析项目选择器的创建请求，不从存储缺省推导权限。
#[derive(Debug)]
pub struct GrantCreation {
    pub name: String,
    pub scope: ProjectScope,
    pub permissions: GrantPermissions,
    pub kind: CredentialKind,
    pub ttl: Option<CredentialTtl>,
    pub allowed_origins: Vec<String>,
}

/// 不能序列化整条存储记录；应用层将元数据与一次性交付秘密分别投影。
#[derive(Debug)]
pub struct IssuedAccess {
    pub record: AccessRecord,
    pub secret: IssuedSecret,
}

impl AccessStore {
    pub fn create_grant(&self, spec: GrantCreation, now_unix_secs: u64) -> AppResult<IssuedAccess> {
        let grant = Grant {
            id: uuid::Uuid::new_v4().simple().to_string(),
            name: spec.name.trim().to_string(),
            scope: spec.scope,
            permissions: spec.permissions,
            status: GrantStatus::Active,
        };
        grant
            .validate()
            .map_err(|error| invalid(&error.to_string()))?;
        let lifetime =
            credential_lifetime(spec.kind, spec.ttl, None).map_err(|error| invalid(&error))?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let secret = generate_secret(spec.kind, &id).map_err(|error| invalid(&error))?;
        let record = AccessRecord {
            grant,
            credential: CredentialRecord::prepare(
                id,
                spec.kind,
                secret.as_str(),
                1,
                now_unix_secs,
                lifetime,
                spec.allowed_origins,
            )
            .map_err(|error| invalid(&error))?,
        };
        record.validate().map_err(|error| invalid(&error))?;
        // insert 的原子保存失败时，record 与 secret 都只在本次栈上，不返回给调用方。
        self.insert(record.clone())?;
        Ok(IssuedAccess { record, secret })
    }

    pub fn rotate_grant(
        &self,
        selector: &str,
        ttl: Option<CredentialTtl>,
        now_unix_secs: u64,
    ) -> AppResult<IssuedAccess> {
        let selector = selector.trim();
        self.change(|records| {
            let index = records
                .iter()
                .position(|record| record.grant.id == selector)
                .or_else(|| {
                    records.iter().position(|record| {
                        record.grant.status == GrantStatus::Active
                            && record.grant.name.eq_ignore_ascii_case(selector)
                    })
                })
                .ok_or_else(|| invalid("Grant not found; use gld grant ls"))?;
            let record = &mut records[index];
            if record.grant.status == GrantStatus::Revoked {
                return Err(invalid("A revoked grant cannot be rotated"));
            }
            let current = &record.credential;
            let revision = current
                .revision
                .checked_add(1)
                .ok_or_else(|| invalid("Credential revision overflow"))?;
            let lifetime = credential_lifetime(current.kind, ttl, Some(current))
                .map_err(|error| invalid(&error))?;
            let secret =
                generate_secret(current.kind, &current.id).map_err(|error| invalid(&error))?;
            record.credential = CredentialRecord::prepare(
                current.id.clone(),
                current.kind,
                secret.as_str(),
                revision,
                now_unix_secs,
                lifetime,
                current.allowed_origins.clone(),
            )
            .map_err(|error| invalid(&error))?;
            // 只替换锁内读到的当前材料，不回写过时的名字、范围或权限。
            Ok(IssuedAccess {
                record: record.clone(),
                secret,
            })
        })
    }

    /// 把一条隧道绑定到一个有效的 token 类型 grant，记下此刻的凭据修订号。
    /// `tunnel` 是 [`super::openai_tunnel_name`] 生成的标识，`selector` 是 GrantId 或有效 grant 的名字。
    /// 这条隧道已绑同一个 grant 时只更新修订号、保留绑定 ID（轮换后重绑，调用方身份不变）；
    /// 改绑别的 grant 时换新 ID。OAuth、URL 用途和已撤销的 grant 都不能绑。
    pub fn bind_tunnel(
        &self,
        tunnel: &str,
        selector: &str,
        now_unix_secs: u64,
    ) -> AppResult<TunnelBinding> {
        let selector = selector.trim();
        self.change_all(|records, bindings| {
            let record = records
                .iter()
                .find(|record| record.grant.id == selector)
                .or_else(|| {
                    records.iter().find(|record| {
                        record.grant.status == GrantStatus::Active
                            && record.grant.name.eq_ignore_ascii_case(selector)
                    })
                })
                .ok_or_else(|| invalid("Grant not found; use gld grant ls"))?;
            if record.grant.status == GrantStatus::Revoked {
                return Err(invalid("A revoked grant cannot be bound to a tunnel"));
            }
            if record.credential.kind != CredentialKind::Token {
                return Err(invalid("Only a token grant can be bound to a tunnel"));
            }
            let previous = bindings.iter().position(|old| old.tunnel == tunnel);
            let id = previous
                .map(|index| &bindings[index])
                .filter(|old| old.grant_id == record.grant.id)
                .map(|old| old.id.clone())
                .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
            let binding = TunnelBinding {
                id,
                tunnel: tunnel.to_string(),
                grant_id: record.grant.id.clone(),
                credential_revision: record.credential.revision,
                bound_at_unix_secs: now_unix_secs,
            };
            binding.validate().map_err(|error| invalid(&error))?;
            match previous {
                Some(index) => bindings[index] = binding.clone(),
                None => bindings.push(binding.clone()),
            }
            Ok(binding)
        })
    }

    /// 解除一条隧道的绑定；本来就没有绑定时返回 `false`，不写文件以外的状态。
    pub fn unbind_tunnel(&self, tunnel: &str) -> AppResult<bool> {
        self.change_all(|_, bindings| {
            let before = bindings.len();
            bindings.retain(|binding| binding.tunnel != tunnel);
            Ok(bindings.len() != before)
        })
    }

    /// 将服务级 `oauth_password` 同步进统一授权存储（`GrantId = "hub-oauth"`）。
    /// 口令未变化时不产生磁盘写入也不递增修订号，确保升级与重启期间既有 OAuth 令牌无感续用；
    /// 用户主动修改/重生成口令（`reactivate_if_revoked = true`）时递增修订号，使旧口令及旧口令签发的令牌失效。
    pub fn upsert_service_oauth(
        &self,
        password: &str,
        reactivate_if_revoked: bool,
        now_unix_secs: u64,
    ) -> AppResult<()> {
        let password = password.trim();
        if password.is_empty() {
            return Err(invalid("OAuth password must not be empty"));
        }
        {
            let current = self.snapshot()?;
            if let Some(existing) = current.by_grant_id(HUB_OAUTH_GRANT_ID) {
                let active = existing.grant.status == GrantStatus::Active;
                if (!active && !reactivate_if_revoked)
                    || (active && existing.credential.matches_secret(password))
                {
                    return Ok(());
                }
            }
        }
        self.change(|records| {
            if let Some(index) = records
                .iter()
                .position(|record| record.grant.id == HUB_OAUTH_GRANT_ID)
            {
                let active = records[index].grant.status == GrantStatus::Active;
                if !active && !reactivate_if_revoked {
                    return Ok(());
                }
                if active && records[index].credential.matches_secret(password) {
                    return Ok(());
                }
                let revision = records[index]
                    .credential
                    .revision
                    .checked_add(1)
                    .ok_or_else(|| invalid("Credential revision overflow"))?;
                let credential_id = records[index].credential.id.clone();
                if !active {
                    let desired = records[index].grant.name.clone();
                    let name = available_grant_name(records, &desired, "service", Some(index));
                    records[index].grant.name = name;
                    records[index].grant.status = GrantStatus::Active;
                }
                records[index].credential = CredentialRecord::prepare(
                    credential_id,
                    CredentialKind::OAuth,
                    password,
                    revision,
                    now_unix_secs,
                    None,
                    Vec::new(),
                )
                .map_err(|error| invalid(&error))?;
                return Ok(());
            }
            let record = build_service_oauth_record(records, password, now_unix_secs)?;
            records.push(record);
            Ok(())
        })
    }

    /// 首次初始化 `AccessStore` 时，将历史 `oauth_password` 与旧 `profiles.json` 里的有效限定范围 OAuth grant
    /// 一次性原子导入为标准 SHA-256 凭据记录（`revision = 1`），不落盘任何明文秘密。
    pub fn import_legacy_oauth_grants(
        &self,
        legacy: &[LegacyOAuthGrant],
        service_oauth_password: Option<&str>,
        now_unix_secs: u64,
    ) -> AppResult<()> {
        let service_pw = service_oauth_password
            .map(str::trim)
            .filter(|secret| !secret.is_empty());
        if legacy.is_empty() && service_pw.is_none() {
            return Ok(());
        }
        self.change(|records| {
            if let Some(password) = service_pw {
                if !records
                    .iter()
                    .any(|record| record.grant.id == HUB_OAUTH_GRANT_ID)
                {
                    records.push(build_service_oauth_record(
                        records,
                        password,
                        now_unix_secs,
                    )?);
                }
            }
            for item in legacy {
                let grant_id = item.id.trim();
                let secret = item.oauth_password.trim();
                if grant_id.is_empty()
                    || secret.is_empty()
                    || item.workspaces.is_empty()
                    || records.iter().any(|existing| existing.grant.id == grant_id)
                {
                    continue;
                }
                let credential_id =
                    deterministic_credential_id(&format!("gld:legacy-oauth:{grant_id}"));
                if records
                    .iter()
                    .any(|existing| existing.credential.id == credential_id)
                {
                    continue;
                }
                let preferred_name = item.name.trim();
                let base_name = if preferred_name.is_empty() {
                    "legacy-grant"
                } else {
                    preferred_name
                };
                let suffix: String = grant_id.chars().take(6).collect();
                let name = available_grant_name(records, base_name, &suffix, None);
                let record = AccessRecord {
                    grant: Grant {
                        id: grant_id.to_string(),
                        name,
                        scope: ProjectScope::Selected(item.workspaces.clone()),
                        permissions: GrantPermissions {
                            write: item.write,
                            service: ServiceCapabilities::default(),
                        },
                        status: GrantStatus::Active,
                    },
                    credential: CredentialRecord::prepare(
                        credential_id,
                        CredentialKind::OAuth,
                        secret,
                        1,
                        now_unix_secs,
                        None,
                        Vec::new(),
                    )
                    .map_err(|error| invalid(&error))?,
                };
                if record.validate().is_ok() {
                    records.push(record);
                }
            }
            Ok(())
        })
    }
}

fn build_service_oauth_record(
    records: &[AccessRecord],
    password: &str,
    now_unix_secs: u64,
) -> AppResult<AccessRecord> {
    let name = available_grant_name(records, HUB_OAUTH_GRANT_NAME, "service", None);
    let record = AccessRecord {
        grant: Grant {
            id: HUB_OAUTH_GRANT_ID.to_string(),
            name,
            scope: ProjectScope::AllProjects,
            permissions: GrantPermissions {
                write: true,
                service: ServiceCapabilities {
                    user_prompts: true,
                    machine_mcp: true,
                    managed_workspaces: true,
                },
            },
            status: GrantStatus::Active,
        },
        credential: CredentialRecord::prepare(
            deterministic_credential_id("gld:service-oauth:hub-oauth"),
            CredentialKind::OAuth,
            password,
            1,
            now_unix_secs,
            None,
            Vec::new(),
        )
        .map_err(|error| invalid(&error))?,
    };
    record.validate().map_err(|error| invalid(&error))?;
    Ok(record)
}

fn deterministic_credential_id(tag: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(tag.as_bytes()));
    digest[..32].to_string()
}

fn available_grant_name(
    records: &[AccessRecord],
    preferred: &str,
    fallback_suffix: &str,
    skip_index: Option<usize>,
) -> String {
    let taken = |candidate: &str| {
        records.iter().enumerate().any(|(idx, record)| {
            Some(idx) != skip_index
                && record.grant.status == GrantStatus::Active
                && record.grant.name.eq_ignore_ascii_case(candidate)
        })
    };
    if !taken(preferred) {
        return preferred.to_string();
    }
    let first_fallback = format!("{preferred}-{fallback_suffix}");
    if !taken(&first_fallback) {
        return first_fallback;
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{preferred}-{fallback_suffix}-{n}");
        if !taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests;
