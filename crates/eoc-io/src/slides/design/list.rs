use super::decode::Decoder;
use super::*;

const FORMATS: [(&str, NumberFormat); 5] = [
    ("arabic", NumberFormat::Decimal),
    ("romanUc", NumberFormat::UpperRoman),
    ("romanLc", NumberFormat::LowerRoman),
    ("alphaUc", NumberFormat::UpperLetter),
    ("alphaLc", NumberFormat::LowerLetter),
];

const PATTERNS: [(&str, &str); 4] = [
    ("Period", "%1."),
    ("ParenR", "%1)"),
    ("ParenBoth", "(%1)"),
    ("Plain", "%1"),
];

fn number_format(tag: &str) -> Option<(NumberFormat, &'static str)> {
    FORMATS.into_iter().find_map(|(prefix, format)| {
        let suffix = tag.strip_prefix(prefix)?;
        let (_, pattern) = PATTERNS.into_iter().find(|(name, _)| *name == suffix)?;
        Some((format, pattern))
    })
}

fn number_name(format: NumberFormat, pattern: &str) -> Result<String> {
    let (prefix, _) = FORMATS
        .into_iter()
        .find(|(_, n)| *n == format)
        .ok_or(Error::Unrepresentable)?;
    let (suffix, _) = PATTERNS
        .into_iter()
        .find(|(_, p)| *p == pattern)
        .ok_or(Error::Unrepresentable)?;
    if suffix == "Plain" && format != NumberFormat::Decimal {
        return Err(Error::Unrepresentable);
    }
    Ok(format!("{prefix}{suffix}"))
}

impl Decoder {
    fn twips(&mut self, node: Node<'_, '_>, tag: &str) -> Result<Option<i32>> {
        const UNIT: i64 = eoc_model::EMU_PER_TWIP;
        numeric::<i64>(node, tag)?
            .map(|emu| {
                let value = emu / UNIT;
                self.complete &= emu % UNIT == 0;
                i32::try_from(value).map_err(|_| Error::InvalidXml)
            })
            .transpose()
    }

    fn bullet(&mut self, node: Node<'_, '_>, flow: &mut ParagraphFlow, level: u8) -> Result<()> {
        let a = self.class.drawing();
        let mut marker = None;
        for item in xml::children(node).filter(|n| n.tag_name().namespace() == Some(a)) {
            let bullet = match item.tag_name().name() {
                "buNone" => {
                    if flow.suppress_numbering || marker.is_some() {
                        return Err(Error::InvalidXml);
                    }
                    flow.suppress_numbering = true;
                    continue;
                }
                "buAutoNum" => {
                    let Some((kind, pattern)) =
                        number_format(item.attribute("type").ok_or(Error::InvalidXml)?)
                    else {
                        self.complete = false;
                        continue;
                    };
                    let restart = numeric::<u32>(item, "startAt")?;
                    if restart.is_some_and(|start| !(1..=32767).contains(&start)) {
                        return Err(Error::InvalidXml);
                    }
                    (Marker::Number(kind), pattern.to_owned(), restart)
                }
                "buChar" => {
                    let pattern = item
                        .attribute("char")
                        .filter(|s| !s.is_empty())
                        .ok_or(Error::InvalidXml)?;
                    (Marker::Bullet, pattern.to_owned(), None)
                }
                "buBlip" => {
                    self.complete = false;
                    continue;
                }
                _ => continue,
            };
            if flow.suppress_numbering || marker.replace(bullet).is_some() {
                return Err(Error::InvalidXml);
            }
        }
        let mut format = Format::default();
        if let Some(font) = child(node, a, "buFont")? {
            let face = font.attribute("typeface").ok_or(Error::InvalidXml)?;
            if face.trim().is_empty() || face.starts_with('+') {
                self.complete = false;
            } else {
                format.font_family = Some(face.to_owned());
            }
        }
        if let Some(color) = child(node, a, "buClr")? {
            if let Some(SlidePaint::Fill(Fill::Solid([r, g, b, _]))) = self.color(color)? {
                format.color_rgb = Some([r, g, b]);
            } else {
                self.complete = false;
            }
        }
        if let Some(size) = child(node, a, "buSzPts")? {
            format.font_size_hundredths_pt =
                Some(value(size)?.parse().map_err(|_| Error::InvalidXml)?);
        }
        if let Some((marker, pattern, restart)) = marker {
            flow.numbering = Some(Numbering {
                instance: (level + 1).to_string(),
                level: 0,
                restart,
                levels: vec![ListLevel {
                    marker,
                    pattern,
                    format,
                    start: 1,
                    restart_after: None,
                    suffix: ListSuffix::Tab,
                    alignment: None,
                    tab: None,
                    indent: flow.start.unwrap_or(0),
                    first_line: flow.first_line.unwrap_or(0),
                }]
                .into(),
            });
        } else if format != Format::default() {
            self.complete = false;
        }
        Ok(())
    }

