// SPDX-License-Identifier: GPL-3.0-only
//! UTF-16 break iteration and visual runs. Offsets are code units, including
//! surrogate pairs, regardless of how strings are stored by a Rust caller.
use icu::segmenter::{GraphemeClusterSegmenter, LineSegmenter, SentenceSegmenter, WordSegmenter};
use icu_properties::{CodePointMapData, props::BidiClass};
use std::ops::Range;
use unicode_bidi::utf16::ParagraphBidiInfo;
pub use unicode_bidi::{Direction, Level};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Character,
    Word,
    Line,
    Sentence,
}
pub struct Breaks {
    kind: Kind,
    offsets: Vec<usize>,
    index: usize,
}
impl Breaks {
    pub fn new(kind: Kind, text: &[u16]) -> Self {
        let mut result = Self {
            kind,
            offsets: Vec::new(),
            index: 0,
        };
        result.set_text(text);
        result
    }
    pub fn set_text(&mut self, text: &[u16]) {
        self.offsets = match self.kind {
            Kind::Character => GraphemeClusterSegmenter::new()
                .segment_utf16(text)
                .collect(),
            Kind::Word => WordSegmenter::new_auto(Default::default())
                .segment_utf16(text)
                .collect(),
            Kind::Sentence => SentenceSegmenter::new(Default::default())
                .segment_utf16(text)
                .collect(),
            Kind::Line => LineSegmenter::new_auto(Default::default())
                .segment_utf16(text)
                .collect(),
        };
        if self.offsets.is_empty() {
            self.offsets.push(0)
        }
        self.index = 0;
    }
    pub fn first(&mut self) -> usize {
        self.index = 0;
        self.current()
    }
    pub fn last(&mut self) -> usize {
        self.index = self.offsets.len() - 1;
        self.current()
    }
    pub fn current(&self) -> usize {
        self.offsets[self.index]
    }
    pub fn advance(&mut self) -> Option<usize> {
        if self.index + 1 == self.offsets.len() {
            return None;
        }
        self.index += 1;
        Some(self.current())
    }
    pub fn previous(&mut self) -> Option<usize> {
        self.index = self.index.checked_sub(1)?;
        Some(self.current())
    }
    pub fn following(&mut self, offset: usize) -> Option<usize> {
        let i = self.offsets.partition_point(|&n| n <= offset);
        self.index = i.min(self.offsets.len() - 1);
        self.offsets.get(i).copied()
    }
    pub fn preceding(&mut self, offset: usize) -> Option<usize> {
        let i = self.offsets.partition_point(|&n| n < offset);
        self.index = i.saturating_sub(1);
        (i != 0).then(|| self.current())
    }
    pub fn offsets(&self) -> &[usize] {
        &self.offsets
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub range: Range<usize>,
    pub level: Level,
}
pub struct Bidi {
    pub direction: Direction,
    pub paragraph_level: Level,
    pub visual_runs: Vec<Run>,
}
impl Bidi {
    /// Passing None chooses the first strong direction with an LTR fallback.
    pub fn paragraph(text: &[u16], base: Option<Level>) -> Self {
        // Match the Unicode release used by characters::direction.
        let classes = CodePointMapData::<BidiClass>::new();
        let info = ParagraphBidiInfo::new_with_data_source(&classes, text, base);
        let mut visual_runs = Vec::new();
        if !text.is_empty() {
            let (levels, runs) = info.visual_runs(0..text.len());
            visual_runs.extend(runs.into_iter().map(|range| Run {
                level: levels[range.start],
                range,
            }));
        }
        Self {
            direction: info.direction(),
            paragraph_level: info.paragraph_level,
            visual_runs,
        }
    }
}
