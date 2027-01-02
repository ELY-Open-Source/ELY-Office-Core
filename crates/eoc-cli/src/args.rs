use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use crate::error::{Failure, Result};

/// One option. `value` is the placeholder shown in help, absent for a switch.
pub struct Opt {
    pub name: &'static str,
    pub value: Option<&'static str>,
    pub repeat: bool,
    pub key: &'static str,
}

pub struct Command {
    pub name: &'static str,
    pub key: &'static str,
    pub inputs: usize,
    pub many: bool,
    pub options: &'static [&'static [Opt]],
}

const fn switch(name: &'static str, key: &'static str) -> Opt {
    Opt {
        name,
        value: None,
        repeat: false,
        key,
    }
}

const fn option(name: &'static str, value: &'static str, key: &'static str) -> Opt {
    Opt {
        name,
        value: Some(value),
        repeat: false,
        key,
    }
}

const fn list(name: &'static str, value: &'static str, key: &'static str) -> Opt {
    Opt {
        repeat: true,
        ..option(name, value, key)
    }
}

const OPEN: &[Opt] = &[
    option("--input-type", "EXT", "cli.option.input_type"),
    option("--password-file", "FILE", "cli.option.password_file"),
    switch("--password-stdin", "cli.option.password_stdin"),
];
const FONTS: &[Opt] = &[
    list("--font-dir", "DIR", "cli.option.font_dir"),
    list("--font", "FAMILY", "cli.option.font"),
    switch("--no-system-fonts", "cli.option.no_system_fonts"),
    list("--chart-word", "NAME=TEXT", "cli.option.chart_word"),
];
const OUTPUT: &[Opt] = &[
    option("--out", "FILE", "cli.option.out"),
    option("--out-dir", "DIR", "cli.option.out_dir"),
];
const CALCULATE: &[Opt] = &[
    option("--now", "YYYY-MM-DDTHH:MM:SS", "cli.option.now"),
    option("--seed", "N", "cli.option.seed"),
    option("--threads", "N", "cli.option.threads"),
];

pub const COMMANDS: &[Command] = &[
    Command {
        name: "inspect",
        key: "cli.command.inspect",
        inputs: 1,
        many: false,
        options: &[
            OPEN,
            &[
                switch("--objects", "cli.option.objects"),
                switch("--text", "cli.option.text"),
                switch("--parts", "cli.option.parts"),
            ],
        ],
    },
    Command {
        name: "edit",
        key: "cli.command.edit",
        inputs: 1,
        many: false,
        options: &[
            OPEN,
            &[option("--manifest", "FILE", "cli.option.manifest")],
            OUTPUT,
            CALCULATE,
            FONTS,
        ],
    },
    Command {
        name: "convert",
        key: "cli.command.convert",
        inputs: 1,
        many: true,
        options: &[
            OPEN,
            &[
                option("--to", "FORMAT", "cli.option.to"),
                option("--odf-version", "VERSION", "cli.option.odf_version"),
                switch("--strict", "cli.option.strict"),
                option("--confirm-loss", "PLAN", "cli.option.confirm_loss"),
                option("--pages", "RANGES", "cli.option.pages"),
                switch("--allow-omissions", "cli.option.allow_omissions"),
                option("--pictures", "MODE", "cli.option.pictures"),
                option("--sheet", "NAME", "cli.option.sheet"),
                option("--formulas", "MODE", "cli.option.formulas"),
                option("--prefix", "MODE", "cli.option.prefix"),
            ],
            OUTPUT,
            CALCULATE,
            FONTS,
        ],
    },
    Command {
        name: "render",
        key: "cli.command.render",
        inputs: 1,
        many: false,
        options: &[
            OPEN,
            &[
                option("--out-dir", "DIR", "cli.option.out_dir"),
                option("--as", "FORMAT", "cli.option.render_as"),
                option("--quality", "N", "cli.option.quality"),
                option("--sheet", "NAME", "cli.option.sheet"),
                option("--pages", "RANGES", "cli.option.pages"),
                switch("--allow-omissions", "cli.option.allow_omissions"),
                option("--script", "FILE", "cli.option.script"),
                option("--at", "MS", "cli.option.at"),
                option("--dpi", "N", "cli.option.dpi"),
                option("--background", "RRGGBBAA", "cli.option.background"),
            ],
            CALCULATE,
            FONTS,
        ],
    },
    Command {
        name: "recalc",
        key: "cli.command.recalc",
        inputs: 1,
        many: false,
        options: &[
            OPEN,
            &[option("--mode", "MODE", "cli.option.recalc_mode")],
            OUTPUT,
            CALCULATE,
        ],
    },
    Command {
        name: "compare",
        key: "cli.command.compare",
        inputs: 2,
        many: false,
        options: &[OPEN, &[option("--limit", "N", "cli.option.limit")]],
    },
    Command {
        name: "validate",
        key: "cli.command.validate",
        inputs: 1,
        many: false,
        options: &[
            OPEN,
            &[option("--repair", "FILE", "cli.option.repair")],
            FONTS,
        ],
    },
    Command {
        name: "bench",
        key: "cli.command.bench",
        inputs: 1,
        many: false,
        options: &[
            OPEN,
            &[
                option("--trace", "FILE", "cli.option.trace"),
                option("--repeat", "N", "cli.option.repeat"),
                option("--desktop", "FILE", "cli.option.desktop"),
            ],
            CALCULATE,
            FONTS,
        ],
    },
];

impl Command {
    pub fn options(&self) -> impl Iterator<Item = &'static Opt> {
        self.options.iter().flat_map(|group| group.iter())
    }
}

