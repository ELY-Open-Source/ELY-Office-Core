//! eoc-word layout <out-dir> <file...>: the physical page and first byte of every line as JSON.

mod layout;

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, [out, files @ ..])) = args.split_first() else {
        return ExitCode::from(2);
    };
    let mut failed = false;
    match command.as_str() {
        "layout" => {
            for file in files {
                if let Err(error) = layout::write(Path::new(file), Path::new(out)) {
                    eprintln!("{file}: {error}");
                    failed = true;
                }
            }
        }
        _ => return ExitCode::from(2),
    }
    ExitCode::from(u8::from(failed))
}
