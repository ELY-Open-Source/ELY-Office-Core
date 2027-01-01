//! DrawingML shape and text properties, ECMA-376 Part 1 §20.1.8 and §21.1.2.
use eoc_model::{
    ChartColor, ChartFill, ChartLine, ChartNumberFormat, ChartShape, ChartText, ColorChange,
    LineDash, ThemeColor, TitleLook,
};
use roxmltree::Node;

use super::fields::{Fields, Scope, boolean, content, parsed};
use crate::sheet::decode_name;
use crate::word::theme::{SLOTS, drawing_name, explicit};
use crate::{Error, Result};

/// Office writes this rotation when the application chooses the angle.
const AUTOMATIC_ANGLE: i32 = -60_000_000;

pub(super) const FILLS: [&str; 6] = [
    "noFill",
    "solidFill",
    "gradFill",
    "blipFill",
    "pattFill",
    "grpFill",
];

fn part(node: Node<'_, '_>) -> Result<i32> {
    let value = node.attribute("val").ok_or(Error::InvalidXml)?.trim();
    match value.strip_suffix('%') {
        Some(percent) => {
            let percent = percent.parse::<f64>().map_err(|_| Error::InvalidXml)? * 1000.;
            if percent.abs() > 1e9 {
                return Err(Error::InvalidXml);
            }
            Ok(percent.round() as i32)
        }
        None => value.parse().map_err(|_| Error::InvalidXml),
    }
}

fn slot(name: &str) -> Option<ThemeColor> {
    use ThemeColor::{Background1, Background2, Text1, Text2};
    [Text1, Text2, Background1, Background2]
        .into_iter()
        .chain(SLOTS)
        .find(|&slot| drawing_name(slot) == name)
}

impl<'n> Scope<'n> {
    fn color(self, parent: Node<'_, '_>) -> Result<Option<ChartColor>> {
        self.one_color(parent.first_element_child().ok_or(Error::InvalidXml)?)
    }

    pub fn solid(self, parent: Node<'_, '_>) -> Result<Option<ChartFill>> {
        Ok(self.color(parent)?.map(ChartFill::Solid))
    }

    /// A color element itself.
    pub fn one_color(self, node: Node<'_, '_>) -> Result<Option<ChartColor>> {
        let mut color = if node.has_tag_name((self.class.drawing(), "schemeClr")) {
            let name = node.attribute("val").ok_or(Error::InvalidXml)?;
            slot(name).map(ChartColor::theme)
        } else {
            explicit(node, self.class)?.map(ChartColor::rgb)
        };
        let Some(color) = &mut color else {
            self.note(node, true);
            return Ok(None);
        };
        color.changes = self.changes(node)?;
        Ok(Some(color.clone()))
    }

    /// What a color element does to its color.
    pub fn changes(self, node: Node<'_, '_>) -> Result<Vec<ColorChange>> {
        let mut changes = Vec::new();
        for change in node.children().filter(Node::is_element) {
            use ColorChange::*;
            let make = match change.tag_name().name() {
                "alpha" => Alpha,
                "alphaMod" => AlphaModulate,
                "lumMod" => LuminanceModulate,
                "lumOff" => LuminanceOffset,
                "satMod" => SaturationModulate,
                "satOff" => SaturationOffset,
                "shade" => Shade,
                "tint" => Tint,
                _ => {
                    self.note(change, true);
                    continue;
                }
            };
            changes.push(make(part(change)?));
        }
        Ok(changes)
    }

