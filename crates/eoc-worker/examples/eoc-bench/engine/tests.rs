use super::*;
use crate::operation::Keyed;
use eoc::model::{
    AnimationEffect, BodyField, CellAddress, CellValue, Drawing, MediaKind, MediaSource,
    ParagraphFormat, ParagraphProperties, ReferenceKind, Shape, SlideAnimation, SlideMedia,
    SlideSize, SlideTransition, TextReference, TransitionEffect,
};

const FONT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Latn/font.ttf"
);

/// A folder of small real files, removed at the end of the test.
pub struct Samples(pub PathBuf);

impl Drop for Samples {
    fn drop(&mut self) {
        crate::round::clear(&self.0).unwrap();
    }
}

fn saved(kind: FileFormat, edit: impl Fn(&mut eoc::model::Transaction<'_>)) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(kind).unwrap();
    let document = session.document(id).unwrap();
    let version = document.snapshot().unwrap().version();
    let next = document
        .edit(version, |tx| {
            edit(tx);
            Ok(())
        })
        .unwrap();
    session.encode(&next, SaveTarget::NewFile).unwrap()
}

impl Samples {
    pub fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let samples = Self(folder);
        let document = saved(format("docx").unwrap(), |tx| {
            for _ in 0..120 {
                tx.insert(Object::Paragraph("AAAA".into())).unwrap();
            }
            tx.insert(Object::Paragraph("BB".into())).unwrap();
            let total = tx.insert(Object::Paragraph("0".into())).unwrap();
            let field = BodyField {
                instruction: "NUMPAGES".into(),
                locked: false,
                dirty: true,
            };
            let properties = ParagraphProperties {
                references: vec![TextReference {
                    bytes: 0..1,
                    kind: ReferenceKind::Field(field),
                }],
                ..ParagraphProperties::default()
            };
            tx.set_paragraph_properties(total, properties).unwrap();
        });
        fs::write(samples.path("a.docx"), document).unwrap();
        let workbook = saved(format("xlsx").unwrap(), |tx| {
            let table = tx.model().order()[0];
            for (row, column, value) in [
                (0, 0, CellValue::Number(3.)),
                (1, 0, CellValue::Number(1.)),
                (2, 0, CellValue::Number(2.)),
                (0, 1, CellValue::Formula("=SUM(A1:A3)".into())),
            ] {
                let at = CellAddress { table, row, column };
                eoc::table::edit::set_value(tx, at, value).unwrap();
            }
        });
        fs::write(samples.path("a.xlsx"), workbook).unwrap();
        let slides = saved(format("pptx").unwrap(), |tx| {
            tx.set_slide_size(SlideSize {
                width_emu: 12_192_000,
                height_emu: 6_858_000,
            })
            .unwrap();
            tx.insert_slide(1).unwrap();
            for page in tx.model().slides().to_vec() {
                let drawing = Drawing {
                    left_emu: 1_000_000,
                    top_emu: 1_000_000,
                    width_emu: 6_000_000,
                    height_emu: 2_000_000,
                    shape: Shape::TextBox("AB".into()),
                };
                tx.insert_on_slide(page, drawing).unwrap();
            }
        });
        fs::write(samples.path("a.pptx"), slides).unwrap();
        samples
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The first sheet's name, which the blank workbook decides.
    pub fn sheet(&self) -> String {
        let mut session = Session::default();
        let id = session
            .open_bytes(&fs::read(self.path("a.xlsx")).unwrap())
            .unwrap();
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        let model = snapshot.model();
        model.sheet(model.order()[0]).unwrap().name.clone()
    }
}

pub fn font() -> PathBuf {
    FONT.into()
}

struct Drive<'a> {
    samples: &'a Samples,
    file: &'a str,
    settings: Value,
}

