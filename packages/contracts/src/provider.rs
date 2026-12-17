use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderDto {
    pub provider: String,
    pub model: String,
    pub base_url: Option<String>,
    pub has_api_key: bool,
}

/// Complete replacement. The key is write-only and never represented in the response.
#[derive(Deserialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PutProviderRequest {
    pub model: String,
    /// Required for openai-compatible only.
    pub base_url: Option<String>,
    /// Send null explicitly to store settings without a key or remove the prior key.
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required, write_only)]
    pub api_key: Option<String>,
}
