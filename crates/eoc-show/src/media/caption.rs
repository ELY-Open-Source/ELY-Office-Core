use super::Failure;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub identifier: Option<String>,
    pub text: String,
    pub settings: String,
}

fn reference(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "nbsp" => Some('\u{a0}'),
        "lrm" => Some('\u{200e}'),
        "rlm" => Some('\u{200f}'),
        _ => {
            let digits = name.strip_prefix('#')?;
            let code = match digits.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => digits.parse().ok()?,
            };
            char::from_u32(code).filter(|c| *c != '\0')
        }
    }
}

impl Cue {
    /// The words to show, without WebVTT tags and with character references resolved.
    pub fn plain_text(&self) -> String {
        let mut output = String::with_capacity(self.text.len());
        let mut rest = self.text.as_str();
        while let Some(at) = rest.find(['<', '&']) {
            output.push_str(&rest[..at]);
            rest = &rest[at..];
            if rest.starts_with('<') {
                rest = rest.find('>').map_or("", |end| &rest[end + 1..]);
                continue;
            }
            let found = rest
                .find(';')
                .and_then(|end| Some((reference(&rest[1..end])?, end)));
            if let Some((value, end)) = found {
                output.push(value);
                rest = &rest[end + 1..];
            } else {
                output.push('&');
                rest = &rest[1..];
            }
        }
        output.push_str(rest);
        output
    }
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
            cues.push(value);
            block.clear();
        }
        cues.sort_by_key(|cue: &Cue| (cue.start_ms, std::cmp::Reverse(cue.end_ms)));
        for cue in &cues {
            latest.push(cue.end_ms.max(latest.last().copied().unwrap_or(0)));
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