pub struct Args {
    pub command: &'static Command,
    pub inputs: Vec<OsString>,
    values: BTreeMap<&'static str, Vec<OsString>>,
}

pub enum Request {
    Help(Option<&'static Command>),
    Version,
    Run(Args),
}

fn text(value: &OsStr) -> String {
    value.to_string_lossy().into_owned()
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Request> {
    let mut args = args.into_iter();
    let first = args
        .next()
        .ok_or_else(|| Failure::argument("MissingCommand"))?;
    if first == "--help" || first == "-h" {
        return Ok(Request::Help(None));
    }
    if first == "--version" {
        return Ok(Request::Version);
    }
    let command = COMMANDS
        .iter()
        .find(|c| first == c.name)
        .ok_or_else(|| Failure::argument("UnknownCommand").with("argument", text(&first)))?;
    let mut inputs = Vec::new();
    let mut values = BTreeMap::<_, Vec<OsString>>::new();
    let mut literal = false;
    while let Some(arg) = args.next() {
        if literal || arg == "-" || !arg.as_encoded_bytes().starts_with(b"-") {
            inputs.push(arg);
            continue;
        }
        if arg == "--" {
            literal = true;
            continue;
        }
        if arg == "--help" || arg == "-h" {
            return Ok(Request::Help(Some(command)));
        }
        // Only the name is reported. A value attached with '=' may be a password.
        let option = command.options().find(|o| arg == o.name).ok_or_else(|| {
            let typed = text(&arg);
            let name = typed.split('=').next().unwrap_or_default();
            Failure::argument("UnknownOption").with("option", name)
        })?;
        let slot = values.entry(option.name).or_default();
        if !slot.is_empty() && !option.repeat {
            return Err(Failure::argument("RepeatedOption").with("option", option.name));
        }
        slot.push(match option.value {
            None => OsString::new(),
            Some(_) => args
                .next()
                .ok_or_else(|| Failure::argument("MissingValue").with("option", option.name))?,
        });
    }
    if inputs.len() < command.inputs || inputs.len() > command.inputs && !command.many {
        return Err(Failure::argument("InputCount")
            .with("expected", command.inputs)
            .with("actual", inputs.len()));
    }
    Ok(Request::Run(Args {
        command,
        inputs,
        values,
    }))
}

impl Args {
    pub fn has(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    pub fn all(&self, name: &str) -> &[OsString] {
        self.values.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn path(&self, name: &str) -> Option<PathBuf> {
        self.all(name).first().map(PathBuf::from)
    }

    pub fn text(&self, name: &'static str) -> Result<Option<&str>> {
        self.all(name)
            .first()
            .map(|value| {
                value
                    .to_str()
                    .ok_or_else(|| Failure::argument("InvalidValue").with("option", name))
            })
            .transpose()
    }

    /// Parse a value, naming the option when it does not fit the expected form.
    pub fn read<T>(
        &self,
        name: &'static str,
        parse: impl FnOnce(&str) -> Option<T>,
    ) -> Result<Option<T>> {
        self.text(name)?
            .map(|value| {
                parse(value).ok_or_else(|| {
                    Failure::argument("InvalidValue")
                        .with("option", name)
                        .with("value", value)
                })
            })
            .transpose()
    }

    pub fn required<T>(&self, name: &'static str, value: Option<T>) -> Result<T> {
        value.ok_or_else(|| Failure::argument("MissingOption").with("option", name))
    }
}

/// One-based inclusive ranges such as `1,3-5`.
pub fn ranges(value: &str) -> Option<Vec<std::ops::RangeInclusive<u32>>> {
    value
        .split(',')
        .map(|part| {
            let (first, last) = part.split_once('-').unwrap_or((part, part));
            let range = first.parse().ok()?..=last.parse().ok()?;
            (*range.start() > 0 && !range.is_empty()).then_some(range)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Args> {
        match parse(args.iter().map(OsString::from))? {
            Request::Run(args) => Ok(args),
            _ => panic!("help"),
        }
    }

    #[test]
    fn every_command_lists_each_option_once() {
        for command in COMMANDS {
            let mut names: Vec<_> = command.options().map(|o| o.name).collect();
            names.sort_unstable();
            let count = names.len();
            names.dedup();
            assert_eq!(names.len(), count, "{}", command.name);
        }
    }

    #[test]
    fn an_unknown_option_never_repeats_what_was_typed() {
        let error = run(&["inspect", "a.docx", "--password=形式"])
            .err()
            .unwrap();
        assert_eq!(error.reason, "UnknownOption");
        assert_eq!(error.fields["option"], "--password");
        assert!(!error.json().to_string().contains("形式"));
        for (args, reason) in [
            (&["edit"][..], "InputCount"),
            (&["edit", "a", "b"], "InputCount"),
            (&["edit", "a", "--out"], "MissingValue"),
            (&["edit", "a", "--out", "b", "--out", "c"], "RepeatedOption"),
            (&["copy"], "UnknownCommand"),
            (&[], "MissingCommand"),
        ] {
            assert_eq!(run(args).err().unwrap().reason, reason);
        }
        let args = run(&["convert", "a", "-", "--", "--b"]).unwrap();
        assert_eq!(args.inputs, ["a", "-", "--b"]);
    }

    #[test]
    fn page_ranges_are_one_based_and_ordered() {
        assert_eq!(ranges("1,3-5"), Some(vec![1..=1, 3..=5]));
        for bad in ["", "0", "3-1", "1-", "a", "1,,2"] {
            assert_eq!(ranges(bad), None, "{bad}");
        }
    }
}