    fn gradient(self, node: Node<'_, '_>) -> Result<Option<ChartFill>> {
        let mut fields = self.drawing(node);
        let list = fields.require("gsLst")?;
        let mut stops = Vec::new();
        for stop in list.children().filter(Node::is_element) {
            let place = stop.attribute("pos").ok_or(Error::InvalidXml)?;
            let place = match place.strip_suffix('%') {
                Some(percent) => {
                    (percent.parse::<f64>().map_err(|_| Error::InvalidXml)? * 1000.).round() as u32
                }
                None => parsed(place)?,
            };
            if let Some(color) = self.color(stop)? {
                stops.push((place, color));
            }
        }
        stops.sort_by_key(|stop| stop.0);
        let linear = fields.take("lin");
        if linear.is_none() || stops.len() < 2 || stops.iter().any(|stop| stop.0 > 100_000) {
            // Other gradients are drawn in their first color.
            self.note(node, true);
            return Ok(stops
                .into_iter()
                .next()
                .map(|(_, color)| ChartFill::Solid(color)));
        }
        let angle = linear.and_then(|n| n.attribute("ang")).unwrap_or("0");
        Ok(Some(ChartFill::Linear {
            angle: parsed(angle)?,
            stops,
        }))
    }

    /// The one fill that comes next, if any.
    fn fill(self, fields: &mut Fields<'n, '_, '_>) -> Result<Option<ChartFill>> {
        let Some(node) = FILLS.into_iter().find_map(|tag| fields.take(tag)) else {
            return Ok(None);
        };
        match node.tag_name().name() {
            "noFill" => Ok(Some(ChartFill::None)),
            "solidFill" => Ok(self.color(node)?.map(ChartFill::Solid)),
            "gradFill" => self.gradient(node),
            "pattFill" => {
                self.note(node, true);
                let front = self.drawing(node).take("fgClr");
                Ok(front
                    .map(|n| self.color(n))
                    .transpose()?
                    .flatten()
                    .map(ChartFill::Solid))
            }
            _ => {
                self.note(node, true);
                Ok(None)
            }
        }
    }

    fn effects(self, fields: &mut Fields<'n, '_, '_>) {
        for tag in ["effectLst", "effectDag", "scene3d", "sp3d"] {
            if let Some(node) = fields.take(tag) {
                self.note(node, node.first_element_child().is_some());
            }
        }
    }

    pub fn line(self, node: Node<'_, '_>) -> Result<ChartLine> {
        let mut line = ChartLine::default();
        for attr in node.attributes() {
            match attr.name() {
                "w" => line.width_emu = Some(parsed(attr.value())?),
                "cmpd" if attr.value() != "sng" => self.note(node, true),
                "cmpd" | "cap" | "algn" => {}
                _ => self.note(node, true),
            }
        }
        let mut fields = self.drawing(node);
        line.fill = self.fill(&mut fields)?;
        if let Some(dash) = fields.take("prstDash") {
            use LineDash::*;
            line.dash = Some(match dash.attribute("val").unwrap_or("solid") {
                "solid" => Solid,
                "dot" => Dot,
                "dash" => Dash,
                "lgDash" => LongDash,
                "dashDot" => DashDot,
                "lgDashDot" => LongDashDot,
                "lgDashDotDot" => LongDashDotDot,
                "sysDash" => ShortDash,
                "sysDot" => ShortDot,
                "sysDashDot" => ShortDashDot,
                "sysDashDotDot" => ShortDashDotDot,
                _ => return Err(Error::InvalidXml),
            });
        }
        fields.leave("custDash", true);
        for tag in ["round", "bevel", "miter"] {
            fields.leave(tag, false);
        }
        for tag in ["headEnd", "tailEnd"] {
            if let Some(end) = fields.take(tag) {
                self.note(end, end.attribute("type").is_some_and(|v| v != "none"));
            }
        }
        fields.extensions();
        fields.end()?;
        Ok(line)
    }

    pub fn shape(self, node: Option<Node<'_, '_>>) -> Result<ChartShape> {
        let Some(node) = node else {
            return Ok(ChartShape::default());
        };
        let mut fields = self.drawing(node);
        for tag in ["xfrm", "custGeom", "prstGeom"] {
            fields.leave(tag, false);
        }
        let fill = self.fill(&mut fields)?;
        let line = fields.take("ln").map(|n| self.line(n)).transpose()?;
        self.effects(&mut fields);
        fields.extensions();
        fields.end()?;
        Ok(ChartShape { fill, line })
    }

