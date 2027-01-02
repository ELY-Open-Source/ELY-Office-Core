//! Generated and damaged files and arguments for the parsers of this program.
#[allow(dead_code)]
#[path = "../../eoc/tests/robust/rng.rs"]
mod rng;

use std::ffi::OsString;

use rng::Rng;
use serde_json::{Map, Value, json};

use crate::args::{COMMANDS, Request, parse, ranges};
use crate::manifest::Manifest;
use crate::playback::Script;
use crate::strict;

fn seeds() -> u64 {
    std::env::var("EOC_ROBUST_CASES").map_or(300, |value| value.parse().unwrap())
}

fn check(label: &str, run: impl Fn(&mut Rng)) {
    for seed in 0..seeds() {
        eprintln!("{label} seed {seed}");
        run(&mut Rng::new(rng::mix(seed, label)));
    }
}

fn value(rng: &mut Rng, depth: usize) -> Value {
    match rng.below(if depth == 0 { 5 } else { 7 }) {
        0 => Value::Null,
        1 => rng.one_in(2).into(),
        2 => rng.next().into(),
        3 => (rng.between(-1_000_000, 1_000_000) as f64 / 64.0).into(),
        4 => rng.text().into(),
        5 => (0..rng.below(4)).map(|_| value(rng, depth - 1)).collect(),
        _ => (0..rng.below(4))
            .map(|_| (rng.text(), value(rng, depth - 1)))
            .collect::<Map<_, _>>()
            .into(),
    }
}

fn damage(rng: &mut Rng, text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    for _ in 0..1 + rng.below(3) {
        let at = rng.below(bytes.len());
        match rng.below(4) {
            0 => bytes.truncate(at.max(1)),
            1 => bytes[at] = rng.next() as u8,
            2 => bytes.insert(at, *b"{}[],:\"\\0-e".get(rng.below(11)).unwrap()),
            _ => {
                let end = (at + 1 + rng.below(8)).min(bytes.len());
                let part = bytes[at..end].to_vec();
                bytes.splice(at..at, part);
            }
        }
    }
    bytes
}

fn action(rng: &mut Rng, id: u64) -> Value {
    let index = rng.below(100);
    let text = rng.text();
    let mut out = match rng.below(12) {
        0 => json!({"op": "replace_text", "target": {"bookmark": text}, "to": rng.text()}),
        1 => json!({"op": "format_text", "target": {"object": index, "bytes": [0, index]},
            "format": {"bold": true, "size_pt": 11.5, "color": "1F4E79"}}),
        2 => json!({"op": "insert_paragraph", "before": index, "text": text}),
        3 => json!({"op": "remove_object", "object": index,
            "path": [{"cell": "B2", "block": index}]}),
        4 => json!({"op": "set_cell", "sheet": text, "cell": "B2", "value": {"formula": "=A1"}}),
        5 => json!({"op": "set_range", "sheet": text, "range": "A1:B1", "values": [[null, 2.5]]}),
        6 => json!({"op": "move_slide", "slide": index, "to": 0}),
        7 => json!({"op": "save_copy", "file": text}),
        8 => json!({"op": "sort_rows", "sheet": text, "range": [index, 0, 2, 1],
            "keys": [{"column": index, "descending": rng.one_in(2)}]}),
        9 => json!({"op": "insert_comment", "target": {"slide": index, "x_emu": 1, "y_emu": -1},
            "author": text, "created_unix_ms": index, "text": rng.text()}),
        10 => json!({"op": "set_transition", "slide": index,
            "transition": {"effect": {"kind": "morph", "mode": "word"}}}),
        _ => json!({"op": "hide_slide", "slide": index, "hidden": rng.one_in(2)}),
    };
    out["id"] = id.into();
    out
}

#[test]
fn strict_json_keeps_every_member_and_refuses_a_repeated_one() {
    check("strict", |rng| {
        let members: Map<_, _> = (0..rng.below(5))
            .map(|n| (format!("{n}{}", rng.text()), value(rng, 4)))
            .collect();
        let mut file = members.clone();
        file.insert("trace".into(), 1.into());
        let text = Value::Object(file).to_string();
        assert_eq!(strict::read(text.as_bytes(), "trace", 1).unwrap(), members);
        let (name, _) = members
            .iter()
            .next()
            .map_or(("trace", None), |(name, value)| {
                (name.as_str(), Some(value))
            });
        let repeated = format!(
            "{},{}:0}}",
            text.strip_suffix('}').unwrap(),
            Value::from(name)
        );
        let error = strict::read(repeated.as_bytes(), "trace", 1).unwrap_err();
        assert_eq!(error.reason, "InvalidJson");
        let _ = strict::read(&damage(rng, &text), "trace", 1);
    });
}