impl Drive<'_> {
    fn message(&self, operation: Operation, pass: Pass, target: &Value) -> Value {
        let state = if operation.opens() {
            State::Hot
        } else {
            State::Prepared
        };
        let mut target = target.clone();
        target["family"] = json!("Noto Sans");
        json!({
            "do": "prepare", "operation": operation.key(), "state": state.key(), "pass": pass.key(),
            "format": self.file.rsplit_once('.').unwrap().1, "inputs": [self.samples.path(self.file)],
            "output": self.samples.path("out"), "fonts": [font()], "target": target,
            "settings": self.settings,
        })
    }

    fn outcome(&self, operation: Operation, pass: Pass, target: &Value) -> Outcome {
        let mut host = Host::default();
        host.handle(&self.message(operation, pass, target))?;
        let mut reply = host.handle(&json!({"do": "run"}))?;
        let checked = host.handle(&json!({"do": "check"}))?;
        reply.facts.extend(checked.facts);
        Ok(reply)
    }

    fn run(&self, operation: Operation, target: Value) -> Reply {
        self.outcome(operation, Pass::First, &target)
            .unwrap_or_else(|e| panic!("{operation:?} {e:?}"))
    }
}

fn assert_png(drive: &Drive<'_>, target: Value) {
    let reply = drive.run(Operation::ExportImage, target);
    assert_eq!(reply.artifact, Some(Artifact::File));
    assert_eq!(reply.facts["pages"], json!(1));
    let bytes = fs::read(drive.samples.path("out")).unwrap();
    assert!(bytes.starts_with(b"\x89PNG\r\n"));
}

#[test]
fn text_operations_reach_their_endpoints() {
    let samples = Samples::new("bench-doc");
    let doc = Drive {
        samples: &samples,
        file: "a.docx",
        settings: json!({}),
    };
    let edit = json!({"paragraph": 1, "byte": 1, "text": "Q"});
    for operation in [
        Operation::Open,
        Operation::Type,
        Operation::Paste,
        Operation::LocalReflow,
        Operation::Redo,
        Operation::Reopen,
    ] {
        let reply = doc.run(operation, edit.clone());
        assert_eq!(reply.artifact, Some(Artifact::Instructions));
        assert_eq!(reply.facts["page"], json!(1), "{operation:?}");
        assert!(!reply.payload.is_empty());
    }
    let typed = doc.run(Operation::Type, edit.clone());
    let undone = doc.run(Operation::Undo, edit.clone());
    let redone = doc.run(Operation::Redo, edit.clone());
    assert_eq!(
        typed.facts["content_sha256"],
        redone.facts["content_sha256"]
    );
    assert_ne!(
        typed.facts["content_sha256"],
        undone.facts["content_sha256"]
    );
    assert_eq!(typed.facts["byte"], json!(2));

    let new = doc.run(Operation::New, json!({"text": "A"}));
    assert_eq!(new.facts["byte"], json!(1));
    let whole = doc.run(
        Operation::FullyAvailable,
        json!({"paragraph": 121, "search": "BB"}),
    );
    let pages = whole.facts["pages"].as_u64().unwrap();
    assert!(pages > 1);
    assert_eq!(whole.facts["page"], json!(pages));
    assert_eq!(whole.facts["matches"], json!(1));
    let swap = json!({"search": "BB", "text": "CC"});
    let swapped = doc.run(Operation::ReplaceAll, swap);
    assert_eq!(swapped.facts["count"], json!(1));
    assert_eq!(swapped.facts["pages"], json!(pages));
    assert_ne!(
        swapped.facts["content_sha256"],
        whole.facts["content_sha256"]
    );
    let field = json!({"field_paragraph": 122, "field_index": 0, "paragraph": 122});
    let updated = doc.run(Operation::UpdateField, field);
    assert_eq!(updated.facts["field_text"], json!(pages.to_string()));
    let chosen = doc.run(Operation::Select, json!({"paragraph": 1, "length": 3}));
    assert_eq!(chosen.facts["selected"], json!(3));
    let moved = json!({"paragraph": 1, "length": 2, "to_paragraph": 5});
    assert!(doc.outcome(Operation::Drag, Pass::First, &moved).is_ok());
    let laid = doc.run(Operation::CommandReflow, json!({}));
    assert_eq!(laid.artifact, Some(Artifact::Pixels));
    let size = ["width", "height"].map(|k| laid.facts[k].as_u64().unwrap() as usize);
    // An opaque background leaves three channels.
    assert_eq!(laid.payload.len(), size[0] * size[1] * 3);
    assert!(laid.payload.iter().any(|&v| v < 128));
    assert_eq!(laid.facts["pages"], json!(pages));
    let saved = doc.run(Operation::SaveAs, edit.clone());
    assert_eq!(saved.artifact, Some(Artifact::File));
    assert_eq!(saved.facts["reopened_matches"], json!(true));
    let pdf = doc.run(Operation::ExportPdf, json!({}));
    assert_eq!(pdf.facts["pdf_pages"], json!(pages));
    assert_png(&doc, json!({"page": 1}));
    let beyond = json!({"page": pages});
    assert!(
        doc.outcome(Operation::ExportImage, Pass::First, &beyond)
            .is_err()
    );
    assert_eq!(
        doc.run(Operation::PrintLayout, json!({})).facts["pages"],
        json!(pages)
    );
    assert_eq!(
        doc.run(Operation::Close, json!({})).facts["closed"],
        json!(true)
    );
    assert_eq!(
        doc.run(Operation::BatchSave, json!({})).facts["readable"],
        json!(1)
    );
}

