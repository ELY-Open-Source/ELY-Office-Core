//! Functions described by one row each: argument counts, hints and evaluation traits.
use super::lookup::places;
use super::{
    Engine, Operand, Result, date, engineering,
    execute::{helpers, tables},
    financial, information, mathematics, patterns, shapes, statistics, text, web,
};
use crate::formula::Parameter;

pub(crate) struct Signature {
    pub name: &'static str,
    parameters: &'static [Parameter],
    required: usize,
    most: usize,
    /// How many of the last parameters repeat.
    step: usize,
    /// The last group may be incomplete. The function itself answers that.
    partial: bool,
    lifted: u32,
    pub volatile: bool,
    pub array: bool,
}

impl Signature {
    pub const fn new(
        name: &'static str,
        parameters: &'static [Parameter],
        required: usize,
    ) -> Self {
        Self {
            name,
            parameters,
            required,
            most: parameters.len(),
            step: 0,
            partial: false,
            lifted: 0,
            volatile: false,
            array: false,
        }
    }

    /// The last `step` parameters repeat up to `most` arguments in all.
    pub const fn repeating(mut self, step: usize, most: usize) -> Self {
        self.step = step;
        self.most = most;
        self
    }

    pub const fn partial(mut self) -> Self {
        self.partial = true;
        self
    }

    /// Bit n set: an array as argument n gives one result for each element.
    pub const fn lifting(mut self, arguments: u32) -> Self {
        self.lifted = arguments;
        self
    }

    pub const fn volatile(mut self) -> Self {
        self.volatile = true;
        self
    }

    pub const fn array(mut self) -> Self {
        self.array = true;
        self
    }

    pub fn accepts(&self, count: usize) -> bool {
        (self.required..=self.most).contains(&count)
            && (self.step == 0 || self.partial || (count - self.required).is_multiple_of(self.step))
    }

    pub fn lifts(&self, index: usize) -> bool {
        index < 32 && self.lifted & (1 << index) != 0
    }

    pub fn position(&self, parameter: Parameter) -> Option<usize> {
        self.parameters.iter().position(|known| *known == parameter)
    }

    pub fn takes(&self, parameter: Parameter) -> bool {
        self.position(parameter).is_some()
    }

    /// The role of one argument and whether it may be left out.
    pub fn parameter(&self, index: usize) -> Option<(Parameter, bool)> {
        if index >= self.most {
            return None;
        }
        let known = self.parameters.len();
        let index_of = if index < known {
            index
        } else {
            known - self.step + (index - known) % self.step
        };
        Some((self.parameters[index_of], index >= self.required))
    }
}

type Evaluate = fn(&mut Engine<'_>, &str, Vec<Operand>, u64) -> Result<Operand>;

/// Each table is sorted by name.
const CATEGORIES: [(&[Signature], Evaluate); 13] = [
    (date::SIGNATURES, date::evaluate),
    (engineering::SIGNATURES, engineering::evaluate),
    (financial::SIGNATURES, financial::evaluate),
    (helpers::SIGNATURES, helpers::evaluate),
    (information::SIGNATURES, information::evaluate),
    (mathematics::SIGNATURES, mathematics::evaluate),
    (patterns::SIGNATURES, patterns::evaluate),
    (places::SIGNATURES, places::evaluate),
    (shapes::SIGNATURES, shapes::evaluate),
    (statistics::SIGNATURES, statistics::evaluate),
    (tables::SIGNATURES, helpers::evaluate),
    (text::SIGNATURES, text::evaluate),
    (web::SIGNATURES, web::evaluate),
];

fn entry(name: &str) -> Option<(&'static Signature, Evaluate)> {
    CATEGORIES.iter().find_map(|&(table, evaluate)| {
        let index = table.binary_search_by(|row| row.name.cmp(name)).ok()?;
        Some((&table[index], evaluate))
    })
}

pub(crate) fn find(name: &str) -> Option<&'static Signature> {
    entry(name).map(|(row, _)| row)
}

pub(super) fn evaluator(name: &str) -> Option<Evaluate> {
    entry(name).map(|(_, evaluate)| evaluate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_function_has_one_row_or_one_arm() {
        let source = include_str!("call.rs");
        let arms = source.split_once("fn arity(").unwrap().1;
        let arms = arms.split_once("signature::find").unwrap().0;
        let mut names = Vec::new();
        for (table, _) in CATEGORIES {
            assert!(table.is_sorted_by(|a, b| a.name < b.name));
            for row in table {
                assert!(!arms.contains(&format!("\"{}\"", row.name)), "{}", row.name);
                assert!(row.required <= row.most && row.step <= row.parameters.len());
                assert!(
                    row.step > 0 || row.most == row.parameters.len(),
                    "{}",
                    row.name
                );
                names.push(row.name);
            }
        }
        names.sort_unstable();
        assert!(names.is_sorted_by(|a, b| a < b));
    }
}
