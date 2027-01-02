use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::error::{Failure, Result};
use crate::strict;

pub const VERSION: u64 = 1;
pub const KIND: &str = "manifest";

/// Where an action applies. Indexes and byte ranges always refer to the opened source.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Target {
    Bookmark {
        bookmark: String,
    },
    Cell {
        sheet: String,
        cell: String,
    },
    Object {
        object: usize,
        #[serde(default)]
        path: Vec<Step>,
        bytes: Option<[usize; 2]>,
    },
}

/// From a table to one block in one of its cells. Reports name the same steps.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub cell: String,
    pub block: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Input {
    Blank(()),
    Boolean(bool),
    Number(f64),
    Text(String),
    Formula { formula: String },
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Format {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub font: Option<String>,
    pub size_pt: Option<f64>,
    pub color: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    ReplaceText {
        target: Target,
        from: Option<String>,
        to: String,
    },
    FormatText {
        target: Target,
        format: Format,
    },
    InsertParagraph {
        before: Option<usize>,
        #[serde(default)]
        path: Vec<Step>,
        text: String,
    },
    RemoveObject {
        object: usize,
        #[serde(default)]
        path: Vec<Step>,
    },
    ProtectPart {
        object: usize,
        #[serde(default)]
        path: Vec<Step>,
        protect: bool,
    },
    SetCell {
        sheet: String,
        cell: String,
        value: Input,
    },
    SetRange {
        sheet: String,
        range: String,
        values: Vec<Vec<Input>>,
    },
    SetNumberFormat {
        sheet: String,
        range: String,
        code: Option<String>,
    },
    AddSheet {
        name: String,
    },
    RenameSheet {
        sheet: String,
        name: String,
    },
    MoveSheet {
        sheet: String,
        to: usize,
    },
    SetNotes {
        slide: usize,
        text: String,
    },
    HideSlide {
        slide: usize,
        hidden: bool,
    },
    MoveSlide {
        slide: usize,
        to: usize,
    },
    RemoveSlide {
        slide: usize,
    },
    SaveCopy {
        file: String,
    },
    ExportPdf {
        file: String,
        #[serde(default)]
        allow_unprotected: bool,
    },
}

impl Operation {
    pub fn file(&self) -> Option<&str> {
        match self {
            Self::SaveCopy { file } | Self::ExportPdf { file, .. } => Some(file),
            _ => None,
        }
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
            let operation = serde_json::from_value(Value::Object(map))
                .map_err(|_| invalid(raw, "InvalidAction"))?;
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
    fn cell_values_keep_their_type() {
        let actions = json!([{"id": 1, "op": "set_range", "sheet": "S", "range": "A1:E1",
            "values": [[null, true, 2, "2", {"formula": "=A1"}]]}]);
        let manifest = read(actions).unwrap();
        let Operation::SetRange { values, .. } = &manifest.actions[0].operation else {
            panic!("operation");
        };
        assert!(matches!(
            values[0].as_slice(),
            [Input::Blank(()), Input::Boolean(true), Input::Number(2.), Input::Text(t), Input::Formula { .. }]
                if t == "2"
        ));
    }
}