#[test]
fn the_layout_cache_setting_changes_the_recorded_path_and_not_the_pages() {
    let samples = Samples::new("bench-cache");
    // The pages before the edited one are the ones that can be kept.
    let target = json!({"paragraph": 119, "byte": 1, "text": "Q"});
    let run = |cached: bool| {
        Drive {
            samples: &samples,
            file: "a.docx",
            settings: json!({"layout_cache": cached}),
        }
        .run(Operation::EditReflow, target.clone())
    };
    let (with, without) = (run(true), run(false));
    assert_eq!(with.payload, without.payload);
    assert_eq!(with.path["layout_cache"], json!(true));
    assert_eq!(without.path["layout_cache"], json!(false));
}

#[test]
fn table_operations_reach_their_endpoints() {
    let samples = Samples::new("bench-table");
    let sheet = samples.sheet();
    let book = Drive {
        samples: &samples,
        file: "a.xlsx",
        settings: json!({"parallelism": 1}),
    };
    let target = json!({
        "edits": [[sheet, 1, 0, 11]], "read": [[sheet, 0, 1]], "cell": [sheet, 0, 1],
        "key_edits": [[sheet, 2, 0, 5]],
    });
    let with = |extra: Value| {
        let mut target = target.clone();
        let fields = extra.as_object().unwrap().clone();
        target.as_object_mut().unwrap().extend(fields);
        target
    };
    for (operation, sum) in [
        (Operation::CalculateEdit, 16.),
        (Operation::CalculatePending, 16.),
        (Operation::CalculateFull, 16.),
        (Operation::CalculateRebuild, 16.),
        (Operation::CalculateUnchanged, 6.),
        (Operation::FullyAvailable, 16.),
    ] {
        let reply = book.run(operation, target.clone());
        assert_eq!(reply.artifact, Some(Artifact::Values));
        assert_eq!(reply.facts["values"], json!([sum]), "{operation:?}");
        assert_eq!(
            reply.path["parallelism"].as_u64().map(|n| n <= 1),
            Some(true)
        );
    }
    for (pass, sum) in [(Pass::Repeated, 16.), (Pass::AfterKeyChange, 19.)] {
        let reply = book
            .outcome(Operation::CalculateEdit, pass, &target)
            .unwrap();
        assert_eq!(reply.facts["values"], json!([sum]), "{pass:?}");
        // A repeated round still has to recalculate.
        assert_eq!(reply.facts["evaluated"], json!(1), "{pass:?}");
    }
    let plain = with(json!({
        "read": [[sheet, 0, 0], [sheet, 1, 0], [sheet, 2, 0]], "probe": [[sheet, 1, 0, 12]],
    }));
    for (operation, value) in [
        (Operation::New, 12.),
        (Operation::Open, 12.),
        (Operation::Reopen, 12.),
        (Operation::Type, 11.),
    ] {
        let reply = book.run(operation, plain.clone());
        assert_eq!(reply.artifact, Some(Artifact::Pixels));
        assert_eq!(reply.payload.len(), 1920 * 1080 * 4);
        assert_eq!(reply.facts["values"][1], json!(value), "{operation:?}");
    }
    let undone = book.run(Operation::Undo, plain.clone());
    assert_eq!(undone.facts["values"], json!([3.0, 1.0, 2.0]));
    let area = with(json!({
        "read": [[sheet, 0, 0], [sheet, 1, 0], [sheet, 2, 0]],
        "range": [sheet, 0, 0, 3, 1], "keys": [[0, false]], "to": [sheet, 0, 3],
        "filter_column": 0, "filter_value": "2",
    }));
    let sorted = book.run(Operation::Sort, area.clone());
    assert_eq!(sorted.facts["values"], json!([1.0, 2.0, 3.0]));
    let filtered = book.run(Operation::Filter, area.clone());
    assert_eq!(filtered.facts["visible_rows"], json!(1));
    let pasted = book.run(Operation::Paste, area.clone());
    assert_eq!(pasted.facts["values"], json!([3.0, 1.0, 2.0]));
    let array = with(json!({
        "range": [sheet, 0, 4, 3, 1], "formula": "=A1:A3*2", "read": [[sheet, 2, 4]],
    }));
    let array = book.run(Operation::ArrayFormula, array);
    assert_eq!(array.facts["values"], json!([4.0]));
    let chosen = book.run(
        Operation::Select,
        with(json!({"cell": [sheet, 0, 0], "length": 2})),
    );
    assert_eq!(chosen.facts["selected"], json!(3));
    let saved = book.run(Operation::SaveAs, target.clone());
    assert_eq!(saved.facts["reopened_matches"], json!(true));
    assert_eq!(
        book.run(Operation::PrintLayout, target.clone()).facts["pages"],
        json!(1)
    );
}

