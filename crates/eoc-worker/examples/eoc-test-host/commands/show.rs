use std::collections::BTreeMap;
use std::sync::Arc;

use eoc::model::{
    AlignTo, AnimationEffect, AnimationStart, BoxDesign, BoxFit, BoxParagraph, Comment, CommentId,
    CommentTarget, CommentThread, Document, Drawing, DrawingStyle, Fill, Format, MediaKind,
    MediaSource, Model, Object, ObjectId, PageDesign, Placeholder, PlaceholderKind, Shadow, Shape,
    SlideAlign, SlideAnimation, SlideAxis, SlideDesign, SlideGuide, SlideId, SlideLayout,
    SlideMaster, SlideMedia, SlidePaint, SlideRect, SlideSelection, SlideSize, SlideTransition,
    Snapshot, Theme, Transaction, TransitionEffect, Version,
};
use eoc::{EditTarget, Layout, Session, View};
use serde_json::{Map, Value, json};

use super::{MM100, Stage, Step, broken, int, list, missing, text};
use crate::invalid;

const CLIP: &[u8] = include_bytes!("../../../../../tests/fixtures/sync.mp4");
const TWIP: i64 = 635;
/// The slide of the host commands, 254 by 190.5 mm.
const SIZE: SlideSize = SlideSize {
    width_emu: 25_400 * MM100 as u64,
    height_emu: 19_050 * MM100 as u64,
};
const EFFECTS: [(&str, AnimationEffect); 2] = [
    ("ooo-entrance-fade-in", AnimationEffect::FadeIn),
    ("ooo-entrance-fly-in", AnimationEffect::FlyIn),
];

pub struct Show {
    session: Session<'static>,
    doc: Arc<Document>,
    view: Option<View>,
    /// Host numbers of the pages that existed before the command.
    pages: BTreeMap<i64, SlideId>,
    active: SlideId,
    /// Host numbers of the comments, which are strings.
    remarks: BTreeMap<String, CommentId>,
    selection: Vec<ObjectId>,
}

