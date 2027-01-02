#![forbid(unsafe_code)]

mod args;
mod bench;
mod calc;
mod cancel;
mod compare;
mod convert;
mod edit;
mod error;
#[cfg(test)]
mod generated;
mod input;
mod inspect;
mod manifest;
mod messages;
mod pages;
mod places;
mod playback;
mod render;
mod store;
mod strict;
mod validate;

use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::ExitCode;

use args::{Args, COMMANDS, Command, Request};
use cancel::Cancel;
use error::{Code, Failure, Result};
use messages::{DIFFERENT, EXIT_CODES, INVALID, MESSAGES, MISMATCH, SUMMARY};
use serde_json::{Value, json};

const SCHEMA: u32 = 1;
/// The command finished and its answer is no: files differ, are invalid or miss expectations.
const NEGATIVE: u8 = 1;

fn execute(args: &Args) -> Result<(Value, Option<&'static str>)> {
    let cancel = Cancel::listen()?;
    input::check_stdin(args)?;
    let answer = |(value, yes): (Value, bool), key| (value, (!yes).then_some(key));
    Ok(match args.command.name {
        "inspect" => (inspect::run(args, &cancel)?, None),
        "edit" => (edit::run(args, &cancel)?, None),
        "convert" => (convert::run(args, &cancel)?, None),
        "render" => (render::run(args, &cancel)?, None),
        "recalc" => (calc::run(args, &cancel)?, None),
        "compare" => answer(compare::run(args, &cancel)?, DIFFERENT),
        "validate" => answer(validate::run(args, &cancel)?, INVALID),
        "bench" => answer(bench::run(args, &cancel)?, MISMATCH),
        _ => return Err(Failure::new(Code::InternalError, "UnroutedCommand")),
    })
}

fn usage(command: &Command) -> String {
    let inputs = match (command.inputs, command.many) {
        (_, true) => "<INPUT>...",
        (2, false) => "<BEFORE> <AFTER>",
        _ => "<INPUT>",
    };
    format!("eoc {} {inputs}", command.name)
}

fn help(out: &mut impl Write, command: Option<&Command>) -> io::Result<()> {
    if let Some(command) = command {
        writeln!(out, "{}\t{}", usage(command), command.key)?;
        for option in command.options() {
            let value = option.value.map(|v| format!(" <{v}>")).unwrap_or_default();
            writeln!(out, "  {}{value}\t{}", option.name, option.key)?;
        }
        return Ok(());
    }
    writeln!(out, "eoc {}\t{SUMMARY}", env!("CARGO_PKG_VERSION"))?;
    for command in COMMANDS {
        writeln!(out, "  {}\t{}", usage(command), command.key)?;
    }
    writeln!(out, "{EXIT_CODES}\t0")?;
    writeln!(out, "  {NEGATIVE}\t{DIFFERENT}\t{INVALID}\t{MISMATCH}")?;
    for code in Code::ALL {
        writeln!(out, "  {}\t{code:?}\t{}", code.exit(), code.message())?;
    }
    Ok(())
}

/// Describe the outcome on standard error with the message key and the values its text uses.
fn note(key: &str, members: &Value) {
    let names = MESSAGES
        .iter()
        .find(|message| message.key == key)
        .map_or(&[][..], |message| message.variables);
    let mut line = key.to_owned();
    for name in names {
        if let Some(value) = members.get(name).filter(|value| !value.is_null()) {
            line.push_str(&format!(" {name}={value}"));
        }
    }
    eprintln!("{line}");
}

fn respond(command: Option<&str>, outcome: Result<(Value, Option<&str>)>) -> io::Result<u8> {
    let (body, exit) = match outcome {
        Ok((result, negative)) => {
            if let Some(key) = negative {
                note(key, &result);
            }
            let exit = if negative.is_some() { NEGATIVE } else { 0 };
            (json!({ "status": "ok", "result": result }), exit)
        }
        Err(failure) => {
            let error = failure.json();
            note(failure.code.message(), &error);
            (
                json!({ "status": "error", "error": error }),
                failure.code.exit(),
            )
        }
    };
    let mut envelope = json!({ "schema": SCHEMA, "command": command, "exit": exit });
    if let (Value::Object(envelope), Value::Object(body)) = (&mut envelope, body) {
        envelope.extend(body);
    }
    let mut out = io::stdout().lock();
    writeln!(out, "{envelope}")?;
    out.flush()?;
    Ok(exit)
}

fn run() -> io::Result<u8> {
    let request = match args::parse(std::env::args_os().skip(1)) {
        Ok(request) => request,
        Err(failure) => return respond(None, Err(failure)),
    };
    match request {
        Request::Help(command) => help(&mut io::stdout().lock(), command).map(|()| 0),
        Request::Version => writeln!(io::stdout(), "eoc {}", env!("CARGO_PKG_VERSION")).map(|()| 0),
        Request::Run(args) => {
            let outcome = catch_unwind(AssertUnwindSafe(|| execute(&args)))
                .unwrap_or_else(|_| Err(Failure::new(Code::InternalError, "Panicked")));
            respond(Some(args.command.name), outcome)
        }
    }
}

/// Releases ship this program under a second name for the worker. No argument and no setting can choose it.
fn named_worker(program: &Path) -> bool {
    program.file_stem().is_some_and(|name| {
        if cfg!(windows) {
            name.eq_ignore_ascii_case("eoc-worker")
        } else {
            name == "eoc-worker"
        }
    })
}

fn main() -> ExitCode {
    if std::env::current_exe().is_ok_and(|program| named_worker(&program)) {
        return eoc_worker::run();
    }
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("stage=result code={:?}", error.kind());
            ExitCode::from(Code::IoError.exit())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_whole_name_of_the_program_makes_it_the_worker() {
        let folder = Path::new("eoc-worker");
        for (name, expected) in [
            (format!("eoc-worker{}", std::env::consts::EXE_SUFFIX), true),
            ("EOC-Worker.exe".into(), cfg!(windows)),
            ("eoc".into(), false),
            ("eoc.exe".into(), false),
            ("my-eoc-worker".into(), false),
            ("eoc-worker2".into(), false),
            ("eoc-worker (deleted)".into(), false),
            (String::new(), false),
        ] {
            let program = match name.as_str() {
                "" => Path::new("/").to_owned(),
                name => folder.join(name),
            };
            assert_eq!(named_worker(&program), expected, "{name}");
        }
    }
}
