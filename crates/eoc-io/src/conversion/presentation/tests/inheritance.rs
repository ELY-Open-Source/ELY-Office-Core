use super::*;
use crate::{Conformance, FileFormat, OdfVersion, Package};
use eoc_model::{Alignment, BoxThemeRun, Placeholder, PlaceholderKind, SlidePaint, ThemeFont};

const FORMATS: [FileFormat; 6] = [
    FileFormat::Pptx(Conformance::Strict),
    FileFormat::Pptx(Conformance::Transitional),
    FileFormat::Odp(OdfVersion::V1_2),
    FileFormat::Odp(OdfVersion::V1_3),
    FileFormat::Odp(OdfVersion::V1_4),
    FileFormat::Odp(OdfVersion::V1_4Extended),
];

fn text() -> Drawing {
    Drawing {
        left_emu: 360_000,
        top_emu: 360_000,
        width_emu: 2_540_000,
        height_emu: 720_000,
        shape: Shape::TextBox("EOC".into()),
    }
}

fn export(
    pkg: &Package,
    source: &Snapshot,
    first: SlideId,
    format: FileFormat,
) -> Result<Snapshot> {
    let plan = pkg.plan_slide_range(source, &[first], format, Default::default())?;
    assert!(
        plan.dependencies().is_empty(),
        "{format:?} {:?}",
        plan.dependencies()
    );
    let (_, next) = Package::open(&plan.encode()?)?;
    let saved = next.snapshot()?;
    assert_eq!(saved.model().slides().len(), 1);
    Ok(saved)
}

