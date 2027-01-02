use std::process::ExitCode;

use crate::server;

/// A panic message can quote document text, so only the code position is written.
fn hide_panic_text() {
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map(|at| (at.line(), at.column()));
        let (line, column) = place.unwrap_or_default();
        eprintln!("stage=panic line={line} column={column}");
    }));
}

/// The whole life of a worker process. A host must not call this, because it takes over the panic hook.
pub fn run() -> ExitCode {
    hide_panic_text();
    server::run()
}
