use std::io::{self, PipeReader, Read, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use eoc_worker::{Error, Start, Worker, local_handshake};
use serde_json::json;

use super::launch::{self, Child};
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
    let reply = Frame::read(channel, request.op.greeting())?;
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

fn send(mut channel: impl Read + Write, key: u128, case: &Case, control: bool) -> Outcome {
    let mut first = Frame::new(Op::Start, 1, 0);
    first.session = key;
    first.hello = Some(local_handshake());
    let ready = exchange(&mut channel, first)?;
    check(ready.hello == Some(local_handshake()), "negotiate", "build")?;
    let open = Frame::new(Op::OpenSession, 2, ready.generation);
    let session = exchange(&mut channel, open)?.session;
    check(session != 0, "session", "empty")?;
    let mut new = Frame::new(Op::NewDocument, 1, ready.generation);
    new.session = session;
    let document = exchange(&mut channel, new)?.document;
    check(document == 1, "document", "id")?;
    let mut bytes = old_frame(case, document)?;
    if control {
        let tag = bytes[4];
        let mut request = Frame::new(Op::CloseDocument, REQUEST, ready.generation);
        request.session = session;
        request.document = document;
        bytes.clear();
        request.write(&mut bytes)?;
        bytes[4] = tag;
    }
    channel.write_all(&bytes)?;
    channel.flush()?;
    match channel.read(&mut [0]) {
        Ok(0) => Ok(()),
        Ok(_) => Err(Failure::assertion("reply", "unexpected_bytes")),
        Err(e)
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
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

fn wait(mut child: Child, mut errors: PipeReader) -> Result<Output, Failure> {
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() > Duration::from_secs(10) {
            child.kill()?;
            child.wait()?;
            return Err(Error::Timeout.into());
        }
        thread::sleep(Duration::from_millis(1));
    }
    let mut stderr = Vec::new();
    errors.read_to_end(&mut stderr)?;
    Ok(Output {
        status: child.wait()?,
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
    let output = thread::scope(|scope| {
        let sender = scope.spawn(move || {
            let _lifeline = identified?;
            send(channel, secret, case, control)
        });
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
        output.status.code() == Some(Status::Corrupt as i32)
            && lines.next() == Some("stage=exit status=Corrupt")
            && lines.next().is_none(),
        stage,
        "exit",
    )?;
    eprintln!("case={} stage={stage} status=Corrupt replies=0", case.id);
    Ok(())
}

pub fn run(program: &Path, case: &Case) -> Outcome {
    check(!cfg!(debug_assertions), "profile", "debug_assertions")?;
    if case.before != json!({"profile":"release","session":"open","document":"blank","peer":"open"})
        || case.observe
            != json!({"paths":["wire18","control"],"status":"Corrupt","replies":0,"peer":"usable"})
        || case.failure
            != json!({"input":{"argv":["--dev"]},"reject":"Unauthorized","keep":"not_ready"})
    {
        return Err(invalid());
    }
    let mut peer = Worker::start(program, Start::OnDemand, local_handshake())?;
    let session = peer.open_session()?;
    let original = peer.new_document(session)?;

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
    let next = peer.new_document(session)?;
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
