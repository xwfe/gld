//! OAuth 发现地址的构造。401 挑战里的 `resource_metadata`、RFC 8414 的授权服务器
//! 元数据和健康检查必须推出同一批 URL，探测的才是客户端真正会访问的地址。

/// 把 `/.well-known/<name>` 插到基址的协议和路径之间（RFC 8414 / 9728 的路径插入）。
///
/// 基址带路径时（全局入口下的 hub 是 `<入口>/hub`），well-known 段在域名之后、
/// 路径之前：`https://gw.example.com/hub` →
/// `https://gw.example.com/.well-known/oauth-authorization-server/hub`。
fn well_known_before_path(base_url: &str, well_known: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    let Some((scheme, remainder)) = base.split_once("://") else {
        return String::new();
    };
    let (authority, path) = remainder
        .split_once('/')
        .map(|(authority, path)| (authority, format!("/{path}")))
        .unwrap_or((remainder, String::new()));
    format!("{scheme}://{authority}/{well_known}{path}")
}

/// 401 挑战 `WWW-Authenticate: Bearer resource_metadata="..."` 里的值。
///
/// 受保护资源是 `{基址}/mcp`，well-known 段插在它的路径之前：
/// `https://example.com/w/workspace` →
/// `https://example.com/.well-known/oauth-protected-resource/w/workspace/mcp`。
pub fn protected_resource_metadata_url(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    well_known_before_path(
        &format!("{base}/mcp"),
        ".well-known/oauth-protected-resource",
    )
}

/// RFC 8414：授权服务器元数据 URL。issuer 就是基址本身，不带 `/mcp`：
/// `https://gw.example.com/hub` →
/// `https://gw.example.com/.well-known/oauth-authorization-server/hub`。
pub fn authorization_server_metadata_url(base_url: &str) -> String {
    well_known_before_path(base_url, ".well-known/oauth-authorization-server")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_resource_metadata_url_inserts_well_known_before_path() {
        assert_eq!(
            protected_resource_metadata_url("https://example.com/w/workspace"),
            "https://example.com/.well-known/oauth-protected-resource/w/workspace/mcp"
        );
        assert_eq!(
            protected_resource_metadata_url("https://example.com"),
            "https://example.com/.well-known/oauth-protected-resource/mcp"
        );
        assert_eq!(protected_resource_metadata_url(""), "");
    }

    #[test]
    fn authorization_server_metadata_url_inserts_well_known_before_path() {
        assert_eq!(
            authorization_server_metadata_url("https://example.com/hub"),
            "https://example.com/.well-known/oauth-authorization-server/hub"
        );
        assert_eq!(
            authorization_server_metadata_url("https://example.com"),
            "https://example.com/.well-known/oauth-authorization-server"
        );
        assert_eq!(authorization_server_metadata_url(""), "");
    }
}
