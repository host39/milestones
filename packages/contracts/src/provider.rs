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
/// Provide `baseUrl` only for `openai-compatible`.
/// Send a null `apiKey` to clear the prior key or store settings without one.
#[derive(Deserialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PutProviderRequest {
    pub model: String,
    pub base_url: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required, write_only)]
    pub api_key: Option<String>,
}

/// Consent applies only to this prompt and the displayed provider settings.
///
/// The destination is the exact normalized provider base, including the API path.
/// Set `sendPrompt` to confirm sending the prompt to the provider for processing.
#[derive(Deserialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderChatRequest {
    #[schema(min_length = 1, max_length = 128)]
    pub model: String,
    #[schema(min_length = 1, max_length = 512)]
    pub destination: String,
    pub send_prompt: bool,
    #[schema(min_length = 1, max_length = 4096, write_only)]
    pub prompt: String,
}
