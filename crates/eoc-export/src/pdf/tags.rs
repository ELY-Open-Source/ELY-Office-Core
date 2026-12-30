use super::{Id, Result, Writer, unicode};
use std::fmt::Write;

// ISO 32000-1 §14.7. Page content and annotations use distinct parent-tree keys.
pub(super) struct Tags {
    root: Id,
    document: Id,
    elements: String,
    parents: String,
    next: usize,
}

impl Tags {
    pub(super) fn new(out: &mut Writer<'_>) -> Result<Self> {
        Ok(Self {
            root: out.reserve()?,
            document: out.reserve()?,
            elements: String::new(),
            parents: String::new(),
            next: 0,
        })
    }

    fn element(
        &mut self,
        out: &mut Writer<'_>,
        page: Id,
        role: &str,
        child: &str,
        alt: &str,
    ) -> Result<Id> {
        let id = out.reserve()?;
        let alt = if alt.is_empty() {
            String::new()
        } else {
            format!(" /Alt <{}>", unicode(alt, true)?)
        };
        out.object(
            id,
            &format!(
                "<< /Type /StructElem /S /{role} /P {} 0 R /Pg {page} 0 R /K {child}{alt} >>",
                self.document
            ),
        )?;
        write!(self.elements, " {id} 0 R")?;
        Ok(id)
    }

    pub(super) fn mark(
        &mut self,
        out: &mut Writer<'_>,
        page: Id,
        mcid: usize,
        role: &str,
        alt: &str,
    ) -> Result<Id> {
        self.element(out, page, role, &mcid.to_string(), alt)
    }

    pub(super) fn link(&mut self, out: &mut Writer<'_>, page: Id, annotation: Id) -> Result<usize> {
        let child = format!("<< /Type /OBJR /Obj {annotation} 0 R /Pg {page} 0 R >>");
        let id = self.element(out, page, "Link", &child, "")?;
        self.parent(&format!("{id} 0 R"))
    }

    pub(super) fn parent(&mut self, value: &str) -> Result<usize> {
        let index = self.next;
        write!(self.parents, " {index} {value}")?;
        self.next += 1;
        Ok(index)
    }

    pub(super) fn finish(self, out: &mut Writer<'_>) -> Result<Id> {
        let parent_tree = out.reserve()?;
        out.object(parent_tree, &format!("<< /Nums [{} ] >>", self.parents))?;
        out.object(
            self.document,
            &format!(
                "<< /Type /StructElem /S /Document /P {} 0 R /K [{} ] >>",
                self.root, self.elements
            ),
        )?;
        out.object(self.root, &format!(
            "<< /Type /StructTreeRoot /K {} 0 R /ParentTree {parent_tree} 0 R /ParentTreeNextKey {} >>",
            self.document, self.next
        ))?;
        Ok(self.root)
    }
}
