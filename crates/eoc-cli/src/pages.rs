use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::io::{self, Write};

use eoc::DocumentApp;
use eoc::doc::{CutBy, PrintOptions};
use eoc::export::batch::{
    self, Cause, Content, Item, Notice, Outcome, Part, Receipt, Signal, Sink,
};
use eoc::export::sheet::{BannerValues, SheetOptions};
use eoc::export::{PageSelection, PaginationMetrics, show};
use eoc::model::{Location, SlideId, Snapshot};
use eoc::table::format::Locale;
use eoc::text::{ChartWord, FontId, FontIssue, FontIssueKind, Fonts, TextStyle, UnlistedFonts};
use serde_json::{Value, json};

use crate::args::Args;
use crate::calc::{Settings, evaluate};
use crate::cancel::Cancel;
use crate::error::{Code, Failure, Result};
use crate::input::Opened;
use crate::places::{Places, bookmarks, bytes};

pub type Pages = std::ops::RangeInclusive<u32>;

const PAGE_LIMIT: usize = 100_000;

/// Fonts available to one run, with the files that could not be used.
pub struct Typeface {
    pub fonts: Fonts,
    pub failures: Vec<Value>,
    style: TextStyle,
}

/// A word of charts and its text, given as `NAME=TEXT`.
fn chart_word(given: &str) -> Option<(ChartWord, &str)> {
    let (name, text) = given.split_once('=')?;
    let word = match name {
        "title" => ChartWord::Title,
        "axis-title" => ChartWord::AxisTitle,
        "increase" => ChartWord::Increase,
        "decrease" => ChartWord::Decrease,
        "total" => ChartWord::Total,
        _ => return None,
    };
    Some((word, text))
}

impl Typeface {
    pub fn load(args: &Args, opened: &Opened) -> Result<Self> {
        let mut fonts = opened.session.document_fonts(opened.id)?;
        let mut failures = Vec::new();
        let mut scans = Vec::new();
        if !args.has("--no-system-fonts") {
            scans.push(fonts.discover_system());
        }
        for directory in args.all("--font-dir") {
            let path = std::path::Path::new(directory);
            std::fs::read_dir(path)
                .map_err(|error| Failure::from(error).with("option", "--font-dir"))?;
            scans.push(fonts.discover(path));
        }
        for (path, error) in scans.into_iter().flat_map(|scan| scan.failures) {
            failures.push(json!({
                "file": path.file_name().unwrap_or_default().to_string_lossy(),
                "reason": format!("{error:?}"),
            }));
        }
        for given in args.all("--chart-word") {
            let (word, text) = given
                .to_str()
                .and_then(chart_word)
                .ok_or_else(|| Failure::argument("InvalidValue").with("option", "--chart-word"))?;
            fonts.set_chart_word(word, text);
        }
        let mut families = Vec::new();
        for family in args.all("--font") {
            let name = family
                .to_str()
                .ok_or_else(|| Failure::argument("InvalidValue").with("option", "--font"))?;
            families.push(name.to_owned());
        }
        Ok(Self {
            fonts,
            style: TextStyle {
                families,
                ..TextStyle::default()
            },
            failures,
        })
    }

    /// Fonts that are installed in several versions, each with the file in use first.
    pub fn versions(&self) -> Vec<Value> {
        let file = |&id: &FontId| {
            let path = self.fonts.file(id)?;
            let info = self.fonts.info(id).ok()?;
            Some(json!({
                "font": info.names.first(),
                "file": path.file_name().unwrap_or_default().to_string_lossy(),
                "version": (f64::from(info.revision) / 65.536).round() / 1000.,
            }))
        };
        let versions = self.fonts.versions();
        versions
            .iter()
            .map(|files| files.iter().filter_map(file).collect())
            .collect()
    }
}

/// What a report needs after the item has been consumed.
struct Names {
    snapshot: Snapshot,
    families: BTreeMap<FontId, String>,
    failures: Vec<Value>,
    versions: Vec<Value>,
    unlisted: UnlistedFonts,
    /// Slide number of each physical page.
    slides: Option<Vec<u32>>,
}

