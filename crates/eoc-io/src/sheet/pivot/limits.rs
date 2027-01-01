//! Filters by label, date and value, and sorting by value, ECMA-376 Part 1 §§18.10.1.33, 18.10.1.7.
use eoc_model::{
    PivotFieldKey, PivotItem, PivotLimit, PivotRule, PivotSortKey, PivotTest, PivotTop,
};
use roxmltree::Node;

use super::{Bound, attr, child, children, count, flag, index, known, number};
use crate::{Error, Result, xml};

/// The field number that stands for the values.
const VALUES: u32 = 4_294_967_294;

const TESTS: [(PivotTest, &str, &str); 14] = [
    (PivotTest::Equal, "Equal", "Equal"),
    (PivotTest::NotEqual, "NotEqual", "NotEqual"),
    (PivotTest::Greater, "GreaterThan", "NewerThan"),
    (
        PivotTest::GreaterOrEqual,
        "GreaterThanOrEqual",
        "NewerThanOrEqual",
    ),
    (PivotTest::Less, "LessThan", "OlderThan"),
    (
        PivotTest::LessOrEqual,
        "LessThanOrEqual",
        "OlderThanOrEqual",
    ),
    (PivotTest::Between, "Between", "Between"),
    (PivotTest::NotBetween, "NotBetween", "NotBetween"),
    (PivotTest::Begins, "BeginsWith", ""),
    (PivotTest::NotBegins, "NotBeginsWith", ""),
    (PivotTest::Ends, "EndsWith", ""),
    (PivotTest::NotEnds, "NotEndsWith", ""),
    (PivotTest::Contains, "Contains", ""),
    (PivotTest::NotContains, "NotContains", ""),
];

pub(super) fn key(bound: &Bound, slot: usize) -> Result<PivotFieldKey> {
    let field = bound.fields.get(slot).ok_or(Error::InvalidXml)?;
    Ok(PivotFieldKey {
        field: field.source,
        name: field.texts.as_ref().and_then(|texts| texts.name.clone()),
    })
}

/// The amounts a filter compares with. Two of them form a range.
fn amounts(filter: Node<'_, '_>) -> Result<Vec<f64>> {
    let area = child(filter, "autoFilter")?.ok_or(Error::InvalidXml)?;
    known(area, &["ref"], &["filterColumn"])?;
    let column = child(area, "filterColumn")?.ok_or(Error::InvalidXml)?;
    known(column, &["colId"], &["customFilters", "top10", "filters"])?;
    if let Some(list) = child(column, "customFilters")? {
        known(list, &["and"], &["customFilter"])?;
        return children(list, "customFilter")
            .map(|node| {
                known(node, &["operator", "val"], &[])?;
                xml::finite_number(attr(node, "val")?)
            })
            .collect();
    }
    let value = if let Some(top) = child(column, "top10")? {
        known(top, &["top", "percent", "val", "filterVal"], &[])?;
        attr(top, "val")?
    } else {
        let list = child(column, "filters")?.ok_or(Error::Unsupported)?;
        known(list, &[], &["filter"])?;
        let mut items = children(list, "filter");
        let item = items.next().ok_or(Error::InvalidXml)?;
        known(item, &["val"], &[])?;
        if items.next().is_some() {
            return Err(Error::Unsupported);
        }
        attr(item, "val")?
    };
    Ok(vec![xml::finite_number(value)?])
}

