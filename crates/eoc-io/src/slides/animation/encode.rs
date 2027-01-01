use super::*;
use common::{check, interactive, push, reversed, vector};
use tree::blocks;

pub(super) struct Writer<'m> {
    model: &'m Model,
    class: Conformance,
    shapes: BTreeMap<ObjectId, u32>,
    next_id: u32,
    next_group: u32,
    pub(super) builds: builds::Builds,
}

fn direction(value: Direction) -> u8 {
    use Direction::*;
    match value {
        Up => 1,
        Right => 2,
        Down => 4,
        Left => 8,
        UpRight => 3,
        DownRight => 6,
        DownLeft => 12,
        UpLeft => 9,
    }
}

fn preset(event: &EffectNode) -> Result<(&'static str, u32, u32)> {
    use Effect::*;
    if let Custom(effect) = &event.effect {
        return custom::preset(effect);
    }
    let class = if event.effect.entrance() {
        "entr"
    } else if event.effect.exit() {
        "exit"
    } else if matches!(event.effect, Path(_)) {
        "path"
    } else {
        "emph"
    };
    let code = match event.effect {
        Appear | Disappear => 1,
        FadeIn | FadeOut => 10,
        FlyIn | FlyOut => 2,
        WipeIn | WipeOut => 22,
        ZoomIn | ZoomOut => 23,
        // Rising and sinking are two presets, and an exit plays the entrance backwards.
        FloatIn if event.direction == Some(Direction::Down) => 47,
        FloatIn => 42,
        FloatOut if event.direction == Some(Direction::Down) => 42,
        FloatOut => 47,
        GrowShrink => 6,
        Blink => 35,
        Path(_) => event.motion.preset,
        Media(_) | PlayBookmark(_) | Custom(_) => 0,
    };
    let sub = match event.effect {
        ZoomIn => 16,
        ZoomOut => 32,
        FloatIn | FloatOut if event.direction == Some(Direction::Down) => 0,
        // A wipe is named after the side where it starts, also when it hides.
        FlyIn | FloatIn | WipeIn | WipeOut => event.direction.map(reversed).map_or(0, direction),
        FlyOut | FloatOut => event.direction.map_or(0, direction),
        _ => 0,
    };
    Ok((class, code, sub.into()))
}

fn ratio(value: f64, scale: u32) -> Result<u32> {
    let encoded = (value * f64::from(scale)).round();
    check(encoded >= 0. && encoded <= f64::from(u32::MAX) && encoded / f64::from(scale) == value)?;
    Ok(encoded as u32)
}

fn signed(class: Conformance, value: i32) -> String {
    let sign = if value < 0 { "-" } else { "" };
    format!("{sign}{}", measure(class, value.unsigned_abs()))
}

