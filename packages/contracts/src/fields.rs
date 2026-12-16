use utoipa::openapi::schema::{Array, ObjectBuilder, Type};

pub fn color() -> Array {
    let mut array = rgb();
    array.schema_type = [Type::Array, Type::Null].into_iter().collect();
    array
}

pub fn rgb() -> Array {
    let channel = ObjectBuilder::new()
        .schema_type(Type::Integer)
        .minimum(Some(0))
        .maximum(Some(255));
    let mut array = Array::new(channel);
    array.min_items = Some(3);
    array.max_items = Some(3);
    array
}

// Only missing keys use the default. Null must be accepted by the inner type.
pub mod present {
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

// Serde also accepts a single-key object for unit variants. Only strings are on the wire.
pub mod present_enum {
    use serde::de::IntoDeserializer;
    use serde::{Deserialize, Deserializer};

    pub use crate::fields::present::serialize;

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        deserializer: D,
    ) -> Result<Option<T>, D::Error> {
        required(deserializer).map(Some)
    }

    pub fn required<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        deserializer: D,
    ) -> Result<T, D::Error> {
        let value = String::deserialize(deserializer)?;
        T::deserialize(value.into_deserializer())
    }
}
