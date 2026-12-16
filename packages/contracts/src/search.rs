use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum SearchHitDto {
    #[schema(max_properties = 4)]
    Goal {
        #[schema(format = "uuid")]
        id: String,
        title: String,
        #[schema(pattern = "^[1-9][0-9]{0,18}$")]
        revision: String,
    },
    #[schema(max_properties = 4)]
    Project {
        #[schema(format = "uuid")]
        id: String,
        title: String,
        #[schema(pattern = "^[1-9][0-9]{0,18}$")]
        revision: String,
    },
    #[schema(max_properties = 5)]
    #[serde(rename_all = "camelCase")]
    Task {
        #[schema(format = "uuid")]
        id: String,
        #[schema(format = "uuid")]
        project_id: String,
        title: String,
        #[schema(pattern = "^[1-9][0-9]{0,18}$")]
        revision: String,
    },
}
