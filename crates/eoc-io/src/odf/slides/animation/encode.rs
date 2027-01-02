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
    } else if effect.media_call().is_some() {
        "media-call"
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
    let common = format!(
        r#"{target} smil:dur="{}" smil:fill="hold""#,
        seconds(duration)
    );
    if value.effect.entrance() {
        result.push_str(&format!(
            r#"<anim:set {common} smil:attributeName="visibility" smil:to="visible"/>"#
        ));
    }
    if matches!(value.effect, FadeIn | FadeOut | FloatIn | FloatOut) {
        result.push_str(&format!(r#"<anim:transitionFilter {common} smil:type="fade" smil:subtype="crossfade" smil:mode="{mode}"/>"#));
    }
    match &value.effect {
        // Calls are written on their own, see `calls::write`.
        Appear | FadeIn | FadeOut | Disappear | Media(_) => {}
        // ODF measures x and y from the edge, has no paces and starts media only at a time.
        Custom(_) | PlayBookmark(_) => return Err(Error::Unrepresentable),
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
            // SMIL defines only the "default" origin, and ODF has no path edit mode.
            check(value.motion.origin == MotionOrigin::Layout && !value.motion.fixed)?;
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
            result.push_str(&format!(r#"<anim:set {target} smil:attributeName="visibility" smil:to="hidden" smil:dur="{}" smil:fill="remove"/>"#, seconds(half)));
        }
    }
    if value.effect.exit() {
        let delay = if matches!(value.effect, Disappear) {
            0
        } else {
            duration.saturating_sub(1)
        };
        result.push_str(&format!(r#"<anim:set {target} smil:attributeName="visibility" smil:to="hidden" smil:begin="{}" smil:dur="0.001s" smil:fill="hold"/>"#, seconds(delay)));
    }
    Ok(result)
}

pub(super) struct Writer<'a, 'i, 'w> {
    frames: BTreeMap<ObjectId, Node<'a, 'i>>,
    bound: BTreeMap<usize, String>,
    names: &'w mut Names,
    edits: &'w mut Edits,
}

/// PowerPoint does not know milliseconds.
fn seconds(ms: impl Into<u64>) -> String {
    let ms = ms.into();
    format!("{}.{:03}s", ms / 1000, ms % 1000)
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
            edits,
        }
    }

    pub(super) fn append(&mut self, node: Node<'_, '_>, value: String) -> Result<()> {
        self.edits.append(node, value)
    }

    fn bind(&mut self, id: ObjectId, build: Build) -> Result<String> {
        let frame = *self.frames.get(&id).ok_or(Error::Unrepresentable)?;
        let node = match build {
            Build::Paragraph(index) => *paragraphs(frame)
                .get(index as usize)
                .ok_or(Error::Unrepresentable)?,
            // Only the text of the whole shape has a name, not a run of its paragraphs.
            Build::ParagraphRange { first: 0, last }
                if paragraphs(frame).len() == last as usize + 1 =>
            {
                frame
            }
            Build::Whole
            | Build::Background
            | Build::Paragraphs
            | Build::Words
            | Build::Characters => frame,
            _ => return Err(Error::Unrepresentable),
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
        let id = super::super::objects::ids(node, &name);
        self.edits.replace(at..at, id);
        self.bound.insert(range.start, name.clone());
        Ok(name)
    }

    fn event(&mut self, value: &EffectNode, delay: u64) -> Result<String> {
        let id = self.names.fresh("eocTime")?;
        let shape = self.bind(value.target, value.build)?;
        let class = class(&value.effect);
        let command = value
            .effect
            .media_call()
            .map(|call| calls::write(call, &format!(r#"smil:targetElement="{shape}""#)))
            .transpose()?;
        let preset = if let Some((name, _)) = &command {
            format!(r#" presentation:preset-id="{name}""#)
        } else if let Some(at) = Effect::PRESETS.iter().position(|v| *v == value.effect) {
            format!(r#" presentation:preset-id="{}""#, PRESETS[at])
        } else {
            String::new()
        };
        let subtype = value
            .direction
            .map(|d| subtype(d, value.effect.entrance()))
            .unwrap_or_default();
        let kind = match value.start {
            Start::WithPrevious | Start::WithBlock => "with-previous",
            Start::AfterPrevious => "after-previous",
            _ => "on-click",
        };
        let duration = value.duration_ms;
        let fill = if value.exit == End::Reset {
            "remove"
        } else {
            "hold"
        };
        let limit = value.repeat_for_ms.map_or_else(String::new, |ms| {
            format!(r#" smil:repeatDur="{}""#, seconds(ms))
        });
        // PowerPoint drops effects that state a single run and refuses a file with an acceleration
        // of any size, so what ODF takes for granted is not written.
        let mut timing = match value.repeat {
            None => r#" smil:repeatCount="indefinite""#.to_owned(),
            Some(1.) if limit.is_empty() => String::new(),
            Some(1.) => r#" smil:repeatCount="1.0""#.to_owned(),
            Some(count) => format!(r#" smil:repeatCount="{count}""#),
        };
        let ending = if value.stop_on_click {
            r#" smil:end="next""#
        } else {
            ""
        };
        timing.push_str(&limit);
        timing.push_str(ending);
        if value.auto_reverse {
            timing.push_str(r#" smil:autoReverse="true""#);
        }
        for (name, value) in [
            ("accelerate", value.accelerate),
            ("decelerate", value.decelerate),
        ] {
            if value != 0. {
                timing.push_str(&format!(r#" smil:{name}="{value}""#));
            }
        }
        check(!value.backwards)?;
        let step = match (value.build, value.split) {
            (Build::Paragraphs, _) => Some("by-paragraph"),
            (Build::Words, _) | (Build::Paragraph(_), Split::Words) => Some("by-word"),
            (Build::Characters, _) | (Build::Paragraph(_), Split::Characters) => Some("by-letter"),
            (_, Split::None) => None,
            _ => return Err(Error::Unrepresentable),
        };
        let mut target = format!(r#"smil:targetElement="{shape}""#);
        if value.build == Build::Background {
            target.push_str(r#" anim:sub-item="background""#);
        } else if matches!(value.build, Build::ParagraphRange { .. }) {
            target.push_str(r#" anim:sub-item="text""#);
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
        let actions = match command {
            Some((_, action)) => action,
            None => effects(value, if step.is_some() { "" } else { &target })?,
        };
        let hidden = r#"smil:dur="0.001s" smil:fill="hold" smil:attributeName="visibility" smil:to="hidden""#;
        let post = match value.exit {
            End::Hold | End::Reset => String::new(),
            End::Hide => format!(r#"<anim:set {target} smil:begin="{id}.end" {hidden}/>"#),
            End::HideOnClick => format!(
                r#"<anim:set {target} smil:begin="next" presentation:master-element="{id}" {hidden}/>"#
            ),
        };
        Ok(format!(
            r#"<anim:{element} xml:id="{id}" presentation:node-type="{kind}" presentation:preset-class="{class}"{preset}{subtype}{attrs} smil:begin="{}" smil:dur="{}" smil:fill="{fill}"{timing}>{actions}</anim:{element}>{post}"#,
            seconds(delay),
            seconds(duration)
        ))
    }

    /// One main step, or a whole interactive sequence with all its steps.
    pub(super) fn group(&mut self, model: &Model, group: &[EffectNode]) -> Result<String> {
        let mut body = String::new();
        for step in common::steps(group) {
            let step = self.step(model, step)?;
            push(&mut body, &step)?;
        }
        if !interactive(&group[0].start) {
            return Ok(body);
        }
        let (restart, next) = group[0].branch_rules();
        check(next == group[0].start.usual_next())?;
        let restart = format!(r#" smil:restart="{}""#, common::restart_name(restart));
        Ok(sequence("interactive-sequence", &restart, &body))
    }

    fn step(&mut self, model: &Model, group: &[EffectNode]) -> Result<String> {
        let mut events = String::new();
        for (begin, effects) in tree::blocks(model, group)? {
            let begin = begin.map_or_else(|| "indefinite".to_owned(), seconds);
            push(
                &mut events,
                &format!(r#"<anim:par smil:begin="{begin}" smil:fill="hold">"#),
            )?;
            for (value, delay) in effects {
                let content = self.event(value, delay)?;
                push(&mut events, &content)?;
            }
            push(&mut events, "</anim:par>")?;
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
            Start::Click => "next".into(),
            _ => "0s".into(),
        };
        Ok(format!(
            r#"<anim:par xmlns:anim="{ANIM}" xmlns:smil="{SMIL}" xmlns:presentation="{PRESENTATION}" xmlns:svg="{SVG}" smil:begin="{begin}" smil:fill="hold">{events}</anim:par>"#
        ))
    }

    pub(super) fn steps(&mut self, model: &Model, groups: &[&[EffectNode]]) -> Result<String> {
        let mut result = String::new();
        for group in groups {
            push(&mut result, &self.group(model, group)?)?;
        }
        Ok(result)
    }
}

pub(super) fn sequence(kind: &str, extra: &str, body: &str) -> String {
    format!(
        r#"<anim:seq xmlns:anim="{ANIM}" xmlns:smil="{SMIL}" xmlns:presentation="{PRESENTATION}" xmlns:svg="{SVG}" presentation:node-type="{kind}"{extra}>{body}</anim:seq>"#
    )
}