/// One document ready for `batch::run`, and the data its caller wants back with the outcome.
pub struct Prepared<T> {
    item: Item,
    names: Names,
    job: T,
}

pub struct Page {
    /// None for a file that holds every selected page.
    pub number: Option<u32>,
    pub bytes: Vec<u8>,
}

/// One-based slides, or every slide in order when no range is given.
pub fn slides(snapshot: &Snapshot, ranges: &[Pages]) -> Result<Vec<SlideId>> {
    let all = snapshot.model().slides();
    if ranges.is_empty() {
        return Ok(all.to_vec());
    }
    let mut found = Vec::new();
    for number in ranges.iter().cloned().flatten() {
        let id = all.get(number as usize - 1).ok_or_else(|| {
            Failure::argument("InvalidRange")
                .with("page", number)
                .with("pages", all.len())
        })?;
        if !found.contains(id) {
            found.push(*id);
        }
    }
    Ok(found)
}

/// Selected slides with their numbers. Hidden ones are left out unless a range names them.
fn visible(snapshot: &Snapshot, ranges: &[Pages]) -> Result<Vec<(u32, SlideId)>> {
    let model = snapshot.model();
    let chosen = slides(snapshot, ranges)?;
    let mut found = Vec::new();
    for (number, &id) in (1..).zip(model.slides()) {
        if chosen.contains(&id) && (!ranges.is_empty() || !model.slide_hidden(id)?) {
            found.push((number, id));
        }
    }
    Ok(found)
}

fn locale(snapshot: &Snapshot) -> Result<Locale> {
    match snapshot.model().document_language() {
        None => Ok(Locale::default()),
        Some(tag) if tag.eq_ignore_ascii_case("und") => Ok(Locale::default()),
        Some(tag) => {
            Locale::from_tag(tag).map_err(|_| Failure::new(Code::Unsupported, "DocumentLanguage"))
        }
    }
}

/// The current revision's pages, with workbook formulas evaluated first.
pub fn prepare<T>(
    args: &Args,
    opened: &Opened,
    settings: &Settings,
    ranges: &[Pages],
    target: batch::Target,
    job: T,
    cancel: &Cancel,
) -> Result<Prepared<T>> {
    let typeface = Typeface::load(args, opened)?;
    let versions = typeface.versions();
    let app = opened.session.input(opened.id)?.app();
    if app == DocumentApp::Table {
        evaluate(opened, settings, cancel)?;
    }
    let snapshot = opened.snapshot()?;
    let mut selection = PageSelection {
        ranges: ranges.to_vec(),
        allow_omissions: args.has("--allow-omissions"),
        allow_clipping: args.has("--allow-omissions"),
        ..PageSelection::default()
    };
    let mut numbers = None;
    let content = match app {
        DocumentApp::Doc => Content::Document {
            options: PrintOptions {
                default_style: typeface.style,
                date: settings.date(),
                ..PrintOptions::default()
            },
        },
        DocumentApp::Table => Content::Workbook {
            sheets: match args.text("--sheet")? {
                Some(name) => vec![
                    snapshot
                        .model()
                        .sheet_by_name(name)
                        .ok_or_else(|| Failure::argument("MissingSheet"))?,
                ],
                None => Vec::new(),
            },
            locale: locale(&snapshot)?,
            context: settings.context(&snapshot)?,
            page_limit: PAGE_LIMIT,
            options: SheetOptions {
                style: typeface.style,
                values: BannerValues {
                    now: Some(settings.context(&snapshot)?.now),
                    ..opened.names()
                },
                ..SheetOptions::default()
            },
        },
        DocumentApp::Show => {
            let (known, slides) = visible(&snapshot, ranges)?.into_iter().unzip();
            numbers = Some(known);
            selection = PageSelection::default();
            Content::Slides {
                slides,
                options: show::Options {
                    hidden: true,
                    ..show::Options::default()
                },
            }
        }
    };
    let families = typeface
        .fonts
        .faces()
        .filter_map(|(id, info)| Some((id, info.names.first()?.clone())))
        .collect();
    Ok(Prepared {
        names: Names {
            snapshot: snapshot.clone(),
            families,
            failures: typeface.failures,
            versions,
            unlisted: typeface.fonts.unlisted().clone(),
            slides: numbers,
        },
        item: Item {
            snapshot,
            fonts: typeface.fonts,
            content,
            selection,
            target,
        },
        job,
    })
}

