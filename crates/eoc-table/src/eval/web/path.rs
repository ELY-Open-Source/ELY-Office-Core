//! XPath 1.0 expressions. Names, argument counts and types are checked before anything is selected.
use std::collections::HashMap;

/// Excel reads a path with a store of this size. Everything open at the same time takes a part of it.
const STORE: usize = 1020;
/// What a bracket takes, beside the step that it follows.
const BRACKET: usize = 11;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Nodes,
    Number,
    Text,
    Boolean,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Axis {
    Ancestor,
    AncestorOrSelf,
    Attribute,
    Child,
    Descendant,
    DescendantOrSelf,
    Following,
    FollowingSibling,
    Namespace,
    Parent,
    Preceding,
    PrecedingSibling,
    Itself,
}

impl Axis {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "ancestor" => Self::Ancestor,
            "ancestor-or-self" => Self::AncestorOrSelf,
            "attribute" => Self::Attribute,
            "child" => Self::Child,
            "descendant" => Self::Descendant,
            "descendant-or-self" => Self::DescendantOrSelf,
            "following" => Self::Following,
            "following-sibling" => Self::FollowingSibling,
            "namespace" => Self::Namespace,
            "parent" => Self::Parent,
            "preceding" => Self::Preceding,
            "preceding-sibling" => Self::PrecedingSibling,
            "self" => Self::Itself,
            _ => return None,
        })
    }
}

pub(super) enum Test {
    Any,
    Text,
    Comment,
    Instruction(Option<String>),
    /// Without a namespace or a local name, every one matches.
    Name {
        namespace: Option<String>,
        local: Option<String>,
    },
}

pub(super) struct Step {
    pub axis: Axis,
    pub test: Test,
    pub predicates: Vec<Expression>,
}

impl Step {
    fn any(axis: Axis) -> Self {
        Self {
            axis,
            test: Test::Any,
            predicates: Vec::new(),
        }
    }
}

pub(super) enum Start {
    Context,
    Root,
    Of(Box<Expression>, Vec<Expression>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operator {
    Or,
    And,
    Equal,
    Unequal,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
}

impl Operator {
    fn strength(self) -> u8 {
        match self {
            Self::Or => 1,
            Self::And => 2,
            Self::Equal | Self::Unequal => 3,
            Self::Less | Self::LessOrEqual | Self::Greater | Self::GreaterOrEqual => 4,
            Self::Add | Self::Subtract => 5,
            Self::Multiply | Self::Divide | Self::Remainder => 6,
        }
    }
}

pub(super) enum Expression {
    Path(Start, Vec<Step>),
    Union(Vec<Expression>),
    Binary(Operator, Box<Expression>, Box<Expression>),
    Negative(Box<Expression>),
    Number(f64),
    Text(String),
    Call(&'static str, Vec<Expression>),
}

/// Each function with its argument counts and the kind of its result, sorted by name.
const FUNCTIONS: [(&str, usize, usize, Kind); 27] = [
    ("boolean", 1, 1, Kind::Boolean),
    ("ceiling", 1, 1, Kind::Number),
    ("concat", 2, usize::MAX, Kind::Text),
    ("contains", 2, 2, Kind::Boolean),
    ("count", 1, 1, Kind::Number),
    ("false", 0, 0, Kind::Boolean),
    ("floor", 1, 1, Kind::Number),
    ("id", 1, 1, Kind::Nodes),
    ("lang", 1, 1, Kind::Boolean),
    ("last", 0, 0, Kind::Number),
    ("local-name", 0, 1, Kind::Text),
    ("name", 0, 1, Kind::Text),
    ("namespace-uri", 0, 1, Kind::Text),
    ("normalize-space", 0, 1, Kind::Text),
    ("not", 1, 1, Kind::Boolean),
    ("number", 0, 1, Kind::Number),
    ("position", 0, 0, Kind::Number),
    ("round", 1, 1, Kind::Number),
    ("starts-with", 2, 2, Kind::Boolean),
    ("string", 0, 1, Kind::Text),
    ("string-length", 0, 1, Kind::Number),
    ("substring", 2, 3, Kind::Text),
    ("substring-after", 2, 2, Kind::Text),
    ("substring-before", 2, 2, Kind::Text),
    ("sum", 1, 1, Kind::Number),
    ("translate", 3, 3, Kind::Text),
    ("true", 0, 0, Kind::Boolean),
];

fn function(name: &str) -> Option<&'static (&'static str, usize, usize, Kind)> {
    let index = FUNCTIONS.binary_search_by(|row| row.0.cmp(name)).ok()?;
    Some(&FUNCTIONS[index])
}

impl Expression {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Path(..) | Self::Union(_) => Kind::Nodes,
            Self::Binary(operator, ..) if operator.strength() < 5 => Kind::Boolean,
            Self::Binary(..) | Self::Negative(_) | Self::Number(_) => Kind::Number,
            Self::Text(_) => Kind::Text,
            Self::Call(name, _) => function(name).map_or(Kind::Text, |row| row.3),
        }
    }
}

