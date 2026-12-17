//! Send-safe Fill & Sign content description shared by UI, actor and engine.
//!
//! Mirrors the Swift kernel mapping: Text/Date are FreeText annotations,
//! Check/Cross/Signature/Stamp are text stamps (with `/Name`), and a drawn
//! signature is an Ink annotation. Widget form fields use the separate
//! `FormHandler` path and never create these edits.

use crate::{PageId, Rect, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillSignTool {
    Text,
    Date,
    Signature,
    Check,
    Cross,
    Stamp,
    /// Image stamp (`/Name=/Image Stamp`), same as Swift `.image`.
    Image,
}

impl FillSignTool {
    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Date => "Date",
            Self::Signature => "Signature",
            Self::Check => "Checkmark",
            Self::Cross => "Cross",
            Self::Stamp => "Stamp",
            Self::Image => "Image",
        }
    }

    /// Stamp `/Name` markers, aligned byte-for-byte with Swift
    /// `FillSignContentType.stampName` so files cross-read on both sides.
    pub fn annot_name(self) -> &'static str {
        match self {
            Self::Text => "FillSignText",
            Self::Date => "FillSignDate",
            Self::Signature => "/SignatureImage",
            Self::Check => "/Checkmark",
            Self::Cross => "/MultiplicationX",
            Self::Stamp => "/Stamp",
            Self::Image => "/Image Stamp",
        }
    }

    pub fn default_text(self) -> &'static str {
        match self {
            Self::Text => "",
            Self::Date => "",
            Self::Signature => "Signature",
            Self::Check => "✓",
            Self::Cross => "✗",
            Self::Stamp => "Approved",
            Self::Image => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FillSignEdit {
    pub page: PageId,
    pub tool: FillSignTool,
    /// Bounding box in page view space (top-left origin, PDF points).
    pub rect: Rect,
    /// Content for text/date/stamp blocks. Drawn signatures ignore this.
    pub text: String,
    /// Ink path in page view space; only used by `FillSignTool::Signature`
    /// when the user draws instead of dropping a text signature.
    pub points: Vec<Vec2>,
    pub color: (f32, f32, f32),
    pub font_size: f32,
    /// Encoded PNG/JPEG bytes for `Image` (and image-backed signatures).
    pub image_bytes: Option<Vec<u8>>,
}

impl FillSignEdit {
    pub fn is_empty(&self) -> bool {
        if self.rect.size.width <= 0.0 || self.rect.size.height <= 0.0 {
            return true;
        }
        if self.tool == FillSignTool::Signature && !self.points.is_empty() {
            return false;
        }
        if self.image_bytes.is_some() {
            return false;
        }
        self.text.trim().is_empty()
    }
}
