use std::process::ExitCode;

/// A panic message can quote document text, so only the code position is written.
fn hide_panic_text() {
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map(|at| (at.line(), at.column()));
        let (line, column) = place.unwrap_or_default();
        eprintln!("stage=panic line={line} column={column}");
    }));
}

fn main() -> ExitCode {
    hide_panic_text();
    eoc_worker::run()
}
