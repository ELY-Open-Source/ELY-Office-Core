use std::fmt;

use serde::de::{DeserializeOwned, Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Number, Value};

use crate::error::{Code, Failure, Result};

/// JSON in which a repeated member is an error instead of silently winning.
struct Strict(Value);

struct Reader;

impl<'de> Visitor<'de> for Reader {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON")
    }

    fn visit_bool<E>(self, value: bool) -> std::result::Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E>(self, value: i64) -> std::result::Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E>(self, value: u64) -> std::result::Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E: serde::de::Error>(self, value: f64) -> std::result::Result<Value, E> {
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("number"))
    }

    fn visit_str<E>(self, value: &str) -> std::result::Result<Value, E> {
        Ok(value.into())
    }

    fn visit_unit<E>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(Strict(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(items.into())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let mut members = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let Strict(value) = map.next_value()?;
            if members.insert(key, value).is_some() {
                return Err(A::Error::custom("repeated member"));
            }
        }
        Ok(members.into())
    }
}

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(source: D) -> std::result::Result<Self, D::Error> {
        source.deserialize_any(Reader).map(Self)
    }
}

/// Read a versioned file. `kind` names both its version member and the reported file.
pub fn read(bytes: &[u8], kind: &'static str, version: u64) -> Result<Map<String, Value>> {
    let Strict(value) = serde_json::from_slice(bytes).map_err(|error| {
        Failure::argument("InvalidJson")
            .with("file_kind", kind)
            .with("line", error.line())
            .with("column", error.column())
    })?;
    let Value::Object(mut map) = value else {
        return Err(Failure::argument("InvalidFile").with("file_kind", kind));
    };
    match map.remove(kind).as_ref().map(Value::as_u64) {
        Some(Some(found)) if found == version => Ok(map),
        Some(Some(found)) => Err(Failure::new(Code::VersionMismatch, "FileVersion")
            .with("file_kind", kind)
            .with("expected", version)
            .with("actual", found)),
        _ => Err(Failure::argument("MissingVersion").with("file_kind", kind)),
    }
}

/// Convert one already parsed value, refusing unknown or missing members.
pub fn typed<T: DeserializeOwned>(value: Value, kind: &'static str) -> Result<T> {
    serde_json::from_value(value)
        .map_err(|_| Failure::argument("InvalidFile").with("file_kind", kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_repeats_and_syntax_are_told_apart() {
        let reason = |text: &str| read(text.as_bytes(), "trace", 1).unwrap_err();
        let old = reason(r#"{"trace":2,"new":{}}"#);
        assert_eq!(
            (old.code, &old.fields["actual"]),
            (Code::VersionMismatch, &2.into())
        );
        let repeated = reason("{\"trace\":1,\n\"a\":1,\"a\":2}");
        assert_eq!(
            (repeated.reason.as_str(), &repeated.fields["line"]),
            ("InvalidJson", &2.into())
        );
        assert_eq!(reason("[]").reason, "InvalidFile");
        assert_eq!(reason("{}").reason, "MissingVersion");
        assert_eq!(reason(r#"{"trace":"1"}"#).reason, "MissingVersion");
        assert_eq!(reason(r#"{"trace":1} x"#).reason, "InvalidJson");
        assert_eq!(
            read(br#"{"trace":1,"a":[1.5,null]}"#, "trace", 1)
                .unwrap()
                .len(),
            1
        );
    }
}
