//! Changed text over runs that keep their own formatting.
use std::ops::Range;

/// The new text of every run that changes. New characters take the format of the first run they replace or follow.
pub(crate) fn spread(old: &str, new: &str, runs: &[Range<usize>]) -> Vec<Option<String>> {
    let same = |a: &mut dyn Iterator<Item = char>, b: &mut dyn Iterator<Item = char>| -> usize {
        a.zip(b)
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum()
    };
    let prefix = same(&mut old.chars(), &mut new.chars());
    let suffix = same(
        &mut old[prefix..].chars().rev(),
        &mut new[prefix..].chars().rev(),
    );
    let cut = prefix..old.len() - suffix;
    let mut added = Some(&new[prefix..new.len() - suffix]);
    if cut.is_empty() && added == Some("") {
        return vec![None; runs.len()];
    }
    runs.iter()
        .map(|run| {
            let here = run.contains(&cut.start) || cut.is_empty() && cut.start <= run.end;
            let inside = if here { added.take() } else { None };
            let gone = cut.start.clamp(run.start, run.end)..cut.end.clamp(run.start, run.end);
            (inside.is_some() || !gone.is_empty()).then(|| {
                [
                    &old[run.start..gone.start],
                    inside.unwrap_or_default(),
                    &old[gone.end..run.end],
                ]
                .concat()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::spread;

    #[test]
    fn new_text_joins_the_first_run_it_touches() {
        let runs = [0..3, 3..3, 3..9];
        let split = |new| spread("one形势", new, &runs);
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(split("one形势"), [None, None, None]);
        assert_eq!(split("one形"), [None, None, some("形")]);
        assert_eq!(split("one 形势"), [some("one "), None, None]);
        assert_eq!(split("Xone形势"), [some("Xone"), None, None]);
        assert_eq!(split("oX势"), [some("oX"), None, some("势")]);
        assert_eq!(split("形势one"), [some("形势one"), None, some("")]);
        assert_eq!(split(""), [some(""), None, some("")]);
        assert_eq!(split("one形势!"), [None, None, some("形势!")]);
    }
}
