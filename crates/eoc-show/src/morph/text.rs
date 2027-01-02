use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{MorphMode, ResolvedBox};
use eoc_render::{Rotation, SlideTextLine, layout_slide_text};
use eoc_text::{Cluster, Fonts, LineBox};
use unicode_segmentation::UnicodeSegmentation;

use super::Result;

/// One shaped cluster at its baseline origin in the unrotated box.
#[derive(Clone, Debug)]
pub(super) struct Run {
    pub at: [f64; 2],
    pub angle: f64,
    pub rgb: [u8; 3],
    pub line: LineBox,
    bytes: Range<usize>,
    row: usize,
    label: bool,
}

#[derive(Debug, Default)]
pub(super) struct Runs {
    pub text: String,
    /// One glyph belongs to hidden and to visible text.
    pub divided: bool,
    pub runs: Vec<Run>,
}

/// Indices into the runs of both boxes.
#[derive(Debug, Default)]
pub(super) struct Plan {
    /// The same glyphs on both slides.
    pub moved: Vec<(usize, usize)>,
    /// The same characters with other glyphs, faded while they travel together.
    pub reshaped: Vec<(usize, usize)>,
    pub leaving: Vec<usize>,
    pub entering: Vec<usize>,
    pub replaced: bool,
}

impl Run {
    fn cluster(&self) -> &Cluster {
        &self.line.clusters[0]
    }

    pub fn size(&self) -> f64 {
        self.cluster().size_emu as f64
    }

    fn same_glyphs(&self, other: &Self) -> bool {
        let (a, b) = (self.cluster(), other.cluster());
        a.font == b.font
            && a.axes == b.axes
            && a.synthesis == b.synthesis
            && a.sideways == b.sideways
            && a.glyphs.len() == b.glyphs.len()
            && a.glyphs.iter().zip(&b.glyphs).all(|(x, y)| x.id == y.id)
            && (a.x_size_emu as f64 * b.size_emu as f64 - b.x_size_emu as f64 * a.size_emu as f64)
                .abs()
                <= 1e-4 * a.size_emu as f64 * b.size_emu as f64
    }
}

impl Runs {
    /// Returns the runs and the box size after fitting the shape to its text.
    pub fn new(
        fonts: &mut Fonts,
        content: &ResolvedBox,
        hidden: &[Range<usize>],
    ) -> Result<(Self, [u64; 2])> {
        let layout = layout_slide_text(fonts, content)?;
        let size = [layout.width, layout.height];
        let center = size.map(|v| v as f64 / 2.);
        let mut runs = Vec::new();
        let mut divided = false;
        let covered = |at: usize| hidden.iter().any(|h| h.contains(&at) || *h == (at..at));
        for (index, row) in SlideTextLine::positioned(layout, content)?
            .into_iter()
            .enumerate()
        {
            let paragraph = &content.paragraphs[row.paragraph];
            let start = paragraph.bytes.start;
            let turn = Rotation::new(row.rotation);
            let baseline = (row.y + row.line.ascent) as f64;
            for mut cluster in row.line.clusters {
                let bytes = if row.label {
                    start..start
                } else {
                    start + cluster.bytes.start..start + cluster.bytes.end
                };
                if cluster.glyphs.is_empty() {
                    continue;
                }
                let first = covered(bytes.start);
                divided |= bytes.clone().skip(1).any(|at| covered(at) != first);
                if first {
                    continue;
                }
                let format = if row.label {
                    paragraph
                        .flow
                        .numbering
                        .as_ref()
                        .and_then(|n| n.levels[usize::from(n.level)].format.color_rgb)
                        .or(paragraph.format.color_rgb)
                } else {
                    let at = cluster.bytes.start;
                    let next = paragraph.formats.partition_point(|f| f.bytes.end <= at);
                    paragraph
                        .formats
                        .get(next)
                        .filter(|f| f.bytes.contains(&at))
                        .and_then(|f| f.format.color_rgb)
                };
                let (x, y) = turn.apply(
                    (row.x + cluster.start) as f64,
                    baseline,
                    center[0],
                    center[1],
                );
                cluster.start = 0;
                runs.push(Run {
                    at: [x, y],
                    angle: f64::from(row.rotation),
                    rgb: format.unwrap_or_default(),
                    bytes,
                    row: index,
                    label: row.label,
                    line: LineBox {
                        bytes: cluster.bytes.clone(),
                        graphemes: cluster.graphemes.clone(),
                        offset: 0,
                        advance: cluster.advance,
                        hanging: 0,
                        metrics: row.line.metrics,
                        text_metrics: row.line.text_metrics,
                        ascent: row.line.ascent,
                        thickness: row.line.thickness,
                        clusters: vec![cluster].into(),
                        ruby: Vec::new(),
                        hyphenated: false,
                        marks: row.line.marks,
                    },
                });
            }
        }
        let text = content.text().to_owned();
        Ok((
            Self {
                text,
                divided,
                runs,
            },
            size,
        ))
    }