pub(super) fn read(filter: Node<'_, '_>, bound: &Bound) -> Result<PivotLimit> {
    known(
        filter,
        &[
            "fld",
            "type",
            "evalOrder",
            "id",
            "name",
            "iMeasureFld",
            "stringValue1",
            "stringValue2",
        ],
        &["autoFilter"],
    )?;
    if filter
        .attribute("evalOrder")
        .is_some_and(|order| order != "-1")
    {
        return Err(Error::Unsupported);
    }
    let field = key(bound, index(filter, "fld")?)?;
    let kind = attr(filter, "type")?;
    let range = || {
        let amounts = amounts(filter)?;
        let first = *amounts.first().ok_or(Error::InvalidXml)?;
        Ok::<_, Error>([first, amounts.get(1).copied().unwrap_or(first)])
    };
    let measure = || number(attr(filter, "iMeasureFld")?);
    let test = |name: &str, dates: bool| {
        let same = |entry: &&(PivotTest, &str, &str)| name == if dates { entry.2 } else { entry.1 };
        let found = TESTS.iter().filter(|_| !name.is_empty()).find(same);
        found.map(|entry| entry.0).ok_or(Error::Unsupported)
    };
    let rule = if let Some(name) = kind.strip_prefix("caption") {
        let text = |name| filter.attribute(name).unwrap_or_default().to_owned();
        PivotRule::Labels {
            test: test(name, false)?,
            first: text("stringValue1"),
            second: text("stringValue2"),
        }
    } else if let Some(name) = kind.strip_prefix("value") {
        let [first, second] = range()?;
        PivotRule::Values {
            measure: measure()?,
            test: test(name, false)?,
            first: PivotItem::number(first)?,
            second: PivotItem::number(second)?,
        }
    } else if let Some(name) = kind.strip_prefix("date") {
        let [first, second] = range()?;
        let day = |n: f64| {
            let whole = n.fract() == 0. && (0. ..=3_000_000.).contains(&n);
            whole.then_some(n as i32).ok_or(Error::Unsupported)
        };
        PivotRule::Dates {
            test: test(name, true)?,
            first: day(first)?,
            second: day(second)?,
        }
    } else if let Some(top) = match kind {
        "count" => Some(PivotTop::Count),
        "percent" => Some(PivotTop::Percent),
        "sum" => Some(PivotTop::Sum),
        _ => None,
    } {
        let area = child(filter, "autoFilter")?.ok_or(Error::InvalidXml)?;
        let column = child(area, "filterColumn")?.ok_or(Error::InvalidXml)?;
        let node = child(column, "top10")?.ok_or(Error::InvalidXml)?;
        PivotRule::Top {
            measure: measure()?,
            kind: top,
            bottom: flag(node, "top")? == Some(false),
            amount: PivotItem::number(range()?[0])?,
        }
    } else {
        // Filters such as "today" need a clock.
        let (part, number) = kind.split_at_checked(1).ok_or(Error::InvalidXml)?;
        match (part, number.parse::<u8>()) {
            ("Q", Ok(number @ 1..=4)) => PivotRule::Quarter(number),
            ("M", Ok(number @ 1..=12)) => PivotRule::Month(number),
            _ => return Err(Error::Unsupported),
        }
    };
    Ok(PivotLimit { field, rule })
}

