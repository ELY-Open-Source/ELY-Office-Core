use super::*;
use crate::{OdfVersion, Package};
use eoc_model::{Alignment, Drawing, EditTarget, Shape};

mod scripts;
mod soft_breaks;

const PROFILES: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn sample(profile: OdfVersion) -> Result<Parts> {
    let mut parts = odf::blank(DocumentApp::Show, profile)?;
    let common = format!(
        r#"<office:styles xmlns:fo="{FO}" xmlns:u="urn:1">
<style:style style:name="pr1" style:family="presentation">
<style:graphic-properties fo:padding-top="0.1cm"/>
<style:text-properties fo:font-weight="bold" u:v="11"/>
</style:style>
<style:presentation-page-layout style:name="L"><p:placeholder xmlns:p="{PRESENTATION}" p:object="outline"/></style:presentation-page-layout>
</office:styles><office:automatic-styles>"#
    );
    let master = format!(
        r#"<style:master-page style:name="Default" style:page-layout-name="pm1">
<d:frame xmlns:d="{DRAW}" xmlns:p="{PRESENTATION}" p:class="outline" p:style-name="pr1"><d:text-box/></d:frame>
</style:master-page>"#
    );
    let styles = parts
        .text(STYLES)?
        .replace("<office:automatic-styles>", &common)
        .replace(
            r#"<style:master-page style:name="Default" style:page-layout-name="pm1"/>"#,
            &master,
        );
    parts.set(STYLES, styles)?;
    let automatic = format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:fo="{FO}">
<s:style s:name="pr2" s:family="presentation" s:parent-style-name="pr1">
<s:graphic-properties draw:textarea-vertical-align="middle" s:shrink-to-fit="true">
<s:columns fo:column-count="2" fo:column-gap="0.2cm"/></s:graphic-properties></s:style>
<s:style s:name="T1" s:family="text"><s:text-properties fo:font-weight="normal"/></s:style>
</office:automatic-styles><office:body>"#
    );
    let page = format!(
        r#"<draw:page xmlns:p="{PRESENTATION}" draw:master-page-name="Default" p:presentation-page-layout-name="L">
<draw:frame p:class="outline" p:style-name="pr2" svg:width="6cm" svg:height="3cm">
<draw:text-box><text:p>形式<text:span text:style-name="T1">123</text:span></text:p><text:p>EOC</text:p></draw:text-box>
</draw:frame></draw:page>"#
    );
    let content = parts
        .text(CONTENT)?
        .replace("<office:body>", &automatic)
        .replace(super::super::blank(), &page);
    parts.set(CONTENT, content)?;
    Ok(parts)
}

