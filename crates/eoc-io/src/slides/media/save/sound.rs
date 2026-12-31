//! ECMA-376 §§19.3.1.48 and 19.5.24, 19.5.68–69, 19.5.80 store transition sounds as embedded WAV parts.
use std::sync::Arc;

use eoc_model::TransitionSound;

use super::*;

#[cfg(test)]
mod tests;

fn transitions<'a, 'i>(root: Node<'a, 'i>, p: &str) -> Vec<Node<'a, 'i>> {
    root.descendants()
        .filter(|n| n.has_tag_name((p, "transition")) && xml::parent(*n) == Some(root))
        .collect()
}

fn decode(
    reader: &mut Reader<'_, '_>,
    path: &str,
    node: Node<'_, '_>,
) -> Result<Option<TransitionSound>> {
    let class = reader.book.class;
    let p = class.presentation();
    let Some(action) = child(node, p, "sndAc")? else {
        return Ok(None);
    };
    if child(action, p, "endSnd")?.is_some() {
        check(child(action, p, "stSnd")?.is_none())?;
        return Ok(Some(TransitionSound::Stop));
    }
    let start = required(action, p, "stSnd")?;
    let file = required(start, p, "snd")?;
    let key = file
        .attribute((class.rel(), "embed"))
        .ok_or(Error::Unsupported)?;
    let source = match reader.target(path, key, "audio")? {
        MediaSource::Part { mime, name } => MediaSource::Embedded {
            mime,
            bytes: reader.files.load(&name)?,
        },
        source => source,
    };
    let sound = TransitionSound::Play {
        name: attr(file, "name").unwrap_or_default().to_owned(),
        source,
        looped: flag(attr(start, "loop"))?,
    };
    sound.validate()?;
    Ok(Some(sound))
}

fn page(
    reader: &mut Reader<'_, '_>,
    path: &str,
    nodes: &[Node<'_, '_>],
) -> Result<Option<TransitionSound>> {
    let mut found = None;
    for (index, &node) in nodes.iter().enumerate() {
        let value = decode(reader, path, node)?;
        check(index == 0 || found == value)?;
        found = value;
    }
    Ok(found)
}

pub(crate) fn read(parts: &Parts, model: &mut Model, start: usize) -> Result<()> {
    let book = Opc::open(parts)?;
    let names = paths(&book)?;
    let active = names
        .get(start..)
        .and_then(|p| p.get(..model.slides().len()))
        .ok_or(Error::InvalidSlideIndex)?;
    let types = parse(parts.text(TYPES)?)?;
    let mut reader = Reader {
        book: &book,
        types: types.root_element(),
        files: Resources::new(parts),
    };
    for (index, path) in active.iter().enumerate() {
        let source = book.xml(path)?;
        if !source.contains("sndAc") {
            continue;
        }
        let slide = model.slides()[index];
        let doc = parse(source)?;
        let nodes = transitions(doc.root_element(), book.class.presentation());
        let Some(first) = nodes.first() else { continue };
        let location = Location::Source {
            part: path.as_str().into(),
            bytes: first.range(),
            object: None,
        };
        match page(&mut reader, path, &nodes) {
            Ok(sound) => {
                if matches!(
                    &sound,
                    Some(TransitionSound::Play {
                        source: MediaSource::Missing(_),
                        ..
                    })
                ) {
                    model.report_slide(slide, DiagnosticKind::BrokenLink, location)?;
                }
                model.record_slide_sound(slide, sound)?;
            }
            Err(
                Error::Unrepresentable
                | Error::Unsupported
                | Error::Model(eoc_model::ModelError::InvalidMedia),
            ) => model.report_slide(slide, DiagnosticKind::UnsupportedObject, location)?,
            Err(code) => return Err(code),
        }
    }
    Ok(())
}

fn original<'a>(
    before: &'a Model,
    after: &Model,
    slide: SlideId,
) -> Result<Option<&'a TransitionSound>> {
    if before.slide_settings(slide).is_ok() {
        return Ok(before.slide_sound(slide)?);
    }
    match after.slide_source(slide) {
        Some(old) if before.slide_settings(old).is_ok() => Ok(before.slide_sound(old)?),
        _ => Ok(None),
    }
}

type Stored = Vec<(String, Arc<[u8]>, String)>;