#[test]
fn worksheet_pages_become_a_pdf_and_an_image() {
    let samples = Samples::new("bench-pages");
    let book = Drive {
        samples: &samples,
        file: "a.xlsx",
        settings: json!({}),
    };
    let target = json!({"cell": [samples.sheet(), 0, 0]});
    let pdf = book.run(Operation::ExportPdf, target.clone());
    assert_eq!(pdf.artifact, Some(Artifact::File));
    assert_eq!(
        (&pdf.facts["pages"], &pdf.facts["pdf_pages"]),
        (&json!(1), &json!(1))
    );
    assert_png(&book, target);
}

#[test]
fn every_vector_path_splits_text_into_the_same_cells() {
    let samples = Samples::new("bench-split");
    let sheet = samples.sheet();
    let bytes = saved(format("xlsx").unwrap(), |tx| {
        let table = tx.model().order()[0];
        for row in 0..3 {
            let at = CellAddress {
                table,
                row,
                column: 0,
            };
            let text = format!("{},\"b,{row}\",{}", "a".repeat(40), "c".repeat(70));
            eoc::table::edit::set_value(tx, at, CellValue::Text(text)).unwrap();
        }
    });
    fs::write(samples.path("s.xlsx"), bytes).unwrap();
    let target = json!({
        "range": [sheet, 0, 0, 3, 1], "to": [sheet, 0, 2], "delimiter": ",", "bytes": 5000,
        "cell": [sheet, 0, 2], "read": [[sheet, 0, 2], [sheet, 2, 3], [sheet, 2, 4]],
    });
    let mut paths = std::collections::BTreeSet::new();
    let mut counts = std::collections::BTreeSet::new();
    let known = Backend::ALL.map(|b| format!("{b:?}").to_lowercase());
    let usable = known
        .into_iter()
        .map(Value::from)
        .filter(|v| accepts(DocumentApp::Table, "simd", v))
        .chain([Value::Null]);
    for simd in usable {
        let book = Drive {
            samples: &samples,
            file: "s.xlsx",
            settings: json!({"simd": simd}),
        };
        let split = book.run(Operation::SplitText, target.clone());
        let expected = json!(["a".repeat(40), "b,2", "c".repeat(70)]);
        assert_eq!(split.facts["values"], expected, "{simd}");
        paths.insert(split.path["simd"].to_string());
        let scan = book.run(Operation::ScanText, target.clone());
        counts.insert(scan.facts["stops"].as_u64().unwrap());
    }
    assert_eq!(counts.len(), 1, "{counts:?}");
    let mut filled = target.clone();
    filled["text"] = json!("d;\"e;f\"");
    filled["delimiter"] = json!(";");
    let book = Drive {
        samples: &samples,
        file: "s.xlsx",
        settings: json!({}),
    };
    filled["read"] = json!([[sheet, 0, 2], [sheet, 2, 3]]);
    let split = book.run(Operation::SplitText, filled.clone());
    assert_eq!(split.facts["values"], json!(["d", "e;f"]));
    // Two marks, two quotes and one line end in each of the three rows of eight bytes.
    let scan = book.run(Operation::ScanText, filled);
    let copies = 5000_u64.div_ceil(24);
    assert_eq!(scan.facts["stops"], json!(15 * copies));
    assert!(paths.iter().any(|p| p.contains("FindAny=Portable")));
    assert!(!accepts(DocumentApp::Table, "simd", &json!("1")));
}

