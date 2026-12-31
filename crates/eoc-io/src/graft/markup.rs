use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Location, Model, Object, Shape, SlideLoss, SlideLossKind, SlidePaste};

use super::{SlidePasteTarget, import};
use crate::opc::Opc;
use crate::slides::{self, Unmodelled};
use crate::xml::parse;
use crate::{Error, Package, Result, odf};

fn families(package: &Package) -> Result<BTreeSet<String>> {
    if package.imported.is_some() {
        Ok(BTreeSet::new())
    } else if package.parts.contains(odf::MIME) {
        odf::embedded_families(&package.parts)
    } else {
        Opc::open(&package.parts)?.embedded_families()
    }
}

// The copied text still names the font, but its file stays in the source.
fn fonts(
    host: &Package,
    donor: &Package,
    (source, after): (&Model, &Model),
    result: &mut SlidePaste,
) -> Result<()> {
    let stored = families(donor)?;
    if stored.is_empty() {
        return Ok(());
    }
    let own = families(host)?;
    let mut found = BTreeSet::new();
    for (&old, &new) in &result.objects {
        let Object::Drawing(drawing) = after.object(new)? else {
            continue;
        };
        if !matches!(drawing.shape, Shape::TextBox(_)) {
            continue;
        }
        let slide = source.slide_of(old)?.ok_or(Error::InvalidSlideIndex)?;
        for paragraph in after.effective_box(new)?.paragraphs {
            let runs = paragraph.formats.iter().map(|run| &run.format);
            for name in runs
                .chain([&paragraph.format])
                .filter_map(|format| format.font_family.as_ref())
            {
                if stored.contains(name) && !own.contains(name) {
                    found.insert((slide, name.clone()));
                }
            }
        }
    }
    for (slide, name) in found {
        result.losses.push(SlideLoss {
            slide,
            object: None,
            kind: SlideLossKind::EmbeddedFont(name),
        });
    }
    Ok(())
}

/// Adds the losses that only the source file can show.
pub(super) fn losses(
    (host, donor): (&Package, &Package),
    (source, after): (&Model, &Model),
    target: &SlidePasteTarget,
    native: bool,
    keep: bool,
    result: &mut SlidePaste,
) -> Result<()> {
    fonts(host, donor, (source, after), result)?;
    if donor.imported.is_some() {
        return Ok(());
    }
    let base = donor.base.model();
    let chosen = match target {
        SlidePasteTarget::Slides { slides, .. } => slides.clone(),
        SlidePasteTarget::Objects { selection, .. } => vec![selection.slide()],
    };
    let whole = matches!(target, SlidePasteTarget::Slides { .. });
    let odp = donor.parts.contains(odf::MIME);
    let book = (!odp).then(|| Opc::open(&donor.parts)).transpose()?;
    let paths = match &book {
        Some(book) => slides::paths(book)?,
        None => Vec::new(),
    };
    let known: BTreeMap<_, _> = base.slides().iter().copied().zip(&paths).collect();
    let copied: Vec<_> = chosen
        .iter()
        .filter_map(|&slide| known.get(&source.slide_source(slide).unwrap_or(slide)))
        .map(|path| path.as_str())
        .collect();
    let objects: BTreeMap<_, _> = result
        .objects
        .keys()
        .map(|&id| (source.copy_source(id).unwrap_or(id), id))
        .collect();
    for &slide in &chosen {
        let page = source.slide_source(slide).unwrap_or(slide);
        if !base.slides().contains(&page) {
            continue;
        }
        let mut lose = |part: &str, item: Unmodelled| {
            if let Some(&object) = objects.get(&item.object) {
                result.losses.push(SlideLoss {
                    slide,
                    object: Some(object),
                    kind: SlideLossKind::Markup {
                        location: Location::Source {
                            part: part.into(),
                            bytes: item.bytes,
                            object: Some(object),
                        },
                        name: item.name,
                    },
                });
            }
        };
        let mut decorated = false;
        if let Some(book) = &book {
            let path = known[&page];
            if !native {
                for item in slides::unmodelled(book, path, base, page)? {
                    lose(path, item);
                }
                decorated = whole && keep && slides::decorated(book, path)?;
            }
            let doc = parse(book.xml(path)?)?;
            let owners = slides::ranges(book, path, base, page)?;
            let mut dropped = Vec::new();
            for jump in import::jumps(book, path, doc.root_element())? {
                let kept = native
                    && (jump.relative
                        || jump
                            .target
                            .as_deref()
                            .is_some_and(|target| copied.contains(&target)));
                if !kept && !jump.known {
                    dropped.push((jump.bytes, "hlinkClick"));
                }
            }
            if native && !keep {
                let nodes = import::unbound(doc.root_element(), book.class.presentation());
                dropped.extend(nodes.into_iter().map(|node| (node.range(), "ph")));
            }
            for (bytes, name) in dropped {
                let object = owners
                    .iter()
                    .filter(|(range, _)| range.contains(&bytes.start))
                    .min_by_key(|(range, _)| range.len())
                    .and_then(|(_, id)| objects.get(id).copied());
                if !whole && object.is_none() {
                    continue;
                }
                result.losses.push(SlideLoss {
                    slide,
                    object,
                    kind: SlideLossKind::Markup {
                        location: Location::Source {
                            part: path.as_str().into(),
                            bytes,
                            object,
                        },
                        name: name.into(),
                    },
                });
            }
        } else {
            for item in odf::slides::unmodelled(&donor.parts, base, page)? {
                lose(odf::CONTENT, item);
            }
            decorated = whole && keep && odf::slides::decorated(&donor.parts, base, page)?;
        }
        if decorated {
            result.losses.push(SlideLoss {
                slide,
                object: None,
                kind: SlideLossKind::MasterGraphics,
            });
        }
    }
    Ok(())
}