fn part(page: &mut Page<'_>, stored: &mut Stored, source: &MediaSource) -> Result<String> {
    let MediaSource::Embedded { mime, bytes } = source else {
        return Err(Error::Unrepresentable);
    };
    if let Some((_, _, path)) = stored.iter().find(|(kind, data, _)| {
        kind == mime && (Arc::ptr_eq(data, bytes) || data.as_ref() == bytes.as_ref())
    }) {
        return Ok(path.clone());
    }
    let path = page.files.store(page.out, mime, bytes)?;
    stored.push((mime.clone(), Arc::clone(bytes), path.clone()));
    Ok(path)
}

fn action(page: &mut Page<'_>, stored: &mut Stored, sound: &TransitionSound) -> Result<String> {
    let p = page.class.presentation();
    let r = page.class.rel();
    let TransitionSound::Play {
        name,
        source,
        looped,
    } = sound
    else {
        return Ok(format!(r#"<p:sndAc xmlns:p="{p}"><p:endSnd/></p:sndAc>"#));
    };
    let target = format!("/{}", part(page, stored, source)?);
    let id = page.link(&format!("{r}/audio"), &target, false)?;
    let repeat = if *looped { r#" loop="1""# } else { "" };
    let label = if name.is_empty() {
        String::new()
    } else {
        format!(r#" name="{}""#, escape(name)?)
    };
    Ok(format!(
        r#"<p:sndAc xmlns:p="{p}" xmlns:r="{r}"><p:stSnd{repeat}><p:snd r:embed="{id}"{label}/></p:stSnd></p:sndAc>"#
    ))
}

fn patch(root: Node<'_, '_>, p: &str, action: &str) -> Result<String> {
    let mut edits = Edits::default();
    let nodes = transitions(root, p);
    for &node in &nodes {
        if let Some(old) = child(node, p, "sndAc")? {
            edits.replace(old.range(), action.to_owned());
        } else if let Some(list) = child(node, p, "extLst")? {
            edits.replace(list.range().start..list.range().start, action.to_owned());
        } else if !action.is_empty() {
            edits.append(node, action.to_owned())?;
        }
    }
    if nodes.is_empty() && !action.is_empty() {
        let xml = format!(r#"<p:transition xmlns:p="{p}">{action}</p:transition>"#);
        crate::slides::transition::insert(root, p, xml, &mut edits)?;
    }
    edits.apply(root.document().input_text())
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let mut changed = Vec::new();
    for (index, &slide) in after.slides().iter().enumerate() {
        if original(before, after, slide)? != after.slide_sound(slide)? {
            changed.push((index, slide));
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    let source = out.clone();
    let book = Opc::open(&source)?;
    let names = paths(&book)?;
    check(names.len() == after.slides().len())?;
    let types = parse(source.text(TYPES)?)?;
    let mut files = Files {
        reserved: attach::reserved_parts(&book, &source, types.root_element()),
        guids: BTreeSet::new(),
        count: 0,
        types: String::new(),
        remaining: crate::MAX_EXPANDED_BYTES,
    };
    let mut staged = source.clone();
    let mut stored = Vec::new();
    for &(index, slide) in &changed {
        let path = &names[index];
        let doc = parse(book.xml(path)?)?;
        let rels = relationship::path(path);
        let ids = attach::reserved_ids(&source, path, book.class.rel(), &rels, &files.reserved)?;
        let mut page = Page {
            class: book.class,
            out: &mut staged,
            files: &mut files,
            ids,
            links: String::new(),
            next: 0,
        };
        let action = after
            .slide_sound(slide)?
            .map(|sound| action(&mut page, &mut stored, sound))
            .transpose()?
            .unwrap_or_default();
        let links = page.links;
        staged.set(
            path,
            patch(doc.root_element(), book.class.presentation(), &action)?,
        )?;
        if !links.is_empty() {
            let content = attach::append_relationships(&source, &rels, links)?;
            if staged.contains(&rels) {
                staged.set(&rels, content)?;
            } else {
                staged.add(&rels, content)?;
            }
        }
    }
    if !files.types.is_empty() {
        let mut edits = Edits::default();
        edits.append(types.root_element(), files.types)?;
        staged.set(TYPES, edits.apply(types.input_text())?)?;
    }
    let saved = Opc::open(&staged)?;
    let types = parse(staged.text(TYPES)?)?;
    let mut reader = Reader {
        book: &saved,
        types: types.root_element(),
        files: Resources::new(&staged),
    };
    for (index, slide) in changed {
        let doc = parse(saved.xml(&names[index])?)?;
        let nodes = transitions(doc.root_element(), saved.class.presentation());
        let sound = page(&mut reader, &names[index], &nodes)?;
        check(sound.as_ref() == after.slide_sound(slide)?)?;
    }
    drop(reader);
    drop(types);
    drop(saved);
    *out = staged;
    Ok(())
}
