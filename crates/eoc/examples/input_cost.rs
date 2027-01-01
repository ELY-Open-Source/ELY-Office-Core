//! Median cost of each part of one keystroke, in microseconds.
//! input_cost doc|table|show FILE OBJECT|SHEET BYTE|ROW COUNT
use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::time::Instant;

use eoc::doc::{Pagination, PrintOptions};
use eoc::export::show::{Options, Output};
use eoc::model::{CellAddress, CellValue, ChangeSet, EditTarget};
use eoc::render::{DeviceRect, Draw, EMU_PER_LOGICAL_PX, Viewport};
use eoc::table::eval::Context;
use eoc::table::{edit, grid::GridView};
use eoc::text::TextStyle;
use eoc::{Affinity, Layout, Position, SelectMode, Session};

#[derive(Default)]
struct Phases(BTreeMap<&'static str, Vec<f64>>);

impl Phases {
    fn time<T>(&mut self, name: &'static str, act: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let value = std::hint::black_box(act());
        let spent = start.elapsed().as_secs_f64() * 1e6;
        self.0.entry(name).or_default().push(spent);
        value
    }
}

/// The errors of the SDK are plain values, so their debug text is all a tool can print.
trait Say<T> {
    fn say(self) -> Result<T, String>;
}

impl<T, E: std::fmt::Debug> Say<T> for Result<T, E> {
    fn say(self) -> Result<T, String> {
        self.map_err(|error| format!("{error:?}"))
    }
}

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [app, path, first, second, count] = args.as_slice() else {
        return Err("usage".into());
    };
    let (second, count): (usize, usize) = (second.parse().say()?, count.parse().say()?);
    let bytes = std::fs::read(path).say()?;
    let mut session = Session::default();
    let id = if app == "table" {
        session.open_workbook_bytes(&bytes, None, |_| false).say()?
    } else {
        session.open_bytes(&bytes).say()?
    };
    let mut fonts = session.document_fonts(id).say()?;
    fonts.discover_system();
    let side = NonZeroU64::MIN.saturating_add(20_000_000);
    let layout = Layout {
        content_width_emu: side,
        content_height_emu: side,
    };
    let mut view = session.attach_view(id, layout).say()?;
    let mut phases = Phases::default();
    let document = session.document(id).say()?;
    let start = document.snapshot().say()?;
    println!("objects {}", start.model().order().len());
    if app == "table" {
        let table = start.model().sheet_by_name(first).ok_or("sheet")?;
        let at = CellAddress {
            table,
            row: second as u32,
            column: 0,
        };
        let area = DeviceRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let style = TextStyle::default();
        for n in 0..count {
            let base = document.snapshot().say()?;
            let next = phases
                .time("1 model", || {
                    document.edit(base.version(), |tx| {
                        edit::set_value(tx, at, CellValue::Text(format!("{n}")))?;
                        Ok(())
                    })
                })
                .say()?;
            phases.time("  of it changes", || {
                ChangeSet::between(base.model(), next.model())
            });
            let mut grid = GridView::new(1920, 1080, 1., 1.).say()?;
            grid.calculation = Context {
                now: 46_000.,
                seed: 1,
                cell_limit: 1 << 26,
            };
            let laid = phases
                .time("2 grid layout", || grid.layout(&next, table))
                .say()?;
            let before = grid.layout(&base, table).say()?;
            let changed = phases
                .time("3 changed cells", || laid.changed_since(&before))
                .say()?
                .ok_or("whole view")?;
            phases.time("4 shape changed", || {
                for &index in &changed {
                    laid.text(index, &mut fonts, &style).say()?;
                }
                Ok::<_, String>(())
            })?;
            phases.time("5 paint changed", || {
                for &index in &changed {
                    let clip = laid.visible()[index].clip;
                    laid.paint(&mut fonts, &style, clip, 1920 * 1080 * 4)
                        .say()?;
                }
                Ok::<_, String>(())
            })?;
            phases
                .time("6 paint 1080p", || {
                    laid.paint(&mut fonts, &style, area, 1920 * 1080 * 4)
                })
                .say()?;
            if n + 1 == count {
                println!("cells {} changed {}", laid.visible().len(), changed.len());
            }
        }
    } else {
        let object = start.model().order()[first.parse::<usize>().say()?];
        let target = EditTarget::Object(object);
        let mut shown = None;
        let mut draws = Vec::new();
        if app == "show" {
            let model = start.model();
            let size = model.slide_size().ok_or("size")?;
            let side = |emu| NonZeroU64::new(emu).ok_or("size");
            let (width, height) = (side(size.width_emu)?, side(size.height_emu)?);
            view = session
                .attach_view(
                    id,
                    Layout {
                        content_width_emu: width,
                        content_height_emu: height,
                    },
                )
                .say()?;
            let zoom = 1920. * EMU_PER_LOGICAL_PX as f64 / size.width_emu as f64;
            view.set_viewport(Viewport::new(1920, 1080, zoom, 1.).say()?);
            let layers = model.slide_layers(model.slides()[0]).say()?;
            // A group draws its members.
            let outer = layers.iter().filter(|layer| layer.parent.is_none());
            draws.extend(outer.map(|layer| Draw::Drawing {
                id: layer.id,
                angle: 0,
                rgba: [0, 0, 0, 255],
            }));
        }
        let mut pages = Pagination::default();
        let options = PrintOptions::default();
        if app == "doc" {
            pages.finish(&start, &mut fonts, &options).say()?;
        }
        let version = start.version();
        let at = Position::Utf8(second);
        session
            .select_text(&mut view, version, target, at, SelectMode::Replace)
            .say()?;
        for n in 0..count {
            let base = document.snapshot().say()?;
            let next = phases
                .time("1 model", || {
                    session.type_text(&mut view, base.version(), "x")
                })
                .say()?;
            phases.time("  of it changes", || {
                ChangeSet::between(base.model(), next.model())
            });
            if app == "doc" {
                let anchor = next
                    .anchor_utf8(target, second + n + 1, Affinity::After)
                    .say()?;
                let mut through = 1;
                loop {
                    let done = phases
                        .time("2 layout", || {
                            pages.through(&next, &mut fonts, &options, through)
                        })
                        .say()?;
                    match phases.time("3 locate", || pages.locate(&next, &anchor)) {
                        Ok(Some(at)) => {
                            let page =
                                phases.time("4 page", || pages.page(&next, at.page).cloned());
                            let page = page.say()?;
                            if n + 1 == count {
                                println!("page {} lines {} {done:?}", at.page, page.lines.len());
                            }
                            break;
                        }
                        Ok(None) => return Err("caret".into()),
                        Err(_) => through = done.confirmed.max(through) + 8,
                    }
                }
            } else {
                let slides = [next.model().slides()[0]];
                let frame = phases
                    .time("4 frame", || match &shown {
                        Some(old) => session.next_view_frame(&mut view, &draws, &mut fonts, old),
                        None => session.view_frame(&mut view, &draws, &mut fonts),
                    })
                    .say()?;
                if let Some(old) = &shown {
                    let changed = phases
                        .time("5 changed area", || frame.changes_since(old))
                        .say()?;
                    phases.time("6 paint changed", || {
                        for &area in &changed.regions {
                            frame.list().paint(area, 1920 * 1080 * 4).say()?;
                        }
                        Ok::<_, String>(())
                    })?;
                    if n + 1 == count {
                        println!(
                            "objects {} reused {} areas {:?} full {:?}",
                            draws.len(),
                            frame.list().reused(),
                            changed.regions,
                            changed.full
                        );
                    }
                }
                shown = Some(frame);
                let hidden = Options {
                    hidden: true,
                    ..Options::default()
                };
                let mut output = phases
                    .time("2 slide layout", || {
                        Output::new(&next, &slides, &mut fonts, &hidden)
                    })
                    .say()?;
                phases
                    .time("3 paint 1080p", || {
                        output.image(0, 144, [255; 4], &mut || false)
                    })
                    .say()?;
            }
        }
    }
    for (name, mut all) in phases.0 {
        let first = all[0];
        let calls = all.len();
        all.sort_by(f64::total_cmp);
        let p95 = all[(calls * 95).div_ceil(100) - 1];
        println!(
            "{name:20} first {first:9.0}  p50 {:9.0}  p95 {p95:9.0}  calls {calls}",
            all[calls / 2]
        );
    }
    Ok(())
}
