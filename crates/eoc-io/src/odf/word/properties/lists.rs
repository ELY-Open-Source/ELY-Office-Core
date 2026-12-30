//! ODF 1.4 Part 3 §5.3. The first list's xml:id names a sequence across interruptions.
use std::sync::Arc;

use eoc_model::{ListLevel, Marker, Numbering, Object};

use super::*;
use flow::lists::{Lists, XML, fresh, outer, reserved};

struct Series {
    levels: Arc<[ListLevel]>,
    first: String,
    last: Option<String>,
    style: Option<String>,
}

struct Group<'a, 'i> {
    last: Node<'a, 'i>,
    level: u8,
    first: String,
}

fn close(group: Group<'_, '_>, edits: &mut Edits) {
    let at = group.last.range().end;
    edits.replace(
        at..at,
        "</text:list-item></text:list>".repeat(usize::from(group.level) + 1),
    );
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn restart(number: &Numbering) -> Result<Option<String>> {
    if number.restart.is_some() && number.levels[usize::from(number.level)].marker == Marker::Bullet
    {
        return Err(Error::Unrepresentable);
    }
    Ok(number.restart.map(|value| value.to_string()))
}

fn item(number: &Numbering) -> Result<String> {
    Ok(match restart(number)? {
        Some(start) => format!(r#"<text:list-item text:start-value="{start}">"#),
        None => "<text:list-item>".into(),
    })
}

fn begin(
    list: &mut Series,
    number: &Numbering,
    used: &mut BTreeSet<String>,
    next: &mut u32,
) -> Result<String> {
    let style = list.style.as_deref().ok_or(Error::Unrepresentable)?;
    let (id, link) = if let Some(previous) = &list.last {
        (
            fresh(used, next)?,
            format!(r#" text:continue-list="{}""#, xml::escape(previous)?),
        )
    } else {
        (list.first.clone(), String::new())
    };
    list.last = Some(id.clone());
    let mut result = format!(
        r#"<text:list xmlns:text="{TEXT}" xml:id="{}" text:style-name="{}"{link}>"#,
        xml::escape(&id)?,
        xml::escape(style)?
    );
    result.push_str(&"<text:list-item><text:list>".repeat(usize::from(number.level)));
    result.push_str(&item(number)?);
    Ok(result)
}

fn advance(previous: u8, number: &Numbering) -> Result<String> {
    let mut result = String::new();
    if previous < number.level {
        result.push_str("<text:list>");
        result.push_str(
            &"<text:list-item><text:list>".repeat(usize::from(number.level - previous - 1)),
        );
    } else {
        result.push_str(
            &"</text:list-item></text:list>".repeat(usize::from(previous - number.level)),
        );
        result.push_str("</text:list-item>");
    }
    result.push_str(&item(number)?);
    Ok(result)
}

fn preserve(
    p: Node<'_, '_>,
    old: &Numbering,
    desired: &Numbering,
    edits: &mut Edits,
) -> Result<()> {
    if old == desired {
        return Ok(());
    }
    if old.levels != desired.levels
        || old.level != desired.level
        || old.instance != desired.instance
    {
        return Err(Error::Unrepresentable);
    }
    let parent = p.parent_element().ok_or(Error::InvalidXml)?;
    let start = restart(desired)?;
    attributes(
        parent,
        TEXT,
        "text",
        &[("start-value", start.as_deref())],
        edits,
    )
}

fn define(
    styles: &mut Styles<'_, '_>,
    levels: &[ListLevel],
    cache: &mut BTreeMap<String, String>,
) -> Result<String> {
    let xml = flow::levels::xml(levels)?;
    if let Some(name) = cache.get(&xml) {
        return Ok(name.clone());
    }
    let name = styles.name();
    styles.add(&format!(
        r#"<text:list-style xmlns:text="{TEXT}" xmlns:style="{STYLE}" xmlns:fo="{FO}" style:name="{name}">{xml}</text:list-style>"#
    ))?;
    cache.insert(xml, name.clone());
    Ok(name)
}

pub(super) fn write<'a, 'i>(
    body: Node<'a, 'i>,
    sheet: Option<Node<'a, 'i>>,
    after: &Model,
    ids: &[ObjectId],
    touched: &[usize],
    styles: &mut Styles<'a, 'i>,
    edits: &mut Edits,
) -> Result<BTreeMap<usize, String>> {
    let lists = Lists::new(body, sheet)?;
    let mut renamed = BTreeMap::new();
    let mut series: BTreeMap<String, Vec<Series>> = BTreeMap::new();
    let mut group: Option<Group<'a, 'i>> = None;
    let mut used = reserved(body.document().root_element());
    let mut next = 0;
    let mut cache = BTreeMap::new();
    let mut targets = touched.iter().copied().peekable();
    for (index, p) in units(body).enumerate() {
        let dirty = targets.next_if_eq(&index).is_some();
        let id = *ids.get(index).ok_or(Error::Unrepresentable)?;
        let number = if matches!(after.object(id)?, Object::Paragraph(_)) {
            after.paragraph_properties(id)?.flow.numbering.as_ref()
        } else {
            None
        };
        let wrapper = outer(p);
        let continuing = group.as_ref().is_some_and(|prev| {
            wrapper.is_none()
                && dirty
                && prev.last.parent_element() == p.parent_element()
                && number.is_some_and(|n| {
                    series.get(&n.instance).is_some_and(|items| {
                        items
                            .iter()
                            .any(|item| item.first == prev.first && item.levels == n.levels)
                    })
                })
                && body.document().input_text()[prev.last.range().end..p.range().start]
                    .trim()
                    .is_empty()
        });
        if !continuing && let Some(prev) = group.take() {
            close(prev, edits);
        }
        if let Some(source) = wrapper {
            let Some(number) = number else {
                if dirty && lists.read(p)?.is_some() {
                    return Err(Error::Unrepresentable);
                }
                continue;
            };
            let old = lists.read(p)?.ok_or(Error::Unrepresentable)?;
            if dirty {
                preserve(p, &old, number, edits)?;
            }
            let known = series.entry(number.instance.clone()).or_default();
            let last = source.attribute((XML, "id")).map(str::to_owned);
            if let Some(existing) = known.iter_mut().find(|n| n.levels == number.levels) {
                existing.last = last;
            } else {
                known.push(Series {
                    first: number.instance.clone(),
                    levels: Arc::clone(&number.levels),
                    last,
                    style: source.attribute((TEXT, "style-name")).map(str::to_owned),
                });
            }
            continue;
        }
        let Some(number) = number else { continue };
        if !dirty {
            return Err(Error::Unrepresentable);
        }
        let known = series.entry(number.instance.clone()).or_default();
        let list = if let Some(at) = known.iter().position(|n| n.levels == number.levels) {
            &mut known[at]
        } else {
            let first = if valid_name(&number.instance) && used.insert(number.instance.clone()) {
                number.instance.clone()
            } else {
                fresh(&mut used, &mut next)?
            };
            let style = define(styles, &number.levels, &mut cache)?;
            known.push(Series {
                levels: Arc::clone(&number.levels),
                first,
                last: None,
                style: Some(style),
            });
            known.last_mut().ok_or(Error::Unrepresentable)?
        };
        if list.first != number.instance {
            renamed.insert(index, list.first.clone());
        }
        let prefix = if let Some(previous) = &group {
            advance(previous.level, number)?
        } else {
            begin(list, number, &mut used, &mut next)?
        };
        charge(&mut styles.budget, prefix.len())?;
        let at = p.range().start;
        edits.replace(at..at, prefix);
        group = Some(Group {
            last: p,
            level: number.level,
            first: list.first.clone(),
        });
    }
    if let Some(group) = group {
        close(group, edits);
    }
    Ok(renamed)
}
