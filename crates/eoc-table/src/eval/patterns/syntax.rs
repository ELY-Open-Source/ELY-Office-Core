//! The syntax of Perl-compatible regular expressions, as far as Excel documents it.
use regex_syntax::hir::{Class, HirKind};
use std::collections::HashMap;

/// PCRE2 refuses deeper groups.
const MAX_DEPTH: usize = 250;
const MAX_REPEAT: u32 = 65_535;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    Invalid,
    /// A valid pattern that needs something this engine lacks.
    Unsupported,
}

pub(super) type Parsed<T> = Result<T, Fault>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Start,
    End,
    LastLine,
    LineStart,
    LineEnd,
    Word,
    NotWord,
    Search,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Greed {
    Greedy,
    Lazy,
    Possessive,
}

#[derive(Clone)]
pub(super) struct Set {
    ranges: Vec<(char, char)>,
    negative: bool,
    fold: bool,
}

impl Set {
    fn one(c: char, fold: bool) -> Self {
        Self {
            ranges: vec![(c, c)],
            negative: false,
            fold,
        }
    }

    fn inside(&self, c: char) -> bool {
        let at = self.ranges.partition_point(|range| range.1 < c);
        self.ranges.get(at).is_some_and(|range| range.0 <= c)
    }

    pub(super) fn has(&self, c: char) -> bool {
        let found = self.inside(c) || self.fold && folds(c).any(|other| self.inside(other));
        found != self.negative
    }

    /// The character that this set stands for, when it is only one, and whether its case counts.
    pub(super) fn literal(&self) -> Option<(char, bool)> {
        match self.ranges.as_slice() {
            [(first, last)] if first == last && !self.negative => Some((*first, self.fold)),
            _ => None,
        }
    }
}

/// The other cases of a character.
fn folds(c: char) -> impl Iterator<Item = char> {
    let single = |mut all: Box<dyn Iterator<Item = char>>| {
        let first = all.next();
        first.filter(|_| all.next().is_none())
    };
    let lower = single(Box::new(c.to_lowercase()));
    let upper = single(Box::new(c.to_uppercase()));
    lower.into_iter().chain(upper)
}

pub(super) fn same(a: char, b: char, fold: bool) -> bool {
    a == b || fold && folds(a).any(|other| other == b || folds(b).any(|c| c == other))
}

#[derive(Clone)]
pub(super) enum Node {
    Empty,
    Set(Set),
    Place(Place),
    Group(Box<Node>, usize),
    Either(Vec<Node>),
    Sequence(Vec<Node>),
    Repeat {
        node: Box<Node>,
        least: u32,
        most: Option<u32>,
        greed: Greed,
    },
    Atomic(Box<Node>),
    Look {
        node: Box<Node>,
        ahead: bool,
        negative: bool,
    },
    Back {
        group: usize,
        fold: bool,
    },
    Keep,
    Call(usize),
}

pub(super) struct Pattern {
    pub node: Node,
    pub groups: usize,
    pub names: HashMap<String, usize>,
}

#[derive(Clone, Copy)]
struct Flags {
    fold: bool,
    lines: bool,
    dot_all: bool,
    spaced: bool,
    plain_groups: bool,
}

/// A reference to a group that may follow later.
enum Name {
    Number(usize),
    Text(String),
}

struct Parser {
    source: Vec<char>,
    at: usize,
    flags: Flags,
    groups: usize,
    names: HashMap<String, usize>,
    wanted: Vec<Name>,
}

/// The ranges of one class in the notation of the regex crate, with Unicode tables.
fn class(source: &str) -> Parsed<Vec<(char, char)>> {
    let hir = regex_syntax::parse(source).map_err(|_| Fault::Invalid)?;
    match hir.kind() {
        HirKind::Class(Class::Unicode(class)) => Ok(class
            .ranges()
            .iter()
            .map(|range| (range.start(), range.end()))
            .collect()),
        HirKind::Literal(literal) => {
            let text = std::str::from_utf8(&literal.0).map_err(|_| Fault::Invalid)?;
            Ok(text.chars().map(|c| (c, c)).collect())
        }
        _ => Err(Fault::Invalid),
    }
}

