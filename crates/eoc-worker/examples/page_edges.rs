//! One small Word file for each page border and each kind of line numbers, new and changed, for a look with Word.
//! `page_edges <folder> [docx...]` writes word/edges_*.docx and edges.jsonl with what each section holds.
//! The files behind the folder are changed in the same ways. bench/office/page_edges.ps1 reads back what Word sees.
use std::fs::File;
use std::io::Write;

use eoc::Conformance::Transitional;
use eoc::model::*;
use eoc::{FileFormat, SaveTarget, Session};

type Result<T = ()> = std::result::Result<T, ModelError>;

const LINE: ParagraphBorder = ParagraphBorder {
    style: RuleStyle::Single,
    width_eighth_pt: 12,
    space_pt: 20,
    color: Some([192, 0, 0]),
    shadow: false,
};
const NUMBERS: LineNumbers = LineNumbers {
    every: 1,
    start: 0,
    distance: None,
    restart: LineRestart::Page,
};
const PAGES: [BorderPages; 3] = [BorderPages::All, BorderPages::First, BorderPages::NotFirst];
const RESTARTS: [LineRestart; 3] = [LineRestart::Page, LineRestart::Section, LineRestart::Never];

fn around(line: ParagraphBorder) -> PageBorders {
    PageBorders {
        lines: ParagraphBorders {
            top: Some(line),
            left: Some(line),
            bottom: Some(line),
            right: Some(line),
            ..ParagraphBorders::default()
        },
        ..PageBorders::default()
    }
}

/// Paper that holds few lines, so that each file has several pages.
fn paper() -> Section {
    Section {
        page: Page {
            width: 7_200,
            height: 6_000,
            ..Page::default()
        },
        ..Section::default()
    }
}

fn bordered(borders: PageBorders) -> Section {
    Section {
        borders: Some(borders),
        ..paper()
    }
}

fn numbered(numbers: LineNumbers) -> Section {
    Section {
        line_numbers: Some(numbers),
        ..paper()
    }
}

fn sections(model: &Model) -> Vec<(ObjectId, Section)> {
    let of = |&id: &ObjectId| {
        let properties = model.paragraph_properties(id).ok()?;
        Some((id, properties.section.as_deref()?.clone()))
    };
    model.order().iter().filter_map(of).collect()
}

fn set(tx: &mut Transaction<'_>, id: ObjectId, section: Option<Section>) -> Result {
    let mut properties = tx.model().paragraph_properties(id)?.clone();
    properties.section = section.map(Box::new);
    tx.set_paragraph_properties(id, properties)
}

/// Changes the section with this number.
fn change(tx: &mut Transaction<'_>, index: usize, edit: impl FnOnce(&mut Section)) -> Result {
    let (id, mut section) = sections(tx.model()).swap_remove(index);
    edit(&mut section);
    set(tx, id, Some(section))
}

/// A value as JSON, or null.
fn known<T>(value: Option<T>, text: impl FnOnce(T) -> String) -> String {
    value.map_or_else(|| "null".to_owned(), text)
}

