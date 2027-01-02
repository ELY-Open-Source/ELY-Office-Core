use std::io::{Cursor, Write};

use eoc::model::{
    AnimationEffect, BoxFont, Drawing, DrawingStyle, Fill, ModelError, Shape, ShowSetup,
    SlideAnimation, SlideId, SlideSize, SlideTransition, Transaction, TransitionEffect,
};
use eoc::{Conformance, FileFormat, SaveTarget, Session};
use serde_json::{Value, json};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::common::{Folder, Run, eoc, fixtures, fonts, sha256};

const INCH: u64 = 914_400;

fn entry(name: &str) -> String {
    let path = fixtures().join("entries").join(name);
    path.to_str().unwrap().to_owned()
}

fn manifest(source: &str, actions: Value) -> Vec<u8> {
    let bytes = std::fs::read(source).unwrap();
    json!({
        "manifest": 1, "source_sha256": sha256(&bytes), "expected_revision": 0,
        "actions": actions,
    })
    .to_string()
    .into_bytes()
}

fn edit(source: &str, out: &str, actions: Value) -> Run {
    let input = manifest(source, actions);
    eoc(
        &["edit", source, "--manifest", "-", "--out", out],
        Some(&input),
    )
}

fn failed(run: &Run, exit: i32, code: &str, reason: &str) {
    let error = &run.body["error"];
    assert_eq!(run.exit, exit, "{}", run.body);
    assert_eq!(
        (&error["code"], &error["reason"]),
        (&json!(code), &json!(reason))
    );
    assert_eq!(run.body["status"], "error");
    let key = error["message"].as_str().unwrap();
    assert!(
        run.errors.lines().any(|line| line.starts_with(key)),
        "{}",
        run.errors
    );
}

/// Two slides. A red square fades in on the first click and the second slide fades in.
fn deck() -> Vec<u8> {
    deck_with(|_, _| Ok(()))
}