pub(super) fn guide(class: Conformance, value: &MotionGuide) -> Result<(String, String)> {
    let origin = match value.origin {
        MotionOrigin::Layout => "layout",
        MotionOrigin::Parent => "parent",
    };
    let mode = if value.fixed { "fixed" } else { "relative" };
    let mut attrs = format!(r#"origin="{origin}" pathEditMode="{mode}""#);
    if value.angle != 0 {
        attrs.push_str(&format!(r#" rAng="{}""#, value.angle));
    }
    if !value.points.is_empty() {
        attrs.push_str(&format!(r#" ptsTypes="{}""#, escape(&value.points)?));
    }
    let center = value.center.map_or_else(String::new, |[x, y]| {
        format!(
            r#"<p:rCtr x="{}" y="{}"/>"#,
            signed(class, x),
            signed(class, y)
        )
    });
    Ok((attrs, center))
}

pub(super) fn repeats(value: Option<f64>) -> Result<String> {
    Ok(value
        .map(|v| ratio(v, 1000).map(|n| n.to_string()))
        .transpose()?
        .unwrap_or_else(|| "indefinite".into()))
}

pub(super) fn ending_fill(value: &EffectNode) -> &'static str {
    if value.exit == End::Reset {
        "remove"
    } else {
        "hold"
    }
}

impl<'m> Writer<'m> {
    pub(super) fn new(
        model: &'m Model,
        node: Node<'_, '_>,
        class: Conformance,
        shapes: BTreeMap<u32, ObjectId>,
    ) -> Result<Self> {
        let ns = class.presentation();
        let mut next_id = 0;
        let mut next_group = 0;
        for n in node
            .descendants()
            .filter(|n| n.tag_name().namespace() == Some(ns))
        {
            if n.has_tag_name((ns, "cTn"))
                && let Some(id) = n.attribute("id")
            {
                next_id = next_id.max(common::number(id)?);
            }
            if let Some(id) = n.attribute("grpId") {
                next_group = next_group.max(
                    common::number::<u32>(id)?
                        .checked_add(1)
                        .ok_or(Error::Limit)?,
                );
            }
        }
        Ok(Self {
            model,
            class,
            shapes: shapes.into_iter().map(|(key, id)| (id, key)).collect(),
            next_id,
            next_group,
            builds: builds::Builds::default(),
        })
    }

    pub(super) fn id(&mut self) -> Result<u32> {
        self.next_id = self.next_id.checked_add(1).ok_or(Error::Limit)?;
        Ok(self.next_id)
    }

    fn behavior(
        &mut self,
        target: &str,
        ms: u32,
        attrs: &str,
        attributes: &[&str],
        delay: u32,
    ) -> Result<String> {
        let id = self.id()?;
        let begin = if delay == 0 {
            String::new()
        } else {
            format!(r#"<p:stCondLst><p:cond delay="{delay}"/></p:stCondLst>"#)
        };
        let names = if attributes.is_empty() {
            String::new()
        } else {
            let list = attributes.join("</p:attrName><p:attrName>");
            format!("<p:attrNameLst><p:attrName>{list}</p:attrName></p:attrNameLst>")
        };
        Ok(format!(
            r#"<p:cBhvr><p:cTn id="{id}" dur="{ms}" {attrs}>{begin}</p:cTn>{target}{names}</p:cBhvr>"#
        ))
    }

    fn set(
        &mut self,
        target: &str,
        visible: bool,
        ms: u32,
        delay: u32,
        attrs: &str,
    ) -> Result<String> {
        let behavior = self.behavior(target, ms, attrs, &["style.visibility"], delay)?;
        let value = if visible { "visible" } else { "hidden" };
        Ok(format!(
            r#"<p:set>{behavior}<p:to><p:strVal val="{value}"/></p:to></p:set>"#
        ))
    }

    fn hide(&mut self, target: &str, relation: &str, begin: &str) -> Result<String> {
        let id = self.id()?;
        Ok(format!(
            r#"<p:subTnLst><p:set><p:cBhvr><p:cTn id="{id}" dur="1" fill="hold" display="0" masterRel="{relation}" afterEffect="1">{begin}</p:cTn>{target}<p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val="hidden"/></p:to></p:set></p:subTnLst>"#
        ))
    }

    /// Moves the object from just outside the slide, or by a tenth of it, and back for an exit.
    fn travel(&mut self, event: &EffectNode, target: &str) -> Result<String> {
        let entrance = event.effect.entrance();
        let floating = matches!(event.effect, Effect::FloatIn | Effect::FloatOut);
        let base = if floating { "" } else { r#" additive="base""# };
        // An entrance refers to the resting place, an exit to the place it leaves.
        let mark = if entrance { "#" } else { "" };
        let (x, y) = vector(event.direction);
        let mut result = String::new();
        for (axis, size, along) in [("ppt_x", "ppt_w", x), ("ppt_y", "ppt_h", y)] {
            let side = if entrance { -along } else { along };
            let away = match (side.signum(), floating) {
                (0, _) => format!("{mark}{axis}"),
                (1, true) => format!("{mark}{axis}+.1"),
                (_, true) => format!("{mark}{axis}-.1"),
                (1, false) => format!("1+{mark}{size}/2"),
                (_, false) => format!("0-{mark}{size}/2"),
            };
            let rest = format!("{mark}{axis}");
            let ends = if entrance { [away, rest] } else { [rest, away] };
            let id = self.id()?;
            let ms = event.duration_ms;
            let steps: String = [0, 100_000]
                .iter()
                .zip(ends)
                .map(|(&at, value)| {
                    let at = measure(self.class, at);
                    format!(r#"<p:tav tm="{at}"><p:val><p:strVal val="{value}"/></p:val></p:tav>"#)
                })
                .collect();
            result.push_str(&format!(
                r#"<p:anim calcmode="lin" valueType="num"><p:cBhvr{base}><p:cTn id="{id}" dur="{ms}" fill="hold"/>{target}<p:attrNameLst><p:attrName>{axis}</p:attrName></p:attrNameLst></p:cBhvr><p:tavLst>{steps}</p:tavLst></p:anim>"#
            ));
        }
        Ok(result)
    }

    fn actions(&mut self, event: &EffectNode, target: &str) -> Result<String> {
        use Effect::*;
        if let Custom(effect) = &event.effect {
            return custom::write(effect, self.class, target, || self.id());
        }
        let duration = event.duration_ms;
        let mode = if event.effect.entrance() { "in" } else { "out" };
        const HOLD: &str = r#"fill="hold""#;
        let mut actions = String::new();
        if event.effect.entrance() {
            let ms = if matches!(event.effect, Appear) {
                duration
            } else {
                1
            };
            actions.push_str(&self.set(target, true, ms, 0, HOLD)?);
        }
        match &event.effect {
            // Calls and custom effects are written on their own.
            Appear | Disappear | Media(_) | PlayBookmark(_) | Custom(_) => {}
            FadeIn | FadeOut | WipeIn | WipeOut => {
                let filter = if matches!(event.effect, WipeIn | WipeOut) {
                    match event.direction.unwrap_or(Direction::Up) {
                        Direction::Left => "wipe(right)",
                        Direction::Right => "wipe(left)",
                        Direction::Down => "wipe(up)",
                        Direction::Up => "wipe(down)",
                        _ => return Err(Error::Unrepresentable),
                    }
                } else {
                    "fade"
                };
                let b = self.behavior(target, duration, HOLD, &[], 0)?;
                actions.push_str(&format!(
                    r#"<p:animEffect transition="{mode}" filter="{filter}">{b}</p:animEffect>"#
                ));
            }
            FlyIn | FlyOut => actions.push_str(&self.travel(event, target)?),
            FloatIn | FloatOut => {
                let b = self.behavior(target, duration, HOLD, &[], 0)?;
                actions.push_str(&format!(
                    r#"<p:animEffect transition="{mode}" filter="fade">{b}</p:animEffect>"#
                ));
                actions.push_str(&self.travel(event, target)?);
            }
            Path(path) => {
                let path = escape(path)?;
                let b = self.behavior(target, duration, HOLD, &["ppt_x", "ppt_y"], 0)?;
                let (attrs, center) = guide(self.class, &event.motion)?;
                actions.push_str(&format!(
                    r#"<p:animMotion path="{path}" {attrs}>{b}{center}</p:animMotion>"#
                ));
            }
            ZoomIn | ZoomOut => {
                for name in ["ppt_w", "ppt_h"] {
                    let b = self.behavior(target, duration, HOLD, &[name], 0)?;
                    let none = r#"<p:fltVal val="0"/>"#.to_owned();
                    let values = if matches!(event.effect, ZoomIn) {
                        [none, format!(r##"<p:strVal val="#{name}"/>"##)]
                    } else {
                        [format!(r#"<p:strVal val="{name}"/>"#), none]
                    };
                    let steps = [0, 100_000].into_iter().zip(values).map(|(at, value)| {
                        let at = measure(self.class, at);
                        format!(r#"<p:tav tm="{at}"><p:val>{value}</p:val></p:tav>"#)
                    });
                    actions.push_str(&format!(
                        r#"<p:anim calcmode="lin" valueType="num">{b}<p:tavLst>{}</p:tavLst></p:anim>"#,
                        steps.collect::<String>()
                    ));
                }
            }
            GrowShrink => {
                let b = self.behavior(target, duration, HOLD, &[], 0)?;
                let scale = measure(self.class, 150_000);
                actions.push_str(&format!(
                    r#"<p:animScale>{b}<p:by x="{scale}" y="{scale}"/></p:animScale>"#
                ));
            }
            Blink => {
                let b = self.behavior(target, duration, HOLD, &["style.visibility"], 0)?;
                let steps = [(0, "hidden"), (50_000, "visible")].map(|(at, value)| {
                    let at = measure(self.class, at);
                    format!(r#"<p:tav tm="{at}"><p:val><p:strVal val="{value}"/></p:val></p:tav>"#)
                });
                actions.push_str(&format!(
                    r#"<p:anim calcmode="discrete" valueType="str">{b}<p:tavLst>{}</p:tavLst></p:anim>"#,
                    steps.concat()
                ));
            }
        }
        if event.effect.exit() {
            let (ms, delay) = if matches!(event.effect, Disappear) {
                (duration, 0)
            } else {
                (1, duration.saturating_sub(1))
            };
            actions.push_str(&self.set(target, false, ms, delay, HOLD)?);
        }
        Ok(actions)
    }

    fn event(&mut self, value: &EffectNode, delay: u64) -> Result<String> {
        let id = self.id()?;
        let spid = *self
            .shapes
            .get(&value.target)
            .ok_or(Error::Unrepresentable)?;
        let mode = match value.start {
            Start::WithPrevious | Start::WithBlock => "withEffect",
            Start::AfterPrevious => "afterEffect",
            _ => "clickEffect",
        };
        if value.effect.calls_media() {
            let behavior = self.id()?;
            return calls::write(value, [id, behavior], spid, (mode, delay));
        }
        let (class, code, sub) = preset(value)?;
        let group =
            self.builds
                .group(self.model, value, spid, (class, code), &mut self.next_group)?;
        let subtype = if sub == 0 {
            String::new()
        } else {
            format!(r#" presetSubtype="{sub}""#)
        };
        let fill = ending_fill(value);
        let repeat = repeats(value.repeat)?;
        let limit = value
            .repeat_for_ms
            .map_or_else(String::new, |ms| format!(r#" repeatDur="{ms}""#));
        let ending = if value.stop_on_click {
            r#"<p:endCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:endCondLst>"#
        } else {
            ""
        };
        let reverse = u8::from(value.auto_reverse);
        let accel = measure(self.class, ratio(value.accelerate, 100_000)?);
        let decel = measure(self.class, ratio(value.decelerate, 100_000)?);
        let each = builds::iterate(value);
        let target = builds::target(self.model, value.target, spid, value.build)?;
        let duration = value.duration_ms;
        let actions = self.actions(value, &target)?;
        let post = match value.exit {
            End::Hold | End::Reset => String::new(),
            End::Hide => self.hide(&target, "sameClick", &format!(
                r#"<p:stCondLst><p:cond evt="end" delay="0"><p:tn val="{id}"/></p:cond></p:stCondLst>"#
            ))?,
            End::HideOnClick => self.hide(&target, "nextClick", "")?,
        };
        Ok(format!(
            r#"<p:par><p:cTn id="{id}" presetClass="{class}" presetID="{code}"{subtype} grpId="{group}" nodeType="{mode}" fill="{fill}" dur="{duration}" repeatCount="{repeat}"{limit} autoRev="{reverse}" accel="{accel}" decel="{decel}"><p:stCondLst><p:cond delay="{delay}"/></p:stCondLst>{ending}{each}<p:childTnLst>{actions}</p:childTnLst>{post}</p:cTn></p:par>"#
        ))
    }

    /// Writes one click step. Main steps that take no click begin with the main sequence.
    /// One main step, or a whole interactive sequence with all its steps.
    pub(super) fn group(&mut self, group: &[EffectNode], main: Option<u32>) -> Result<String> {
        let mut body = String::new();
        for step in common::steps(group) {
            let step = self.step(step, main)?;
            push(&mut body, &step)?;
        }
        let start = &group[0].start;
        if !interactive(start) {
            return Ok(body);
        }
        let p = self.class.presentation();
        let target = match start {
            Start::Object(id) => builds::target(
                self.model,
                *id,
                *self.shapes.get(id).ok_or(Error::Unrepresentable)?,
                Build::Whole,
            )?,
            Start::Bookmark { media, name } => {
                let id = self.shapes.get(media).ok_or(Error::Unrepresentable)?;
                let value = escape(name)?;
                format!(
                    r#"<p:tgtEl><p14:bmkTgt xmlns:p14="{P14}" spid="{id}" bmkName="{value}"/></p:tgtEl>"#
                )
            }
            _ => return Err(Error::Unrepresentable),
        };
        // PowerPoint answers a bookmark only to its own event, which ECMA-376 does not list.
        let event = match start {
            Start::Bookmark { .. } => "onMediaBookmark",
            _ => "onClick",
        };
        let id = self.id()?;
        let (restart, next) = group[0].branch_rules();
        let restart = common::restart_name(restart);
        let action = if next == Next::Keep { "none" } else { "seek" };
        let next = if next == Next::Ignore {
            String::new()
        } else {
            format!(
                r#"<p:nextCondLst><p:cond evt="{event}" delay="0">{target}</p:cond></p:nextCondLst>"#
            )
        };
        Ok(format!(
            r#"<p:seq xmlns:p="{p}" concurrent="1" nextAc="{action}"><p:cTn id="{id}" restart="{restart}" fill="hold" evtFilter="cancelBubble" nodeType="interactiveSeq"><p:stCondLst><p:cond evt="{event}" delay="0">{target}</p:cond></p:stCondLst><p:endSync evt="end" delay="0"><p:rtn val="all"/></p:endSync><p:childTnLst>{body}</p:childTnLst></p:cTn>{next}</p:seq>"#
        ))
    }

    fn step(&mut self, group: &[EffectNode], main: Option<u32>) -> Result<String> {
        let root = self.id()?;
        let mut body = String::new();
        for (begin, effects) in blocks(self.model, group)? {
            let id = self.id()?;
            let begin = begin.map_or_else(|| "indefinite".to_owned(), |ms| ms.to_string());
            push(
                &mut body,
                &format!(
                    r#"<p:par><p:cTn id="{id}" fill="hold"><p:stCondLst><p:cond delay="{begin}"/></p:stCondLst><p:childTnLst>"#
                ),
            )?;
            for (event, delay) in effects {
                let part = self.event(event, delay)?;
                push(&mut body, &part)?;
            }
            push(&mut body, "</p:childTnLst></p:cTn></p:par>")?;
        }
        let start = &group[0].start;
        let condition = if interactive(start) {
            let begin = if group[0].branch == Branch::Continued {
                "indefinite"
            } else {
                "0"
            };
            format!(r#"<p:cond delay="{begin}"/>"#)
        } else if matches!(start, Start::Click) {
            r#"<p:cond delay="indefinite"/>"#.to_owned()
        } else {
            let main = main.ok_or(Error::Unrepresentable)?;
            format!(
                r#"<p:cond delay="indefinite"/><p:cond evt="onBegin" delay="0"><p:tn val="{main}"/></p:cond>"#
            )
        };
        let p = self.class.presentation();
        let a = self.class.drawing();
        Ok(format!(
            r#"<p:par xmlns:p="{p}" xmlns:a="{a}"><p:cTn id="{root}" fill="hold"><p:stCondLst>{condition}</p:stCondLst><p:childTnLst>{body}</p:childTnLst></p:cTn></p:par>"#
        ))
    }

    pub(super) fn main(&self, id: u32, s: &str) -> String {
        let p = self.class.presentation();
        format!(
            r#"<p:seq xmlns:p="{p}" concurrent="1" nextAc="seek"><p:cTn id="{id}" dur="indefinite" nodeType="mainSeq"><p:childTnLst>{s}</p:childTnLst></p:cTn><p:prevCondLst><p:cond evt="onPrev" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:prevCondLst><p:nextCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:nextCondLst></p:seq>"#
        )
    }
}
