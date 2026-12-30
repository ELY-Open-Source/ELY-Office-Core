use super::*;
use eoc::model::{
    PlaceholderKind::{Body, SlideImage},
    SlidePaper, SlideRect, SlideSetup, SlideSize,
};
use std::io::Write;
use zip::write::SimpleFileOptions;

const SETUP: SlideSetup = SlideSetup {
    first_number: 17,
    notes_size: Some(SlideSize {
        width_emu: 7_200_001,
        height_emu: 10_200_003,
    }),
};

const fn rect(left_emu: i64, top_emu: i64, width_emu: u64, height_emu: u64) -> SlideRect {
    SlideRect {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
    }
}

const MASTER: [SlideRect; 2] = [
    rect(620_000, 4_900_000, 5_800_000, 3_700_000),
    rect(540_000, 760_000, 5_600_000, 3_300_000),
];
const LOCAL: [SlideRect; 2] = [
    rect(830_000, 5_100_000, 5_500_000, 3_600_000),
    rect(720_000, 600_000, 5_200_000, 3_800_000),
];

fn place(xml: &str, frames: [SlideRect; 2]) -> String {
    let doc = roxmltree::Document::parse(xml).unwrap();
    let p = doc.root_element().tag_name().namespace().unwrap();
    let a = doc
        .descendants()
        .find(|n| matches!(n.tag_name().name(), "bodyPr" | "off"))
        .unwrap()
        .tag_name()
        .namespace()
        .unwrap();
    let mut edits = Vec::new();
    for shape in doc.descendants().filter(|n| n.has_tag_name((p, "sp"))) {
        let role = shape
            .descendants()
            .find(|n| n.has_tag_name((p, "ph")))
            .and_then(|n| n.attribute("type"));
        let SlideRect {
            left_emu: x,
            top_emu: y,
            width_emu: cx,
            height_emu: cy,
        } = match role {
            Some("body") => frames[0],
            Some("sldImg") => frames[1],
            _ => continue,
        };
        let props = shape
            .children()
            .find(|n| n.has_tag_name((p, "spPr")))
            .unwrap();
        let replacement = format!(
            r#"<p:spPr xmlns:p="{p}"><a:xfrm xmlns:a="{a}"><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm></p:spPr>"#
        );
        edits.push((props.range(), replacement));
    }
    assert_eq!(edits.len(), 2);
    let mut result = xml.to_owned();
    for (range, replacement) in edits.into_iter().rev() {
        result.replace_range(range, &replacement);
    }
    result
}

fn source(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let first = start.model().slides()[0];
    let edited = doc
        .edit(start.version(), |tx| {
            tx.set_slide_setup(SETUP)?;
            tx.insert_on_slide(first, drawing(TEXT[0]))?;
            tx.set_slide_notes(first, REVISED.into())?;
            let excluded = tx.insert_slide(1)?;
            tx.insert_on_slide(excluded, drawing(TEXT[3]))?;
            tx.set_slide_notes(excluded, PRIVATE_NOTE.into())?;
            let last = tx.insert_slide(2)?;
            let object = tx.insert_on_slide(last, drawing(TEXT[2]))?;
            tx.set_slide_link(object, Some(first))?;
            tx.set_slide_notes(last, NOTE.into())
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let mut input = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut changed = [0, 0];
    for i in 0..input.len() {
        let mut file = input.by_index(i).unwrap();
        let path = file.name().unwrap().into_owned();
        let master = path.starts_with("ppt/notesMasters/");
        let note = master || path.starts_with("ppt/notesSlides/");
        if !note || !path.ends_with(".xml") {
            out.raw_copy_file(file).unwrap();
            continue;
        }
        let mut xml = String::new();
        file.read_to_string(&mut xml).unwrap();
        if master {
            xml = place(&xml, MASTER);
            changed[0] += 1;
        } else if xml.contains(NOTE) {
            xml = place(&xml, LOCAL);
            changed[1] += 1;
        }
        out.start_file(path, SimpleFileOptions::default()).unwrap();
        out.write_all(xml.as_bytes()).unwrap();
    }
    assert_eq!(changed, [1, 1]);
    out.finish().unwrap().into_inner()
}

fn check(model: &Model, inherited: SlideId, local: SlideId) {
    assert_eq!(model.slide_setup(), SETUP);
    let paper = |layout: &SlidePaper, frames: [SlideRect; 2]| {
        assert_eq!(
            layout.size.or(model.slide_setup().notes_size),
            SETUP.notes_size
        );
        for (kind, expected) in [Body, SlideImage].into_iter().zip(frames) {
            assert_eq!(layout.field(kind).unwrap().frame, Some(expected));
        }
    };
    paper(model.notes_master(), MASTER);
    paper(model.notes_layout(inherited).unwrap(), MASTER);
    paper(model.notes_layout(local).unwrap(), LOCAL);
    assert_eq!(text(model, inherited), TEXT[0]);
    assert_eq!(text(model, local), TEXT[2]);
    assert_eq!(model.slide_notes(inherited).unwrap(), REVISED);
    assert_eq!(model.slide_notes(local).unwrap(), NOTE);
    assert_eq!(
        model.slide_link(only_object(model, local)).unwrap(),
        Some(inherited)
    );
}

fn export(
    session: &Session<'_>,
    snap: &Snapshot,
    selected: [SlideId; 2],
    target: FileFormat,
) -> Vec<u8> {
    let options = SlideRangeOptions {
        notes: true,
        ..Default::default()
    };
    let plan = session
        .plan_slide_range(snap, &selected, target, options)
        .unwrap();
    assert_eq!(plan.slides(), selected);
    assert!(plan.dependencies().is_empty());
    let bytes = plan.encode().unwrap();
    check_private(&bytes, options);
    bytes
}

#[test]
fn reordered_ranges_keep_notes_paper_master_and_page_frames_through_odp_and_back() {
    for (pptx, odp) in [
        (Pptx(Strict), Odp(V1_2)),
        (Pptx(Transitional), Odp(V1_3)),
        (Pptx(Strict), Odp(V1_4)),
        (Pptx(Transitional), Odp(V1_4Extended)),
    ] {
        let (session, _, original) = open(&source(pptx), pptx);
        let &[first, excluded, last] = original.model().slides() else {
            panic!()
        };
        check(original.model(), first, last);
        assert_eq!(
            original.model().slide_notes(excluded).unwrap(),
            PRIVATE_NOTE
        );
        let bytes = export(&session, &original, [last, first], odp);
        let (session, _, converted) = open(&bytes, odp);
        let &[local, inherited] = converted.model().slides() else {
            panic!()
        };
        check(converted.model(), inherited, local);
        let bytes = export(&session, &converted, [inherited, local], pptx);
        let (_, _, restored) = open(&bytes, pptx);
        let &[inherited, local] = restored.model().slides() else {
            panic!()
        };
        check(restored.model(), inherited, local);
    }
}
