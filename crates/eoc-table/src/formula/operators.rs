//! Excel stores explicit @ and # as functions. OpenFormula §5.7 permits prefixed extensions.
use std::collections::BTreeMap;

use super::lexer::Syntax;
use super::{Binary, ExpressionKind as Expr, Formula, Unary};

const SINGLE: &str = "_xlfn.SINGLE";
const ANCHOR: &str = "_xlfn.ANCHORARRAY";
const OPEN_SINGLE: &str = "COM.MICROSOFT.SINGLE";
const OPEN_ANCHOR: &str = "COM.MICROSOFT.ANCHORARRAY";

pub(super) fn alias(name: &str, syntax: Syntax) -> Option<Unary> {
    let (single, anchor) = match syntax {
        Syntax::A1 => (SINGLE, ANCHOR),
        Syntax::Open => (OPEN_SINGLE, OPEN_ANCHOR),
    };
    if name.eq_ignore_ascii_case(single) {
        Some(Unary::ImplicitIntersection)
    } else if name.eq_ignore_ascii_case(anchor) {
        Some(Unary::Spill)
    } else {
        None
    }
}

#[derive(Default)]
pub(super) struct Operators {
    before: BTreeMap<usize, String>,
    replace: BTreeMap<usize, &'static str>,
    close: BTreeMap<usize, usize>,
}

impl Operators {
    // Index the original token boundaries so that aliases, literal text and spaces stay distinct.
    pub fn collect(formula: &Formula, source: Syntax, target: Syntax) -> Self {
        let mut edits = Self::default();
        let bytes = formula.source().as_bytes();
        for node in formula.nodes().iter().rev() {
            let Expr::Unary { operator, operand } = node.kind else {
                continue;
            };
            let (excel, open) = match operator {
                Unary::ImplicitIntersection => (SINGLE, OPEN_SINGLE),
                Unary::Spill => (ANCHOR, OPEN_ANCHOR),
                _ => continue,
            };
            let child = &formula.nodes()[operand];
            let start = node.bytes.start;
            let end = node.bytes.end;
            let implicit = operator == Unary::ImplicitIntersection;
            if source == Syntax::Open {
                // The A1 translator already groups unions. Preserve any other necessary grouping.
                let group = match child.kind {
                    Expr::Binary {
                        operator: Binary::Union,
                        ..
                    } => false,
                    Expr::Binary { operator, .. } => !implicit || !operator.reference(),
                    Expr::Unary {
                        operator: Unary::Percent,
                        ..
                    } => implicit,
                    _ => false,
                };
                edits.replace.insert(start, if implicit { "@" } else { "" });
                if !group {
                    edits.replace.insert(start + open.len(), "");
                }
                edits.replace.insert(
                    end - 1,
                    match (group, implicit) {
                        (false, true) => "",
                        (false, false) => "#",
                        (true, true) => ")",
                        (true, false) => ")#",
                    },
                );
                continue;
            }
            let name = if target == Syntax::Open { open } else { excel };
            if implicit && bytes[start] == b'@' {
                edits.replace.insert(
                    start,
                    match target {
                        Syntax::A1 => "_xlfn.SINGLE(",
                        Syntax::Open => "COM.MICROSOFT.SINGLE(",
                    },
                );
                *edits.close.entry(end).or_default() += 1;
                if target == Syntax::A1
                    && matches!(
                        child.kind,
                        Expr::Binary {
                            operator: Binary::Union,
                            ..
                        }
                    )
                {
                    edits.before.entry(child.bytes.start).or_default().push('(');
                    *edits.close.entry(end).or_default() += 1;
                }
            } else if !implicit && bytes[end - 1] == b'#' {
                let prefix = edits.before.entry(start).or_default();
                prefix.push_str(name);
                prefix.push('(');
                edits.replace.insert(end - 1, ")");
            } else if target == Syntax::Open {
                edits.replace.insert(start, name);
            }
        }
        edits
    }

    pub fn changed(&self) -> bool {
        !self.replace.is_empty()
    }

    pub fn begin(&self, pos: usize, out: &mut String) -> Option<&'static str> {
        if let Some(prefix) = self.before.get(&pos) {
            out.push_str(prefix);
        }
        self.replace.get(&pos).copied()
    }

    pub fn end(&self, pos: usize, out: &mut String) {
        if let Some(&count) = self.close.get(&pos) {
            out.extend(std::iter::repeat_n(')', count));
        }
    }
}
