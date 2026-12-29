use std::cmp::Reverse;
use std::ops::Range;

use roxmltree::Node;

use crate::xml::{self, Edits};
use crate::{Conformance, Error, Result, sheet};

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const WORD_EXT: &str = "http://schemas.microsoft.com/office/word/2006/wordml";
const EXCEL_VML: &str = "urn:schemas-microsoft-com:office:excel";
const EXCEL_EXT: &str = "http://schemas.microsoft.com/office/excel/2006/main";
const EXCEL_MACROS: &str = "http://schemas.microsoft.com/office/excel/2008/2/main";
const NAME_EXTENSION: &str = "{8193D73E-4604-4355-AFF4-8A2333D13BE4}";
const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];

type Cuts = Vec<Range<usize>>;

pub(crate) fn clean(source: &str) -> Result<Option<String>> {
    let mut cuts = scan(source)?;
    if cuts.is_empty() {
        return Ok(None);
    }
    // A field delimiter may contain form properties with their own triggers.
    cuts.sort_unstable_by_key(|r| (r.start, Reverse(r.end)));
    let mut edits = Edits::default();
    let mut end = 0;
    for span in cuts {
        if span.end > end {
            end = span.end;
            edits.replace(span, String::new());
        }
    }
    let output = edits.apply(source)?;
    if !scan(&output)?.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(Some(output))
}

fn scan(source: &str) -> Result<Cuts> {
    let doc = xml::parse(source)?;
    let mut cuts = Cuts::new();
    let mut fields = Fields::default();
    // Even branches which this reader never displays must be clean.
    for node in doc.descendants().filter(Node::is_element) {
        let tag = node.tag_name();
        let ns = tag.namespace().unwrap_or_default();
        let name = tag.name();
        let word = CLASSES.iter().any(|c| ns == c.word());
        let sheet = CLASSES.iter().any(|c| ns == c.sheet());
        if ns == MC && matches!(name, "Choice" | "Fallback") {
            fields.enter(node)?;
        }
        if word {
            fields.visit(node, ns, &mut cuts)?;
        }
        if (word && matches!(name, "entryMacro" | "exitMacro"))
            || (ns == WORD_EXT && matches!(name, "macro" | "wll"))
            || (ns == EXCEL_VML && name == "FmlaMacro")
            || (sheet && name == "definedName" && macro_name(node)?)
            || (sheet && name == "ext" && macro_extension(node))
            || (ns == EXCEL_MACROS && matches!(name, "definedNames" | "definedName"))
        {
            cuts.push(node.range());
            continue;
        }
        if (sheet
            && matches!(
                name,
                "f" | "formula"
                    | "formula1"
                    | "formula2"
                    | "oldFormula"
                    | "definedName"
                    | "calculatedColumnFormula"
                    | "totalsRowFormula"
            ))
            || (ns == EXCEL_EXT && name == "f")
        {
            let mut formula = String::new();
            append_text(node, &mut formula)?;
            check_formula(&sheet::decode_name(&formula)?)?;
        }
        if matches!(
            name,
            "entryMacro"
                | "exitMacro"
                | "macro"
                | "FmlaMacro"
                | "vbaProject"
                | "vbaSuppData"
                | "macrosheet"
                | "customUI"
        ) || (ns == WORD_EXT && matches!(name, "docEvents" | "mcds" | "mcd"))
        {
            return Err(Error::Unrepresentable);
        }
        for attr in node.attributes() {
            match attr.name() {
                "formula" | "refersTo" if sheet => {
                    check_formula(&sheet::decode_name(attr.value())?)?
                }
                "macro" if attr.namespace().is_none() && (sheet || drawing(ns)) => {
                    cuts.push(attr.range());
                }
                "codeName"
                    if sheet
                        && attr.namespace().is_none()
                        && matches!(name, "workbookPr" | "sheetPr") =>
                {
                    cuts.push(attr.range());
                }
                "action" | "href" if macro_action(attr.value())? => {
                    if attr.name() != "action"
                        || !matches!(name, "hlinkClick" | "hlinkHover" | "hlinkMouseOver")
                        || !drawing(ns)
                        || attr.namespace().is_some()
                    {
                        return Err(Error::Unrepresentable);
                    }
                    cuts.push(node.range());
                }
                "macro" | "macroName" | "entryMacro" | "exitMacro" | "FmlaMacro" | "onAction" => {
                    return Err(Error::Unrepresentable);
                }
                _ => {}
            }
        }
    }
    if !fields.stack.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(cuts)
}

