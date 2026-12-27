use std::time::Duration;

use serde::Serialize;

use crate::workspace::WorkspaceProfile;

const TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthItem {
    pub label: String,
    pub ok: bool,
    pub detail: String,
    pub hint: String,
}

/// 两个客户端：本机地址必须绕过环境变量里的 HTTP(S)_PROXY，否则用户配了
/// 全局代理时，对 127.0.0.1 的探测会被代理吃掉并返回 502；公网地址则照常走代理。
struct Clients {
    local: reqwest::Client,
    public: reqwest::Client,
}

impl Clients {
    fn new() -> Self {
        Self {
            local: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .no_proxy()
                .build()
                .expect("failed to build local HTTP client"),
            public: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .build()
                .expect("failed to build HTTP client"),
        }
    }

    fn for_url(&self, url: &str) -> &reqwest::Client {
        if is_loopback_url(url) {
            &self.local
        } else {
            &self.public
        }
    }
}

pub(crate) fn is_loopback_url(url: &str) -> bool {
    let host = url
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .split(['/', ':'])
        .next()
        .unwrap_or("");
    matches!(
        host,
        "127.0.0.1" | "localhost" | "[::1]" | "::1" | "0.0.0.0"
    )
}

fn format_single_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    }
}

fn format_field_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Array(items) => items
            .iter()
            .map(format_single_value)
            .collect::<Vec<_>>()
            .join(" / "),
        other => format_single_value(other),
    }
}

/// 一次探测算不算通过。
///
/// 200 = 服务在；401 = 服务在，只是要凭据（认证方式不是 noauth 时的正常反应）。
/// 其余都算没通过，**404 尤其不算**：`/mcp`、`/health`、`/openapi.json` 都是
/// gld 自己的固定路径，我们的服务不会在这些路径上回 404。回了就说明这个端口上
/// 应答的是别的程序——Actions 默认端口 8787 很容易被别的开发服务占掉。
///
/// 这里原来把 404 也当成通过，于是 `gld health` 会给一台完全无关的服务打勾，
/// 而 `gld doctor` 同时报「端口已被占用」，两个排障命令互相打架，
/// 照着 health 的勾去排查会绕远路。
fn endpoint_ok(code: u16) -> bool {
    matches!(code, 200 | 401)
}

async fn check_url(client: &reqwest::Client, url: &str) -> (bool, String) {
    if url.is_empty() {
        return (false, "URL not configured".to_string());
    }
    match client.get(url).send().await {
        Ok(response) => {
            let code = response.status().as_u16();
            let ok = endpoint_ok(code);
            if !ok && code == 404 && is_loopback_url(url) {
                return (
                    false,
                    "HTTP 404（这个端口上应答的不是 gld 的服务）".to_string(),
                );
            }
            (ok, format!("HTTP {code}"))
        }
        Err(err) => (false, err.to_string()),
    }
}

async fn check_mcp_public_url(client: &reqwest::Client, url: &str) -> (bool, String) {
    if url.is_empty() {
        return (false, "URL not configured".to_string());
    }
    match client.get(url).send().await {
        Ok(response) => {
            let code = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            let lower = body.to_ascii_lowercase();
            if (lower.contains("powered by") && lower.contains("frp"))
                || (lower.contains("the page you requested was not found") && lower.contains("frp"))
            {
                return (
                    false,
                    format!("HTTP {code}; FRP 未挂载代理（返回 frp 404 页）"),
                );
            }
            let ok = matches!(code, 200 | 401 | 405);
            (ok, format!("HTTP {code}"))
        }
        Err(err) => (false, err.to_string()),
    }
}

async fn check_json_field(client: &reqwest::Client, url: &str, field: &str) -> (bool, String) {
    if url.is_empty() {
        return (false, "URL not configured".to_string());
    }
    match client.get(url).send().await {
        Ok(response) => {
            let status = response.status();
            if !status.is_success() {
                return (false, format!("HTTP {}", status.as_u16()));
            }
            match response.json::<serde_json::Value>().await {
                Ok(payload) => {
                    // 反代把请求误转到别的 JSON 服务（比如 /mcp 的发现文档）时，
                    // 光解析得动 JSON 不算数：关键字段必须真的在。
                    let value = payload
                        .get(field)
                        .filter(|value| !value.is_null() && value.as_str() != Some(""));
                    let Some(value) = value else {
                        return (false, format!("HTTP {}; 缺少字段 {field}", status.as_u16()));
                    };
                    (
                        true,
                        format!(
                            "HTTP {}; {field}={}",
                            status.as_u16(),
                            format_field_value(value)
                        ),
                    )
                }
                Err(err) => (false, err.to_string()),
            }
        }
        Err(err) => (false, err.to_string()),
    }
}