impl Names {
    fn number(&self, physical: u32) -> u32 {
        self.slides
            .as_ref()
            .and_then(|numbers| numbers.get(physical as usize - 1))
            .copied()
            .unwrap_or(physical)
    }

    fn font(&self, issue: &FontIssue) -> Value {
        let mut value = json!({
            "kind": format!("{:?}", issue.kind),
            "requested": issue.requested,
            "used": self.families.get(&issue.used),
        });
        // The font is there, but the system does not list it, so Office does not use it either.
        let asked = issue.requested.as_deref();
        if issue.kind == FontIssueKind::MissingFont
            && let Some(file) = asked.and_then(|name| self.unlisted.file(name))
        {
            let name = file.file_name().unwrap_or_default();
            value["not_registered"] = name.to_string_lossy().into();
        }
        value
    }

    fn report(&self, receipt: &Receipt) -> Result<Value> {
        let places = Places::new(&self.snapshot);
        let index = bookmarks(self.snapshot.model())?;
        let mut metrics = "document";
        let (mut fonts, mut seen) = (Vec::new(), HashSet::new());
        let (mut links, mut truncated, mut omitted) = (Vec::new(), Vec::new(), Vec::new());
        let (mut unfinished, mut overflowing) = (Vec::new(), Vec::new());
        let (mut uncalculated, mut clipped) = (Vec::new(), Vec::new());
        for notice in &receipt.notices {
            let font = match notice {
                Notice::Metrics(found) => {
                    metrics = match found {
                        PaginationMetrics::Document => "document",
                        PaginationMetrics::Printer { .. } => "printer",
                        PaginationMetrics::MissingPrinter => "missing_printer",
                    };
                    continue;
                }
                Notice::ClippedSide { .. } => continue,
                Notice::TruncatedCell { physical, cell } => {
                    truncated.push(json!({ "page": physical, "at": places.cell(*cell) }));
                    continue;
                }
                Notice::Omitted(location) => {
                    omitted.push(places.location(location));
                    continue;
                }
                Notice::Clipped { physical, text } => {
                    let place = match text.cell {
                        Some(cell) => places.cell(cell),
                        None => places.object(text.object),
                    };
                    clipped.push(json!({
                        "page": physical,
                        "at": place,
                        "bytes": bytes(&text.bytes),
                        "cause": format!("{:?}", text.cause),
                        "cut_by": match text.cut_by() {
                            CutBy::Source => "source",
                            CutBy::Layout => "eoc",
                        },
                    }));
                    continue;
                }
                Notice::SkippedRule(rule) => {
                    let mut value = places.location(&Location::Cells(rule.range));
                    value["rule"] = format!("{:?}", rule.kind).into();
                    omitted.push(value);
                    continue;
                }
                Notice::WaitingCells(cells) => {
                    let mut value = places.location(&Location::Cells(cells.range));
                    value["shown"] = if cells.last_value {
                        "last_value"
                    } else {
                        "nothing"
                    }
                    .into();
                    uncalculated.push(value);
                    continue;
                }
                Notice::OmittedLink(id) => {
                    links.push(places.object(*id));
                    continue;
                }
                Notice::Unfinished(issue) => {
                    unfinished.push(places.diagnostic(issue));
                    continue;
                }
                Notice::OverflowingText(id) => {
                    overflowing.push(places.object(*id));
                    continue;
                }
                Notice::SlideFont(issue) => self.font(issue),
                Notice::DefaultFont(issue) => {
                    let mut value = self.font(issue);
                    value["kind"] = "MissingDefaultFont".into();
                    value
                }
                Notice::CellFont(cell, issue) => {
                    let mut value = self.font(issue);
                    value["location"] = places.cell(*cell);
                    value
                }
                Notice::ChartFont {
                    place,
                    chart,
                    label,
                    issue,
                } => {
                    let mut value = self.font(issue);
                    let mut location = places.location(place);
                    location["chart"] = chart.as_str().into();
                    value["location"] = location;
                    value["label"] = label.as_str().into();
                    value["characters"] = label.get(issue.bytes.clone()).into();
                    value
                }
                Notice::DocumentFont {
                    physical,
                    object,
                    bytes: range,
                    issue,
                } => {
                    let mut value = self.font(issue);
                    let mut location = places.object(*object);
                    if let Some(range) = range {
                        let marks: Vec<_> = index
                            .bookmarks
                            .iter()
                            .filter(|(_, target)| {
                                target.paragraph == *object
                                    && target.bytes.start < range.end
                                    && range.start < target.bytes.end
                            })
                            .map(|(name, _)| name)
                            .collect();
                        location["bytes"] = bytes(range);
                        location["bookmarks"] = json!(marks);
                    }
                    value["page"] = (*physical).into();
                    value["location"] = location;
                    value
                }
            };
            if seen.insert(font.clone()) {
                fonts.push(font);
            }
        }
        let pages = receipt.pages.iter().map(|&page| self.number(page));
        let numbers =
            |pages: &[u32]| -> Vec<u32> { pages.iter().map(|&page| self.number(page)).collect() };
        let embedding = &receipt.embedding;
        let replaced: Vec<_> = (embedding.replaced.iter())
            .map(|font| {
                let now = font.replacements.iter().map(|font| font.names.first());
                json!({
                    "font": font.names.first(),
                    "requested": font.requested,
                    "replacements": now.collect::<Vec<_>>(),
                    "pages": numbers(&font.pages),
                })
            })
            .collect();
        Ok(json!({
            "pages": pages.collect::<Vec<_>>(),
            "metrics": metrics,
            "font_issues": fonts,
            "font_failures": self.failures,
            "replaced_fonts": {
                "fonts": replaced,
                "changed_pages": numbers(&embedding.changed),
                "new_breaks_on_pages": numbers(&embedding.rebroken),
                "page_count": [embedding.original_pages, embedding.pages],
            },
            "font_versions": self.versions,
            "omitted_links": links,
            "truncated_cells": truncated,
            "omitted": omitted,
            "uncalculated": uncalculated,
            "unfinished": unfinished,
            "overflowing_text": overflowing,
            "clipped_text": clipped,
        }))
    }
}