#[derive(Clone, PartialEq)]
enum Token {
    Number(f64),
    Text(String),
    /// A prefix and a local name, which may be `*`.
    Name(Option<String>, String),
    Operator(Operator),
    Sign(&'static str),
}

fn begins(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn continues(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '\u{B7}')
}

fn head(source: &str, belongs: impl Fn(char) -> bool) -> &str {
    &source[..source.find(|c| !belongs(c)).unwrap_or(source.len())]
}

fn name(source: &str) -> Option<&str> {
    source.starts_with(begins).then(|| head(source, continues))
}

/// After an operand, `*` multiplies and a name is an operator.
fn operand(token: Option<&Token>) -> bool {
    match token {
        None | Some(Token::Operator(_)) => false,
        Some(Token::Sign(sign)) => matches!(*sign, ")" | "]" | "." | ".."),
        Some(_) => true,
    }
}

fn token(rest: &str, after_operand: bool) -> Option<(Token, usize)> {
    const SIGNS: [(&str, Token); 20] = [
        ("//", Token::Sign("//")),
        ("/", Token::Sign("/")),
        ("::", Token::Sign("::")),
        ("..", Token::Sign("..")),
        (".", Token::Sign(".")),
        ("(", Token::Sign("(")),
        (")", Token::Sign(")")),
        ("[", Token::Sign("[")),
        ("]", Token::Sign("]")),
        ("@", Token::Sign("@")),
        (",", Token::Sign(",")),
        ("|", Token::Sign("|")),
        ("=", Token::Operator(Operator::Equal)),
        ("!=", Token::Operator(Operator::Unequal)),
        ("<=", Token::Operator(Operator::LessOrEqual)),
        ("<", Token::Operator(Operator::Less)),
        (">=", Token::Operator(Operator::GreaterOrEqual)),
        (">", Token::Operator(Operator::Greater)),
        ("+", Token::Operator(Operator::Add)),
        ("-", Token::Operator(Operator::Subtract)),
    ];
    let digit = |c: char| c.is_ascii_digit();
    let first = rest.chars().next()?;
    if matches!(first, '"' | '\'') {
        let (text, _) = rest[1..].split_once(first)?;
        return Some((Token::Text(text.to_owned()), text.len() + 2));
    }
    if digit(first) || first == '.' && rest[1..].starts_with(digit) {
        let whole = head(rest, digit).len();
        let part = match rest[whole..].strip_prefix('.') {
            Some(part) => 1 + head(part, digit).len(),
            None => 0,
        };
        let length = whole + part;
        return Some((Token::Number(rest[..length].parse().ok()?), length));
    }
    if first == '*' {
        let token = if after_operand {
            Token::Operator(Operator::Multiply)
        } else {
            Token::Name(None, "*".into())
        };
        return Some((token, 1));
    }
    let Some(found) = name(rest) else {
        let (text, token) = SIGNS.iter().find(|(text, _)| rest.starts_with(text))?;
        return Some((token.clone(), text.len()));
    };
    if after_operand {
        let operator = match found {
            "or" => Operator::Or,
            "and" => Operator::And,
            "div" => Operator::Divide,
            "mod" => Operator::Remainder,
            _ => return None,
        };
        return Some((Token::Operator(operator), found.len()));
    }
    let after = rest[found.len()..].strip_prefix(':');
    let Some(after) = after.filter(|after| !after.starts_with(':')) else {
        return Some((Token::Name(None, found.to_owned()), found.len()));
    };
    let local = if after.starts_with('*') {
        "*"
    } else {
        name(after)?
    };
    let length = found.len() + 1 + local.len();
    Some((
        Token::Name(Some(found.to_owned()), local.to_owned()),
        length,
    ))
}

fn tokens(source: &str) -> Option<Vec<Token>> {
    let mut found = Vec::new();
    let space = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n');
    let mut rest = source.trim_start_matches(space);
    while !rest.is_empty() {
        let (next, length) = token(rest, operand(found.last()))?;
        found.push(next);
        rest = rest[length..].trim_start_matches(space);
    }
    Some(found)
}

struct Parser<'a> {
    tokens: Vec<Token>,
    at: usize,
    used: usize,
    prefixes: &'a HashMap<String, String>,
}

