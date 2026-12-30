use std::num::NonZeroU32;

use super::*;
use crate::{OdfVersion, Package};
use eoc_model::{
    PlaceholderKind::{Body, Date, Footer, Header, SlideImage, SlideNumber, Title},
    SlideResize,
};

mod placeholders;

const PROFILES: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

const fn size(w: u64, h: u64) -> SlideSize {
    SlideSize {
        width_emu: w * 36_000,
        height_emu: h * 36_000,
    }
}

const fn bounds(x: i64, y: i64, w: u64, h: u64) -> SlideRect {
    SlideRect {
        left_emu: x * 36_000,
        top_emu: y * 36_000,
        width_emu: w * 36_000,
        height_emu: h * 36_000,
    }
}

const fn slot(kind: PlaceholderKind) -> Placeholder {
    Placeholder { kind, index: None }
}

fn sample(version: OdfVersion) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Show, version)?;
    let common = r##"<office:styles>
<style:style style:name="NT" style:family="presentation"><style:text-properties fo:font-weight="bold" fo:font-size="14pt" fo:color="#225577"/></style:style>
<style:presentation-page-layout style:name="PL">
<p:placeholder p:object="title" svg:x="20mm" svg:y="20mm" svg:width="160mm" svg:height="40mm"/>
<p:placeholder p:object="outline" svg:x="12mm" svg:y="70mm" svg:width="200mm" svg:height="90mm"/>
</style:presentation-page-layout>
</office:styles>
<office:automatic-styles>
<style:page-layout style:name="nl"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm" style:print-orientation="portrait"/></style:page-layout>
<style:page-layout style:name="hl"><style:page-layout-properties fo:page-width="29.7cm" fo:page-height="21cm" style:print-orientation="landscape"/></style:page-layout>
<style:style style:name="M" style:family="drawing-page">
<style:drawing-page-properties p:display-header="true" p:display-date-time="true" p:display-page-number="true" p:display-footer="true"/>
</style:style>
<style:style style:name="N" style:family="drawing-page">
<style:drawing-page-properties d:fill="solid" d:fill-color="#223344" p:display-header="false" p:display-footer="true" p:display-page-number="true"/>
</style:style>
<style:style style:name="H" style:family="drawing-page">
<style:drawing-page-properties d:fill="solid" d:fill-color="#667788" p:display-header="true" p:display-footer="false" p:display-page-number="false"/>
</style:style>"##;
    let masters = r#"<style:handout-master style:page-layout-name="hl" d:style-name="H" p:use-header-name="H" p:use-footer-name="F" p:use-date-time-name="D">
