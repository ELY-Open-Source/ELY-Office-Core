use std::ops::Range;

use eoc_model::quota::{self, Quota};

use super::lexer::{Kind, Scan, Syntax, Token};
use super::{
    Binary, ErrorKind, Expression, ExpressionKind as Expr, Formula, MAX_ARGUMENTS, NodeId, Result,
    Unary, error,
};

#[derive(Clone, Copy)]
enum Operator {
    One(Unary),
    Two(Binary),
}

impl Operator {
    fn precedence(self) -> u8 {
        match self {
            Self::One(Unary::Spill) => 11,
            Self::Two(Binary::Range) => 10,
            Self::Two(Binary::Intersection) => 9,
            Self::Two(Binary::Union) => 8,
            Self::One(Unary::Minus | Unary::Plus | Unary::ImplicitIntersection) => 7,
            Self::One(Unary::Percent) => 6,
            Self::Two(Binary::Power) => 5,
            Self::Two(Binary::Multiply | Binary::Divide) => 4,
            Self::Two(Binary::Add | Binary::Subtract) => 3,
            Self::Two(Binary::Concat) => 2,
            Self::Two(_) => 1,
        }
    }
}

#[derive(Default)]
struct Tree {
    nodes: Vec<Expression>,
    references: Vec<bool>,
}

impl Tree {
    fn add(&mut self, bytes: Range<usize>, kind: Expr) -> NodeId {
        let reference = match &kind {
            Expr::Reference(_) | Expr::Call { .. } | Expr::Invoke { .. } => true,
            Expr::Error(code) => code == "#REF!",
            Expr::Group(index) => self.references[*index],
            Expr::Unary { operator, .. } => *operator == Unary::Spill,
            Expr::Binary { operator, .. } => operator.reference(),
            _ => false,
        };
        let id = self.nodes.len();
        self.nodes.push(Expression { bytes, kind });
        self.references.push(reference);
        id
    }

    fn value(&mut self, source: &str, token: &Token) -> Result<NodeId> {
        let text = &source[token.bytes.clone()];
        let value = match token.kind {
            Kind::Number => Expr::Number,
            Kind::Text => Expr::Text(text[1..text.len() - 1].replace("\"\"", "\"")),
            Kind::Boolean(b) => Expr::Boolean(b),
            Kind::Error => Expr::Error(text.rsplit_once('#').map_or_else(
                || text.to_ascii_uppercase(),
                |(_, code)| format!("#{}", code.trim_end_matches(']').to_ascii_uppercase()),
            )),
            Kind::Reference(id) => Expr::Reference(id),
            _ => return Err(error(ErrorKind::ExpectedExpression, token.bytes.clone())),
        };
        Ok(self.add(token.bytes.clone(), value))
    }

    fn array(&mut self, source: &str, scan: &Scan, at: &mut usize) -> Result<NodeId> {
        let pos = scan.tokens[*at].bytes.start;
        let mut items = Vec::new();
        let mut columns = None;
        let mut line_start = 0;
        loop {
            *at += 1;
            let next = |n: usize| {
                scan.tokens
                    .get(n)
                    .ok_or_else(|| error(ErrorKind::UnclosedGroup, scan.end..scan.end))
            };
            let token = next(*at)?;
            let item = match token.kind {
                Kind::Binary(sign @ (Binary::Add | Binary::Subtract)) => {
                    *at += 1;
                    let number = next(*at)?;
                    if number.kind != Kind::Number {
                        return Err(error(ErrorKind::InvalidArray, number.bytes.clone()));
                    }
                    let operand = self.value(source, number)?;
                    let operator = if sign == Binary::Add {
                        Unary::Plus
                    } else {
                        Unary::Minus
                    };
                    self.add(
                        token.bytes.start..number.bytes.end,
                        Expr::Unary { operator, operand },
                    )
                }
                Kind::Number | Kind::Boolean(_) | Kind::Text | Kind::Error => {
                    self.value(source, token)?
                }
                _ => return Err(error(ErrorKind::InvalidArray, token.bytes.clone())),
            };
            items.push(item);
            *at += 1;
            let close = next(*at)?;
            match close.kind {
                Kind::Separator => continue,
                Kind::EndRow | Kind::EndArray => {
                    let width = items.len() - line_start;
                    if columns.is_some_and(|n| n != width) {
                        return Err(error(ErrorKind::InvalidArray, close.bytes.clone()));
                    }
                    if close.kind == Kind::EndArray {
                        return Ok(self.add(
                            pos..close.bytes.end,
                            Expr::Array {
                                rows: items.len() / width,
                                columns: width,
                                items,
                            },
                        ));
                    }
                    columns = Some(width);
                    line_start = items.len();
                }
                _ => return Err(error(ErrorKind::InvalidArray, close.bytes.clone())),
            }
        }
    }
}