    pub fn body(self, node: Node<'_, '_>, text: &mut ChartText) -> Result<()> {
        let turn = match node.attribute("vert").unwrap_or("horz") {
            "horz" => 0,
            "vert" => 90 * 60_000,
            "vert270" => -90 * 60_000,
            _ => {
                self.note(node, true);
                0
            }
        };
        let angle = node
            .attribute("rot")
            .map(parsed::<i32>)
            .transpose()?
            .filter(|&angle| angle != AUTOMATIC_ANGLE);
        text.angle = match (angle, turn) {
            (None, 0) => None,
            (angle, turn) => Some(
                angle
                    .unwrap_or(0)
                    .checked_add(turn)
                    .ok_or(Error::InvalidXml)?,
            ),
        };
        Ok(())
    }

    /// Read run properties over the ones already in `text`.
    pub fn run(self, node: Option<Node<'_, '_>>, text: &mut ChartText) -> Result<()> {
        let Some(node) = node else {
            return Ok(());
        };
        let mut plain = true;
        for attr in node.attributes() {
            let value = attr.value();
            match attr.name() {
                "sz" => text.size_hundredths_pt = Some(parsed(value)?),
                "b" => text.bold = Some(boolean(value)?),
                "i" => text.italic = Some(boolean(value)?),
                "u" | "cap" => plain &= value == "none",
                "strike" => plain &= value == "noStrike",
                "baseline" | "spc" => plain &= matches!(value, "0" | "0%"),
                _ => {}
            }
        }
        if !plain {
            self.note(node, true);
        }
        let mut fields = self.drawing(node);
        fields.leave("ln", true);
        if let Some(fill) = self.fill(&mut fields)? {
            text.color = Some(fill);
        }
        self.effects(&mut fields);
        for tag in ["highlight", "uLnTx", "uLn", "uFillTx", "uFill"] {
            fields.leave(tag, true);
        }
        for tag in ["latin", "ea", "cs", "sym"] {
            let Some(font) = fields.take(tag) else {
                continue;
            };
            let face = font.attribute("typeface").ok_or(Error::InvalidXml)?;
            match tag {
                "latin" if !face.is_empty() => text.latin = Some(face.into()),
                "ea" if !face.is_empty() => text.east_asian = Some(face.into()),
                _ => {}
            }
        }
        for tag in ["hlinkClick", "hlinkMouseOver", "rtl"] {
            fields.leave(tag, false);
        }
        fields.extensions();
        fields.end()
    }

    fn list_style(self, fields: &mut Fields<'n, '_, '_>) {
        if let Some(node) = fields.take("lstStyle")
            && node.first_element_child().is_some()
        {
            self.note(node, true);
        }
    }

    /// Default text properties of a chart element.
    pub fn default_text(self, node: Option<Node<'_, '_>>) -> Result<ChartText> {
        self.stated_text(node, |paragraph| {
            let props = paragraph.children().find(|c| c.tag_name().name() == "pPr");
            props.and_then(|n| n.children().find(|c| c.tag_name().name() == "defRPr"))
        })
    }

    /// The text properties that the first paragraph states at the given place.
    pub fn stated_text(
        self,
        node: Option<Node<'_, '_>>,
        place: impl for<'a, 'i> Fn(Node<'a, 'i>) -> Option<Node<'a, 'i>>,
    ) -> Result<ChartText> {
        let mut text = ChartText::default();
        let Some(node) = node else {
            return Ok(text);
        };
        let mut fields = self.drawing(node);
        self.body(fields.require("bodyPr")?, &mut text)?;
        self.list_style(&mut fields);
        if let Some(paragraph) = fields.take("p") {
            self.run(place(paragraph), &mut text)?;
        }
        Ok(text)
    }

