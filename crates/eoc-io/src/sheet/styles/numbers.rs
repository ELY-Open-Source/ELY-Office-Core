use super::*;
use crate::sheet::strings;

// ISO 29500-1 §18.8.30 with the Excel date, elapsed time and accounting defaults.
pub(crate) fn builtin(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 => r##""$"#,##0_);("$"#,##0)"##,
        6 => r##""$"#,##0_);[Red]("$"#,##0)"##,
        7 => r##""$"#,##0.00_);("$"#,##0.00)"##,
        8 => r##""$"#,##0.00_);[Red]("$"#,##0.00)"##,
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 => "m/d/yyyy",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 => "h:mm",
        21 => "h:mm:ss",
        22 => "m/d/yyyy h:mm",
        37 => "#,##0_);(#,##0)",
        38 => "#,##0_);[Red](#,##0)",
        39 => "#,##0.00_);(#,##0.00)",
        40 => "#,##0.00_);[Red](#,##0.00)",
        41 => r#"_(* #,##0_);_(* \(#,##0\);_(* "-"_);_(@_)"#,
        42 => r#"_("$"* #,##0_);_("$"* \(#,##0\);_("$"* "-"_);_(@_)"#,
        43 => r#"_(* #,##0.00_);_(* \(#,##0.00\);_(* "-"??_);_(@_)"#,
        44 => r#"_("$"* #,##0.00_);_("$"* \(#,##0.00\);_("$"* "-"??_);_(@_)"#,
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

#[derive(Default)]
pub(in crate::sheet) struct Numbers<'a> {
    raw: BTreeMap<u32, &'a str>,
    custom: BTreeMap<u32, String>,
    ids: Vec<u32>,
}

impl<'a> Numbers<'a> {
    pub(in crate::sheet) fn read(styles: Node<'a, '_>) -> Result<Self> {
        let mut codes = Self::default();
        if let Some(list) = child(styles, "numFmts")? {
            for item in children(list, "numFmt") {
                let id = number(item.attribute("numFmtId").ok_or(Error::InvalidXml)?)?;
                let code = item.attribute("formatCode").ok_or(Error::InvalidXml)?;
                if codes.raw.insert(id, code).is_some() {
                    return Err(Error::InvalidXml);
                }
            }
        }
        if let Some(formats) = child(styles, "cellXfs")? {
            for format in children(formats, "xf") {
                codes.ids.push(
                    format
                        .attribute("numFmtId")
                        .map(number)
                        .transpose()?
                        .unwrap_or(0),
                );
            }
        }
        Ok(codes)
    }

    pub(in crate::sheet) fn load(&mut self, index: u32) -> Result<()> {
        let id = self.id(index);
        if let Some(&raw) = self.raw.get(&id)
            && let std::collections::btree_map::Entry::Vacant(entry) = self.custom.entry(id)
        {
            let code = strings::decode(raw)?;
            if code.is_empty() {
                return Err(Error::InvalidXml);
            }
            entry.insert(code);
        }
        Ok(())
    }

    pub(in crate::sheet) fn id(&self, index: u32) -> u32 {
        self.ids.get(index as usize).copied().unwrap_or(0)
    }

    pub(in crate::sheet) fn code(&self, id: u32) -> Option<&str> {
        self.custom
            .get(&id)
            .map(String::as_str)
            .or_else(|| super::builtin(id))
    }

    pub(in crate::sheet) fn assign(&self, sheet: Node<'_, '_>, table: &mut Table) -> Result<()> {
        if self.ids.is_empty() || self.ids.iter().all(|&id| self.code(id).is_none()) {
            return Ok(());
        }
        let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        let mut budget = MAX_EXPANDED_BYTES;
        for item in rows(data) {
            let (r, node) = item?;
            for entry in cells(node, r) {
                let (c, cell) = entry?;
                let index = cell.attribute("s").map(number).transpose()?.unwrap_or(0);
                if let Some(code) = self.code(self.id(index))
                    && table.number_format(r, c) != Some(code)
                {
                    budget = budget.checked_sub(code.len()).ok_or(Error::Limit)?;
                    table.set_number_format(r, c, Some(code.to_owned()))?;
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Added {
    ids: BTreeMap<String, u32>,
    next: u32,
}

impl Added {
    pub(super) fn resolve(&mut self, known: &Numbers<'_>, code: Option<&str>) -> Result<u32> {
        let Some(code) = code else { return Ok(0) };
        if let Some(&id) = self.ids.get(code) {
            return Ok(id);
        }
        if let Some((&id, _)) = known.custom.iter().find(|(_, v)| v.as_str() == code) {
            return Ok(id);
        }
        if let Some(id) =
            (1..=49).find(|&id| !known.raw.contains_key(&id) && known.code(id) == Some(code))
        {
            return Ok(id);
        }
        self.next = self.next.max(164);
        while known.raw.contains_key(&self.next) || known.ids.contains(&self.next) {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
        }
        if self.next > u16::MAX.into() {
            return Err(Error::Limit);
        }
        eoc_table::format::NumberFormat::parse(code).map_err(|_| Error::Unrepresentable)?;
        let id = self.next;
        self.next += 1;
        self.ids.insert(code.to_owned(), id);
        Ok(id)
    }

    pub(super) fn append(&self, root: Node<'_, '_>, ns: &str, edits: &mut Edits) -> Result<()> {
        if self.ids.is_empty() {
            return Ok(());
        }
        let mut xml = String::new();
        for (code, &id) in &self.ids {
            let escaped = strings::encode(code)?
                .replace('\n', "&#10;")
                .replace('\t', "&#9;");
            let item = format!(r#"<numFmt xmlns="{ns}" numFmtId="{id}" formatCode="{escaped}"/>"#);
            if item.len() > MAX_EXPANDED_BYTES - xml.len() {
                return Err(Error::Limit);
            }
            xml.push_str(&item);
        }
        if let Some(list) = child(root, "numFmts")? {
            if list.parent() != Some(root) {
                return Err(Error::Unrepresentable);
            }
            let count = children(list, "numFmt").count() + self.ids.len();
            set_attribute(list, "count", &count.to_string(), edits)?;
            edits.append(list, xml)?;
        } else {
            let pos = root
                .children()
                .find(Node::is_element)
                .ok_or(Error::InvalidXml)?
                .range()
                .start;
            edits.replace(
                pos..pos,
                format!(
                    r#"<numFmts xmlns="{ns}" count="{}">{xml}</numFmts>"#,
                    self.ids.len()
                ),
            );
        }
        Ok(())
    }
}