#[test]
fn the_support_table_matches_what_the_engine_refuses() {
    let samples = Samples::new("bench-support");
    for file in ["a.docx", "a.xlsx", "a.pptx"] {
        let drive = Drive {
            samples: &samples,
            file,
            settings: json!({}),
        };
        let app = format(file.rsplit_once('.').unwrap().1).unwrap().app();
        for &operation in Operation::ALL {
            // Saving holds its source open until the process ends. The round tests cover it.
            if operation == Operation::Save {
                continue;
            }
            let outcome = drive.outcome(operation, Pass::First, &json!({}));
            let refused = outcome == Err(Refusal::Refused("operation".into()));
            assert_eq!(refused, !operation.runs_in(app), "{file} {operation:?}");
        }
    }
}

#[test]
fn show_operations_reach_their_endpoints() {
    let samples = Samples::new("bench-show");
    let deck = Drive {
        samples: &samples,
        file: "a.pptx",
        settings: json!({}),
    };
    let target = json!({"object": 0, "slide": 0, "byte": 1, "text": "Q", "move_emu": 500_000});
    let new = deck.run(Operation::New, target.clone());
    let pixels = new.facts["width"]
        .as_u64()
        .zip(new.facts["height"].as_u64());
    assert_eq!(
        pixels.map(|(w, h)| w * h * 4),
        Some(new.payload.len() as u64)
    );
    for operation in [
        Operation::Open,
        Operation::Type,
        Operation::Drag,
        Operation::Undo,
        Operation::Redo,
        Operation::StartShow,
        Operation::Reopen,
    ] {
        let reply = deck.run(operation, target.clone());
        assert_eq!(reply.artifact, Some(Artifact::Pixels));
        assert_eq!(
            (&reply.facts["width"], &reply.facts["height"]),
            (&json!(1920), &json!(1080)),
            "{operation:?}"
        );
        assert_eq!(reply.payload.len(), 1920 * 1080 * 4);
    }
    let whole = deck.run(Operation::FullyAvailable, json!({"search": "AB"}));
    assert_eq!(whole.facts["matches"], json!(2));
    let turned = deck.run(Operation::TurnPage, json!({}));
    assert_eq!(turned.facts["slide"], json!(1));
    assert_eq!(
        deck.run(Operation::JumpPage, json!({"slide": 1})).facts["slide"],
        json!(1)
    );
    let pdf = deck.run(Operation::ExportPdf, json!({}));
    assert_eq!(pdf.facts["pdf_pages"], json!(2));
    deck.run(Operation::ExportImage, json!({"slide": 1}));
    let still = deck.outcome(Operation::TransitionTurn, Pass::First, &json!({}));
    assert_eq!(still, Err(Refusal::Wrong("no_transition".into())));
}

