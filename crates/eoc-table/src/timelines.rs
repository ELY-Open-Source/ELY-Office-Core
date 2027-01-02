//! Timelines: the periods they show, clicks on them and their picture. Names, captions and sizes were
//! read from Excel 16.0.20625 and its PDF output.
use eoc_model::format::DateSystem;
use eoc_model::{
    CellAddress, CellPoint, Document, DrawingFollow, Model, ModelError, Object, ObjectId,
    PivotDates, PivotRest, PivotSource, SheetGraphic, Snapshot, Timeline, TimelineLevel,
    Transaction,
};

use crate::slicers::{
    Recheck, controlled, controls, dated, drop_object, filter, join, put, release, settle, shared,
    span,
};
use crate::workbook::table;

mod look;
pub use look::draws_style;
pub(crate) use look::{clear_at, look, period_at};

type Result<T> = std::result::Result<T, ModelError>;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A period of a timeline with its first and last day, as serials of the workbook.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Period {
    pub label: String,
    /// The text above the first period of a year or, for days, of a month.
    pub heading: Option<String>,
    pub first: i32,
    pub last: i32,
}

pub(crate) fn timeline(model: &Model, sheet: ObjectId, index: usize) -> Result<&Timeline> {
    let drawing = table(model, sheet)?.drawings().get(index);
    match drawing.map(|drawing| &drawing.graphic) {
        Some(SheetGraphic::Timeline(timeline)) => Ok(timeline),
        _ => Err(ModelError::InvalidLocation),
    }
}

fn date(system: DateSystem, day: i32) -> Result<(i32, u8, u8)> {
    let date = system.date(day.into());
    date.map_err(|_| ModelError::InvalidLocation)
}

fn serial(system: DateSystem, year: i32, month: u8, day: u8) -> Result<i32> {
    let serial = system.serial(year, month, day).ok();
    serial
        .and_then(|serial| i32::try_from(serial).ok())
        .ok_or(ModelError::InvalidLocation)
}

/// The first month of the period that starts `months` after January.
fn later(year: i32, months: u32) -> (i32, u8) {
    (year + (months / 12) as i32, (months % 12) as u8 + 1)
}

/// The first day of the first year with data, and the first one after the last period.
pub fn bounds(model: &Model, source: &PivotSource) -> Result<[i32; 2]> {
    let system = model.calculation_settings().date_system;
    let (_, [low, high]) = span(model, source)?;
    let (first, last) = (date(system, low)?.0, date(system, high + 1)?.0);
    Ok([
        serial(system, first, 1, 1)?,
        serial(system, last + 1, 1, 1)?,
    ])
}

/// All periods from the first year with data on. Excel ends with the year of the day after the last one.
pub fn periods(model: &Model, timeline: &Timeline) -> Result<Vec<Period>> {
    let system = model.calculation_settings().date_system;
    let (_, [low, high]) = span(model, &timeline.source)?;
    let (first, last) = (date(system, low)?.0, date(system, high + 1)?.0);
    let mut periods = Vec::new();
    let months: u32 = match timeline.level {
        TimelineLevel::Years => 12,
        TimelineLevel::Quarters => 3,
        TimelineLevel::Months | TimelineLevel::Days => 1,
    };
    for year in first..=last {
        for start in (0..12).step_by(months as usize) {
            let begin = {
                let (year, month) = later(year, start);
                serial(system, year, month, 1)?
            };
            let end = {
                let (year, month) = later(year, start + months);
                serial(system, year, month, 1)? - 1
            };
            let name = MONTHS[start as usize].to_uppercase();
            if timeline.level == TimelineLevel::Days {
                for day in begin..=end {
                    periods.push(Period {
                        label: (day - begin + 1).to_string(),
                        heading: (day == begin).then(|| format!("{name} {year}")),
                        first: day,
                        last: day,
                    });
                }
                continue;
            }
            periods.push(Period {
                label: match timeline.level {
                    TimelineLevel::Years => year.to_string(),
                    TimelineLevel::Quarters => format!("Q{}", start / 3 + 1),
                    _ => name,
                },
                heading: (start == 0 && timeline.level != TimelineLevel::Years)
                    .then(|| year.to_string()),
                first: begin,
                last: end,
            });
        }
    }
    Ok(periods)
}

/// The chosen days of a timeline. None is all time.
pub fn chosen(model: &Model, timeline: &Timeline) -> Result<Option<[i32; 2]>> {
    Ok(span(model, &timeline.source)?.0)
}

/// Joins two dates and names what they share only once.
fn joined([(first, first_year), (last, last_year)]: [(String, i32); 2], comma: &str) -> String {
    if (&first, first_year) == (&last, last_year) {
        format!("{first}{comma} {first_year}")
    } else if first_year == last_year {
        format!("{first} - {last}{comma} {last_year}")
    } else {
        format!("{first}{comma} {first_year} - {last}{comma} {last_year}")
    }
}