fn deck_with(
    change: impl FnOnce(&mut Transaction<'_>, SlideId) -> Result<(), ModelError>,
) -> Vec<u8> {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let document = session.document(id).unwrap();
    let snapshot = document.snapshot().unwrap();
    let first = snapshot.model().slides()[0];
    let snapshot = document
        .edit(snapshot.version(), |tx| {
            tx.set_slide_size(SlideSize {
                width_emu: 4 * INCH,
                height_emu: 2 * INCH,
            })?;
            let second = tx.insert_slide(1)?;
            for (slide, rgba) in [(first, [255, 0, 0, 255]), (second, [0, 0, 255, 255])] {
                let square = tx.insert_on_slide(
                    slide,
                    Drawing {
                        left_emu: INCH as i64,
                        top_emu: 0,
                        width_emu: INCH,
                        height_emu: INCH,
                        shape: Shape::Rectangle,
                    },
                )?;
                tx.set_drawing_style(
                    square,
                    DrawingStyle {
                        fill: Some(Fill::Solid(rgba)),
                        ..DrawingStyle::default()
                    },
                )?;
                if slide == first {
                    let mut fade = SlideAnimation::new(square, AnimationEffect::FadeIn);
                    fade.duration_ms = 1000;
                    tx.insert_animation(slide, 0, fade)?;
                }
            }
            tx.set_slide_transition(
                second,
                SlideTransition {
                    effect: TransitionEffect::FadeSmoothly,
                    duration_ms: Some(400),
                    ..SlideTransition::default()
                },
            )?;
            change(tx, second)
        })
        .unwrap();
    session.encode(&snapshot, SaveTarget::NewFile).unwrap()
}

/// The centre pixel of the square in a 96 by 48 picture of the deck.
fn square(folder: &Folder, name: &str) -> [u8; 4] {
    let bytes = std::fs::read(folder.0.join(name)).unwrap();
    let page = eoc::render::decode_image(&bytes, 0).unwrap().page;
    assert_eq!((page.width, page.height), (96, 48));
    let at = (12 * 96 + 36) * 4;
    page.rgba[at..at + 4].try_into().unwrap()
}

#[test]
fn inspect_reads_files_and_standard_input_alike() {
    let source = entry("order.docx");
    let bytes = std::fs::read(&source).unwrap();
    let file = eoc(&["inspect", &source, "--objects"], None);
    let piped = eoc(&["inspect", "-", "--objects"], Some(&bytes));
    assert_eq!((file.exit, piped.exit), (0, 0));
    assert_eq!(file.body, piped.body);
    let result = &file.body["result"];
    assert_eq!(result["source"]["sha256"], sha256(&bytes));
    assert_eq!(result["document"]["revision"], 0);
    assert_eq!(
        result["objects"][0]["bookmarks"][0],
        json!({ "name": "OrderNo", "bytes": [13, 17] })
    );
    assert!(!file.body.to_string().contains("R-17"));
    assert!(
        eoc(&["inspect", &source, "--text"], None)
            .body
            .to_string()
            .contains("R-17")
    );
}

#[test]
fn bad_input_has_a_stable_code_and_writes_nothing() {
    let folder = Folder::new("bad");
    let source = entry("order.docx");
    let broken = folder.put("broken.docx", &std::fs::read(&source).unwrap()[..900]);
    failed(
        &eoc(&["inspect", &broken], None),
        11,
        "Corrupt",
        "InvalidPackage",
    );
    failed(
        &eoc(&["inspect", "-"], Some(b"")),
        2,
        "InvalidArgument",
        "EmptyInput",
    );
    failed(
        &eoc(&["inspect", "-"], Some(b"PK\x03\x04")),
        11,
        "Corrupt",
        "InvalidPackage",
    );
    failed(
        &eoc(&["inspect", &folder.path("none.docx")], None),
        26,
        "IoError",
        "NotFound",
    );
    failed(
        &eoc(&["inspect", &source, "--password=1"], None),
        2,
        "InvalidArgument",
        "UnknownOption",
    );
    let twice = ["edit", "-", "--manifest", "-", "--out", "a.docx"];
    failed(
        &eoc(&twice, Some(b"")),
        2,
        "InvalidArgument",
        "StdinClaimedTwice",
    );

    let out = folder.path("new.docx");
    let apply = |text: &[u8]| {
        eoc(
            &["edit", &source, "--manifest", "-", "--out", &out],
            Some(text),
        )
    };
    let syntax = apply(b"{\n  \"manifest\": 1,\n  oops }");
    failed(&syntax, 2, "InvalidArgument", "InvalidJson");
    assert_eq!(syntax.body["error"]["line"], 3);
    failed(
        &apply(br#"{"manifest": 2}"#),
        20,
        "VersionMismatch",
        "FileVersion",
    );
    let other = json!({
        "manifest": 1, "source_sha256": "0".repeat(64), "expected_revision": 0,
        "actions": [{ "id": 1, "op": "remove_object", "object": 1 }],
    });
    failed(
        &apply(other.to_string().as_bytes()),
        17,
        "Conflict",
        "SourceFingerprint",
    );
    assert_eq!(folder.files(), ["broken.docx"]);
}

#[test]
fn a_batch_names_its_first_failing_action_and_leaves_nothing() {
    let folder = Folder::new("batch");
    let source = entry("region.xlsx");
    let out = folder.path("new.xlsx");
    let set = |id: u64, cell: &str, value: Value| json!({ "id": id, "op": "set_cell", "sheet": "Data", "cell": cell, "value": value });
    for (bad, reason) in [
        (set(2, "ZZZZ1", json!(1)), "InvalidCellRange"),
        (set(2, "A1", json!({ "formula": "=1+" })), "InvalidFormula"),
        (
            json!({ "id": 2, "op": "add_sheet", "name": "data" }),
            "NameConflict",
        ),
        (
            json!({ "id": 2, "op": "remove_object", "object": 9 }),
            "MissingObject",
        ),
        (json!({ "id": 2, "op": "erase" }), "InvalidAction"),
    ] {
        let list = json!([set(1, "A1", json!(5)), bad, set(3, "Q", json!(1))]);
        let run = edit(&source, &out, list);
        failed(&run, 2, "InvalidArgument", reason);
        assert_eq!(run.body["error"]["action"]["id"], 2, "{reason}");
        assert_eq!(run.body["error"]["action"]["index"], 1);
        assert_eq!(run.body["error"]["commit"], "none");
    }
    // The last output of a batch collides after every other step has succeeded.
    let kept = folder.put("second.xlsx", b"mine");
    let list = json!([
        set(1, "A1", json!(5)),
        { "id": 2, "op": "save_copy", "file": "first.xlsx" },
        { "id": 3, "op": "save_copy", "file": "second.xlsx" },
    ]);
    let directory = folder.0.to_str().unwrap();
    let args = ["edit", &source, "--manifest", "-", "--out-dir", directory];
    failed(
        &eoc(&args, Some(&manifest(&source, list))),
        17,
        "Conflict",
        "OutputExists",
    );
    assert_eq!(folder.files(), ["second.xlsx"]);
    assert_eq!(std::fs::read(kept).unwrap(), b"mine");
}

#[test]
fn a_manifest_takes_the_operations_of_the_desk() {
    let folder = Folder::new("desk");
    let (source, out) = (entry("region.xlsx"), folder.path("new.xlsx"));
    let run = edit(
        &source,
        &out,
        json!([
            { "id": 1, "op": "merge_cells", "sheet": "Data", "range": "H1:I2" },
            { "id": 2, "op": "copy_sheet", "sheet": "Data", "name": "Again" },
            { "id": 3, "op": "copy_range", "source": { "sheet": "Data", "range": "A1:B1" },
                "to": { "sheet": "Again", "cell": [9, 0] } },
            { "id": 4, "op": "set_sheet_visibility", "sheet": "Again", "visibility": "hidden" },
        ]),
    );
    assert_eq!(run.exit, 0, "{}", run.body);
    assert_eq!(run.body["result"]["revision"]["current"], 1);
    let wrong =
        json!([{ "id": 1, "op": "merge_cells", "sheet": "Data", "range": "H1:I2", "to": 1 }]);
    let other = folder.path("other.xlsx");
    failed(
        &edit(&source, &other, wrong),
        2,
        "InvalidArgument",
        "InvalidAction",
    );
    assert_eq!(folder.files(), ["new.xlsx"]);
}

#[test]
fn an_edited_region_is_calculated_and_compares_cell_by_cell() {
    let folder = Folder::new("region");
    let source = entry("region.xlsx");
    let out = folder.path("new.xlsx");
    let run = edit(
        &source,
        &out,
        json!([
            { "id": 1, "op": "set_range", "sheet": "Data", "range": "A1:B2", "values": [[4, 5], [6, 7]] },
            { "id": 2, "op": "add_sheet", "name": "形式" },
            { "id": 3, "op": "set_cell", "sheet": "形式", "cell": "A1", "value": { "formula": "=Data!C1+1" } },
        ]),
    );
    assert_eq!(run.exit, 0, "{}", run.body);
    assert_eq!(
        run.body["result"]["revision"],
        json!({ "expected": 0, "current": 1, "saved": 0 })
    );
    let same = eoc(&["compare", &out, &out], None);
    assert_eq!(
        (same.exit, &same.body["result"]["equal"]),
        (0, &json!(true))
    );
    let diff = eoc(&["compare", &source, &out, "--limit", "2"], None);
    assert_eq!(diff.exit, 1);
    assert_eq!(
        diff.body["result"]["differences"].as_array().unwrap().len(),
        2
    );
    // Four inputs, the two results that depend on them and the new sheet.
    assert_eq!(diff.body["result"]["total"], 7, "{}", diff.body);
    let csv = |sheet: &str, name: &str| {
        let path = folder.path(name);
        let run = eoc(
            &[
                "convert", &out, "--to", "csv", "--sheet", sheet, "--out", &path,
            ],
            None,
        );
        assert_eq!(run.exit, 0, "{}", run.body);
        std::fs::read_to_string(path).unwrap()
    };
    assert_eq!(csv("Data", "a.csv"), "4,5,20\r\n6,7,42\r\n3,30,90\r\n");
    assert_eq!(csv("形式", "b.csv"), "21\r\n");
    let need = eoc(
        &[
            "convert",
            &out,
            "--to",
            "csv",
            "--out",
            &folder.path("c.csv"),
        ],
        None,
    );
    failed(&need, 2, "InvalidArgument", "SheetRequired");
    let again = eoc(
        &[
            "recalc",
            &out,
            "--mode",
            "rebuild",
            "--out",
            &folder.path("d.xlsx"),
        ],
        None,
    );
    assert_eq!(again.body["result"]["calculation"]["evaluated"], 4);
    assert_eq!(
        eoc(&["compare", &out, &folder.path("d.xlsx")], None).exit,
        0
    );
    let imported = eoc(
        &[
            "convert",
            "-",
            "--input-type",
            "csv",
            "--to",
            "xlsx",
            "--out",
            &folder.path("e.xlsx"),
        ],
        Some(b"1,2\r\n3,4\r\n"),
    );
    assert_eq!(imported.exit, 0, "{}", imported.body);
}

#[test]
fn losses_are_refused_until_their_exact_list_is_confirmed() {
    let folder = Folder::new("loss");
    let source = entry("order.docx");
    let out = folder.path("order.odt");
    let run = eoc(&["convert", &source, "--to", "odt", "--out", &out], None);
    failed(&run, 22, "LossySave", "ConfirmationRequired");
    assert!(folder.files().is_empty());
    let plan = run.body["error"]["plan"].as_str().unwrap();
    let wrong = "0".repeat(64);
    let confirm = |plan: &str| {
        let args = [
            "convert",
            &source,
            "--to",
            "odt",
            "--out",
            &out,
            "--confirm-loss",
            plan,
        ];
        eoc(&args, None)
    };
    failed(&confirm(&wrong), 22, "LossySave", "DifferentLosses");
    assert_eq!(confirm(plan).exit, 0);
    failed(&confirm(plan), 17, "Conflict", "OutputExists");
    assert_eq!(folder.files(), ["order.odt"]);

    let directory = folder.0.to_str().unwrap();
    let region = entry("region.xlsx");
    let batch = [
        "convert",
        &source,
        &region,
        "--to",
        "ods",
        "--out-dir",
        directory,
    ];
    let run = eoc(&batch, None);
    failed(&run, 10, "Unsupported", "BatchFailed");
    assert_eq!(run.body["error"]["commit"], "partial");
    assert_eq!(run.body["error"]["items"][1]["status"], "ok");
    assert_eq!(folder.files(), ["order.odt", "region.ods"]);
}

#[test]
fn pages_and_timed_samples_show_the_logical_moment() {
    let folder = Folder::new("render");
    let source = folder.put("deck.pptx", deck());
    let directory = folder.0.to_str().unwrap().to_owned();
    let mut base = vec!["render", &source, "--out-dir", &directory, "--dpi", "24"];
    let fonts = fonts();
    base.extend(fonts.iter().map(String::as_str));
    let pages = eoc(&[&base[..], &["--pages", "2"]].concat(), None);
    assert_eq!(pages.exit, 0, "{}", pages.body);
    assert_eq!(square(&folder, "deck-0002.png"), [0, 0, 255, 255]);

    let script = json!({
        "script": 1,
        "events": [{ "at_ms": 100, "do": "advance" }, { "at_ms": 2000, "do": "next_page" }],
        "samples": [0, 600, 1500, 2200, 2400],
    });
    let run = eoc(
        &[&base[..], &["--script", "-"]].concat(),
        Some(script.to_string().as_bytes()),
    );
    assert_eq!(run.exit, 0, "{}", run.body);
    let state = &run.body["result"]["states"];
    assert_eq!(state[1]["layers"][0]["opacity"], 0.5);
    assert_eq!(state[3]["transition"]["progress_ms"], 200);
    assert_eq!(state[4]["transition"], Value::Null);
    let near = |found: [u8; 4], wanted: [u8; 4]| {
        assert!(
            found.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 2),
            "{found:?} {wanted:?}"
        );
    };
    near(square(&folder, "deck-00000000ms.png"), [255, 255, 255, 255]);
    near(square(&folder, "deck-00000600ms.png"), [255, 128, 128, 255]);
    near(square(&folder, "deck-00001500ms.png"), [255, 0, 0, 255]);
    near(square(&folder, "deck-00002200ms.png"), [128, 0, 128, 255]);
    near(square(&folder, "deck-00002400ms.png"), [0, 0, 255, 255]);
    let late = json!({ "script": 1, "samples": [5, 5] }).to_string();
    let run = eoc(
        &[&base[..], &["--script", "-"]].concat(),
        Some(late.as_bytes()),
    );
    failed(&run, 2, "InvalidArgument", "InvalidTime");
}

#[test]
fn validate_answers_with_its_exit_code_and_repairs_only_to_a_new_file() {
    let folder = Folder::new("validate");
    let good = eoc(&["validate", &entry("order.docx")], None);
    assert_eq!(
        (good.exit, &good.body["result"]["valid"]),
        (0, &json!(true)),
        "{}",
        good.body
    );
    let text = folder.put("order.xlsx", std::fs::read(entry("order.docx")).unwrap());
    let run = eoc(&["validate", &text], None);
    assert_eq!(run.body["result"]["extension_conflict"], true);
    let refused = eoc(
        &["validate", &text, "--repair", &folder.path("fixed.docx")],
        None,
    );
    failed(&refused, 11, "Corrupt", "InvalidPackage");
    assert_eq!(folder.files(), ["order.xlsx"]);
}

#[test]
fn a_lost_root_relationship_is_restored_into_a_new_file() {
    use std::io::Cursor;
    use zip::{ZipArchive, ZipWriter};

    let folder = Folder::new("repair");
    let mut whole =
        ZipArchive::new(Cursor::new(std::fs::read(entry("order.docx")).unwrap())).unwrap();
    let mut part = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..whole.len() {
        let file = whole.by_index_raw(index).unwrap();
        if file.name().unwrap() != "_rels/.rels" {
            part.raw_copy_file(file).unwrap();
        }
    }
    let bytes = part.finish().unwrap().into_inner();
    let source = folder.put("damaged.docx", &bytes);
    failed(
        &eoc(&["validate", &source], None),
        11,
        "Corrupt",
        "InvalidPackage",
    );
    let fixed = folder.path("fixed.docx");
    let run = eoc(&["validate", &source, "--repair", &fixed], None);
    assert_eq!(run.exit, 0, "{}", run.body);
    let repair = &run.body["result"]["repairs"][0];
    assert_eq!(repair["kind"], "RestoreOfficeDocumentRelationship");
    assert_eq!(repair["target"], "word/document.xml");
    assert_eq!(std::fs::read(&source).unwrap(), bytes);
    assert_eq!(eoc(&["validate", &fixed], None).exit, 0);
    assert_eq!(
        eoc(&["compare", &entry("order.docx"), &fixed], None).exit,
        0
    );
}

#[test]
fn bench_replays_a_trace_and_keeps_desktop_records_apart() {
    let folder = Folder::new("bench");
    let source = entry("region.xlsx");
    let trace = json!({
        "trace": 1, "id": "region", "source_sha256": sha256(&std::fs::read(&source).unwrap()),
        "steps": [
            { "id": "open", "do": "open", "expect": { "objects": 1 } },
            { "id": "calc", "do": "recalculate", "mode": "full", "expect": { "evaluated": 3 } },
            { "id": "edit", "do": "edit", "actions": [
                { "id": 1, "op": "set_cell", "sheet": "Data", "cell": "A1", "value": 9 }
            ], "expect": { "revision": 1 } },
            { "id": "one", "do": "recalculate", "mode": "edit", "expect": { "evaluated": 1 } },
            { "id": "undo", "do": "undo", "expect": { "revision": 2 } },
            { "id": "save", "do": "encode" },
            { "id": "close", "do": "close" },
        ],
    });
    let path = folder.put("trace.json", trace.to_string());
    let run = eoc(&["bench", &source, "--trace", &path, "--repeat", "2"], None);
    assert_eq!(run.exit, 0, "{}", run.body);
    let result = &run.body["result"];
    assert_eq!(result["desktop"], json!({ "status": "missing" }));
    let steps = result["kernel"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 7);
    assert!(
        steps
            .iter()
            .all(|s| s["elapsed_ns"].as_array().unwrap().len() == 2)
    );

    let record = |sha: &str| {
        json!({
            "desktop": 1, "trace_sha256": sha, "capture": { "display_hz": 60 },
            "steps": [{ "id": "edit", "elapsed_ns": [1200] }],
        })
        .to_string()
    };
    let known = sha256(&std::fs::read(&path).unwrap());
    let args = ["bench", &source, "--trace", &path, "--desktop", "-"];
    let run = eoc(&args, Some(record(&known).as_bytes()));
    assert_eq!(run.body["result"]["desktop"]["status"], "recorded");
    assert_eq!(
        run.body["result"]["desktop"]["steps"][0]["elapsed_ns"],
        json!([1200])
    );
    let run = eoc(&args, Some(record(&"0".repeat(64)).as_bytes()));
    failed(&run, 17, "Conflict", "TraceFingerprint");

    let wrong = trace
        .to_string()
        .replace("\"evaluated\":3", "\"evaluated\":4");
    let path = folder.put("wrong.json", wrong);
    let run = eoc(&["bench", &source, "--trace", &path], None);
    assert_eq!(
        (run.exit, &run.body["result"]["mismatched"]),
        (1, &json!(["calc"]))
    );
}

#[test]
fn passwords_come_from_a_file_or_a_pipe_and_protection_survives_an_edit() {
    use msoffice_crypto::{EncryptParams, encrypt_ooxml_with_params};

    let folder = Folder::new("password");
    let secret = "test-only-形式";
    let plain = std::fs::read(entry("order.docx")).unwrap();
    let params = EncryptParams {
        spin_count: 1000,
        ..EncryptParams::default()
    };
    let sealed = encrypt_ooxml_with_params(&plain, secret, params).unwrap();
    let source = folder.put("sealed.docx", sealed);
    let file = folder.put("secret.txt", format!("{secret}\r\n"));
    failed(
        &eoc(&["inspect", &source], None),
        12,
        "PasswordRequired",
        "CredentialRequired",
    );
    let piped = |text: &str| {
        eoc(
            &["inspect", &source, "--password-stdin"],
            Some(text.as_bytes()),
        )
    };
    failed(&piped("other"), 13, "InvalidPassword", "InvalidCredential");
    let run = piped(secret);
    assert_eq!(
        run.body["result"]["encryption"], "OfficeAgile",
        "{}",
        run.body
    );
    assert!(!(run.body.to_string() + &run.errors).contains(secret));

    // Neither the right nor a wrong one is repeated, also when the file is damaged.
    let bytes = std::fs::read(&source).unwrap();
    let mut changed = bytes.clone();
    changed[bytes.len() / 2] ^= 0x40;
    let wrong = "wrong-形式-key";
    let whole = (source.clone(), true);
    let changed = (folder.put("changed.docx", changed), false);
    let short = folder.put("short.docx", &bytes[..bytes.len() / 2]);
    for (path, good) in [whole, changed, (short, false)] {
        for (text, right) in [(secret, true), (wrong, false)] {
            let key = folder.put("key.txt", text);
            for (args, input) in [
                (
                    ["inspect", &path, "--password-stdin", "--text"],
                    Some(text.as_bytes()),
                ),
                (["inspect", &path, "--password-file", &key], None),
            ] {
                let run = eoc(&args, input);
                assert_eq!(run.exit == 0, good && right, "{}", run.body);
                let all = run.body.to_string() + &run.errors;
                assert!(!all.contains("形式") && !all.contains(text), "{all}");
            }
        }
    }
    for name in ["changed.docx", "short.docx", "key.txt"] {
        std::fs::remove_file(folder.path(name)).unwrap();
    }

    let directory = folder.0.to_str().unwrap();
    let apply = |list: Value| {
        let args = [
            "edit",
            &source,
            "--manifest",
            "-",
            "--password-file",
            &file,
            "--out-dir",
            directory,
        ];
        eoc(&args, Some(&manifest(&source, list)))
    };
    let change =
        json!({ "id": 1, "op": "replace_text", "target": { "bookmark": "OrderNo" }, "to": "R-20" });
    let pdf = json!({ "id": 3, "op": "export_pdf", "file": "new.pdf" });
    let copy = json!({ "id": 2, "op": "save_copy", "file": "new.docx" });
    let run = apply(json!([change, copy, pdf]));
    failed(&run, 14, "ProtectionUnavailable", "UnprotectedOutput");
    assert_eq!(run.body["error"]["action"]["id"], 3);
    assert_eq!(folder.files(), ["sealed.docx", "secret.txt"]);
    assert_eq!(apply(json!([change, copy])).exit, 0);
    let made = folder.path("new.docx");
    failed(
        &eoc(&["inspect", &made], None),
        12,
        "PasswordRequired",
        "CredentialRequired",
    );
    let run = eoc(
        &["inspect", &made, "--text", "--password-file", &file],
        None,
    );
    assert!(run.body.to_string().contains("R-20"));
}

#[test]
fn a_chinese_font_for_slide_text_reaches_its_chinese_letters() {
    let folder = Folder::new("chosen");
    let bytes = deck_with(|tx, slide| {
        let text = Drawing {
            left_emu: 0,
            top_emu: INCH as i64,
            width_emu: INCH,
            height_emu: INCH,
            shape: Shape::TextBox("A中文b".into()),
        };
        tx.insert_on_slide(slide, text).map(drop)
    });
    let opened = |bytes: &[u8]| {
        let mut session = Session::default();
        let id = session.open_bytes(bytes).unwrap();
        session.document(id).unwrap().snapshot().unwrap()
    };
    let source = folder.put("deck.pptx", bytes.clone());
    let objects = opened(&bytes).model().order().len();
    let out = folder.path("new.pptx");
    let choose = |id: u64, bytes: [usize; 2], font: &str| {
        json!({
            "id": id, "op": "format_text", "format": { "font": font },
            "target": { "object": objects - 1, "bytes": bytes },
        })
    };
    let list = json!([choose(1, [0, 4], "KaiTi"), choose(2, [7, 8], "Georgia")]);
    let args = [
        "edit",
        &source,
        "--manifest",
        "-",
        "--out",
        &out,
        "--no-system-fonts",
    ];
    let run = eoc(&args, Some(&manifest(&source, list)));
    assert_eq!(run.exit, 0, "{}", run.body);
    let snapshot = opened(&std::fs::read(&out).unwrap());
    let model = snapshot.model();
    let design = model.box_design(model.order()[objects - 1]).unwrap();
    let named: Vec<_> = design
        .unwrap()
        .theme_runs
        .iter()
        .filter_map(|run| Some((run.bytes.clone(), run.east_asian.clone()?)))
        .collect();
    assert_eq!(named, [(0..4, BoxFont::Named("KaiTi".into()))]);
}

#[test]
fn presentation_edits_are_found_again_by_compare() {
    let folder = Folder::new("deck");
    let source = folder.put("deck.pptx", deck());
    let out = folder.path("new.pptx");
    let list = json!([
        { "id": 1, "op": "set_notes", "slide": 1, "text": "形式" },
        { "id": 2, "op": "hide_slide", "slide": 2, "hidden": true },
    ]);
    let run = edit(&source, &out, list);
    assert_eq!(run.exit, 0, "{}", run.body);
    assert_eq!(eoc(&["compare", &source, &source], None).exit, 0);
    let run = eoc(&["compare", &source, &out], None);
    assert_eq!(run.exit, 1);
    let kinds: Vec<_> = run.body["result"]["differences"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["kind"].as_str().unwrap(),
                item["after"]["slide"].as_u64(),
            )
        })
        .collect();
    assert_eq!(kinds, [("Notes", Some(1)), ("Structure", Some(2))]);
    let mixed = eoc(&["compare", &source, &entry("order.docx")], None);
    failed(&mixed, 10, "Unsupported", "DifferentApplications");
}

