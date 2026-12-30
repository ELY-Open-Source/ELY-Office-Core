use super::Failure;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub identifier: Option<String>,
    pub text: String,
    pub settings: String,
}

pub(super) struct Captions {
    cues: Vec<Cue>,
    latest: Vec<u64>,
}

fn number(text: &str, width: usize) -> Option<u64> {
    (text.len() == width && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok())?
}

fn timestamp(text: &str) -> Option<u64> {
    let (left, ms) = text.split_once('.')?;
    let (minutes, s) = left.rsplit_once(':')?;
    let (hours, m) = match minutes.split_once(':') {
        Some((h, m)) if h.len() >= 2 => (number(h, h.len())?, m),
        Some(_) => return None,
        None => (0, minutes),
    };
    let s = number(s, 2)?;
    let m = number(m, 2)?;
    if m > 59 || s > 59 {
        return None;
    }
    hours
        .checked_mul(3_600_000)?
        .checked_add(m * 60_000 + s * 1000 + number(ms, 3)?)
}

fn cue(lines: &[&str]) -> Option<Cue> {
    let (identifier, timing, body) = match lines {
        [line, rest @ ..] if line.contains("-->") => (None, *line, rest),
        [id, line, rest @ ..] => (Some((*id).into()), *line, rest),
        _ => return None,
    };
    let (a, b) = timing.split_once("-->")?;
    let b = b.trim_start();
    let split = b.find(char::is_whitespace).unwrap_or(b.len());
    let start_ms = timestamp(a.trim())?;
    let end_ms = timestamp(&b[..split])?;
    if end_ms <= start_ms || body.iter().any(|s| s.contains("-->")) {
        return None;
    }
    Some(Cue {
        start_ms,
        end_ms,
        identifier,
        text: body.join("\n"),
        settings: b[split..].trim().to_owned(),
    })
}

impl Captions {
    pub(super) fn parse(raw: &[u8]) -> Result<Self, Failure> {
        let invalid = Failure::Caption;
        let text = std::str::from_utf8(raw).map_err(|_| invalid)?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        if text.contains('\0') {
            return Err(invalid);
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut lines = normalized.split('\n');
        let header = lines.next().ok_or(invalid)?;
        if header != "WEBVTT" && !header.starts_with("WEBVTT ") && !header.starts_with("WEBVTT\t")
            || header.contains("-->")
        {
            return Err(invalid);
        }
        for line in lines.by_ref() {
            if line.is_empty() {
                break;
            }
            if line.contains("-->") {
                return Err(invalid);
            }
        }
        let mut cues = Vec::new();
        let mut latest: Vec<u64> = Vec::new();
        let mut block = Vec::new();
        for line in lines.chain(std::iter::once("")) {
            if !line.is_empty() {
                block.push(line);
                continue;
            }
            let Some(&first) = block.first() else {
                continue;
            };
            if first == "NOTE"
                || first.starts_with("NOTE ")
                || first.starts_with("NOTE\t")
                || cues.is_empty()
                    && matches!(first, "STYLE" | "REGION")
                    && !block.iter().any(|l| l.contains("-->"))
            {
                block.clear();
                continue;
            }
            let value = cue(&block).ok_or(invalid)?;
            if cues
                .last()
                .is_some_and(|last: &Cue| last.start_ms > value.start_ms)
            {
                return Err(invalid);
            }
            latest.push(value.end_ms.max(latest.last().copied().unwrap_or(0)));
            cues.push(value);
            block.clear();
        }
        Ok(Self { cues, latest })
    }

    pub(super) fn at(&self, position_ms: u64) -> impl Iterator<Item = &Cue> {
        let first = self.latest.partition_point(|&end| end <= position_ms);
        self.cues[first..]
            .iter()
            .take_while(move |cue| cue.start_ms <= position_ms)
            .filter(move |cue| position_ms < cue.end_ms)
    }
}