enum Container {
    Root,
    Group,
    Call(String),
    Invoke(NodeId),
}

struct Frame {
    start: usize,
    kind: Container,
    operands: Vec<NodeId>,
    operators: Vec<(Operator, Range<usize>)>,
    arguments: Vec<NodeId>,
    need_value: bool,
}

impl Frame {
    fn new(start: usize, kind: Container) -> Self {
        Self {
            start,
            kind,
            operands: Vec::new(),
            operators: Vec::new(),
            arguments: Vec::new(),
            need_value: true,
        }
    }

    fn call(&self) -> bool {
        matches!(self.kind, Container::Call(_) | Container::Invoke(_))
    }

    fn value(&mut self, value: NodeId) {
        self.operands.push(value);
        self.need_value = false;
    }

    fn reduce(&mut self, tree: &mut Tree, level: u8) -> Result<()> {
        while self
            .operators
            .last()
            .is_some_and(|(op, _)| op.precedence() >= level)
        {
            let (op, bytes) = self.operators.pop().unwrap();
            let right = self
                .operands
                .pop()
                .ok_or_else(|| error(ErrorKind::ExpectedExpression, bytes.clone()))?;
            let end = tree.nodes[right].bytes.end;
            let id = match op {
                Operator::One(operator) => {
                    if operator == Unary::Spill && !tree.references[right] {
                        return Err(error(ErrorKind::InvalidReference, bytes));
                    }
                    let operand = &tree.nodes[right].bytes;
                    let span = bytes.start.min(operand.start)..bytes.end.max(end);
                    tree.add(
                        span,
                        Expr::Unary {
                            operator,
                            operand: right,
                        },
                    )
                }
                Operator::Two(operator) => {
                    let left = self
                        .operands
                        .pop()
                        .ok_or_else(|| error(ErrorKind::ExpectedExpression, bytes.clone()))?;
                    if operator.reference() && !(tree.references[left] && tree.references[right]) {
                        return Err(error(ErrorKind::InvalidReference, bytes));
                    }
                    tree.add(
                        tree.nodes[left].bytes.start..end,
                        Expr::Binary {
                            operator,
                            left,
                            right,
                        },
                    )
                }
            };
            self.operands.push(id);
        }
        Ok(())
    }

    fn operator(&mut self, tree: &mut Tree, token: &Token) -> Result<()> {
        let op = match (self.need_value, token.kind) {
            (true, Kind::Binary(Binary::Add)) => Operator::One(Unary::Plus),
            (true, Kind::Binary(Binary::Subtract)) => Operator::One(Unary::Minus),
            (true, Kind::Implicit) => Operator::One(Unary::ImplicitIntersection),
            (true, _) => return Err(error(ErrorKind::ExpectedExpression, token.bytes.clone())),
            (false, Kind::Binary(operator)) => Operator::Two(operator),
            (false, Kind::Percent) => Operator::One(Unary::Percent),
            (false, Kind::Spill) => Operator::One(Unary::Spill),
            (false, _) => return Err(error(ErrorKind::ExpectedOperator, token.bytes.clone())),
        };
        if !self.need_value {
            self.reduce(tree, op.precedence())?;
        }
        self.operators.push((op, token.bytes.clone()));
        self.need_value = !matches!(token.kind, Kind::Percent | Kind::Spill);
        if !self.need_value {
            // A postfix operator is complete here. A tighter one after it must not take its operand.
            self.reduce(tree, op.precedence())?;
        }
        Ok(())
    }

    fn finish(&mut self, tree: &mut Tree, bytes: Range<usize>) -> Result<NodeId> {
        if self.need_value {
            if self.call() && self.operators.is_empty() && self.operands.is_empty() {
                return Ok(tree.add(bytes.start..bytes.start, Expr::Missing));
            }
            return Err(error(ErrorKind::ExpectedExpression, bytes));
        }
        self.reduce(tree, 0)?;
        self.need_value = true;
        self.operands
            .pop()
            .ok_or_else(|| error(ErrorKind::ExpectedExpression, bytes))
    }

    fn argument(&mut self, tree: &mut Tree, bytes: Range<usize>) -> Result<()> {
        if self.arguments.len() == MAX_ARGUMENTS {
            return Err(error(ErrorKind::TooManyArguments, bytes));
        }
        let argument = self.finish(tree, bytes)?;
        self.arguments.push(argument);
        Ok(())
    }