struct Stream {
    part: Part,
    bytes: Vec<u8>,
}

impl Write for Stream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.bytes
            .try_reserve(data.len())
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct State<T> {
    names: Names,
    job: T,
    published: Value,
}

type Publish<'a, T> = &'a mut dyn FnMut(&T, Vec<Page>) -> Result<Value>;

/// Keeps the files of the current item in memory, so storage sees all of them or none.
struct Shelf<'a, 'b, T> {
    held: &'a RefCell<BTreeMap<usize, State<T>>>,
    files: Vec<Stream>,
    publish: Publish<'b, T>,
}

impl<T> Sink for Shelf<'_, '_, T> {
    type Stream = Stream;
    type Error = Failure;

    fn open(&mut self, file: batch::File) -> Result<Stream> {
        Ok(Stream {
            part: file.part,
            bytes: Vec::new(),
        })
    }

    fn close(&mut self, stream: Stream) -> Result<()> {
        self.files.push(stream);
        Ok(())
    }

    fn commit(&mut self, item: usize) -> Result<()> {
        let mut held = self.held.borrow_mut();
        let state = held
            .get_mut(&item)
            .ok_or_else(|| Failure::new(Code::InternalError, "UnknownItem"))?;
        let pages = std::mem::take(&mut self.files)
            .into_iter()
            .map(|file| Page {
                number: match file.part {
                    Part::Page(physical) => Some(state.names.number(physical)),
                    Part::Document | Part::Side { .. } => None,
                },
                bytes: file.bytes,
            })
            .collect();
        state.published = (self.publish)(&state.job, pages)?;
        Ok(())
    }

