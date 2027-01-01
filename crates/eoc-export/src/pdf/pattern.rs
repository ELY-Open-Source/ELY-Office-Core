use super::vector::Paints;
use super::*;
use eoc_model::{EMU_PER_PT, Fill};

impl Paints {
    /// Makes a pattern the fill color. Its dots start at the corner of the slide and ignore the
    /// transform of the shape (ISO 32000-1 8.7.3.1).
    pub(super) fn pattern(
        &mut self,
        out: &mut Writer<'_>,
        page: &mut Page,
        fill: &Fill,
        opacity: u8,
        unsupported: PdfError,
    ) -> Result<()> {
        let Fill::Pattern {
            rows,
            foreground,
            background,
            unit_emu,
        } = fill
        else {
            return Err(unsupported);
        };
        let (ink, paper) = (foreground[3], background[3]);
        if ink != paper && ink != 0 && paper != 0 {
            return Err(unsupported);
        }
        let mut cell = String::new();
        let color = |[r, g, b, _]: [u8; 4]| {
            let [r, g, b] = [r, g, b].map(|v| real(f64::from(v) / 255.));
            format!("{r} {g} {b} rg\n")
        };
        if paper != 0 {
            cell.push_str(&color(*background));
            cell.push_str("0 0 8 8 re f\n");
        }
        if ink != 0 {
            cell.push_str(&color(*foreground));
            for (y, row) in rows.iter().enumerate() {
                let mut x = 0;
                while x < 8 {
                    let run = (row << x).leading_ones();
                    if run > 0 {
                        writeln!(cell, "{x} {y} {run} 1 re")?;
                    }
                    x += run.max(1);
                }
            }
            cell.push_str("f\n");
        }
        let unit = *unit_emu as f64 / EMU_PER_PT as f64;
        let [x, y, left, top] = self.slide;
        let attrs = format!(
            " /Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 8 8] /XStep 8 /YStep 8 /Resources << >> /Matrix [{} 0 0 {} {} {}]",
            real(x * unit),
            real(-y * unit),
            real(left),
            real(top)
        );
        let id = out.stream(&attrs, cell.as_bytes())?;
        write!(self.patterns, " /P{id} {id} 0 R")?;
        self.opacity(
            page,
            ((u16::from(opacity) * u16::from(ink.max(paper)) + 127) / 255) as u8,
        )?;
        writeln!(page.content, "/Pattern cs /P{id} scn")?;
        Ok(())
    }
}
