//! Settings of later Excel versions that a refresh carries over, MS-XLSX §§2.3.4, 2.6.
use roxmltree::Node;

use super::known;
use crate::{Error, Result};

// The extension and the attributes its only element may have.
const KNOWN: [(&str, &[&str]); 3] = [
    ("{962EF5D1-5CA2-4C93-8EF4-DBF5C05439D2}", &["hideValuesRow"]),
    (
        "{747A6164-185A-40DC-8AA5-F01512510D54}",
        &["EnabledSubtotalsDefault", "SubtotalsOnTopDefault"],
    ),
    ("{725AE2AE-9491-48BE-B2B4-4EB974FC3084}", &["pivotCacheId"]),
];

pub(super) fn check(list: Node<'_, '_>) -> Result<()> {
    known(list, &[], &["ext"])?;
    for ext in list.children().filter(Node::is_element) {
        let uri = ext.attribute("uri").ok_or(Error::InvalidXml)?;
        let (_, attributes) = KNOWN
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(uri))
            .ok_or(Error::Unsupported)?;
        for node in ext.children().filter(Node::is_element) {
            known(node, attributes, &[])?;
        }
    }
    Ok(())
}
