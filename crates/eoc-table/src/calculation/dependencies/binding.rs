use super::*;
use eoc_model::{DefinedName, ObjectId, Tab};
use std::collections::HashSet;

// Keep the same traversal budget as evaluation, including recursive names.
const MAX_SOURCE: usize = 4 * 1024 * 1024;
const MAX_WORK: usize = 1_048_576;

#[derive(Default, PartialEq)]
pub(in crate::calculation) struct Binding<'a> {
    pub areas: Vec<CellRange>,
    names: Vec<(ObjectId, &'a DefinedName)>,
    unresolved: Vec<(usize, bool)>,
    pub external: Vec<Option<&'a str>>,
    pub indirect: bool,
    pub visibility: Vec<(Option<CellRange>, bool)>,
    pub unknown_visibility: bool,
    pub uncertain: Option<Expansion>,
    /// All sheets in their order, for a formula that asks for their number.
    sheets: Vec<&'a str>,
}

impl<'a> Binding<'a> {
    pub fn read(model: &'a Model, at: Address, tree: &Formula) -> Self {
        let mut item = Self::default();
        item.collect(model, at, at.table, tree);
        if item.names.is_empty() {
            return item;
        }
        let mut remaining = MAX_SOURCE;
        let mut work = MAX_WORK.saturating_sub(tree.nodes().len());
        let mut seen = HashSet::new();
        let mut cursor = 0;
        while let Some(&(sheet, name)) = item.names.get(cursor) {
            if item.uncertain == Some(Expansion::NameLimit) {
                break;
            }
            cursor += 1;
            if !seen.insert((sheet, name.name.as_str())) {
                continue;
            }
            let Some(next) = remaining.checked_sub(name.formula.len()) else {
                item.uncertain = Some(Expansion::NameLimit);
                break;
            };
            remaining = next;
            let Ok(code) = formula::parse(&name.formula) else {
                item.uncertain = Some(Expansion::Syntax);
                continue;
            };
            let Some(next) = work.checked_sub(code.nodes().len()) else {
                item.uncertain = Some(Expansion::NameLimit);
                break;
            };
            work = next;
            item.collect(model, at, sheet, &code);
        }
        item
    }

    /// Only references to cells of this workbook, which no later edit can redirect.
    pub fn is_direct(&self) -> bool {
        self.names.is_empty()
            && self.unresolved.is_empty()
            && self.external.is_empty()
            && !self.indirect
            && self.visibility.is_empty()
            && self.uncertain.is_none()
            && self.sheets.is_empty()
    }

