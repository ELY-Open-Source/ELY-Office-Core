use super::*;
use eoc_model::Strike;

pub(super) fn attribute(s: &str) -> Result<String> {
    Ok(escape(s)?.replace('\n', "&#10;").replace('\t', "&#9;"))
}

fn attr(out: &mut String, key: &str, value: impl std::fmt::Display) {
    out.push_str(&format!(r#" {key}="{value}""#));
}

fn emu(twips: i32) -> i64 {
    i64::from(twips) * eoc_model::EMU_PER_TWIP
}

pub(super) fn paint(value: &SlidePaint, class: Conformance) -> Result<String> {
    match value {
        SlidePaint::None => Ok("<a:noFill/>".into()),
        SlidePaint::Fill(Fill::Solid([r, g, b, 255])) => Ok(format!(
            r#"<a:solidFill><a:srgbClr val="{r:02X}{g:02X}{b:02X}"/></a:solidFill>"#
        )),
        SlidePaint::Fill(Fill::Linear { angle, stops }) => Ok(
            crate::slides::art::attributes::gradient(class, *angle, stops),
        ),
        SlidePaint::Fill(fill @ Fill::Center { .. }) => {
            crate::slides::art::attributes::centered(class, fill)
        }
        SlidePaint::Fill(fill @ Fill::Pattern { .. }) => {
            crate::slides::art::attributes::patterned(class, fill)
        }
        SlidePaint::Theme(slot) => Ok(format!(
            r#"<a:solidFill><a:schemeClr val="{}"/></a:solidFill>"#,
            drawing_name(*slot)
        )),
        _ => Err(Error::Unrepresentable),
    }
}

/// Whether a run can state this format.
pub(crate) fn writes(format: &Format) -> bool {
    run_properties(
        "rPr",
        format,
        None,
        None,
        [None, None],
        Conformance::Transitional,
    )
    .is_ok()
}

fn run_properties(
    name: &str,
    format: &Format,
    font: Option<ThemeFont>,
    color: Option<ThemeColor>,
    extra: [Option<&BoxFont>; 2],
    class: Conformance,
) -> Result<String> {
    if *format == Format::default() && font.is_none() && color.is_none() && extra == [None, None] {
        return Ok(String::new());
    }
    if (format.font_family.is_some() && font.is_some())
        || (format.color_rgb.is_some() && color.is_some())
        || format.width_percent.is_some()
        || format.position.is_some()
        || format.snap_to_grid.is_some()
        || format.hidden.is_some()
        || format.script.is_some()
    {
        return Err(Error::Unrepresentable);
    }
    let mut attrs = String::new();
    if let Some(lang) = &format.language {
        attr(&mut attrs, "lang", attribute(lang)?);
    }
    if let Some(lang) = &format.alt_language {
        attr(&mut attrs, "altLang", attribute(lang)?);
    }
    if let Some(line) = format.underline {
        let known = super::decode::UNDERLINES.iter().find(|(_, l)| *l == line);
        attr(&mut attrs, "u", known.ok_or(Error::Unrepresentable)?.0);
    }
    if let Some(strike) = format.strike {
        let name = match strike {
            Strike::None => "noStrike",
            Strike::Single => "sngStrike",
            Strike::Double => "dblStrike",
        };
        attr(&mut attrs, "strike", name);
    }
    if format.caps.is_some() || format.small_caps.is_some() {
        // DrawingML has one attribute for both, so a run states them together.
        let name = match (format.caps, format.small_caps) {
            (Some(true), _) => "all",
            (_, Some(true)) => "small",
            _ => "none",
        };
        attr(&mut attrs, "cap", name);
    }
    if let Some(rise) = format.baseline {
        let sign = if rise < 0 { "-" } else { "" };
        let size = measure(class, rise.unsigned_abs());
        attr(&mut attrs, "baseline", format!("{sign}{size}"));
    }
    if let Some(size) = format.font_size_hundredths_pt {
        if !(100..=400_000).contains(&size.get()) {
            return Err(Error::Unrepresentable);
        }
        attr(&mut attrs, "sz", size);
    }
    for (tag, value) in [("b", format.bold), ("i", format.italic)] {
        if let Some(v) = value {
            attr(&mut attrs, tag, u8::from(v));
        }
    }
    if let Some(v) = format.kern {
        let size = v
            .checked_mul(50)
            .filter(|n| *n <= 400_000)
            .ok_or(Error::Unrepresentable)?;
        attr(&mut attrs, "kern", size);
    }
    if let Some(v) = format.spacing {
        let space = v
            .checked_mul(5)
            .filter(|n| (-400_000..=400_000).contains(n))
            .ok_or(Error::Unrepresentable)?;
        attr(&mut attrs, "spc", space);
    }
    let mut inner = String::new();
    if let Some([r, g, b]) = format.color_rgb {
        inner.push_str(&paint(
            &SlidePaint::Fill(Fill::Solid([r, g, b, 255])),
            class,
        )?);
    } else if let Some(key) = color {
        inner.push_str(&paint(&SlidePaint::Theme(key), class)?);
    }
    if let Some([r, g, b]) = format.highlight_rgb {
        inner.push_str(&format!(
            r#"<a:highlight><a:srgbClr val="{r:02X}{g:02X}{b:02X}"/></a:highlight>"#
        ));
    }
    let family = format.font_family.as_deref().or(match font {
        Some(ThemeFont::Major) => Some("+mj-lt"),
        Some(ThemeFont::Minor) => Some("+mn-lt"),
        None => None,
    });
    if let Some(s) = family {
        if s.trim().is_empty() || (format.font_family.is_some() && s.starts_with('+')) {
            return Err(Error::Unrepresentable);
        }
        inner.push_str(&format!(r#"<a:latin typeface="{}"/>"#, attribute(s)?));
    }
    for (tag, value) in ["ea", "cs"].into_iter().zip(extra) {
        let family = match value {
            Some(BoxFont::Theme(ThemeFont::Major)) => format!("+mj-{tag}"),
            Some(BoxFont::Theme(ThemeFont::Minor)) => format!("+mn-{tag}"),
            Some(BoxFont::Named(name)) if !name.trim().is_empty() && !name.starts_with('+') => {
                attribute(name)?
            }
            Some(_) => return Err(Error::Unrepresentable),
            None => continue,
        };
        inner.push_str(&format!(r#"<a:{tag} typeface="{family}"/>"#));
    }
    Ok(format!("<a:{name}{attrs}>{inner}</a:{name}>"))
}

fn spacing(name: &str, twips: Option<u32>, pct: Option<u32>, class: Conformance) -> Result<String> {
    let inner = match (twips, pct) {
        (Some(v), None) => {
            let points = v
                .checked_mul(5)
                .filter(|n| *n <= 158_400)
                .ok_or(Error::Unrepresentable)?;
            format!(r#"<a:spcPts val="{points}"/>"#)
        }
        (None, Some(v)) if v <= 13_201_000 => format!(r#"<a:spcPct val="{}"/>"#, measure(class, v)),
        (None, None) => return Ok(String::new()),
        _ => return Err(Error::Unrepresentable),
    };
    Ok(format!("<a:{name}>{inner}</a:{name}>"))
}

pub(super) fn paragraph(
    name: &str,
    p: &BoxParagraph,
    class: Conformance,
    depth: u8,
) -> Result<String> {
    let flow = &p.flow;
    let supported = ParagraphFlow {
        start: flow.start,
        end: flow.end,
        first_line: flow.first_line,
        bidi: flow.bidi,
        kinsoku: flow.kinsoku,
        overflow_punct: flow.overflow_punct,
        before: flow.before,
        after: flow.after,
        line: flow.line,
        tabs: flow.tabs.clone(),
        before_lines: flow.before_lines,
        after_lines: flow.after_lines,
        numbering: flow.numbering.clone(),
        suppress_numbering: flow.suppress_numbering,
        ..Default::default()
    };
    if *flow != supported
        || (p.theme_color.is_some() && p.format.color_rgb.is_some())
        || (p.theme_font.is_some() && p.format.font_family.is_some())
    {
        return Err(Error::Unrepresentable);
    }
    let mut attrs = String::new();
    for (key, value) in [
        ("marL", flow.start),
        ("marR", flow.end),
        ("indent", flow.first_line),
    ] {
        if let Some(n) = value {
            if emu(n).unsigned_abs() > 51_206_400 || (n < 0 && key != "indent") {
                return Err(Error::Unrepresentable);
            }
            attr(&mut attrs, key, emu(n));
        }
    }
    if let Some(level) = p.level {
        attr(&mut attrs, "lvl", level);
    }
    for (key, value) in [
        ("rtl", flow.bidi),
        ("eaLnBrk", flow.kinsoku),
        ("hangingPunct", flow.overflow_punct),
    ] {
        if let Some(value) = value {
            attr(&mut attrs, key, u8::from(value));
        }
    }
    if let Some(align) = p.alignment {
        let rtl = flow.bidi == Some(true);
        let name = match align {
            Alignment::Start if rtl => "r",
            Alignment::End if rtl => "l",
            Alignment::Start => "l",
            Alignment::End => "r",
            Alignment::Center => "ctr",
            Alignment::Justify => "just",
            Alignment::Distribute => "dist",
        };
        attr(&mut attrs, "algn", name);
    }
    let mut inner = match flow.line {
        Some(LineSpacing::Auto(value)) if u64::from(value) * 100_000 % 240 == 0 => {
            let pct = u32::try_from(u64::from(value) * 100_000 / 240)
                .map_err(|_| Error::Unrepresentable)?;
            spacing("lnSpc", None, Some(pct), class)?
        }
        Some(LineSpacing::Exact(v)) => spacing("lnSpc", Some(v), None, class)?,
        None => String::new(),
        _ => return Err(Error::Unrepresentable),
    };
    for (key, twips, lines) in [
        ("spcBef", flow.before, flow.before_lines),
        ("spcAft", flow.after, flow.after_lines),
    ] {
        let pct = lines
            .map(|v| {
                u32::try_from(v)
                    .ok()
                    .and_then(|n| n.checked_mul(1_000))
                    .ok_or(Error::Unrepresentable)
            })
            .transpose()?;
        inner.push_str(&spacing(key, twips, pct, class)?);
    }
    inner.push_str(&list::bullet(flow, p.level.unwrap_or(depth))?);
    if !flow.tabs.is_empty() {
        inner.push_str("<a:tabLst>");
        for tab in &flow.tabs {
            if tab.leader != TabLeader::None {
                return Err(Error::Unrepresentable);
            }
            let align = match tab.alignment {
                TabAlignment::Start => "l",
                TabAlignment::End => "r",
                TabAlignment::Center => "ctr",
                TabAlignment::Decimal => "dec",
                _ => return Err(Error::Unrepresentable),
            };
            inner.push_str(&format!(
                r#"<a:tab pos="{}" algn="{align}"/>"#,
                emu(tab.position)
            ));
        }
        inner.push_str("</a:tabLst>");
    }
    inner.push_str(&run_properties(
        "defRPr",
        &p.format,
        p.theme_font,
        p.theme_color,
        [p.east_asian.as_ref(), p.complex.as_ref()],
        class,
    )?);
    Ok(format!("<a:{name}{attrs}>{inner}</a:{name}>"))
}

pub(super) fn levels(props: &BoxProperties, class: Conformance) -> Result<String> {
    let mut out = String::new();
    if props.paragraph != BoxParagraph::default() {
        out.push_str(&paragraph("defPPr", &props.paragraph, class, 0)?);
    }
    for (&level, p) in &props.levels {
        if level > 8 || *p == BoxParagraph::default() {
            return Err(Error::Unrepresentable);
        }
        out.push_str(&paragraph(
            &format!("lvl{}pPr", level + 1),
            p,
            class,
            level,
        )?);
    }
    Ok(out)
}

pub(super) fn body_properties(props: &BoxProperties, class: Conformance) -> Result<String> {
    let mut attrs = String::new();
    for (name, n) in ["tIns", "rIns", "bIns", "lIns"]
        .into_iter()
        .zip(props.margins)
    {
        if let Some(v) = n {
            if v > i32::MAX as u64 {
                return Err(Error::Unrepresentable);
            }
            attr(&mut attrs, name, v);
        }
    }
    if let Some(v) = props.columns {
        attr(&mut attrs, "numCol", v);
    }
    if let Some(v) = props.column_gap {
        if v > 27_273_042_316_900 {
            return Err(Error::Unrepresentable);
        }
        attr(&mut attrs, "spcCol", v);
    }
    if let Some(v) = props.rotation {
        attr(&mut attrs, "rot", v);
    }
    if let Some(v) = props.rtl_columns {
        attr(&mut attrs, "rtlCol", u8::from(v));
    }
    if let Some(v) = props.writing {
        attr(
            &mut attrs,
            "vert",
            match v {
                BoxWriting::Horizontal => "horz",
                BoxWriting::Vertical => "vert",
                BoxWriting::Vertical270 => "vert270",
                BoxWriting::EastAsianVertical => "eaVert",
                BoxWriting::MongolianVertical => "mongolianVert",
                BoxWriting::WordArtVertical => "wordArtVert",
                BoxWriting::WordArtVerticalRtl => "wordArtVertRtl",
            },
        );
    }
    if let Some(v) = props.wrap {
        attr(&mut attrs, "wrap", if v { "square" } else { "none" });
    }
    if let Some(v) = props.vertical_overflow {
        let name = match v {
            BoxOverflow::Visible => "overflow",
            BoxOverflow::Clip => "clip",
            BoxOverflow::Ellipsis => "ellipsis",
        };
        attr(&mut attrs, "vertOverflow", name);
    }
    if let Some(v) = props.clip_horizontal {
        attr(
            &mut attrs,
            "horzOverflow",
            if v { "clip" } else { "overflow" },
        );
    }
    if let Some(v) = props.vertical {
        let name = match v {
            BoxVertical::Top => "t",
            BoxVertical::Center => "ctr",
            BoxVertical::Bottom => "b",
            BoxVertical::Justified => "just",
            BoxVertical::Distributed => "dist",
        };
        attr(&mut attrs, "anchor", name);
    }
    let inner = match props.fit {
        Some(BoxFit::None) => "<a:noAutofit/>".to_owned(),
        Some(BoxFit::Shrink { minimum: 1_000 }) => "<a:normAutofit/>".to_owned(),
        Some(BoxFit::Scaled {
            scale,
            line_reduction,
        }) => format!(
            r#"<a:normAutofit fontScale="{}" lnSpcReduction="{}"/>"#,
            measure(class, scale),
            measure(class, line_reduction)
        ),
        Some(BoxFit::ResizeShape) => "<a:spAutoFit/>".to_owned(),
        None => String::new(),
        _ => return Err(Error::Unrepresentable),
    };
    Ok(format!("<a:bodyPr{attrs}>{inner}</a:bodyPr>"))
}

/// Adds attributes to run properties that may be empty.
fn flagged(name: &str, markup: String, value: &str) -> String {
    let open = format!("<a:{name}");
    match markup.strip_prefix(&open) {
        _ if value.is_empty() => markup,
        Some(rest) => format!("{open}{value}{rest}"),
        None => format!("{open}{value}/>"),
    }
}

pub(super) fn body(
    class: Conformance,
    model: &Model,
    id: ObjectId,
    kept: &keep::Kept,
) -> Result<String> {
    let fallback = BoxDesign::default();
    let design = model.box_design(id)?.unwrap_or(&fallback);
    let text = crate::textbox(model, id)?.1;
    let p = class.presentation();
    let inner = content(class, design, text, model.text_formats(id)?, kept)?;
    let a = class.drawing();
    Ok(format!(
        r#"<p:txBody xmlns:p="{p}" xmlns:a="{a}">{inner}</p:txBody>"#
    ))
}

/// What stands inside the body of a text.
fn content(
    class: Conformance,
    design: &BoxDesign,
    text: &str,
    mut direct: &[TextFormat],
    kept: &keep::Kept,
) -> Result<String> {
    let mut symbolic = design.theme_runs.as_slice();
    let mut out = String::new();
    out.push_str(&body_properties(&design.properties, class)?);
    let list = levels(&design.properties, class)?;
    if !list.is_empty() {
        out.push_str(&format!("<a:lstStyle>{list}</a:lstStyle>"));
    }
    let blank = Format::default();
    let mut flags = kept.runs.as_slice();
    let mut cursor = 0;
    for (index, part) in text.split('\n').enumerate() {
        let end = cursor + part.len();
        if !design.soft_breaks.contains(&(index as u32)) {
            out.push_str("<a:p>");
        }
        if let Some(props) = design.paragraphs.get(&(index as u32)) {
            out.push_str(&paragraph("pPr", props, class, 0)?);
        }
        while cursor < end {
            while direct.first().is_some_and(|v| v.bytes.end <= cursor) {
                direct = &direct[1..];
            }
            while symbolic.first().is_some_and(|v| v.bytes.end <= cursor) {
                symbolic = &symbolic[1..];
            }
            while flags.first().is_some_and(|v| v.0.end <= cursor) {
                flags = &flags[1..];
            }
            let mut to = end;
            let mut flag = "";
            if let Some((bytes, value)) = flags.first() {
                if bytes.start <= cursor {
                    to = to.min(bytes.end);
                    flag = value;
                } else {
                    to = to.min(bytes.start);
                }
            }
            let mut format = &blank;
            let mut font = None;
            let mut color = None;
            let mut extra = [None, None];
            if let Some(run) = direct.first() {
                if run.bytes.start <= cursor {
                    to = to.min(run.bytes.end);
                    format = &run.format;
                } else {
                    to = to.min(run.bytes.start);
                }
            }
            if let Some(run) = symbolic.first() {
                if run.bytes.start <= cursor {
                    to = to.min(run.bytes.end);
                    font = run.font;
                    color = run.color;
                    extra = [run.east_asian.as_ref(), run.complex.as_ref()];
                } else {
                    to = to.min(run.bytes.start);
                }
            }
            out.push_str("<a:r>");
            let props = run_properties("rPr", format, font, color, extra, class)?;
            out.push_str(&flagged("rPr", props, flag));
            out.push_str("<a:t>");
            out.push_str(&escape(
                text.get(cursor..to).ok_or(Error::Unrepresentable)?,
            )?);
            out.push_str("</a:t></a:r>");
            cursor = to;
            if out.len() > crate::MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
        if part.is_empty() {
            out.push_str("<a:r><a:t/></a:r>");
        }
        let soft = design.soft_breaks.contains(&(index as u32 + 1));
        if end < text.len() {
            while direct.first().is_some_and(|v| v.bytes.end <= end) {
                direct = &direct[1..];
            }
            while symbolic.first().is_some_and(|v| v.bytes.end <= end) {
                symbolic = &symbolic[1..];
            }
            let format = direct
                .first()
                .filter(|r| r.bytes.start <= end)
                .map_or(&blank, |r| &r.format);
            let theme = symbolic.first().filter(|r| r.bytes.start <= end);
            let name = if soft { "rPr" } else { "endParaRPr" };
            let style = run_properties(
                name,
                format,
                theme.and_then(|r| r.font),
                theme.and_then(|r| r.color),
                [
                    theme.and_then(|r| r.east_asian.as_ref()),
                    theme.and_then(|r| r.complex.as_ref()),
                ],
                class,
            )?;
            while flags.first().is_some_and(|v| v.0.end <= end) {
                flags = &flags[1..];
            }
            let flag = flags.first().filter(|v| v.0.start <= end);
            let style = flagged(name, style, flag.map_or("", |v| v.1.as_str()));
            if soft {
                if style.is_empty() {
                    out.push_str("<a:br/>");
                } else {
                    out.push_str(&format!("<a:br>{style}</a:br>"));
                }
            } else {
                out.push_str(&style);
            }
        } else {
            out.push_str(&kept.ending);
        }
        if !soft {
            out.push_str("</a:p>");
        }
        cursor = end + 1;
    }
    Ok(out)
}

/// The paragraph, run and end properties of every line in a table cell.
pub(in crate::slides) fn cell_text(
    look: &eoc_model::CellLayout,
    class: Conformance,
) -> Result<[String; 3]> {
    let mut flow = look.flow.as_deref().cloned().unwrap_or_default();
    flow.line = look.line.or(flow.line);
    let settings = BoxParagraph {
        alignment: look.horizontal,
        flow,
        ..Default::default()
    };
    let paragraph = if settings == BoxParagraph::default() {
        String::new()
    } else {
        paragraph("pPr", &settings, class, 0)?
    };
    let run = |name| run_properties(name, &look.format, None, None, [None, None], class);
    Ok([paragraph, run("rPr")?, run("endParaRPr")?])
}

/// A new body for a cell whose text has parts that differ. What the style of the table gives to the
/// cell is written into every run.
pub(in crate::slides) fn cell_body(
    look: &eoc_model::CellLayout,
    runs: &eoc_model::CellText,
    class: Conformance,
) -> Result<String> {
    let mut edges = BTreeSet::from([0, runs.text.len()]);
    let ranges = runs.formats.iter().map(|run| &run.bytes);
    for bytes in ranges.chain(runs.design.theme_runs.iter().map(|run| &run.bytes)) {
        edges.extend([bytes.start, bytes.end]);
    }
    let edges: Vec<_> = edges.into_iter().collect();
    let mut formats = Vec::new();
    for pair in edges.windows(2) {
        let holds = |bytes: &std::ops::Range<usize>| bytes.contains(&pair[0]);
        let mut format = look.format.clone();
        if let Some(run) = runs.design.theme_runs.iter().find(|run| holds(&run.bytes)) {
            format.color_rgb = format.color_rgb.filter(|_| run.color.is_none());
            format.font_family = format.font_family.filter(|_| run.font.is_none());
        }
        if let Some(run) = runs.formats.iter().find(|run| holds(&run.bytes)) {
            format.overlay(&run.format);
        }
        if format != Format::default() {
            formats.push(TextFormat {
                bytes: pair[0]..pair[1],
                format,
            });
        }
    }
    let design = BoxDesign {
        properties: BoxProperties::default(),
        ..runs.design.clone()
    };
    let kept = keep::Kept::default();
    let inner = content(class, &design, &runs.text, &formats, &kept)?;
    let a = class.drawing();
    Ok(format!(r#"<a:txBody xmlns:a="{a}">{inner}</a:txBody>"#))
}

/// The body of a cell with another text. Every run keeps what the file states for it.
pub(in crate::slides) fn changed_cell(
    body: Node<'_, '_>,
    class: Conformance,
    value: &str,
) -> Result<String> {
    if !super::editable(body, class)? {
        return Err(Error::Unrepresentable);
    }
    let (design, formats) = decode::Decoder::new(class).body(body)?;
    let old = eoc_model::CellText {
        text: text(body, class.drawing())?,
        design,
        formats,
    };
    let new = old.moved(value);
    let kept = keep::Kept::read(body, class, value)?;
    let inner = content(class, &new.design, value, &new.formats, &kept)?;
    let a = class.drawing();
    kept.fonts(format!(r#"<a:txBody xmlns:a="{a}">{inner}</a:txBody>"#))
}

pub(in crate::slides) fn fill_markup(fill: &Fill, class: Conformance) -> Result<String> {
    paint(&SlidePaint::Fill(fill.clone()), class)
}
