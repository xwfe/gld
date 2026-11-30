//! OAuth handlers and HTTP credential validation. Persisted credentials stay in core.

mod oauth;
mod oauth_flow;
pub(crate) mod source;
#[cfg(test)]
pub(crate) mod test_home;

pub use gld_core::auth::{ActionsSubject, AuthContext, ClientRegistry};
pub use oauth::{
    actions_audience, authorization_server_metadata, external_base_url, hub_audience,
    protected_resource_metadata, protected_resource_metadata_url, workspace_audience,
};
#[cfg(test)]
pub(crate) use oauth_flow::create_mcp_access_token;
pub use oauth_flow::{
    authorize_get, authorize_post, register_client, token_exchange, verify_oauth_bearer_header,
    AccessIdentity, AuthorizeForm, AuthorizeParams, ClientRegistrationRequest, OAuthRuntime,
    TokenForm,
};