/// The type of a rule, its own attributes and the filter that Excel stores beside them.
pub(super) fn parts(
    rule: &PivotRule,
    name: impl Fn(&str) -> Result<String>,
) -> Result<[String; 3]> {
    let entry = |test: PivotTest| {
        let found = TESTS.iter().find(|entry| entry.0 == test);
        found.ok_or(Error::Unrepresentable)
    };
    let custom = |test: PivotTest, first: &str, second: &str| {
        let operator = |operator: &str, value: &str| {
            let operator = match operator {
                "" => String::new(),
                other => format!(r#" operator="{other}""#),
            };
            format!(r#"<customFilter{operator} val="{value}"/>"#)
        };
        let any = |prefix: &str, suffix: &str| format!("{prefix}{first}{suffix}");
        let (and, body) = match test {
            PivotTest::Equal => (false, operator("", first)),
            PivotTest::NotEqual => (false, operator("notEqual", first)),
            PivotTest::Greater => (false, operator("greaterThan", first)),
            PivotTest::GreaterOrEqual => (false, operator("greaterThanOrEqual", first)),
            PivotTest::Less => (false, operator("lessThan", first)),
            PivotTest::LessOrEqual => (false, operator("lessThanOrEqual", first)),
            PivotTest::Between => (
                true,
                operator("greaterThanOrEqual", first) + &operator("lessThanOrEqual", second),
            ),
            PivotTest::NotBetween => (
                false,
                operator("lessThan", first) + &operator("greaterThan", second),
            ),
            PivotTest::Begins => (false, operator("", &any("", "*"))),
            PivotTest::NotBegins => (false, operator("notEqual", &any("", "*"))),
            PivotTest::Ends => (false, operator("", &any("*", ""))),
            PivotTest::NotEnds => (false, operator("notEqual", &any("*", ""))),
            PivotTest::Contains => (false, operator("", &any("*", "*"))),
            PivotTest::NotContains => (false, operator("notEqual", &any("*", "*"))),
        };
        let and = if and { r#" and="1""# } else { "" };
        format!("<customFilters{and}>{body}</customFilters>")
    };
    let number = |item: &PivotItem| {
        let number = item.as_number().ok_or(Error::Unrepresentable)?;
        Ok::<_, Error>(number.to_string())
    };
    Ok(match rule {
        PivotRule::Labels {
            test,
            first,
            second,
        } => {
            let (first, second) = (name(first)?, name(second)?);
            let mut own = format!(r#" stringValue1="{first}""#);
            if matches!(test, PivotTest::Between | PivotTest::NotBetween) {
                own.push_str(&format!(r#" stringValue2="{second}""#));
            }
            let filter = if *test == PivotTest::Equal {
                format!(r#"<filters><filter val="{first}"/></filters>"#)
            } else {
                custom(*test, &first, &second)
            };
            [format!("caption{}", entry(*test)?.1), own, filter]
        }
        PivotRule::Dates {
            test,
            first,
            second,
        } => [
            format!("date{}", entry(*test)?.2),
            String::new(),
            custom(*test, &first.to_string(), &second.to_string()),
        ],
        PivotRule::Quarter(part) => {
            let kind = format!("Q{part}");
            let filter = format!(r#"<dynamicFilter type="{kind}"/>"#);
            [kind, String::new(), filter]
        }
        PivotRule::Month(part) => {
            let kind = format!("M{part}");
            let filter = format!(r#"<dynamicFilter type="{kind}"/>"#);
            [kind, String::new(), filter]
        }
        PivotRule::Values {
            measure,
            test,
            first,
            second,
        } => [
            format!("value{}", entry(*test)?.1),
            format!(r#" iMeasureFld="{measure}""#),
            custom(*test, &number(first)?, &number(second)?),
        ],
        PivotRule::Top {
            measure,
            kind,
            bottom,
            amount,
        } => {
            let (name, percent) = match kind {
                PivotTop::Count => ("count", ""),
                PivotTop::Percent => ("percent", r#" percent="1""#),
                PivotTop::Sum => ("sum", ""),
            };
            let top = if *bottom { r#" top="0""# } else { "" };
            let amount = number(amount)?;
            [
                name.to_owned(),
                format!(r#" iMeasureFld="{measure}""#),
                format!(r#"<top10{top}{percent} val="{amount}" filterVal="{amount}"/>"#),
            ]
        }
    })
}

/// What a field is sorted by. None when it is sorted by its labels.
pub(super) fn sorted(
    pivot: Node<'_, '_>,
    bound: &Bound,
    pivots: &[Node<'_, '_>],
) -> Result<Option<PivotSortKey>> {
    let Some(scope) = child(pivot, "autoSortScope")? else {
        return Ok(None);
    };
    known(scope, &[], &["pivotArea"])?;
    let area = child(scope, "pivotArea")?.ok_or(Error::InvalidXml)?;
    known(
        area,
        &["dataOnly", "outline", "fieldPosition", "type"],
        &["references"],
    )?;
    let list = child(area, "references")?.ok_or(Error::Unsupported)?;
    known(list, &["count"], &["reference"])?;
    let mut by = PivotSortKey {
        measure: 0,
        line: Vec::new(),
    };
    for reference in children(list, "reference") {
        known(reference, &["field", "count", "selected"], &["x"])?;
        let mut items = children(reference, "x");
        let item = items.next().ok_or(Error::Unsupported)?;
        known(item, &["v"], &[])?;
        if items.next().is_some() {
            return Err(Error::Unsupported);
        }
        let place = index(item, "v")?;
        let field = number(attr(reference, "field")?)?;
        if field == VALUES {
            by.measure = place as u32;
            continue;
        }
        let slot = field as usize;
        let stored = child(*pivots.get(slot).ok_or(Error::InvalidXml)?, "items")?;
        let stored = stored.ok_or(Error::Unsupported)?;
        let stored = children(stored, "item").nth(place);
        let stored = stored.filter(|item| item.attribute("t").is_none_or(|t| t == "data"));
        let item = index(stored.ok_or(Error::Unsupported)?, "x")?;
        let item = bound.fields[slot].items().get(item);
        by.line
            .push((key(bound, slot)?, item.ok_or(Error::InvalidXml)?.clone()));
    }
    count(list, children(list, "reference").count())?;
    Ok(Some(by))
}

/// The element for a sort key, given the numbers of its fields and items.
pub(super) fn scope(by: &PivotSortKey, line: &[(usize, usize)]) -> String {
    let reference = |field: u32, item: usize| {
        format!(r#"<reference field="{field}" count="1" selected="0"><x v="{item}"/></reference>"#)
    };
    let mut body = reference(VALUES, by.measure as usize);
    for &(field, item) in line {
        body.push_str(&reference(field as u32, item));
    }
    format!(
        r#"<autoSortScope><pivotArea dataOnly="0" outline="0" fieldPosition="0"><references count="{}">{body}</references></pivotArea></autoSortScope>"#,
        line.len() + 1
    )
}
