#[allow(dead_code)]
#[path = "common/paper.rs"]
mod paper;

use std::fs::{self, File};
use std::io::ErrorKind;
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::path::Path;
use std::process::{Command, Stdio};

use eoc_worker::{Attempt, Error, Probe, Start, Worker, local_handshake};

#[derive(Debug)]
#[expect(dead_code, reason = "shown when a test fails")]
struct Failure(String);

type Result = std::result::Result<(), Failure>;

macro_rules! failures {
    ($($error:ty),+) => {$(
        impl From<$error> for Failure {
            fn from(error: $error) -> Self {
                Self(format!("{error:?}"))
            }
        }
    )+};
}

failures!(
    Error,
    eoc_worker::Failure,
    std::io::Error,
    std::string::FromUtf8Error
);

#[cfg(windows)]
const PROGRAM: &str = r"C:\Windows\System32\whoami.exe";
#[cfg(target_os = "linux")]
const PROGRAM: &str = "/bin/true";
#[cfg(target_os = "macos")]
const PROGRAM: &str = "/usr/bin/true";
#[cfg(windows)]
const NETWORK_DENIED: &[i32] = &[10013];
#[cfg(unix)]
const NETWORK_DENIED: &[i32] = &[libc::EPERM, libc::EACCES];
/// Access denied, and child process creation blocked by policy.
#[cfg(windows)]
const DENIED: &[i32] = &[5, 367];
#[cfg(unix)]
const DENIED: &[i32] = &[libc::EPERM, libc::EACCES];

fn start(mode: Start) -> std::result::Result<Worker, Error> {
    Worker::start(
        Path::new(env!("CARGO_BIN_EXE_eoc-worker")),
        mode,
        local_handshake(),
    )
}

#[test]
fn the_worker_cannot_reach_the_network_that_its_host_can_reach() -> Result {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    let probes = [
        Probe::Connect(listener.local_addr()?),
        Probe::Listen,
        Probe::Datagram(socket.local_addr()?),
    ];
    for probe in &probes {
        assert_eq!(probe.attempt(), Attempt::Allowed, "{probe:?}");
    }
    listener.accept()?;
    socket.recv(&mut [0; 64])?;
    listener.set_nonblocking(true)?;
    socket.set_nonblocking(true)?;
    for mode in [Start::OnDemand, Start::Idle, Start::Batch] {
        let mut worker = start(mode)?;
        if mode == Start::Idle {
            worker.takeover()?;
        }
        let session = worker.open_session()?;
        for probe in &probes {
            let result = worker.probe(session, probe)?;
            assert!(
                match result {
                    Attempt::Allowed => false,
                    Attempt::Denied(code) => NETWORK_DENIED.contains(&code),
                    Attempt::NoNetwork => cfg!(windows),
                },
                "{probe:?} {result:?}"
            );
        }
        worker.shutdown()?;
    }
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert_eq!(
        socket.recv(&mut [0; 64]).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    Ok(())
}

#[test]
fn the_worker_cannot_start_programs_or_touch_paths_even_next_to_a_granted_file() -> Result {
    // The temporary folder may be a network share, whose refusal would not prove local isolation.
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../.tools/tmp")
        .join(format!("eoc-isolation-{}", std::process::id()));
    fs::create_dir_all(&folder)?;
    let foreign = folder.join("foreign");
    let created = folder.join("created");
    fs::write(&foreign, b"not a document")?;
    let mut worker = start(Start::OnDemand)?;
    let session = worker.open_session()?;
    let document = worker.create_document(session, paper::DOCX)?;
    let granted = File::open(&foreign)?;
    worker.open_file(session, &granted)?;
    let home = std::env::home_dir().unwrap();
    let binary = folder.join("worker.exe");
    fs::copy(env!("CARGO_BIN_EXE_eoc-worker"), &binary)?;
    let probes = [
        Probe::Spawn(PROGRAM.into()),
        Probe::Spawn(binary),
        Probe::Read(foreign.clone()),
        Probe::List(folder.clone()),
        Probe::List(home),
        Probe::Create(created.clone()),
        Probe::Delete(foreign.clone()),
    ];
    let attempt = |worker: &mut Worker| -> Result {
        for probe in &probes {
            let result = worker.probe(session, probe)?;
            // Windows Server 2025 blocks the child process without setting an error code.
            let silent = cfg!(windows) && matches!(probe, Probe::Spawn(_));
            assert!(
                matches!(result, Attempt::Denied(code) if DENIED.contains(&code) || silent && code == 0),
                "{probe:?} {result:?}"
            );
        }
        Ok(())
    };
    attempt(&mut worker)?;
    // A replaced link brings a new pipe or socket and no further rights.
    worker.disconnect()?;
    worker.reconnect()?;
    attempt(&mut worker)?;
    assert!(!created.exists());
    assert_eq!(fs::read(&foreign)?, b"not a document");
    for probe in &probes {
        assert_eq!(probe.attempt(), Attempt::Allowed, "{probe:?}");
    }
    paper::objects(&mut worker, session, document, 0)?;
    worker.shutdown()?;
    drop(granted);
    fs::remove_dir_all(folder)?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
#[test]
fn an_allocation_above_the_process_ceiling_fails_and_the_worker_goes_on() -> Result {
    let mut worker = start(Start::OnDemand)?;
    let session = worker.open_session()?;
    let limit = eoc_worker::Quota::MemoryBytes.platform_default();
    assert_eq!(
        worker.probe(session, &Probe::Allocate(limit / 4))?,
        Attempt::Allowed
    );
    assert!(matches!(
        worker.probe(session, &Probe::Allocate(limit + (256 << 20)))?,
        Attempt::Denied(_)
    ));
    worker.create_document(session, paper::DOCX)?;
    worker.shutdown()?;
    Ok(())
}

const CHILD: &str = "EOC_PANIC_TEST_CHILD";

#[test]
fn a_panic_is_logged_by_position_without_its_text() -> Result {
    if std::env::var_os(CHILD).is_some() {
        let mut worker = start(Start::OnDemand)?;
        let session = worker.open_session()?;
        let panic = Probe::Panic("canarybody".into());
        assert!(worker.probe(session, &panic).is_err());
        return Ok(());
    }
    let output = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "a_panic_is_logged_by_position_without_its_text",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .stdin(Stdio::null())
        .output()?;
    let log = String::from_utf8(output.stderr)?;
    assert!(output.status.success(), "{log}");
    assert!(log.contains("stage=panic line="), "{log}");
    assert!(!log.contains("canarybody"), "{log}");
    Ok(())
}