    fn discard(&mut self, _: usize) -> Result<()> {
        self.files.clear();
        Ok(())
    }
}

/// A finished item: its caller's data, the page report and what `publish` returned.
pub type Finished<T> = (T, Value, Value);

/// Lay out, encode and publish documents one after another. Each has its own outcome.
pub fn run<T>(
    count: usize,
    mut load: impl FnMut(usize) -> Result<Prepared<T>>,
    publish: Publish<'_, T>,
    cancel: &Cancel,
) -> Vec<Result<Finished<T>>> {
    let held = RefCell::new(BTreeMap::new());
    let mut shelf = Shelf {
        held: &held,
        files: Vec::new(),
        publish,
    };
    let outcomes = batch::run(
        count,
        |index| {
            let Prepared { item, names, job } = load(index)?;
            let state = State {
                names,
                job,
                published: Value::Null,
            };
            held.borrow_mut().insert(index, state);
            Ok(item)
        },
        &mut shelf,
        &mut |_| {
            if cancel.requested() {
                Signal::CancelAll
            } else {
                Signal::Continue
            }
        },
    );
    let mut held = held.into_inner();
    outcomes
        .into_iter()
        .enumerate()
        .map(|(index, outcome)| {
            let state = held.remove(&index);
            let cause = match (outcome, &state) {
                (Outcome::Written(receipt), Some(found)) => {
                    let report = found.names.report(&receipt)?;
                    return state
                        .map(|state| (state.job, report, state.published))
                        .ok_or_else(|| Failure::new(Code::InternalError, "UnknownItem"));
                }
                (Outcome::Written(_), None) => {
                    return Err(Failure::new(Code::InternalError, "UnknownItem"));
                }
                (Outcome::Cancelled { .. }, _) => return Err(Failure::cancelled()),
                (Outcome::Failed { cause, .. }, _) => cause,
            };
            let failure = match cause {
                Cause::Load(failure) | Cause::Sink(failure) | Cause::Commit(failure) => failure,
                Cause::Output(error) => error.into(),
            };
            Err(match &state {
                Some(state) => Places::new(&state.names.snapshot).locate(failure),
                None => failure,
            })
        })
        .collect()
}

/// Encode one document into memory for a caller that publishes it with other files.
pub fn encode<T>(prepared: Prepared<T>, cancel: &Cancel) -> Result<(Vec<Page>, Value)> {
    let mut prepared = Some(prepared);
    let mut files = Vec::new();
    let mut outcomes = run(
        1,
        |_| {
            prepared
                .take()
                .ok_or_else(|| Failure::new(Code::InternalError, "UnknownItem"))
        },
        &mut |_, pages| {
            files = pages;
            Ok(Value::Null)
        },
        cancel,
    );
    let (_, report, _) = outcomes
        .pop()
        .unwrap_or_else(|| Err(Failure::cancelled()))?;
    Ok((files, report))
}

/// One PDF of the current revision.
pub fn pdf(
    args: &Args,
    opened: &Opened,
    settings: &Settings,
    cancel: &Cancel,
) -> Result<(Vec<u8>, Value)> {
    let prepared = prepare(
        args,
        opened,
        settings,
        &[],
        batch::Target::Pdf(Default::default()),
        (),
        cancel,
    )?;
    single(prepared, cancel)
}

pub fn single<T>(prepared: Prepared<T>, cancel: &Cancel) -> Result<(Vec<u8>, Value)> {
    let (mut files, report) = encode(prepared, cancel)?;
    let file = files
        .pop()
        .ok_or_else(|| Failure::new(Code::InternalError, "NothingEncoded"))?;
    Ok((file.bytes, report))
}