/// The chosen time in the largest units that it fills, like `Q1 - Q2 2024` or `Jan 9, 2024`.
pub fn caption(system: DateSystem, chosen: Option<[i32; 2]>) -> Result<String> {
    let Some([first, last]) = chosen else {
        return Ok("All Periods".to_owned());
    };
    let (year, month, day) = date(system, first)?;
    // The day after the end starts a new period if the end fills its own one.
    let (next_year, next_month, next_day) = date(system, last + 1)?;
    if (day, next_day) == (1, 1) {
        let (end_year, end_month) = if next_month == 1 {
            (next_year - 1, 12)
        } else {
            (next_year, next_month - 1)
        };
        if (month, end_month) == (1, 12) {
            return Ok(if year == end_year {
                year.to_string()
            } else {
                format!("{year} - {end_year}")
            });
        }
        if month % 3 == 1 && end_month % 3 == 0 {
            let quarter = |month: u8| format!("Q{}", month.div_ceil(3));
            return Ok(joined(
                [(quarter(month), year), (quarter(end_month), end_year)],
                "",
            ));
        }
        let name = |month: u8| MONTHS[usize::from(month) - 1].to_owned();
        return Ok(joined(
            [(name(month), year), (name(end_month), end_year)],
            "",
        ));
    }
    let (end_year, end_month, end_day) = date(system, last)?;
    let name = |month: u8, day: u8| format!("{} {day}", MONTHS[usize::from(month) - 1]);
    Ok(joined(
        [
            (name(month, day), year),
            (name(end_month, end_day), end_year),
        ],
        ",",
    ))
}

/// Changes the caption, the level, the first visible day, the built-in style or what the timeline shows
/// around its bars.
pub fn change(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    index: usize,
    edit: impl FnOnce(&mut Timeline),
) -> Result<()> {
    tx.model().check_drawings(sheet)?;
    let old = timeline(tx.model(), sheet, index)?;
    let mut new = old.clone();
    edit(&mut new);
    let fixed = |t: &Timeline| (t.name.clone(), t.cache.clone(), t.source.clone());
    let drawn = draws_style(&new.style) || tx.model().timeline_look(&new.style).is_some();
    let known = old.style == new.style || drawn;
    if fixed(old) != fixed(&new) || !known {
        return Err(ModelError::InvalidLocation);
    }
    let mut next = table(tx.model(), sheet)?.clone();
    let mut drawings = next.drawings().to_vec();
    drawings[index].partial = !drawn;
    drawings[index].graphic = SheetGraphic::Timeline(Box::new(new));
    next.set_drawings(drawings)
        .map_err(|_| ModelError::InvalidLocation)?;
    tx.replace(sheet, Object::Table(next))
}

/// Puts a timeline for a date field of a pivot table above all other drawings of any worksheet. It
/// shows months from the first year on, and no time is chosen.
pub fn insert(
    doc: &Document,
    source: &Snapshot,
    (sheet, corners): (ObjectId, [CellPoint; 2]),
    pivot: CellAddress,
    field: &str,
) -> Result<Snapshot> {
    let (fields, layout) = controlled(source.model(), (pivot, field), true)?;
    if !dated(source.model(), &fields)? {
        return Err(ModelError::InvalidLocation);
    }
    span(source.model(), &fields)?;
    let shared = controls(source.model(), &fields, true);
    let wanted = shared.map_or_else(|| fields.clone(), |(_, all)| all.clone());
    let shared = shared.map(|(cache, _)| cache.to_owned());
    let caption = fields.field.clone();
    join(doc, source, layout, move |tx| {
        let place = (sheet, corners, DrawingFollow::Move);
        let names = (&*caption, "NativeTimeline_");
        put(tx, place, names, shared, |name, cache| {
            SheetGraphic::Timeline(Box::new(Timeline {
                name,
                cache,
                source: wanted,
                caption: caption.clone(),
                header: true,
                label: true,
                scale: true,
                scrollbar: true,
                level: TimelineLevel::Months,
                first: None,
                style: Timeline::STYLE.to_owned(),
            }))
        })
        .map(drop)
    })
}

/// Removes a timeline. Its pivot tables show all records again, as in Excel, unless another timeline
/// still shows the same time.
pub fn remove(
    doc: &Document,
    source: &Snapshot,
    sheet: ObjectId,
    index: usize,
) -> Result<Snapshot> {
    let timeline = timeline(source.model(), sheet, index)?;
    if shared(source.model(), &timeline.cache) {
        return doc.edit(source.version(), |tx| drop_object(tx, sheet, index));
    }
    release(doc, source, &timeline.source, (sheet, index))
}

/// Keeps the records of these days, both ends included, in every pivot table of the timeline. None
/// brings back all records, also those without a date. A click passes the days of one period, and
/// dragging those from the first to the last one.
pub fn choose(
    doc: &Document,
    source: &Snapshot,
    sheet: ObjectId,
    index: usize,
    days: Option<[i32; 2]>,
) -> Result<Snapshot> {
    let timeline = timeline(source.model(), sheet, index)?;
    if days.is_some_and(|[first, last]| first > last) {
        return Err(ModelError::InvalidLocation);
    }
    if let Some(rest) = &timeline.source.rest {
        let rest = PivotRest {
            days,
            ..PivotRest::clone(rest)
        };
        return settle(doc, source, (&timeline.source, &timeline.cache), rest);
    }
    filter(
        doc,
        source,
        (&timeline.source, Recheck::Nobody),
        |layout, own, _| {
            let field = own.field;
            layout.dates.retain(|dates| dates.field != field);
            layout
                .dates
                .extend(days.map(|[first, last]| PivotDates { field, first, last }));
            Ok(())
        },
    )
}