#[test]
fn text_and_workbook_pages_render_as_png_and_jpeg() {
    let folder = Folder::new("pages");
    let directory = folder.0.to_str().unwrap();
    let fonts = fonts();
    let render = |source: &str, more: &[&str]| {
        let mut args = vec!["render", source, "--out-dir", directory, "--dpi", "24"];
        args.extend(fonts.iter().map(String::as_str));
        args.extend(more);
        eoc(&args, None)
    };
    let order = entry("order.docx");
    let run = render(&order, &[]);
    assert_eq!(run.exit, 0, "{}", run.body);
    let layout = &run.body["result"]["layout"];
    assert_eq!(layout["pages"], json!([1]));
    let issues = layout["font_issues"].as_array().unwrap();
    let distinct: std::collections::HashSet<_> = issues.iter().collect();
    assert_eq!(distinct.len(), issues.len());
    let probe = issues.iter();
    let mut probe = probe.filter(|issue| issue["requested"] == "EOCMissingFontFixture");
    assert_eq!(
        probe.next().unwrap()["location"]["bookmarks"],
        json!(["FontProbe"])
    );
    let run = render(&entry("region.xlsx"), &["--as", "jpeg", "--quality", "80"]);
    assert_eq!(run.exit, 0, "{}", run.body);
    assert_eq!(folder.files(), ["order-0001.png", "region-0001.jpg"]);
    for (name, width, height) in [("order-0001.png", 204, 264), ("region-0001.jpg", 0, 0)] {
        let bytes = std::fs::read(folder.0.join(name)).unwrap();
        let page = eoc::render::decode_image(&bytes, 0).unwrap().page;
        assert!(width == 0 || (page.width, page.height) == (width, height));
        assert!(
            page.rgba.as_chunks::<4>().0.iter().any(|p| p[0] < 128),
            "{name}"
        );
    }
    let clear = [
        "--as",
        "jpeg",
        "--background",
        "transparent",
        "--pages",
        "1",
    ];
    failed(
        &render(&order, &clear),
        2,
        "InvalidArgument",
        "Transparency",
    );
    failed(
        &render(&order, &["--pages", "9"]),
        2,
        "InvalidArgument",
        "InvalidRange",
    );
    for word in ["title", "other=Text"] {
        failed(
            &render(&order, &["--chart-word", word]),
            2,
            "InvalidArgument",
            "InvalidValue",
        );
    }

    let mut args = vec!["convert", &order, "missing.docx", &order, "--to", "pdf"];
    args.extend(["--out-dir", directory]);
    args.extend(fonts.iter().map(String::as_str));
    let run = eoc(&args, None);
    failed(&run, 26, "IoError", "BatchFailed");
    let items = run.body["error"]["items"].as_array().unwrap();
    let status: Vec<_> = items.iter().map(|item| &item["status"]).collect();
    assert_eq!(status, ["ok", "error", "error"]);
    assert_eq!(items[2]["error"]["reason"], "OutputExists");
    assert!(folder.files().contains(&"order.pdf".to_owned()));
}