/// 只探测目标服务，不让未启用的 Actions 或 OAuth 项影响隧道启动判断。
/// 边缘刚注册时路由可能尚未生效；最多三次，每次四秒、间隔一秒。
pub async fn check_public_endpoint(
    profile: &WorkspaceProfile,
    kind: crate::runtime::ServiceKind,
) -> HealthItem {
    let (url, origin, service) = match kind {
        crate::runtime::ServiceKind::Mcp => (
            profile.public_endpoint(),
            format!("http://127.0.0.1:{}", profile.runtime.local_port),
            "mcp",
        ),
        crate::runtime::ServiceKind::Actions => (
            profile.actions_openapi_url(),
            profile.actions_local_base_url(),
            "actions",
        ),
    };
    let (ok, detail) = probe_with_retries(&url).await;
    if ok {
        return health_item("公网端点", true, detail, "");
    }
    health_item(
        "公网端点",
        false,
        format!("{url}: {detail}"),
        &format!(
            "Cloudflare 固定隧道的回源由云端配置控制，gld 不会自动修改它。\n\
             请核对该域名的回源服务为 {origin}（HTTP，不附加 /mcp）；\n\
             或用 gld start --service {service} --port <回源端口> 对齐本地端口。若端口一致，再检查域名、路径、网络和访问策略。"
        ),
    )
}

/// 服务（RFC-0004 之后唯一的那个 MCP 入口）起完固定地址的隧道后探一次公网。
///
/// 和 [`check_public_endpoint`] 一样的探法，只是端口和地址来自服务配置而不是工作区。
pub async fn check_service_public_endpoint(public_endpoint: &str, port: u16) -> HealthItem {
    let (ok, detail) = probe_with_retries(public_endpoint).await;
    if ok {
        return health_item("公网端点", true, detail, "");
    }
    health_item(
        "公网端点",
        false,
        format!("{public_endpoint}: {detail}"),
        &format!(
            "Cloudflare 固定隧道的回源由云端配置控制，gld 不会自动修改它。\n\
             请核对该域名的回源服务为 http://127.0.0.1:{port}（HTTP，不附加 /mcp）；\n\
             或用 gld upgrade --port <回源端口> 对齐本地端口。若端口一致，再检查域名、路径、网络和访问策略。"
        ),
    )
}