/// None where the expression is wrong or too deep.
pub(super) fn parse(source: &str, prefixes: &HashMap<String, String>) -> Option<Expression> {
    let mut parser = Parser {
        tokens: tokens(source)?,
        at: 0,
        used: 0,
        prefixes,
    };
    let expression = parser.expression(0)?;
    (parser.at == parser.tokens.len()).then_some(expression)
}

fn nodes(expression: Expression) -> Option<Expression> {
    (expression.kind() == Kind::Nodes).then_some(expression)
}

impl Parser<'_> {
    fn sign(&self, ahead: usize, sign: &str) -> bool {
        matches!(self.tokens.get(self.at + ahead), Some(Token::Sign(found)) if *found == sign)
    }

    fn take(&mut self, sign: &str) -> bool {
        let found = self.sign(0, sign);
        self.at += usize::from(found);
        found
    }

    /// Reads something that takes a part of the store until its end.
    fn within<T>(&mut self, size: usize, read: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        self.used += size;
        if self.used > STORE {
            return None;
        }
        let found = read(self)?;
        self.used -= size;
        Some(found)
    }

    fn expression(&mut self, least: u8) -> Option<Expression> {
        let mut left = self.signed()?;
        while let Some(&Token::Operator(operator)) = self.tokens.get(self.at) {
            if operator.strength() < least {
                break;
            }
            self.at += 1;
            let right = self.expression(operator.strength() + 1)?;
            left = Expression::Binary(operator, Box::new(left), Box::new(right));
        }
        Some(left)
    }

    fn signed(&mut self) -> Option<Expression> {
        let start = self.at;
        while self.tokens.get(self.at) == Some(&Token::Operator(Operator::Subtract)) {
            self.at += 1;
        }
        let signs = self.at - start;
        let mut value = self.within(signs, Self::union)?;
        if signs > 0 {
            value = Expression::Negative(Box::new(value));
            if signs.is_multiple_of(2) {
                value = Expression::Negative(Box::new(value));
            }
        }
        Some(value)
    }

    fn union(&mut self) -> Option<Expression> {
        let first = self.path()?;
        if !self.sign(0, "|") {
            return Some(first);
        }
        let mut parts = vec![nodes(first)?];
        while self.take("|") {
            parts.push(nodes(self.path()?)?);
        }
        Some(Expression::Union(parts))
    }

    fn path(&mut self) -> Option<Expression> {
        let mut steps = Vec::new();
        let mut sizes = [2, 3];
        let start = if self.take("/") {
            if !self.steps_follow() {
                return self.within(2, |_| Some(Expression::Path(Start::Root, steps)));
            }
            Start::Root
        } else if self.take("//") {
            steps.push(Step::any(Axis::DescendantOrSelf));
            Start::Root
        } else if let Some(primary) = self.primary()? {
            let predicates = self.predicates()?;
            let more = self.sign(0, "/") || self.sign(0, "//");
            if predicates.is_empty() && !more {
                return Some(primary);
            }
            let start = Start::Of(Box::new(nodes(primary)?), predicates);
            if !more {
                return Some(Expression::Path(start, steps));
            }
            if self.take("//") {
                steps.push(Step::any(Axis::DescendantOrSelf));
            } else {
                self.at += 1;
            }
            sizes = [1, 1];
            start
        } else {
            if self.sign(0, ".") || self.sign(0, "..") {
                sizes[0] = 1;
            }
            Start::Context
        };
        let [mut size, later] = sizes;
        loop {
            steps.push(self.within(size, Self::step)?);
            size = later;
            if self.take("//") {
                steps.push(Step::any(Axis::DescendantOrSelf));
            } else if !self.take("/") {
                return Some(Expression::Path(start, steps));
            }
        }
    }

    fn steps_follow(&self) -> bool {
        matches!(
            self.tokens.get(self.at),
            Some(Token::Name(..) | Token::Sign("." | ".." | "@"))
        )
    }

    /// A literal, a call or an expression in brackets, if there is one here.
    fn primary(&mut self) -> Option<Option<Expression>> {
        let found = match self.tokens.get(self.at)? {
            Token::Number(number) => Expression::Number(*number),
            Token::Text(text) => Expression::Text(text.clone()),
            Token::Sign("(") => {
                self.at += 1;
                let inner = self.within(BRACKET, |all| all.expression(0))?;
                return self.take(")").then_some(Some(inner));
            }
            Token::Name(None, name)
                if self.sign(1, "(")
                    && !matches!(
                        name.as_str(),
                        "node" | "text" | "comment" | "processing-instruction"
                    ) =>
            {
                let &(name, least, most, _) = function(name)?;
                self.at += 2;
                let size = match name {
                    "true" | "false" => 0,
                    _ if self.sign(0, ")") => 1,
                    "not" => BRACKET,
                    _ => BRACKET + 1,
                };
                return self
                    .within(size, |all| all.call(name, least, most))
                    .map(Some);
            }
            _ => return Some(None),
        };
        self.at += 1;
        Some(Some(found))
    }

    fn call(&mut self, name: &'static str, least: usize, most: usize) -> Option<Expression> {
        let mut arguments = Vec::new();
        if !self.take(")") {
            loop {
                arguments.push(self.expression(0)?);
                if self.take(")") {
                    break;
                }
                if !self.take(",") {
                    return None;
                }
            }
        }
        let typed = !matches!(
            name,
            "count" | "sum" | "name" | "local-name" | "namespace-uri"
        ) || arguments.iter().all(|a| a.kind() == Kind::Nodes);
        (typed && (least..=most).contains(&arguments.len()))
            .then_some(Expression::Call(name, arguments))
    }

    fn predicates(&mut self) -> Option<Vec<Expression>> {
        let mut found = Vec::new();
        while self.take("[") {
            found.push(self.within(BRACKET, |all| all.expression(0))?);
            if !self.take("]") {
                return None;
            }
        }
        Some(found)
    }

    fn step(&mut self) -> Option<Step> {
        if self.take(".") {
            return Some(Step::any(Axis::Itself));
        }
        if self.take("..") {
            return Some(Step::any(Axis::Parent));
        }
        let axis = if self.take("@") {
            Axis::Attribute
        } else if self.sign(1, "::") {
            let Token::Name(None, name) = &self.tokens[self.at] else {
                return None;
            };
            let axis = Axis::named(name)?;
            self.at += 2;
            axis
        } else {
            Axis::Child
        };
        Some(Step {
            axis,
            test: self.test()?,
            predicates: self.predicates()?,
        })
    }

    fn test(&mut self) -> Option<Test> {
        let Token::Name(prefix, local) = self.tokens.get(self.at)?.clone() else {
            return None;
        };
        self.at += 1;
        if self.take("(") {
            let test = match (prefix, local.as_str()) {
                (None, "node") => Test::Any,
                (None, "text") => Test::Text,
                (None, "comment") => Test::Comment,
                (None, "processing-instruction") => {
                    let target = match self.tokens.get(self.at)? {
                        Token::Text(target) => Some(target.clone()),
                        _ => None,
                    };
                    self.at += usize::from(target.is_some());
                    Test::Instruction(target)
                }
                _ => return None,
            };
            return self.take(")").then_some(test);
        }
        let namespace = match prefix {
            Some(prefix) => Some(self.prefixes.get(&prefix)?.clone()),
            None if local == "*" => None,
            None => Some(String::new()),
        };
        Some(Test::Name {
            namespace,
            local: (local != "*").then_some(local),
        })
    }
}
