use super::*;
use crate::{Conformance, ExternalKind, FileFormat, Package};

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const FIRST: &str = "../1.xlsx";
const SECOND: &str = "../2.xlsx";
const THIRD: &str = "../3.xlsx";

#[test]
fn new_links_use_numeric_slots_and_only_get_authorizable_keys_after_reopen() -> Result<()> {
    for class in CLASSES {
        let (package, doc) = Package::create(FileFormat::Xlsx(class))?;
        let initial = doc.snapshot()?;
        doc.edit(initial.version(), |tx| {
            tx.set_workbook_link("2", SECOND)?;
            tx.set_workbook_link("1", FIRST)
        })?;
        let edited = doc.snapshot()?;
        assert_eq!(edited.model().workbook_link("1"), Some(FIRST));
        assert!(package.external_links(&edited)?.is_empty());
        let bytes = package.encode(&edited)?;
        let (copy, reopened) = Package::open(&bytes)?;
        let fresh = reopened.snapshot()?;
        assert_eq!(fresh.model().workbook_link("1"), Some(FIRST));
        assert_eq!(fresh.model().workbook_link("2"), Some(SECOND));
        let links = copy.external_links(&fresh)?;
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].source, FIRST);
        assert_eq!(links[1].source, SECOND);
        assert_eq!(links[0].kind, ExternalKind::Workbook);
        assert!(links[0].cache.is_none());
        assert_ne!(links[0].id, links[1].id);
        copy.authorize_external(&reopened, links[0].id)?;
        let undo = doc.undo(edited.version())?;
        assert_eq!(undo.model().workbook_links().count(), 0);
        let redo = doc.redo(undo.version())?;
        assert_eq!(redo.model().workbook_link("1"), Some(FIRST));
    }
    Ok(())
}

fn linked(class: Conformance) -> Result<Vec<u8>> {
    let (package, document) = Package::create(FileFormat::Xlsx(class))?;
    document.edit(document.snapshot()?.version(), |tx| {
        tx.set_workbook_link("1", FIRST)?;
        tx.set_workbook_link("2", SECOND)
    })?;
    package.encode(&document.snapshot()?)
}

fn cache(class: Conformance, n: u32) -> String {
    let ns = class.sheet();
    format!(
        r#"<sheetDataSet xmlns="{ns}"><sheetData sheetId="0"><row r="1"><cell r="A1" t="n"><v>{n}</v></cell></row></sheetData></sheetDataSet>"#
    )
}

#[test]
fn switching_workbooks_discards_the_original_cache_and_invalidates_only_its_grant() -> Result<()> {
    for class in CLASSES {
        let (file, doc) = Package::open(&linked(class)?)?;
        let initial = doc.snapshot()?;
        let id = file.external_links(&initial)?[0].id;
        let old = cache(class, 7);
        let filled = file
            .authorize_external(&doc, id)?
            .update(initial.version(), old.as_bytes())?;
        let (file, doc) = Package::open(&file.encode(&filled)?)?;
        let before = doc.snapshot()?;
        let links = file.external_links(&before)?;
        let grant = file.authorize_external(&doc, links[0].id)?;
        let other = file.authorize_external(&doc, links[1].id)?;
        assert_eq!(links[0].cache, Some(old.as_bytes()));
        doc.edit(before.version(), |tx| tx.set_workbook_link("1", THIRD))?;
        let moved = doc.snapshot()?;
        let current = file.external_links(&moved)?;
        assert_eq!(current[0].source, THIRD);
        assert!(current[0].cache.is_none());
        assert_eq!(grant.notify_changed().err(), Some(Error::SourceChanged));
        assert_eq!(
            grant.update(moved.version(), old.as_bytes()).err(),
            Some(Error::SourceChanged)
        );
        assert_eq!(
            file.authorize_external(&doc, links[0].id).err(),
            Some(Error::SourceChanged)
        );
        assert_eq!(doc.snapshot()?.version(), moved.version());
        let restored = doc.undo(moved.version())?;
        assert_eq!(
            file.external_links(&restored)?[0].cache,
            Some(old.as_bytes())
        );
        let reapplied = doc.redo(restored.version())?;
        let second = cache(class, 42);
        let finished = other.update(reapplied.version(), second.as_bytes())?;
        let (saved, reopened) = Package::open(&file.encode(&finished)?)?;
        let snapshot = reopened.snapshot()?;
        let fresh = saved.external_links(&snapshot)?;
        assert_eq!(fresh[0].source, THIRD);
        assert_eq!(fresh[0].part, links[0].part);
        assert!(fresh[0].cache.is_none());
        assert_eq!(fresh[1].source, SECOND);
        assert_eq!(fresh[1].cache, Some(second.as_bytes()));
        saved.authorize_external(&reopened, fresh[0].id)?;
    }
    Ok(())
}

