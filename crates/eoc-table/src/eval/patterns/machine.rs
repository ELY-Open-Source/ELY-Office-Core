//! A backtracking matcher with its own stack. Every step is counted, so a pattern cannot run for ever.
use super::syntax::{Fault, Greed, Node, Parsed, Pattern, Place, Set, same, word};
use crate::eval::{EvalError, Result};

const MAX_PROGRAM: usize = 1 << 18;
const MAX_CALLS: usize = 200;
/// PCRE2 looks back no further.
const MAX_BEHIND: usize = 255;
const UNSET: usize = usize::MAX;
const BATCH: usize = 1024;

enum Op {
    Set(usize),
    Place(Place),
    Save(usize),
    /// Try the first way, and the second one if it fails.
    Split(usize, usize),
    Jump(usize),
    Mark(usize),
    /// Leave a loop whose last round matched nothing.
    Progress(usize, usize),
    Back {
        group: usize,
        fold: bool,
    },
    /// The part up to the next `Accept` runs on its own. The matcher goes on after `end`.
    Look {
        end: usize,
        ahead: bool,
        negative: bool,
        least: usize,
        most: usize,
    },
    Atomic(usize),
    Call(usize),
    Accept,
}

pub(super) struct Program {
    ops: Vec<Op>,
    sets: Vec<Set>,
    word: Set,
    /// Where the body of each group begins that is called like a function.
    bodies: Vec<Option<usize>>,
    slots: usize,
    pub groups: usize,
    /// A character that every match holds.
    needed: Option<(char, bool)>,
}

pub(super) enum Stop {
    Eval(EvalError),
    /// A call of a group at the same place as the call that holds it.
    Loop,
}

impl From<EvalError> for Stop {
    fn from(error: EvalError) -> Self {
        Self::Eval(error)
    }
}

type Matched<T> = std::result::Result<T, Stop>;

/// The least and the greatest number of characters of a match.
fn widths(node: &Node) -> Option<(usize, usize)> {
    Some(match node {
        Node::Empty | Node::Place(_) | Node::Keep | Node::Look { .. } => (0, 0),
        Node::Set(_) => (1, 1),
        Node::Group(node, _) | Node::Atomic(node) => widths(node)?,
        Node::Either(nodes) => nodes
            .iter()
            .try_fold((usize::MAX, 0), |(least, most), node| {
                let (low, high) = widths(node)?;
                Some((least.min(low), most.max(high)))
            })?,
        Node::Sequence(nodes) => {
            nodes
                .iter()
                .try_fold((0_usize, 0_usize), |(least, most), node| {
                    let (low, high) = widths(node)?;
                    Some((least.checked_add(low)?, most.checked_add(high)?))
                })?
        }
        Node::Repeat {
            node, least, most, ..
        } => {
            let (low, high) = widths(node)?;
            let most = (*most)? as usize;
            (low.checked_mul(*least as usize)?, high.checked_mul(most)?)
        }
        Node::Back { .. } | Node::Call(_) => return None,
    })
}

fn empty(node: &Node) -> bool {
    match node {
        Node::Set(_) => false,
        Node::Group(node, _) | Node::Atomic(node) => empty(node),
        Node::Either(nodes) => nodes.iter().any(empty),
        Node::Sequence(nodes) => nodes.iter().all(empty),
        Node::Repeat { node, least, .. } => *least == 0 || empty(node),
        _ => true,
    }
}

/// The last character that no match can lack.
fn needed(node: &Node) -> Option<(char, bool)> {
    match node {
        Node::Set(set) => set.literal(),
        Node::Group(node, _) | Node::Atomic(node) => needed(node),
        Node::Repeat { node, least, .. } if *least > 0 => needed(node),
        Node::Sequence(nodes) => nodes.iter().rev().find_map(needed),
        _ => None,
    }
}

struct Compiler<'a> {
    program: Program,
    /// The groups by number, for calls.
    groups: Vec<Option<&'a Node>>,
    calls: Vec<usize>,
}

impl<'a> Compiler<'a> {
    fn push(&mut self, op: Op) -> Parsed<usize> {
        if self.program.ops.len() >= MAX_PROGRAM {
            return Err(Fault::Unsupported);
        }
        self.program.ops.push(op);
        Ok(self.program.ops.len() - 1)
    }

