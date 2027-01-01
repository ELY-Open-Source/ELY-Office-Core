use eoc_model::{
    ChartColor, ChartFill, ChartLine, ChartNumberFormat, ChartShape, ChartText, ColorChange,
    ColorSource, LineDash,
};

use super::Xml;
use crate::Result;
use crate::word::theme::drawing_name;
use crate::xml::escape;

fn dash(value: LineDash) -> &'static str {
    match value {
        LineDash::Solid => "solid",
        LineDash::Dot => "dot",
        LineDash::Dash => "dash",
        LineDash::LongDash => "lgDash",
        LineDash::DashDot => "dashDot",
        LineDash::LongDashDot => "lgDashDot",
        LineDash::LongDashDotDot => "lgDashDotDot",
        LineDash::ShortDash => "sysDash",
        LineDash::ShortDot => "sysDot",
        LineDash::ShortDashDot => "sysDashDot",
        LineDash::ShortDashDotDot => "sysDashDotDot",
    }
}

impl Xml {
    /// Thousandths of a percent, which Strict files write as a percentage.
    fn part(&self, value: i32) -> String {
        if self.strict {
            format!("{}%", f64::from(value) / 1000.)
        } else {
            value.to_string()
        }
    }

    fn color(&mut self, color: &ChartColor) -> Result<()> {
        let (tag, value) = match color.source {
            ColorSource::Rgb([r, g, b]) => ("srgbClr", format!("{r:02X}{g:02X}{b:02X}")),
            ColorSource::Theme(slot) => ("schemeClr", drawing_name(slot).to_owned()),
        };
        self.add(&format!(r#"<a:{tag} val="{value}">"#))?;
        for &change in &color.changes {
            use ColorChange::*;
            let (name, value) = match change {
                Alpha(n) => ("alpha", n),
                AlphaModulate(n) => ("alphaMod", n),
                LuminanceModulate(n) => ("lumMod", n),
                LuminanceOffset(n) => ("lumOff", n),
                SaturationModulate(n) => ("satMod", n),
                SaturationOffset(n) => ("satOff", n),
                Shade(n) => ("shade", n),
                Tint(n) => ("tint", n),
            };
            let value = self.part(value);
            self.add(&format!(r#"<a:{name} val="{value}"/>"#))?;
        }
        self.add(&format!("</a:{tag}>"))
    }

    fn fill(&mut self, fill: Option<&ChartFill>) -> Result<()> {
        match fill {
            None => Ok(()),
            Some(ChartFill::None) => self.add("<a:noFill/>"),
            Some(ChartFill::Solid(color)) => {
                self.add("<a:solidFill>")?;
                self.color(color)?;
                self.add("</a:solidFill>")
            }
            Some(ChartFill::Linear { angle, stops }) => {
                self.add("<a:gradFill><a:gsLst>")?;
                for (place, color) in stops {
                    let place = self.part(*place as i32);
                    self.add(&format!(r#"<a:gs pos="{place}">"#))?;
                    self.color(color)?;
                    self.add("</a:gs>")?;
                }
                self.add(&format!(
                    r#"</a:gsLst><a:lin ang="{angle}" scaled="0"/></a:gradFill>"#
                ))
            }
        }
    }

    fn line(&mut self, line: Option<&ChartLine>) -> Result<()> {
        let Some(line) = line else {
            return Ok(());
        };
        let width = line
            .width_emu
            .map_or(String::new(), |w| format!(r#" w="{w}""#));
        self.add(&format!("<a:ln{width}>"))?;
        self.fill(line.fill.as_ref())?;
        if let Some(value) = line.dash {
            self.add(&format!(r#"<a:prstDash val="{}"/>"#, dash(value)))?;
        }
        self.add("</a:ln>")
    }

    pub(super) fn line_only(&mut self, line: Option<&ChartLine>) -> Result<()> {
        if line.is_some() {
            self.add("<c:spPr>")?;
            self.line(line)?;
            self.add("</c:spPr>")?;
        }
        Ok(())
    }

    pub(super) fn shape(&mut self, shape: &ChartShape) -> Result<()> {
        if *shape == ChartShape::default() {
            return Ok(());
        }
        self.add("<c:spPr>")?;
        self.fill(shape.fill.as_ref())?;
        self.line(shape.line.as_ref())?;
        self.add("</c:spPr>")
    }

    fn run(&mut self, tag: &str, text: &ChartText, language: bool) -> Result<()> {
        let mut attrs = String::new();
        if language && let Some(tag) = &self.language {
            attrs.push_str(&format!(r#" lang="{tag}""#));
        }
        if let Some(size) = text.size_hundredths_pt {
            attrs.push_str(&format!(r#" sz="{size}""#));
        }
        for (name, value) in [("b", text.bold), ("i", text.italic)] {
            if let Some(value) = value {
                attrs.push_str(&format!(r#" {name}="{}""#, u8::from(value)));
            }
        }
        self.add(&format!("<a:{tag}{attrs}>"))?;
        self.fill(text.color.as_ref())?;
        for (name, face) in [("latin", &text.latin), ("ea", &text.east_asian)] {
            if let Some(face) = face {
                self.add(&format!(r#"<a:{name} typeface="{}"/>"#, escape(face)?))?;
            }
        }
        self.add(&format!("</a:{tag}>"))
    }

    fn body(&mut self, text: &ChartText) -> Result<()> {
        let angle = text
            .angle
            .map_or(String::new(), |n| format!(r#" rot="{n}" vert="horz""#));
        self.add(&format!("<a:bodyPr{angle}/><a:lstStyle/>"))
    }

    pub(super) fn text(&mut self, text: &ChartText) -> Result<()> {
        if *text == ChartText::default() {
            return Ok(());
        }
        self.add("<c:txPr>")?;
        self.body(text)?;
        self.add("<a:p><a:pPr>")?;
        self.run("defRPr", text, false)?;
        self.add("</a:pPr></a:p></c:txPr>")
    }

    /// The form of chartex parts, whose settings stand at the end of the paragraph.
    pub(super) fn end_text(&mut self, text: &ChartText) -> Result<()> {
        if *text == ChartText::default() {
            return Ok(());
        }
        self.add("<c:txPr>")?;
        self.body(text)?;
        self.add("<a:p><a:pPr><a:defRPr/></a:pPr>")?;
        self.run("endParaRPr", text, false)?;
        self.add("</a:p></c:txPr>")
    }

    pub(super) fn rich(&mut self, text: &str, look: &ChartText) -> Result<()> {
        self.aligned(text, look, "")
    }

    /// Lines of text where the element itself does not center them.
    pub(super) fn centered(&mut self, text: &str, look: &ChartText) -> Result<()> {
        self.aligned(text, look, r#" algn="ctr""#)
    }

    fn aligned(&mut self, text: &str, look: &ChartText, align: &str) -> Result<()> {
        self.add("<c:rich>")?;
        self.body(look)?;
        for line in text.split('\n') {
            self.add(&format!("<a:p><a:pPr{align}>"))?;
            self.run("defRPr", look, false)?;
            self.add("</a:pPr><a:r>")?;
            self.run("rPr", look, true)?;
            self.add(&format!("<a:t>{}</a:t></a:r></a:p>", escape(line)?))?;
        }
        self.add("</c:rich>")
    }

    pub(super) fn number_format(&mut self, format: Option<&ChartNumberFormat>) -> Result<()> {
        if let Some(format) = format {
            self.add(&format!(
                r#"<c:numFmt formatCode="{}" sourceLinked="{}"/>"#,
                escape(&format.code)?,
                u8::from(format.linked)
            ))?;
        }
        Ok(())
    }
}