#[test]
fn a_manifest_keeps_its_actions_and_names_the_first_bad_one() {
    check("manifest", |rng| {
        let count = 1 + rng.below(6);
        let mut actions: Vec<_> = (0..count).map(|id| action(rng, id as u64)).collect();
        let write = |actions: &[Value]| {
            json!({"manifest": 1, "source_sha256": "0Af9".repeat(16),
                "expected_revision": 7, "actions": actions})
            .to_string()
        };
        let text = write(&actions);
        let read = Manifest::read(text.as_bytes()).unwrap();
        assert_eq!(read.actions.len(), count);
        for (index, (action, source)) in read.actions.iter().zip(&actions).enumerate() {
            assert_eq!((action.index, action.id), (index, index as u64));
            assert_eq!(source["op"], action.name);
            assert!(
                action
                    .place
                    .iter()
                    .all(|(key, value)| source[key] == *value)
            );
        }
        let _ = Manifest::read(&damage(rng, &text));
        let bad = rng.below(count);
        for action in &mut actions[bad..] {
            action["new"] = 1.into();
        }
        let error = Manifest::read(write(&actions).as_bytes()).err().unwrap();
        assert_eq!(error.reason, "InvalidAction");
        assert_eq!(error.fields["action"]["index"], bad);
    });
}

#[test]
fn a_script_is_read_when_its_times_are_in_order() {
    check("script", |rng| {
        let mut times = |count: usize| -> Vec<u64> {
            let mut times: Vec<_> = (0..count).map(|_| rng.next() % 50).collect();
            if !rng.one_in(3) {
                times.sort_unstable();
            }
            times
        };
        let (events, samples) = (times(4), times(3));
        let ordered = events.is_sorted() && samples.windows(2).all(|pair| pair[0] < pair[1]);
        let inputs = [
            json!({"do": "advance"}),
            json!({"do": "jump", "slide": 2}),
            json!({"do": "bookmark", "object": 1, "name": rng.text()}),
            json!({"do": "black", "on": true}),
        ];
        let events: Vec<_> = events
            .iter()
            .map(|&at| {
                let mut event = inputs[rng.below(inputs.len())].clone();
                event["at_ms"] = at.into();
                event
            })
            .collect();
        let text = json!({"script": 1, "start": {"slide": 1}, "events": events,
            "samples": samples})
        .to_string();
        let error = Script::read(text.as_bytes())
            .err()
            .map(|error| error.reason);
        assert_eq!(error.as_deref(), (!ordered).then_some("InvalidTime"));
        let _ = Script::read(&damage(rng, &text));
    });
}

#[test]
fn arguments_never_panic_and_ranges_are_read_as_written() {
    check("arguments", |rng| {
        let written: Vec<_> = (0..1 + rng.below(4))
            .map(|_| {
                let first = 1 + rng.below(1000) as u32;
                first..=first + rng.below(9) as u32
            })
            .collect();
        let text = written
            .iter()
            .map(|range| match (range.start(), range.end()) {
                (first, last) if first == last && rng.one_in(2) => first.to_string(),
                (first, last) => format!("{first}-{last}"),
            })
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(ranges(&text).as_ref(), Some(&written));
        if let Some(found) = ranges(&String::from_utf8_lossy(&damage(rng, &text))) {
            assert!(
                found
                    .iter()
                    .all(|range| *range.start() > 0 && !range.is_empty())
            );
        }
        let command = &COMMANDS[rng.below(COMMANDS.len())];
        let options: Vec<_> = command.options().map(|option| option.name).collect();
        let args: Vec<OsString> = std::iter::once(command.name.into())
            .chain((0..rng.below(8)).map(|_| match rng.below(5) {
                0 => "--".into(),
                1 => format!("-{}", rng.text()).into(),
                2 | 3 if !options.is_empty() => options[rng.below(options.len())].into(),
                _ => rng.text().into(),
            }))
            .collect();
        if let Ok(Request::Run(read)) = parse(args.clone()) {
            assert!(read.inputs.iter().all(|input| args.contains(input)));
        }
    });
}