    fn here(&self) -> usize {
        self.program.ops.len()
    }

    fn apart(&mut self, node: &'a Node, op: impl FnOnce(usize) -> Op) -> Parsed<()> {
        let at = self.push(Op::Accept)?;
        self.node(node)?;
        let end = self.push(Op::Accept)?;
        self.program.ops[at] = op(end + 1);
        Ok(())
    }

    fn repeat(&mut self, node: &'a Node, limits: (u32, Option<u32>), lazy: bool) -> Parsed<()> {
        let (least, most) = limits;
        for _ in 0..least {
            self.node(node)?;
        }
        let split = |next: usize, out: usize| {
            if lazy {
                Op::Split(out, next)
            } else {
                Op::Split(next, out)
            }
        };
        let Some(most) = most else {
            let slot = self.program.slots;
            self.program.slots += 1;
            let start = self.push(Op::Accept)?;
            self.push(Op::Mark(slot))?;
            self.node(node)?;
            let check = empty(node).then(|| self.push(Op::Accept)).transpose()?;
            self.push(Op::Jump(start))?;
            let out = self.here();
            self.program.ops[start] = split(start + 1, out);
            if let Some(check) = check {
                self.program.ops[check] = Op::Progress(slot, out);
            }
            return Ok(());
        };
        let mut splits = Vec::new();
        for _ in least..most {
            splits.push(self.push(Op::Accept)?);
            self.node(node)?;
        }
        let out = self.here();
        for at in splits {
            self.program.ops[at] = split(at + 1, out);
        }
        Ok(())
    }

    fn node(&mut self, node: &'a Node) -> Parsed<()> {
        match node {
            Node::Empty => {}
            Node::Set(set) => {
                self.program.sets.push(set.clone());
                self.push(Op::Set(self.program.sets.len() - 1))?;
            }
            Node::Place(place) => {
                self.push(Op::Place(*place))?;
            }
            Node::Keep => {
                self.push(Op::Save(0))?;
            }
            Node::Group(inner, number) => {
                self.groups[*number] = Some(node);
                self.push(Op::Save(2 * number))?;
                self.node(inner)?;
                self.push(Op::Save(2 * number + 1))?;
            }
            Node::Sequence(nodes) => {
                for node in nodes {
                    self.node(node)?;
                }
            }
            Node::Either(nodes) => {
                let mut exits = Vec::new();
                let (last, others) = nodes.split_last().ok_or(Fault::Invalid)?;
                for node in others {
                    let split = self.push(Op::Accept)?;
                    self.node(node)?;
                    exits.push(self.push(Op::Accept)?);
                    self.program.ops[split] = Op::Split(split + 1, self.here());
                }
                self.node(last)?;
                let out = self.here();
                for exit in exits {
                    self.program.ops[exit] = Op::Jump(out);
                }
            }
            Node::Repeat {
                node,
                least,
                most,
                greed,
            } => match greed {
                Greed::Possessive => {
                    let at = self.push(Op::Accept)?;
                    self.repeat(node, (*least, *most), false)?;
                    let end = self.push(Op::Accept)?;
                    self.program.ops[at] = Op::Atomic(end + 1);
                }
                _ => self.repeat(node, (*least, *most), *greed == Greed::Lazy)?,
            },
            Node::Atomic(node) => self.apart(node, Op::Atomic)?,
            Node::Look {
                node,
                ahead,
                negative,
            } => {
                let (ahead, negative) = (*ahead, *negative);
                let (least, most) = if ahead {
                    (0, 0)
                } else {
                    widths(node)
                        .filter(|(_, most)| *most <= MAX_BEHIND)
                        .ok_or(Fault::Invalid)?
                };
                self.apart(node, |end| Op::Look {
                    end,
                    ahead,
                    negative,
                    least,
                    most,
                })?;
            }
            Node::Back { group, fold } => {
                self.push(Op::Back {
                    group: *group,
                    fold: *fold,
                })?;
            }
            Node::Call(group) => {
                self.calls.push(*group);
                self.push(Op::Call(*group))?;
            }
        }
        Ok(())
    }
}

