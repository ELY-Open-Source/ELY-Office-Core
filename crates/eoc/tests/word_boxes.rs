//! Boxes with text in Word files: both forms of them, the text in them, and what a save does to them.
use std::io::{Cursor, Write};

use eoc::model::{
    Alignment, BoxVertical, BoxWriting, Drawing, EMU_PER_PT, EditTarget, Format, HorizontalOrigin,
    Model, Object, ObjectId, ParagraphFormat, ReferenceKind, ReviewDecision, RunningPages,
    Snapshot, StoryBox, StoryId, UnreadKind, WrapMode,
};
use eoc::{
    ConversionEffect, FileError, FileFormat, FindScope, OdfVersion, SaveTarget, Search,
    SearchOptions, Session,
};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

type Result<T> = std::result::Result<T, FileError>;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";
const MAIN: &str = "word/document.xml";
/// One black dot.
const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";

fn p(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

/// A shape of DrawingML that stands beside the text, without the text of its box.
fn shape(text: &str, body: &str) -> String {
    format!(
        r#"<w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="7" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>381000</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>12700</wp:posOffset></wp:positionV><wp:extent cx="2286000" cy="1397000"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapSquare wrapText="bothSides"/><wp:docPr id="1" name="Box"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="2286000" cy="1397000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>{text}{body}</wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing>"#
    )
}

fn vml(content: &str, style: &str, inner: &str) -> String {
    format!(
        r#"<w:pict><v:shape id="Box" style="position:absolute;margin-left:30pt;margin-top:1in;width:180pt;height:110pt;z-index:7;{style}"><v:textbox {inner}><w:txbxContent>{content}</w:txbxContent></v:textbox><w10:wrap type="square"/></v:shape></w:pict>"#
    )
}

fn txbx(content: &str) -> String {
    format!("<wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx>")
}

/// A run with a box as Word writes it: the shape, and a copy for older programs.
fn both(content: &str, copy: &str) -> String {
    format!(
        r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps">{}</mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent></w:r>"#,
        shape(&txbx(content), "<wps:bodyPr/>"),
        vml(copy, "", "")
    )
}

fn boxed(content: &str) -> String {
    both(content, content)
}

/// A paragraph with this run between two words.
fn around(run: &str) -> String {
    format!(
        r#"<w:p><w:r><w:t>left</w:t></w:r>{run}<w:r><w:t xml:space="preserve"> right</w:t></w:r></w:p>"#
    )
}

fn docx(body: &str, header: Option<&str>) -> Result<Vec<u8>> {
    let root = format!(
        r#"xmlns:w="{W}" xmlns:r="{R}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:w10="urn:schemas-microsoft-com:office:word""#
    );
    let level = r#"<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>"#;
    let mut types = format!(
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="{MIME}.document.main+xml"/><Override PartName="/word/numbering.xml" ContentType="{MIME}.numbering+xml"/>"#
    );
    let mut links = format!(
        r#"<Relationship Id="n" Type="{R}/numbering" Target="numbering.xml"/><Relationship Id="g" Type="{R}/image" Target="g.gif"/>"#
    );
    let mut parts = vec![(
        "word/numbering.xml",
        format!(
            r#"<w:numbering {root}><w:abstractNum w:abstractNumId="0">{level}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
        ),
    )];
    let mut section = String::new();
    if let Some(header) = header {
        types +=
            &format!(r#"<Override PartName="/word/header.xml" ContentType="{MIME}.header+xml"/>"#);
        links += &format!(r#"<Relationship Id="h" Type="{R}/header" Target="header.xml"/>"#);
        section += r#"<w:headerReference w:type="default" r:id="h"/>"#;
        parts.push(("word/header.xml", format!("<w:hdr {root}>{header}</w:hdr>")));
    }
    types += r#"<Default Extension="gif" ContentType="image/gif"/>"#;
    let package = "http://schemas.openxmlformats.org/package/2006";
    parts.extend([
        (
            "[Content_Types].xml",
            format!(r#"<Types xmlns="{package}/content-types">{types}</Types>"#),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="{package}/relationships"><Relationship Id="d" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>"#
            ),
        ),
        (
            "word/_rels/document.xml.rels",
            format!(r#"<Relationships xmlns="{package}/relationships">{links}</Relationships>"#),
        ),
        (
            MAIN,
            format!(
                "<w:document {root}><w:body>{body}<w:sectPr>{section}</w:sectPr></w:body></w:document>"
            ),
        ),
    ]);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(data.as_bytes())?;
    }
    zip.start_file("word/g.gif", SimpleFileOptions::default())?;
    zip.write_all(GIF)?;
    Ok(zip.finish()?.into_inner())
}

fn open(bytes: &[u8]) -> Result<(Session<'_>, Snapshot)> {
    let mut session = Session::default();
    let handle = session.open_bytes(bytes)?;
    let snapshot = session.document(handle)?.snapshot()?;
    Ok((session, snapshot))
}

fn part(bytes: &[u8], name: &str) -> Result<String> {
    let mut session = Session::default();
    let handle = session.open_bytes(bytes)?;
    Ok(String::from_utf8(session.part(handle, name)?.to_vec()).unwrap())
}

fn text(model: &Model, id: ObjectId) -> Result<&str> {
    match model.object(id)? {
        Object::Paragraph(text) => Ok(text),
        object => panic!("{object:?} is no paragraph"),
    }
}

fn texts(model: &Model, id: ObjectId) -> Result<Vec<&str>> {
    (model.box_blocks(id).iter())
        .map(|&id| text(model, id))
        .collect()
}

fn held(model: &Model, id: ObjectId) -> Result<(&Drawing, &StoryBox)> {
    let object = model.object(id)?;
    match object {
        Object::Drawing(drawing) => Ok((drawing, object.story_box().unwrap())),
        _ => panic!("{object:?} is no box"),
    }
}

#[test]
fn a_box_is_read_with_its_own_paragraphs() -> Result<()> {
    let listed = |text: &str| {
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let table = format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="900"/><w:gridCol w:w="900"/></w:tblGrid><w:tr><w:tc>{}</w:tc><w:tc>{}</w:tc></w:tr></w:tbl>"#,
        p("a"),
        p("b")
    );
    let field = r#"<w:p><w:fldSimple w:instr=" PAGE "><w:r><w:t>4</w:t></w:r></w:fldSimple></w:p>"#;
    let changed = r#"<w:p><w:r><w:t>kept</w:t></w:r><w:ins w:id="5" w:author="A" w:date="2024-01-01T00:00:00Z"><w:r><w:t xml:space="preserve"> new</w:t></w:r></w:ins></w:p>"#;
    let content = [
        r#"<w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:rPr><w:b/></w:rPr><w:t>Bold</w:t></w:r></w:p>"#,
        &listed("one"),
        &table,
        field,
        changed,
    ]
    .concat();
    let body = [p("before"), around(&boxed(&content)), p("behind")].concat();
    let file = docx(&body, None)?;
    let (_, snapshot) = open(&file)?;
    let model = snapshot.model();
    let &[before, holder, frame, behind] = model.order() else {
        panic!("{:?}", model.order());
    };
    assert_eq!(text(model, before)?, "before");
    assert_eq!(text(model, holder)?, "left right");
    assert_eq!(text(model, behind)?, "behind");
    assert_eq!(model.picture_anchor(frame)?, Some((holder, 4)));
    assert_eq!(model.boxes(), [frame]);

    let (drawing, form) = held(model, frame)?;
    assert_eq!((drawing.left_emu, drawing.top_emu), (381_000, 12_700));
    assert_eq!(
        (drawing.width_emu, drawing.height_emu),
        (2_286_000, 1_397_000)
    );
    assert!(form.same_form(&StoryBox::new([45_720, 91_440, 45_720, 91_440])));
    let layout = model.picture_layout(frame)?.unwrap();
    assert_eq!(layout.wrap, WrapMode::Square);
    assert_eq!(layout.horizontal, HorizontalOrigin::Column);
    assert_eq!(model.picture_layer(frame)?, Some(7));

    let &[bold, one, grid, page, new] = form.blocks() else {
        panic!("{:?}", form.blocks());
    };
    for &id in form.blocks() {
        assert_eq!(model.story_of(id), Some(StoryId::Box(frame)));
        assert_eq!(model.box_of(id), Some(frame));
        assert_eq!(model.cell_of(id), None);
    }
    assert_eq!(text(model, bold)?, "Bold");
    assert_eq!(model.text_formats(bold)?[0].format.bold, Some(true));
    assert!(model.paragraph_format(bold)?.alignment.is_some());
    assert!(model.resolved_paragraph(one)?.1.numbering.is_some());
    let Object::Table(cells) = model.object(grid)? else {
        panic!("no table");
    };
    let inner = cells.story(0, 1)[0];
    assert_eq!(text(model, inner)?, "b");
    assert_eq!(model.box_of(inner), Some(frame));
    let fields = &model.paragraph_properties(page)?.references;
    assert!(matches!(fields[0].kind, ReferenceKind::Field(_)));
    assert_eq!(text(model, new)?, "kept new");
    assert_eq!(model.revisions(new)?.len(), 1);

    let all: Vec<_> = model.walk().collect();
    assert_eq!(all.len(), 4 + 5 + 2);
    assert!(model.walk_text().eq([before, holder, behind]));
    Ok(())
}

/// Word leaves an outdated copy as it is, so the copy says nothing about the box.
#[test]
fn only_the_shape_counts_where_a_copy_for_older_programs_says_something_else() -> Result<()> {
    let run = both(&(p("first") + &p("second")), &p("outdated"));
    let file = docx(&around(&run), None)?;
    let (_, snapshot) = open(&file)?;
    let model = snapshot.model();
    let [frame] = model.boxes()[..] else {
        panic!("{:?}", model.boxes());
    };
    assert_eq!(texts(model, frame)?, ["first", "second"]);
    Ok(())
}

#[test]
fn a_box_states_its_distances_its_place_for_the_text_and_its_direction() -> Result<()> {
    for (body, vertical, writing, grows, unbroken, insets) in [
        (
            r#"<wps:bodyPr anchor="ctr" lIns="1" tIns="2" rIns="3" bIns="4"/>"#,
            BoxVertical::Center,
            BoxWriting::Horizontal,
            false,
            false,
            [2, 3, 4, 1],
        ),
        (
            r#"<wps:bodyPr anchor="b" vert="vert270" wrap="none"><a:spAutoFit/></wps:bodyPr>"#,
            BoxVertical::Bottom,
            BoxWriting::Vertical270,
            true,
            true,
            [45_720, 91_440, 45_720, 91_440],
        ),
    ] {
        let run = format!("<w:r>{}</w:r>", shape(&txbx(&p("x")), body));
        let file = docx(&around(&run), None)?;
        let (_, snapshot) = open(&file)?;
        let model = snapshot.model();
        let form = held(model, model.boxes()[0])?.1;
        assert_eq!((form.vertical, form.writing), (vertical, writing));
        assert_eq!((form.grows, form.unbroken), (grows, unbroken));
        assert_eq!(form.insets, insets);
    }
    Ok(())
}

#[test]
fn a_box_of_an_old_file_is_read_like_a_new_one() -> Result<()> {
    let run = format!(
        "<w:r>{}</w:r>",
        vml(
            &(p("old") + &p("box")),
            "mso-wrap-distance-left:12pt;v-text-anchor:middle;rotation:90",
            r#"style="layout-flow:vertical;mso-layout-flow-alt:bottom-to-top" inset="1pt,,2pt,0""#
        )
    );
    let file = docx(&around(&run), None)?;
    let (_, snapshot) = open(&file)?;
    let model = snapshot.model();
    let [frame] = model.boxes()[..] else {
        panic!("{:?}", model.boxes());
    };
    assert_eq!(texts(model, frame)?, ["old", "box"]);
    let (drawing, form) = held(model, frame)?;
    let pt = EMU_PER_PT;
    assert_eq!((drawing.left_emu, drawing.top_emu), (30 * pt, 72 * pt));
    assert_eq!(i64::try_from(drawing.width_emu).unwrap(), 180 * pt);
    assert_eq!(form.insets.map(i64::from), [45_720, 2 * pt, 0, pt]);
    assert_eq!(form.vertical, BoxVertical::Center);
    assert_eq!(form.writing, BoxWriting::Vertical270);
    let layout = model.picture_layout(frame)?.unwrap();
    assert_eq!(layout.wrap, WrapMode::Square);
    assert_eq!(i64::from(layout.distances[3]), 12 * pt);
    assert_eq!(model.picture_layer(frame)?, Some(7));
    assert_eq!(model.drawing_style(frame)?.unwrap().angle, 90 * 60_000);
    Ok(())
}

#[test]
fn boxes_that_pass_their_text_on_know_their_place_in_the_chain() -> Result<()> {
    let first = format!(
        r#"<wps:txbx id="3"><w:txbxContent>{}</w:txbxContent></wps:txbx>"#,
        p("long")
    );
    let next = r#"<wps:linkedTxbx id="3" seq="1"/>"#;
    let run = |text: &str| format!("<w:r>{}</w:r>", shape(text, "<wps:bodyPr/>"));
    let file = docx(&around(&(run(&first) + &run(next))), None)?;
    let (_, snapshot) = open(&file)?;
    let model = snapshot.model();
    let mut found = Vec::new();
    for id in model.boxes() {
        found.push((held(model, id)?.1.chain, texts(model, id)?));
    }
    found.sort();
    assert_eq!(
        found,
        [(Some((3, 0)), vec!["long"]), (Some((3, 1)), Vec::new())]
    );
    Ok(())
}

#[test]
fn boxes_stand_in_cells_and_in_headers() -> Result<()> {
    let table = format!(
        r#"<w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="5000"/></w:tblGrid><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>"#,
        around(&boxed(&p("in a cell")))
    );
    let header = around(&boxed(&p("in a header")));
    let file = docx(&(table + &p("end")), Some(&header))?;
    let (session, snapshot) = open(&file)?;
    let model = snapshot.model();
    assert_eq!(model.boxes().len(), 2);
    let (mut cells, mut running) = (0, 0);
    for frame in model.boxes() {
        let block = model.box_blocks(frame)[0];
        match model.running_story(block) {
            Some(StoryId::Header { footer, pages, .. }) => {
                assert_eq!((footer, pages), (false, RunningPages::Odd));
                assert_eq!(text(model, block)?, "in a header");
                running += 1;
            }
            _ => {
                assert!(model.cell_of(frame).is_some());
                assert_eq!(text(model, block)?, "in a cell");
                cells += 1;
            }
        }
    }
    assert_eq!((cells, running), (1, 1));
    let saved = session.encode(&snapshot, SaveTarget::NewFile)?;
    for name in [MAIN, "word/header.xml"] {
        assert_eq!(part(&saved, name)?, part(&file, name)?);
    }
    Ok(())
}

fn bold() -> Format {
    Format {
        bold: Some(true),
        ..Format::default()
    }
}

/// Every edit beside a box leaves all bytes of the box, in both halves of it.
#[test]
fn edits_beside_a_box_keep_its_bytes() -> Result<()> {
    let run = both(&(p("inside") + &p("more")), &p("outdated"));
    let body = [p("before"), around(&run), p("behind")].concat();
    let file = docx(&body, None)?;
    type Edit = fn(
        &mut eoc::model::Transaction<'_>,
        &[ObjectId],
    ) -> std::result::Result<(), eoc::model::ModelError>;
    let edits: [(&str, Edit); 9] = [
        ("other paragraph", |tx, ids| {
            tx.replace_utf8(EditTarget::Object(ids[0]), &[(0..6, "new")])
        }),
        ("before the box", |tx, ids| {
            tx.replace_utf8(EditTarget::Object(ids[1]), &[(1..2, "xyz")])
        }),
        ("behind the box", |tx, ids| {
            tx.replace_utf8(EditTarget::Object(ids[1]), &[(5..6, "xyz")])
        }),
        ("alignment", |tx, ids| {
            let format = ParagraphFormat {
                alignment: Some(Alignment::End),
                ..tx.model().paragraph_format(ids[1])?
            };
            tx.set_paragraph_format(ids[1], format)
        }),
        ("bold text", |tx, ids| {
            tx.set_text_format(ids[1], 0..10, bold())
        }),
        ("bold before the box", |tx, ids| {
            tx.set_text_format(ids[1], 1..3, bold())
        }),
        ("bold behind the box", |tx, ids| {
            tx.set_text_format(ids[1], 5..8, bold())
        }),
        ("paragraph end before the box", |tx, ids| {
            tx.split_paragraph(ids[1], 2).map(|_| ())
        }),
        ("paragraph end behind the box", |tx, ids| {
            tx.split_paragraph(ids[1], 7).map(|_| ())
        }),
    ];
    for (name, edit) in edits {
        let mut session = Session::default();
        let handle = session.open_bytes(&file)?;
        let doc = session.document(handle)?;
        let base = doc.snapshot()?;
        let ids = base.model().order().to_vec();
        let changed = doc.edit(base.version(), |tx| edit(tx, &ids))?;
        let saved = session.encode(&changed, SaveTarget::NewFile);
        let saved = saved.unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let xml = part(&saved, MAIN)?;
        assert!(xml.contains(&run), "{name}");
        let (_, again) = open(&saved)?;
        let model = again.model();
        let [frame] = model.boxes()[..] else {
            panic!("{name}");
        };
        assert_eq!(texts(model, frame)?, ["inside", "more"], "{name}");
        let anchor = |model: &Model| -> Result<(String, usize)> {
            let (owner, at) = model.picture_anchor(model.boxes()[0])?.unwrap();
            Ok((text(model, owner)?.to_owned(), at))
        };
        assert_eq!(anchor(model)?, anchor(changed.model())?, "{name}");
    }
    Ok(())
}

/// Nothing may look saved that is not: a changed box is refused, and the same file goes on after an undo.
#[test]
fn a_changed_box_is_refused() -> Result<()> {
    let file = docx(&around(&boxed(&p("inside"))), None)?;
    let mut session = Session::default();
    let handle = session.open_bytes(&file)?;
    let doc = session.document(handle)?;
    let base = doc.snapshot()?;
    let frame = base.model().boxes()[0];
    let inner = base.model().box_blocks(frame)[0];
    let changed = doc.edit(base.version(), |tx| {
        tx.replace(inner, Object::Paragraph("other".into()))
    })?;
    assert!(session.encode(&changed, SaveTarget::NewFile).is_err());
    let undone = doc.undo(changed.version())?;
    let removed = doc.edit(undone.version(), |tx| tx.remove(frame).map(|_| ()))?;
    assert!(removed.model().object(inner).is_err());
    assert!(session.encode(&removed, SaveTarget::NewFile).is_err());
    let undone = doc.undo(removed.version())?;
    let saved = session.encode(&undone, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, MAIN)?, part(&file, MAIN)?);
    Ok(())
}

/// As long as a box is not drawn, it is named, its text is not searched and its changes stay open.
#[test]
fn a_box_that_is_not_drawn_is_named_and_left_alone() -> Result<()> {
    let changed = r#"<w:p><w:ins w:id="5" w:author="A" w:date="2024-01-01T00:00:00Z"><w:r><w:t>inside</w:t></w:r></w:ins></w:p>"#;
    let file = docx(&around(&boxed(changed)), None)?;
    let mut session = Session::default();
    let handle = session.open_bytes(&file)?;
    let doc = session.document(handle)?;
    let base = doc.snapshot()?;
    let kinds: Vec<_> = base.model().unread().iter().map(|item| item.kind).collect();
    assert_eq!(kinds, [UnreadKind::TextBox]);
    let search = Search::new("inside", SearchOptions::default()).unwrap();
    let hits = session.find_text(base.version(), &search, FindScope::Document, || false);
    assert!(hits.unwrap().is_empty());
    let decided = session
        .document(handle)?
        .review(base.version(), None, ReviewDecision::Accept)?;
    let saved = session.encode(&decided, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, MAIN)?, part(&file, MAIN)?);
    Ok(())
}

#[test]
fn a_conversion_names_the_box_and_keeps_the_text_around_it() -> Result<()> {
    let file = docx(&around(&boxed(&p("inside"))), None)?;
    let (session, snapshot) = open(&file)?;
    let plan = session.plan_conversion(&snapshot, FileFormat::Odt(OdfVersion::V1_4))?;
    let lost = (plan.differences().iter())
        .filter(|change| change.effect == ConversionEffect::Discard)
        .count();
    assert!(lost > 0);
    let saved = plan.encode_confirmed()?;
    let (_, copy) = open(&saved)?;
    let model = copy.model();
    assert!(model.boxes().is_empty());
    assert_eq!(text(model, model.order()[0])?, "left right");
    Ok(())
}

/// A picture in the text of a box is a block of that box.
#[test]
fn a_box_holds_pictures() -> Result<()> {
    let picture = r#"<w:p><w:r><w:t>with</w:t></w:r><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="381000" cy="254000"/><wp:docPr id="9" name="P"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="9" name=""/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="g"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="381000" cy="254000"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let file = docx(&around(&boxed(picture)), None)?;
    let (session, snapshot) = open(&file)?;
    let model = snapshot.model();
    let frame = *model.boxes().first().unwrap();
    let &[words, image] = model.box_blocks(frame) else {
        panic!("{:?}", model.box_blocks(frame));
    };
    assert_eq!(text(model, words)?, "with");
    assert_eq!(model.picture_anchor(image)?, Some((words, 4)));
    let saved = session.encode(&snapshot, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, MAIN)?, part(&file, MAIN)?);
    Ok(())
}
