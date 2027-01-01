//! Each round talks to one engine process. Requests are JSON lines. A reply is a JSON line and its payload.
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::operation::{Artifact, Keyed, parse};
use crate::sampling::Failure;

const PAYLOAD_LIMIT: usize = 1 << 30;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub artifact: Option<Artifact>,
    /// Values compared with the manifest's expectations.
    pub facts: Map<String, Value>,
    /// The code paths, thread counts and amounts of work that were actually used.
    pub path: Map<String, Value>,
    pub payload: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Refused(String),
    Wrong(String),
    /// A cancelled task had already finished, which is no sample of cancellation.
    Raced,
}

pub type Outcome = Result<Reply, Refusal>;

pub fn write(out: &mut impl Write, outcome: &Outcome) -> io::Result<()> {
    let (head, payload): (_, &[u8]) = match outcome {
        Ok(reply) => (
            json!({
                "status": "ok", "artifact": reply.artifact.map(Keyed::key), "facts": reply.facts,
                "path": reply.path, "bytes": reply.payload.len(),
            }),
            &reply.payload,
        ),
        Err(Refusal::Refused(code)) => (json!({"status": "refused", "code": code}), &[]),
        Err(Refusal::Wrong(code)) => (json!({"status": "wrong", "code": code}), &[]),
        Err(Refusal::Raced) => (json!({"status": "raced"}), &[]),
    };
    writeln!(out, "{head}")?;
    out.write_all(payload)?;
    out.flush()
}

/// None at the end of the stream. Text a program prints before its first reply is skipped.
fn read(input: &mut impl BufRead, first: bool) -> io::Result<Option<Outcome>> {
    let mut line = String::new();
    loop {
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if !first || line.starts_with('{') {
            break;
        }
        line.clear();
    }
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let head: Value = serde_json::from_str(&line)?;
    let code = || {
        let code = head["code"].as_str().ok_or_else(invalid)?;
        Ok::<_, io::Error>(code.to_owned())
    };
    Ok(Some(match head["status"].as_str() {
        Some("ok") => {
            let size = head["bytes"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n <= PAYLOAD_LIMIT)
                .ok_or_else(invalid)?;
            let mut payload = vec![0; size];
            input.read_exact(&mut payload)?;
            let artifact = match &head["artifact"] {
                Value::Null => None,
                key => Some(key.as_str().and_then(parse).ok_or_else(invalid)?),
            };
            let map = |key: &str| head[key].as_object().cloned().ok_or_else(invalid);
            Ok(Reply {
                artifact,
                facts: map("facts")?,
                path: map("path")?,
                payload,
            })
        }
        Some("refused") => Err(Refusal::Refused(code()?)),
        Some("wrong") => Err(Refusal::Wrong(code()?)),
        Some("raced") => Err(Refusal::Raced),
        _ => return Err(invalid()),
    }))
}

#[derive(Clone, Debug)]
pub struct Program {
    pub path: PathBuf,
    pub args: Vec<String>,
    /// Executables of another application behind this program. It then reports its own intervals.
    pub processes: Vec<String>,
    /// Expected values that the other application has no way to state.
    pub unreported: Vec<String>,
}

pub struct Engine {
    child: Child,
    input: ChildStdin,
    replies: Receiver<io::Result<(Outcome, Instant)>>,
}

impl Engine {
    pub fn spawn(program: &Program, folder: &Path) -> io::Result<Self> {
        let mut child = Command::new(&program.path)
            .args(&program.args)
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let (sender, replies) = mpsc::channel();
        thread::Builder::new()
            .name("replies".into())
            .spawn(move || {
                let mut output = BufReader::with_capacity(1 << 20, output);
                let mut first = true;
                loop {
                    let message = match read(&mut output, first) {
                        // The endpoint is the moment the driver holds the complete result.
                        Ok(Some(outcome)) => Ok((outcome, Instant::now())),
                        Ok(None) => break,
                        Err(error) => Err(error),
                    };
                    first = false;
                    let ended = message.is_err();
                    if sender.send(message).is_err() || ended {
                        break;
                    }
                }
            })?;
        Ok(Self {
            child,
            input,
            replies,
        })
    }

    fn died(&mut self) -> Failure {
        // The pipe closes slightly before the exit status becomes available.
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            match self.child.try_wait() {
                Ok(Some(status)) => return Failure::Crashed(status.code()),
                Ok(None) => thread::sleep(Duration::from_millis(5)),
                Err(error) => return Failure::Unknown(error.kind().to_string()),
            }
        }
        Failure::Unknown("closed".into())
    }

    /// Returns the reply with the moments the request was issued and the result was complete.
    pub fn request(
        &mut self,
        message: &Value,
        timeout: Duration,
        phase: &'static str,
    ) -> Result<(Reply, Instant, Instant), Failure> {
        let line = format!("{message}\n");
        let sent = Instant::now();
        if self
            .input
            .write_all(line.as_bytes())
            .and_then(|()| self.input.flush())
            .is_err()
        {
            return Err(self.died());
        }
        match self.replies.recv_timeout(timeout) {
            Ok(Ok((Ok(reply), at))) => Ok((reply, sent, at)),
            Ok(Ok((Err(Refusal::Refused(code)), _))) => Err(Failure::Refused(code)),
            Ok(Ok((Err(Refusal::Wrong(code)), _))) => Err(Failure::WrongResult(code)),
            Ok(Ok((Err(Refusal::Raced), _))) => Err(Failure::Raced),
            Ok(Err(error)) => Err(Failure::Unknown(error.kind().to_string())),
            Err(RecvTimeoutError::Timeout) => Err(Failure::Timeout(phase)),
            Err(RecvTimeoutError::Disconnected) => Err(self.died()),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // The process may have ended already. Waiting releases it in both cases.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_survive_the_pipe_with_their_payload() {
        let reply = Reply {
            artifact: Some(Artifact::Pixels),
            facts: Map::from_iter([("pages".into(), json!(3))]),
            path: Map::from_iter([("threads".into(), json!(2))]),
            payload: b"{\n}\n".to_vec(),
        };
        let mut wire = Vec::new();
        for outcome in [
            Ok(reply.clone()),
            Err(Refusal::Refused("1".into())),
            Err(Refusal::Wrong("2".into())),
            Err(Refusal::Raced),
        ] {
            write(&mut wire, &outcome).unwrap();
            let mut input = wire.as_slice();
            assert_eq!(read(&mut input, false).unwrap(), Some(outcome));
            assert_eq!(read(&mut input, false).unwrap(), None);
            wire.clear();
        }
        write(&mut wire, &Ok(reply)).unwrap();
        wire.pop();
        assert!(read(&mut wire.as_slice(), false).is_err());
        assert!(read(&mut &b"{\"status\":\"ok\"}\n"[..], false).is_err());
        assert!(read(&mut &b"1\n"[..], false).is_err());
        let banner = b"\nbanner\n{\"status\":\"raced\"}\n";
        let raced = read(&mut &banner[..], true).unwrap();
        assert_eq!(raced, Some(Err(Refusal::Raced)));
    }
}
