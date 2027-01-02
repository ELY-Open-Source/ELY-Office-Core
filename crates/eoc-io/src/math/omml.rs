//! ECMA-376 Part 1 §22.1 and Annex A.6.1, Part 4 shared-math.xsd.
use eoc_model::{Equation, MathOperator, MathStyle, ModelError};
use roxmltree::Node;

use crate::xml::{escape, parse};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result};

#[cfg(test)]
mod tests;

const STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/math";
const TRANSITIONAL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const SPACE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "space");

fn supported(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(Error::Unsupported)
}

fn validate(eq: &Equation, invalid: Error) -> Result<()> {
    eq.validate().map_err(|e| match e {
        ModelError::ResourceLimit => Error::Limit,
        ModelError::InvalidEquation => invalid,
        other => Error::Model(other),
    })
}

pub(crate) fn omml_namespace(class: Conformance) -> &'static str {
    match class {
        Conformance::Strict => STRICT,
        Conformance::Transitional => TRANSITIONAL,
    }
}

pub fn read_omml(xml: &str) -> Result<Equation> {
    let doc = parse(xml)?;
    supported(!doc.root().children().any(|n| n.is_pi()))?;
    let root = doc.root_element();
    let class = match root.tag_name().namespace() {
        Some(STRICT) => Conformance::Strict,
        Some(TRANSITIONAL) => Conformance::Transitional,
        _ => return Err(Error::Unsupported),
    };
    let (equation, _, look) = read_omml_node(root, class)?;
    supported(look.is_none())?;
    Ok(equation)
}

/// Font settings of Word. They change the look of an equation and never what it says.
fn is_look(node: Node<'_, '_>) -> bool {
    let word = [Conformance::Strict, Conformance::Transitional].map(Conformance::word);
    let tag = node.tag_name();
    tag.name() == "rPr" && tag.namespace().is_some_and(|ns| word.contains(&ns))
}

/// The font size that a run or the signs of a structure state.
fn stated<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    let owner = if node.tag_name().name() == "r" {
        node
    } else {
        let settings = node.first_element_child()?;
        let name = settings.tag_name().name().strip_suffix("Pr")?;
        if name != node.tag_name().name() {
            return None;
        }
        settings
            .children()
            .find(|n| n.tag_name().name() == "ctrlPr")?
    };
    let look = owner.children().find(|n| is_look(*n))?;
    let word = look.tag_name().namespace()?;
    let size = look.children().find(|n| n.has_tag_name((word, "sz")))?;
    size.attribute((word, "val"))
}

/// What the parts of an equation state as their font size, in the order of `EquationSizes`.
pub(crate) type StatedSizes<'a> = Vec<Option<&'a str>>;

/// An equation, its font sizes, and its first font setting.
pub(crate) fn read_omml_node<'a, 'i>(
    root: Node<'a, 'i>,
    class: Conformance,
) -> Result<(Equation, StatedSizes<'a>, Option<Node<'a, 'i>>)> {
    let ns = omml_namespace(class);
    let mut look = None;
    for n in root.descendants() {
        if let Some(settings) = n.ancestors().find(|n| is_look(*n)) {
            let owner = settings.parent_element();
            let allowed = ["r", "ctrlPr"];
            supported(
                owner.is_some_and(|p| allowed.iter().any(|name| p.has_tag_name((ns, *name)))),
            )?;
            look = look.or(Some(settings));
        } else if n.is_element() {
            supported(n.tag_name().namespace() == Some(ns))?;
        } else if n.is_text()
            && !n
                .parent_element()
                .is_some_and(|p| p.has_tag_name((ns, "t")))
            && !n.text().unwrap_or_default().trim_ascii().is_empty()
        {
            return Err(Error::InvalidXml);
        } else if n.is_pi() {
            return Err(Error::Unsupported);
        }
    }
    let math = match root.tag_name().name() {
        "oMath" => root,
        "oMathPara" => {
            let mut fields = Fields::new(root)?;
            fields.optional("oMathParaPr")?.end()?;
            let math = fields.require("oMath")?;
            fields.end()?;
            math
        }
        _ => return Err(Error::Unsupported),
    };
    let mut reader = Reader {
        remaining: 65_536,
        sizes: Vec::new(),
        look,
    };
    let eq = reader.content(math, 1, false)?;
    validate(&eq, Error::InvalidXml)?;
    Ok((eq, reader.sizes, reader.look))
}