/// A table with text in a covered cell, which the document model cannot hold.
fn unread_table() -> Vec<u8> {
    let cell = |merge: &str, text: &str| {
        format!(
            "<w:tc><w:tcPr><w:hMerge{merge}/></w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"
        )
    };
    let body = format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="1000"/></w:tblGrid><w:tr>{}{}</w:tr></w:tbl><w:p><w:r><w:t>end</w:t></w:r></w:p>"#,
        cell(r#" w:val="restart""#, "one"),
        cell("", "two")
    );
    docx_with(&body)
}

fn docx_with(body: &str) -> Vec<u8> {
    let cases = fixtures().join("../word");
    let template = std::fs::read_to_string(cases.join("parts.xml")).unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for part in template.split("=== ").skip(1) {
        let (name, text) = part.split_once('\n').unwrap();
        let mut text = text.trim().replace("{body}", body);
        for key in ["section", "styles", "settings", "defaults", "numbering"] {
            text = text.replace(&format!("{{{key}}}"), "");
        }
        zip.start_file(name.trim(), SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn content_the_model_cannot_hold_is_named_before_pages_leave_it_out() {
    let folder = Folder::new("unread");
    let source = folder.put("table.docx", unread_table());
    let found = eoc(&["inspect", &source], None);
    let listed = &found.body["result"]["unread"];
    assert_eq!(listed[0]["kind"], "Table", "{}", found.body);
    assert_eq!(listed[0]["place"], "body");
    assert_eq!(listed[0]["part"], "word/document.xml");

    let directory = folder.0.to_str().unwrap();
    let fonts = fonts();
    for (command, more, file, notes) in [
        ("convert", ["--to", "pdf"], "table.pdf", "report"),
        ("render", ["--dpi", "24"], "table-0001.png", "layout"),
    ] {
        let run = |allow: &[&str]| {
            let mut args = vec![command, &source, "--out-dir", directory];
            args.extend(more);
            args.extend(fonts.iter().map(String::as_str));
            args.extend(allow);
            eoc(&args, None)
        };
        let refused = run(&[]);
        failed(&refused, 22, "LossySave", "Unread");
        assert_eq!(&refused.body["error"]["unread"], listed);
        assert!(!folder.files().contains(&file.to_owned()));
        let allowed = run(&["--allow-omissions"]);
        assert_eq!(allowed.exit, 0, "{}", allowed.body);
        let omitted = allowed.body["result"][notes]["omitted"].as_array();
        assert_eq!(omitted.map(Vec::len), Some(1), "{}", allowed.body);
        assert!(folder.files().contains(&file.to_owned()));
    }
}

#[test]
fn text_that_an_exact_row_cuts_off_is_named_and_printed_like_word_when_allowed() {
    let folder = Folder::new("clipped");
    let line = |text: &str| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
    let body = format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:trPr><w:trHeight w:val="400" w:hRule="exact"/></w:trPr><w:tc>{}{}</w:tc></w:tr></w:tbl>{}"#,
        line("one"),
        line("two"),
        line("end")
    );
    let source = folder.put("row.docx", docx_with(&body));
    let directory = folder.0.to_str().unwrap();
    let fonts = fonts();
    let run = |allow: &[&str]| {
        let mut args = vec!["convert", &source, "--to", "pdf", "--out-dir", directory];
        args.extend(fonts.iter().map(String::as_str));
        args.extend(allow);
        eoc(&args, None)
    };
    let refused = run(&[]);
    failed(&refused, 22, "LossySave", "BodyOverflow");
    assert_eq!(refused.body["error"]["cause"], "FixedRow");
    assert_eq!(refused.body["error"]["cut_by"], "source");
    let allowed = run(&["--allow-omissions"]);
    assert_eq!(allowed.exit, 0, "{}", allowed.body);
    let clipped = &allowed.body["result"]["report"]["clipped_text"];
    assert_eq!(
        clipped.as_array().map(Vec::len),
        Some(1),
        "{}",
        allowed.body
    );
    assert_eq!(clipped[0]["page"], 1);
    assert_eq!(clipped[0]["cause"], "FixedRow");
    assert_eq!(clipped[0]["cut_by"], "source");
    assert_eq!(clipped[0]["at"]["cell"], "A1");
}

#[test]
fn playback_a_format_cannot_store_is_listed_and_hidden_content_is_reported() {
    let folder = Folder::new("show");
    let bytes = deck_with(|tx, second| {
        tx.set_show_setup(ShowSetup {
            narration: false,
            ..tx.model().show_setup().clone()
        })?;
        let outside = Drawing {
            left_emu: 9 * INCH as i64,
            top_emu: 0,
            width_emu: INCH,
            height_emu: INCH,
            shape: Shape::Ellipse,
        };
        tx.insert_on_slide(second, outside).map(drop)
    });
    let source = folder.put("deck.pptx", bytes);
    let out = folder.path("deck.odp");
    let run = eoc(&["convert", &source, "--to", "odp", "--out", &out], None);
    failed(&run, 22, "LossySave", "ConfirmationRequired");
    let lost = run.body["error"]["differences"].as_array().unwrap();
    let named = |c: &Value| c["subject"] == "Show" && c["at"]["kind"] == "NarrationOff";
    assert!(lost.iter().any(named), "{lost:?}");
    assert_eq!(folder.files(), ["deck.pptx"]);
    let plan = run.body["error"]["plan"].as_str().unwrap();
    let confirmed = ["--confirm-loss", plan];
    let args = ["convert", &source, "--to", "odp", "--out", &out];
    let run = eoc(&[&args[..], &confirmed].concat(), None);
    assert_eq!(run.exit, 0, "{}", run.body);
    assert_eq!(folder.files().len(), 2);

    let run = eoc(&["validate", &source, "--no-system-fonts"], None);
    assert_eq!(run.exit, 0, "{}", run.body);
    let found = &run.body["result"]["visibility"];
    assert_eq!(found["status"], "ok", "{found}");
    let outside = found["findings"].as_array().unwrap().iter();
    let mut outside = outside.filter(|f| f["cause"] == "OutsideSlide" && f["hidden"] == "Whole");
    assert_eq!(outside.next().unwrap()["slide"], 2);
}

/// A new document states Aptos, as one of Word does. Where it is missing, one line says so for the whole document.
#[test]
fn a_missing_default_font_is_named_once_and_has_no_place() {
    use eoc::model::Object;
    use eoc::{Conformance, FileFormat, SaveTarget, Session};

    let folder = Folder::new("default-font");
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Docx(Conformance::Transitional))
        .unwrap();
    let doc = session.document(id).unwrap();
    let before = doc.snapshot().unwrap();
    let changed = doc
        .edit(before.version(), |tx| {
            for _ in 0..5 {
                tx.insert(Object::Paragraph("One \u{4e2d}\u{6587} two".into()))?;
            }
            Ok(())
        })
        .unwrap();
    let source = folder.0.join("new.docx");
    std::fs::write(
        &source,
        session.encode(&changed, SaveTarget::NewFile).unwrap(),
    )
    .unwrap();
    let (source, out) = (source.to_str().unwrap(), folder.0.to_str().unwrap());
    let mut args = vec!["render", source, "--out-dir", out, "--as", "pdf"];
    let fonts = fonts();
    args.extend(fonts.iter().map(String::as_str));
    let run = eoc(&args, None);
    assert_eq!(run.exit, 0, "{}", run.body);
    let issues = run.body["result"]["layout"]["font_issues"]
        .as_array()
        .unwrap();
    let mut named: Vec<_> = issues
        .iter()
        .map(|issue| {
            assert!(issue["location"].is_null(), "{issue}");
            (
                issue["kind"].as_str().unwrap(),
                issue["requested"].as_str().unwrap(),
            )
        })
        .collect();
    named.sort_unstable();
    let kind = "MissingDefaultFont";
    assert_eq!(named, [(kind, "Aptos"), (kind, "等线")]);
}