    fn close(mut self, tree: &mut Tree, bytes: Range<usize>, syntax: Syntax) -> Result<NodeId> {
        let span = self.start..bytes.end;
        if self.call()
            && !(self.arguments.is_empty() && self.operators.is_empty() && self.need_value)
        {
            self.argument(tree, bytes.clone())?;
        }
        let expr = match self.kind {
            Container::Root => return Err(error(ErrorKind::UnexpectedToken, bytes)),
            Container::Group => Expr::Group(self.finish(tree, bytes)?),
            Container::Call(name) => {
                if let Some(operator) = super::operators::alias(&name, syntax) {
                    let [operand] = self.arguments.as_slice() else {
                        return Err(error(ErrorKind::ExpectedExpression, span));
                    };
                    if matches!(tree.nodes[*operand].kind, Expr::Missing) {
                        return Err(error(ErrorKind::ExpectedExpression, span));
                    }
                    if operator == Unary::Spill && !tree.references[*operand] {
                        return Err(error(ErrorKind::InvalidReference, span));
                    }
                    Expr::Unary {
                        operator,
                        operand: *operand,
                    }
                } else {
                    Expr::Call {
                        name,
                        arguments: self.arguments,
                    }
                }
            }
            Container::Invoke(callee) => Expr::Invoke {
                callee,
                arguments: self.arguments,
            },
        };
        Ok(tree.add(span, expr))
    }
}

// Parentheses, calls and operators have explicit stacks, including for hostile or incomplete input.
pub(super) fn build(source: &str, scan: &mut Scan, syntax: Syntax) -> Result<Formula> {
    let mut tree = Tree::default();
    let mut parents = Vec::new();
    let mut frame = Frame::new(0, Container::Root);
    let mut functions = 0u64;
    let mut at = 0;
    while at < scan.tokens.len() {
        let token = scan.tokens[at].clone();
        match token.kind {
            Kind::Function | Kind::Open => {
                let mut start = token.bytes.start;
                let container = if token.kind == Kind::Function {
                    if !frame.need_value {
                        return Err(error(ErrorKind::ExpectedOperator, token.bytes));
                    }
                    at += 1;
                    Container::Call(source[token.bytes.clone()].to_owned())
                } else if frame.need_value {
                    Container::Group
                } else {
                    let callee = frame
                        .operands
                        .pop()
                        .ok_or_else(|| error(ErrorKind::ExpectedOperator, token.bytes.clone()))?;
                    if !tree.references[callee] {
                        return Err(error(ErrorKind::ExpectedOperator, token.bytes));
                    }
                    start = tree.nodes[callee].bytes.start;
                    Container::Invoke(callee)
                };
                parents.push(frame);
                frame = Frame::new(start, container);
                functions += u64::from(frame.call());
                if quota::admit(Quota::FormulaDepth, functions).is_err() {
                    return Err(error(ErrorKind::TooManyFunctions, token.bytes));
                }
            }
            Kind::Close => {
                functions -= u64::from(frame.call());
                let value = frame.close(&mut tree, token.bytes.clone(), syntax)?;
                frame = parents
                    .pop()
                    .ok_or_else(|| error(ErrorKind::UnexpectedToken, token.bytes))?;
                frame.value(value);
            }
            Kind::Separator if frame.call() => frame.argument(&mut tree, token.bytes)?,
            Kind::Separator => {
                let operator = &mut scan.tokens[at];
                operator.kind = Kind::Binary(Binary::Union);
                frame.operator(&mut tree, operator)?;
            }
            Kind::Binary(_) | Kind::Implicit | Kind::Spill | Kind::Percent => {
                frame.operator(&mut tree, &token)?;
            }
            Kind::EndArray | Kind::EndRow => {
                return Err(error(ErrorKind::UnexpectedToken, token.bytes));
            }
            _ if !frame.need_value => return Err(error(ErrorKind::ExpectedOperator, token.bytes)),
            Kind::Array => frame.value(tree.array(source, scan, &mut at)?),
            _ => frame.value(tree.value(source, &token)?),
        }
        at += 1;
    }
    if let Some(error) = scan.error.take() {
        return Err(error);
    }
    if !parents.is_empty() {
        return Err(error(ErrorKind::UnclosedGroup, scan.end..scan.end));
    }
    let root = frame.finish(&mut tree, scan.end..scan.end)?;
    super::stored::mark_columns(&tree.nodes, root, &mut scan.references);
    let formula = Formula {
        code: std::sync::Arc::new(super::Program {
            source: source.to_owned(),
            references: std::mem::take(&mut scan.references),
            nodes: tree.nodes,
            root,
            legacy_array: scan.legacy,
        }),
        offset: (0, 0),
    };
    super::storage::check_names(&formula)?;
    Ok(formula)
}
