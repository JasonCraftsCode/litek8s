//! Reject duplicates before either transport can deserialize into a map.
//! Decoding keys here also catches aliases such as "id" and "\u0069d".
use std::fmt;

use serde::de::{Deserialize, Deserializer, Error, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

pub(crate) fn object(bytes: &[u8]) -> serde_json::Result<Value> {
    let Strict(value) = serde_json::from_slice(bytes)?;
    if !value.is_object() {
        return Err(Error::custom("expected a JSON object"));
    }
    Ok(value)
}

struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_any(StrictVisitor).map(Strict)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON with unique object keys")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if values.contains_key(&key) {
                return Err(Error::custom("duplicate JSON key"));
            }
            values.insert(key, map.next_value::<Strict>()?.0);
        }
        Ok(Value::Object(values))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(Strict(value)) = seq.next_element()? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }
}

#[test]
fn nested_duplicate_and_trailing_values_fail() {
    assert!(object(br#"{"a":[{"id":1,"\u0069d":2}]}"#).is_err());
    assert!(object(br#"{"k":0}{}"#).is_err());
    assert!(object(b"[]").is_err());
    let raw = br#"{"a":[null,false,-1,2,0.25,"value",{"id":2}]}"#;
    assert_eq!(
        object(raw).unwrap(),
        serde_json::from_slice::<Value>(raw).unwrap()
    );
}
