use std::collections::BTreeSet;

use eoc::desk::form;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::error::{Failure, Result};
use crate::strict;

pub const VERSION: u64 = 1;
pub const KIND: &str = "manifest";

/// An edit of the document. Object numbers and byte ranges always refer to the opened source.
#[derive(Clone, Debug)]
pub struct Edit {
    pub name: String,
    pub fields: Vec<(String, form::Value)>,
}

impl Edit {
    /// Whether it formats text with a font, whose letters then have to be looked up.
    pub fn names_font(&self) -> bool {
        let font = |fields: &[(String, form::Value)]| {
            fields
                .iter()
                .any(|(name, value)| name == "font" && *value != form::Value::Nothing)
        };
        self.name == "format_text"
            && self.fields.iter().any(|(name, value)| {
                name == "format" && matches!(value, form::Value::Record(format) if font(format))
            })
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Output {
    SaveCopy {
        file: String,
    },
    ExportPdf {
        file: String,
        #[serde(default)]
        allow_unprotected: bool,
    },
}

#[derive(Clone, Debug)]
pub enum Operation {
    Edit(Edit),
    Output(Output),
}

fn field(value: Value) -> Option<form::Value> {
    Some(match value {
        Value::Null => form::Value::Nothing,
        Value::Bool(value) => form::Value::Boolean(value),
        Value::Number(number) => match (number.as_i64(), number.as_u64()) {
            (Some(number), _) => form::Value::Whole(number.into()),
            (_, Some(number)) => form::Value::Whole(number.into()),
            _ => form::Value::Number(number.as_f64()?),
        },
        Value::String(text) => form::Value::Text(text),
        Value::Array(items) => {
            form::Value::List(items.into_iter().map(field).collect::<Option<_>>()?)
        }
        Value::Object(map) => form::Value::Record(fields(map)?),
    })
}

fn fields(map: Map<String, Value>) -> Option<Vec<(String, form::Value)>> {
    map.into_iter()
        .map(|(name, value)| Some((name, field(value)?)))
        .collect()
}

impl Operation {
    fn read(name: &str, mut map: Map<String, Value>) -> Option<Self> {
        if matches!(name, "save_copy" | "export_pdf") {
            return serde_json::from_value(map.into()).ok().map(Self::Output);
        }
        map.remove("op");
        let fields = fields(map)?;
        form::check(name, &fields).ok()?;
        Some(Self::Edit(Edit {
            name: name.to_owned(),
            fields,
        }))
    }

    pub fn is_output(&self) -> bool {
        matches!(self, Self::Output(_))
    }
}

#[derive(Clone, Debug)]
pub struct Action {
    pub index: usize,
    pub id: u64,
    pub name: String,
    /// The members that say where the action applies, repeated as written in failures.
    pub place: Map<String, Value>,
    pub operation: Operation,
}

impl Action {
    /// Name the action in a failure, unless an earlier step already did.
    pub fn blame(&self, failure: Failure) -> Failure {
        if failure.fields.contains_key("action") {
            return failure;
        }
        let mut action = self.place.clone();
        action.insert("index".into(), self.index.into());
        action.insert("id".into(), self.id.into());
        action.insert("op".into(), self.name.as_str().into());
        failure.with("action", action)
    }
}

pub struct Manifest {
    pub source_sha256: String,
    pub expected_revision: u64,
    pub actions: Vec<Action>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    source_sha256: String,
    expected_revision: u64,
    actions: Vec<Value>,
}

/// Parse a list of actions, reporting the first one that does not fit the schema.
pub fn actions(values: Vec<Value>, kind: &'static str) -> Result<Vec<Action>> {
    let mut ids = BTreeSet::new();
    values
        .into_iter()
        .enumerate()
        .map(|(index, value)| {
            let invalid = |id: Value, reason: &str| {
                Failure::argument(reason)
                    .with("file_kind", kind)
                    .with("action", json!({ "index": index, "id": id }))
            };
            let Value::Object(mut map) = value else {
                return Err(invalid(Value::Null, "InvalidAction"));
            };
            let raw = map.remove("id").unwrap_or_default();
            let id = raw
                .as_u64()
                .ok_or_else(|| invalid(raw.clone(), "InvalidAction"))?;
            if !ids.insert(id) {
                return Err(invalid(raw, "RepeatedAction"));
            }
            let name = map
                .get("op")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let members = [
                "target", "sheet", "cell", "range", "slide", "object", "path", "file",
            ];
            let place = map
                .iter()
                .filter(|(key, _)| members.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            // A key comes from an option. What stands here is not repeated.
            if map.contains_key("key") {
                return Err(invalid(raw, "KeyInFile").with("field", "key"));
            }
            let operation =
                Operation::read(&name, map).ok_or_else(|| invalid(raw, "InvalidAction"))?;
            Ok(Action {
                index,
                id,
                name,
                place,
                operation,
            })
        })
        .collect()
}

impl Manifest {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let map: Map<_, _> = strict::read(bytes, KIND, VERSION)?;
        let header: Header = strict::typed(map.into(), KIND)?;
        if header.source_sha256.len() != 64
            || !header.source_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Failure::argument("InvalidFingerprint").with("file_kind", KIND));
        }
        if header.actions.is_empty() {
            return Err(Failure::argument("NoActions").with("file_kind", KIND));
        }
        Ok(Self {
            source_sha256: header.source_sha256.to_ascii_lowercase(),
            expected_revision: header.expected_revision,
            actions: actions(header.actions, KIND)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(actions: Value) -> Result<Manifest> {
        let text = json!({
            "manifest": 1, "source_sha256": "0".repeat(64),
            "expected_revision": 0, "actions": actions,
        });
        Manifest::read(text.to_string().as_bytes())
    }

    #[test]
    fn the_first_action_outside_the_schema_is_named() {
        let good = json!({"id": 1, "op": "save_copy", "file": "a.docx"});
        for (bad, reason) in [
            (
                json!({"id": 2, "op": "save_copy", "file": "b.docx", "mode": 1}),
                "InvalidAction",
            ),
            (json!({"id": 2, "op": "erase"}), "InvalidAction"),
            (
                json!({"id": 1, "op": "save_copy", "file": "b.docx"}),
                "RepeatedAction",
            ),
            (
                json!({"op": "save_copy", "file": "b.docx"}),
                "InvalidAction",
            ),
            (
                json!({"id": 2, "op": "set_cell", "sheet": "S", "cell": "A1"}),
                "InvalidAction",
            ),
            (
                json!({"id": 2, "op": "replace_text", "to": "", "target": {"object": 1, "cell": "A1"}}),
                "InvalidAction",
            ),
        ] {
            let error = read(json!([good, bad, {"op": 3}])).err().unwrap();
            assert_eq!(error.reason, reason, "{bad}");
            assert_eq!(error.fields["action"]["index"], 1);
        }
        assert_eq!(read(json!([])).err().unwrap().reason, "NoActions");
        assert_eq!(read(json!([good])).unwrap().actions.len(), 1);
    }

    #[test]
    fn a_key_is_refused_by_name_and_not_repeated() {
        for (op, place) in [
            ("protect_sheet", json!({"sheet": "S"})),
            ("protect_structure", json!({})),
            ("protect_part", json!({"object": 1})),
        ] {
            let mut action = json!({"id": 1, "op": op, "protect": false});
            for (name, value) in place.as_object().unwrap() {
                action[name] = value.clone();
            }
            assert_eq!(read(json!([action])).unwrap().actions.len(), 1, "{op}");
            for key in [
                json!("Test-only"),
                json!({"text": "Test-only"}),
                json!(null),
            ] {
                action["key"] = key;
                let error = read(json!([action])).err().unwrap();
                assert_eq!(error.reason, "KeyInFile");
                assert_eq!(error.fields["field"], "key");
                assert!(!format!("{:?}", error.fields).contains("Test-only"));
            }
        }
    }

    #[test]
    fn cell_values_keep_their_type() {
        let actions = json!([{"id": 1, "op": "set_range", "sheet": "S", "range": "A1:E1",
            "values": [[null, true, 2, "2", {"formula": "=A1"}]]}]);
        let manifest = read(actions).unwrap();
        let Operation::Edit(edit) = &manifest.actions[0].operation else {
            panic!("operation");
        };
        let formula = ("formula".to_owned(), form::Value::Text("=A1".into()));
        let row = form::Value::List(vec![
            form::Value::Nothing,
            form::Value::Boolean(true),
            form::Value::Whole(2),
            form::Value::Text("2".into()),
            form::Value::Record(vec![formula]),
        ]);
        let values = ("values".to_owned(), form::Value::List(vec![row]));
        assert!(edit.fields.contains(&values), "{edit:?}");
    }
}
