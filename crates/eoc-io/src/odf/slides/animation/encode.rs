use super::*;
use common::{check, interactive, push, reversed, vector};
use odf::pages::Names;

pub(super) const PRESETS: [&str; 14] = [
    "ooo-entrance-appear",
    "ooo-entrance-fade-in",
    "ooo-entrance-fly-in",
    "ooo-entrance-wipe",
    "ooo-entrance-zoom",
    "ooo-entrance-float",
    "ooo-emphasis-grow-and-shrink",
    "ooo-emphasis-blink",
    "ooo-exit-disappear",
    "ooo-exit-fade-out",
    "ooo-exit-fly-out",
    "ooo-exit-wipe",
    "ooo-exit-zoom",
    "ooo-exit-float",
];

pub(super) fn class(effect: &Effect) -> &'static str {
    if effect.entrance() {
        "entrance"
    } else if effect.exit() {
        "exit"
    } else if matches!(effect, Effect::Path(_)) {
        "motion-path"
    } else {
        "emphasis"
    }
}

fn subtype(direction: Direction, entrance: bool) -> String {
    use Direction::*;
    let name = match if entrance {
        reversed(direction)
    } else {
        direction
    } {
        Left => "left",
        Right => "right",
        Up => "top",
        Down => "bottom",
        UpLeft => "top-left",
        UpRight => "top-right",
        DownLeft => "bottom-left",
        DownRight => "bottom-right",
    };
    let prefix = if entrance { "from" } else { "to" };
    format!(r#" presentation:preset-sub-type="{prefix}-{name}""#)
}

fn effects(value: &EffectNode, target: &str) -> Result<String> {
    use Effect::*;
    let mut result = String::new();
    let mode = if value.effect.entrance() { "in" } else { "out" };
    let duration = value.duration_ms;
    let common = format!(r#"{target} smil:dur="{duration}ms" smil:fill="hold""#);
    if value.effect.entrance() {
        result.push_str(&format!(
            r#"<anim:set {common} smil:attributeName="visibility" smil:to="visible"/>"#
        ));
    }
    if matches!(value.effect, FadeIn | FadeOut | FloatIn | FloatOut) {
        result.push_str(&format!(r#"<anim:transitionFilter {common} smil:type="fade" smil:subtype="crossfade" smil:mode="{mode}"/>"#));
    }
    match &value.effect {
        Appear | FadeIn | FadeOut | Disappear => {}
        WipeIn | WipeOut => {
            let (kind, dir) = match value.direction.unwrap_or(Direction::Up) {
                Direction::Up => ("topToBottom", "reverse"),
                Direction::Down => ("topToBottom", "forward"),
                Direction::Left => ("leftToRight", "reverse"),
                Direction::Right => ("leftToRight", "forward"),
                _ => return Err(Error::Unrepresentable),
            };
            result.push_str(&format!(r#"<anim:transitionFilter {common} smil:type="barWipe" smil:subtype="{kind}" smil:direction="{dir}" smil:mode="{mode}"/>"#));
        }
        ZoomIn | ZoomOut | GrowShrink => {
            let (from, to) = match value.effect {
                ZoomIn => ("0,0", "1,1"),
                ZoomOut => ("1,1", "0,0"),
                _ => ("1,1", "1.5,1.5"),
            };
            result.push_str(&format!(r#"<anim:animateTransform {common} svg:type="scale" smil:from="{from}" smil:to="{to}"/>"#));
        }
        Path(path) => {
            let path = escape(super::path(path))?;
            result.push_str(&format!(
                r#"<anim:animateMotion {common} svg:path="{path}"/>"#
            ));
        }
        FlyIn | FlyOut | FloatIn | FloatOut => {
            let (x, y) = vector(value.direction);
            let distance = if matches!(value.effect, FloatIn | FloatOut) {
                0.1
            } else {
                1.
            };
            let dx = f64::from(x) * distance;
            let dy = f64::from(y) * distance;
            let path = if mode == "in" {
                format!("M {} {} L 0 0", -dx, -dy)
            } else {
                format!("M 0 0 L {dx} {dy}")
            };
            result.push_str(&format!(
                r#"<anim:animateMotion {common} svg:path="{path}"/>"#
            ));
        }
        Blink => {
            let half = (duration / 2).max(1);
            result.push_str(&format!(r#"<anim:set {target} smil:attributeName="visibility" smil:to="hidden" smil:dur="{half}ms" smil:fill="remove"/>"#));
        }
    }
    if value.effect.exit() {
        let delay = if matches!(value.effect, Disappear) {
            0
        } else {
            duration.saturating_sub(1)
        };
        result.push_str(&format!(r#"<anim:set {target} smil:attributeName="visibility" smil:to="hidden" smil:begin="{delay}ms" smil:dur="1ms" smil:fill="hold"/>"#));
    }
    Ok(result)
}

pub(super) struct Writer<'a, 'i, 'w> {
    frames: BTreeMap<ObjectId, Node<'a, 'i>>,
    bound: BTreeMap<usize, String>,
    materialized: BTreeMap<(ObjectId, u32), String>,
    names: &'w mut Names,
    edits: &'w mut Edits,
}

impl<'a, 'i, 'w> Writer<'a, 'i, 'w> {
    pub(super) fn new(
        frames: &[Frame<'a, 'i>],
        names: &'w mut Names,
        edits: &'w mut Edits,
    ) -> Self {
        Self {
            frames: frames.iter().map(|&(node, id)| (id, node)).collect(),
            names,
            bound: BTreeMap::new(),
            materialized: BTreeMap::new(),
            edits,
        }
    }

    pub(super) fn paragraphs(&mut self, desired: &[EffectNode]) -> Result<()> {
        use odf::TEXT;
        let mut targets = BTreeMap::<ObjectId, BTreeSet<u32>>::new();
        for event in desired {
            if let Build::Paragraph(index) = event.build {
                targets.entry(event.target).or_default().insert(index);
            }
        }
        for (id, indices) in targets {
            let frame = *self.frames.get(&id).ok_or(Error::Unrepresentable)?;
            let nodes = paragraphs(frame);
            if !nodes.iter().any(|p| {
                p.descendants()
                    .any(|n| n.has_tag_name((TEXT, "line-break")))
            }) {
                continue;
            }
            // The plain frame writer packs all lines into one text:p until an addressable paragraph is required.
            let [p] = nodes.as_slice() else {
                return Err(Error::Unrepresentable);
            };
            let container = text_box(frame).ok_or(Error::Unrepresentable)?;
            let raw = &p.document().input_text()[p.range()];
            let open = format!(r#"<text:p xmlns:text="{TEXT}">"#);
            check(
                p.parent_element() == Some(container)
                    && p.attributes().len() == 0
                    && p.children().all(odf::text::plain),
            )?;
            check(raw.starts_with(&open) && raw.ends_with("</text:p>"))?;
            for (i, br) in p
                .children()
                .filter(|n| n.has_tag_name((TEXT, "line-break")))
                .enumerate()
            {
                let index = u32::try_from(i + 1).map_err(|_| Error::Limit)?;
                let attrs = if indices.contains(&index) {
                    let name = self.names.fresh("eocShape")?;
                    let attrs = format!(r#" xml:id="{name}""#);
                    self.materialized.insert((id, index), name);
                    attrs
                } else {
                    String::new()
                };
                self.edits.replace(
                    br.range(),
                    format!(r#"</text:p><text:p xmlns:text="{TEXT}"{attrs}>"#),
                );
            }
            check(
                indices
                    .iter()
                    .all(|&index| index == 0 || self.materialized.contains_key(&(id, index))),
            )?;
        }
        Ok(())
    }

    fn bind(&mut self, id: ObjectId, build: Build) -> Result<String> {
        if let Build::Paragraph(index) = build
            && let Some(name) = self.materialized.get(&(id, index))
        {
            return Ok(name.clone());
        }
        let frame = *self.frames.get(&id).ok_or(Error::Unrepresentable)?;
        let node = match build {
            Build::Paragraph(index) => *paragraphs(frame)
                .get(index as usize)
                .ok_or(Error::Unrepresentable)?,
            Build::ListLevel(_) | Build::Category(_) | Build::Series(_) => {
                return Err(Error::Unrepresentable);
            }
            _ => frame,
        };
        let range = node.range();
        if let Some(value) = key(node)? {
            check(!value.is_empty())?;
            return escape(value);
        }
        if let Some(value) = self.bound.get(&range.start) {
            return Ok(value.clone());
        }
        let name = self.names.fresh("eocShape")?;
        let at = range.start
            + node.document().input_text()[range.clone()]
                .find([' ', '\n', '\t', '\r', '/', '>'])
                .ok_or(Error::InvalidXml)?;
        self.edits.replace(at..at, format!(r#" xml:id="{name}""#));
        self.bound.insert(range.start, name.clone());
        Ok(name)
    }

    fn event(&mut self, value: &EffectNode, previous: Option<&str>) -> Result<(String, String)> {
        let id = self.names.fresh("eocTime")?;
        let shape = self.bind(value.target, value.build)?;
        let class = class(&value.effect);
        let preset = if let Some(at) = Effect::PRESETS.iter().position(|v| *v == value.effect) {
            format!(r#" presentation:preset-id="{}""#, PRESETS[at])
        } else {
            String::new()
        };
        let subtype = value
            .direction
            .map(|d| subtype(d, value.effect.entrance()))
            .unwrap_or_default();
        let kind = match value.start {
            Start::WithPrevious => "with-previous",
            Start::AfterPrevious => "after-previous",
            _ => "on-click",
        };
        let delay = value.delay_ms;
        let begin = match (previous, &value.start) {
            (Some(key), Start::WithPrevious) => format!("{key}.begin+{delay}ms"),
            (Some(key), Start::AfterPrevious) => format!("{key}.end+{delay}ms"),
            _ => format!("{delay}ms"),
        };
        let duration = value.duration_ms;
        let fill = if value.exit == End::Reset {
            "remove"
        } else {
            "hold"
        };
        let reverse = value.auto_reverse;
        let repeat = value
            .repeat
            .map_or_else(|| "indefinite".to_owned(), |n| n.to_string());
        let accel = value.accelerate;
        let decel = value.decelerate;
        let step = match value.build {
            Build::Paragraphs => Some("by-paragraph"),
            Build::Words => Some("by-word"),
            Build::Characters => Some("by-letter"),
            _ => None,
        };
        let mut target = format!(r#"smil:targetElement="{shape}""#);
        if value.build == Build::Background {
            target.push_str(r#" anim:sub-item="background""#);
        }
        let (element, attrs) = if let Some(step) = step {
            let ms = value.interval_ms;
            let duration = format!("PT{}.{:03}S", ms / 1000, ms % 1000);
            (
                "iterate",
                format!(
                    r#" {target} anim:iterate-type="{step}" anim:iterate-interval="{duration}""#
                ),
            )
        } else {
            ("par", String::new())
        };
        let actions = effects(value, if step.is_some() { "" } else { &target })?;
        let post = if value.exit == End::Hide {
            format!(
                r#"<anim:set {target} smil:begin="{id}.end" smil:dur="1ms" smil:fill="hold" smil:attributeName="visibility" smil:to="hidden"/>"#
            )
        } else {
            String::new()
        };
        let value = format!(
            r#"<anim:{element} xml:id="{id}" presentation:node-type="{kind}" presentation:preset-class="{class}"{preset}{subtype}{attrs} smil:begin="{begin}" smil:dur="{duration}ms" smil:fill="{fill}" smil:repeatCount="{repeat}" smil:autoReverse="{reverse}" smil:accelerate="{accel}" smil:decelerate="{decel}">{actions}</anim:{element}>{post}"#
        );
        Ok((id, value))
    }

    pub(super) fn group(&mut self, group: &[EffectNode]) -> Result<String> {
        let mut events = String::new();
        let mut previous = None;
        for value in group {
            let (key, content) = self.event(value, previous.as_deref())?;
            push(&mut events, &content)?;
            previous = Some(key);
        }
        let start = &group[0].start;
        let begin = match start {
            Start::Object(source) => format!("{}.click", self.bind(*source, Build::Whole)?),
            Start::Bookmark { media, name } => {
                check(
                    !name.is_empty()
                        && name == name.trim()
                        && !name.contains([';', '(', ')', '\r', '\n', '\t']),
                )?;
                format!(
                    "{}.marker({})",
                    self.bind(*media, Build::Whole)?,
                    escape(name)?
                )
            }
            Start::Click => "indefinite".into(),
            _ => "0s".into(),
        };
        let result = format!(
            r#"<anim:par xmlns:anim="{ANIM}" xmlns:smil="{SMIL}" xmlns:presentation="{PRESENTATION}" xmlns:svg="{SVG}" smil:begin="{begin}" smil:fill="hold">{events}</anim:par>"#
        );
        if !interactive(start) {
            return Ok(result);
        }
        Ok(sequence("interactive-sequence", &result))
    }

    pub(super) fn sequences(&mut self, values: &[EffectNode]) -> Result<Vec<String>> {
        let mut main = String::new();
        let mut result = Vec::new();
        for group in common::groups(values) {
            if interactive(&group[0].start) {
                if !main.is_empty() {
                    result.push(sequence("main-sequence", &main));
                    main.clear();
                }
                result.push(self.group(group)?);
            } else {
                push(&mut main, &self.group(group)?)?;
            }
        }
        if !main.is_empty() {
            result.push(sequence("main-sequence", &main));
        }
        Ok(result)
    }
}

fn sequence(kind: &str, body: &str) -> String {
    format!(
        r#"<anim:seq xmlns:anim="{ANIM}" xmlns:smil="{SMIL}" xmlns:presentation="{PRESENTATION}" xmlns:svg="{SVG}" presentation:node-type="{kind}">{body}</anim:seq>"#
    )
}