fn drawing(ns: &str) -> bool {
    CLASSES
        .iter()
        .any(|c| ns == c.drawing() || ns == c.presentation())
        || matches!(
            ns,
            "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing"
                | "http://purl.oclc.org/ooxml/drawingml/chartDrawing"
                | "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
                | "http://schemas.openxmlformats.org/drawingml/2006/chartDrawing"
                | "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"
        )
}

fn macro_action(value: &str) -> Result<bool> {
    let target = value.split(['?', '#']).next().unwrap_or_default().trim();
    let mut bytes = Vec::new();
    let decoded = if target.contains('%') {
        xml::decode_uri(target, &mut bytes).map_err(|_| Error::Unrepresentable)?;
        std::str::from_utf8(&bytes).map_err(|_| Error::Unrepresentable)?
    } else {
        target
    };
    let target = decoded.split(['?', '#']).next().unwrap_or_default().trim();
    let Some((scheme, action)) = target.split_once(':') else {
        return Ok(false);
    };
    match scheme.trim().to_ascii_lowercase().as_str() {
        "ppaction" if action.eq_ignore_ascii_case("//macro") => Ok(true),
        "ppaction" if action.to_ascii_lowercase().contains("macro") => Err(Error::Unrepresentable),
        "macro"
        | "script"
        | "vbscript"
        | "javascript"
        | "vnd.sun.star.script"
        | "vnd.sun.star.basic" => Err(Error::Unrepresentable),
        _ => Ok(false),
    }
}

fn macro_extension(node: Node<'_, '_>) -> bool {
    node.attribute("uri")
        .is_some_and(|uri| uri.eq_ignore_ascii_case(NAME_EXTENSION))
}

fn macro_name(node: Node<'_, '_>) -> Result<bool> {
    for flag in ["vbProcedure", "xlm"] {
        match node.attribute(flag).map(str::trim) {
            Some("true" | "1") => return Ok(true),
            Some("false" | "0") | None => {}
            _ => return Err(Error::Unrepresentable),
        }
    }
    if node.attribute("shortcutKey").is_some_and(|s| !s.is_empty()) {
        return Ok(true);
    }
    let name = sheet::decode_name(node.attribute("name").ok_or(Error::InvalidXml)?)?;
    let name = name.trim().to_ascii_lowercase();
    let name = name.strip_prefix("_xlnm.").unwrap_or(&name);
    Ok(matches!(
        name,
        "auto_open" | "auto_close" | "auto_activate" | "auto_deactivate"
    ))
}

fn append_text(node: Node<'_, '_>, text: &mut String) -> Result<()> {
    for child in node.children() {
        if child.is_element() {
            return Err(Error::InvalidXml);
        }
        if child.is_text() {
            text.push_str(child.text().ok_or(Error::InvalidXml)?);
        }
    }
    Ok(())
}