    /// Runs grouped into units in text order, with the characters that identify each unit.
    fn units(&self, mode: MorphMode) -> Vec<(String, Vec<usize>)> {
        let mut found = BTreeMap::<(bool, usize), (String, Vec<usize>)>::new();
        let words: Vec<_> = self.text.split_word_bound_indices().collect();
        for (index, run) in self.runs.iter().enumerate() {
            let (start, key) = if run.label {
                let glyphs = run.cluster().glyphs.iter().map(|g| g.id);
                (index, format!("{:?}", glyphs.collect::<Vec<_>>()))
            } else if mode == MorphMode::Word {
                let at = words.partition_point(|(start, _)| *start <= run.bytes.start);
                let (start, word) = words[at.saturating_sub(1)];
                (start, word.to_owned())
            } else {
                let value = self.text.get(run.bytes.clone()).unwrap_or_default();
                (index, value.to_owned())
            };
            if !run.label && key.trim().is_empty() {
                continue;
            }
            let entry = found.entry((run.label, start)).or_default();
            entry.0 = key;
            entry.1.push(index);
        }
        found
            .into_iter()
            .map(|((label, _), (key, runs))| (format!("{}{key}", u8::from(label)), runs))
            .collect()
    }
}

impl Plan {
    fn join(&mut self, from: &Runs, to: &Runs, old: &[usize], new: &[usize]) {
        if old.len() != new.len() {
            self.leaving.extend(old);
            self.entering.extend(new);
            return;
        }
        for (&a, &b) in old.iter().zip(new) {
            if from.runs[a].same_glyphs(&to.runs[b]) {
                self.moved.push((a, b));
            } else {
                self.reshaped.push((a, b));
            }
        }
    }

    pub fn new(from: &Runs, to: &Runs, mode: MorphMode) -> Self {
        let mut plan = Self::default();
        let all = |runs: &Runs| (0..runs.runs.len()).collect::<Vec<_>>();
        if mode == MorphMode::Object {
            let same = from.text == to.text
                && from.runs.len() == to.runs.len()
                && from
                    .runs
                    .iter()
                    .zip(&to.runs)
                    .all(|(a, b)| a.bytes == b.bytes && a.row == b.row && a.label == b.label);
            if same {
                plan.join(from, to, &all(from), &all(to));
            } else {
                plan.leaving = all(from);
                plan.entering = all(to);
                plan.replaced = true;
            }
            return plan;
        }
        let mut waiting = BTreeMap::<String, std::collections::VecDeque<Vec<usize>>>::new();
        for (key, runs) in to.units(mode) {
            waiting.entry(key).or_default().push_back(runs);
        }
        for (key, runs) in from.units(mode) {
            // The nth occurrence of a unit travels to its nth occurrence on the other slide.
            match waiting.get_mut(&key).and_then(|queue| queue.pop_front()) {
                Some(next) => plan.join(from, to, &runs, &next),
                None => plan.leaving.extend(runs),
            }
        }
        plan.entering
            .extend(waiting.into_values().flatten().flatten());
        plan
    }
}
