use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa::openapi::schema::{Array, ObjectBuilder, Type};

fn color() -> Array {
    let channel = ObjectBuilder::new()
        .schema_type(Type::Integer)
        .minimum(Some(0))
        .maximum(Some(255));
    let mut array = Array::new_nullable(channel);
    array.min_items = Some(3);
    array.max_items = Some(3);
    array
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GoalDto {
    #[schema(format = "uuid")]
    pub id: String,
    #[schema(min_length = 1, max_length = 160)]
    pub title: String,
    pub description: String,
    pub icon: String,
    #[schema(required, schema_with = color)]
    pub color: Option<[u8; 3]>,
    #[schema(format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: u32,
    // Positive signed 64-bit decimal integer, lossless in JavaScript.
    #[schema(pattern = "^[1-9][0-9]{0,18}$")]
    pub revision: String,
    #[schema(format = DateTime)]
    pub created_at: String,
    #[schema(format = DateTime)]
    pub updated_at: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateGoalRequest {
    pub title: String,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub description: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub icon: Option<String>,
    #[schema(schema_with = color)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub color: Option<[u8; 3]>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: Option<u32>,
}

#[derive(Debug, Default, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, optional_fields))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(min_properties = 1)]
pub struct PatchGoalRequest {
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub title: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub description: Option<String>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false)]
    pub icon: Option<String>,
    // Omit to leave unchanged. Send null to clear.
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(schema_with = color)]
    pub color: Option<Option<[u8; 3]>>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(as = "_"))]
    #[schema(nullable = false, format = Int64, minimum = 0, maximum = 4_294_967_295u32)]
    pub order: Option<u32>,
}

// Only missing keys use the default. Null must be accepted by the inner type.
mod present {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<T: Serialize, S: Serializer>(
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        deserializer: D,
    ) -> Result<Option<T>, D::Error> {
        T::deserialize(deserializer).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_omitted_null_and_set_colors() {
        for (body, expected) in [
            (r#"{"order":0}"#, None),
            (r#"{"color":null}"#, Some(None)),
            (r#"{"color":[0,255,1]}"#, Some(Some([0, 255, 1]))),
        ] {
            let input: PatchGoalRequest = serde_json::from_str(body).expect("valid patch");
            assert_eq!(input.color, expected);
            assert_eq!(serde_json::to_string(&input).expect("serialize"), body);
        }
    }

    #[test]
    fn rejects_unknown_duplicate_null_and_malformed_fields() {
        for body in [
            r#"{"owner":"private"}"#,
            r#"{"revision":"2"}"#,
            r#"{"title":"one","title":"two"}"#,
            r#"{"title":null}"#,
            r#"{"description":null}"#,
            r#"{"icon":null}"#,
            r#"{"order":null}"#,
            r#"{"order":-1}"#,
            r#"{"order":4294967296}"#,
            r#"{"color":[0,1]}"#,
            r#"{"color":[0,1,2,3]}"#,
            r#"{"color":[0,256,1]}"#,
        ] {
            assert!(
                serde_json::from_str::<PatchGoalRequest>(body).is_err(),
                "{body}"
            );
        }
    }
}