pub(crate) fn check_formula(expression: &str) -> Result<()> {
    let mut quote = None;
    for (index, ch) in expression.char_indices() {
        if let Some(mark) = quote {
            if mark == ch {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '\'') {
            quote = Some(ch);
            continue;
        }
        if ch != '(' {
            continue;
        }
        let head = expression[..index].trim_end();
        let function = head
            .rsplit(|c: char| c.is_whitespace() || "+-*/^&=<>:,;({@".contains(c))
            .next()
            .unwrap_or_default();
        if function.is_empty() {
            continue;
        }
        let upper = function.to_ascii_uppercase();
        let name = upper
            .strip_prefix("_XLFN._XLWS.")
            .or_else(|| upper.strip_prefix("_XLFN."))
            .unwrap_or(&upper);
        // MS-XLSX §2.2.2 permits any name reference as a UDF. Recognize PRD §7.2 and sheet::formula calls.
        if !matches!(
            name,
            "SUM"
                | "AVERAGE"
                | "COUNT"
                | "MIN"
                | "MAX"
                | "SUMIF"
                | "SUMIFS"
                | "COUNTIF"
                | "COUNTIFS"
                | "SUMPRODUCT"
                | "SUBTOTAL"
                | "AGGREGATE"
                | "IF"
                | "IFS"
                | "IFERROR"
                | "ROUND"
                | "INDEX"
                | "MATCH"
                | "VLOOKUP"
                | "XLOOKUP"
                | "XMATCH"
                | "OFFSET"
                | "INDIRECT"
                | "FILTER"
                | "SORT"
                | "UNIQUE"
                | "SEQUENCE"
                | "LET"
                | "LAMBDA"
                | "NPV"
                | "IRR"
                | "XIRR"
                | "PMT"
        ) {
            return Err(Error::Unrepresentable);
        }
    }
    if quote.is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn macro_button(instruction: &str) -> Result<bool> {
    let mut parts = instruction
        .trim_start()
        .splitn(2, |c: char| c.is_whitespace() || c == '\\');
    let command = parts.next().unwrap_or_default();
    if command.eq_ignore_ascii_case("HYPERLINK") {
        let argument = parts.next().unwrap_or_default().trim_start();
        let target = if let Some(quoted) = argument.strip_prefix('"') {
            quoted.split('"').next().unwrap_or_default()
        } else {
            argument.split_whitespace().next().unwrap_or_default()
        };
        if macro_action(target)? {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(command.eq_ignore_ascii_case("MACROBUTTON"))
}

fn unwrap_field(node: Node<'_, '_>, w: &str, cuts: &mut Cuts) -> Result<()> {
    let span = node.range();
    let Some(first) = node.first_child() else {
        cuts.push(span);
        return Ok(());
    };
    let parent = node.parent_element().ok_or(Error::Unrepresentable)?;
    if node
        .namespaces()
        .any(|n| parent.lookup_namespace_uri(n.name()) != Some(n.uri()))
        || node.attributes().any(|a| {
            matches!(
                a.namespace(),
                Some(MC | "http://www.w3.org/XML/1998/namespace")
            )
        })
    {
        return Err(Error::Unrepresentable);
    }
    let content = &node.document().input_text()[span.clone()];
    let close = content.rfind("</").ok_or(Error::InvalidXml)?;
    cuts.push(span.start..first.range().start);
    cuts.push(span.start + close..span.end);
    for child in node.children().filter(|n| n.has_tag_name((w, "fldData"))) {
        cuts.push(child.range());
    }
    Ok(())
}

#[derive(Default)]
struct Fields {
    stack: Vec<Field>,
    scopes: Vec<(usize, usize)>,
}

struct Field {
    instruction: String,
    marks: Cuts,
    separated: bool,
    deleted: Option<bool>,
    strict: bool,
}

impl Fields {
    fn depth(&mut self, node: Node<'_, '_>) -> Result<usize> {
        while let Some(&(end, depth)) = self.scopes.last() {
            if end > node.range().start {
                return Ok(depth);
            }
            if self.stack.len() != depth {
                return Err(Error::Unrepresentable);
            }
            self.scopes.pop();
        }
        Ok(0)
    }

    fn enter(&mut self, node: Node<'_, '_>) -> Result<()> {
        self.depth(node)?;
        self.scopes.push((node.range().end, self.stack.len()));
        Ok(())
    }

    fn visit(&mut self, node: Node<'_, '_>, w: &str, cuts: &mut Cuts) -> Result<()> {
        let name = node.tag_name().name();
        match name {
            "fldSimple" => {
                self.enter(node)?;
                let instruction = node.attribute((w, "instr")).ok_or(Error::InvalidXml)?;
                if macro_button(instruction)? {
                    unwrap_field(node, w, cuts)?;
                }
                return Ok(());
            }
            "body" | "footnote" | "endnote" | "comment" | "docPartBody" | "txbxContent" | "del"
            | "ins" | "moveFrom" | "moveTo" => return self.enter(node),
            "fldChar" | "instrText" | "delInstrText" => {}
            _ => return Ok(()),
        }
        let depth = self.depth(node)?;
        let strict = w == Conformance::Strict.word();
        let marker = if name == "fldChar" {
            Some(
                node.attribute((w, "fldCharType"))
                    .ok_or(Error::InvalidXml)?,
            )
        } else {
            None
        };
        if marker == Some("begin") {
            self.stack.push(Field {
                instruction: String::new(),
                marks: vec![node.range()],
                separated: false,
                deleted: None,
                strict,
            });
            return Ok(());
        }
        let field = self.stack[depth..]
            .last_mut()
            .ok_or(Error::Unrepresentable)?;
        if strict != field.strict {
            return Err(Error::Unrepresentable);
        }
        match marker {
            Some("separate") if !field.separated => {
                field.separated = true;
                field.marks.push(node.range());
            }
            Some("end") => {
                let field = self.stack.pop().ok_or(Error::Unrepresentable)?;
                if macro_button(&field.instruction)? {
                    cuts.extend(field.marks);
                    cuts.push(node.range());
                }
            }
            None if !field.separated => {
                let deleted = name == "delInstrText";
                if field
                    .deleted
                    .replace(deleted)
                    .is_some_and(|old| old != deleted)
                {
                    return Err(Error::Unrepresentable);
                }
                append_text(node, &mut field.instruction)?;
                field.marks.push(node.range());
            }
            _ => return Err(Error::Unrepresentable),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
