//! ODF 1.4 Part 3 §§10.3.16, 19.187.2. Points 0 to 3 are the edge centers, clockwise from the top.
use super::*;

// The site numbers of `Model::connection_sites` in the order of the standard glue points.
fn standard(shape: &Shape) -> Option<[u32; 4]> {
    match shape {
        Shape::Rectangle | Shape::TextBox(_) | Shape::Picture(_) => Some([0, 3, 2, 1]),
        Shape::Ellipse => Some([0, 6, 4, 2]),
        Shape::Group(_) | Shape::Path(_) | Shape::Connector { .. } | Shape::StoryBox(_) => None,
    }
}

/// Whether a connector can name this site of its target in a new file.
pub(crate) fn numbered(site: ConnectionSite, target: &Drawing) -> bool {
    match site {
        ConnectionSite::Site(index) => {
            standard(&target.shape).is_some_and(|sites| sites.contains(&index))
        }
        ConnectionSite::Unplaced(_) => false,
    }
}

pub(super) fn read(
    line: Node<'_, '_>,
    key: &str,
    target: &Drawing,
) -> Result<Option<ConnectionSite>> {
    let Some(value) = line.attribute((DRAW, key)) else {
        return Ok(None);
    };
    let number = value.trim().parse::<u32>().map_err(|_| Error::InvalidXml)?;
    let site = standard(&target.shape).and_then(|sites| sites.get(number as usize).copied());
    Ok(Some(site.map_or(
        ConnectionSite::Unplaced(number),
        ConnectionSite::Site,
    )))
}

pub(super) fn number(
    site: ConnectionSite,
    target: &Drawing,
    frame: Node<'_, '_>,
) -> Result<String> {
    let number = match site {
        ConnectionSite::Site(index) => standard(&target.shape)
            .and_then(|sites| sites.iter().position(|&site| site == index))
            .ok_or(Error::Unrepresentable)? as u32,
        ConnectionSite::Unplaced(number) => {
            check(frame.children().any(|n| {
                n.has_tag_name((DRAW, "glue-point"))
                    && n.attribute((DRAW, "id")).and_then(|s| s.parse().ok()) == Some(number)
            }))?;
            number
        }
    };
    Ok(number.to_string())
}