    fn collect(&mut self, model: &'a Model, at: Address, local: ObjectId, tree: &Formula) {
        use formula::Target;
        let names = model.defined_names().next().is_some();
        for index in 0..tree.references().len() {
            let reference = tree.bound_reference(index);
            if let Some(slot) = reference.workbook.as_deref() {
                self.external.push(model.workbook_link(slot));
                continue;
            }
            let Some(sheet) = resolve_sheet(model, local, &reference) else {
                self.unresolved.push((index, false));
                continue;
            };
            let address = Address { table: sheet, ..at };
            let start = self.areas.len();
            match &reference.target {
                Target::Name(name) => {
                    if names
                        && reference.end_sheet.is_none()
                        && let Ok(Some(definition)) = model.resolve_name(sheet, name)
                    {
                        self.names.push((sheet, definition));
                        continue;
                    }
                    self.areas
                        .extend(reference.structured_range(model, address));
                }
                Target::Structured(spec) => {
                    if let Some((owner, table)) = reference.structured_source(model, address) {
                        if let Some(area) = spec.area(table, owner, Some(at)) {
                            self.areas.push(area);
                        } else {
                            self.unresolved.push((index, true));
                            continue;
                        }
                    }
                }
                Target::Cells { .. } => {
                    if let Some(end) = &reference.end_sheet {
                        let order = model.order();
                        let pos = |id| order.iter().position(|&key| key == id);
                        if let (Some(first), Some(last)) =
                            (pos(sheet), model.sheet_by_name(end).and_then(pos))
                        {
                            for &id in &order[first.min(last)..=first.max(last)] {
                                if model.sheet(id).is_some() {
                                    if self.areas.len() >= MAX_WORK {
                                        self.uncertain = Some(Expansion::NameLimit);
                                        return;
                                    }
                                    self.areas.extend(reference.range(id));
                                }
                            }
                        }
                    } else {
                        self.areas.extend(reference.range(sheet));
                    }
                }
            }
            if start == self.areas.len() {
                self.unresolved.push((index, false));
            }
            if self.areas.len() > MAX_WORK {
                self.uncertain = Some(Expansion::NameLimit);
                return;
            }
        }
        for node in tree.nodes() {
            if matches!(
                node.kind,
                ExpressionKind::Binary {
                    operator: formula::Binary::Range,
                    ..
                }
            ) {
                // A constructed range can include cells between two calculated endpoints.
                self.uncertain = Some(Expansion::DynamicRange);
            }
            let ExpressionKind::Call { name, arguments } = &node.kind else {
                continue;
            };
            if names && let Ok(Some(definition)) = model.resolve_name(local, name) {
                self.names.push((local, definition));
            }
            let function = eval::function_name(name);
            match function.as_str() {
                "INDIRECT" => {
                    // A literal A1 operand can be bound exactly without executing the formula.
                    if let [arg] = arguments.as_slice()
                        && let ExpressionKind::Text(text) = &tree.nodes()[*arg].kind
                        && !text.starts_with('=')
                        && let Ok(literal) = formula::parse(text)
                        && matches!(
                            literal.nodes()[literal.root()].kind,
                            ExpressionKind::Reference(_)
                        )
                    {
                        self.collect(model, at, local, &literal);
                    } else {
                        self.indirect = true;
                    }
                }
                "SHEET" | "SHEETS" if self.sheets.is_empty() => {
                    self.sheets.extend(model.tabs().filter_map(|tab| match tab {
                        Tab::Sheet(id) => model.sheet(id).map(|sheet| sheet.name.as_str()),
                        Tab::Other(tab) => Some(tab.name.as_str()),
                    }));
                }
                "SUBTOTAL" | "AGGREGATE" => {
                    let aggregate = function == "AGGREGATE";
                    let code = arguments.get(usize::from(aggregate)).and_then(|&arg| {
                        let node = &tree.nodes()[arg];
                        let source = tree.source().get(node.bytes.clone())?;
                        source.parse::<u32>().ok()
                    });
                    let mode = code.map(|n| if aggregate { n & 1 != 0 } else { n > 100 });
                    self.unknown_visibility |= mode.is_none();
                    for &arg in arguments.iter().skip(if aggregate { 2 } else { 1 }) {
                        let area = match tree.nodes()[arg].kind {
                            ExpressionKind::Reference(index) => {
                                let reference = tree.bound_reference(index);
                                resolve_sheet(model, local, &reference)
                                    .and_then(|id| reference.range(id))
                            }
                            _ => None,
                        };
                        if mode.is_none_or(|v| v) {
                            self.visibility.push((area, true));
                        }
                        if mode.is_none_or(|v| !v) {
                            self.visibility.push((area, false));
                        }
                    }
                }
                "SUMIF" | "AVERAGEIF" if arguments.len() == 3 => {
                    let direct = |arg: usize| {
                        let ExpressionKind::Reference(index) = tree.nodes()[arguments[arg]].kind
                        else {
                            return None;
                        };
                        let reference = tree.bound_reference(index);
                        let sheet = resolve_sheet(model, local, &reference)?;
                        reference.range(sheet)
                    };
                    if let (Some(input), Some(result)) = (direct(0), direct(2)) {
                        self.areas.push(CellRange {
                            row_count: input.row_count,
                            column_count: input.column_count,
                            ..result
                        });
                    } else if !matches!(tree.nodes()[arguments[2]].kind, ExpressionKind::Missing) {
                        self.uncertain = Some(Expansion::DynamicRange);
                    }
                }
                _ => {}
            }
        }
    }
}

fn resolve_sheet(
    model: &Model,
    local: ObjectId,
    reference: &formula::Reference,
) -> Option<ObjectId> {
    reference
        .sheet
        .as_deref()
        .map_or(Some(local), |name| model.sheet_by_name(name))
}