#[test]
fn what_cannot_be_measured_is_refused() {
    let samples = Samples::new("bench-refuse");
    let drive = |file, settings| Drive {
        samples: &samples,
        file,
        settings,
    };
    let refused = |outcome: Outcome, key: &str| {
        assert_eq!(outcome, Err(Refusal::Refused(key.into())));
    };
    let none = json!({});
    for key in ["gpu", "tile_cache", "layout_cache"] {
        let book = drive("a.xlsx", json!({key: true}));
        let outcome = book.outcome(Operation::CalculateFull, Pass::First, &none);
        refused(outcome, &format!("setting:{key}"));
    }
    let book = drive("a.xlsx", json!({}));
    let outcome = book.outcome(Operation::ExportPdf, Pass::First, &none);
    refused(outcome, "target:cell");
    let outcome = book.outcome(Operation::CalculatePending, Pass::First, &none);
    refused(outcome, "target:edits");
    let doc = drive("a.docx", json!({}));
    refused(
        doc.outcome(Operation::Type, Pass::First, &none),
        "target:text",
    );
    let mut message = doc.message(Operation::Open, Pass::First, &none);
    for state in [State::AfterInstall, State::AfterRestart] {
        message["state"] = json!(state.key());
        refused(Host::default().handle(&message), "state");
    }
    refused(Host::default().handle(&json!({"do": "run"})), "unprepared");
    refused(Host::default().handle(&json!({"do": "1"})), "request");
}

#[test]
fn error_codes_carry_no_document_text() {
    #[derive(Debug)]
    #[allow(dead_code)]
    struct Missing {
        page: u32,
        text: &'static str,
    }
    let Refusal::Refused(text) = code(Missing {
        page: 1,
        text: "private",
    }) else {
        panic!()
    };
    assert_eq!(text, "Missing { page: 1, text: ");
}

#[test]
fn contents_fields_are_refreshed_against_real_pages() {
    let samples = Samples::new("bench-contents");
    let field = |bytes, instruction: &str| TextReference {
        bytes,
        kind: ReferenceKind::Field(BodyField {
            instruction: instruction.into(),
            locked: false,
            dirty: true,
        }),
    };
    let bytes = saved(format("docx").unwrap(), |tx| {
        let contents = tx.insert(Object::Paragraph("A\t9".into())).unwrap();
        let references = vec![field(0..3, "TOC"), field(2..3, "PAGEREF X")];
        let properties = ParagraphProperties {
            references,
            ..ParagraphProperties::default()
        };
        tx.set_paragraph_properties(contents, properties).unwrap();
        for _ in 0..60 {
            tx.insert(Object::Paragraph("AAAA".into())).unwrap();
        }
        let heading = tx.insert(Object::Paragraph("AB".into())).unwrap();
        let format = ParagraphFormat {
            heading_level: std::num::NonZeroU32::new(1),
            ..ParagraphFormat::default()
        };
        tx.set_paragraph_format(heading, format).unwrap();
        let properties = ParagraphProperties {
            references: vec![TextReference {
                bytes: 0..2,
                kind: ReferenceKind::Bookmark("X".into()),
            }],
            ..ParagraphProperties::default()
        };
        tx.set_paragraph_properties(heading, properties).unwrap();
    });
    fs::write(samples.path("t.docx"), bytes).unwrap();
    let doc = Drive {
        samples: &samples,
        file: "t.docx",
        settings: json!({}),
    };
    let target = json!({"field_paragraph": 1, "field_index": 0});
    let numbers = doc.run(Operation::PageNumbers, target.clone());
    assert_eq!(numbers.facts["field_text"], json!("A\t2"));
    let rebuilt = doc.run(Operation::RebuildContents, target);
    assert_eq!(rebuilt.facts["field_text"], json!("AB\t2"));
}

