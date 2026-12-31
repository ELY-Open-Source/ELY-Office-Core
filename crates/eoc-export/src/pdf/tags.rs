use super::{Id, PdfError, Result, Writer, pt, unicode};
use crate::structure::{Key, Node, Role, Tree};
use std::collections::BTreeMap;
use std::fmt::Write;

enum Content {
    Marked { page: Id, index: usize },
    Object { page: Id, id: Id },
}

// ISO 32000-1 §14.7. Page content and annotations use distinct parent-tree keys.
pub(super) struct Tags {
    pub(super) tree: Tree,
    root: Id,
    ids: Vec<Option<Id>>,
    content: Vec<Vec<(Key, Content)>>,
    bounds: BTreeMap<Node, String>,
    parents: String,
    next: usize,
}

fn name(role: Role) -> String {
    match role {
        Role::Document => "Document",
        Role::Section => "Sect",
        Role::Paragraph => "P",
        Role::Heading(level) => return format!("H{level}"),
        Role::List(_) => "L",
        Role::Item => "LI",
        Role::Label => "Lbl",
        Role::Body => "LBody",
        Role::Table => "Table",
        Role::Row => "TR",
        Role::Header | Role::RowHeader => "TH",
        Role::Cell => "TD",
        Role::Note => "Note",
        Role::Reference => "Reference",
        Role::Link => "Link",
        Role::Figure => "Figure",
        Role::Formula => "Formula",
    }
    .into()
}

// Name tree keys are compared bytewise, so the element number has a fixed width.
fn note_key(index: usize) -> String {
    format!("(note{index:010})")
}

impl Tags {
    pub(super) fn new(out: &mut Writer<'_>, tree: Tree) -> Result<Self> {
        Ok(Self {
            tree,
            root: out.reserve()?,
            ids: Vec::new(),
            content: Vec::new(),
            bounds: BTreeMap::new(),
            parents: String::new(),
            next: 0,
        })
    }

    fn id(&mut self, out: &mut Writer<'_>, node: Node) -> Result<Id> {
        if self.ids.len() <= node.0 {
            self.ids.resize(self.tree.elements().len(), None);
        }
        if let Some(id) = self.ids[node.0] {
            return Ok(id);
        }
        let id = out.reserve()?;
        self.ids[node.0] = Some(id);
        Ok(id)
    }

    fn attach(&mut self, node: Node, key: Key, content: Content) {
        if self.content.len() <= node.0 {
            self.content
                .resize_with(self.tree.elements().len(), Vec::new);
        }
        self.content[node.0].push((key, content));
    }

    pub(super) fn mark(
        &mut self,
        out: &mut Writer<'_>,
        page: Id,
        index: usize,
        node: Node,
        key: Key,
    ) -> Result<(Id, String)> {
        self.attach(node, key, Content::Marked { page, index });
        Ok((self.id(out, node)?, name(self.tree.get(node).role)))
    }

    pub(super) fn link(
        &mut self,
        out: &mut Writer<'_>,
        page: Id,
        node: Node,
        annotation: Id,
    ) -> Result<usize> {
        let content = Content::Object {
            page,
            id: annotation,
        };
        self.attach(node, (usize::MAX, 0), content);
        let id = self.id(out, node)?;
        self.parent(&format!("{id} 0 R"))
    }

    /// Position and size in EMU from the top left of the page.
    pub(super) fn bounds(&mut self, node: Node, height: i64, [x, y, w, h]: [i64; 4]) {
        let value = format!(
            "[{} {} {} {}]",
            pt(x),
            pt(height - y - h),
            pt(x + w),
            pt(height - y)
        );
        self.bounds.insert(node, value);
    }

    pub(super) fn parent(&mut self, value: &str) -> Result<usize> {
        let index = self.next;
        write!(self.parents, " {index} {value}")?;
        self.next += 1;
        Ok(index)
    }