fn shorthand(letter: char) -> Option<&'static str> {
    Some(match letter {
        'd' => r"\p{Nd}",
        'D' => r"\P{Nd}",
        'w' => r"[\p{L}\p{N}\p{Mn}\p{Pc}]",
        'W' => r"[^\p{L}\p{N}\p{Mn}\p{Pc}]",
        's' => r"[\p{Z}\t-\r\x{85}]",
        'S' => r"[^\p{Z}\t-\r\x{85}]",
        'h' => r"[\t\p{Zs}\x{180E}]",
        'H' => r"[^\t\p{Zs}\x{180E}]",
        'v' => r"[\n-\r\x{85}\x{2028}\x{2029}]",
        'V' => r"[^\n-\r\x{85}\x{2028}\x{2029}]",
        'N' => r"[^\n]",
        _ => return None,
    })
}

fn posix(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => r"\p{L}",
        "lower" => r"\p{Ll}",
        "upper" => r"\p{Lu}",
        "alnum" => r"[\p{L}\p{N}]",
        "digit" => r"\p{Nd}",
        "space" => r"[\p{Z}\t-\r\x{85}]",
        "blank" => r"[\t\p{Zs}\x{180E}]",
        "cntrl" => r"\p{Cc}",
        "graph" => r"[^\p{Z}\p{C}]",
        "print" => r"[^\p{Zl}\p{Zp}\p{C}]",
        "punct" => r"[\p{P}$+<=>^`|~]",
        "word" => r"[\p{L}\p{N}\p{Mn}\p{Pc}]",
        "xdigit" => "[0-9A-Fa-f]",
        "ascii" => r"[\x00-\x7F]",
        _ => return None,
    })
}

pub(super) fn word() -> Parsed<Set> {
    Ok(Set {
        ranges: class(r"[\p{L}\p{N}\p{Mn}\p{Pc}]")?,
        negative: false,
        fold: false,
    })
}

fn merged(mut ranges: Vec<(char, char)>) -> Vec<(char, char)> {
    ranges.sort_unstable();
    let mut out: Vec<(char, char)> = Vec::with_capacity(ranges.len());
    for (first, last) in ranges {
        match out.last_mut() {
            Some(open) if first <= open.1 => open.1 = open.1.max(last),
            _ => out.push((first, last)),
        }
    }
    out
}

fn complement(ranges: &[(char, char)]) -> Vec<(char, char)> {
    let mut out = Vec::new();
    let mut next = Some('\0');
    for &(first, last) in ranges {
        if let Some(start) = next
            && start < first
            && let Some(end) = ('\0'..first).next_back()
        {
            out.push((start, end));
        }
        next = (last..=char::MAX).nth(1);
    }
    if let Some(start) = next {
        out.push((start, char::MAX));
    }
    out
}

pub(super) fn parse(source: &str, fold: bool) -> Parsed<Pattern> {
    let mut parser = Parser {
        source: source.chars().collect(),
        at: 0,
        flags: Flags {
            fold,
            lines: false,
            dot_all: false,
            spaced: false,
            plain_groups: false,
        },
        groups: 0,
        names: HashMap::new(),
        wanted: Vec::new(),
    };
    let mut node = parser.either(0)?;
    if parser.at < parser.source.len() {
        return Err(Fault::Invalid);
    }
    let Parser {
        groups,
        names,
        wanted,
        ..
    } = parser;
    let found = wanted
        .into_iter()
        .map(|name| match name {
            Name::Number(number) if number <= groups => Ok(number),
            Name::Number(_) => Err(Fault::Invalid),
            Name::Text(text) => names.get(&text).copied().ok_or(Fault::Invalid),
        })
        .collect::<Parsed<Vec<_>>>()?;
    resolve(&mut node, &found);
    Ok(Pattern {
        node,
        groups,
        names,
    })
}

