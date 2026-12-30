use std::num::NonZeroU32;

use super::*;
use crate::{DocumentApp, Package};
use eoc_model::{PlaceholderKind::*, SlideSize};

mod mapping;

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const MAIN: &str = "ppt/presentation.xml";
const SLIDE: &str = "ppt/slides/slide1.xml";
const THEME: &str = "ppt/theme/theme1.xml";
const MASTER: &str = "ppt/notesMasters/notesMaster7.xml";
const HANDOUT: &str = "ppt/handoutMasters/handoutMaster3.xml";
const LOCAL: &str = "ppt/notesSlides/notesSlide4.xml";
const MAP: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;

fn rect(left_emu: i64, top_emu: i64, width_emu: u64, height_emu: u64) -> SlideRect {
    SlideRect {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
    }
}

fn shape(
    id: u32,
    name: &str,
    kind: &str,
    index: u32,
    frame: Option<SlideRect>,
    body: &str,
) -> String {
    let geometry = frame
        .map(|frame| {
            let SlideRect {
                left_emu: x,
                top_emu: y,
                width_emu: w,
                height_emu: h,
            } = frame;
            format!(r#"<a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm>"#)
        })
        .unwrap_or_default();
    let text = if body.is_empty() {
        String::new()
    } else {
        format!(r#"<p:txBody><a:bodyPr/><a:lstStyle/><a:p>{body}</a:p></p:txBody>"#)
    };
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr/><p:nvPr><p:ph type="{kind}" idx="{index}"/></p:nvPr></p:nvSpPr><p:spPr>{geometry}</p:spPr>{text}</p:sp>"#
    )
}

fn page(
    class: Conformance,
    kind: &str,
    background: &str,
    shapes: &[String],
    extra: &str,
) -> String {
    let p = class.presentation();
    let a = class.drawing();
    let bg = if background.is_empty() {
        String::new()
    } else {
        format!(r#"<p:bg><p:bgPr><a:solidFill>{background}</a:solidFill></p:bgPr></p:bg>"#)
    };
    let tree = crate::slides::EMPTY_TREE
        .replace("</p:spTree>", &format!("{}</p:spTree>", shapes.concat()));
    format!(
        r#"<p:{kind} xmlns:p="{p}" xmlns:a="{a}"><p:cSld>{bg}{tree}</p:cSld>{extra}</p:{kind}>"#
    )
}

fn notes(class: Conformance) -> String {
    let frames = [
        shape(
            2,
            "sldNum",
            "sldImg",
            8,
            Some(rect(600_000, 700_000, 5_400_000, 3_000_000)),
            "",
        ),
        shape(
            3,
            "hdr",
            "body",
            9,
            Some(rect(600_000, 4_000_000, 5_400_000, 3_600_000)),
            r#"<a:r><a:rPr i="1"/><a:t>1</a:t></a:r>"#,
        ),
        shape(
            4,
            "sldImg",
            "ftr",
            2,
            Some(rect(200_000, 8_300_000, 1_500_000, 260_000)),
            r#"<a:r><a:rPr sz="1200"/><a:t>EOC</a:t></a:r>"#,
        ),
        shape(
            5,
            "body",
            "hdr",
            3,
            Some(rect(210_000, 150_000, 750_000, 270_000)),
            r#"<a:r><a:t>形式</a:t></a:r>"#,
        ),
        shape(
            6,
            "dt",
            "sldNum",
            4,
            Some(rect(4_900_000, 8_300_000, 520_000, 250_000)),
            r#"<a:fld id="{11111111-1111-1111-1111-111111111111}" type="slidenum"><a:rPr b="1"/><a:t>17</a:t></a:fld>"#,
        ),
        shape(
            7,
            "ftr",
            "dt",
            5,
            Some(rect(4_900_000, 150_000, 1_000_000, 250_000)),
            r#"<a:r><a:t>2026</a:t></a:r>"#,
        ),
    ];
    let style = r#"<p:hf hdr="0" ftr="1" dt="1" sldNum="1"/>
<p:notesStyle><a:lvl1pPr><a:defRPr sz="1800" b="1"><a:solidFill><a:schemeClr val="accent1"/></a:solidFill><a:latin typeface="+mj-lt"/></a:defRPr></a:lvl1pPr></p:notesStyle>"#;
    page(
        class,
        "notesMaster",
        r#"<a:schemeClr val="accent2"/>"#,
        &frames,
        &format!("{MAP}{style}"),
    )
}

fn handout(class: Conformance) -> String {
    let frames = [
        shape(
            2,
            "body",
            "sldImg",
            9,
            Some(rect(300_000, 900_000, 3_000_000, 2_000_000)),
            "",
        ),
        shape(
            3,
            "sldNum",
            "sldImg",
            4,
            Some(rect(300_000, 3_300_000, 3_000_000, 2_000_000)),
            "",
        ),
        shape(
            4,
            "dt",
            "sldImg",
            6,
            Some(rect(300_000, 5_700_000, 3_000_000, 2_000_000)),
            "",
        )
        .replace(r#"name="dt""#, r#"name="dt" hidden="1""#),
        shape(
            5,
            "sldImg",
            "hdr",
            8,
            Some(rect(450_000, 150_000, 1_400_000, 300_000)),
            r#"<a:pPr><a:defRPr sz="1100" i="1"/></a:pPr><a:r><a:rPr sz="1500"><a:solidFill><a:srgbClr val="FF7744"/></a:solidFill></a:rPr><a:t>形势</a:t></a:r>"#,
        ),
        shape(
            6,
            "hdr",
            "ftr",
            3,
            Some(rect(400_000, 8_500_000, 1_500_000, 320_000)),
            r#"<a:r><a:t>1</a:t></a:r>"#,
        ),
        shape(
            7,
            "ftr",
            "dt",
            2,
            Some(rect(4_900_000, 150_000, 0, 250_000)),
            r#"<a:r><a:t>2</a:t></a:r>"#,
        ),
    ];
    let extra = format!(r#"{MAP}<p:hf hdr="1" ftr="0" dt="1" sldNum="0"/>"#);
    page(
        class,
        "handoutMaster",
        r#"<a:srgbClr val="112233"/>"#,
        &frames,
        &extra,
    )
}

fn local(class: Conformance) -> String {
    // Each explicit index and name refers to a different notes master placeholder.
    let frames = [
        shape(
            2,
            "body",
            "ftr",
            9,
            None,
            r#"<a:r><a:rPr b="1"/><a:t>3</a:t></a:r>"#,
        ),
        shape(
            3,
            "hdr",
            "dt",
            3,
            Some(rect(5_000_000, 120_000, 1_100_000, 275_000)),
            "",
        ),
        shape(4, "ftr", "sldImg", 2, None, ""),
        shape(
            5,
            "sldImg",
            "body",
            8,
            None,
            r#"<a:r><a:rPr b="0" sz="2200"/><a:t>初版往返校验文本</a:t></a:r>"#,
        ),
    ];
    page(
        class,
        "notes",
        "",
        &frames,
        r#"<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>"#,
    )
}

fn sample(class: Conformance) -> Result<Parts> {
    let mut parts = crate::opc::build(DocumentApp::Show, class, |b| {
        crate::slides::blank(b)?;
        for (path, kind, xml) in [
            (MASTER, "notesMaster", notes(class)),
            (HANDOUT, "handoutMaster", handout(class)),
            (LOCAL, "notesSlide", local(class)),
        ] {
            let mime =
                format!("application/vnd.openxmlformats-officedocument.presentationml.{kind}+xml");
            b.part(path, &mime, xml)?;
        }
        b.rel(MAIN, "rN", "notesMaster", MASTER)?;
        b.rel(MAIN, "rH", "handoutMaster", HANDOUT)?;
        b.rel(MASTER, "rT", "theme", THEME)?;
        b.rel(HANDOUT, "rT", "theme", THEME)?;
        b.rel(SLIDE, "rN", "notesSlide", LOCAL)?;
        b.rel(LOCAL, "rS", "slide", SLIDE)?;
        b.rel(LOCAL, "rN", "notesMaster", MASTER)
    })?;
    let main = parts.text(MAIN)?.replace(
        "<p:sldIdLst>",
        r#"<p:notesMasterIdLst><p:notesMasterId r:id="rN"/></p:notesMasterIdLst>
<p:handoutMasterIdLst><p:handoutMasterId r:id="rH"/></p:handoutMasterIdLst>
<p:sldIdLst>"#,
    );
    parts.set(MAIN, main)?;
    Ok(parts)
}

fn check_masters(model: &Model) {
    assert_eq!(
        model.slide_setup().notes_size,
        Some(SlideSize {
            width_emu: 6_858_000,
            height_emu: 9_144_000
        })
    );
    let notes = model.notes_master();
    assert_eq!(notes.background, Some([0xd5, 0x64, 0x42]));
    assert!(notes.thumbnails.is_empty());
    assert_eq!(
        notes.field(SlideImage).unwrap().frame,
        Some(rect(600_000, 700_000, 5_400_000, 3_000_000))
    );
    let body = notes.field(Body).unwrap();
    assert_eq!(
        body.frame,
        Some(rect(600_000, 4_000_000, 5_400_000, 3_600_000))
    );
    assert_eq!(body.text, None);
    assert_eq!(body.format.font_size_hundredths_pt, NonZeroU32::new(1800));
    assert_eq!(body.format.font_family.as_deref(), Some("Arial"));
    assert_eq!(body.format.color_rgb, Some([0, 0x75, 0x6b]));
    assert_eq!(body.format.bold, Some(true));
    assert_eq!(body.format.italic, Some(true));
    assert!(notes.field(Header).is_none());
    assert_eq!(notes.fields[&Header].text.as_deref(), Some("形式"));
    assert_eq!(notes.field(Footer).unwrap().text.as_deref(), Some("EOC"));
    assert_eq!(notes.field(Date).unwrap().text.as_deref(), Some("2026"));
    let number = notes.field(SlideNumber).unwrap();
    assert_eq!(number.text.as_deref(), Some("17"));
    assert_eq!(number.format.bold, Some(true));

    let handout = model.handout_master();
    assert_eq!(handout.background, Some([0x11, 0x22, 0x33]));
    assert_eq!(
        handout.thumbnails,
        [
            rect(300_000, 900_000, 3_000_000, 2_000_000),
            rect(300_000, 3_300_000, 3_000_000, 2_000_000),
        ]
    );
    let header = handout.field(Header).unwrap();
    assert_eq!(header.text.as_deref(), Some("形势"));
    assert_eq!(
        header.frame,
        Some(rect(450_000, 150_000, 1_400_000, 300_000))
    );
    assert_eq!(header.format.font_size_hundredths_pt, NonZeroU32::new(1500));
    assert_eq!(header.format.italic, Some(true));
    assert_eq!(header.format.color_rgb, Some([0xff, 0x77, 0x44]));
    for kind in [Footer, Date, SlideNumber, Body, SlideImage] {
        assert!(handout.field(kind).is_none(), "{kind:?}");
    }
    assert_eq!(handout.fields[&Footer].text.as_deref(), Some("1"));
    assert_eq!(handout.fields[&Date].visibility, Some(false));
}

fn check_local(model: &Model, text: &str) -> Result<()> {
    let slide = model.slides()[0];
    assert!(model.order().is_empty());
    assert_eq!(model.slide_notes(slide)?, text);
    let local = model.notes_layout(slide)?;
    assert_eq!(local.background, model.notes_master().background);
    assert_eq!(
        local.field(SlideImage),
        model.notes_master().field(SlideImage)
    );
    assert_eq!(
        local.field(SlideNumber),
        model.notes_master().field(SlideNumber)
    );
    assert!(local.field(Header).is_none());
    let body = local.field(Body).unwrap();
    assert_eq!(
        body.frame,
        Some(rect(600_000, 4_000_000, 5_400_000, 3_600_000))
    );
    assert_eq!(body.format.bold, Some(false));
    assert_eq!(body.format.italic, Some(true));
    assert_eq!(body.format.font_size_hundredths_pt, NonZeroU32::new(2200));
    assert_eq!(body.format.color_rgb, Some([0, 0x75, 0x6b]));
    assert_eq!(body.format.font_family.as_deref(), Some("Arial"));
    let footer = local.field(Footer).unwrap();
    assert_eq!(
        footer.frame,
        Some(rect(200_000, 8_300_000, 1_500_000, 260_000))
    );
    assert_eq!(footer.text.as_deref(), Some("3"));
    assert_eq!(footer.format.bold, Some(true));
    assert_eq!(footer.format.font_size_hundredths_pt, NonZeroU32::new(1200));
    let date = local.field(Date).unwrap();
    assert_eq!(
        date.frame,
        Some(rect(5_000_000, 120_000, 1_100_000, 275_000))
    );
    assert_eq!(date.text.as_deref(), Some("2026"));
    Ok(())
}

#[test]
fn notes_and_handout_use_distinct_masters_and_local_type_overrides_across_edit_and_reopen()
-> Result<()> {
    for class in CLASSES {
        let original = sample(class)?;
        let (package, doc) = Package::open(&original.encode()?)?;
        let start = doc.snapshot()?;
        check_masters(start.model());
        check_local(start.model(), "初版往返校验文本")?;
        let page = start.model().slides()[0];
        let changed = doc.edit(start.version(), |tx| {
            tx.set_slide_notes(page, "形式".into())
        })?;
        let bytes = package.encode(&changed)?;
        let encoded = Parts::read(&bytes)?;
        for path in [MASTER, HANDOUT, SLIDE, THEME] {
            assert_eq!(original.text(path)?, encoded.text(path)?);
        }
        let expected = original.text(LOCAL)?.replace("初版往返校验文本", "形式");
        assert_eq!(encoded.text(LOCAL)?, expected);
        let reopened = Package::open(&bytes)?.1.snapshot()?;
        check_masters(reopened.model());
        check_local(reopened.model(), "形式")?;
        check_local(start.model(), "初版往返校验文本")?;
    }
    Ok(())
}

#[test]
fn inherited_and_local_paper_backgrounds_and_unplaced_notes_stay_separate() -> Result<()> {
    for class in CLASSES {
        let mut original = sample(class)?;
        let background =
            r#"<p:bg><p:bgPr><a:solidFill><a:srgbClr val="663311"/></a:solidFill></p:bgPr></p:bg>"#;
        let xml = original
            .text(LOCAL)?
            .replace("<p:spTree>", &format!("{background}<p:spTree>"));
        original.set(LOCAL, xml)?;
        let (package, doc) = Package::open(&original.encode()?)?;
        let start = doc.snapshot()?;
        let first = start.model().slides()[0];
        let next = doc.edit(start.version(), |tx| {
            let second = tx.insert_slide(1)?;
            tx.set_slide_notes(second, "EOC".into())
        })?;
        for state in [&start, &next] {
            assert_eq!(
                state.model().notes_layout(first)?.background,
                Some([0x66, 0x33, 0x11])
            );
            check_masters(state.model());
        }
        let bytes = package.encode(&next)?;
        let saved = Parts::read(&bytes)?;
        for part in [MASTER, LOCAL, HANDOUT] {
            assert_eq!(original.text(part)?, saved.text(part)?);
        }
        let opened = Package::open(&bytes)?.1.snapshot()?;
        let model = opened.model();
        check_masters(model);
        let [first, second] = *model.slides() else {
            panic!()
        };
        assert_eq!(model.slide_notes(first)?, "初版往返校验文本");
        assert_eq!(
            model.notes_layout(first)?.background,
            Some([0x66, 0x33, 0x11])
        );
        assert_eq!(model.slide_notes(second)?, "EOC");
        assert_eq!(model.notes_layout(second)?, model.notes_master());
    }
    Ok(())
}

#[test]
fn a_master_relationship_cannot_substitute_for_another_type_or_hide_a_missing_target() -> Result<()>
{
    for class in CLASSES {
        for key in ["rN", "rX"] {
            let mut original = sample(class)?;
            let main = original
                .text(MAIN)?
                .replace(r#"r:id="rH""#, &format!(r#"r:id="{key}""#));
            original.set(MAIN, main)?;
            assert!(matches!(
                Package::open(&original.encode()?),
                Err(Error::InvalidPackage)
            ));
        }
    }
    Ok(())
}
