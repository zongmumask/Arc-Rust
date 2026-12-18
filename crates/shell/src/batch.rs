//! Shared batch task catalog, ported from Arc-macOS `BatchTaskID`.
//!
//! The PDF Tools popover and the Library sidebar launcher use the same three
//! document tasks. The batch window itself is a separate migration; keeping
//! the catalog here avoids the two entry points drifting apart.

use crate::style::{EDIT_WATERMARK_SVG, TOOLS_MERGE_SVG, TOOLS_OCR_SVG};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchTask {
    Ocr,
    Merge,
    Watermark,
}

impl BatchTask {
    pub(crate) const ALL: [Self; 3] = [Self::Ocr, Self::Merge, Self::Watermark];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Ocr => "batch-task-ocr",
            Self::Merge => "batch-task-merge",
            Self::Watermark => "batch-task-watermark",
        }
    }

    pub(crate) fn title_key(self) -> &'static str {
        match self {
            Self::Ocr => "OCR",
            Self::Merge => "tools.merge",
            Self::Watermark => "batch.category.watermark",
        }
    }

    pub(crate) fn subtitle_key(self) -> &'static str {
        match self {
            Self::Ocr => "tools.grid.ocr.subtitle",
            Self::Merge => "tools.grid.merge.subtitle",
            Self::Watermark => "tools.grid.watermark.subtitle",
        }
    }

    pub(crate) fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Ocr | Self::Watermark => &["pdf"],
            Self::Merge => &["pdf", "jpg", "jpeg", "png"],
        }
    }

    pub(crate) fn icon(self) -> &'static [u8] {
        match self {
            Self::Ocr => TOOLS_OCR_SVG,
            Self::Merge => TOOLS_MERGE_SVG,
            Self::Watermark => EDIT_WATERMARK_SVG,
        }
    }
}