#[test]
fn odp_master_role_and_page_overrides_remain_independent() -> Result<()> {
    for profile in PROFILES {
        let source = sample(profile)?;
        let (pkg, doc) = Package::open(&source.encode()?)?;
        let initial = doc.snapshot()?;
        let model = initial.model();
        let id = model.order()[0];
        let page = model.slides()[0];
        let resolved = model.effective_box(id)?;
        assert_eq!(resolved.text(), "形式123\nEOC");
        assert_eq!(resolved.margins, [36_000, 0, 0, 0]);
        assert_eq!(resolved.vertical, BoxVertical::Center);
        assert_eq!(resolved.fit, BoxFit::Shrink { minimum: 1_000 });
        assert_eq!((resolved.columns, resolved.column_gap), (2, 72_000));
        assert_eq!(resolved.paragraphs[0].formats[0].format.bold, Some(true));
        assert_eq!(resolved.paragraphs[0].formats[1].format.bold, Some(false));
        let changed = doc.edit(initial.version(), |tx| {
            let mut design = tx.model().slide_design().clone();
            let layer = &mut design.masters.get_mut("Default").unwrap().layer;
            layer.background = Some(SlidePaint::Fill(Fill::Solid([1, 2, 3, 255])));
            let role = Placeholder {
                kind: PlaceholderKind::Body,
                index: None,
            };
            layer
                .placeholders
                .get_mut(&role)
                .unwrap()
                .paragraph
                .format
                .italic = Some(true);
            tx.set_slide_design(design)
        })?;
        let data = pkg.encode(&changed)?;
        let out = Parts::read(&data)?;
        assert!(out.text(STYLES)?.contains(r#"u:v="11""#));
        assert_eq!(out.text(CONTENT)?, source.text(CONTENT)?);
        let (_, doc2) = Package::open(&data)?;
        let reopened = doc2.snapshot()?;
        let object = reopened.model().order()[0];
        assert_eq!(
            reopened.model().effective_box(object)?,
            changed.model().effective_box(id)?
        );
        assert_eq!(
            reopened
                .model()
                .slide_background(reopened.model().slides()[0])?,
            Some(Fill::Solid([1, 2, 3, 255]))
        );
        let modified = doc.edit(changed.version(), |tx| {
            let mut local = tx.model().box_design(id)?.unwrap().clone();
            local.properties.fit = Some(BoxFit::ResizeShape);
            local.properties.columns = Some(3);
            local.paragraphs.entry(1).or_default().alignment = Some(Alignment::End);
            tx.set_box_design(id, local)?;
            tx.replace_utf8(EditTarget::Object(id), &[(0..6, "形势")])?;
            tx.set_text_format(
                id,
                6..8,
                Format {
                    bold: Some(true),
                    ..Default::default()
                },
            )?;
            let mut properties = tx.model().page_design(page)?.clone();
            properties.layer.background = Some(SlidePaint::Fill(Fill::Solid([4, 5, 6, 255])));
            tx.set_page_design(page, properties)
        })?;
        let (_, doc3) = Package::open(&pkg.encode(&modified)?)?;
        let saved = doc3.snapshot()?;
        let actual = saved.model().effective_box(saved.model().order()[0])?;
        assert_eq!(actual, modified.model().effective_box(id)?);
        assert_eq!(actual.paragraphs[1].alignment, Alignment::End);
        assert_eq!(
            saved.model().slide_background(saved.model().slides()[0])?,
            Some(Fill::Solid([4, 5, 6, 255]))
        );
        let undone = doc.undo(modified.version())?;
        assert_eq!(
            Parts::read(&pkg.encode(&undone)?)?.text(CONTENT)?,
            source.text(CONTENT)?
        );
    }
    Ok(())
}

fn list() -> eoc_model::Numbering {
    use eoc_model::{ListLevel, ListSuffix, Marker, NumberFormat, Numbering};
    let levels = std::array::from_fn::<_, 2, _>(|i| ListLevel {
        marker: Marker::Number(NumberFormat::Decimal),
        pattern: if i == 0 {
            "%1.".into()
        } else {
            "%1.%2.".into()
        },
        start: 1,
        restart_after: None,
        suffix: ListSuffix::Tab,
        alignment: None,
        tab: None,
        format: Format::default(),
        indent: Some((i as i32 + 1) * 720),
        first_line: Some(-360),
    });
    Numbering {
        instance: "L1".into(),
        level: 0,
        restart: Some(3),
        levels: levels.into(),
    }
}

#[test]
fn odp_new_master_page_list_restart_and_independent_direct_format() -> Result<()> {
    for profile in PROFILES {
        let parts = odf::blank(DocumentApp::Show, profile)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let original = doc.snapshot()?;
        let page = original.model().slides()[0];
        let snapshot = doc.edit(original.version(), |tx| {
            let mut design = tx.model().slide_design().clone();
            let mut master = SlideMaster::default();
            master.layer.background = Some(SlidePaint::Fill(Fill::Solid([4, 5, 6, 255])));
            design.masters.insert("M2".into(), master);
            design.layouts.insert(
                "M2".into(),
                SlideLayout {
                    master: "M2".into(),
                    ..Default::default()
                },
            );
            tx.set_slide_design(design)?;
            tx.set_page_design(
                page,
                PageDesign {
                    layout: Some("M2".into()),
                    ..Default::default()
                },
            )?;
            let id = tx.insert_on_slide(
                page,
                Drawing {
                    left_emu: 63_500,
                    top_emu: 127_000,
                    width_emu: 1_270_000,
                    height_emu: 635_000,
                    shape: Shape::TextBox("EOC\n形式".into()),
                },
            )?;
            let mut design = BoxDesign::default();
            design.properties.columns = Some(2);
            design.properties.margins = [Some(1), Some(2), Some(3), Some(4)];
            design.properties.column_gap = Some(12_700);
            design.properties.vertical = Some(BoxVertical::Bottom);
            design.properties.fit = Some(BoxFit::ResizeShape);
            design.properties.wrap = Some(true);
            design.properties.paragraph.format.italic = Some(true);
            let first = design.paragraphs.entry(0).or_default();
            first.flow.numbering = Some(list());
            first.flow.before = Some(100);
            let second = design.paragraphs.entry(1).or_default();
            second.alignment = Some(Alignment::End);
            second.flow.numbering = Some(eoc_model::Numbering {
                level: 1,
                restart: None,
                ..list()
            });
            tx.set_box_design(id, design)?;
            tx.set_text_format(
                id,
                4..10,
                Format {
                    italic: Some(false),
                    color_rgb: Some([1, 2, 3]),
                    ..Default::default()
                },
            )
        })?;
        let bytes = pkg.encode(&snapshot)?;
        let out = Parts::read(&bytes)?;
        assert_eq!(
            out.text(CONTENT)?
                .matches("<text:numbered-paragraph ")
                .count(),
            2
        );
        let (_, saved) = Package::open(&bytes)?;
        let loaded = saved.snapshot()?;
        assert_eq!(
            snapshot.model().slide_design(),
            loaded.model().slide_design()
        );
        let id = loaded.model().order()[0];
        let old = snapshot.model().order()[0];
        assert_eq!(
            loaded.model().box_design(id)?,
            snapshot.model().box_design(old)?
        );
        assert_eq!(
            loaded.model().text_formats(id)?,
            snapshot.model().text_formats(old)?
        );
        assert_eq!(
            loaded
                .model()
                .slide_background(loaded.model().slides()[0])?,
            Some(Fill::Solid([4, 5, 6, 255]))
        );
        let rejected = doc.edit(snapshot.version(), |tx| {
            let mut local = tx.model().box_design(old)?.unwrap().clone();
            local.properties.fit = Some(BoxFit::Scaled {
                scale: 72_000,
                line_reduction: 2_000,
            });
            tx.set_box_design(old, local)
        })?;
        assert!(matches!(pkg.encode(&rejected), Err(Error::Unrepresentable)));
        let undone = doc.undo(rejected.version())?;
        assert_eq!(
            Parts::read(&pkg.encode(&undone)?)?.text(CONTENT)?,
            out.text(CONTENT)?
        );
    }
    Ok(())
}

#[test]
fn odp_native_lists_in_frames_preserve_nested_levels_when_rewritten() -> Result<()> {
    for profile in PROFILES {
        let mut parts = odf::blank(DocumentApp::Show, profile)?;
        let levels = flow::levels::xml(&list().levels)?;
        let auto = format!(
            r#"<office:automatic-styles xmlns:style="{STYLE}" xmlns:fo="{FO}">
<text:list-style style:name="L">{levels}</text:list-style></office:automatic-styles><office:body>"#
        );
        let page = r#"<draw:page draw:master-page-name="Default"><draw:frame svg:width="5cm" svg:height="3cm"><draw:text-box>
<text:list text:style-name="L" xml:id="L1"><text:list-item text:start-value="3"><text:p>EOC</text:p>
<text:list><text:list-item><text:p>形式</text:p></text:list-item></text:list></text:list-item></text:list>
</draw:text-box></draw:frame></draw:page>"#;
        let content = parts
            .text(CONTENT)?
            .replace("<office:body>", &auto)
            .replace(super::super::blank(), page);
        parts.set(CONTENT, content)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let resolved = initial.model().effective_box(id)?;
        assert_eq!(resolved.text(), "EOC\n形式");
        assert_eq!(resolved.paragraphs[0].flow.numbering, Some(list()));
        assert_eq!(resolved.paragraphs[1].level, 1);
        let edited = doc.edit(initial.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(4..10, "形势")])
        })?;
        let (_, doc2) = Package::open(&pkg.encode(&edited)?)?;
        let saved = doc2.snapshot()?;
        let result = saved.model().effective_box(saved.model().order()[0])?;
        assert_eq!(result.text(), "EOC\n形势");
        assert_eq!(result.paragraphs, resolved.paragraphs);
    }
    Ok(())
}