#[test]
fn removing_a_tail_link_detaches_its_part_and_declaration_without_renumbering_survivors()
-> Result<()> {
    for class in CLASSES {
        let (file, doc) = Package::open(&linked(class)?)?;
        let initial = doc.snapshot()?;
        let links = file.external_links(&initial)?;
        let grant = file.authorize_external(&doc, links[1].id)?;
        doc.edit(initial.version(), |tx| {
            tx.remove_workbook_link("1")?;
            Ok(())
        })?;
        let gap = doc.snapshot()?;
        assert_eq!(file.encode(&gap).err(), Some(Error::Unrepresentable));
        let restored = doc.undo(gap.version())?;
        doc.edit(restored.version(), |tx| {
            tx.remove_workbook_link("2")?;
            Ok(())
        })?;
        let cut = doc.snapshot()?;
        assert_eq!(file.external_links(&cut)?.len(), 1);
        assert_eq!(grant.notify_changed().err(), Some(Error::SourceChanged));
        let data = file.encode(&cut)?;
        let parts = Parts::read(&data)?;
        assert!(!parts.contains(links[1].part));
        assert!(!parts.contains(&relationship::path(links[1].part)));
        assert!(!parts.text(opc::TYPES)?.contains(links[1].part));
        assert_eq!(parts.bytes(links[0].part)?, file.part(links[0].part)?);
        let (copy, reopened) = Package::open(&data)?;
        let first = reopened.snapshot()?;
        assert_eq!(
            first.model().workbook_links().collect::<Vec<_>>(),
            [("1", FIRST)]
        );
        reopened.edit(first.version(), |tx| {
            tx.remove_workbook_link("1")?;
            Ok(())
        })?;
        let all_removed = Parts::read(&copy.encode(&reopened.snapshot()?)?)?;
        let final_book = Opc::open(&all_removed)?;
        assert!(
            !final_book
                .xml(final_book.main)?
                .contains("externalReferences")
        );
        assert!(workbook_sources(&final_book)?.is_empty());
    }
    Ok(())
}

#[test]
fn unsafe_targets_or_noncontiguous_slots_never_change_the_source_package() -> Result<()> {
    let class = Conformance::Strict;
    let (file, doc) = Package::create(FileFormat::Xlsx(class))?;
    let blank = file.encode(&doc.snapshot()?)?;
    for (index, target) in [
        ("0", FIRST),
        ("2", FIRST),
        ("01", FIRST),
        ("EOC", FIRST),
        ("1", "javascript:1"),
        ("1", "%64ata:1"),
        ("1", "https://1/%00.xlsx"),
        ("1", "https://1@2/3.xlsx"),
        ("1", "#1"),
        ("1", "1%2.xlsx"),
    ] {
        doc.edit(doc.snapshot()?.version(), |tx| {
            tx.set_workbook_link(index, target)
        })?;
        let edited = doc.snapshot()?;
        assert_eq!(file.encode(&edited).err(), Some(Error::Unrepresentable));
        let undone = doc.undo(edited.version())?;
        assert_eq!(file.encode(&undone)?, blank);
    }
    Ok(())
}