fn after_look<'a, 'i>(mut node: Option<Node<'a, 'i>>) -> Option<Node<'a, 'i>> {
    while node.is_some_and(is_look) {
        node = node?.next_sibling_element();
    }
    node
}

struct Fields<'a, 'i>(Option<Node<'a, 'i>>);

impl<'a, 'i> Fields<'a, 'i> {
    fn new(parent: Node<'a, 'i>) -> Result<Self> {
        supported(parent.attributes().len() == 0)?;
        Ok(Self(after_look(parent.first_element_child())))
    }

    fn pop(&mut self) -> Option<Node<'a, 'i>> {
        let node = self.0?;
        self.0 = after_look(node.next_sibling_element());
        Some(node)
    }

    fn take(&mut self, name: &str) -> Option<Node<'a, 'i>> {
        if self.0?.tag_name().name() == name {
            self.pop()
        } else {
            None
        }
    }

    fn require(&mut self, name: &str) -> Result<Node<'a, 'i>> {
        self.take(name).ok_or(Error::InvalidXml)
    }

    fn optional(&mut self, name: &str) -> Result<Self> {
        match self.take(name) {
            Some(child) => Self::new(child),
            None => Ok(Self(None)),
        }
    }

    fn end(self) -> Result<()> {
        supported(self.0.is_none())
    }

    fn finish(mut self) -> Result<()> {
        self.optional("ctrlPr")?.end()?;
        self.end()
    }

