use std::collections::BTreeMap;

use eoc_model::{ListSuffix, Marker, Model, ModelError, NumberFormat, Numbering, Object, ObjectId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListLabel {
    pub paragraph: ObjectId,
    pub text: String,
    pub counters: [Option<u32>; 9],
    pub suffix: ListSuffix,
    pub indent: i32,
    pub first_line: i32,
}

pub(crate) fn number(format: NumberFormat, value: u32) -> Result<String, ModelError> {
    if value == 0 || format == NumberFormat::Decimal {
        return Ok(value.to_string());
    }
    if matches!(
        format,
        NumberFormat::UpperLetter | NumberFormat::LowerLetter
    ) {
        let first = if format == NumberFormat::UpperLetter {
            b'A'
        } else {
            b'a'
        };
        let c = (first + ((value - 1) % 26) as u8) as char;
        let repeats = value.div_ceil(26);
        if repeats > 4096 {
            return Err(ModelError::ResourceLimit);
        }
        return Ok(c.to_string().repeat(repeats as usize));
    }
    let mut result = String::new();
    let mut left = value;
    if left > 3_999_999 {
        return Err(ModelError::ResourceLimit);
    }
    for (n, s) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while left >= n {
            result.push_str(s);
            left -= n;
        }
    }
    if format == NumberFormat::LowerRoman {
        result.make_ascii_lowercase();
    }
    Ok(result)
}

fn next_label(
    list: &Numbering,
    counts: &mut [Option<u32>; 9],
    budget: &mut usize,
) -> Result<String, ModelError> {
    let level = usize::from(list.level);
    let rule = &list.levels[level];
    counts[level] = Some(match (list.restart, counts[level]) {
        (Some(value), _) => value,
        (None, None) => rule.start,
        (None, Some(n)) => n.checked_add(1).ok_or(ModelError::ResourceLimit)?,
    });
    for (i, child) in list.levels.iter().enumerate().skip(level + 1) {
        if child.restart_after.unwrap_or(i as u8) == list.level + 1 {
            counts[i] = None;
        }
    }
    let mut result = String::new();
    let mut append = |v: &str| -> Result<(), ModelError> {
        *budget = budget
            .checked_sub(v.len())
            .ok_or(ModelError::ResourceLimit)?;
        result
            .try_reserve(v.len())
            .map_err(|_| ModelError::ResourceLimit)?;
        result.push_str(v);
        Ok(())
    };
    if rule.marker == Marker::Bullet {
        append(&rule.pattern)?;
        return Ok(result);
    }
    let mut rest = rule.pattern.as_str();
    while let Some((prefix, tail)) = rest.split_once('%') {
        append(prefix)?;
        if let Some(&digit @ b'1'..=b'9') = tail.as_bytes().first() {
            let index = usize::from(digit - b'1');
            if index <= level {
                let item = &list.levels[index];
                match item.marker {
                    Marker::Bullet => append(&item.pattern)?,
                    Marker::Number(kind) => {
                        append(&number(kind, counts[index].unwrap_or(item.start))?)?
                    }
                }
            }
            rest = &tail[1..];
        } else {
            append("%")?;
            rest = tail;
        }
    }
    append(rest)?;
    Ok(result)
}

pub fn list_labels(model: &Model) -> Result<Vec<ListLabel>, ModelError> {
    let mut counts = BTreeMap::new();
    let mut budget = 256 * 1024 * 1024;
    let mut labels = Vec::new();
    for &id in model.order() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        let (_, flow) = model.resolved_paragraph(id)?;
        let Some(list) = &flow.numbering else {
            continue;
        };
        let state = counts
            .entry((list.instance.clone(), list.levels.clone()))
            .or_default();
        let style = &list.levels[usize::from(list.level)];
        labels.push(ListLabel {
            paragraph: id,
            text: next_label(list, state, &mut budget)?,
            counters: *state,
            suffix: style.suffix,
            indent: flow.start.unwrap_or(style.indent),
            first_line: flow.first_line.unwrap_or(style.first_line),
        });
    }
    Ok(labels)
}