#[test]
fn positional_cell_links_keep_formula_text_and_only_clear_caches_for_the_changed_slot() -> Result<()>
{
    const PATH: &str = "xl/worksheets/sheet1.xml";
    for class in CLASSES {
        let mut input = Parts::read(&linked(class)?)?;
        let data = r#"<sheetData><row r="1"><c r="A1"><f>'[1]S 2'!$A$1</f><v>7</v></c><c r="B1"><f>[2]S!A1</f><v>42</v></c></row></sheetData>"#;
        input.set(PATH, input.text(PATH)?.replace("<sheetData/>", data))?;
        let (file, doc) = Package::open(&input.encode()?)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let at = |table, column| eoc_model::CellAddress {
            table,
            row: 0,
            column,
        };
        assert_eq!(
            initial.model().formula_cache(at(id, 0)),
            Some(&eoc_model::CalculatedValue::Number(7.))
        );
        doc.edit(initial.version(), |tx| tx.set_workbook_link("1", THIRD))?;
        let changed = doc.snapshot()?;
        let bytes = file.encode(&changed)?;
        let actual = Parts::read(&bytes)?;
        assert_eq!(
            actual.text(PATH)?,
            input
                .text(PATH)?
                .replace("<v>7</v>", "")
                .replace("<f>'[1]", r#"<f ca="1">'[1]"#)
        );
        let (_, reopened) = Package::open(&bytes)?;
        let snapshot = reopened.snapshot()?;
        let model = snapshot.model();
        let id = model.order()[0];
        let eoc_model::Object::Table(table) = model.object(id)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(table.formula(0, 0), Some("='[1]S 2'!$A$1"));
        assert_eq!(table.formula(0, 1), Some("=[2]S!A1"));
        assert_eq!(model.workbook_link("1"), Some(THIRD));
        assert_eq!(model.formula_cache(at(id, 0)), None);
        assert_eq!(
            snapshot.calculation_state(at(id, 0)),
            eoc_model::CalculationState::Stale
        );
        assert_eq!(
            snapshot.calculation_state(at(id, 1)),
            eoc_model::CalculationState::FileCache
        );
        assert_eq!(
            model.formula_cache(at(id, 1)),
            Some(&eoc_model::CalculatedValue::Number(42.))
        );
        let previous = doc.undo(changed.version())?;
        doc.edit(previous.version(), |tx| {
            tx.remove_workbook_link("2")?;
            Ok(())
        })?;
        assert_eq!(
            file.encode(&doc.snapshot()?).err(),
            Some(Error::Unrepresentable)
        );
    }
    assert!(!references(r#""[1]S!A1""#, |n| n == 1)?);
    assert!(!references("EOC[1]", |n| n == 1)?);
    assert!(references("[1]!EOC", |n| n == 1)?);
    Ok(())
}

#[test]
fn opaque_earlier_reference_keeps_its_position_and_untouched_part_bytes() -> Result<()> {
    let class = Conformance::Strict;
    let mut input = Parts::read(&linked(class)?)?;
    let first = workbook_sources(&Opc::open(&input)?)?[0]
        .as_ref()
        .unwrap()
        .part
        .clone();
    let opaque = format!(
        r#"<externalLink xmlns="{}"><ddeLink ddeService="1" ddeTopic="2"/></externalLink>"#,
        class.sheet()
    );
    input.set(&first, opaque.clone())?;
    let (file, doc) = Package::open(&input.encode()?)?;
    let initial = doc.snapshot()?;
    assert_eq!(
        initial.model().workbook_links().collect::<Vec<_>>(),
        [("2", SECOND)]
    );
    assert_eq!(file.external_links(&initial)?[0].source, SECOND);
    doc.edit(initial.version(), |tx| tx.set_workbook_link("1", THIRD))?;
    let bad = doc.snapshot()?;
    assert_eq!(file.encode(&bad).err(), Some(Error::Unrepresentable));
    let initial = doc.undo(bad.version())?;
    doc.edit(initial.version(), |tx| tx.set_workbook_link("3", THIRD))?;
    let bytes = file.encode(&doc.snapshot()?)?;
    let (copy, reopened) = Package::open(&bytes)?;
    assert_eq!(copy.part(&first)?, opaque.as_bytes());
    assert_eq!(
        reopened
            .snapshot()?
            .model()
            .workbook_links()
            .collect::<Vec<_>>(),
        [("2", SECOND), ("3", THIRD)]
    );
    Ok(())
}

#[test]
fn shared_parts_cannot_be_retargeted_or_refreshed_through_one_of_two_owners() -> Result<()> {
    let class = Conformance::Transitional;
    let mut input = Parts::read(&linked(class)?)?;
    let book = Opc::open(&input)?;
    let slots = workbook_sources(&book)?;
    let first = &slots[0].as_ref().unwrap().reference_id;
    let second = &slots[1].as_ref().unwrap().reference_id;
    let source = book.xml(book.main)?.replace(second, first);
    let main = book.main.to_owned();
    input.set(&main, source)?;
    let (file, doc) = Package::open(&input.encode()?)?;
    let initial = doc.snapshot()?;
    assert_eq!(
        initial.model().workbook_links().collect::<Vec<_>>(),
        [("1", FIRST), ("2", FIRST)]
    );
    let links = file.external_links(&initial)?;
    assert_eq!(links.len(), 1);
    let grant = file.authorize_external(&doc, links[0].id)?;
    assert_eq!(
        grant
            .update(initial.version(), cache(class, 3).as_bytes())
            .err(),
        Some(Error::Unrepresentable)
    );
    doc.edit(initial.version(), |tx| tx.set_workbook_link("1", THIRD))?;
    let changed = doc.snapshot()?;
    assert_eq!(file.encode(&changed).err(), Some(Error::Unrepresentable));
    let undo = doc.undo(changed.version())?;
    let restored = Parts::read(&file.encode(&undo)?)?;
    assert_eq!(restored.text(&main)?, input.text(&main)?);
    Ok(())
}

#[test]
fn only_the_bound_relationship_changes_and_extra_payload_prevents_destructive_removal() -> Result<()>
{
    for class in CLASSES {
        let mut input = Parts::read(&linked(class)?)?;
        let part = workbook_sources(&Opc::open(&input)?)?[1]
            .as_ref()
            .unwrap()
            .part
            .clone();
        let path = relationship::path(&part);
        let extra = format!(
            r#"<Relationship Id="rId7" Type="{}/externalLinkPath" Target="../7.xlsx" TargetMode="External"/>"#,
            class.rel()
        );
        input.set(
            &path,
            input
                .text(&path)?
                .replace("</Relationships>", &format!("{extra}</Relationships>")),
        )?;
        input.set(
            &part,
            input.text(&part)?.replace(
                "</externalLink>",
                r#"<extLst><ext uri="1"/></extLst></externalLink>"#,
            ),
        )?;
        let (file, doc) = Package::open(&input.encode()?)?;
        let initial = doc.snapshot()?;
        let target = "../3.xlsx?x=1&n=2#Rates";
        doc.edit(initial.version(), |tx| tx.set_workbook_link("2", target))?;
        let moved = doc.snapshot()?;
        let bytes = file.encode(&moved)?;
        let edited = Parts::read(&bytes)?;
        assert_eq!(edited.text(&part)?, input.text(&part)?);
        assert_eq!(
            edited.text(&path)?,
            input.text(&path)?.replace(SECOND, &escape(target)?)
        );
        let (_, reopened) = Package::open(&bytes)?;
        assert_eq!(
            reopened.snapshot()?.model().workbook_link("2"),
            Some(target)
        );
        doc.edit(moved.version(), |tx| {
            tx.remove_workbook_link("2")?;
            Ok(())
        })?;
        assert_eq!(
            file.encode(&doc.snapshot()?).err(),
            Some(Error::Unrepresentable)
        );
    }
    Ok(())
}