    fn attributes(&self, node: Node) -> Result<String> {
        let element = self.tree.get(node);
        let mut data = String::new();
        if let Some(language) = &element.language {
            write!(data, " /Lang ({language})")?;
        }
        if let Some(alt) = &element.alt {
            write!(data, " /Alt <{}>", unicode(alt, true)?)?;
        }
        match element.role {
            // ISO 32000-1 §14.8.5.7.
            Role::Header | Role::RowHeader | Role::Cell => {
                let [rows, columns] = element.spans;
                let mut table = String::new();
                if rows > 1 {
                    write!(table, " /RowSpan {rows}")?;
                }
                if columns > 1 {
                    write!(table, " /ColSpan {columns}")?;
                }
                match element.role {
                    Role::Header => table.push_str(" /Scope /Column"),
                    Role::RowHeader => table.push_str(" /Scope /Row"),
                    _ => {}
                }
                if !table.is_empty() {
                    write!(data, " /A << /O /Table{table} >>")?;
                }
            }
            Role::List(numbering) => {
                write!(data, " /A << /O /List /ListNumbering /{numbering} >>")?;
            }
            Role::Note => write!(data, " /ID {}", note_key(node.0))?,
            _ => {}
        }
        if let Some(bounds) = self.bounds.get(&node) {
            write!(data, " /A << /O /Layout /BBox {bounds} >>")?;
        }
        Ok(data)
    }

    pub(super) fn finish(mut self, out: &mut Writer<'_>) -> Result<Id> {
        let count = self.tree.elements().len();
        self.content.resize_with(count, Vec::new);
        // Elements without printed content disappear, except the cells that keep a table regular.
        let mut used = vec![false; count];
        used[0] = true;
        for index in (1..count).rev() {
            let element = &self.tree.elements()[index];
            used[index] |= !self.content[index].is_empty()
                || matches!(
                    element.role,
                    Role::Row | Role::Header | Role::RowHeader | Role::Cell
                );
            if used[index] {
                used[element.parent.0] = true;
            }
        }
        let mut children: Vec<Vec<(Key, Node)>> = vec![Vec::new(); count];
        for (index, element) in self.tree.elements().iter().enumerate().skip(1) {
            if used[index] {
                children[element.parent.0].push((element.key, Node(index)));
            }
        }
        let mut notes = String::new();
        let mut deep = false;
        for (index, children) in children.into_iter().enumerate() {
            if index.is_multiple_of(1024) {
                out.check()?;
            }
            if !used[index] {
                continue;
            }
            let node = Node(index);
            let id = self.id(out, node)?;
            let content = std::mem::take(&mut self.content[index]);
            let own = content.first().map(|(_, item)| match item {
                Content::Marked { page, .. } | Content::Object { page, .. } => *page,
            });
            let mut kids = Vec::new();
            for (key, item) in content {
                kids.push((
                    key,
                    match item {
                        Content::Marked { page, index } if own == Some(page) => index.to_string(),
                        Content::Marked { page, index } => {
                            format!("<< /Type /MCR /Pg {page} 0 R /MCID {index} >>")
                        }
                        Content::Object { page, id } => {
                            format!("<< /Type /OBJR /Obj {id} 0 R /Pg {page} 0 R >>")
                        }
                    },
                ));
            }
            for (key, child) in children {
                kids.push((key, format!("{} 0 R", self.id(out, child)?)));
            }
            kids.sort_by_key(|(key, _)| *key);
            let role = self.tree.get(node).role;
            deep |= matches!(role, Role::Heading(7..));
            if role == Role::Note {
                write!(notes, " {} {id} 0 R", note_key(index))?;
            }
            let parent = if index == 0 {
                self.root
            } else {
                self.id(out, self.tree.get(node).parent)?
            };
            let mut data = format!("<< /Type /StructElem /S /{} /P {parent} 0 R", name(role));
            if let Some(page) = own {
                write!(data, " /Pg {page} 0 R")?;
            }
            data.push_str(" /K [");
            for (_, kid) in &kids {
                data.push(' ');
                data.push_str(kid);
            }
            write!(data, " ]{} >>", self.attributes(node)?)?;
            out.object(id, &data)?;
        }
        let document = self.ids[0].ok_or(PdfError::InvalidStructure)?;
        let parent_tree = out.reserve()?;
        out.object(parent_tree, &format!("<< /Nums [{} ] >>", self.parents))?;
        let mut extra = String::new();
        if !notes.is_empty() {
            write!(extra, " /IDTree << /Names [{notes} ] >>")?;
        }
        if deep {
            // ISO 32000-1 §14.8.4.3.2 defines six heading levels.
            extra.push_str(" /RoleMap << /H7 /P /H8 /P /H9 /P >>");
        }
        out.object(self.root, &format!(
            "<< /Type /StructTreeRoot /K {document} 0 R /ParentTree {parent_tree} 0 R /ParentTreeNextKey {}{extra} >>",
            self.next
        ))?;
        Ok(self.root)
    }
}
