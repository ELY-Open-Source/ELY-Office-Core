use super::*;
use crate::odf::{self, INDEX, STYLE};
use crate::{FileFormat, OdfVersion, Package};
use eoc_model::{CellAddress, CellValue, DiagnosticKind, ModelError, Snapshot};
use eoc_table::{edit, workbook};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn first(snapshot: &Snapshot) -> Result<&Table> {
    let model = snapshot.model();
    Ok(workbook::table(model, model.order()[0])?)
}

fn load(styles: &str, attrs: &str, content: &str) -> Result<(Package, eoc_model::Document)> {
    let mut parts = odf::blank(DocumentApp::Table, OdfVersion::V1_4)?;
    let source = parts.text(CONTENT)?.replace("<office:body>", &format!(
        r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{}" xmlns:k="urn:test">{styles}</office:automatic-styles><office:body>"#,
        odf::text::FO,
    )).replace(super::super::blank(), &format!(
        r#"<t:table xmlns:t="{TABLE}" t:name="Sheet1" {attrs}>{content}</t:table>"#
    ));
    parts.set(CONTENT, source)?;
    Package::open(&parts.encode()?)
}

#[test]
fn sparse_geometry_and_cell_formats_survive_native_packages() -> Result<()> {
    for version in VERSIONS {
        let (package, document) = Package::create(FileFormat::Ods(version))?;
        let before = document.snapshot()?;
        let id = before.model().order()[0];
        let edited = document.edit(before.version(), |tx| {
            edit::configure(tx, id, |grid| {
                grid.rtl = true;
                grid.rows.set_size(ROWS - 3..ROWS, Some(300_001))?;
                grid.columns.set_size(0..COLUMNS - 1, Some(1_083_299))?;
                grid.rows.set_hidden(9..12, true)?;
                grid.columns.set_hidden(2..4, true)?;
                grid.rows.set_group(5..18, Some(true))?;
                grid.rows.set_group(7..12, Some(false))?;
                grid.columns.set_group(1..7, Some(false))?;
                grid.set_wrap(0..ROWS, 2..5, true)?;
                grid.set_direction(6..8, 4..7, CellDirection::TopToBottom)?;
                grid.set_locked(ROWS - 2..ROWS, COLUMNS - 1..COLUMNS, false)?;
                grid.freeze(3, 2)
            })?;
            edit::set_value(
                tx,
                CellAddress {
                    table: id,
                    row: 6,
                    column: 4,
                },
                CellValue::Boolean(true),
            )
        })?;
        let (output, document) = Package::open(&package.encode(&edited)?)?;
        let after = document.snapshot()?;
        assert_eq!(first(&after)?, first(&edited)?);
        assert_eq!(first(&after)?.allocated_blocks(), 1);
        assert!(output.parts.text(CONTENT)?.len() < 32_768);
        assert!(output.parts.text(INDEX)?.contains("settings.xml"));
        let view = output.parts.text("settings.xml")?;
        assert!(view.contains(r#"config:name="HorizontalSplitPosition" config:type="int">2<"#));
        assert!(view.contains(r#"config:name="VerticalSplitPosition" config:type="int">3<"#));
        let id = after.model().order()[0];
        let changed = document.edit(after.version(), |tx| {
            edit::configure(tx, id, |grid| {
                grid.rows.set_group(5..18, None)?;
                grid.columns.set_group(1..7, Some(true))?;
                grid.columns.set_hidden(2..4, false)?;
                grid.rows.set_size(ROWS - 3..ROWS, None)?;
                grid.set_wrap(0..ROWS, 2..5, false)?;
                grid.split(19_051, 38_102)
            })
        })?;
        let (output, doc) = Package::open(&output.encode(&changed)?)?;
        let after = doc.snapshot()?;
        assert_eq!(first(&after)?, first(&changed)?);
        assert!(output.parts.text("settings.xml")?.contains("EocSplitYEmu"));
        assert_eq!(
            first(&after)?.grid().unwrap().panes(),
            GridPanes::Split {
                x_emu: 19_051,
                y_emu: 38_102
            }
        );
    }
    Ok(())
}

#[test]
fn fitted_rows_stay_fitted_and_every_row_style_has_a_height() -> Result<()> {
    let (package, document) = load(
        r#"<s:style s:name="fit" s:family="table-row"><s:table-row-properties s:row-height="25pt" s:use-optimal-row-height="true"/></s:style>
        <s:style s:name="fix" s:family="table-row"><s:table-row-properties s:row-height="40pt" s:use-optimal-row-height="false"/></s:style>
        <s:style s:name="old" s:family="table-row"><s:table-row-properties s:row-height="30pt"/></s:style>"#,
        "",
        r#"<t:table-column/><t:table-row t:style-name="fit" t:number-rows-repeated="4"><t:table-cell/></t:table-row>
        <t:table-row t:style-name="fix"><t:table-cell/></t:table-row><t:table-row t:style-name="old"><t:table-cell/></t:table-row>"#,
    )?;
    let before = document.snapshot()?;
    let id = before.model().order()[0];
    let rows = &first(&before)?.grid().unwrap().rows;
    assert!(rows.fitted().eq(std::iter::once(0..4)));
    let edited = document.edit(before.version(), |tx| {
        edit::configure(tx, id, |grid| {
            grid.rows.refit(1..2)?;
            grid.rows.set_size(2..3, Some(317_500))?;
            grid.rows.set_size(4..5, None)?;
            grid.rows.set_fitted(5..6)?;
            grid.rows.set_size(8..9, Some(190_500))?;
            grid.rows.set_fitted(8..9)
        })
    })?;
    let rows = &first(&edited)?.grid().unwrap().rows;
    assert_eq!((rows.size(1), rows.size(4)), (None, None));
    let (saved, document) = Package::open(&package.encode(&edited)?)?;
    let after = document.snapshot()?;
    assert_eq!(first(&after)?, first(&edited)?);
    let rows = &first(&after)?.grid().unwrap().rows;
    assert_eq!(rows.fitted().collect::<Vec<_>>(), [0..1, 3..4, 5..6, 8..9]);
    let tree = crate::xml::parse(saved.parts.text(CONTENT)?)?;
    let mut rows = tree
        .descendants()
        .filter(|n| n.has_tag_name((STYLE, "table-row-properties")));
    assert!(rows.all(|n| n.attribute((STYLE, "row-height")).is_some()));
    Ok(())
}

#[test]
fn protected_cells_follow_column_defaults_and_keep_private_styles() -> Result<()> {
    let (package, document) = load(
        r#"<s:style s:name="c1" s:family="table-cell"><s:table-cell-properties s:cell-protect="none" f:wrap-option="wrap" k:id1="9"/></s:style>
        <s:style s:name="c2" s:family="table-cell"><s:table-cell-properties s:cell-protect="protected"/></s:style>"#,
        r#"t:protected="true""#,
        r#"<t:table-column t:default-cell-style-name="c1" t:number-columns-repeated="4"/>
        <t:table-row t:number-rows-repeated="40"><t:table-cell t:number-columns-repeated="3"/><t:table-cell t:style-name="c2"/></t:table-row>"#,
    )?;
    let before = document.snapshot()?;
    let id = before.model().order()[0];
    let grid = first(&before)?.grid().unwrap();
    assert!(grid.is_wrapped(0, 0) && !grid.is_locked(21, 2));
    assert!(grid.is_locked(21, 3) && !grid.is_wrapped(0, 3));
    assert_eq!(
        before.model().sheet(id).unwrap().protection,
        SheetProtection::Locked
    );
    let at = |column| CellAddress {
        table: id,
        row: 21,
        column,
    };
    let denied = document.edit(before.version(), |tx| {
        edit::set_value(tx, at(3), CellValue::Number(2.0))
    });
    assert!(matches!(
        denied,
        Err(ModelError::Restricted {
            reason: DiagnosticKind::ProtectedRegion,
            ..
        })
    ));
    let value = document.edit(before.version(), |tx| {
        edit::set_value(tx, at(2), CellValue::Number(2.0))
    })?;
    let (package, document) = Package::open(&package.encode(&value)?)?;
    let before = document.snapshot()?;
    assert_eq!(first(&before)?.value(21, 2), CellValue::Number(2.0));
    let id = before.model().order()[0];
    let unlocked = document.edit(before.version(), |tx| {
        workbook::protect_sheet(tx, id, false)
    })?;
    let edited = document.edit(unlocked.version(), |tx| {
        edit::configure(tx, id, |grid| {
            grid.set_wrap(21..22, 2..3, false)?;
            grid.set_direction(21..22, 2..3, CellDirection::RightToLeft)
        })
    })?;
    let (saved, document) = Package::open(&package.encode(&edited)?)?;
    let after = document.snapshot()?;
    let grid = first(&after)?.grid().unwrap();
    assert!(grid.is_wrapped(21, 1));
    assert!(!grid.is_wrapped(21, 2));
    assert_eq!(grid.direction(21, 2), CellDirection::RightToLeft);
    assert_eq!(
        saved.parts.text(CONTENT)?.matches(r#"k:id1="9""#).count(),
        2
    );
    assert_eq!(
        after
            .model()
            .sheet(after.model().order()[0])
            .unwrap()
            .protection,
        SheetProtection::None
    );
    Ok(())
}

#[test]
fn source_locks_and_nonrepeatable_extensions_are_never_removed() -> Result<()> {
    let (_, document) = load(
        "",
        r#"t:protected="true" t:protection-key="AA==""#,
        "<t:table-row><t:table-cell/></t:table-row>",
    )?;
    let before = document.snapshot()?;
    let id = before.model().order()[0];
    assert_eq!(
        before.model().sheet(id).unwrap().protection,
        SheetProtection::Source
    );
    assert!(
        document
            .edit(before.version(), |tx| workbook::protect_sheet(
                tx, id, false
            ))
            .is_err()
    );
    let (package, document) = load(
        "",
        "",
        r#"<t:table-row xml:id="r1" t:number-rows-repeated="7"><t:table-cell/></t:table-row>"#,
    )?;
    let before = document.snapshot()?;
    let id = before.model().order()[0];
    let denied = document.edit(before.version(), |tx| {
        edit::configure(tx, id, |g| g.rows.set_hidden(2..4, true))
    });
    assert!(matches!(
        denied,
        Err(ModelError::Restricted {
            reason: DiagnosticKind::UnsupportedObject,
            ..
        })
    ));
    let xml = parse(package.parts.text(CONTENT)?)?;
    let node = xml
        .descendants()
        .find(|n| n.has_tag_name((TABLE, SHEET)))
        .unwrap();
    let old = WorksheetGrid::default();
    let mut new = old.clone();
    new.rows.set_hidden(2..4, true)?;
    let catalog = styles::Catalog::default();
    let mut writer = styles::Writer::new(&catalog);
    let mut edits = Edits::default();
    assert_eq!(
        emit::patch(
            node,
            &old,
            &new,
            numbers::Formats::default(),
            rules::Bindings::default(),
            &mut writer,
            &mut edits
        ),
        Err(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn sheet_defaults_and_visibility_are_independent_across_tables() -> Result<()> {
    let (package, document) = Package::create(FileFormat::Ods(OdfVersion::V1_4))?;
    let before = document.snapshot()?;
    let edited = document.edit(before.version(), |tx| {
        let id = workbook::add_sheet(tx, "Sheet2")?;
        workbook::set_visibility(tx, id, SheetVisibility::Hidden)?;
        edit::configure(tx, id, |g| {
            g.rtl = true;
            g.rows.set_default_size(Some(191_111))?;
            g.columns.set_default_size(Some(981_111))?;
            g.rows.set_size(5..9, Some(191_111))?;
            g.columns.set_size(5..7, Some(742_321))?;
            g.set_direction(1..4, 1..4, CellDirection::BottomToTop)
        })
    })?;
    let (package, document) = Package::open(&package.encode(&edited)?)?;
    let after = document.snapshot()?;
    assert!(first(&after)?.grid().is_none());
    let id = after.model().order()[1];
    assert_eq!(
        after.model().sheet(id).unwrap().visibility,
        SheetVisibility::Hidden
    );
    let table = workbook::table(after.model(), id)?;
    assert_eq!(
        table,
        workbook::table(edited.model(), edited.model().order()[1])?
    );
    let unhidden = document.edit(after.version(), |tx| {
        workbook::set_visibility(tx, id, SheetVisibility::Visible)
    })?;
    let (_, doc) = Package::open(&package.encode(&unhidden)?)?;
    let after = doc.snapshot()?;
    let id = after.model().order()[1];
    assert_eq!(
        after.model().sheet(id).unwrap().visibility,
        SheetVisibility::Visible
    );
    assert!(workbook::table(after.model(), id)?.grid().unwrap().rtl);
    Ok(())
}

#[test]
fn native_view_renames_preserve_other_settings_and_opaque_split_units() -> Result<()> {
    let (package, document) = Package::create(FileFormat::Ods(OdfVersion::V1_3))?;
    let before = document.snapshot()?;
    let id = before.model().order()[0];
    let freeze = document.edit(before.version(), |tx| {
        edit::configure(tx, id, |grid| grid.freeze(4, 2))
    })?;
    let (saved, _) = Package::open(&package.encode(&freeze)?)?;
    let mut parts = saved.parts.clone();
    let other = r#"<u:config-item xmlns:u="urn:oasis:names:tc:opendocument:xmlns:config:1.0" u:name="ZoomValue" u:type="int">125</u:config-item>"#;
    let source = parts.text("settings.xml")?.replacen(
        "</config:config-item-map-entry>",
        &format!("{other}</config:config-item-map-entry>"),
        1,
    );
    parts.set("settings.xml", source.clone())?;
    let (package, document) = Package::open(&parts.encode()?)?;
    let before = document.snapshot()?;
    let id = before.model().order()[0];
    let changed = document.edit(before.version(), |tx| {
        workbook::rename_sheet(tx, id, "A' B")?;
        edit::configure(tx, id, |grid| grid.freeze(0, 3))
    })?;
    let (saved, document) = Package::open(&package.encode(&changed)?)?;
    assert!(saved.parts.text("settings.xml")?.contains(other));
    assert_eq!(
        first(&document.snapshot()?)?.grid().unwrap().panes(),
        GridPanes::Frozen {
            rows: 0,
            columns: 3
        }
    );
    let opaque = source.replace(
        r#"config:name="HorizontalSplitMode" config:type="short">2<"#,
        r#"config:name="HorizontalSplitMode" config:type="short">1<"#,
    );
    assert_ne!(opaque, source);
    parts.set("settings.xml", opaque.clone())?;
    let (package, document) = Package::open(&parts.encode()?)?;
    let before = document.snapshot()?;
    let id = before.model().order()[0];
    let value = document.edit(before.version(), |tx| {
        edit::set_value(
            tx,
            CellAddress {
                table: id,
                row: 0,
                column: 0,
            },
            CellValue::Number(1.0),
        )
    })?;
    let (saved, _) = Package::open(&package.encode(&value)?)?;
    assert_eq!(saved.parts.text("settings.xml")?, opaque);
    let change = document.edit(value.version(), |tx| {
        edit::configure(tx, id, |grid| grid.freeze(2, 1))
    })?;
    assert_eq!(package.encode(&change), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn style_aliases_and_vertical_stack_respect_row_over_column_and_explicit_cell() -> Result<()> {
    let (package, document) = load(
        r#"<s:style s:name="a" s:family="table-cell"><s:table-cell-properties s:direction="ttb" s:cell-protect="none"/></s:style>
        <s:style s:name="b" s:family="table-cell"><s:table-cell-properties f:wrap-option="wrap"/></s:style>
        <s:style s:name="c" s:family="table-cell"><s:table-cell-properties s:writing-mode="rl-tb"/></s:style>"#,
        "",
        r#"<t:table-column t:default-cell-style-name="c" t:number-columns-repeated="8"/>
        <t:table-row t:default-cell-style-name="b"><t:table-cell t:style-name="a"/><t:table-cell/></t:table-row>
        <t:table-row><t:table-cell/></t:table-row>"#,
    )?;
    let before = document.snapshot()?;
    let grid = first(&before)?.grid().unwrap();
    assert!(grid.look(0, 0).unwrap().alignment.stacked && grid.reading(0, 0).is_none());
    assert!(grid.is_wrapped(0, 1) && !grid.is_wrapped(0, 0));
    assert_eq!(grid.direction(0, 1), CellDirection::LeftToRight);
    assert_eq!(grid.direction(1, 1), CellDirection::RightToLeft);
    let id = before.model().order()[0];
    let edited = document.edit(before.version(), |tx| {
        edit::configure(tx, id, |g| {
            g.set_direction(0..1, 0..1, CellDirection::LeftToRight)
        })
    })?;
    let (_, document) = Package::open(&package.encode(&edited)?)?;
    let after = document.snapshot()?;
    assert_eq!(first(&after)?, first(&edited)?);
    Ok(())
}

#[test]
fn merge_and_split_project_original_row_and_cell_styles_onto_both_cell_kinds() -> Result<()> {
    let shared = r#"<s:style s:name="a" s:family="table-cell"><s:table-cell-properties f:wrap-option="wrap" k:color="7"/></s:style>"#;
    let styles = format!(
        r#"{shared}
        <s:style s:name="b" s:family="table-cell"><s:table-cell-properties s:writing-mode="rl-tb"/></s:style>
        <s:style s:name="r" s:family="table-row"><s:table-row-properties s:row-height="16pt"/></s:style>"#
    );
    let (package, document) = load(
        &styles,
        "",
        r#"
        <t:table-column t:number-columns-repeated="8"/>
        <t:table-row-group t:display="false">
        <t:table-row t:style-name="r" t:visibility="collapse" t:default-cell-style-name="b" t:number-rows-repeated="6">
        <t:table-cell/><t:table-cell t:style-name="a" t:number-columns-repeated="2"/>
        <t:table-cell t:style-name="b" t:number-columns-repeated="5"/>
        </t:table-row></t:table-row-group>"#,
    )?;
    let before = document.snapshot()?;
    let id = before.model().order()[0];
    let merged = document.edit(before.version(), |tx| {
        edit::set_value(
            tx,
            CellAddress {
                table: id,
                row: 1,
                column: 1,
            },
            CellValue::Number(17.0),
        )?;
        edit::set_value(
            tx,
            CellAddress {
                table: id,
                row: 2,
                column: 4,
            },
            CellValue::Text("00123".into()),
        )?;
        edit::merge(
            tx,
            eoc_model::CellRange {
                table: id,
                first_row: 1,
                first_column: 1,
                row_count: 2,
                column_count: 3,
            },
        )
    })?;
    let (package, document) = Package::open(&package.encode(&merged)?)?;
    let before = document.snapshot()?;
    assert_eq!(first(&before)?, first(&merged)?);
    let raw = package.parts.text(CONTENT)?;
    assert_eq!(raw.matches(shared).count(), 1);
    assert!(raw.contains(r#"<t:table-row-group t:display="false">"#));
    let xml = parse(raw)?;
    for name in ["a", "b"] {
        assert!(
            xml.descendants()
                .any(|n| n.has_tag_name((TABLE, "covered-table-cell"))
                    && n.attribute((TABLE, "style-name")) == Some(name))
        );
    }
    let id = before.model().order()[0];
    let split = document.edit(before.version(), |tx| {
        edit::split(
            tx,
            CellAddress {
                table: id,
                row: 1,
                column: 1,
            },
        )?;
        edit::set_value(
            tx,
            CellAddress {
                table: id,
                row: 2,
                column: 3,
            },
            CellValue::Boolean(true),
        )
    })?;
    let (saved, document) = Package::open(&package.encode(&split)?)?;
    let after = document.snapshot()?;
    assert_eq!(first(&after)?, first(&split)?);
    assert_eq!(first(&after)?.value(1, 1), CellValue::Number(17.0));
    assert_eq!(first(&after)?.value(2, 4), CellValue::Text("00123".into()));
    assert_eq!(first(&after)?.value(2, 3), CellValue::Boolean(true));
    let grid = first(&after)?.grid().unwrap();
    assert!(grid.rows.is_hidden(2) && grid.is_wrapped(2, 2));
    assert_eq!(grid.direction(2, 3), CellDirection::RightToLeft);
    assert_eq!(saved.parts.text(CONTENT)?.matches(shared).count(), 1);
    assert!(!saved.parts.text(CONTENT)?.contains("covered-table-cell"));
    Ok(())
}

#[test]
fn merge_rejects_unmapped_row_identity_and_paragraph_formatting() -> Result<()> {
    for source in [
        r#"<t:table-row xml:id="r1"><t:table-cell t:style-name="a"/></t:table-row>"#,
        r#"<t:table-row><t:table-cell t:style-name="a"><text:p text:style-name="P">17</text:p></t:table-cell></t:table-row>"#,
    ] {
        let (package, document) = load(
            r#"<s:style s:name="a" s:family="table-cell"><s:table-cell-properties f:wrap-option="wrap"/></s:style>"#,
            "",
            source,
        )?;
        let before = document.snapshot()?;
        let table = before.model().order()[0];
        let merged = document.edit(before.version(), |tx| {
            edit::merge(
                tx,
                eoc_model::CellRange {
                    table,
                    first_row: 0,
                    first_column: 0,
                    row_count: 2,
                    column_count: 2,
                },
            )
        })?;
        assert_eq!(package.encode(&merged), Err(Error::Unrepresentable));
        assert!(package.parts.text(CONTENT)?.contains(source));
        let (_, restored) = Package::open(&package.encode(&document.undo(merged.version())?)?)?;
        assert_eq!(first(&restored.snapshot()?)?, first(&before)?);
    }
    Ok(())
}
