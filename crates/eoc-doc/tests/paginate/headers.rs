use super::*;
use eoc_doc::{FieldError, PageContext, page_text};
use eoc_model::BodyField;
use std::collections::BTreeMap;

fn stored(code: &str, result: &str, locked: bool, complex: bool) -> HeaderRun {
    HeaderRun::Field(Field::Stored {
        field: BodyField {
            instruction: code.into(),
            dirty: true,
            locked,
        },
        result: result.into(),
        complex,
    })
}

fn running(page: &OutputPage) -> Vec<&str> {
    page.lines
        .iter()
        .filter(|item| item.source.is_none())
        .map(|item| &item.text[item.line.bytes.clone()])
        .collect()
}

fn counts() -> Vec<HeaderRun> {
    vec![
        HeaderRun::Field(Field::Page),
        HeaderRun::Text("/".into()),
        HeaderRun::Field(Field::SectionPages),
        HeaderRun::Text("/".into()),
        HeaderRun::Field(Field::NumPages),
    ]
}

#[test]
fn shared_running_fields_count_both_sections_and_follow_the_current_number_restart() -> Result<()> {
    let mut model = Model::default();
    let mut first = section(2, 6400);
    first.number_start = Some(9);
    first.number_format = NumberFormat::UpperRoman;
    first.header.odd = Some(counts());
    first.footer.odd = Some(vec![
        stored(r" PAGE \* Arabic ", "0", false, false),
        HeaderRun::Text("/".into()),
        stored(r" PAGE \* alphabetic ", "0", false, true),
        HeaderRun::Text("/".into()),
        stored(r"SECTIONPAGES \* roman", "0", false, false),
        HeaderRun::Text("/".into()),
        stored(r"NUMPAGES \* ALPHABETIC", "0", false, true),
    ]);
    let a = paragraph(&mut model, "A", first)?;
    let mut second = section(2, 6400);
    second.start = SectionBreak::Continuous;
    second.number_start = Some(27);
    let b = paragraph(&mut model, "B\nC\nD", second)?;
    let snapshot = Document::new(model)?.snapshot()?;
    let pages = paginate(&snapshot, &mut fonts(), &options())?;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].section, Some(a));
    assert_eq!(pages[1].section, Some(b));
    assert_eq!(pages[1].in_section, 2);
    assert_eq!(pages[1].displayed, "28");
    assert_eq!(running(&pages[0]), ["IX/I/II", "9/i/i/B"]);
    assert_eq!(running(&pages[1]), ["28/2/2", "28/bb/ii/B"]);
    let context = PageContext {
        physical: 1,
        total: 2,
        starts: &BTreeMap::from([(a, 1), (b, 1)]),
        date: "",
        references: &BTreeMap::new(),
    };
    assert_eq!(
        page_text(snapshot.model(), a, &context).unwrap().header,
        "IX/I/II"
    );
    let last = page_text(
        snapshot.model(),
        b,
        &PageContext {
            physical: 2,
            ..context
        },
    )
    .unwrap();
    assert_eq!(last.footer, "28/bb/ii/B");
    Ok(())
}

#[test]
fn a_fresh_continuous_section_and_parity_padding_use_measured_sheet_ownership() -> Result<()> {
    for (kind, prefix, expected) in [
        (
            SectionBreak::OddPage,
            "A",
            vec!["1/2/4", "", "3/2/4", "4/2/4"],
        ),
        (
            SectionBreak::EvenPage,
            "A\nB",
            vec!["1/3/5", "2/3/5", "", "4/2/5", "5/2/5"],
        ),
        (
            SectionBreak::Continuous,
            "A",
            vec!["1/1/3", "2/2/3", "3/2/3"],
        ),
    ] {
        let mut model = Model::default();
        let mut first = section(1, 4000);
        first.footer.odd = Some(counts());
        let a = paragraph(&mut model, prefix, first)?;
        let mut next = section(1, 4200);
        next.start = kind;
        let b = paragraph(&mut model, "C\nD", next)?;
        let snapshot = Document::new(model)?.snapshot()?;
        let pages = paginate(&snapshot, &mut fonts(), &options())?;
        assert_eq!(pages.len(), expected.len());
        for (index, (page, footer)) in pages.iter().zip(&expected).enumerate() {
            assert_eq!(
                page.section,
                Some(if index + 2 < pages.len() { a } else { b })
            );
            assert_eq!(page.parity_blank, footer.is_empty());
            assert_eq!(running(page).concat(), *footer);
        }
        let missing = page_text(
            snapshot.model(),
            a,
            &PageContext {
                physical: 1,
                total: pages.len() as u32,
                starts: &BTreeMap::new(),
                date: "",
                references: &BTreeMap::new(),
            },
        );
        assert_eq!(missing, Err(FieldError::MissingStart(b)));
    }
    Ok(())
}

#[test]
fn locked_header_fields_need_no_date_or_bookmark_and_never_replace_the_cached_result() -> Result<()>
{
    let mut model = Model::default();
    let mut paper = section(1, 6000);
    let fields = vec![
        stored("DATE", "X", true, true),
        stored(r"REF _B \h", "Y", true, false),
        stored(r"PAGE \* ROMAN", "9", true, true),
        stored("NUMPAGES", "8", true, false),
        stored("SECTIONPAGES", "7", true, true),
    ];
    paper.header.odd = Some(fields.clone());
    paper.footer.odd = Some(vec![stored(r"REF _A \h", "0", false, true)]);
    let a = paragraph(&mut model, "A\nB", paper)?;
    let mut props = model.paragraph_properties(a)?.clone();
    props.references.push(TextReference {
        bytes: 0..1,
        kind: ReferenceKind::Bookmark("_A".into()),
    });
    model.set_paragraph_properties(a, props)?;
    let snapshot = Document::new(model)?.snapshot()?;
    for update_fields in [false, true] {
        let settings = PrintOptions {
            update_fields,
            ..options()
        };
        let (printed, pages) = eoc_doc::paginate_for_print(&snapshot, &mut fonts(), &settings)?;
        assert_eq!(pages.len(), 2);
        for page in &pages {
            assert_eq!(running(page), ["XY987", "A"]);
        }
        let paper = printed
            .model()
            .paragraph_properties(a)?
            .section
            .as_deref()
            .unwrap();
        assert_eq!(paper.header.odd.as_deref(), Some(fields.as_slice()));
        assert_eq!(printed.content_id(), snapshot.content_id());
    }
    Ok(())
}

#[test]
fn a_thousand_full_pages_stay_within_the_layout_budget() -> Result<()> {
    let mut model = Model::default();
    let mut paper = section(1, 18_000);
    paper.page.top = 6000;
    paper.page.height = 6000 + 720 + ROW_TWIPS;
    paper.header.odd = Some(vec![HeaderRun::Text("ABC ".repeat(500))]);
    paragraph(&mut model, "A", paper)?;
    for _ in 1..1000 {
        let id = model.insert(Object::Paragraph("A".into()))?;
        let mut props = ParagraphProperties::default();
        props.flow.page_break_before = Some(true);
        model.set_paragraph_properties(id, props)?;
    }
    let pages = paginate(&Document::new(model)?.snapshot()?, &mut fonts(), &options())?;
    assert_eq!(pages.len(), 1000);
    let clusters = pages
        .iter()
        .flat_map(|page| &page.lines)
        .map(|line| line.line.clusters.len())
        .sum::<usize>();
    // More than the former limit of 256 MiB.
    assert!(clusters * size_of::<eoc_text::Cluster>() > 256 * 1024 * 1024);
    Ok(())
}
