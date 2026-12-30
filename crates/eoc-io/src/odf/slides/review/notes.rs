use super::*;

#[derive(Default)]
pub(super) struct Notes<'a, 'i> {
    container: Option<Node<'a, 'i>>,
    frame: Option<Node<'a, 'i>>,
    body: Option<Node<'a, 'i>>,
    placeholder: bool,
    pub value: String,
}

fn one<'a, 'i>(parent: Node<'a, 'i>, ns: &str, local: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut matches = parent.children().filter(|n| n.has_tag_name((ns, local)));
    let first = matches.next();
    if matches.next().is_some() {
        return Err(Error::Unsupported);
    }
    Ok(first)
}

pub(super) fn parse<'a, 'i>(page: Node<'a, 'i>, remaining: &mut usize) -> Result<Notes<'a, 'i>> {
    let Some(notes) = one(page, PRESENTATION, "notes")? else {
        return Ok(Notes::default());
    };
    let mut candidates = notes
        .descendants()
        .filter(|n| n.attribute((PRESENTATION, "class")) == Some("notes"));
    let mut active = candidates.next();
    if candidates.next().is_some()
        || active
            .is_some_and(|n| !n.has_tag_name((DRAW, "frame")) || n.parent_element() != Some(notes))
    {
        return Err(Error::Unsupported);
    }
    if active.is_none() {
        let mut plain = notes.children().filter(|n| {
            n.has_tag_name((DRAW, "frame"))
                && !n.has_attribute((PRESENTATION, "class"))
                && n.children().any(|c| c.has_tag_name((DRAW, "text-box")))
        });
        active = plain.next();
        if plain.next().is_some() {
            return Err(Error::Unsupported);
        }
    }
    let mut source = Notes {
        container: Some(notes),
        frame: active,
        ..Notes::default()
    };
    if let Some(frame) = active {
        let body = one(frame, DRAW, "text-box")?.ok_or(Error::Unsupported)?;
        source.body = Some(body);
        source.placeholder = flag(frame.attribute((PRESENTATION, "placeholder")))?;
        if !source.placeholder {
            if body.children().filter(Node::is_element).any(|n| {
                n.tag_name().namespace() != Some(TEXT)
                    || !matches!(
                        n.tag_name().name(),
                        "p" | "h" | "list" | "numbered-paragraph"
                    )
            }) {
                return Err(Error::Unsupported);
            }
            source.value = paragraphs(body, remaining)?;
        }
    }
    Ok(source)
}

pub(super) fn update(
    page: Node<'_, '_>,
    old: &str,
    new: &str,
    edits: &mut Edits,
    tail: &mut String,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let mut budget = MAX_EXPANDED_BYTES;
    let source = parse(page, &mut budget).map_err(|e| {
        if e == Error::Unsupported {
            Error::Unrepresentable
        } else {
            e
        }
    })?;
    check(source.value == old)?;
    if let (Some(frame), Some(body)) = (source.frame, source.body) {
        check(
            !frame.has_attribute((DRAW, "copy-of"))
                && !body.has_attribute((DRAW, "chain-next-name")),
        )?;
        if source.placeholder {
            properties::attributes(
                frame,
                PRESENTATION,
                "presentation",
                &[("placeholder", Some("false"))],
                edits,
            )?;
        }
        replace_text(body, new, edits)?;
        return Ok(());
    }
    let text = content(new)?;
    let frame = format!(
        r#"<draw:frame xmlns:draw="{DRAW}" xmlns:presentation="{PRESENTATION}" presentation:class="notes"><draw:text-box>{text}</draw:text-box></draw:frame>"#
    );
    if let Some(existing) = source.container {
        edits.append(existing, frame)?;
    } else {
        let notes = format!(
            r#"<presentation:notes xmlns:presentation="{PRESENTATION}">{frame}</presentation:notes>"#
        );
        if let Some(next) = page
            .children()
            .find(|n| n.has_tag_name((OFFICE, "annotation")))
        {
            let at = next.range().start;
            edits.replace(at..at, notes);
        } else {
            append(tail, &notes)?;
        }
    }
    Ok(())
}
