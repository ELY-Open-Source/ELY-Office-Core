//! Slides that lean on a theme, a layout or settings without a place in ODF still become ODP, and the
//! conversion names what it leaves out.
use std::io::{Cursor, Read, Write};

use eoc::model::{
    Alignment, BoxVertical, BoxWriting, ConnectionSite, Marker, Object, ObjectId, Shape, Snapshot,
};
use eoc::{
    Conformance, ConversionDifference, ConversionEffect, ConversionSubject, FileFormat, OdfVersion,
    SaveTarget, Session,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const ODP: FileFormat = FileFormat::Odp(OdfVersion::V1_4);

/// A deck of one slide that holds `shapes`, with `timing` behind them.
fn deck(shapes: &str, timing: &str) -> Vec<u8> {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let blank = session.document(id).unwrap().snapshot().unwrap();
    let bytes = session.encode(&blank, SaveTarget::NewFile).unwrap();
    let mut input = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..input.len() {
        let mut file = input.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        if name == "ppt/slides/slide1.xml" {
            let slide = String::from_utf8(data).unwrap();
            assert_eq!(slide.matches("</p:spTree>").count(), 1);
            let slide = slide.replace("</p:spTree>", &format!("{shapes}</p:spTree>"));
            data = slide
                .replace("</p:sld>", &format!("{timing}</p:sld>"))
                .into_bytes();
        }
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(&data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn shape(id: u32, left: u32, geometry: &str, body: &str, paragraphs: &str) -> String {
    format!(
        r#"<p:sp xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:nvSpPr><p:cNvPr id="{id}" name="s{id}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{left}" y="720000"/><a:ext cx="1440000" cy="720000"/></a:xfrm><a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr{body}/><a:lstStyle/>{paragraphs}</p:txBody></p:sp>"#
    )
}

fn write(bytes: &[u8]) -> (Snapshot, Vec<u8>, Vec<ConversionDifference>) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let source = session.document(id).unwrap().snapshot().unwrap();
    let plan = session.plan_conversion(&source, ODP).unwrap();
    let differences = plan.differences().to_vec();
    let saved = plan.encode_confirmed().unwrap();
    (source, saved, differences)
}

fn open(bytes: &[u8]) -> Snapshot {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    session.document(id).unwrap().snapshot().unwrap()
}

fn convert(bytes: &[u8]) -> (Snapshot, Snapshot, Vec<ConversionDifference>) {
    let (source, saved, differences) = write(bytes);
    (source, open(&saved), differences)
}

fn content(bytes: &[u8]) -> String {
    let mut text = String::new();
    let mut file = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut part = file.by_name("content.xml").unwrap();
    part.read_to_string(&mut text).unwrap();
    text
}

fn loses(found: &[ConversionDifference], name: &str) -> bool {
    found.iter().any(|difference| {
        matches!(&difference.subject, ConversionSubject::Layout { setting, .. } if *setting == name)
    })
}

fn named(snapshot: &Snapshot, name: &str) -> ObjectId {
    let model = snapshot.model();
    let mut ids = model.order().iter().copied();
    ids.find(|&id| model.slide_object_settings(id).unwrap().name == name)
        .unwrap()
}

#[test]
fn lists_and_spacing_in_percent_keep_their_place() {
    let text = concat!(
        r#"<a:p><a:pPr><a:spcBef><a:spcPct val="50000"/></a:spcBef><a:buNone/></a:pPr><a:r><a:rPr sz="2000"/><a:t>AB</a:t></a:r></a:p>"#,
        r#"<a:p><a:pPr marL="342900" indent="-342900"><a:buChar char="•"/></a:pPr><a:r><a:rPr sz="2000"/><a:t>CD</a:t></a:r></a:p>"#
    );
    let bytes = deck(&shape(9, 720_000, "rect", "", text), "");
    let (source, result, differences) = convert(&bytes);
    let [old, new] =
        [&source, &result].map(|state| state.model().effective_box(named(state, "s9")).unwrap());
    assert_eq!(new.text(), "AB\nCD");
    assert_eq!(old.paragraphs[0].flow.before_lines, Some(50));
    // Half a line of text at 20 pt, in twips.
    assert_eq!(new.paragraphs[0].flow.before, Some(240));
    assert!(loses(&differences, "line-spacing-unit"));
    assert!(new.paragraphs[0].flow.numbering.is_none());
    let list = new.paragraphs[1].flow.numbering.as_ref().unwrap();
    assert_eq!(list.levels[usize::from(list.level)].marker, Marker::Bullet);
}

#[test]
fn a_line_between_rounded_shapes_stays_attached() {
    let text = "<a:p><a:r><a:t>AB</a:t></a:r></a:p>";
    let line = r#"<p:cxnSp xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:nvCxnSpPr><p:cNvPr id="12" name="line"/><p:cNvCxnSpPr><a:stCxn id="10" idx="3"/><a:endCxn id="11" idx="1"/></p:cNvCxnSpPr><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm><a:off x="2160000" y="1080000"/><a:ext cx="1440000" cy="0"/></a:xfrm><a:prstGeom prst="line"><a:avLst/></a:prstGeom></p:spPr></p:cxnSp>"#;
    let shapes = shape(10, 720_000, "roundRect", "", text)
        + &shape(11, 3_600_000, "diamond", "", text)
        + line;
    let (_, result, differences) = convert(&deck(&shapes, ""));
    let model = result.model();
    let id = named(&result, "line");
    let Object::Drawing(drawing) = model.object(id).unwrap() else {
        panic!()
    };
    let (start, end) = (named(&result, "s10"), named(&result, "s11"));
    assert_eq!(drawing.shape, Shape::Connector { start, end });
    assert_eq!(
        model.slide_object_settings(id).unwrap().connection,
        [Some(ConnectionSite::Site(3)), Some(ConnectionSite::Site(1))]
    );
    assert_eq!(
        model.connector_points(id).unwrap(),
        [[2_160_000., 1_080_000.], [3_600_000., 1_080_000.]]
    );
    assert!(!loses(&differences, "connection-site"));
}

#[test]
fn settings_without_a_place_in_odf_are_named() {
    let text = "<a:p><a:r><a:t>AB</a:t></a:r></a:p>";
    let body = r#" vert="wordArtVert" rot="1800000""#;
    // An emphasis that EOC does not read.
    let timing = r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst><p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst><p:par><p:cTn id="3" fill="hold"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="4" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="5" presetID="999" presetClass="emph" presetSubtype="0" fill="hold" nodeType="clickEffect"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:animEffect filter="unheardOf"><p:cBhvr><p:cTn id="6" dur="500"/><p:tgtEl><p:spTgt spid="9"/></p:tgtEl></p:cBhvr></p:animEffect></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#;
    let bytes = deck(&shape(9, 720_000, "rect", body, text), timing);
    let (source, result, differences) = convert(&bytes);
    assert!(loses(&differences, "stacked-text"));
    assert!(loses(&differences, "text-rotation"));
    let unread = differences.iter().any(|difference| {
        matches!(&difference.subject, ConversionSubject::Diagnostic(_))
            && difference.effect != ConversionEffect::Rewrite
    });
    assert!(unread, "{differences:?}");
    let page = source.model().slides()[0];
    assert!(source.model().slide_animations(page).unwrap().is_empty());
    let id = named(&result, "s9");
    assert_eq!(result.model().effective_box(id).unwrap().text(), "AB");
    // The source keeps what it had.
    assert_eq!(
        source
            .model()
            .effective_box(named(&source, "s9"))
            .unwrap()
            .rotation,
        1_800_000
    );
}

/// Each of these places was asked of Microsoft PowerPoint 16.0.20625, which shows the text elsewhere
/// when the file states them in another way.
#[test]
fn text_is_described_where_powerpoint_reads_it() {
    let line = |own: &str, run: &str| {
        format!(r#"<a:p><a:pPr{own}/><a:r><a:rPr{run}/><a:t>AB</a:t></a:r></a:p>"#)
    };
    let number = r#"<a:p><a:pPr marL="342900" indent="-342900"><a:buAutoNum type="arabicPeriod" startAt="4"/></a:pPr><a:r><a:t>AB</a:t></a:r></a:p>"#;
    let shapes = [
        (10, r#" vert="vert" anchor="ctr""#, line("", "")),
        (11, r#" vert="vert270" anchor="t""#, line("", "")),
        (12, "", line(r#" algn="r" rtl="1""#, r#" spc="600""#)),
        (13, "", number.to_owned() + number),
    ]
    .map(|(id, body, text)| shape(id, id * 360_000, "rect", body, &text))
    .concat();
    let (source, saved, _) = write(&deck(&shapes, ""));
    let xml = content(&saved);
    let result = open(&saved);
    let found = |name: &str| {
        let id = named(&result, name);
        result.model().effective_box(id).unwrap()
    };
    for (name, writing, vertical, mode, side) in [
        (
            "s10",
            BoxWriting::Vertical,
            BoxVertical::Center,
            "sideways-rl",
            "center",
        ),
        (
            "s11",
            BoxWriting::Vertical270,
            BoxVertical::Top,
            "sideways-lr",
            "right",
        ),
    ] {
        assert_eq!(
            (found(name).writing, found(name).vertical),
            (writing, vertical)
        );
        let lines = xml.split("paragraph-properties").skip(1);
        let stated = format!(r#"writing-mode="{mode}""#);
        assert!(
            lines
                .map(|s| s.split('>').next().unwrap())
                .any(|s| s.contains(&stated)),
            "{mode}"
        );
        assert!(xml.contains(&format!(r#"textarea-horizontal-align="{side}""#)));
        let boxes = xml.split("graphic-properties").skip(1);
        let stated = format!(r#"writing-mode="{mode}""#);
        for own in boxes.filter(|own| own.contains(&stated)) {
            assert!(!own.contains(r#"vertical-align="middle""#), "{mode}");
        }
    }
    let id = named(&source, "s12");
    let old = source.model().effective_box(id).unwrap();
    let new = found("s12");
    assert_eq!(new.paragraphs[0].alignment, old.paragraphs[0].alignment);
    let side = match old.paragraphs[0].alignment {
        Alignment::Start => "right",
        _ => "left",
    };
    assert!(xml.contains(&format!(r#"text-align="{side}""#)));
    assert_eq!(new.paragraphs[0].formats[0].format.spacing, Some(120));
    assert!(xml.contains(r#"letter-spacing="6.00pt""#));
    let list = found("s13").paragraphs[1].flow.numbering.clone().unwrap();
    assert_eq!((list.restart, list.levels[0].start), (None, 4));
}

#[test]
fn notes_of_every_master_name_their_page() {
    // PowerPoint does not open the file when a master has notes without a page layout.
    let (_, saved, _) = write(&deck("", ""));
    let mut text = String::new();
    let mut file = ZipArchive::new(Cursor::new(saved)).unwrap();
    let mut part = file.by_name("styles.xml").unwrap();
    part.read_to_string(&mut text).unwrap();
    let tags: Vec<_> = text
        .split(":notes")
        .skip(1)
        .step_by(2)
        .map(|notes| notes.split('>').next().unwrap())
        .collect();
    assert!(!tags.is_empty());
    for tag in tags {
        assert!(tag.contains("page-layout-name"), "{tag}");
    }
}

#[test]
fn a_page_with_a_transition_and_effects_has_one_animation_element() {
    // PowerPoint joins the following slides to a page that has two.
    let text = "<a:p><a:r><a:t>AB</a:t></a:r></a:p>";
    let fade = r#"<p:transition spd="slow"><p:fade/></p:transition><p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst><p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst><p:par><p:cTn id="3" fill="hold"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="4" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="5" presetID="1" presetClass="entr" presetSubtype="0" fill="hold" nodeType="clickEffect"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:set><p:cBhvr><p:cTn id="6" dur="1" fill="hold"/><p:tgtEl><p:spTgt spid="9"/></p:tgtEl><p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="visible"/></p:to></p:set></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#;
    let (source, saved, _) = write(&deck(&shape(9, 720_000, "rect", "", text), fade));
    let page = source.model().slides()[0];
    assert_eq!(source.model().slide_animations(page).unwrap().len(), 1);
    let xml = content(&saved);
    let document = roxmltree::Document::parse(&xml).unwrap();
    let slide = document
        .descendants()
        .find(|node| node.tag_name().name() == "page")
        .unwrap();
    let animation = "urn:oasis:names:tc:opendocument:xmlns:animation:1.0";
    let count = slide
        .children()
        .filter(|node| node.tag_name().namespace() == Some(animation))
        .count();
    assert_eq!(count, 1);
    let result = open(&saved);
    let copy = result.model().slides()[0];
    assert_eq!(result.model().slide_animations(copy).unwrap().len(), 1);
    assert_eq!(
        result.model().slide_transition(copy).unwrap().effect,
        source.model().slide_transition(page).unwrap().effect
    );
}