    /// Text typed into the chart, with the properties of its first run.
    pub fn rich(
        self,
        node: Node<'_, '_>,
        language: &mut Option<String>,
    ) -> Result<(String, ChartText)> {
        let mut fields = self.drawing(node);
        let mut base = ChartText::default();
        self.body(fields.require("bodyPr")?, &mut base)?;
        self.list_style(&mut fields);
        let mut text = String::new();
        let mut look: Option<ChartText> = None;
        let mut paragraphs = 0;
        while let Some(paragraph) = fields.take("p") {
            if paragraphs > 0 {
                text.push('\n');
            }
            paragraphs += 1;
            let mut outer = base.clone();
            let mut runs = self.drawing(paragraph);
            if let Some(props) = runs.take("pPr") {
                let props = props.children().find(|c| c.tag_name().name() == "defRPr");
                self.run(props, &mut outer)?;
            }
            while let Some(node) = runs.peek() {
                runs.advance();
                match node.tag_name().name() {
                    "r" | "fld" => {
                        let mut run = self.drawing(node);
                        let props = run.take("rPr");
                        if language.is_none() {
                            *language = props.and_then(|n| n.attribute("lang")).map(str::to_owned);
                        }
                        let mut own = outer.clone();
                        self.run(props, &mut own)?;
                        run.leave("pPr", false);
                        if let Some(value) = run.take("t") {
                            text.push_str(&content(value));
                        }
                        run.end()?;
                        let field = node.tag_name().name() == "fld";
                        if field || look.as_ref().is_some_and(|first| *first != own) {
                            self.note(node, true);
                        }
                        look.get_or_insert(own);
                    }
                    "br" => text.push('\n'),
                    "endParaRPr" => {}
                    _ => return Err(self.refuse(node)),
                }
            }
            if look.is_none() {
                look = Some(outer);
            }
        }
        fields.end()?;
        if paragraphs == 0 {
            return Err(Error::InvalidXml);
        }
        Ok((text, look.unwrap_or(base)))
    }

    pub fn number_format(
        self,
        fields: &mut Fields<'n, '_, '_>,
    ) -> Result<Option<ChartNumberFormat>> {
        let Some(node) = fields.take("numFmt") else {
            return Ok(None);
        };
        let code = node.attribute("formatCode").ok_or(Error::InvalidXml)?;
        let linked = node
            .attribute("sourceLinked")
            .map(boolean)
            .transpose()?
            .unwrap_or(false);
        if code.is_empty() || (linked && code == "General") {
            return Ok(None);
        }
        if eoc_model::format::NumberFormat::parse(code).is_err() {
            self.note(node, true);
            return Ok(None);
        }
        Ok(Some(ChartNumberFormat {
            code: code.into(),
            linked,
        }))
    }
}

/// None when the element is absent.
pub(super) fn title(
    parent: &mut Fields<'_, '_, '_>,
    language: &mut Option<String>,
) -> Result<Option<(String, TitleLook)>> {
    let scope = parent.scope;
    let Some(node) = parent.take("title") else {
        return Ok(None);
    };
    let mut fields = scope.chart(node);
    let mut look = TitleLook::default();
    let mut text = String::new();
    let mut run = None;
    match fields.take("tx") {
        Some(node) => {
            let mut tx = scope.chart(node);
            if let Some(node) = tx.take("rich") {
                let (value, props) = scope.rich(node, language)?;
                text = value;
                run = Some(props);
            } else {
                // The link stays in the file and its last text is shown.
                let link = tx.require("strRef")?;
                scope.note(link, true);
                let cached = link
                    .descendants()
                    .find(|n| n.has_tag_name((crate::chart::ooxml::namespace(scope.class), "v")));
                text = cached.map_or(Ok(String::new()), |n| decode_name(&content(n)))?;
            }
            tx.end()?;
        }
        None => look.automatic = true,
    }
    fields.layout();
    look.overlay = fields.flag("overlay")?.unwrap_or(false);
    look.shape = scope.shape(fields.take("spPr"))?;
    let base = scope.default_text(fields.take("txPr"))?;
    look.text = run.unwrap_or(base);
    fields.extensions();
    fields.end()?;
    Ok(Some((text, look)))
}
