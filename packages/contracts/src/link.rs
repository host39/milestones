use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "lowercase")]
pub enum LinkAppDto {
    Taskies,
    Habits,
    Milestones,
}

/// A passive record reference. Adding a link never contacts its server.
///
/// The server is a canonical HTTPS base URL without credentials, query, fragment or
/// trailing slash. Loopback development servers may use HTTP. The ID is the exact
/// opaque record ID at the peer.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppLinkDto {
    pub app: LinkAppDto,
    #[schema(min_length = 1, max_length = 2048)]
    pub server: String,
    #[schema(min_length = 1, max_length = 200)]
    pub id: String,
}