/// Put the numbers of the groups where the parser left the places of their names.
fn resolve(node: &mut Node, found: &[usize]) {
    match node {
        Node::Back { group, .. } | Node::Call(group) => *group = found[*group],
        Node::Either(nodes) | Node::Sequence(nodes) => {
            for node in nodes {
                resolve(node, found);
            }
        }
        Node::Group(node, _)
        | Node::Atomic(node)
        | Node::Look { node, .. }
        | Node::Repeat { node, .. } => resolve(node, found),
        Node::Empty | Node::Set(_) | Node::Place(_) | Node::Keep => {}
    }
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.source.get(self.at).copied()
    }

    fn next(&mut self) -> Parsed<char> {
        let c = self.peek().ok_or(Fault::Invalid)?;
        self.at += 1;
        Ok(c)
    }

    fn eat(&mut self, text: &str) -> bool {
        let found = self.source[self.at..]
            .iter()
            .copied()
            .take(text.len())
            .eq(text.chars());
        if found {
            self.at += text.len();
        }
        found
    }

    fn until(&mut self, end: char) -> Parsed<String> {
        let mut text = String::new();
        loop {
            match self.next()? {
                c if c == end => return Ok(text),
                c => text.push(c),
            }
        }
    }

    fn either(&mut self, depth: usize) -> Parsed<Node> {
        if depth > MAX_DEPTH {
            return Err(Fault::Invalid);
        }
        let flags = self.flags;
        let mut branches = vec![self.sequence(depth)?];
        while self.eat("|") {
            branches.push(self.sequence(depth)?);
        }
        self.flags = flags;
        Ok(if branches.len() == 1 {
            branches.remove(0)
        } else {
            Node::Either(branches)
        })
    }

    fn sequence(&mut self, depth: usize) -> Parsed<Node> {
        let mut nodes = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            if self.flags.spaced && self.skip_space(c) {
                continue;
            }
            if self.eat(r"\Q") {
                let before = nodes.len();
                while self.at < self.source.len() && !self.eat(r"\E") {
                    let c = self.next()?;
                    nodes.push(Node::Set(Set::one(c, self.flags.fold)));
                }
                // A quantifier after quoted text belongs to its last character.
                if nodes.len() > before
                    && let Some(last) = nodes.pop()
                {
                    nodes.push(self.repeated(last)?);
                }
                continue;
            }
            if self.eat(r"\E") {
                continue;
            }
            let Some(node) = self.atom(depth)? else {
                continue;
            };
            nodes.push(self.repeated(node)?);
        }
        Ok(match nodes.len() {
            0 => Node::Empty,
            1 => nodes.remove(0),
            _ => Node::Sequence(nodes),
        })
    }

    fn skip_space(&mut self, c: char) -> bool {
        if c == '#' {
            while self.peek().is_some_and(|c| c != '\n') {
                self.at += 1;
            }
            return true;
        }
        let space = c.is_whitespace();
        self.at += usize::from(space);
        space
    }

    fn number(&mut self) -> Option<u32> {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        let digits: String = self.source[start..self.at].iter().collect();
        digits.parse().ok()
    }

    /// The limits in braces. Anything else in braces is ordinary text.
    fn braces(&mut self) -> Parsed<Option<(u32, Option<u32>)>> {
        let start = self.at;
        self.at += 1;
        let least = self.number();
        let limits = if self.eat(",") {
            let most = self.number();
            (least.is_some() || most.is_some()).then_some((least.unwrap_or(0), most))
        } else {
            least.map(|least| (least, Some(least)))
        };
        let Some((least, most)) = limits.filter(|_| self.eat("}")) else {
            self.at = start;
            return Ok(None);
        };
        if least.max(most.unwrap_or(0)) > MAX_REPEAT || most.is_some_and(|most| most < least) {
            return Err(Fault::Invalid);
        }
        Ok(Some((least, most)))
    }

    fn repeated(&mut self, mut node: Node) -> Parsed<Node> {
        loop {
            let (least, most) = match self.peek() {
                Some('*') => (0, None),
                Some('+') => (1, None),
                Some('?') => (0, Some(1)),
                Some('{') => match self.braces()? {
                    Some(limits) => {
                        self.at -= 1;
                        limits
                    }
                    None => return Ok(node),
                },
                _ => return Ok(node),
            };
            self.at += 1;
            let greed = if self.eat("?") {
                Greed::Lazy
            } else if self.eat("+") {
                Greed::Possessive
            } else {
                Greed::Greedy
            };
            node = Node::Repeat {
                node: Box::new(node),
                least,
                most,
                greed,
            };
        }
    }

    fn set(&self, source: &str) -> Parsed<Node> {
        Ok(Node::Set(Set {
            ranges: class(source)?,
            negative: false,
            fold: false,
        }))
    }

    fn reference(&mut self, name: Name) -> usize {
        self.wanted.push(name);
        self.wanted.len() - 1
    }

    fn back(&mut self, name: Name) -> Node {
        Node::Back {
            group: self.reference(name),
            fold: self.flags.fold,
        }
    }

    /// A number with an optional sign, or a name. A signed number counts from here.
    fn name(&self, text: &str) -> Parsed<Name> {
        let (sign, digits) = match text.split_at_checked(1) {
            Some(("+", rest)) => (1, rest),
            Some(("-", rest)) => (-1, rest),
            _ => (0, text),
        };
        if let Ok(number) = digits.parse::<usize>() {
            return Ok(Name::Number(match sign {
                0 => number,
                1 => self.groups + number,
                _ => (self.groups + 1)
                    .checked_sub(number)
                    .filter(|_| number > 0)
                    .ok_or(Fault::Invalid)?,
            }));
        }
        let valid = text.chars().all(|c| c.is_alphanumeric() || c == '_');
        let starts = text.starts_with(|c: char| !c.is_numeric());
        if sign != 0 || !valid || !starts {
            return Err(Fault::Invalid);
        }
        Ok(Name::Text(text.to_owned()))
    }

    fn atom(&mut self, depth: usize) -> Parsed<Option<Node>> {
        Ok(Some(match self.next()? {
            '(' => return self.group(depth),
            '[' => Node::Set(self.brackets()?),
            '.' if self.flags.dot_all => Node::Set(Set {
                ranges: vec![('\0', char::MAX)],
                negative: false,
                fold: false,
            }),
            '.' => self.set(r"[^\n]")?,
            '^' if self.flags.lines => Node::Place(Place::LineStart),
            '^' => Node::Place(Place::Start),
            '$' if self.flags.lines => Node::Place(Place::LineEnd),
            '$' => Node::Place(Place::LastLine),
            '*' | '+' | '?' => return Err(Fault::Invalid),
            '\\' => self.escape()?,
            c => Node::Set(Set::one(c, self.flags.fold)),
        }))
    }

    fn escape(&mut self) -> Parsed<Node> {
        let c = self.next()?;
        if let Some(source) = shorthand(c) {
            return self.set(source);
        }
        Ok(match c {
            'b' => Node::Place(Place::Word),
            'B' => Node::Place(Place::NotWord),
            'A' => Node::Place(Place::Start),
            'Z' => Node::Place(Place::LastLine),
            'z' => Node::Place(Place::End),
            'G' => Node::Place(Place::Search),
            'K' => Node::Keep,
            'R' => {
                let pair = [Set::one('\r', false), Set::one('\n', false)].map(Node::Set);
                let single = self.set(shorthand('v').unwrap_or_default())?;
                let both = Node::Sequence(pair.into());
                Node::Atomic(Box::new(Node::Either(vec![both, single])))
            }
            'X' | 'C' => return Err(Fault::Unsupported),
            'p' | 'P' => {
                let (negative, name) = self.property(c == 'P')?;
                Node::Set(Set {
                    ranges: property(&name)?,
                    negative,
                    fold: false,
                })
            }
            'k' => {
                let end = match self.next()? {
                    '{' => '}',
                    '<' => '>',
                    '\'' => '\'',
                    _ => return Err(Fault::Invalid),
                };
                let text = self.until(end)?;
                let name = self.name(text.trim())?;
                self.back(name)
            }
            'g' => match self.peek() {
                Some('{') => {
                    self.at += 1;
                    let text = self.until('}')?;
                    let name = self.name(text.trim())?;
                    self.back(name)
                }
                Some(open @ ('<' | '\'')) => {
                    self.at += 1;
                    let text = self.until(if open == '<' { '>' } else { '\'' })?;
                    let name = self.name(&text)?;
                    Node::Call(self.reference(name))
                }
                _ => {
                    let sign = if self.eat("-") { "-" } else { "" };
                    let number = self.number().ok_or(Fault::Invalid)?;
                    let name = self.name(&format!("{sign}{number}"))?;
                    self.back(name)
                }
            },
            '1'..='9' => {
                let start = self.at - 1;
                self.at = start;
                let number = self.number().ok_or(Fault::Invalid)? as usize;
                let total = self.source.iter().filter(|c| **c == '(').count();
                if number < 10 || number <= total {
                    self.back(Name::Number(number))
                } else {
                    self.at = start;
                    Node::Set(Set::one(self.octal(3)?, self.flags.fold))
                }
            }
            _ => Node::Set(Set::one(self.character(c)?, self.flags.fold)),
        })
    }

    fn octal(&mut self, most: usize) -> Parsed<char> {
        let mut value = 0;
        for _ in 0..most {
            match self.peek().and_then(|c| c.to_digit(8)) {
                Some(digit) => value = value * 8 + digit,
                None => break,
            }
            self.at += 1;
        }
        char::from_u32(value).ok_or(Fault::Invalid)
    }

    /// An escape that stands for one character, also inside brackets.
    fn character(&mut self, c: char) -> Parsed<char> {
        Ok(match c {
            't' => '\t',
            'n' => '\n',
            'r' => '\r',
            'f' => '\x0C',
            'a' => '\x07',
            'e' => '\x1B',
            '0' => self.octal(2)?,
            'o' if self.eat("{") => {
                let digits = self.until('}')?;
                let value = u32::from_str_radix(digits.trim(), 8).map_err(|_| Fault::Invalid)?;
                char::from_u32(value).ok_or(Fault::Invalid)?
            }
            'x' if self.eat("{") => {
                let digits = self.until('}')?;
                let value = u32::from_str_radix(digits.trim(), 16).map_err(|_| Fault::Invalid)?;
                char::from_u32(value).ok_or(Fault::Invalid)?
            }
            'x' => {
                let mut value = 0;
                for _ in 0..2 {
                    match self.peek().and_then(|c| c.to_digit(16)) {
                        Some(digit) => value = value * 16 + digit,
                        None => break,
                    }
                    self.at += 1;
                }
                char::from_u32(value).ok_or(Fault::Invalid)?
            }
            'c' => {
                let c = self.next()?.to_ascii_uppercase();
                if !(' '..='~').contains(&c) {
                    return Err(Fault::Invalid);
                }
                char::from(c as u8 ^ 0x40)
            }
            c if c.is_ascii_alphanumeric() => return Err(Fault::Invalid),
            c => c,
        })
    }

    fn property(&mut self, mut negative: bool) -> Parsed<(bool, String)> {
        let name = if self.eat("{") {
            self.until('}')?
        } else {
            self.next()?.to_string()
        };
        let name = match name.trim().strip_prefix('^') {
            Some(name) => {
                negative = !negative;
                name
            }
            None => name.trim(),
        };
        Ok((negative, name.to_owned()))
    }

    fn brackets(&mut self) -> Parsed<Set> {
        let negative = self.eat("^");
        let mut ranges = Vec::new();
        let mut first = true;
        loop {
            let c = self.next()?;
            if c == ']' && !first {
                break;
            }
            first = false;
            let low = match c {
                '[' if self.eat(":") => {
                    let inverted = self.eat("^");
                    let name = self.until(':')?;
                    if !self.eat("]") {
                        return Err(Fault::Invalid);
                    }
                    let found = class(posix(&name).ok_or(Fault::Invalid)?)?;
                    ranges.extend(if inverted { complement(&found) } else { found });
                    continue;
                }
                '\\' => match self.next()? {
                    'E' => continue,
                    'Q' => {
                        while !self.eat(r"\E") {
                            let c = self.next()?;
                            ranges.push((c, c));
                        }
                        continue;
                    }
                    'b' => '\x08',
                    c @ ('p' | 'P') => {
                        let (negative, name) = self.property(c == 'P')?;
                        let found = merged(property(&name)?);
                        ranges.extend(if negative { complement(&found) } else { found });
                        continue;
                    }
                    '1'..='7' => {
                        self.at -= 1;
                        self.octal(3)?
                    }
                    c => match shorthand(c).filter(|_| c != 'N') {
                        Some(source) => {
                            ranges.extend(class(source)?);
                            continue;
                        }
                        None => self.character(c)?,
                    },
                },
                c => c,
            };
            let mut high = low;
            let range =
                self.peek() == Some('-') && self.source.get(self.at + 1).is_some_and(|c| *c != ']');
            if range {
                let start = self.at;
                self.at += 1;
                high = match self.next()? {
                    '\\' => match self.next()? {
                        'b' => '\x08',
                        c if shorthand(c).is_some() || matches!(c, 'p' | 'P') => {
                            self.at = start;
                            ranges.push((low, low));
                            ranges.push(('-', '-'));
                            self.at += 1;
                            continue;
                        }
                        c => self.character(c)?,
                    },
                    c => c,
                };
                if high < low {
                    return Err(Fault::Invalid);
                }
            }
            ranges.push((low, high));
        }
        Ok(Set {
            ranges: merged(ranges),
            negative,
            fold: self.flags.fold,
        })
    }

    fn close(&mut self) -> Parsed<()> {
        if self.eat(")") {
            Ok(())
        } else {
            Err(Fault::Invalid)
        }
    }

    fn capture(&mut self, name: Option<String>, depth: usize) -> Parsed<Node> {
        self.groups += 1;
        let number = self.groups;
        if let Some(name) = name
            && (!matches!(self.name(&name)?, Name::Text(_))
                || self.names.insert(name, number).is_some())
        {
            return Err(Fault::Invalid);
        }
        let node = self.either(depth + 1)?;
        self.close()?;
        Ok(Node::Group(Box::new(node), number))
    }

    fn group(&mut self, depth: usize) -> Parsed<Option<Node>> {
        if self.peek() == Some('*') {
            return Err(Fault::Unsupported);
        }
        if !self.eat("?") {
            if self.flags.plain_groups {
                let node = self.either(depth + 1)?;
                self.close()?;
                return Ok(Some(node));
            }
            return self.capture(None, depth).map(Some);
        }
        if self.eat("#") {
            self.until(')')?;
            return Ok(None);
        }
        if let Some((ahead, negative)) = [
            ("=", (true, false)),
            ("!", (true, true)),
            ("<=", (false, false)),
            ("<!", (false, true)),
        ]
        .into_iter()
        .find_map(|(mark, kind)| self.eat(mark).then_some(kind))
        {
            let node = Box::new(self.either(depth + 1)?);
            self.close()?;
            return Ok(Some(Node::Look {
                node,
                ahead,
                negative,
            }));
        }
        if self.eat(">") {
            let node = self.either(depth + 1)?;
            self.close()?;
            return Ok(Some(Node::Atomic(Box::new(node))));
        }
        if self.eat("P<") || self.eat("<") {
            let name = self.until('>')?;
            return self.capture(Some(name), depth).map(Some);
        }
        if self.eat("'") {
            let name = self.until('\'')?;
            return self.capture(Some(name), depth).map(Some);
        }
        if self.eat("P=") {
            let text = self.until(')')?;
            let name = self.name(&text)?;
            return Ok(Some(self.back(name)));
        }
        let call = if self.eat("P>") || self.eat("&") {
            true
        } else {
            let sign = matches!(self.peek(), Some('+' | '-'));
            let digit = self.source.get(self.at + usize::from(sign));
            digit.is_some_and(char::is_ascii_digit)
        };
        if call {
            let text = self.until(')')?;
            let name = self.name(&text)?;
            return Ok(Some(Node::Call(self.reference(name))));
        }
        if self.eat("R)") {
            return Ok(Some(Node::Call(self.reference(Name::Number(0)))));
        }
        if matches!(self.peek(), Some('(' | 'C' | '|')) {
            return Err(Fault::Unsupported);
        }
        self.options(depth)
    }

    /// Flags for the rest of the group, or for a group of their own.
    fn options(&mut self, depth: usize) -> Parsed<Option<Node>> {
        let mut flags = self.flags;
        let mut on = true;
        if self.eat("^") {
            flags = Flags {
                fold: false,
                lines: false,
                dot_all: false,
                spaced: false,
                plain_groups: false,
            };
        }
        loop {
            match self.next()? {
                'i' => flags.fold = on,
                'm' => flags.lines = on,
                's' => flags.dot_all = on,
                'x' => flags.spaced = on,
                'n' => flags.plain_groups = on,
                '-' if on => on = false,
                'J' | 'U' | 'a' | 'r' => return Err(Fault::Unsupported),
                ')' => {
                    self.flags = flags;
                    return Ok(None);
                }
                ':' => {
                    let outer = std::mem::replace(&mut self.flags, flags);
                    let node = self.either(depth + 1)?;
                    self.flags = outer;
                    self.close()?;
                    return Ok(Some(node));
                }
                _ => return Err(Fault::Invalid),
            }
        }
    }
}

fn property(name: &str) -> Parsed<Vec<(char, char)>> {
    let source = match name {
        "Any" => r"[\x{0}-\x{10FFFF}]",
        "L&" => r"[\p{Ll}\p{Lu}\p{Lt}]",
        "Xan" => r"[\p{L}\p{N}]",
        "Xwd" => r"[\p{L}\p{N}\p{Mn}\p{Pc}]",
        "Xsp" | "Xps" => r"[\p{Z}\t-\r\x{85}]",
        _ => return class(&format!(r"\p{{{name}}}")),
    };
    class(source)
}
