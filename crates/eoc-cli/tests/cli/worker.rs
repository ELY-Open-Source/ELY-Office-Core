use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use eoc_worker::{Error, Start, Worker, local_handshake};

/// The program under the name of the worker, as a release ships it.
struct Linked(PathBuf);

impl Linked {
    fn new(name: &str) -> Self {
        let program = Path::new(env!("CARGO_BIN_EXE_eoc"));
        // Beside the program, because only its folder is sure to be on a local disk.
        let folder = program.with_file_name(format!("{name}-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let linked = Self(folder);
        std::fs::hard_link(program, linked.program()).unwrap();
        linked
    }

    fn program(&self) -> PathBuf {
        let name = format!("eoc-worker{}", std::env::consts::EXE_SUFFIX);
        self.0.join(name)
    }
}

impl Drop for Linked {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_same_program_serves_a_host_under_the_name_of_the_worker() {
    let linked = Linked::new("serves");
    for start in [Start::OnDemand, Start::Batch] {
        let mut worker = Worker::start(&linked.program(), start, local_handshake()).unwrap();
        worker.open_session().unwrap();
        worker.shutdown().unwrap();
    }
}

#[test]
fn a_host_that_starts_another_name_gets_an_error_at_once() {
    for start in [Start::OnDemand, Start::Idle, Start::Batch] {
        let began = Instant::now();
        let refused = Worker::start(
            Path::new(env!("CARGO_BIN_EXE_eoc")),
            start,
            local_handshake(),
        );
        let error = refused.err().unwrap();
        assert!(!matches!(error, Error::Timeout), "{error:?}");
        assert!(began.elapsed() < Duration::from_secs(5), "{error:?}");
        eprintln!("refused {error:?}");
    }
}

#[test]
fn the_name_of_the_worker_never_runs_a_command() {
    let linked = Linked::new("refuses");
    for arguments in [&[][..], &["--version"], &["inspect", "a.docx"]] {
        let output = Command::new(linked.program())
            .args(arguments)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!output.status.success(), "{arguments:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}");
    }
}

#[test]
fn arguments_and_settings_cannot_turn_a_command_into_the_worker() {
    for arguments in [
        &["--version"][..],
        &["eoc-worker"],
        &["--worker"],
        &["inspect", "eoc-worker"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_eoc"))
            .args(arguments)
            .env("EOC_WORKER", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!output.stdout.is_empty(), "{arguments:?}");
        let errors = String::from_utf8(output.stderr).unwrap();
        assert!(!errors.contains("stage=exit"), "{errors}");
    }
}

/// Some programs pass sockets as standard streams, and a caller can choose the first argument freely.
#[cfg(unix)]
#[test]
fn a_command_that_looks_like_a_worker_start_stays_a_command() {
    use std::io::Read;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;

    let (_input, stdin) = UnixStream::pair().unwrap();
    let (mut output, stdout) = UnixStream::pair().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_eoc"))
        .arg0("eoc-worker")
        .arg("--version")
        .env_clear()
        .current_dir("/")
        .stdin(OwnedFd::from(stdin))
        .stdout(OwnedFd::from(stdout))
        .spawn()
        .unwrap();
    assert!(child.wait().unwrap().success());
    let mut text = [0; 4];
    output.read_exact(&mut text).unwrap();
    assert_eq!(&text, b"eoc ");
}