/// 不跟重定向（Access 登录页的 302 不算入口有响应），失败最多重试两次。
async fn probe_with_retries(url: &str) -> (bool, String) {
    let mut builder = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none());
    if is_loopback_url(url) {
        builder = builder.no_proxy();
    }
    let client = builder.build().expect("failed to build HTTP client");
    let mut detail = String::new();
    for attempt in 0..3 {
        let (ok, result) = check_url(&client, url).await;
        detail = result;
        if ok {
            return (true, detail);
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    (false, detail)
}

/// 服务的逐项检查：本地 /mcp、公网 /mcp，有公网入口再看两份 OAuth 元数据。
///
/// 两份元数据和 auth_type 无关：D18 之后每个监听器都无条件提供它们
/// （发现和注册不需要已签发 token），配置写 bearer/noauth 也一样。
/// 探测的 URL 和客户端实际访问的一致：受保护资源用 401 挑战里的
/// `resource_metadata` 同一个构造（core::auth::discovery），授权服务器按
/// RFC 8414 把 well-known 插到路径之前——公网基址带路径时（全局入口的
/// `<入口>/hub`）客户端访问的是根级 `/.well-known/...`，不是 `/hub/.well-known/...`。
pub async fn run_service_health_checks(local_endpoint: &str, public_base: &str) -> Vec<HealthItem> {
    let clients = Clients::new();
    let (local_ok, local_detail) = check_url(clients.for_url(local_endpoint), local_endpoint).await;
    let mut items = vec![health_item(
        "本地 /mcp",
        local_ok,
        local_detail,
        "服务没在跑就 gld start；在跑却不通，看 gld logs。",
    )];
    if public_base.is_empty() {
        items.push(health_item(
            "公网 /mcp",
            false,
            "没有公网入口".into(),
            "本机客户端用不着它；要接 ChatGPT 就 gld share。",
        ));
        return items;
    }
    let public_endpoint = format!("{}/mcp", public_base.trim_end_matches('/'));
    let (public_ok, public_detail) =
        check_mcp_public_url(clients.for_url(&public_endpoint), &public_endpoint).await;
    items.push(health_item(
        "公网 /mcp",
        public_ok,
        public_detail,
        "检查隧道是否已连接（gld status），或公网地址是否写对。",
    ));
    let oauth_url = crate::auth::discovery::authorization_server_metadata_url(public_base);
    let (ok, detail) = check_json_field(
        clients.for_url(&oauth_url),
        &oauth_url,
        "token_endpoint_auth_methods_supported",
    )
    .await;
    items.push(health_item(
        "OAuth 授权元数据",
        ok,
        detail,
        "公网地址要能访问；自建反代要把根级 /.well-known/oauth-authorization-server/ 转过来，地址带路径时 well-known 在路径之前，只转路径前缀不够。",
    ));
    let protected_url = crate::auth::discovery::protected_resource_metadata_url(public_base);
    let (ok, detail) = check_json_field(
        clients.for_url(&protected_url),
        &protected_url,
        "authorization_servers",
    )
    .await;
    items.push(health_item(
        "OAuth 受保护资源",
        ok,
        detail,
        "确认公网根地址和服务配置里的一致（gld ls）；自建反代要把根级 /.well-known/oauth-protected-resource/ 转过来，地址带路径时 well-known 在路径之前，只转路径前缀不够。",
    ));
    items
}

pub async fn run_health_checks(profile: &WorkspaceProfile) -> Vec<HealthItem> {
    let clients = Clients::new();
    let mcp_public = profile.effective_public_url();
    let actions_local = profile.actions_local_base_url();
    let actions_public = profile.actions_effective_public_url();
    let actions_oauth_base = if actions_public.is_empty() {
        actions_local.clone()
    } else {
        actions_public.clone()
    };

    let mcp_local_url = profile.local_endpoint();
    let (mcp_local_ok, mcp_local_detail) =
        check_url(clients.for_url(&mcp_local_url), &mcp_local_url).await;
    let mcp_public_url = profile.public_endpoint();
    let (mcp_public_ok, mcp_public_detail) =
        check_mcp_public_url(clients.for_url(&mcp_public_url), &mcp_public_url).await;
    let mcp_oauth_url = crate::auth::discovery::authorization_server_metadata_url(&mcp_public);
    let (mcp_oauth_ok, mcp_oauth_detail) = check_json_field(
        clients.for_url(&mcp_oauth_url),
        &mcp_oauth_url,
        "token_endpoint_auth_methods_supported",
    )
    .await;
    let mcp_protected_url = crate::auth::discovery::protected_resource_metadata_url(&mcp_public);
    let (mcp_protected_ok, mcp_protected_detail) = check_json_field(
        clients.for_url(&mcp_protected_url),
        &mcp_protected_url,
        "authorization_servers",
    )
    .await;

    let actions_health_url = format!("{actions_local}/health");
    let actions_openapi_local = format!("{actions_local}/openapi.json");
    let actions_openapi_public = profile.actions_openapi_url();

    let (actions_local_ok, actions_local_detail) =
        check_url(clients.for_url(&actions_health_url), &actions_health_url).await;
    let (actions_openapi_local_ok, actions_openapi_local_detail) = check_url(
        clients.for_url(&actions_openapi_local),
        &actions_openapi_local,
    )
    .await;
    let (actions_openapi_public_ok, actions_openapi_public_detail) = check_url(
        clients.for_url(&actions_openapi_public),
        &actions_openapi_public,
    )
    .await;
    let actions_oauth_url =
        crate::auth::discovery::authorization_server_metadata_url(&actions_oauth_base);
    let (actions_oauth_ok, actions_oauth_detail) = check_json_field(
        clients.for_url(&actions_oauth_url),
        &actions_oauth_url,
        "token_endpoint_auth_methods_supported",
    )
    .await;

    vec![
        health_item(
            "本地 /mcp",
            mcp_local_ok,
            mcp_local_detail,
            "确认 MCP 服务已启动，端口与工作区配置一致。",
        ),
        health_item(
            "公网 /mcp",
            mcp_public_ok,
            mcp_public_detail,
            "检查隧道是否已连接，或公网 URL 是否填写正确。",
        ),
        health_item(
            "MCP OAuth 授权元数据",
            mcp_oauth_ok,
            mcp_oauth_detail,
            "公网地址要能访问；自建反代要把根级 /.well-known/oauth-authorization-server/ 转过来，地址带路径时 well-known 在路径之前。",
        ),
        health_item(
            "MCP OAuth 受保护资源",
            mcp_protected_ok,
            mcp_protected_detail,
            "确认公网 MCP 根地址配置正确；自建反代要把根级 /.well-known/oauth-protected-resource/ 转过来，地址带路径时 well-known 在路径之前。",
        ),
        health_item(
            "本地 Actions /health",
            actions_local_ok,
            actions_local_detail,
            "确认 Actions 服务已启动；端口被别的程序占着就换一个：gld set <项目> actions.port=<其他端口>",
        ),
        health_item(
            "本地 Actions /openapi.json",
            actions_openapi_local_ok,
            actions_openapi_local_detail,
            "Actions 监听器异常时请查看 actions-stderr.log。",
        ),
        health_item(
            "公网 Actions /openapi.json",
            actions_openapi_public_ok,
            actions_openapi_public_detail,
            "检查 Actions 隧道与子域名配置。",
        ),
        health_item(
            "Actions OAuth 授权元数据",
            actions_oauth_ok,
            actions_oauth_detail,
            "Actions 认证需设为 OAuth 且公网地址可达；地址带路径时自建反代要转发根级 /.well-known/oauth-authorization-server/。",
        ),
    ]
}

fn health_item(label: &str, ok: bool, detail: String, hint: &str) -> HealthItem {
    HealthItem {
        label: label.into(),
        ok,
        detail,
        hint: if ok { String::new() } else { hint.into() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// 起一个只回固定状态码的假服务器，返回它的地址。
    /// 用它来冒充"占了端口的别的程序"。
    fn server_that_answers(status: &'static str) -> String {
        server_with_responses(vec![status])
    }

    fn server_with_responses(statuses: Vec<&'static str>) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for (stream, status) in listener.incoming().zip(statuses) {
                let mut stream = match stream {
                    Ok(stream) => stream,
                    Err(_) => continue,
                };
                let mut buffer = [0u8; 1024];
                let _ = stream.read(&mut buffer);
                let _ = stream.write_all(
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                );
            }
        });
        format!("http://127.0.0.1:{port}/health")
    }

    #[test]
    fn only_200_and_401_count_as_reachable() {
        // 401 = 服务在，只是要凭据。
        assert!(endpoint_ok(200));
        assert!(endpoint_ok(401));
        // 404 不算：我们自己的服务不会在这些固定路径上回 404。
        assert!(!endpoint_ok(404));
        assert!(!endpoint_ok(502));
    }

    #[tokio::test]
    async fn public_start_probe_accepts_auth_challenge_for_both_services() {
        for kind in [
            crate::runtime::ServiceKind::Mcp,
            crate::runtime::ServiceKind::Actions,
        ] {
            let url = server_that_answers("401 Unauthorized");
            let mut profile = WorkspaceProfile::new(".".into(), None);
            let base = url.trim_end_matches("/health").to_string();
            profile.tunnel.public_url = base.clone();
            profile.actions.public_url = base;
            let result = check_public_endpoint(&profile, kind).await;
            assert!(result.ok, "{}", result.detail);
        }
    }

    #[tokio::test]
    async fn public_start_probe_retries_and_rejects_redirects() {
        for (statuses, expected) in [
            (vec!["502 Bad Gateway", "200 OK"], true),
            (vec!["302 Found"; 3], false),
            (vec!["404 Not Found"; 3], false),
        ] {
            let url = server_with_responses(statuses);
            let mut profile = WorkspaceProfile::new(".".into(), None);
            profile.tunnel.public_url = url.trim_end_matches("/health").into();
            let result = check_public_endpoint(&profile, crate::runtime::ServiceKind::Mcp).await;
            assert_eq!(result.ok, expected, "{}", result.detail);
        }
    }

    /// 端口被别的程序占着时（Actions 默认端口 8787 很容易撞上），
    /// health 必须报失败——不然它给别人的服务打勾，doctor 却报端口冲突，
    /// 两个排障命令说的话对不上。
    #[tokio::test]
    async fn a_stranger_on_the_port_is_not_healthy() {
        let url = server_that_answers("404 Not Found");
        let (ok, detail) = check_url(&Clients::new().local, &url).await;

        assert!(!ok, "404 不该算通过：{detail}");
        assert!(
            detail.contains("不是 gld 的服务"),
            "本机 404 要说清是端口被占，实际：{detail}"
        );
    }

    #[tokio::test]
    async fn an_authenticated_service_is_healthy() {
        let url = server_that_answers("401 Unauthorized");
        let (ok, _) = check_url(&Clients::new().local, &url).await;

        assert!(ok, "401 说明服务在，只是要凭据");
    }

    /// 按路径应答并记录请求路径的假服务：/mcp 回 401（要凭据也算可达），
    /// 两份 OAuth 元数据按调用方给的正文回 200。
    fn server_recording_paths(
        as_body: &'static str,
        protected_body: &'static str,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_thread = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = match stream {
                    Ok(stream) => stream,
                    Err(_) => continue,
                };
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                let request = String::from_utf8_lossy(&buffer);
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                seen_thread.lock().expect("seen mutex").push(path.clone());
                let (status, body) = if path.contains("oauth-authorization-server") {
                    ("200 OK", as_body)
                } else if path.contains("oauth-protected-resource") {
                    ("200 OK", protected_body)
                } else {
                    ("401 Unauthorized", "")
                };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        (format!("http://127.0.0.1:{port}"), seen)
    }

    /// 按路径应答的假服务：/mcp 回 401（要凭据也算可达），两份 OAuth 元数据回 200。
    fn server_with_oauth_metadata() -> String {
        server_recording_paths(
            r#"{"token_endpoint_auth_methods_supported":["none"]}"#,
            r#"{"authorization_servers":["http://127.0.0.1"]}"#,
        )
        .0
    }

    /// 有公网入口就查两份 OAuth 元数据，和 auth_type 无关：D18 之后每个监听器
    /// 都无条件提供它们，bearer/noauth 配置也一样（参数已删，不可能再跳过）。
    #[tokio::test]
    async fn service_health_checks_oauth_metadata_whenever_public_entry_exists() {
        let base = server_with_oauth_metadata();
        let items = run_service_health_checks(&format!("{base}/mcp"), &base).await;
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "本地 /mcp",
                "公网 /mcp",
                "OAuth 授权元数据",
                "OAuth 受保护资源",
            ]
        );
        assert!(
            items.iter().all(|item| item.ok),
            "假服务应答齐全，全部该通过：{labels:?}"
        );

        // 没有公网入口：元数据无处可查，只有本地和公网 /mcp 两项。
        let items = run_service_health_checks(&format!("{base}/mcp"), "").await;
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, ["本地 /mcp", "公网 /mcp"]);
    }

    /// 公网基址带路径（全局入口的 `<入口>/hub`）时，探测的必须是客户端实际访问的
    /// 发现地址：受保护资源和 host 401 挑战里的 `resource_metadata` 是同一个构造
    /// （core::auth::discovery，mcp.rs 的 mcp_unauthorized 在用），授权服务器按
    /// RFC 8414 把 well-known 插到路径之前——根级 `/.well-known/...`，
    /// 不是 `/hub/.well-known/...`（自建反代只转 `/hub/` 时后者会假通过）。
    #[tokio::test]
    async fn service_health_probes_the_client_discovery_urls_for_path_prefixed_base() {
        let (server, seen) = server_recording_paths(
            r#"{"token_endpoint_auth_methods_supported":["none"]}"#,
            r#"{"authorization_servers":["http://127.0.0.1"]}"#,
        );
        let public_base = format!("{server}/hub");
        let items = run_service_health_checks(&format!("{public_base}/mcp"), &public_base).await;
        assert!(
            items.iter().all(|item| item.ok),
            "假服务按客户端发现路径应答，全部该通过：{items:?}"
        );

        // 构造函数推出的正是这两个地址，探测路径与之一一对应。
        assert_eq!(
            crate::auth::discovery::protected_resource_metadata_url(&public_base),
            format!("{server}/.well-known/oauth-protected-resource/hub/mcp")
        );
        assert_eq!(
            crate::auth::discovery::authorization_server_metadata_url(&public_base),
            format!("{server}/.well-known/oauth-authorization-server/hub")
        );
        let paths = seen.lock().expect("seen mutex");
        assert!(
            paths.contains(&"/.well-known/oauth-protected-resource/hub/mcp".to_string()),
            "应探测受保护资源元数据：{paths:?}"
        );
        assert!(
            paths.contains(&"/.well-known/oauth-authorization-server/hub".to_string()),
            "应探测授权服务器元数据：{paths:?}"
        );
        assert!(
            !paths
                .iter()
                .any(|path| path.starts_with("/hub/.well-known")),
            "不该探测 /hub/ 前缀下的别名：{paths:?}"
        );
    }

    #[tokio::test]
    async fn workspace_health_probes_root_well_known_discovery_urls_for_gateway_paths() {
        let (server, seen) = server_recording_paths(
            r#"{"token_endpoint_auth_methods_supported":["none"]}"#,
            r#"{"authorization_servers":["http://127.0.0.1"]}"#,
        );
        let port: u16 = server
            .rsplit(':')
            .next()
            .and_then(|value| value.parse().ok())
            .expect("server port");
        let mut profile = WorkspaceProfile::new(".".into(), None);
        profile.id = "ws1".into();
        profile.runtime.local_port = port;
        profile.actions.local_port = port;
        profile.tunnel.public_url = format!("{server}/w/ws1");
        profile.actions.public_url = format!("{server}/w/ws1/actions");

        let items = run_health_checks(&profile).await;
        assert!(
            items.iter().all(|item| item.ok),
            "网关路径下的工作区健康检查应全部通过：{items:?}"
        );
        let paths = seen.lock().expect("seen mutex");
        for expected in [
            "/.well-known/oauth-authorization-server/w/ws1",
            "/.well-known/oauth-protected-resource/w/ws1/mcp",
            "/.well-known/oauth-authorization-server/w/ws1/actions",
        ] {
            assert!(
                paths.iter().any(|path| path == expected),
                "应探测根级发现路径 {expected}，实际：{paths:?}"
            );
        }
        assert!(
            !paths
                .iter()
                .any(|path| path.starts_with("/w/ws1/.well-known")),
            "不该探测路径前缀下的 .well-known 别名：{paths:?}"
        );
    }

    /// 反代把元数据请求误转到别处、回 200 普通 JSON（比如 /mcp 的发现文档）时，
    /// 光解析得动 JSON 不算数：关键字段缺失、null 或空串都要判不健康。
    #[tokio::test]
    async fn service_health_rejects_metadata_without_the_expected_field() {
        for (as_body, protected_body) in [
            // 完全没有关键字段（/mcp 发现文档的样子）。
            (r#"{"unexpected":true}"#, r#"{"unexpected":true}"#),
            // 字段在但值是 null / 空串。
            (
                r#"{"token_endpoint_auth_methods_supported":null}"#,
                r#"{"authorization_servers":""}"#,
            ),
        ] {
            let (server, _seen) = server_recording_paths(as_body, protected_body);
            let items = run_service_health_checks(&format!("{server}/mcp"), &server).await;
            for (label, field) in [
                ("OAuth 授权元数据", "token_endpoint_auth_methods_supported"),
                ("OAuth 受保护资源", "authorization_servers"),
            ] {
                let item = items
                    .iter()
                    .find(|item| item.label == label)
                    .expect("health item");
                assert!(!item.ok, "{label} 不该通过：{}", item.detail);
                assert!(
                    item.detail.contains(&format!("缺少字段 {field}")),
                    "{label} 的详情要点名缺的字段：{}",
                    item.detail
                );
            }
        }
    }
}
