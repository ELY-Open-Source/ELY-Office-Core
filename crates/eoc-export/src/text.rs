//! UTF-8 text of selected document pages, in the reading order used by the PDF tags.
use eoc_model::Version;

use crate::PrintJob;
use crate::sheet::Newline;
pub use crate::structure::TreeError as TextError;
use crate::structure::{
    Key, Node, Role, Tree,
    document::{LineTags, build},
};

const LIMIT: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextOptions {
    pub newline: Newline,
    pub bom: bool,
}

/// What plain text cannot carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextReport {
    pub version: Version,
    pub pages: usize,
    pub pictures: usize,
    /// Line breaks inside table cells that became spaces to keep one row per line.
    pub joined_breaks: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextFile {
    pub bytes: Vec<u8>,
    pub report: TextReport,
}

enum Kid {
    Text(String),
    Element(Node),
}

struct Walker<'a> {
    tree: &'a Tree,
    kids: Vec<Vec<(Key, Kid)>>,
    out: String,
    newline: &'static str,
    report: TextReport,
}

fn is_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{2028}' | '\u{2029}')
}

impl Walker<'_> {
    fn push(&mut self, value: &str) -> Result<(), TextError> {
        if self.out.len().saturating_add(value.len()) > LIMIT {
            return Err(TextError::Limit);
        }
        self.out
            .try_reserve(value.len())
            .map_err(|_| TextError::Limit)?;
        self.out.push_str(value);
        Ok(())
    }

    fn line(&mut self, value: &str) -> Result<(), TextError> {
        for (index, part) in value.split(is_break).enumerate() {
            if index > 0 {
                self.push(self.newline)?;
            }
            self.push(part)?;
        }
        self.push(self.newline)
    }

    fn elements(&self, node: Node) -> Vec<Node> {
        self.kids[node.0]
            .iter()
            .filter_map(|(_, kid)| match kid {
                Kid::Element(child) => Some(*child),
                Kid::Text(_) => None,
            })
            .collect()
    }

    /// Everything below one element on a single line. Blocks are separated by spaces.
    fn inline(&mut self, node: Node, out: &mut String) {
        let tree = self.tree;
        let element = tree.get(node);
        match element.role {
            Role::Figure => {
                self.report.pictures += 1;
                return;
            }
            Role::Formula => {
                out.push_str(element.alt.as_deref().unwrap_or_default());
                return;
            }
            _ => {}
        }
        for (_, kid) in std::mem::take(&mut self.kids[node.0]) {
            match kid {
                Kid::Text(text) => out.push_str(&text),
                Kid::Element(child) => {
                    let block = matches!(
                        tree.get(child).role,
                        Role::Paragraph | Role::Table | Role::Row | Role::Header | Role::Cell
                    );
                    if block && !out.is_empty() && !out.ends_with(char::is_whitespace) {
                        out.push(' ');
                    }
                    self.inline(child, out);
                }
            }
        }
    }

    fn row(&mut self, node: Node) -> Result<(), TextError> {
        let mut column = 0;
        for cell in self.elements(node) {
            let target = self.tree.get(cell).key.0;
            while column < target {
                self.push("\t")?;
                column += 1;
            }
            let mut value = String::new();
            for paragraph in self.elements(cell) {
                let mut text = String::new();
                self.inline(paragraph, &mut text);
                if !value.is_empty() && !text.is_empty() {
                    self.report.joined_breaks += 1;
                    value.push(' ');
                }
                let kept = text.trim_end_matches(is_break);
                self.report.joined_breaks += kept.matches(is_break).count();
                value.extend(
                    kept.chars()
                        .map(|c| if is_break(c) || c == '\t' { ' ' } else { c }),
                );
            }
            self.push(&value)?;
        }
        self.push(self.newline)
    }

    fn block(&mut self, node: Node, prefix: &str) -> Result<(), TextError> {
        match self.tree.get(node).role {
            Role::Figure => {
                self.report.pictures += 1;
                Ok(())
            }
            Role::Row => self.row(node),
            Role::Document | Role::Section | Role::List(_) | Role::Table => {
                for child in self.elements(node) {
                    self.block(child, "")?;
                }
                Ok(())
            }
            // The label opens the first line of its item or note.
            Role::Item | Role::Note | Role::Body => {
                let mut label = prefix.to_owned();
                for child in self.elements(node) {
                    if self.tree.get(child).role == Role::Label {
                        self.inline(child, &mut label);
                    } else {
                        self.block(child, &std::mem::take(&mut label))?;
                    }
                }
                Ok(())
            }
            _ => {
                let mut value = prefix.to_owned();
                self.inline(node, &mut value);
                self.line(&value)
            }
        }
    }
}

impl PrintJob<'_> {
    /// Running headers and repeated table headings are page furniture and are left out.
    pub fn text(
        &self,
        options: &TextOptions,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<TextFile, TextError> {
        let tagged = build(self.snapshot.model(), &self.pages, None, cancelled)?;
        let elements = tagged.tree.elements();
        let mut kids: Vec<Vec<(Key, Kid)>> = Vec::new();
        kids.resize_with(elements.len(), Vec::new);
        for (page, tags) in self.pages.iter().zip(&tagged.pages) {
            for (line, role) in page.lines.iter().zip(&tags.lines) {
                let LineTags::Content(segments) = role else {
                    continue;
                };
                let clusters = &line.line.clusters;
                for segment in segments {
                    let bytes = clusters[segment.clusters.start].bytes.start
                        ..clusters[segment.clusters.end - 1].bytes.end;
                    let text = Kid::Text(line.text[bytes].to_owned());
                    kids[segment.node.0].push((segment.key, text));
                }
            }
        }
        for (index, element) in elements.iter().enumerate().skip(1) {
            kids[element.parent.0].push((element.key, Kid::Element(Node(index))));
        }
        for siblings in &mut kids {
            siblings.sort_by_key(|(key, _)| *key);
        }
        let mut walker = Walker {
            tree: &tagged.tree,
            kids,
            out: String::new(),
            newline: options.newline.as_str(),
            report: TextReport {
                version: self.snapshot.version(),
                pages: self.pages.len(),
                pictures: 0,
                joined_breaks: 0,
            },
        };
        if options.bom {
            walker.push("\u{feff}")?;
        }
        walker.block(Tree::ROOT, "")?;
        if cancelled() {
            return Err(TextError::Cancelled);
        }
        Ok(TextFile {
            bytes: walker.out.into_bytes(),
            report: walker.report,
        })
    }
}