    fn value(&mut self, name: &str, implied: Option<&'a str>) -> Result<Option<&'a str>> {
        let Some(node) = self.take(name) else {
            return Ok(None);
        };
        supported(node.first_element_child().is_none())?;
        if node.attributes().len() == 0 {
            return implied.map(Some).ok_or(Error::InvalidXml);
        }
        supported(node.attributes().len() == 1)?;
        let ns = node.tag_name().namespace().ok_or(Error::InvalidXml)?;
        let value = node.attribute((ns, "val")).ok_or(Error::InvalidXml)?;
        Ok(Some(value))
    }

    fn flag(&mut self, name: &str, default: bool) -> Result<bool> {
        let ns = self.0.and_then(|n| n.tag_name().namespace());
        match self.value(name, Some("1"))? {
            None => Ok(default),
            Some("1" | "true") => Ok(true),
            Some("0" | "false") => Ok(false),
            Some("on") if ns == Some(TRANSITIONAL) => Ok(true),
            Some("off") if ns == Some(TRANSITIONAL) => Ok(false),
            _ => Err(Error::InvalidXml),
        }
    }

    fn character(&mut self, name: &str, default: &'a str) -> Result<&'a str> {
        let value = self.value(name, None)?.unwrap_or(default);
        if value.chars().nth(1).is_some() {
            return Err(Error::InvalidXml);
        }
        Ok(value)
    }

    fn expect_default(&mut self, name: &str, default: &str) -> Result<()> {
        supported(self.value(name, None)?.is_none_or(|s| s == default))
    }
}

/// The style of a run, and whether that is all its settings say.
fn style(settings: Node<'_, '_>) -> Result<(Option<MathStyle>, bool)> {
    let mut props = Fields::new(settings)?;
    // Plain text inside of an equation has a font of its own, which we do not show.
    if props.flag("nor", false)? {
        return Ok((Some(MathStyle::Upright), false));
    }
    let roman = props.value("scr", None)?.is_none_or(|v| v == "roman");
    let (style, known) = match props.value("sty", None)? {
        None | Some("i") => (None, true),
        Some("p") => (Some(MathStyle::Upright), true),
        Some("b") => (Some(MathStyle::Bold), true),
        Some("bi") => (Some(MathStyle::BoldItalic), true),
        Some(_) => (None, false),
    };
    Ok((style, roman && known && props.0.is_none()))
}

fn run(mut fields: Fields<'_, '_>, style: Option<MathStyle>) -> Result<Equation> {
    let mut value = String::new();
    while let Some(t) = fields.take("t") {
        supported(t.first_element_child().is_none())?;
        if t.attributes().len() != 0 {
            supported(t.attributes().len() == 1)?;
            match t.attribute(SPACE) {
                Some("default" | "preserve") => {}
                Some(_) => return Err(Error::InvalidXml),
                None => return Err(Error::Unsupported),
            }
        }
        for part in t.children().filter(Node::is_text) {
            value.push_str(part.text().unwrap_or_default());
        }
    }
    fields.end()?;
    Ok(match style {
        Some(style) => Equation::Styled { style, text: value },
        None => Equation::Atom(value),
    })
}

fn matrix_columns(mut props: Fields<'_, '_>) -> Result<Option<usize>> {
    props.expect_default("baseJc", "center")?;
    supported(!props.flag("plcHide", false)?)?;
    for name in ["rSpRule", "cGpRule", "rSp", "cSp", "cGp"] {
        props.expect_default(name, "0")?;
    }
    let Some(columns) = props.take("mcs") else {
        props.finish()?;
        return Ok(None);
    };
    props.finish()?;
    let mut columns = Fields::new(columns)?;
    let mut count = 0usize;
    while let Some(column) = columns.take("mc") {
        let mut column = Fields::new(column)?;
        let mut style = column.optional("mcPr")?;
        column.end()?;
        let n = style
            .value("count", None)?
            .unwrap_or("1")
            .parse::<u8>()
            .map_err(|_| Error::InvalidXml)?;
        if n == 0 {
            return Err(Error::InvalidXml);
        }
        count = count.checked_add(n.into()).ok_or(Error::Limit)?;
        style.expect_default("mcJc", "center")?;
        style.end()?;
    }
    columns.end()?;
    if count == 0 {
        return Err(Error::InvalidXml);
    }
    Ok(Some(count))
}

struct Reader<'a, 'i> {
    remaining: usize,
    sizes: StatedSizes<'a>,
    look: Option<Node<'a, 'i>>,
}

impl<'a, 'i> Reader<'a, 'i> {
    fn enter(&mut self, depth: usize) -> Result<()> {
        if depth > 64 {
            return Err(Error::Limit);
        }
        self.remaining = self.remaining.checked_sub(1).ok_or(Error::Limit)?;
        Ok(())
    }

    fn content(&mut self, node: Node<'a, 'i>, depth: usize, grouped: bool) -> Result<Equation> {
        let mut fields = Fields::new(node)?;
        let argument = node.tag_name().name() != "oMath";
        if argument {
            fields.optional("argPr")?.end()?;
        }
        if !grouped
            && let Some(first) = fields.0
            && first.tag_name().name() != "ctrlPr"
            && first
                .next_sibling_element()
                .is_none_or(|n| argument && n.tag_name().name() == "ctrlPr")
        {
            fields.pop();
            fields.finish()?;
            return self.item(first, depth);
        }
        self.enter(depth)?;
        self.sizes.push(None);
        let mut row = Vec::new();
        while let Some(next) = fields.pop() {
            if argument && next.tag_name().name() == "ctrlPr" {
                Fields::new(next)?.end()?;
                fields.end()?;
                break;
            }
            row.push(self.item(next, depth + 1)?);
        }
        Ok(Equation::Row(row))
    }

    fn argument(
        &mut self,
        fields: &mut Fields<'a, 'i>,
        name: &str,
        depth: usize,
    ) -> Result<Box<Equation>> {
        Ok(Box::new(self.content(
            fields.require(name)?,
            depth + 1,
            false,
        )?))
    }

    fn optional_argument(
        &mut self,
        fields: &mut Fields<'a, 'i>,
        name: &str,
        depth: usize,
        hidden: bool,
    ) -> Result<Option<Box<Equation>>> {
        if hidden {
            let mut empty = Fields::new(fields.require(name)?)?;
            empty.optional("argPr")?.end()?;
            empty.finish()?;
            Ok(None)
        } else {
            self.argument(fields, name, depth).map(Some)
        }
    }

    fn matrix(&mut self, fields: &mut Fields<'a, 'i>, depth: usize) -> Result<Equation> {
        let columns = matrix_columns(fields.optional("mPr")?)?;
        let mut rows = Vec::new();
        while let Some(row) = fields.take("mr") {
            let mut row = Fields::new(row)?;
            let mut cells = Vec::new();
            while let Some(cell) = row.take("e") {
                cells.push(self.content(cell, depth + 1, false)?);
            }
            row.end()?;
            if cells.is_empty() || columns.is_some_and(|count| count != cells.len()) {
                return Err(Error::InvalidXml);
            }
            rows.push(cells);
        }
        Ok(Equation::Matrix(rows))
    }

    fn nary(&mut self, fields: &mut Fields<'a, 'i>, depth: usize) -> Result<Equation> {
        let mut props = fields.optional("naryPr")?;
        let (operator, limits) = match props.character("chr", "∫")? {
            "∫" => (MathOperator::Integral, "subSup"),
            "∑" => (MathOperator::Sum, "undOvr"),
            _ => return Err(Error::Unsupported),
        };
        props.expect_default("limLoc", limits)?;
        supported(!props.flag("grow", false)?)?;
        let lower = props.flag("subHide", false)?;
        let upper = props.flag("supHide", false)?;
        props.finish()?;
        Ok(Equation::Nary {
            operator,
            lower: self.optional_argument(fields, "sub", depth, lower)?,
            upper: self.optional_argument(fields, "sup", depth, upper)?,
            body: self.argument(fields, "e", depth)?,
        })
    }

    fn item(&mut self, node: Node<'a, 'i>, depth: usize) -> Result<Equation> {
        let mut fields = Fields::new(node)?;
        let name = node.tag_name().name();
        if name == "box" {
            fields.optional("boxPr")?.finish()?;
            let body = fields.require("e")?;
            fields.end()?;
            return self.content(body, depth, true);
        }
        self.enter(depth)?;
        self.sizes.push(stated(node));
        let eq = match name {
            "r" => {
                let mut kind = None;
                if let Some(settings) = fields.take("rPr") {
                    let (style, known) = style(settings)?;
                    kind = style;
                    if !known {
                        self.look = self.look.or(Some(settings));
                    }
                }
                return run(fields, kind);
            }
            "f" => {
                let mut props = fields.optional("fPr")?;
                props.expect_default("type", "bar")?;
                props.finish()?;
                Equation::Fraction {
                    numerator: self.argument(&mut fields, "num", depth)?,
                    denominator: self.argument(&mut fields, "den", depth)?,
                }
            }
            "rad" => {
                let mut props = fields.optional("radPr")?;
                let hidden = props.flag("degHide", false)?;
                props.finish()?;
                Equation::Radical {
                    degree: self.optional_argument(&mut fields, "deg", depth, hidden)?,
                    radicand: self.argument(&mut fields, "e", depth)?,
                }
            }
            "sSup" => {
                fields.optional("sSupPr")?.finish()?;
                Equation::Power {
                    base: self.argument(&mut fields, "e", depth)?,
                    exponent: self.argument(&mut fields, "sup", depth)?,
                }
            }
            "sSub" => {
                fields.optional("sSubPr")?.finish()?;
                Equation::Subscript {
                    base: self.argument(&mut fields, "e", depth)?,
                    subscript: self.argument(&mut fields, "sub", depth)?,
                }
            }
            "sSubSup" => {
                let mut props = fields.optional("sSubSupPr")?;
                supported(!props.flag("alnScr", false)?)?;
                props.finish()?;
                Equation::Scripts {
                    base: self.argument(&mut fields, "e", depth)?,
                    subscript: self.argument(&mut fields, "sub", depth)?,
                    superscript: self.argument(&mut fields, "sup", depth)?,
                }
            }
            "d" => {
                let mut props = fields.optional("dPr")?;
                let open = props.character("begChr", "(")?.to_owned();
                let close = props.character("endChr", ")")?.to_owned();
                supported(props.flag("grow", true)?)?;
                props.expect_default("shp", "centered")?;
                props.finish()?;
                Equation::Delimiter {
                    open,
                    close,
                    body: self.argument(&mut fields, "e", depth)?,
                }
            }
            "nary" => self.nary(&mut fields, depth)?,
            "m" => self.matrix(&mut fields, depth)?,
            _ => return Err(Error::Unsupported),
        };
        fields.end()?;
        Ok(eq)
    }
}

pub fn write_omml(eq: &Equation, conformance: Conformance) -> Result<String> {
    validate(eq, Error::Unrepresentable)?;
    let ns = omml_namespace(conformance);
    let mut out = format!(r#"<m:oMath xmlns:m="{ns}">"#);
    write_content(&mut out, eq)?;
    out.push_str("</m:oMath>");
    if out.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    crate::xml::check_depth(&out)?;
    Ok(out)
}

fn write_content(out: &mut String, eq: &Equation) -> Result<()> {
    // A plain box preserves explicit subgroups and single-child rows.
    if let Equation::Row(items) = eq
        && items.len() != 1
    {
        for item in items {
            write_item(out, item)?;
        }
        Ok(())
    } else {
        write_item(out, eq)
    }
}

fn argument(out: &mut String, name: &str, value: &Equation) -> Result<()> {
    out.push_str(&format!("<m:{name}>"));
    write_content(out, value)?;
    out.push_str(&format!("</m:{name}>"));
    Ok(())
}

fn optional_argument(out: &mut String, name: &str, value: Option<&Equation>) -> Result<()> {
    if let Some(value) = value {
        argument(out, name, value)?;
    } else {
        out.push_str(&format!("<m:{name}/>"));
    }
    Ok(())
}

fn delimiter(value: &str) -> Result<String> {
    if value.chars().nth(1).is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(escape(value)?.replace('\n', "&#10;").replace('\t', "&#9;"))
}

fn write_item(out: &mut String, eq: &Equation) -> Result<()> {
    match eq {
        Equation::Atom(text) | Equation::Styled { text, .. } => {
            let escaped = escape(text)?;
            out.push_str("<m:r>");
            if let Equation::Styled { style, .. } = eq {
                let value = match style {
                    MathStyle::Upright => "p",
                    MathStyle::Bold => "b",
                    MathStyle::BoldItalic => "bi",
                };
                out.push_str(&format!(r#"<m:rPr><m:sty m:val="{value}"/></m:rPr>"#));
            }
            if text.trim_ascii() != text {
                out.push_str(r#"<m:t xml:space="preserve">"#);
            } else {
                out.push_str("<m:t>");
            }
            if escaped.len() > MAX_EXPANDED_BYTES.saturating_sub(out.len()) {
                return Err(Error::Limit);
            }
            out.push_str(&escaped);
            out.push_str("</m:t></m:r>");
        }
        Equation::Row(items) => {
            out.push_str("<m:box><m:e>");
            for item in items {
                write_item(out, item)?;
            }
            out.push_str("</m:e></m:box>");
        }
        Equation::Fraction {
            numerator,
            denominator,
        } => {
            out.push_str("<m:f>");
            argument(out, "num", numerator)?;
            argument(out, "den", denominator)?;
            out.push_str("</m:f>");
        }
        Equation::Power { base, exponent } => {
            out.push_str("<m:sSup>");
            argument(out, "e", base)?;
            argument(out, "sup", exponent)?;
            out.push_str("</m:sSup>");
        }
        Equation::Radical { degree, radicand } => {
            out.push_str("<m:rad>");
            if degree.is_none() {
                out.push_str(r#"<m:radPr><m:degHide m:val="1"/></m:radPr>"#);
            }
            optional_argument(out, "deg", degree.as_deref())?;
            argument(out, "e", radicand)?;
            out.push_str("</m:rad>");
        }
        Equation::Subscript { base, subscript } => {
            out.push_str("<m:sSub>");
            argument(out, "e", base)?;
            argument(out, "sub", subscript)?;
            out.push_str("</m:sSub>");
        }
        Equation::Scripts {
            base,
            subscript,
            superscript,
        } => {
            out.push_str("<m:sSubSup>");
            argument(out, "e", base)?;
            argument(out, "sub", subscript)?;
            argument(out, "sup", superscript)?;
            out.push_str("</m:sSubSup>");
        }
        Equation::Matrix(rows) => {
            out.push_str("<m:m>");
            for row in rows {
                out.push_str("<m:mr>");
                for cell in row {
                    argument(out, "e", cell)?;
                }
                out.push_str("</m:mr>");
            }
            out.push_str("</m:m>");
        }
        Equation::Nary {
            operator,
            lower,
            upper,
            body,
        } => {
            let (symbol, location) = match operator {
                MathOperator::Integral => ("∫", "subSup"),
                MathOperator::Sum => ("∑", "undOvr"),
            };
            out.push_str(&format!(
                r#"<m:nary><m:naryPr><m:chr m:val="{symbol}"/><m:limLoc m:val="{location}"/>"#
            ));
            if lower.is_none() {
                out.push_str(r#"<m:subHide m:val="1"/>"#);
            }
            if upper.is_none() {
                out.push_str(r#"<m:supHide m:val="1"/>"#);
            }
            out.push_str("</m:naryPr>");
            optional_argument(out, "sub", lower.as_deref())?;
            optional_argument(out, "sup", upper.as_deref())?;
            argument(out, "e", body)?;
            out.push_str("</m:nary>");
        }
        Equation::Delimiter { open, close, body } => {
            let open = delimiter(open)?;
            let close = delimiter(close)?;
            out.push_str(&format!(
                r#"<m:d><m:dPr><m:begChr m:val="{open}"/><m:endChr m:val="{close}"/><m:grow m:val="1"/></m:dPr>"#
            ));
            argument(out, "e", body)?;
            out.push_str("</m:d>");
        }
    }
    if out.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    Ok(())
}
