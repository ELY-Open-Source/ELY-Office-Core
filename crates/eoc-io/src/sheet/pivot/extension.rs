//! Settings of later Excel versions that a refresh carries over, MS-XLSX §§2.3.4, 2.6.
use roxmltree::Node;

use super::{child, flag, known};
use crate::{Error, Result};

// The extension and the attributes its only element may have.
const KNOWN: [(&str, &[&str]); 5] = [
    (
        "{962EF5D1-5CA2-4C93-8EF4-DBF5C05439D2}",
        &["hideValuesRow", "fillDownLabelsDefault"],
    ),
    (
        "{747A6164-185A-40DC-8AA5-F01512510D54}",
        &["EnabledSubtotalsDefault", "SubtotalsOnTopDefault"],
    ),
    ("{725AE2AE-9491-48BE-B2B4-4EB974FC3084}", &["pivotCacheId"]),
    ("{9F748A41-CAEA-4470-BF7A-CE61E8FFA7F9}", &[]),
    ("{F4336242-56EE-4DD3-A5F7-E900642BF6E9}", &[]),
];

// Records of the last refresh. They hold elements or text and decide nothing about the report.
const RECORDS: [&str; 2] = ["cacheVersionInfo", "dataSourceClean"];

/// Settings of a report, MS-XLSX §2.6.
pub(super) const TABLE: &str = "{962EF5D1-5CA2-4c93-8EF4-DBF5C05439D2}";

/// Settings of a field, MS-XLSX §2.6.
pub(super) const FIELD: &str = "{2946ED86-A175-432a-8AC1-64E0C546D7DE}";

/// Whether every line shows the labels of a field.
pub(super) fn repeats(field: Node<'_, '_>) -> Result<bool> {
    let Some(list) = child(field, "extLst")? else {
        return Ok(false);
    };
    known(list, &[], &["ext"])?;
    let mut repeat = false;
    for ext in list.children().filter(Node::is_element) {
        let uri = ext.attribute("uri").ok_or(Error::InvalidXml)?;
        if !uri.eq_ignore_ascii_case(FIELD) {
            return Err(Error::Unsupported);
        }
        for node in ext.children().filter(Node::is_element) {
            known(node, &["fillDownLabels"], &[])?;
            repeat |= flag(node, "fillDownLabels")? == Some(true);
        }
    }
    Ok(repeat)
}

pub(super) fn check(list: Node<'_, '_>) -> Result<()> {
    known(list, &[], &["ext"])?;
    for ext in list.children().filter(Node::is_element) {
        let uri = ext.attribute("uri").ok_or(Error::InvalidXml)?;
        let (_, attributes) = KNOWN
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(uri))
            .ok_or(Error::Unsupported)?;
        let settings = ext
            .children()
            .filter(|n| n.is_element() && !RECORDS.contains(&n.tag_name().name()));
        for node in settings {
            known(node, attributes, &[])?;
        }
    }
    Ok(())
}
