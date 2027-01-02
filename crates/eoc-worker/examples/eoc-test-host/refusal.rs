use std::io::{self, PipeReader, Read, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use eoc_worker::{Error, Start, Worker, local_handshake};
use serde_json::json;

use super::launch::{self, Child, Lifeline};
use super::paper::create;
use super::wire::{CONTROL_BYTES, Frame, Op, Status};
use super::{Case, Failure, Outcome, check, invalid};

const REQUEST: u64 = 4;

fn old_frame(case: &Case, document: u64) -> Result<Vec<u8>, Failure> {
    let mut body = Vec::new();
    let tag = match case.id {
        "process.reject_run_macro" => {
            let url = case.input["url"].as_str().ok_or_else(invalid)?;
            if !url.starts_with("macro:///") || url.len() + 4 != CONTROL_BYTES - 4 {
                return Err(invalid());
            }
            body.extend_from_slice(&(url.len() as u32).to_le_bytes());
            body.extend_from_slice(url.as_bytes());
            10
        }
        "process.reject_delete_read" => {
            if case.input["query"] != "ElySlides" {
                return Err(invalid());
            }
            let query = b".uno:ElySlides";
            body.extend_from_slice(&document.to_le_bytes());
            body.extend_from_slice(&(query.len() as u32).to_le_bytes());
            body.extend_from_slice(query);
            44
        }
        "process.reject_timed_waits" => 45,
        _ => return Err(invalid()),
    };
    if case.input["tag"] != tag || case.input["wire"] != 18 {
        return Err(invalid());
    }
    let mut frame = Vec::with_capacity(13 + body.len());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.push(tag);
    frame.extend_from_slice(&REQUEST.to_le_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

fn exchange(channel: &mut (impl Read + Write), request: Frame) -> Result<Frame, Error> {
    request.write(channel)?;
    let reply = loop {
        let next = Frame::read(channel, request.op.greeting())?;
        if next.op != Op::Event {
            break next;
        }
    };
    reply.status.check()?;
    if reply.op != request.op
        || reply.request != request.request
        || reply.generation == 0
        || (!request.op.greeting() && reply.generation != request.generation)
    {
        return Err(Error::Corrupt);
    }
    Ok(reply)
}

/// Reads to the end of the link. Changes reported before are no reply to the frame.
fn closed(channel: &mut impl Read, case: &Case) -> Outcome {
    loop {
        match Frame::read(channel, false) {
            Ok(frame) if frame.op == Op::Event => {}
            Ok(_) => return Err(Failure::assertion("reply", "unexpected_frame")),
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(Error::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
                ) =>
            {
                eprintln!(
                    "case={} stage=peer_close kind={:?} os={:?}",
                    case.id,
                    e.kind(),
                    e.raw_os_error()
                );
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// The worker refuses the frame by closing the link, then continues unchanged on the next one.
fn send(
    mut channel: impl Read + Write,
    key: u128,
    (mut lifeline, child): (Lifeline, &Mutex<Child>),
    case: &Case,
    control: bool,
) -> Outcome {
    let mut first = Frame::new(Op::Start, 1, 0);
    first.session = key;
    first.hello = Some(local_handshake());
    let ready = exchange(&mut channel, first)?;
    check(ready.hello == Some(local_handshake()), "negotiate", "build")?;
    let generation = ready.generation;
    let open = Frame::new(Op::OpenSession, 2, generation);
    let session = exchange(&mut channel, open)?.session;
    check(session != 0, "session", "empty")?;
    let request = |op, number, document, numbers: &[u64]| {
        let mut frame = Frame::new(op, number, generation);
        frame.session = session;
        frame.document = document;
        frame.payload = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
        frame
    };
    // A DOCX document with the transitional schema.
    let new = request(Op::CreateDocument, 1, 0, &[0, 0]);
    let document = exchange(&mut channel, new)?.document;
    check(document == 1, "document", "id")?;
    // A transaction at revision 0 with one operation, which adds a paragraph of four letters.
    let insert = |number| {
        let mut frame = request(Op::Apply, number, document, &[0, 0, 0, 0, 21, 1, 2, 0, 4]);
        frame.payload.extend(b"kept");
        frame
    };
    // What the document holds at revision 1.
    let inspect = |number| request(Op::Ask, number, document, &[0, 1, 0, 0]);
    let update = exchange(&mut channel, insert(2))?.payload.clone();
    let state = exchange(&mut channel, inspect(1))?.payload.clone();

    let mut bytes = old_frame(case, document)?;
    if control {
        let tag = bytes[4];
        bytes.clear();
        request(Op::CloseDocument, REQUEST, document, &[]).write(&mut bytes)?;
        bytes[4] = tag;
    }
    channel.write_all(&bytes)?;
    channel.flush()?;
    closed(&mut channel, case)?;

    let next = {
        let child = child
            .lock()
            .map_err(|_| Failure::assertion("resume", "lock"))?;
        lifeline.reopen(&child)?
    };
    let mut channel = next.channel;
    let mut again = Frame::new(Op::Resume, 1, generation);
    again.session = next.key;
    again.hello = Some(local_handshake());
    let resumed = exchange(&mut channel, again)?;
    // The worker holds its end now. This copy would hide the end of the link.
    #[cfg(unix)]
    drop(next.passed);
    check(
        resumed.generation == generation && resumed.hello == Some(local_handshake()),
        "resume",
        "terms",
    )?;
    let kept = exchange(&mut channel, inspect(2))?.payload.clone();
    check(kept == state, "resume", "document")?;
    // The same write again returns its first answer and changes nothing.
    let repeated = exchange(&mut channel, insert(2))?.payload.clone();
    check(repeated == update, "resume", "repeat")?;
    exchange(&mut channel, request(Op::CloseDocument, 3, document, &[]))?;
    let mut close = Frame::new(Op::CloseSession, 3, generation);
    close.session = session;
    exchange(&mut channel, close)?;
    exchange(&mut channel, Frame::new(Op::Shutdown, 4, generation))?;
    closed(&mut channel, case)
}

fn wait(child: &Mutex<Child>, mut errors: PipeReader) -> Result<Output, Failure> {
    let start = Instant::now();
    let status = loop {
        let mut child = child
            .lock()
            .map_err(|_| Failure::assertion("wait", "lock"))?;
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(10) {
            child.kill()?;
            child.wait()?;
            return Err(Error::Timeout.into());
        }
        drop(child);
        thread::sleep(Duration::from_millis(1));
    };
    let mut stderr = Vec::new();
    errors.read_to_end(&mut stderr)?;
    Ok(Output {
        status,
        stdout: Vec::new(),
        stderr,
    })
}

fn reject(program: &Path, case: &Case, control: bool) -> Outcome {
    let (mut command, channel, key) = launch::prepare(program)?;
    let secret = key.value;
    let (errors, writer) = io::pipe()?;
    command.errors = Some(writer);
    let mut child = command.spawn()?;
    drop(command);
    let identified = launch::identify(&mut child, key);
    let child = Mutex::new(child);
    let output = thread::scope(|scope| {
        let child = &child;
        let sender =
            scope.spawn(move || send(channel, secret, (identified?, child), case, control));
        let result = wait(child, errors);
        let sent = sender
            .join()
            .map_err(|_| Failure::assertion("send", "panic"))?;
        let output = result?;
        sent?;
        Ok::<_, Failure>(output)
    })?;
    let stage = if control { "control" } else { "wire18" };
    let log =
        std::str::from_utf8(&output.stderr).map_err(|_| Failure::assertion(stage, "encoding"))?;
    let mut lines = log.lines();
    let ready = lines
        .next()
        .and_then(|s| s.strip_prefix("stage=ready elapsed_us="));
    check(
        ready.is_some_and(|s| s.parse::<u128>().is_ok()),
        stage,
        "not_ready",
    )?;
    check(
        output.status.code() == Some(Status::Success as i32)
            && lines.next() == Some("stage=link_broken code=Corrupt")
            && lines.next() == Some("stage=exit status=Success")
            && lines.next().is_none(),
        stage,
        "exit",
    )?;
    eprintln!(
        "case={} stage={stage} status=Corrupt replies=0 document=unchanged",
        case.id
    );
    Ok(())
}

pub fn run(program: &Path, case: &Case) -> Outcome {
    check(!cfg!(debug_assertions), "profile", "debug_assertions")?;
    if case.before != json!({"profile":"release","session":"open","document":"blank","peer":"open"})
        || case.observe
            != json!({"paths":["wire18","control"],"status":"Corrupt","replies":0,"document":"unchanged","peer":"usable"})
        || case.failure
            != json!({"input":{"argv":["--dev"]},"reject":"Unauthorized","keep":"not_ready"})
    {
        return Err(invalid());
    }
    let mut peer = Worker::start(program, Start::OnDemand, local_handshake())?;
    let session = peer.open_session()?;
    let original = create(&mut peer, session)?;

    reject(program, case, false)?;
    reject(program, case, true)?;
    let output = Command::new(program)
        .arg("--dev")
        .env_clear()
        .stdin(Stdio::null())
        .output()?;
    check(
        output.status.code() == Some(Status::Unauthorized as i32)
            && output.stderr == b"stage=exit status=Unauthorized\n",
        "dev",
        "exit",
    )?;
    eprintln!("case={} stage=dev status=Unauthorized ready=0", case.id);
    let next = create(&mut peer, session)?;
    peer.close_document(session, original)?;
    peer.close_document(session, next)?;
    peer.close_session(session)?;
    peer.shutdown()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, PENDING, catalog};

    #[test]
    fn wire18_request_lengths_and_payloads_match_the_three_probes() {
        let cases = catalog(ACTIVE, &PENDING).unwrap();
        let document = 0xa8a7_a6a5_a4a3_a2a1;
        for (id, size, tag) in [
            ("process.reject_run_macro", 50, 10),
            ("process.reject_delete_read", 26, 44),
            ("process.reject_timed_waits", 0, 45),
        ] {
            let case = cases.iter().find(|c| c.id == id).unwrap();
            let frame = old_frame(case, document).unwrap();
            assert_eq!(frame.len(), 13 + usize::from(size));
            assert_eq!(&frame[..13], &[size, 0, 0, 0, tag, 4, 0, 0, 0, 0, 0, 0, 0]);
            match tag {
                10 => {
                    assert_eq!(&frame[13..17], &[46, 0, 0, 0]);
                    assert_eq!(
                        &frame[17..],
                        b"macro:///Eoc.Module1.RefusalTestNeverInstalled"
                    );
                }
                44 => {
                    assert_eq!(&frame[13..21], &document.to_le_bytes());
                    assert_eq!(&frame[21..25], &[14, 0, 0, 0]);
                    assert_eq!(&frame[25..], b".uno:ElySlides");
                }
                45 => assert!(frame[13..].is_empty()),
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn changing_a_probe_to_a_supported_operation_invalidates_the_input() {
        let mut cases = catalog(ACTIVE, &PENDING).unwrap();
        let case = cases
            .iter_mut()
            .find(|c| c.id == "process.reject_delete_read")
            .unwrap();
        case.input["tag"] = json!(Op::CloseDocument as u8);
        assert!(matches!(
            old_frame(case, 3),
            Err(Failure {
                stage: "manifest",
                ..
            })
        ));
    }
}