fn described(section: &Section) -> String {
    let side = |line: Option<ParagraphBorder>| {
        known(line, |line| {
            format!(
                r#"{{"style":"{:?}","width":{},"space":{},"color":{},"shadow":{}}}"#,
                line.style,
                line.width_eighth_pt,
                line.space_pt,
                known(line.color, |color| format!("{color:?}")),
                line.shadow
            )
        })
    };
    let borders = known(section.borders, |all| {
        let lines = all.lines;
        let sides = [lines.top, lines.left, lines.bottom, lines.right].map(side);
        format!(
            r#"{{"sides":[{}],"from_text":{},"pages":"{:?}","behind":{},"mirrored":{}}}"#,
            sides.join(","),
            all.from_text,
            all.pages,
            all.behind_text,
            all.mirrored
        )
    });
    let numbers = known(section.line_numbers, |numbers| {
        format!(
            r#"{{"every":{},"start":{},"distance":{},"restart":"{:?}"}}"#,
            numbers.every,
            numbers.start,
            known(numbers.distance, |twips| twips.to_string()),
            numbers.restart
        )
    });
    format!(r#"{{"borders":{borders},"numbers":{numbers}}}"#)
}

struct Set {
    folder: String,
    list: File,
}

impl Set {
    /// Writes the document as it stands. What EOC itself refuses is named and has no file.
    fn save(&mut self, name: &str, session: &Session<'_>, id: DocumentId) -> Option<Vec<u8>> {
        let state = session.document(id).unwrap().snapshot().unwrap();
        let bytes = match session.encode(&state, SaveTarget::NewFile) {
            Ok(bytes) => bytes,
            Err(error) => {
                println!("{name}: not saved {error:?}");
                return None;
            }
        };
        let file = format!("edges_{name}.docx");
        std::fs::write(format!("{}/word/{file}", self.folder), &bytes).unwrap();
        let model = state.model();
        let all: Vec<_> = sections(model)
            .iter()
            .map(|(_, one)| described(one))
            .collect();
        let silent = model.order().iter().filter(|&&id| {
            let properties = model.paragraph_properties(id);
            properties.is_ok_and(|all| all.flow.suppress_line_numbers == Some(true))
        });
        let (all, silent) = (all.join(","), silent.count());
        let line = format!(r#"{{"file":"{file}","sections":[{all}],"silent":{silent}}}"#);
        writeln!(self.list, "{line}").unwrap();
        Some(bytes)
    }

    fn apply(
        &mut self,
        name: &str,
        session: &Session<'_>,
        id: DocumentId,
        edit: impl FnOnce(&mut Transaction<'_>) -> Result,
    ) -> Option<Vec<u8>> {
        let document = session.document(id).unwrap();
        let version = document.snapshot().unwrap().version();
        if let Err(error) = document.edit(version, edit) {
            println!("{name}: {error:?}");
            return None;
        }
        self.save(name, session, id)
    }

    /// A new text with one group of twelve paragraphs for each of these sections.
    fn new_file(&mut self, name: &str, parts: &[Section]) -> Option<Vec<u8>> {
        let mut session = Session::default();
        let id = session.create(FileFormat::Docx(Transitional)).unwrap();
        self.apply(name, &session, id, |tx| {
            for (part, section) in parts.iter().enumerate() {
                for line in 1..=12 {
                    let text = Object::Paragraph(format!("Section {} line {line}", part + 1));
                    let at = if (part, line) == (0, 1) {
                        let first = tx.model().order()[0];
                        tx.replace(first, text)?;
                        first
                    } else {
                        tx.insert(text)?
                    };
                    if line == 1 {
                        set(tx, at, Some(section.clone()))?;
                    }
                }
            }
            Ok(())
        })
    }

    /// The same file opened again and changed once.
    fn edited(
        &mut self,
        name: &str,
        bytes: &[u8],
        edit: impl FnOnce(&mut Transaction<'_>) -> Result,
    ) -> Option<Vec<u8>> {
        let mut session = Session::default();
        let id = session.open_bytes(bytes).unwrap();
        self.apply(name, &session, id, edit)
    }
}

fn borders(set: &mut Set) {
    for from_text in [false, true] {
        let place = if from_text { "text" } else { "paper" };
        for (side, name) in ["top", "left", "bottom", "right"].into_iter().enumerate() {
            let mut lines = ParagraphBorders::default();
            let slots = [
                &mut lines.top,
                &mut lines.left,
                &mut lines.bottom,
                &mut lines.right,
            ];
            *slots.into_iter().nth(side).unwrap() = Some(LINE);
            let all = PageBorders {
                lines,
                from_text,
                ..PageBorders::default()
            };
            set.new_file(&format!("{name}_{place}"), &[bordered(all)]);
        }
        for pages in PAGES {
            let all = PageBorders {
                from_text,
                pages,
                ..around(LINE)
            };
            set.new_file(&format!("box_{place}_{pages:?}"), &[bordered(all)]);
        }
        for space_pt in [0, 1, 31, 32, 255] {
            let all = PageBorders {
                from_text,
                ..around(ParagraphBorder { space_pt, ..LINE })
            };
            set.new_file(&format!("space_{place}_{space_pt}"), &[bordered(all)]);
        }
    }
    use RuleStyle as S;
    for style in [
        S::None,
        S::Single,
        S::Thick,
        S::Double,
        S::Triple,
        S::Dotted,
        S::Dashed,
        S::DashSmallGap,
        S::DotDash,
        S::DotDotDash,
        S::DashDotStroked,
        S::ThinThickSmallGap,
        S::ThickThinSmallGap,
        S::ThinThickThinSmallGap,
        S::ThinThickMediumGap,
        S::ThickThinMediumGap,
        S::ThinThickThinMediumGap,
        S::ThinThickLargeGap,
        S::ThickThinLargeGap,
        S::ThinThickThinLargeGap,
        S::Wave,
        S::DoubleWave,
        S::Emboss,
        S::Engrave,
        S::Outset,
        S::Inset,
    ] {
        let line = ParagraphBorder { style, ..LINE };
        set.new_file(&format!("style_{style:?}"), &[bordered(around(line))]);
    }
    for width_eighth_pt in [0, 1, 2, 4, 48, 96, 97, 255, 1_000, u16::MAX] {
        let line = ParagraphBorder {
            width_eighth_pt,
            ..LINE
        };
        let name = format!("width_{width_eighth_pt}");
        set.new_file(&name, &[bordered(around(line))]);
    }
    let shadow = ParagraphBorder {
        shadow: true,
        ..LINE
    };
    let automatic = ParagraphBorder {
        color: None,
        ..LINE
    };
    let mut other = around(LINE);
    other.lines.between = Some(LINE);
    other.lines.bar = Some(LINE);
    let mut different = around(LINE);
    different.lines.top = Some(ParagraphBorder {
        style: S::Double,
        width_eighth_pt: 6,
        space_pt: 10,
        color: Some([0, 0, 255]),
        shadow: false,
    });
    different.lines.right = Some(ParagraphBorder {
        style: S::ThinThickSmallGap,
        width_eighth_pt: 24,
        space_pt: 31,
        color: None,
        shadow: false,
    });
    let behind = PageBorders {
        behind_text: true,
        ..around(LINE)
    };
    let mirrored = PageBorders {
        mirrored: true,
        ..around(ParagraphBorder {
            style: S::ThinThickLargeGap,
            ..shadow
        })
    };
    for (name, all) in [
        ("shadow", around(shadow)),
        ("automatic", around(automatic)),
        ("unused-sides", other),
        ("four-different", different),
        ("behind", behind),
        ("mirrored", mirrored),
        ("no-side", PageBorders::default()),
    ] {
        set.new_file(name, &[bordered(all)]);
    }
}

fn numbers(set: &mut Set) {
    for every in [1, 2, 5, 100, 101, 32_767, u16::MAX] {
        let one = LineNumbers { every, ..NUMBERS };
        set.new_file(&format!("every_{every}"), &[numbered(one)]);
    }
    for start in [1, 9, 32_765, 32_766, 32_767, 32_768, 65_535, u32::MAX] {
        let one = LineNumbers { start, ..NUMBERS };
        set.new_file(&format!("start_{start}"), &[numbered(one)]);
    }
    for distance in [0, 1, 240, 31_680, 31_681, 65_535, u32::MAX] {
        let one = LineNumbers {
            distance: Some(distance),
            ..NUMBERS
        };
        set.new_file(&format!("distance_{distance}"), &[numbered(one)]);
    }
    for restart in RESTARTS {
        let one = LineNumbers {
            every: 3,
            start: 4,
            distance: Some(300),
            restart,
        };
        let part = numbered(one);
        set.new_file(&format!("restart_{restart:?}"), &[part.clone(), part]);
    }
}

fn together(set: &mut Set) -> Vec<(String, Vec<u8>)> {
    let both = Section {
        borders: Some(around(LINE)),
        line_numbers: Some(LineNumbers {
            every: 2,
            start: 1,
            distance: Some(200),
            restart: LineRestart::Section,
        }),
        ..paper()
    };
    let text = |text: &str| HeaderFooter {
        odd: Some(vec![HeaderRun::Text(text.into())]),
        ..HeaderFooter::default()
    };
    let column = |gap_after| Column {
        width: 2_000,
        gap_after,
    };
    let full = Section {
        header: text("Top"),
        footer: text("End"),
        different_first: true,
        columns: vec![column(320), column(0)],
        separator: true,
        vertical_alignment: PageAlignment::Center,
        number_start: Some(3),
        grid: Some(DocumentGrid {
            kind: Some(GridKind::Lines),
            line_pitch: Some(312),
            char_space: None,
        }),
        ..both.clone()
    };
    set.new_file("both_full", &[full]);
    let blue = ParagraphBorder {
        color: Some([0, 0, 255]),
        style: RuleStyle::Double,
        width_eighth_pt: 6,
        ..LINE
    };
    let from_text = PageBorders {
        from_text: true,
        pages: BorderPages::NotFirst,
        ..around(blue)
    };
    let joined = Section {
        start: SectionBreak::Continuous,
        line_numbers: Some(LineNumbers {
            restart: LineRestart::Never,
            ..NUMBERS
        }),
        ..paper()
    };
    let several = [both.clone(), bordered(from_text), joined, paper()];
    let bases = [
        ("one".to_owned(), set.new_file("both", &[both])),
        ("several".to_owned(), set.new_file("both_several", &several)),
        ("bare".to_owned(), set.new_file("bare", &[paper(), paper()])),
    ];
    let kept = bases.into_iter();
    kept.filter_map(|(name, bytes)| Some((name, bytes?)))
        .collect()
}

/// Every way to change the last section of a file, and all its sections at once.
fn edits(set: &mut Set, base: &str, bytes: &[u8]) {
    type Edit = (&'static str, fn(&mut Section));
    let all: [Edit; 21] = [
        ("margin", |part| part.page.top += 200),
        ("add-borders", |part| part.borders = Some(around(LINE))),
        ("add-numbers", |part| part.line_numbers = Some(NUMBERS)),
        ("add-both", |part| {
            part.borders = Some(around(LINE));
            part.line_numbers = Some(NUMBERS);
        }),
        ("no-borders", |part| part.borders = None),
        ("no-numbers", |part| part.line_numbers = None),
        ("nothing", |part| {
            part.borders = None;
            part.line_numbers = None;
        }),
        ("no-top", |part| {
            part.borders.get_or_insert(around(LINE)).lines.top = None;
        }),
        ("hidden-top", |part| {
            part.borders.get_or_insert(around(LINE)).lines.top = Some(ParagraphBorder::default());
        }),
        ("other-left", |part| {
            part.borders.get_or_insert(around(LINE)).lines.left = Some(ParagraphBorder {
                style: RuleStyle::Wave,
                width_eighth_pt: 6,
                space_pt: 5,
                color: None,
                shadow: false,
            });
        }),
        ("from-text", |part| {
            part.borders.get_or_insert(around(LINE)).from_text = true;
        }),
        ("from-paper", |part| {
            part.borders.get_or_insert(around(LINE)).from_text = false;
        }),
        ("first", |part| {
            part.borders.get_or_insert(around(LINE)).pages = BorderPages::First;
        }),
        ("not-first", |part| {
            part.borders.get_or_insert(around(LINE)).pages = BorderPages::NotFirst;
        }),
        ("behind", |part| {
            part.borders.get_or_insert(around(LINE)).behind_text = true;
        }),
        ("mirrored", |part| {
            part.borders.get_or_insert(around(LINE)).mirrored = true;
        }),
        ("every", |part| {
            part.line_numbers.get_or_insert(NUMBERS).every = 7;
        }),
        ("start", |part| {
            part.line_numbers.get_or_insert(NUMBERS).start = 11;
        }),
        ("distance", |part| {
            part.line_numbers.get_or_insert(NUMBERS).distance = Some(400);
        }),
        ("by-section", |part| {
            part.line_numbers.get_or_insert(NUMBERS).restart = LineRestart::Section;
        }),
        ("never", |part| {
            part.line_numbers.get_or_insert(NUMBERS).restart = LineRestart::Never;
        }),
    ];
    for (name, edit) in all {
        set.edited(&format!("{base}_{name}"), bytes, |tx| {
            let last = sections(tx.model()).len() - 1;
            change(tx, last, edit)
        });
    }
    for (name, edit) in &all[3..7] {
        let whole = set.edited(&format!("{base}_all-{name}"), bytes, |tx| {
            (0..sections(tx.model()).len()).try_for_each(|index| change(tx, index, edit))
        });
        // A later change of the saved file, as after a pause in the work.
        if let Some(whole) = whole.filter(|_| *name == "add-both") {
            set.edited(&format!("{base}_added-and-removed"), &whole, |tx| {
                let count = sections(tx.model()).len();
                (0..count).try_for_each(|index| change(tx, index, all[6].1))
            });
        }
    }
    set.edited(&format!("{base}_silent"), bytes, |tx| {
        for id in tx.model().order().to_vec().into_iter().take(3) {
            if matches!(tx.model().object(id)?, Object::Paragraph(_)) {
                let mut properties = tx.model().paragraph_properties(id)?.clone();
                properties.flow.suppress_line_numbers = Some(true);
                tx.set_paragraph_properties(id, properties)?;
            }
        }
        Ok(())
    });
    set.edited(&format!("{base}_new-section"), bytes, |tx| {
        let (_, mut section) = sections(tx.model()).swap_remove(0);
        section.borders = Some(around(LINE));
        section.line_numbers = Some(NUMBERS);
        let id = tx.insert(Object::Paragraph("A new section".into()))?;
        self::set(tx, id, Some(section))
    });
    // The first section then goes on to the end of the second one.
    set.edited(&format!("{base}_joined"), bytes, |tx| {
        match sections(tx.model()).get(1) {
            Some(&(id, _)) => self::set(tx, id, None),
            None => Ok(()),
        }
    });
}

fn main() {
    let mut names = std::env::args().skip(1);
    let folder = names.next().expect("a folder for the files");
    std::fs::create_dir_all(format!("{folder}/word")).unwrap();
    let list = File::create(format!("{folder}/edges.jsonl")).unwrap();
    let mut set = Set { folder, list };
    borders(&mut set);
    numbers(&mut set);
    for (name, bytes) in together(&mut set) {
        edits(&mut set, &name, &bytes);
    }
    for (index, path) in names.enumerate() {
        let bytes = std::fs::read(path).unwrap();
        edits(&mut set, &format!("office{}", index + 1), &bytes);
    }
}