pub(super) fn compile(pattern: &Pattern) -> Parsed<Program> {
    let mut compiler = Compiler {
        program: Program {
            ops: Vec::new(),
            sets: Vec::new(),
            word: word()?,
            bodies: vec![None; pattern.groups + 1],
            slots: 2 * (pattern.groups + 1),
            groups: pattern.groups,
            needed: needed(&pattern.node),
        },
        groups: vec![None; pattern.groups + 1],
        calls: Vec::new(),
    };
    compiler.node(&pattern.node)?;
    compiler.push(Op::Accept)?;
    compiler.program.bodies[0] = Some(0);
    while let Some(group) = compiler.calls.pop() {
        if compiler.program.bodies[group].is_some() {
            continue;
        }
        let node = compiler.groups[group].ok_or(Fault::Invalid)?;
        compiler.program.bodies[group] = Some(compiler.here());
        compiler.node(node)?;
        compiler.push(Op::Accept)?;
    }
    Ok(compiler.program)
}

/// Where a match may end.
#[derive(Clone, Copy)]
enum End {
    Any,
    At(usize),
    NotAt(usize),
}

enum Undo {
    Try(usize, usize),
    Slot(usize, usize),
}

pub(super) struct Matcher<'a, 'b> {
    pub program: &'a Program,
    pub text: &'a [char],
    pub charge: &'b mut dyn FnMut(usize) -> Result<()>,
    steps: usize,
    search: usize,
    calls: Vec<(usize, usize)>,
}

/// The places of a match and of its groups.
pub(super) struct Found(Vec<usize>);

impl Found {
    pub(super) fn group(&self, number: usize) -> Option<(usize, usize)> {
        let (start, end) = (*self.0.get(2 * number)?, *self.0.get(2 * number + 1)?);
        (start != UNSET && end != UNSET).then_some((start.min(end), end))
    }
}

impl<'a, 'b> Matcher<'a, 'b> {
    pub(super) fn new(
        program: &'a Program,
        text: &'a [char],
        charge: &'b mut dyn FnMut(usize) -> Result<()>,
    ) -> Self {
        Self {
            program,
            text,
            charge,
            steps: 0,
            search: 0,
            calls: Vec::new(),
        }
    }

    fn holds(&self, place: Place, at: usize) -> bool {
        let size = self.text.len();
        let line = |index: usize| self.text.get(index) == Some(&'\n');
        let word = |index: Option<usize>| {
            index
                .and_then(|index| self.text.get(index))
                .is_some_and(|c| self.program.word.has(*c))
        };
        match place {
            Place::Start => at == 0,
            Place::End => at == size,
            Place::LastLine => at == size || at + 1 == size && line(at),
            Place::LineStart => at == 0 || at < size && line(at - 1),
            Place::LineEnd => at == size || line(at),
            Place::Search => at == self.search,
            Place::Word => word(at.checked_sub(1)) != word(Some(at)),
            Place::NotWord => word(at.checked_sub(1)) == word(Some(at)),
        }
    }

