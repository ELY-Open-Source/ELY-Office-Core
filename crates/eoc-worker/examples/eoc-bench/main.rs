#![deny(unsafe_code)]

mod adapter;
mod clock;
mod engine;
mod manifest;
mod memory;
mod operation;
#[path = "../../../eoc-export/tests/support/plain.rs"]
mod plain;
mod random;
mod replay;
mod round;
mod run;
mod sampling;
mod single;
mod stats;
mod verdict;

use std::io;
use std::path::Path;
use std::process::ExitCode;

use verdict::Status;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["adapter"] => engine::serve(io::stdin().lock(), io::stdout().lock())
            .map(|()| Status::Pass)
            .map_err(run::Error::Io),
        // Prints the digest to store as "frozen" in the plan before the first formal round.
        ["freeze", manifest, plan] => {
            run::Plan::read(Path::new(manifest), Path::new(plan)).map(|p| {
                println!("{}", p.digest);
                Status::Pass
            })
        }
        ["run", manifest, plan, record] => run::Plan::read(Path::new(manifest), Path::new(plan))
            .and_then(|p| run::run(&p, Path::new(record))),
        ["replay", manifest, record, prefixes @ ..] => std::env::current_exe()
            .map_err(run::Error::Io)
            .and_then(|path| {
                let args = vec!["adapter".into()];
                let (processes, unreported) = (Vec::new(), Vec::new());
                let program = adapter::Program {
                    path,
                    args,
                    processes,
                    unreported,
                };
                let (files, prefixes) = match prefixes {
                    ["--files", count, rest @ ..] => (count.parse().unwrap_or(0), rest),
                    _ => (1, prefixes),
                };
                if files == 0 {
                    return Err(run::Error::Field(manifest::FieldError("files".into())));
                }
                let (manifest, record) = (Path::new(manifest), Path::new(record));
                replay::replay(manifest, record, files, prefixes, &program)
            }),
        _ => {
            eprintln!("stage=arguments code=usage");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(Status::Pass) => ExitCode::SUCCESS,
        Ok(status) => {
            eprintln!("stage=verdict code={status:?}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("stage=bench {error}");
            ExitCode::from(2)
        }
    }
}
