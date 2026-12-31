//! The same task through the SDK and through the command line, from tests/fixtures/entries.

use serde_json::{Value, json};

use crate::common::{Folder, eoc, fixtures, fonts, sha256};
use crate::sdk;

fn values(text: &str) -> Value {
    let cell = |text: &str| match text.parse::<f64>() {
        Ok(number) => json!(number),
        Err(_) if text.starts_with('=') => json!({ "formula": text }),
        Err(_) => json!(text),
    };
    text.split(';')
        .map(|row| row.split('|').map(cell).collect::<Value>())
        .collect()
}

/// Run one case of the table through the binary and report it the way the SDK client does.
fn command_line(case: &str, folder: &Folder) -> String {
    let entries = fixtures().join("entries");
    let table = std::fs::read_to_string(entries.join("actions.tsv")).unwrap();
    let rows: Vec<Vec<&str>> = table
        .lines()
        .skip(1)
        .map(|line| line.split('\t').collect())
        .filter(|row: &Vec<_>| row[0] == case)
        .collect();
    let source = entries.join(rows[0][1]).to_str().unwrap().to_owned();
    let out = folder.0.to_str().unwrap().to_owned();
    let mut args: Vec<String> = Vec::new();
    let mut manifest = None;
    if rows[0][4] == "convert" {
        let target = rows[0][5].rsplit('.').next().unwrap();
        args.extend(["convert", &source, "--to", target, "--out-dir", &out].map(String::from));
    } else {
        let actions: Vec<_> = rows
            .iter()
            .map(|row| {
                let (id, op, target): (u64, _, _) = (row[3].parse().unwrap(), row[4], row[5]);
                match op {
                    "replace_text" => json!({
                        "id": id, "op": op,
                        "target": { "bookmark": target },
                        "from": row[6], "to": row[7],
                    }),
                    "set_range" => {
                        let (sheet, range) = target.split_once('!').unwrap();
                        json!({
                            "id": id, "op": op, "sheet": sheet, "range": range,
                            "values": values(row[7]),
                        })
                    }
                    _ => json!({ "id": id, "op": op, "file": target }),
                }
            })
            .collect();
        let text = json!({
            "manifest": 1,
            "source_sha256": sha256(&std::fs::read(&source).unwrap()),
            "expected_revision": rows[0][2].parse::<u64>().unwrap(),
            "actions": actions,
        });
        manifest = Some(text.to_string());
        args.extend(["edit", &source, "--manifest", "-", "--out-dir", &out].map(String::from));
        args.extend(fonts());
        args.extend(["--now", "2026-01-02T00:00:00", "--seed", "1"].map(String::from));
    }
    let run = eoc(&args, manifest.as_ref().map(|text| text.as_bytes()));
    if run.exit == 0 {
        let revision = &run.body["result"]["revision"]["current"];
        return format!("Ok\t-\t{}", revision.as_u64().unwrap_or(0));
    }
    let error = &run.body["error"];
    assert_eq!(error["commit"], "none");
    // A conversion is a single action, and a refused batch leaves the opened revision in place.
    let action = error["action"]["id"].as_u64().unwrap_or(1);
    format!("{}\t{action}\t0", error["code"].as_str().unwrap())
}

#[test]
fn sdk_and_command_line_agree_on_every_shared_case() {
    let entries = fixtures().join("entries");
    let table = std::fs::read_to_string(entries.join("results.tsv")).unwrap();
    let mut cases = 0;
    for record in table.lines().skip(1) {
        let (case, expected) = record.split_once('\t').unwrap();
        let (expected, files) = expected.rsplit_once('\t').unwrap();
        let files: Vec<_> = files.split('|').filter(|name| *name != "-").collect();
        let before = std::fs::read(entries.join("order.docx")).unwrap();
        let left = Folder::new(&format!("sdk-{case}"));
        let right = Folder::new(&format!("cli-{case}"));
        let fonts = fixtures().join("fonts");
        assert_eq!(
            sdk::run(&entries, case, &fonts, &left.0).unwrap(),
            expected,
            "{case}"
        );
        assert_eq!(command_line(case, &right), expected, "{case}");
        assert_eq!(left.files(), files, "{case}");
        assert_eq!(right.files(), files, "{case}");
        for name in files {
            let read = |folder: &Folder| std::fs::read(folder.0.join(name)).unwrap();
            assert!(read(&left) == read(&right), "{case} {name}");
        }
        assert_eq!(std::fs::read(entries.join("order.docx")).unwrap(), before);
        cases += 1;
    }
    assert_eq!(cases, 6);
}