<d:page-thumbnail d:page-number="1" svg:x="10mm" svg:y="30mm" svg:width="120mm" svg:height="90mm"/>
<d:page-thumbnail d:page-number="2" svg:x="150mm" svg:y="30mm" svg:width="120mm" svg:height="90mm"/>
<d:frame p:class="header" svg:x="20mm" svg:y="10mm" svg:width="80mm" svg:height="10mm"><d:text-box><t:p><p:header/></t:p></d:text-box></d:frame>
</style:handout-master>
<style:master-page style:name="Default" style:page-layout-name="pm1" d:style-name="M">
<d:frame p:class="title" svg:x="10mm" svg:y="10mm" svg:width="180mm" svg:height="32mm"><d:text-box/></d:frame>
<d:frame p:class="footer" svg:x="10mm" svg:y="168mm" svg:width="100mm" svg:height="8mm"><d:text-box><t:p><p:footer/></t:p></d:text-box></d:frame>
<d:frame p:class="header" svg:x="10mm" svg:y="2mm" svg:width="100mm" svg:height="6mm"><d:text-box><t:p><p:header/></t:p></d:text-box></d:frame>
<d:frame p:class="date-time" svg:x="132mm" svg:y="168mm" svg:width="64mm" svg:height="8mm"><d:text-box><t:p><p:date-time/></t:p></d:text-box></d:frame>
<d:frame p:class="page-number" svg:x="208mm" svg:y="168mm" svg:width="20mm" svg:height="8mm"><d:text-box><t:p><t:page-number>1</t:page-number></t:p></d:text-box></d:frame>
<p:notes style:page-layout-name="nl" d:style-name="N" p:use-header-name="H" p:use-footer-name="F" p:use-date-time-name="D">
<d:page-thumbnail d:page-number="1" svg:x="20mm" svg:y="30mm" svg:width="160mm" svg:height="120mm"/>
<d:frame p:class="notes" p:style-name="NT" svg:x="20mm" svg:y="170mm" svg:width="160mm" svg:height="95mm"><d:text-box/></d:frame>
<d:frame p:class="footer" svg:x="15mm" svg:y="270mm" svg:width="75mm" svg:height="8mm"><d:text-box><t:p><p:footer/></t:p></d:text-box></d:frame>
</p:notes>
</style:master-page>"#;
    let styles=parts.text(STYLES)?
        .replace("<office:document-styles ",&format!(r#"<office:document-styles xmlns:d="{DRAW}" xmlns:p="{PRESENTATION}" xmlns:svg="{SVG}" xmlns:fo="{FO}" xmlns:t="{TEXT}" "#))
        .replace("25.4cm","24cm").replace("19.05cm","18cm")
        .replace("<office:automatic-styles>",common)
        .replace(r#"<style:master-page style:name="Default" style:page-layout-name="pm1"/>"#,masters);
    parts.set(STYLES, styles)?;
    let drawing = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}">
<s:style s:name="D" s:family="drawing-page"><s:drawing-page-properties p:display-footer="false" p:display-page-number="false" p:display-header="true" p:display-date-time="true" p:background-objects-visible="true"/></s:style>
<s:style s:name="N2" s:family="drawing-page"><s:drawing-page-properties p:display-header="true" p:display-footer="true"/></s:style>
</office:automatic-styles><office:body>"#
    );
    let pages = r#"<p:header-decl p:name="H">EOC</p:header-decl>
<p:footer-decl p:name="F">形式</p:footer-decl>
<p:footer-decl p:name="N">1</p:footer-decl>
<p:date-time-decl p:name="D" p:source="fixed">2026</p:date-time-decl>
<draw:page draw:name="1" draw:master-page-name="Default" draw:style-name="D" p:presentation-page-layout-name="PL" p:use-footer-name="F" p:use-header-name="H" p:use-date-time-name="D">
<p:notes draw:style-name="N2" p:use-footer-name="N"><draw:page-thumbnail draw:page-number="1" svg:x="30mm" svg:y="20mm" svg:width="160mm" svg:height="120mm"/>
<draw:frame p:class="notes" svg:x="30mm" svg:y="160mm" svg:width="150mm" svg:height="100mm"><draw:text-box><text:p>初版往返校验文本</text:p></draw:text-box></draw:frame></p:notes></draw:page>
<draw:page draw:name="2" draw:master-page-name="Default" draw:style-name="D" p:use-footer-name="F" p:use-header-name="H" p:use-date-time-name="D"/>"#;
    let content = parts
        .text(CONTENT)?
        .replace(
            "<office:document-content ",
            &format!(r#"<office:document-content xmlns:p="{PRESENTATION}" "#),
        )
        .replace("<office:body>", &drawing)
        .replace(crate::odf::slides::blank(), pages);
    parts.set(CONTENT, content)?;
    Ok(parts)
}

fn check_paper(model: &Model) -> Result<()> {
    assert_eq!(model.slide_setup().notes_size, Some(size(210, 297)));
    let notes = model.notes_master();
    assert_eq!(notes.size, Some(size(210, 297)));
    assert_eq!(notes.background, Some([0x22, 0x33, 0x44]));
    assert_eq!(
        notes.field(SlideImage).unwrap().frame,
        Some(bounds(20, 30, 160, 120))
    );
    let body = notes.field(Body).unwrap();
    assert_eq!(body.frame, Some(bounds(20, 170, 160, 95)));
    assert_eq!(body.format.bold, Some(true));
    assert_eq!(body.format.font_size_hundredths_pt, NonZeroU32::new(1400));
    assert_eq!(body.format.color_rgb, Some([0x22, 0x55, 0x77]));
    assert!(notes.field(Header).is_none());
    assert_eq!(notes.fields[&Header].text.as_deref(), Some("EOC"));
    assert_eq!(notes.field(Footer).unwrap().text.as_deref(), Some("形式"));
    assert_eq!(
        notes.field(Footer).unwrap().frame,
        Some(bounds(15, 270, 75, 8))
    );
    assert_eq!(notes.field(Date).unwrap().text.as_deref(), Some("2026"));
    assert_eq!(notes.field(SlideNumber).unwrap().visibility, Some(true));
    let [first, second] = *model.slides() else {
        panic!()
    };
    assert_eq!(model.notes_layout(second)?, notes);
    assert_eq!(model.slide_notes(first)?, "初版往返校验文本");
    let local = model.notes_layout(first)?;
    assert_eq!(local.size, notes.size);
    assert_eq!(local.background, notes.background);
    assert_eq!(
        local.field(SlideImage).unwrap().frame,
        Some(bounds(30, 20, 160, 120))
    );
    assert_eq!(
        local.field(Body).unwrap().frame,
        Some(bounds(30, 160, 150, 100))
    );
    assert_eq!(local.field(Body).unwrap().format, body.format);
    assert_eq!(local.field(Header).unwrap().text.as_deref(), Some("EOC"));
    assert_eq!(local.field(Footer).unwrap().text.as_deref(), Some("1"));
    assert_eq!(
        local.field(Footer).unwrap().frame,
        notes.field(Footer).unwrap().frame
    );
    let handout = model.handout_master();
    assert_eq!(handout.size, Some(size(297, 210)));
    assert_eq!(handout.background, Some([0x66, 0x77, 0x88]));
    assert_eq!(
        handout.thumbnails,
        [bounds(10, 30, 120, 90), bounds(150, 30, 120, 90)]
    );
    assert_eq!(handout.field(Header).unwrap().text.as_deref(), Some("EOC"));
    assert_eq!(
        handout.field(Header).unwrap().frame,
        Some(bounds(20, 10, 80, 10))
    );
    assert!(handout.field(Footer).is_none());
    assert_eq!(handout.fields[&Footer].text.as_deref(), Some("形式"));
    assert_eq!(handout.field(Date).unwrap().text.as_deref(), Some("2026"));
    assert!(handout.field(SlideNumber).is_none());
    Ok(())
}

fn check_display(model: &Model, edited: bool) -> Result<()> {
    for (index, &id) in model.slides().iter().enumerate() {
        let override_first = edited && index == 0;
        let display = model.slide_display(id)?;
        assert_eq!(display.show_footer, override_first);
        assert_eq!(display.show_slide_number, override_first);
        assert_eq!(display.show_master_shapes, !override_first);
        assert_eq!(display.show_header, !override_first);
        assert_eq!(display.show_date, !override_first);
        assert_eq!(
            model.slide_field(id, Header)?,
            (!override_first).then_some("EOC")
        );
        assert_eq!(
            model.slide_field(id, Date)?,
            (!override_first).then_some("2026")
        );
        assert_eq!(
            model.slide_field(id, Footer)?,
            override_first.then_some("形势")
        );
        let page = model.page_design(id)?;
        assert_eq!(
            page.layer.placeholder_text[&slot(Footer)],
            if override_first { "形势" } else { "形式" }
        );
    }
    Ok(())
}

#[test]
fn shared_declarations_and_drawing_page_switches_are_private_to_the_edited_page() -> Result<()> {
    for profile in PROFILES {
        let original = sample(profile)?;
        let (pkg, doc) = Package::open(&original.encode()?)?;
        let start = doc.snapshot()?;
        check_display(start.model(), false)?;
        check_paper(start.model())?;
        let first = start.model().slides()[0];
        let updated = doc.edit(start.version(), |tx| {
            let mut page = tx.model().page_design(first)?.clone();
            page.layer.show_header = Some(false);
            page.layer.show_footer = Some(true);
            page.layer.show_date = Some(false);
            page.layer.show_slide_number = Some(true);
            page.layer.show_master_shapes = Some(false);
            page.layer
                .placeholder_text
                .insert(slot(Footer), "形势".into());
            tx.set_page_design(first, page)
        })?;
        check_display(updated.model(), true)?;
        let bytes = pkg.encode(&updated)?;
        let parts = Parts::read(&bytes)?;
        assert_eq!(parts.text(STYLES)?, original.text(STYLES)?);
        let content = parse(parts.text(CONTENT)?)?;
        let declarations = content
            .descendants()
            .filter(|n| n.has_tag_name((PRESENTATION, "footer-decl")))
            .map(|n| {
                (
                    n.attribute((PRESENTATION, "name")).unwrap(),
                    n.text().unwrap(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let mut pages = content
            .descendants()
            .filter(|n| n.has_tag_name((DRAW, "page")));
        let first = pages.next().unwrap();
        let second = pages.next().unwrap();
        let key = first.attribute((PRESENTATION, "use-footer-name")).unwrap();
        assert_ne!(key, "F");
        assert_eq!(declarations[key], "形势");
        assert_eq!(declarations["F"], "形式");
        assert_eq!(declarations["N"], "1");
        assert_eq!(
            second.attribute((PRESENTATION, "use-footer-name")),
            Some("F")
        );
        assert_ne!(
            first.attribute((DRAW, "style-name")),
            second.attribute((DRAW, "style-name"))
        );
        let reopened = Package::open(&bytes)?.1.snapshot()?;
        check_paper(reopened.model())?;
        check_display(reopened.model(), true)?;
        let undo = doc.undo(updated.version())?;
        check_display(undo.model(), false)?;
        let reverted = Parts::read(&pkg.encode(&undo)?)?;
        for path in [CONTENT, STYLES] {
            assert_eq!(reverted.text(path)?, original.text(path)?);
        }
    }
    Ok(())
}

#[test]
fn resizing_updates_physical_master_and_layout_geometry_but_leaves_notes_and_handout_paper_alone()
-> Result<()> {
    for version in PROFILES {
        let original = sample(version)?;
        let (pkg, doc) = Package::open(&original.encode()?)?;
        let start = doc.snapshot()?;
        let model = start.model();
        assert_eq!(model.slide_size(), Some(size(240, 180)));
        let [first, second] = *model.slides() else {
            panic!()
        };
        assert_eq!(
            model.placeholder_frame(first, slot(Title))?,
            Some(bounds(20, 20, 160, 40))
        );
        assert_eq!(
            model.placeholder_frame(first, slot(Body))?,
            Some(bounds(12, 70, 200, 90))
        );
        assert_eq!(
            model.placeholder_frame(second, slot(Title))?,
            Some(bounds(10, 10, 180, 32))
        );
        assert_eq!(
            model.placeholder_frame(first, slot(Footer))?,
            Some(bounds(10, 168, 100, 8))
        );
        let resized = doc.edit(start.version(), |tx| {
            tx.resize_slides(size(120, 180), SlideResize::Fit)
        })?;
        let encoded = pkg.encode(&resized)?;
        let reopened = Package::open(&encoded)?.1.snapshot()?;
        for snapshot in [&resized, &reopened] {
            let model = snapshot.model();
            let [first, second] = *model.slides() else {
                panic!()
            };
            assert_eq!(model.slide_size(), Some(size(120, 180)));
            assert_eq!(
                model.placeholder_frame(first, slot(Title))?,
                Some(bounds(10, 55, 80, 20))
            );
            assert_eq!(
                model.placeholder_frame(first, slot(Body))?,
                Some(bounds(6, 80, 100, 45))
            );
            assert_eq!(
                model.placeholder_frame(second, slot(Title))?,
                Some(bounds(5, 50, 90, 16))
            );
            assert_eq!(
                model.placeholder_frame(first, slot(Footer))?,
                Some(bounds(5, 129, 50, 4))
            );
            check_paper(model)?;
            check_display(model, false)?;
        }
        let undo = doc.undo(resized.version())?;
        let reverted = Parts::read(&pkg.encode(&undo)?)?;
        for path in [CONTENT, STYLES] {
            assert_eq!(reverted.text(path)?, original.text(path)?);
        }
    }
    Ok(())
}

#[test]
fn duplicate_or_missing_field_declarations_never_resolve_to_another_field_type() -> Result<()> {
    for version in PROFILES {
        for (old, new) in [
            (r#"p:use-footer-name="F""#, r#"p:use-footer-name="H""#),
            (
                r#"<p:footer-decl p:name="N">"#,
                r#"<p:footer-decl p:name="F">"#,
            ),
        ] {
            let mut parts = sample(version)?;
            let modified = parts.text(CONTENT)?.replacen(old, new, 1);
            parts.set(CONTENT, modified)?;
            assert!(matches!(
                Package::open(&parts.encode()?),
                Err(Error::InvalidPackage)
            ));
        }
    }
    Ok(())
}

#[test]
fn replacing_header_and_date_declarations_and_resizing_notes_does_not_reassign_the_handout()
-> Result<()> {
    for version in PROFILES {
        let mut source = sample(version)?;
        for path in [CONTENT, STYLES] {
            let xml = source
                .text(path)?
                .replace(
                    r#"p:use-header-name="H""#,
                    r#"p:use-header-name="EOCShow1""#,
                )
                .replace(
                    r#"<p:header-decl p:name="H""#,
                    r#"<p:header-decl p:name="EOCShow1""#,
                );
            source.set(path, xml)?;
        }
        let (pkg, doc) = Package::open(&source.encode()?)?;
        let start = doc.snapshot()?;
        let [first, second] = *start.model().slides() else {
            panic!()
        };
        let changed = doc.edit(start.version(), |tx| {
            let mut a = tx.model().page_design(first)?.clone();
            a.layer
                .placeholder_text
                .insert(slot(Header), "1 & 2".into());
            a.layer.placeholder_text.remove(&slot(Footer));
            tx.set_page_design(first, a)?;
            let mut b = tx.model().page_design(second)?.clone();
            b.layer.placeholder_text.insert(slot(Date), "2027".into());
            tx.set_page_design(second, b)?;
            let mut setup = tx.model().slide_setup();
            setup.notes_size = Some(size(200, 280));
            tx.set_slide_setup(setup)
        })?;
        let data = pkg.encode(&changed)?;
        let parts = Parts::read(&data)?;
        let xml = parse(parts.text(CONTENT)?)?;
        let date = xml
            .descendants()
            .find(|n| n.has_tag_name((PRESENTATION, "date-time-decl")) && n.text() == Some("2027"))
            .unwrap();
        assert_eq!(date.attribute((PRESENTATION, "source")), Some("fixed"));
        let reopened = Package::open(&data)?.1.snapshot()?;
        let model = reopened.model();
        let [a, b] = *model.slides() else { panic!() };
        assert_eq!(model.slide_field(a, Header)?, Some("1 & 2"));
        assert_eq!(model.slide_field(b, Header)?, Some("EOC"));
        assert_eq!(model.slide_field(a, Date)?, Some("2026"));
        assert_eq!(model.slide_field(b, Date)?, Some("2027"));
        assert!(
            !model
                .page_design(a)?
                .layer
                .placeholder_text
                .contains_key(&slot(Footer))
        );
        assert_eq!(
            model.page_design(b)?.layer.placeholder_text[&slot(Footer)],
            "形式"
        );
        assert_eq!(model.slide_setup().notes_size, Some(size(200, 280)));
        assert_eq!(model.slide_size(), Some(size(240, 180)));
        assert_eq!(model.notes_layout(a)?.size, Some(size(200, 280)));
        assert_eq!(
            model
                .notes_layout(a)?
                .field(Header)
                .unwrap()
                .text
                .as_deref(),
            Some("EOC")
        );
        assert_eq!(model.notes_layout(b)?.size, Some(size(200, 280)));
        assert_eq!(model.handout_master(), start.model().handout_master());
        assert_eq!(model.slide_notes(a)?, start.model().slide_notes(first)?);
    }
    Ok(())
}

#[test]
fn reordered_notes_follow_their_slide_and_handout_slots_follow_page_numbers() -> Result<()> {
    for profile in PROFILES {
        let mut input = sample(profile)?;
        let styles = input
            .text(STYLES)?
            .replace(
                r#"d:page-number="1" svg:x="10mm""#,
                r#"d:page-number="2" svg:x="10mm""#,
            )
            .replace(
                r#"d:page-number="2" svg:x="150mm""#,
                r#"d:page-number="1" svg:x="150mm""#,
            );
        input.set(STYLES, styles.clone())?;
        let (pkg, doc) = Package::open(&input.encode()?)?;
        let start = doc.snapshot()?;
        let ids = start.model().slides();
        let handout = start.model().handout_master();
        assert_eq!(
            handout.thumbnails,
            [bounds(150, 30, 120, 90), bounds(10, 30, 120, 90)]
        );
        let moved = doc.edit(start.version(), |tx| tx.move_slide(ids[1], 0))?;
        let bytes = pkg.encode(&moved)?;
        let parts = Parts::read(&bytes)?;
        assert_eq!(parts.text(STYLES)?, styles);
        let xml = parse(parts.text(CONTENT)?)?;
        let thumbnail = xml
            .descendants()
            .find(|n| n.has_tag_name((DRAW, "page-thumbnail")))
            .unwrap();
        assert_eq!(thumbnail.attribute((DRAW, "page-number")), Some("2"));
        let (pkg, reopened) = Package::open(&bytes)?;
        let check = reopened.snapshot()?;
        let model = check.model();
        assert_eq!(model.handout_master(), handout);
        assert_eq!(model.notes_master(), start.model().notes_master());
        assert_eq!(
            model.notes_layout(model.slides()[1])?,
            start.model().notes_layout(ids[0])?
        );
        assert_eq!(model.slide_notes(model.slides()[1])?, "初版往返校验文本");
        let restored = reopened.edit(check.version(), |tx| tx.move_slide(model.slides()[1], 0))?;
        let reencoded = pkg.encode(&restored)?;
        assert_eq!(Parts::read(&reencoded)?.text(STYLES)?, styles);
        let saved = Package::open(&reencoded)?.1.snapshot()?;
        assert_eq!(
            saved.model().slide_notes(saved.model().slides()[0])?,
            "初版往返校验文本"
        );
        assert_eq!(saved.model().handout_master(), handout);
    }
    Ok(())
}

#[test]
fn unnumbered_handout_thumbnails_take_unused_positions_in_document_order() -> Result<()> {
    for profile in PROFILES {
        for (left, right, reversed) in [("", "", false), ("2", "", true), ("", "1", true)] {
            let mut parts = sample(profile)?;
            let mut styles = parts.text(STYLES)?.to_owned();
            for (n, x, value) in [(1, 10, left), (2, 150, right)] {
                let attr = if value.is_empty() {
                    String::new()
                } else {
                    format!(r#"d:page-number="{value}" "#)
                };
                styles = styles.replace(
                    &format!(r#"d:page-number="{n}" svg:x="{x}mm""#),
                    &format!(r#"{attr}svg:x="{x}mm""#),
                );
            }
            parts.set(STYLES, styles)?;
            let state = Package::open(&parts.encode()?)?.1.snapshot()?;
            let mut expected = [bounds(10, 30, 120, 90), bounds(150, 30, 120, 90)];
            if reversed {
                expected.reverse();
            }
            assert_eq!(state.model().handout_master().thumbnails, expected);
        }
        let mut parts = sample(profile)?;
        let duplicate = parts
            .text(STYLES)?
            .replace(r#"d:page-number="2""#, r#"d:page-number="1""#);
        parts.set(STYLES, duplicate)?;
        assert!(matches!(
            Package::open(&parts.encode()?),
            Err(Error::InvalidPackage)
        ));
    }
    Ok(())
}