#[test]
fn odp_unknown_run_style_stays_bound_when_the_master_changes() -> Result<()> {
    for profile in PROFILES {
        let mut parts = sample(profile)?;
        let source = parts.text(CONTENT)?.replace(
            r#"fo:font-weight="normal""#,
            r#"fo:font-weight="normal" xmlns:u="urn:1" u:mode="2""#,
        );
        parts.set(CONTENT, source.clone())?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        assert!(initial.model().diagnostics().any(
            |d| d.kind == DiagnosticKind::UnsupportedObject && d.location.object() == Some(id)
        ));
        assert!(
            doc.edit(initial.version(), |tx| tx
                .replace_utf8(EditTarget::Object(id), &[(6..9, "456")]))
                .is_err()
        );
        assert_eq!(doc.snapshot()?.version(), initial.version());
        let edited = doc.edit(initial.version(), |tx| {
            let mut d = tx.model().slide_design().clone();
            d.masters.get_mut("Default").unwrap().layer.background = Some(SlidePaint::None);
            tx.set_slide_design(d)
        })?;
        let data = pkg.encode(&edited)?;
        assert_eq!(Parts::read(&data)?.text(CONTENT)?, source);
        let (_, saved) = Package::open(&data)?;
        let snapshot = saved.snapshot()?;
        let value = snapshot
            .model()
            .effective_box(snapshot.model().order()[0])?;
        assert_eq!(value.text(), "形式123\nEOC");
        assert_eq!(value.paragraphs[0].formats[1].format.bold, Some(false));
    }
    Ok(())
}