    pub fn paragraph(&mut self, node: Node<'_, '_>, depth: u8) -> Result<BoxParagraph> {
        let a = self.class.drawing();
        let mut out = child(node, a, "defRPr")?
            .map(|props| self.format(props))
            .transpose()?
            .unwrap_or_default();
        out.level = numeric(node, "lvl")?;
        if out.level.is_some_and(|d| d >= 9) {
            return Err(Error::InvalidXml);
        }
        let flow = &mut out.flow;
        flow.start = self.twips(node, "marL")?;
        flow.end = self.twips(node, "marR")?;
        flow.first_line = self.twips(node, "indent")?;
        flow.bidi = boolean(node, "rtl")?;
        flow.kinsoku = boolean(node, "eaLnBrk")?;
        flow.overflow_punct = boolean(node, "hangingPunct")?;
        let rtl = flow.bidi == Some(true);
        out.alignment = match node.attribute("algn") {
            Some("l") => Some(if rtl {
                Alignment::End
            } else {
                Alignment::Start
            }),
            Some("r") => Some(if rtl {
                Alignment::Start
            } else {
                Alignment::End
            }),
            Some("ctr") => Some(Alignment::Center),
            Some("just") => Some(Alignment::Justify),
            Some("dist") => Some(Alignment::Distribute),
            None => None,
            Some("justLow" | "thaiDist") => {
                self.complete = false;
                None
            }
            _ => return Err(Error::InvalidXml),
        };
        for name in ["lnSpc", "spcBef", "spcAft"] {
            let Some(item) = child(node, a, name)? else {
                continue;
            };
            match (child(item, a, "spcPts")?, child(item, a, "spcPct")?) {
                (Some(n), None) => {
                    let v = value(n)?.parse::<u32>().map_err(|_| Error::InvalidXml)?;
                    self.complete &= v.is_multiple_of(5);
                    match name {
                        "spcBef" => flow.before = Some(v / 5),
                        "spcAft" => flow.after = Some(v / 5),
                        _ if v >= 5 => flow.line = Some(LineSpacing::Exact(v / 5)),
                        _ => self.complete = false,
                    }
                }
                (None, Some(n)) => {
                    let v = percentage(value(n)?)?;
                    if name == "lnSpc" {
                        let units = u64::from(v) * 240;
                        let line = ((units + 50_000) / 100_000) as u32;
                        if line != 0 {
                            flow.line = Some(LineSpacing::Auto(line));
                        }
                        self.complete &= line != 0 && units.is_multiple_of(100_000);
                    } else {
                        self.complete &= v.is_multiple_of(1_000);
                        let lines = Some((v / 1_000) as i32);
                        if name == "spcBef" {
                            flow.before_lines = lines;
                        } else {
                            flow.after_lines = lines;
                        }
                    }
                }
                _ => return Err(Error::InvalidXml),
            }
        }
        self.bullet(node, flow, out.level.unwrap_or(depth))?;
        if let Some(tabs) = child(node, a, "tabLst")? {
            for tab in xml::children(tabs).filter(|n| n.has_tag_name((a, "tab"))) {
                let Some(position) = self.twips(tab, "pos")? else {
                    self.complete = false;
                    continue;
                };
                let alignment = match tab.attribute("algn").unwrap_or("l") {
                    "l" => TabAlignment::Start,
                    "r" => TabAlignment::End,
                    "ctr" => TabAlignment::Center,
                    "dec" => TabAlignment::Decimal,
                    _ => return Err(Error::InvalidXml),
                };
                flow.tabs.push(TabStop {
                    position,
                    alignment,
                    leader: TabLeader::None,
                });
            }
        }
        flow.validate().map_err(|_| Error::InvalidXml)?;
        Ok(out)
    }
}

pub(super) fn bullet(flow: &ParagraphFlow, level: u8) -> Result<String> {
    if flow.suppress_numbering {
        return Ok("<a:buNone/>".into());
    }
    let Some(n) = &flow.numbering else {
        return Ok(String::new());
    };
    let Some(item) = n.levels.get(usize::from(n.level)) else {
        return Err(Error::Unrepresentable);
    };
    if n.instance != (level + 1).to_string()
        || n.levels.len() != 1
        || n.level != 0
        || item.start != 1
        || item.restart_after.is_some()
        || item.suffix != ListSuffix::Tab
        || item.alignment.is_some()
        || item.tab.is_some()
        || item.indent != flow.start.unwrap_or(0)
        || item.first_line != flow.first_line.unwrap_or(0)
    {
        return Err(Error::Unrepresentable);
    }
    let represented = Format {
        font_family: item.format.font_family.clone(),
        color_rgb: item.format.color_rgb,
        font_size_hundredths_pt: item.format.font_size_hundredths_pt,
        ..Default::default()
    };
    if represented != item.format {
        return Err(Error::Unrepresentable);
    }
    let mut result = String::new();
    if let Some([r, g, b]) = represented.color_rgb {
        result.push_str(&format!(
            r#"<a:buClr><a:srgbClr val="{r:02X}{g:02X}{b:02X}"/></a:buClr>"#
        ));
    }
    if let Some(size) = represented.font_size_hundredths_pt {
        result.push_str(&format!(r#"<a:buSzPts val="{size}"/>"#));
    }
    if let Some(name) = represented.font_family {
        result.push_str(&format!(
            r#"<a:buFont typeface="{}"/>"#,
            encode::attribute(&name)?
        ));
    }
    match item.marker {
        Marker::Bullet if !item.pattern.is_empty() && n.restart.is_none() => {
            result.push_str(&format!(
                r#"<a:buChar char="{}"/>"#,
                encode::attribute(&item.pattern)?
            ));
        }
        Marker::Number(format) => {
            let tag = number_name(format, &item.pattern)?;
            let restart = match n.restart {
                Some(n @ 1..=32767) => format!(r#" startAt="{n}""#),
                None => String::new(),
                _ => return Err(Error::Unrepresentable),
            };
            result.push_str(&format!(r#"<a:buAutoNum type="{tag}"{restart}/>"#));
        }
        _ => return Err(Error::Unrepresentable),
    }
    Ok(result)
}