    /// Run until `Accept` comes at a place that will do.
    fn run(
        &mut self,
        start: usize,
        from: usize,
        end: End,
        slots: &mut Vec<usize>,
    ) -> Matched<Option<usize>> {
        let program = self.program;
        let mut undo: Vec<Undo> = Vec::new();
        let (mut pc, mut at) = (start, from);
        loop {
            self.steps += 1;
            if self.steps == BATCH {
                self.steps = 0;
                (self.charge)(BATCH)?;
            }
            let mut set = |slot: usize, value: usize, undo: &mut Vec<Undo>| {
                undo.push(Undo::Slot(slot, slots[slot]));
                slots[slot] = value;
            };
            let passed = match &program.ops[pc] {
                Op::Set(index) => match self.text.get(at) {
                    Some(c) if program.sets[*index].has(*c) => {
                        at += 1;
                        true
                    }
                    _ => false,
                },
                Op::Place(place) => self.holds(*place, at),
                Op::Save(slot) | Op::Mark(slot) => {
                    set(*slot, at, &mut undo);
                    true
                }
                Op::Split(first, second) => {
                    undo.push(Undo::Try(*second, at));
                    pc = *first;
                    continue;
                }
                Op::Jump(next) => {
                    pc = *next;
                    continue;
                }
                Op::Progress(slot, out) => {
                    if slots[*slot] == at {
                        pc = *out;
                        continue;
                    }
                    true
                }
                Op::Back { group, fold } => {
                    let (from, to) = (slots[2 * group], slots[2 * group + 1]);
                    let size = to.wrapping_sub(from);
                    let known = from != UNSET && to != UNSET && from <= to;
                    let equal = known
                        && self.text.get(at..at + size).is_some_and(|here| {
                            let there = &self.text[from..to];
                            here.iter().zip(there).all(|(a, b)| same(*a, *b, *fold))
                        });
                    if equal {
                        at += size;
                    }
                    equal
                }
                Op::Atomic(end) => {
                    let before = slots.clone();
                    match self.run(pc + 1, at, End::Any, slots)? {
                        Some(next) => {
                            keep(&before, slots, &mut undo);
                            (pc, at) = (*end, next);
                            continue;
                        }
                        None => false,
                    }
                }
                Op::Look {
                    end,
                    ahead,
                    negative,
                    least,
                    most,
                } => {
                    let before = slots.clone();
                    let mut found = false;
                    if *ahead {
                        found = self.run(pc + 1, at, End::Any, slots)?.is_some();
                    } else {
                        for size in *least..=*most {
                            let Some(from) = at.checked_sub(size) else {
                                break;
                            };
                            if self.run(pc + 1, from, End::At(at), slots)?.is_some() {
                                found = true;
                                break;
                            }
                        }
                    }
                    if found && !negative {
                        keep(&before, slots, &mut undo);
                    } else {
                        slots.clone_from(&before);
                    }
                    if found != *negative {
                        pc = *end;
                        continue;
                    }
                    false
                }
                Op::Call(group) => {
                    let call = (*group, at);
                    if self.calls.contains(&call) || self.calls.len() >= MAX_CALLS {
                        return Err(Stop::Loop);
                    }
                    let body = program.bodies[*group].unwrap_or(0);
                    let before = slots.clone();
                    self.calls.push(call);
                    let found = self.run(body, at, End::Any, slots)?;
                    self.calls.pop();
                    slots.clone_from(&before);
                    match found {
                        Some(next) => {
                            at = next;
                            true
                        }
                        None => false,
                    }
                }
                Op::Accept => {
                    let fits = match end {
                        End::Any => true,
                        End::At(wanted) => at == wanted,
                        End::NotAt(refused) => at != refused,
                    };
                    if fits {
                        return Ok(Some(at));
                    }
                    false
                }
            };
            if passed {
                pc += 1;
                continue;
            }
            loop {
                match undo.pop() {
                    Some(Undo::Slot(slot, value)) => slots[slot] = value,
                    Some(Undo::Try(next, place)) => {
                        (pc, at) = (next, place);
                        break;
                    }
                    None => return Ok(None),
                }
            }
        }
    }

    /// The first match from a place on. After an empty match, the same place only takes one that is not empty.
    pub(super) fn find(&mut self, from: usize, filled: bool) -> Matched<Option<Found>> {
        if let Some((c, fold)) = self.program.needed
            && !self.text[from..].iter().any(|other| same(c, *other, fold))
        {
            return Ok(None);
        }
        self.search = from;
        for start in from..=self.text.len() {
            let mut slots = vec![UNSET; self.program.slots];
            slots[0] = start;
            self.calls.clear();
            self.calls.push((0, start));
            let end = if filled && start == from {
                End::NotAt(from)
            } else {
                End::Any
            };
            if let Some(end) = self.run(0, start, end, &mut slots)? {
                slots[1] = end;
                return Ok(Some(Found(slots)));
            }
        }
        Ok(None)
    }
}

/// Undo what a part on its own has set, when the matcher goes back before it.
fn keep(before: &[usize], after: &[usize], undo: &mut Vec<Undo>) {
    for (slot, (old, new)) in before.iter().zip(after).enumerate() {
        if old != new {
            undo.push(Undo::Slot(slot, *old));
        }
    }
}