fn title_of(model: &Model, page: SlideId) -> Step<Option<ObjectId>> {
    for id in objects(model, page)? {
        let title = model
            .box_design(id)?
            .and_then(|design| design.placeholder)
            .is_some_and(|slot| slot.kind == PlaceholderKind::Title);
        if title {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Top-level objects from back to front.
fn objects(model: &Model, page: SlideId) -> Step<Vec<ObjectId>> {
    Ok(model
        .slide_layers(page)?
        .into_iter()
        .filter(|layer| layer.parent.is_none())
        .map(|layer| layer.id)
        .collect())
}

fn drawing(model: &Model, id: ObjectId) -> Step<&Drawing> {
    match model.object(id)? {
        Object::Drawing(drawing) => Ok(drawing),
        other => Err(broken(other)),
    }
}

fn shape(kind: &str) -> Step<Shape> {
    Ok(match kind {
        "text" | "r" | "s" | "t" => Shape::TextBox(kind.into()),
        "rectangle" => Shape::Rectangle,
        "ellipse" => Shape::Ellipse,
        other => return Err(broken(("shape", other))),
    })
}

fn frame(rect: [i64; 4], shape: Shape) -> Step<Drawing> {
    let size = |n: i64| u64::try_from(n * MM100).map_err(|_| broken("size"));
    Ok(Drawing {
        left_emu: rect[0] * MM100,
        top_emu: rect[1] * MM100,
        width_emu: size(rect[2])?,
        height_emu: size(rect[3])?,
        shape,
    })
}

fn rgb(value: i64) -> [u8; 4] {
    let [_, r, g, b] = (value as u32).to_be_bytes();
    [r, g, b, 255]
}

fn code([r, g, b, _]: [u8; 4]) -> i64 {
    i64::from(u32::from_be_bytes([0, r, g, b]))
}

fn slot(kind: PlaceholderKind) -> BoxDesign {
    BoxDesign {
        placeholder: Some(Placeholder { kind, index: None }),
        ..BoxDesign::default()
    }
}

/// One master for each name, each with one layout of the same name.
fn design(masters: &[Value], themes: &[Value], theme: Option<&str>) -> Step<SlideDesign> {
    let mut design = SlideDesign::default();
    for name in themes {
        design.themes.insert(
            text(name)?.into(),
            Theme {
                major: "1".into(),
                minor: "2".into(),
                colors: BTreeMap::new(),
            },
        );
    }
    for name in masters {
        let name = text(name)?;
        design.masters.insert(
            name.into(),
            SlideMaster {
                theme: theme.map(Into::into),
                ..SlideMaster::default()
            },
        );
        design.layouts.insert(
            name.into(),
            SlideLayout {
                master: name.into(),
                ..SlideLayout::default()
            },
        );
    }
    Ok(design)
}

impl Show {
    fn snapshot(&self) -> Step<Snapshot> {
        Ok(self.doc.snapshot()?)
    }

    fn change(&self, expected: Version, apply: impl FnOnce(&mut Transaction<'_>) -> Step) -> Step {
        let mut stopped = None;
        let result = self.doc.edit(expected, |tx| {
            apply(tx).map_err(|stop| {
                stopped = Some(stop);
                eoc::model::ModelError::Cancelled
            })
        });
        match stopped {
            Some(stop) => Err(stop),
            None => Ok(result.map(drop)?),
        }
    }

    fn page(&self, index: &Value) -> Step<SlideId> {
        let index: usize = int(index)?;
        self.snapshot()?
            .model()
            .slides()
            .get(index)
            .copied()
            .ok_or_else(|| missing("slide"))
    }

    /// The object that the command works on, taken from the kernel's own selection check.
    fn target(&self, model: &Model) -> Step<ObjectId> {
        self.selected(model)?
            .objects()
            .first()
            .copied()
            .ok_or_else(|| missing("selection"))
    }

    fn selected(&self, model: &Model) -> Step<SlideSelection> {
        Ok(model.select_objects(self.active, &self.selection)?)
    }

    /// Inserts an object and selects it, as the host does after drawing.
    fn draw(&mut self, expected: Version, drawing: Drawing, design: BoxDesign) -> Step {
        let (page, mut made) = (self.active, None);
        self.change(expected, |tx| {
            let id = tx.insert_on_slide(page, drawing)?;
            if design != BoxDesign::default() {
                tx.set_box_design(id, design)?;
            }
            made = Some(id);
            Ok(())
        })?;
        let view = self.view.as_mut().ok_or_else(|| missing("view"))?;
        self.session.select(view, made)?;
        Ok(())
    }

    fn arrange(&self, name: &str, expected: Version) -> Step {
        let side = match name.rsplit('_').next() {
            Some("left") => SlideAlign::Left,
            Some("center") => SlideAlign::Center,
            Some("right") => SlideAlign::Right,
            Some("top") => SlideAlign::Top,
            Some("middle") => SlideAlign::Middle,
            Some("bottom") => SlideAlign::Bottom,
            other => return Err(broken(other)),
        };
        self.change(expected, |tx| {
            let selected = self.selected(tx.model())?;
            Ok(tx.align_objects(&selected, side, AlignTo::Selection)?)
        })
    }

    fn slides(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        let active = self.active;
        let at = |model: &Model| {
            model
                .slides()
                .iter()
                .position(|id| *id == active)
                .ok_or_else(|| missing("slide"))
        };
        match name {
            "op.slide.insert" => self.change(expected, |tx| {
                let index = at(tx.model())?;
                tx.insert_slide(index + 1)?;
                Ok(())
            }),
            "op.slide.duplicate" => self.change(expected, |tx| {
                let copy = tx.duplicate_slide(active)?;
                let index = at(tx.model())?;
                Ok(tx.move_slide(copy, index + 1)?)
            }),
            "op.slide.delete" => self.change(expected, |tx| Ok(tx.remove_slide(active)?)),
            "op.slide.hide" | "op.slide.show" => {
                let hidden = name.ends_with("hide");
                self.change(expected, |tx| Ok(tx.set_slide_hidden(active, hidden)?))
            }
            "op.slide.up" | "op.slide.down" | "op.slide.first" | "op.slide.last" => {
                self.change(expected, |tx| {
                    let (index, last) = (at(tx.model())?, tx.model().slides().len() - 1);
                    let to = match name {
                        "op.slide.up" => index - 1,
                        "op.slide.down" => index + 1,
                        "op.slide.first" => 0,
                        _ => last,
                    };
                    Ok(tx.move_slide(active, to)?)
                })
            }
            "op.slide.at" => {
                if args[0] != "move" {
                    return Err(broken(&args[0]));
                }
                let (page, to) = (self.page(&args[1])?, int(&args[2])?);
                self.change(expected, |tx| Ok(tx.move_slide(page, to)?))
            }
            "op.slide.clear" => {
                let mut pages = Vec::new();
                for index in text(&args[0])?.split(';') {
                    pages.push(self.page(&json!(index.parse::<i64>().map_err(broken)?))?);
                }
                self.change(expected, |tx| {
                    for page in pages {
                        for id in objects(tx.model(), page)? {
                            tx.remove(id)?;
                        }
                    }
                    Ok(())
                })
            }
            "op.slide.text" => {
                if args[1] != "title" {
                    return Err(broken(&args[1]));
                }
                let page = self.page(&args[0])?;
                self.change(expected, |tx| {
                    let id = title_of(tx.model(), page)?.ok_or_else(|| missing("title"))?;
                    let mut title = drawing(tx.model(), id)?.clone();
                    title.shape = Shape::TextBox(text(&args[2])?.into());
                    Ok(tx.replace(id, Object::Drawing(title))?)
                })
            }
            "op.slide.master" => {
                let layout = text(&args[0])?;
                self.change(expected, |tx| Ok(tx.reapply_layout(active, layout)?))
            }
            "op.slide.theme" => {
                let theme = text(&args[0])?;
                self.change(expected, |tx| {
                    let mut design = tx.model().slide_design().clone();
                    for master in design.masters.values_mut() {
                        master.theme = Some(theme.into());
                    }
                    Ok(tx.set_slide_design(design)?)
                })
            }
            "op.page.follow" => self.change(expected, |tx| {
                let mut page = tx.model().page_design(active)?.clone();
                page.layer.background = None;
                Ok(tx.set_page_design(active, page)?)
            }),
            "op.notes.set" => {
                let page = self.page(&args[1])?;
                self.change(expected, |tx| {
                    Ok(tx.set_slide_notes(page, text(&args[0])?.into())?)
                })
            }
            "op.slide.transition" => {
                let spec: Value =
                    serde_json::from_str(text(&args[0])?).map_err(|_| broken("json"))?;
                if spec["preset"] != "fade-smoothly" || spec["advance"] != "auto" {
                    return Err(broken(&spec["preset"]));
                }
                let ms = |key: &str| {
                    spec[key]
                        .as_f64()
                        .map(|s| (s * 1000.).round() as u32)
                        .ok_or_else(|| broken(key))
                };
                let value = SlideTransition {
                    effect: TransitionEffect::FadeSmoothly,
                    duration_ms: Some(ms("duration")?),
                    advance_after_ms: Some(ms("time")?),
                    advance_click: Some(false),
                    ..SlideTransition::default()
                };
                self.change(expected, |tx| {
                    if spec["all"] == true {
                        Ok(tx.set_all_slide_transitions(value)?)
                    } else {
                        Ok(tx.set_slide_transition(active, value)?)
                    }
                })
            }
            _ => self.shapes(name, args, expected),
        }
    }

    fn shapes(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        let active = self.active;
        match name {
            "op.animation.add" => {
                let spec: Value =
                    serde_json::from_str(text(&args[0])?).map_err(|_| broken("json"))?;
                let preset = text(&spec["preset"])?;
                let effect = EFFECTS
                    .into_iter()
                    .find(|(name, _)| *name == preset)
                    .ok_or_else(|| broken(preset))?
                    .1;
                self.change(expected, |tx| {
                    let target = self.target(tx.model())?;
                    let end = tx.model().slide_animations(active)?.len();
                    Ok(tx.insert_animation(active, end, SlideAnimation::new(target, effect))?)
                })
            }
            "op.media.insert" => {
                let size = [int::<i64>(&args[2])?, int::<i64>(&args[3])?];
                let media = SlideMedia::new(
                    MediaKind::Video,
                    MediaSource::Embedded {
                        mime: "video/mp4".into(),
                        bytes: CLIP.into(),
                    },
                );
                let place = frame([0, 0, size[0], size[1]], Shape::Rectangle)?;
                self.change(expected, |tx| {
                    tx.insert_slide_media(active, place, media)?;
                    Ok(())
                })
            }
            "op.remark.edit" | "op.remark.delete" => {
                let id = match self.remarks.get(text(&args[0])?) {
                    Some(id) => *id,
                    // A number that the document never had is asked for with a foreign one.
                    None => stranger()?,
                };
                self.change(expected, |tx| {
                    if name.ends_with("edit") {
                        Ok(tx.edit_comment(id, text(&args[1])?.into())?)
                    } else {
                        Ok(tx.remove_comment(id).map(drop)?)
                    }
                })
            }
            "op.show.clear_format" => self.change(expected, |tx| {
                let id = objects(tx.model(), active)?[0];
                let end = EditTarget::Object(id).text(tx.model())?.len();
                Ok(tx.set_text_format(id, 0..end, Format::default())?)
            }),
            "op.show.demote" | "op.show.promote" => self.change(expected, |tx| {
                let id = objects(tx.model(), active)?[0];
                let level = tx.model().effective_box(id)?.paragraphs[0].level;
                let mut design = tx.model().box_design(id)?.cloned().unwrap_or_default();
                design.paragraphs.entry(0).or_default().level = if name.ends_with("demote") {
                    Some(level + 1)
                } else {
                    level.checked_sub(1)
                };
                Ok(tx.set_box_design(id, design)?)
            }),
            "op.draw.text" => {
                let mut design = BoxDesign::default();
                design.properties.fit = Some(BoxFit::ResizeShape);
                let place = frame([1000, 1000, 8000, 2000], Shape::TextBox(String::new()))?;
                self.draw(expected, place, design)
            }
            "op.object.shadow" => {
                let on = args[0].as_bool().ok_or_else(|| broken("shadow"))?;
                self.change(expected, |tx| {
                    let id = self.target(tx.model())?;
                    let mut style = tx.model().drawing_style(id)?.cloned().unwrap_or_default();
                    style.shadow = on.then_some(Shadow {
                        offset_emu: [2 * 12_700; 2],
                        blur_emu: 4 * 12_700,
                        rgba: [0, 0, 0, 128],
                        ..Shadow::default()
                    });
                    Ok(tx.set_drawing_style(id, style)?)
                })
            }
            "op.object.x" | "op.object.y" | "op.object.move" => self.change(expected, |tx| {
                let selected = self.selected(tx.model())?;
                let id = self.target(tx.model())?;
                let now = drawing(tx.model(), id)?;
                let mut delta = [0; 2];
                let place = |value: &Value| int::<i64>(value).map(|n| n * TWIP);
                if !name.ends_with('y') {
                    delta[0] = place(&args[0])? - now.left_emu;
                }
                if !name.ends_with('x') {
                    delta[1] = place(&args[args.len() - 1])? - now.top_emu;
                }
                Ok(tx.move_objects(&selected, delta)?)
            }),
            "op.object.width" | "op.object.height" => self.change(expected, |tx| {
                let id = self.target(tx.model())?;
                let mut next = drawing(tx.model(), id)?.clone();
                let size = int::<u64>(&args[0])? * TWIP as u64;
                if name.ends_with("width") {
                    next.width_emu = size;
                } else {
                    next.height_emu = size;
                }
                Ok(tx.replace(id, Object::Drawing(next))?)
            }),
            "op.object.rotate" => self.change(expected, |tx| {
                let selected = self.selected(tx.model())?;
                let center = [int::<i64>(&args[1])? * TWIP, int::<i64>(&args[2])? * TWIP];
                // The host counts hundredths of a degree, the kernel 60,000ths.
                let angle = int::<i32>(&args[0])?
                    .checked_mul(600)
                    .ok_or_else(|| broken("angle"))?;
                Ok(tx.rotate_objects(&selected, angle, Some(center))?)
            }),
            "op.object.lock" => self.change(expected, |tx| {
                let selected = self.selected(tx.model())?;
                let flag = |n: usize| args[n].as_bool().ok_or_else(|| broken("lock"));
                Ok(tx.lock_objects(&selected, flag(0)?, flag(1)?)?)
            }),
            "op.object.spread_across" | "op.object.spread_down" => self.change(expected, |tx| {
                let selected = self.selected(tx.model())?;
                let axis = if name.ends_with("down") {
                    SlideAxis::Vertical
                } else {
                    SlideAxis::Horizontal
                };
                Ok(tx.distribute_objects(&selected, axis)?)
            }),
            "op.object.group" | "op.object.ungroup" => {
                let mut result = Vec::new();
                self.change(expected, |tx| {
                    let selected = self.selected(tx.model())?;
                    result = if name.ends_with("ungroup") {
                        tx.split_groups(&selected)?.objects
                    } else {
                        vec![tx.group_objects(&selected)?]
                    };
                    Ok(())
                })?;
                self.selection = result;
                Ok(())
            }
            "op.guide.move" => {
                let index: usize = int(&args[1])?;
                let to = int::<i64>(&args[2])? * MM100;
                self.change(expected, |tx| Ok(tx.move_slide_guide(active, index, to)?))
            }
            "op.guide.delete" => {
                let index: usize = int(&args[0])?;
                self.change(expected, |tx| Ok(tx.remove_slide_guide(active, index)?))
            }
            "op.object.deselect" => {
                let view = self.view.as_mut().ok_or_else(|| missing("view"))?;
                self.session.select_targets(view, expected, &[])?;
                self.selection.clear();
                Ok(())
            }
            _ if name.starts_with("op.object.align_") => self.arrange(name, expected),
            _ => Err(broken(("command", name))),
        }
    }
}

/// A comment number from another document.
fn stranger() -> Step<CommentId> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    Ok(model.record_comment(
        Comment {
            target: CommentTarget::Slide {
                slide,
                x_emu: 0,
                y_emu: 0,
            },
            author: "A".into(),
            created_unix_ms: 0,
            text: "1".into(),
        },
        CommentThread::default(),
    )?)
}

fn style(model: &mut Model, id: ObjectId, apply: impl FnOnce(&mut DrawingStyle)) -> Step {
    let mut style = model.drawing_style(id)?.cloned().unwrap_or_default();
    apply(&mut style);
    Ok(model.set_drawing_style(id, style)?)
}

impl Stage for Show {
    fn given(_: &str, key: &str) -> bool {
        matches!(
            key,
            "app"
                | "revision"
                | "undo_depth"
                | "master_view"
                | "editing_text"
                | "placeholder"
                | "size_mm100"
                | "layout"
                | "clip"
                | "style_italic"
                | "read_slide"
                | "shown_slide"
        )
    }

    fn open(before: &Value, read_only: bool) -> Step<Self> {
        let mut model = Model::default();
        let ids: Vec<i64> = match before["ids"].as_array() {
            Some(ids) => ids.iter().map(int).collect::<Step<_>>()?,
            None => vec![before["active"].as_i64().unwrap_or(11)],
        };
        let mut pages = BTreeMap::new();
        for &id in &ids {
            pages.insert(id, model.begin_slide()?);
        }
        model.set_slide_size(SIZE)?;
        let number = |key: &str| before[key].as_i64().and_then(|id| pages.get(&id)).copied();
        let active = number("shown_slide")
            .or(number("active"))
            .unwrap_or(model.slides()[0]);
        let order = model.slides().to_vec();

        let names = |key: &str| before[key].as_array().map_or(&[][..], Vec::as_slice);
        let masters = names("masters");
        let themes = names("themes");
        if !masters.is_empty() || !themes.is_empty() || !before["master_rgb"].is_null() {
            let fallback = [json!("Default")];
            let masters = if masters.is_empty() {
                &fallback[..]
            } else {
                masters
            };
            let mut made = design(masters, themes, before["theme"].as_str())?;
            if let Some(color) = before["master_rgb"].as_i64() {
                for master in made.masters.values_mut() {
                    master.layer.background = Some(SlidePaint::Fill(Fill::Solid(rgb(color))));
                }
            }
            model.set_slide_design(made)?;
            let layout = before["master"]
                .as_str()
                .or(before["slide_master"].as_str())
                .unwrap_or("Default");
            for &page in &order {
                let mut own = PageDesign {
                    layout: Some(layout.into()),
                    ..PageDesign::default()
                };
                if let Some(color) = before["override"].as_i64() {
                    own.layer.background = Some(SlidePaint::Fill(Fill::Solid(rgb(color))));
                }
                model.set_page_design(page, own)?;
            }
        }
        for (page, title) in order.iter().zip(names("titles")) {
            let title = Shape::TextBox(text(title)?.into());
            let id = model.insert_on_slide(*page, frame([1000, 1000, 9000, 2000], title)?)?;
            model.set_box_design(id, slot(PlaceholderKind::Title))?;
        }
        for (page, note) in order.iter().zip(names("notes")) {
            model.set_slide_notes(*page, text(note)?.into())?;
        }
        for (page, items) in order.iter().zip(names("index_objects")) {
            for item in list(items)? {
                let place = frame([1000, 1000, 1000, 1000], shape(text(item)?)?)?;
                model.insert_on_slide(*page, place)?;
            }
        }
        for id in names("hidden") {
            let page = pages.get(&int(id)?).ok_or_else(|| broken(id))?;
            model.set_slide_hidden(*page, true)?;
        }

        let mut drawn = Vec::new();
        let center: Option<[i64; 2]> = serde_json::from_value(before["center_mm100"].clone()).ok();
        let rect: Option<[i64; 4]> = serde_json::from_value(before["rect_mm100"].clone())
            .ok()
            .or(center.map(|[x, y]| [x - 500, y - 250, 1000, 500]));
        let kinds: Vec<Value> = if !names("objects").is_empty() {
            names("objects").to_vec()
        } else if let Some(kind) = before["selected"].as_str().filter(|k| shape(k).is_ok()) {
            vec![json!(kind)]
        } else if before["selection"].is_array() {
            let count = ["x_mm100", "y_mm100"]
                .iter()
                .map(|key| names(key).len())
                .max()
                .unwrap_or_default();
            vec![json!("rectangle"); count]
        } else {
            Vec::new()
        };
        let object_page = number("read_slide").unwrap_or(active);
        for (n, kind) in kinds.iter().enumerate() {
            let place = |key: &str| before[key].get(n).and_then(Value::as_i64);
            let extent = place("extent_mm100").unwrap_or(1000);
            let area = rect.unwrap_or([
                place("x_mm100").unwrap_or(1000 + 2000 * n as i64),
                place("y_mm100").unwrap_or(1000),
                extent,
                extent,
            ]);
            if kind == "group" {
                let mut members = Vec::new();
                for (m, member) in names("group_members").iter().enumerate() {
                    let area = [1000 + 2000 * m as i64, 1000, 1000, 1000];
                    let id = model.insert_on_slide(active, frame(area, shape(text(member)?)?)?)?;
                    members.push(id);
                }
                let bounds = [1000, 1000, 3000, 1000];
                drawn.push(model.insert_on_slide(active, frame(bounds, Shape::Group(members))?)?);
                continue;
            }
            let id = model.insert_on_slide(object_page, frame(area, shape(text(kind)?)?)?)?;
            drawn.push(id);
        }
        if let Some(body) = before["paragraph"].as_str().or(before["selected"].as_str())
            && drawn.is_empty()
        {
            let place = frame([1000, 1000, 9000, 5000], Shape::TextBox(body.into()))?;
            let id = model.insert_on_slide(active, place)?;
            let mut design = slot(PlaceholderKind::Body);
            if let Some(level) = before["level"].as_i64() {
                // The host counts outline levels from one.
                design.paragraphs.insert(
                    0,
                    BoxParagraph {
                        level: Some(int::<u8>(&json!(level - 1))?),
                        ..BoxParagraph::default()
                    },
                );
            }
            model.set_box_design(id, design)?;
            if before["direct"]["italic"] == true {
                let format = Format {
                    italic: Some(true),
                    ..Format::default()
                };
                model.set_text_format(id, 0..body.len(), format)?;
            }
            drawn.push(id);
        }
        if before["shadow"] == true {
            style(&mut model, drawn[0], |style| {
                style.shadow = Some(Shadow {
                    offset_emu: [1; 2],
                    blur_emu: 1,
                    rgba: [0, 0, 0, 255],
                    ..Shadow::default()
                });
            })?;
        }
        let guides = names("guides")
            .iter()
            .map(|guide| match guide["horizontal_mm100"].as_i64() {
                Some(at) => Ok(SlideGuide::Horizontal(at * MM100)),
                None => Ok(SlideGuide::Vertical(
                    int::<i64>(&guide["vertical_mm100"])? * MM100,
                )),
            })
            .collect::<Step<Vec<_>>>()?;
        if !guides.is_empty() {
            model.set_slide_guides(active, guides)?;
        }
        let mut remarks = BTreeMap::new();
        for remark in names("remarks") {
            let page = order[int::<usize>(&remark["part"])?];
            let id = model.record_comment(
                Comment {
                    target: CommentTarget::Slide {
                        slide: page,
                        x_emu: 0,
                        y_emu: 0,
                    },
                    author: text(&remark["author"])?.into(),
                    created_unix_ms: 1,
                    text: text(&remark["text"])?.into(),
                },
                CommentThread::default(),
            )?;
            remarks.insert(text(&remark["id"])?.to_owned(), id);
        }
        for _ in 0..before["shape_count"].as_i64().unwrap_or(0) {
            let place = frame([1000, 1000, 1000, 1000], Shape::Rectangle)?;
            model.insert_on_slide(active, place)?;
        }

        let selection = match before["selection"].as_array() {
            Some(indices) => indices
                .iter()
                .map(|n| {
                    drawn
                        .get(int::<usize>(n)?)
                        .copied()
                        .ok_or_else(|| broken("selection"))
                })
                .collect::<Step<Vec<_>>>()?,
            None => drawn.first().copied().into_iter().collect(),
        };
        let mut session = Session::default();
        let (doc, view) = if read_only {
            (Arc::new(Document::new_read_only(model)?), None)
        } else {
            let id = session.add_document(model, None)?;
            let layout = Layout {
                content_width_emu: SIZE
                    .width_emu
                    .try_into()
                    .map_err(|_| super::Stop::Broken(invalid()))?,
                content_height_emu: SIZE
                    .height_emu
                    .try_into()
                    .map_err(|_| super::Stop::Broken(invalid()))?,
            };
            let mut view = session.attach_view(id, layout)?;
            let targets: Vec<_> = selection.iter().map(|&id| EditTarget::Object(id)).collect();
            let doc = session.shared_document(id)?;
            session.select_targets(&mut view, doc.snapshot()?.version(), &targets)?;
            (doc, Some(view))
        };
        Ok(Self {
            session,
            doc,
            view,
            pages,
            active,
            remarks,
            selection,
        })
    }

    fn document(&self) -> &Document {
        &self.doc
    }

    fn act(&mut self, name: &str, args: &[Value], expected: Version) -> Step {
        if name == "op.object.select" {
            let snapshot = self.snapshot()?;
            let all = snapshot
                .model()
                .page_objects()?
                .into_values()
                .flatten()
                .collect::<Vec<_>>();
            let next = all
                .get(int::<usize>(&args[0])?)
                .copied()
                .ok_or_else(|| missing("object"))?;
            let mut wanted = if args[1] == true {
                self.selection.clone()
            } else {
                Vec::new()
            };
            wanted.push(next);
            let checked = snapshot.model().select_objects(self.active, &wanted)?;
            self.selection = checked.objects().to_vec();
            return Ok(());
        }
        self.slides(name, args, expected)
    }

    fn read(&mut self, name: &str, key: &str, like: &Value) -> Step<Option<Value>> {
        let snapshot = self.snapshot()?;
        let model = snapshot.model();
        let order = model.slides();
        let known = |page: &SlideId| {
            self.pages
                .iter()
                .find(|(_, id)| *id == page)
                .map(|(number, _)| *number)
        };
        let drawings = objects(model, self.active);
        let first = || -> Step<&Drawing> {
            drawing(model, *self.selection.first().ok_or_else(|| missing(key))?)
        };
        let coordinate = |axis: usize| -> Step<Value> {
            let mut all = Vec::new();
            for &id in &objects(model, self.active)? {
                let item = drawing(model, id)?;
                all.push([item.left_emu, item.top_emu][axis] / MM100);
            }
            Ok(json!(all))
        };
        Ok(Some(match key {
            "ids" => json!(order.iter().map(known).collect::<Vec<_>>()),
            "active" => json!(known(&self.active)),
            "count" => json!(order.len()),
            "existing_positions" => {
                let mut seen = Map::new();
                for (number, page) in &self.pages {
                    if let Some(at) = order.iter().position(|id| id == page) {
                        seen.insert(number.to_string(), json!(at));
                    }
                }
                Value::Object(seen)
            }
            "new_unique_index" => {
                let fresh: Vec<_> = (0..order.len())
                    .filter(|&n| known(&order[n]).is_none())
                    .collect();
                match fresh.as_slice() {
                    [one] => json!(one),
                    _ => Value::Null,
                }
            }
            "hidden" => {
                let mut seen = Vec::new();
                for page in order {
                    if model.slide_hidden(*page)? {
                        seen.push(known(page));
                    }
                }
                json!(seen)
            }
            "titles" => {
                let mut seen = Vec::new();
                for page in order {
                    seen.push(match title_of(model, *page)? {
                        Some(id) => Some(EditTarget::Object(id).text(model)?.to_owned()),
                        None => None,
                    });
                }
                json!(seen)
            }
            "notes" => {
                let mut seen = Vec::new();
                for page in order {
                    seen.push(model.slide_notes(*page)?);
                }
                json!(seen)
            }
            "index_objects" => {
                let mut seen = Vec::new();
                for page in order {
                    let mut names = Vec::new();
                    for id in objects(model, *page)? {
                        names.push(EditTarget::Object(id).text(model)?.to_owned());
                    }
                    seen.push(names);
                }
                json!(seen)
            }
            "master" | "slide_master" => {
                let layout = model.slide_layout(self.active)?;
                json!(layout.map(|layout| layout.master.clone()))
            }
            "masters" => json!(model.slide_design().masters.keys().collect::<Vec<_>>()),
            "themes" => json!(model.slide_design().themes.keys().collect::<Vec<_>>()),
            "theme" => json!(
                model
                    .slide_master(self.active)?
                    .and_then(|m| m.theme.clone())
            ),
            "override" => match &model.page_design(self.active)?.layer.background {
                Some(SlidePaint::Fill(Fill::Solid(color))) => json!(code(*color)),
                None => Value::Null,
                other => return Err(broken(other)),
            },
            "effective_rgb" => match model.slide_background(self.active)? {
                Some(Fill::Solid(color)) => json!(code(color)),
                other => return Err(broken(other)),
            },
            "master_rgb" => match model
                .slide_master(self.active)?
                .and_then(|m| m.layer.background.clone())
            {
                Some(SlidePaint::Fill(Fill::Solid(color))) => json!(code(color)),
                other => return Err(broken(other)),
            },
            "transitions" => {
                let mut seen = Vec::new();
                for page in order {
                    let value = model.slide_transition(*page)?;
                    seen.push(if *value == SlideTransition::default() {
                        Value::Null
                    } else {
                        let seconds = |ms: Option<u32>| ms.map(|ms| f64::from(ms) / 1000.);
                        json!({
                            "preset": match value.effect {
                                TransitionEffect::FadeSmoothly => "fade-smoothly",
                                other => return Err(broken(other)),
                            },
                            "duration": seconds(value.effective_duration_ms()),
                            "advance": if value.on_click() { "click" } else { "auto" },
                            "time": seconds(value.advance_after_ms),
                        })
                    });
                }
                json!(seen)
            }
            "effects" => {
                let all = objects(model, self.active)?;
                let mut seen = Vec::new();
                for (item, want) in model
                    .slide_animations(self.active)?
                    .iter()
                    .zip(list(like)?.iter().chain(std::iter::repeat(&Value::Null)))
                {
                    let mut out = Map::new();
                    out.insert(
                        "target".into(),
                        json!(all.iter().position(|id| *id == item.target)),
                    );
                    let preset = EFFECTS.iter().find(|(_, effect)| *effect == item.effect);
                    out.insert("preset".into(), json!(preset.map(|p| p.0)));
                    out.insert(
                        "start".into(),
                        json!(match item.start {
                            AnimationStart::Click => "click",
                            AnimationStart::AfterPrevious => "after",
                            _ => return Err(broken(&item.start)),
                        }),
                    );
                    if !want["effect_class"].is_null() {
                        let class = if item.effect.entrance() {
                            "entrance"
                        } else {
                            "other"
                        };
                        out.insert("effect_class".into(), json!(class));
                    }
                    seen.push(Value::Object(out));
                }
                json!(seen)
            }
            "objects" | "group_members" => {
                let mut ids = drawings?;
                if key == "group_members" {
                    let id = *ids.first().ok_or_else(|| missing(key))?;
                    let Shape::Group(members) = &drawing(model, id)?.shape else {
                        return Err(broken("group"));
                    };
                    ids = members.clone();
                }
                let mut seen = Vec::new();
                for id in ids {
                    seen.push(match drawing(model, id)?.shape {
                        Shape::TextBox(_) => "text",
                        Shape::Rectangle => "rectangle",
                        Shape::Ellipse => "ellipse",
                        Shape::Group(_) => "group",
                        _ => return Err(broken("kind")),
                    });
                }
                json!(seen)
            }
            "groups" => {
                let mut seen = Vec::new();
                for id in drawings? {
                    if matches!(drawing(model, id)?.shape, Shape::Group(_)) {
                        seen.push("group");
                    }
                }
                json!(seen)
            }
            "top_level_count" => json!(drawings?.len()),
            "shape_count" => json!(drawings?.len()),
            "selected" if like.is_number() => {
                let view = self.view.as_ref().ok_or_else(|| missing("view"))?;
                json!(
                    drawings?
                        .iter()
                        .position(|id| Some(*id) == view.selection())
                )
            }
            "selected" if name.starts_with("op.show.") => {
                let id = *drawings?.first().ok_or_else(|| missing(key))?;
                json!(EditTarget::Object(id).text(model)?)
            }
            "selected" => {
                let seen = match first()?.shape {
                    Shape::Rectangle => "rectangle",
                    Shape::TextBox(_) => "text",
                    _ => return Err(broken("kind")),
                };
                json!(seen)
            }
            "selection" if name == "op.object.deselect" => {
                let view = self.view.as_ref().ok_or_else(|| missing("view"))?;
                let all = drawings?;
                json!(
                    view.selected_targets()
                        .iter()
                        .map(|target| all.iter().position(|id| *id == target.object()))
                        .collect::<Vec<_>>()
                )
            }
            "selection" => {
                let all = drawings?;
                // Objects of another page keep their own numbers.
                let all = if all.is_empty() {
                    model.page_objects()?.into_values().flatten().collect()
                } else {
                    all
                };
                json!(
                    self.selection
                        .iter()
                        .map(|id| all.iter().position(|other| other == id))
                        .collect::<Vec<_>>()
                )
            }
            "can_group" => {
                let selected = self.selected(model)?;
                let tried = snapshot.preview_edit(|tx| tx.group_objects(&selected).map(drop));
                json!(tried.is_ok())
            }
            "remarks" => {
                let mut seen = Vec::new();
                for (id, comment) in model.comments() {
                    let CommentTarget::Slide { slide, .. } = comment.target else {
                        return Err(broken("comment"));
                    };
                    let number = self.remarks.iter().find(|(_, known)| **known == id);
                    seen.push(json!({
                        "id": number.map(|(number, _)| number),
                        "part": order.iter().position(|page| *page == slide),
                        "author": comment.author,
                        "text": comment.text,
                    }));
                }
                json!(seen)
            }
            "media" => json!(vec![Value::Null; media(model, self.active)?.len()]),
            "media_count" => json!(media(model, self.active)?.len()),
            "kind" | "link" | "missing" | "size_mm100" => {
                let all = media(model, self.active)?;
                let id = *all.first().ok_or_else(|| missing(key))?;
                let item = model.slide_media(id)?.ok_or_else(|| missing(key))?;
                let place = drawing(model, id)?;
                match key {
                    "kind" => json!("media"),
                    "link" => json!(!matches!(item.source, MediaSource::Embedded { .. })),
                    "missing" => json!(matches!(item.source, MediaSource::Missing(_))),
                    _ => json!([
                        place.width_emu / MM100 as u64,
                        place.height_emu / MM100 as u64
                    ]),
                }
            }
            "direct" => {
                let id = *drawings?.first().ok_or_else(|| missing(key))?;
                let mut seen = Map::new();
                for run in model.text_formats(id)? {
                    if let Some(italic) = run.format.italic {
                        seen.insert("italic".into(), json!(italic));
                    }
                }
                Value::Object(seen)
            }
            "italic" => {
                let id = *drawings?.first().ok_or_else(|| missing(key))?;
                let content = model.effective_box(id)?;
                let line = &content.paragraphs[0];
                let own = line
                    .formats
                    .iter()
                    .any(|run| run.format.italic == Some(true));
                json!(own || line.format.italic == Some(true))
            }
            "level" => {
                let id = *drawings?.first().ok_or_else(|| missing(key))?;
                json!(model.effective_box(id)?.paragraphs[0].level + 1)
            }
            "paragraph" => {
                let id = *drawings?.first().ok_or_else(|| missing(key))?;
                json!(EditTarget::Object(id).text(model)?)
            }
            "autofit" => {
                let id = *drawings?.last().ok_or_else(|| missing(key))?;
                match model.effective_box(id)?.fit {
                    BoxFit::ResizeShape => json!("grow"),
                    BoxFit::Shrink { .. } => json!("shrink"),
                    other => return Err(broken(other)),
                }
            }
            "shadow" => {
                let id = *drawings?.first().ok_or_else(|| missing(key))?;
                json!(
                    model
                        .drawing_style(id)?
                        .is_some_and(|style| style.shadow.is_some())
                )
            }
            "rect_mm100" => {
                let rect = SlideRect::from(first()?);
                let unit = |emu: f64| emu / MM100 as f64;
                json!([
                    unit(rect.left_emu as f64),
                    unit(rect.top_emu as f64),
                    unit(rect.width_emu as f64),
                    unit(rect.height_emu as f64)
                ])
            }
            "rotation_deg100" => {
                let id = *drawings?.first().ok_or_else(|| missing(key))?;
                json!(model.drawing_style(id)?.map_or(0, |style| style.angle) / 600)
            }
            "center_mm100" => {
                let place = first()?;
                json!([
                    (place.left_emu + place.width_emu as i64 / 2) / MM100,
                    (place.top_emu + place.height_emu as i64 / 2) / MM100
                ])
            }
            "lock_position" | "lock_size" => {
                let id = *drawings?.first().ok_or_else(|| missing(key))?;
                let settings = model.slide_object_settings(id)?;
                json!(if key == "lock_size" {
                    settings.lock_size
                } else {
                    settings.lock_position
                })
            }
            "x_mm100" => coordinate(0)?,
            "y_mm100" => coordinate(1)?,
            "extent_mm100" => {
                let mut seen = Vec::new();
                for id in drawings? {
                    let item = drawing(model, id)?;
                    if item.width_emu != item.height_emu {
                        return Err(broken("extent"));
                    }
                    seen.push(item.width_emu / MM100 as u64);
                }
                json!(seen)
            }
            "gaps_mm100" => {
                let axis = usize::from(name.ends_with("down"));
                let mut edges = Vec::new();
                for id in drawings? {
                    let item = drawing(model, id)?;
                    let at = [item.left_emu, item.top_emu][axis] / MM100;
                    edges.push((at, at + item.width_emu as i64 / MM100));
                }
                json!(
                    edges
                        .windows(2)
                        .map(|p| p[1].0 - p[0].1)
                        .collect::<Vec<_>>()
                )
            }
            "guides" => {
                let mut seen = Vec::new();
                for guide in model.slide_guides(self.active)? {
                    seen.push(match guide {
                        SlideGuide::Horizontal(at) => json!({"horizontal_mm100": at / MM100}),
                        SlideGuide::Vertical(at) => json!({"vertical_mm100": at / MM100}),
                    });
                }
                json!(seen)
            }
            _ => return Ok(None),
        }))
    }
}

fn media(model: &Model, page: SlideId) -> Step<Vec<ObjectId>> {
    let mut seen = Vec::new();
    for id in objects(model, page)? {
        if model.slide_media(id)?.is_some() {
            seen.push(id);
        }
    }
    Ok(seen)
}