#[test]
fn selected_page_retains_the_master_background_without_a_page_override_or_any_boxes() -> Result<()>
{
    for format in FORMATS {
        let (package, doc) = Package::create(format)?;
        let first = doc.snapshot()?;
        let slide = first.model().slides()[0];
        let original = first.model().slide_layout(slide)?.unwrap();
        let mut design = first.model().slide_design().clone();
        let paint = Fill::Solid([26, 34, 41, 255]);
        design
            .masters
            .get_mut(&original.master)
            .unwrap()
            .layer
            .background = Some(SlidePaint::Fill(paint.clone()));
        let snapshot = doc.edit(first.version(), |tx| {
            tx.duplicate_slide(slide)?;
            tx.set_slide_design(design)
        })?;
        let (file, doc) = Package::open(&package.encode(&snapshot)?)?;
        let loaded = doc.snapshot()?;
        assert_eq!(loaded.model().slides().len(), 2);
        let id = loaded.model().slides()[0];
        assert!(loaded.model().page_design(id)?.layer.background.is_none());
        assert_eq!(loaded.model().slide_background(id)?, Some(paint.clone()));
        let saved = export(&file, &loaded, id, format)?;
        let model = saved.model();
        let page = model.slides()[0];
        assert!(model.order().is_empty());
        assert!(model.page_design(page)?.layer.background.is_none());
        assert_eq!(
            model.slide_master(page)?.unwrap().layer.background,
            Some(SlidePaint::Fill(paint.clone()))
        );
        assert_eq!(model.slide_background(page)?, Some(paint));
        assert_eq!(
            verify(first.model(), model, matches!(format, FileFormat::Odp(_))),
            Err(Error::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn inherited_text_and_layout_theme_slots_stay_live_without_run_formatting() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let format = FileFormat::Pptx(class);
        let (pkg, doc) = Package::create(format)?;
        let first = doc.snapshot()?;
        let slide = first.model().slides()[0];
        let base = doc.edit(first.version(), |tx| {
            tx.insert_on_slide(slide, text())?;
            Ok(())
        })?;
        let mut design = base.model().slide_design().clone();
        let key = base.model().page_design(slide)?.layout.as_ref().unwrap();
        let layout = design.layouts.get_mut(key).unwrap();
        let master = design.masters.get_mut(&layout.master).unwrap();
        let entry = &mut master.layer.text.paragraph;
        entry.format.bold = Some(true);
        entry.alignment = Some(Alignment::Center);
        entry.theme_color = Some(ThemeColor::Accent2);
        let styled_text = doc.edit(base.version(), |tx| tx.set_slide_design(design.clone()))?;
        assert!(styled(styled_text.model())?);
        assert_eq!(
            verify(styled_text.model(), base.model(), false),
            Err(Error::Unrepresentable)
        );
        let plain = export(&pkg, &styled_text, slide, format)?;
        assert_eq!(
            plain.model().effective_box(plain.model().order()[0])?,
            styled_text
                .model()
                .effective_box(styled_text.model().order()[0])?
        );
        design.layouts.get_mut(key).unwrap().layer.background =
            Some(SlidePaint::Theme(ThemeColor::Accent1));
        let theme = design.themes.values_mut().next().unwrap();
        theme.colors.insert(ThemeColor::Accent1, [31, 42, 83]);
        theme.colors.insert(ThemeColor::Accent2, [78, 111, 37]);
        let current = doc.edit(styled_text.version(), |tx| tx.set_slide_design(design))?;
        let out = export(&pkg, &current, slide, format)?;
        let model = out.model();
        let page = model.slides()[0];
        let id = model.order()[0];
        assert!(model.box_design(id)?.is_none());
        assert!(model.text_formats(id)?.is_empty());
        assert!(model.page_design(page)?.layer.background.is_none());
        assert_eq!(
            model.slide_layout(page)?.unwrap().layer.background,
            Some(SlidePaint::Theme(ThemeColor::Accent1))
        );
        assert_eq!(
            model.slide_background(page)?,
            Some(Fill::Solid([31, 42, 83, 255]))
        );
        let resolved = model.effective_box(id)?;
        assert_eq!(resolved.paragraphs[0].format.bold, Some(true));
        assert_eq!(resolved.paragraphs[0].format.color_rgb, Some([78, 111, 37]));
        assert_eq!(resolved.paragraphs[0].alignment, Alignment::Center);
        let changed = out.preview_edit(|tx| {
            let mut design = tx.model().slide_design().clone();
            let key = tx
                .model()
                .slide_master(page)?
                .unwrap()
                .theme
                .as_ref()
                .unwrap();
            design
                .themes
                .get_mut(key)
                .unwrap()
                .colors
                .insert(ThemeColor::Accent1, [1, 2, 3]);
            tx.set_slide_design(design)
        })?;
        assert_eq!(
            changed.model().slide_background(page)?,
            Some(Fill::Solid([1, 2, 3, 255]))
        );
        assert_eq!(
            verify(model, changed.model(), false),
            Err(Error::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn template_defaults_do_not_block_basic_text_or_empty_pages_in_either_direction() -> Result<()> {
    for (source, target) in [
        (FORMATS[0], FORMATS[2]),
        (FORMATS[1], FORMATS[5]),
        (FORMATS[3], FORMATS[1]),
        (FORMATS[4], FORMATS[0]),
    ] {
        let (file, doc) = Package::create(source)?;
        let initial = doc.snapshot()?;
        let page = initial.model().slides()[0];
        let empty = export(&file, &initial, page, target)?;
        assert!(empty.model().order().is_empty());
        let current = doc.edit(initial.version(), |tx| {
            tx.insert_on_slide(page, text())?;
            Ok(())
        })?;
        assert!(!styled(current.model())?);
        let saved = export(&file, &current, page, target)?;
        assert_eq!(
            saved
                .model()
                .effective_box(saved.model().order()[0])?
                .text(),
            "EOC"
        );
        let converted = file.plan_conversion(&current, target)?.encode_confirmed()?;
        let opened = Package::open(&converted)?.1.snapshot()?;
        assert_eq!(
            opened.model().object(opened.model().order()[0])?,
            &Object::Drawing(text())
        );
    }
    Ok(())
}

#[test]
fn cross_family_range_exports_use_live_masters_resolved_colours_and_editable_text() -> Result<()> {
    for (source, target) in [
        (FORMATS[0], FORMATS[2]),
        (FORMATS[1], FORMATS[3]),
        (FORMATS[0], FORMATS[4]),
        (FORMATS[1], FORMATS[5]),
    ] {
        let (file, doc) = Package::create(source)?;
        let initial = doc.snapshot()?;
        let page = initial.model().slides()[0];
        let mut design = initial.model().slide_design().clone();
        let layer = &mut design.masters.values_mut().next().unwrap().layer;
        layer.background = Some(SlidePaint::Theme(ThemeColor::Accent1));
        layer.text.paragraph.format.bold = Some(true);
        layer.text.paragraph.theme_color = Some(ThemeColor::Accent2);
        layer.text.paragraph.alignment = Some(Alignment::Center);
        let theme = design.themes.values_mut().next().unwrap();
        theme.colors.insert(ThemeColor::Accent1, [7, 8, 9]);
        theme.colors.insert(ThemeColor::Accent2, [5, 6, 7]);
        theme.colors.insert(ThemeColor::Accent3, [101, 102, 103]);
        let edited = doc.edit(initial.version(), |tx| {
            tx.set_slide_design(design)?;
            tx.insert_on_slide(page, text())?;
            let copy = tx.duplicate_slide(page)?;
            let mut local = tx.model().page_design(copy)?.clone();
            local.layer.background = Some(SlidePaint::Theme(ThemeColor::Accent3));
            tx.set_page_design(copy, local)
        })?;
        let (pkg, loaded) = Package::open(&file.encode(&edited)?)?;
        let before = loaded.snapshot()?;
        let pages = before.model().slides();
        assert!(
            before
                .model()
                .box_design(before.model().order()[0])?
                .is_none()
        );
        let plan =
            pkg.plan_slide_range(&before, &[pages[1], pages[0]], target, Default::default())?;
        assert!(plan.dependencies().is_empty(), "{:?}", plan.dependencies());
        let (converted, editable) = Package::open(&plan.encode()?)?;
        let middle = editable.snapshot()?;
        let m = middle.model();
        let [a, b] = m.slides() else {
            return Err(Error::InvalidPackage);
        };
        let base = Some(Fill::Solid([7, 8, 9, 255]));
        assert_eq!(
            m.slide_background(*a)?,
            Some(Fill::Solid([101, 102, 103, 255]))
        );
        assert_eq!(m.slide_background(*b)?, base);
        assert_eq!(m.page_design(*a)?.layout, m.page_design(*b)?.layout);
        assert!(m.page_design(*b)?.layer.background.is_none());
        let id = m.order()[0];
        assert!(m.text_formats(id)?.is_empty());
        let actual = m.effective_box(id)?;
        assert_eq!(actual.paragraphs[0].format.bold, Some(true));
        assert_eq!(actual.paragraphs[0].alignment, Alignment::Center);
        assert_eq!(actual.paragraphs[0].format.color_rgb, Some([5, 6, 7]));
        let next = editable.edit(middle.version(), |tx| {
            let mut local = tx.model().page_design(*a)?.clone();
            local.layer.background = None;
            tx.set_page_design(*a, local)?;
            tx.replace_utf8(eoc_model::EditTarget::Object(id), &[(0..3, "123")])
        })?;
        assert_eq!(next.model().slide_background(*a)?, base);
        let back = export(&converted, &next, *a, source)?;
        let saved = back.model();
        let object = saved.order()[0];
        let object_page = saved.slides()[0];
        assert_eq!(saved.slide_background(object_page)?, base);
        assert!(saved.page_design(object_page)?.layer.background.is_none());
        let resolved = saved.effective_box(object)?;
        assert_eq!(resolved.text(), "123");
        assert_eq!(resolved.paragraphs[0].format.bold, Some(true));
        assert_eq!(resolved.paragraphs[0].format.color_rgb, Some([5, 6, 7]));
        assert_eq!(resolved.paragraphs[0].alignment, Alignment::Center);
        let all = pkg.plan_conversion(&before, target)?.encode_confirmed()?;
        let (_, all_pages) = Package::open(&all)?;
        let all_pages = all_pages.snapshot()?;
        verify(before.model(), all_pages.model(), true)?;
        assert_eq!(loaded.snapshot()?.version(), before.version());
        assert!(
            before
                .model()
                .box_design(before.model().order()[0])?
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn a_box_that_follows_its_theme_and_layout_keeps_its_look_without_them() -> Result<()> {
    let role = Placeholder {
        kind: PlaceholderKind::Body,
        index: None,
    };
    for version in [OdfVersion::V1_2, OdfVersion::V1_4] {
        let (package, doc) = Package::create(FORMATS[1])?;
        let first = doc.snapshot()?;
        let slide = first.model().slides()[0];
        let mut design = first.model().slide_design().clone();
        let theme = design.themes.values_mut().next().unwrap();
        theme.major = "Major".into();
        theme.minor = "Minor".into();
        theme.colors.insert(ThemeColor::Accent2, [78, 111, 37]);
        let layer = &mut design.masters.values_mut().next().unwrap().layer;
        let mut body = BoxProperties::default();
        for (level, size) in [(0, 2800), (1, 2400)] {
            let paragraph = body.levels.entry(level).or_default();
            paragraph.format.font_size_hundredths_pt = std::num::NonZeroU32::new(size);
            paragraph.flow.start = Some(i32::from(level) * 360);
            paragraph.flow.bidi = Some(false);
            paragraph.flow.kinsoku = Some(true);
        }
        layer.placeholders.insert(role, body);
        let mut local = BoxDesign {
            placeholder: Some(role),
            ..BoxDesign::default()
        };
        local.paragraphs.entry(1).or_default().level = Some(1);
        local.theme_runs.push(BoxThemeRun {
            bytes: 4..6,
            font: Some(ThemeFont::Major),
            east_asian: None,
            complex: None,
            color: Some(ThemeColor::Accent2),
        });
        let mut frame = text();
        frame.shape = Shape::TextBox("EOC\nABC".into());
        let mut id = None;
        let edited = doc.edit(first.version(), |tx| {
            tx.set_slide_design(design)?;
            let added = tx.insert_on_slide(slide, frame)?;
            id = Some(added);
            tx.set_box_design(added, local)
        })?;
        let source = edited.model().effective_box(id.unwrap())?;
        assert_eq!(source.paragraphs[1].level, 1);
        let plan = package.plan_conversion(&edited, FileFormat::Odp(version))?;
        assert!(plan.differences().contains(&ConversionDifference {
            subject: ConversionSubject::Theme,
            effect: ConversionEffect::Flatten,
        }));
        let saved = Package::open(&plan.encode_confirmed()?)?.1.snapshot()?;
        let model = saved.model();
        assert!(model.slide_design().themes.is_empty());
        let result = model.effective_box(model.order()[0])?;
        assert_eq!(result.text(), source.text());
        for (new, old) in result.paragraphs.iter().zip(&source.paragraphs) {
            assert_eq!(new.format.font_family.as_deref(), Some("Minor"));
            assert_eq!(new.format, old.format);
            assert_eq!(new.formats, old.formats);
            assert_eq!(new.flow.start, old.flow.start);
            assert_eq!(new.flow.bidi, Some(false));
        }
        let run = &result.paragraphs[1].formats[0].format;
        assert_eq!(run.font_family.as_deref(), Some("Major"));
        assert_eq!(run.color_rgb, Some([78, 111, 37]));
    }
    Ok(())
}