#[test]
fn motion_and_media_follow_the_logical_clock() {
    const MP4: &[u8] = include_bytes!("../../../../../tests/fixtures/sync.mp4");
    let samples = Samples::new("bench-motion");
    let bytes = saved(format("pptx").unwrap(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })
        .unwrap();
        let second = tx.insert_slide(1).unwrap();
        let frame = |shape| Drawing {
            left_emu: 1_000_000,
            top_emu: 1_000_000,
            width_emu: 2_880_000,
            height_emu: 1_620_000,
            shape,
        };
        let first = tx.model().slides()[0];
        let title = frame(Shape::TextBox("A".into()));
        let title = tx.insert_on_slide(first, title).unwrap();
        let mut effect = SlideAnimation::new(title, AnimationEffect::FadeIn);
        effect.duration_ms = 400;
        tx.insert_animation(first, 0, effect).unwrap();
        let source = MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: MP4.into(),
        };
        let mut media = SlideMedia::new(MediaKind::Video, source);
        media.duration_ms = Some(2000);
        tx.insert_slide_media(second, frame(Shape::Rectangle), media)
            .unwrap();
        let transition = SlideTransition {
            effect: TransitionEffect::PushLeft,
            duration_ms: Some(500),
            ..Default::default()
        };
        tx.set_slide_transition(second, transition).unwrap();
    });
    fs::write(samples.path("m.pptx"), bytes).unwrap();
    let deck = Drive {
        samples: &samples,
        file: "m.pptx",
        settings: json!({}),
    };
    let turned = deck.run(Operation::TransitionTurn, json!({}));
    assert_eq!(turned.facts["in_transition"], json!(true));
    let early = deck.run(Operation::Animate, json!({"sample_ms": 100}));
    let late = deck.run(Operation::Animate, json!({"sample_ms": 400}));
    assert_eq!(late.facts["visible_layers"], json!(1));
    assert_ne!(early.payload, late.payload);
    // The first slide starts with a hidden object, which a static picture would show.
    let hidden = deck.outcome(Operation::StartShow, Pass::First, &json!({}));
    assert_eq!(hidden, Err(Refusal::Refused("posed_first_slide".into())));
    let media = json!({"slide": 1, "object": 1, "duration_ms": 2000, "position_ms": 1500});
    let played = deck.run(Operation::PlayMedia, media.clone());
    assert_eq!(played.facts["playing"], json!(true));
    assert_eq!(played.facts["media_bytes"], json!(MP4.len()));
    let sought = deck.run(Operation::SeekMedia, media);
    assert_eq!(sought.facts["position_ms"], json!(1500));
}

#[test]
fn a_cancelled_calculation_publishes_nothing() {
    let samples = Samples::new("bench-cancel");
    let bytes = saved(format("xlsx").unwrap(), |tx| {
        let table = tx.model().order()[0];
        let at = |row| CellAddress {
            table,
            row,
            column: 0,
        };
        eoc::table::edit::set_value(tx, at(0), CellValue::Number(1.)).unwrap();
        for row in 1..3000 {
            let formula = CellValue::Formula(format!("=A{row}+1"));
            eoc::table::edit::set_value(tx, at(row), formula).unwrap();
        }
    });
    fs::write(samples.path("c.xlsx"), bytes).unwrap();
    let stop = |file, delay: u64| {
        let book = Drive {
            samples: &samples,
            file,
            settings: json!({}),
        };
        let target = json!({"delay_ms": delay});
        book.outcome(Operation::CancelCalculation, Pass::First, &target)
    };
    match stop("c.xlsx", 0) {
        Ok(reply) => {
            assert_eq!(reply.facts["version_kept"], json!(true));
            assert!(reply.path["elapsed_ns"].is_u64());
        }
        Err(refusal) => assert_eq!(refusal, Refusal::Raced),
    }
    // One short formula is long finished by then.
    assert_eq!(stop("a.xlsx", 3000), Err(Refusal::Raced));
}

#[test]
fn a_pivot_refresh_reads_the_changed_source() {
    let samples = Samples::new("bench-pivot");
    let bytes = include_bytes!("../../../../../tests/fixtures/analysis.xlsx");
    fs::write(samples.path("p.xlsx"), bytes).unwrap();
    let book = Drive {
        samples: &samples,
        file: "p.xlsx",
        settings: json!({}),
    };
    let target = json!({
        "edits": [["Data", 1, 1, 3]], "anchor": ["Pivot", 0, 0], "cell": ["Pivot", 1, 1],
        "read": [["Pivot", 1, 1], ["Pivot", 2, 1]],
    });
    let reply = book.run(Operation::PivotRefresh, target);
    assert_eq!(reply.facts["values"], json!([45500.0, 12000.0]));
}
