//! Annotation presentation state for the P3 reader.
//!
//! Mirrors §5.6 of the migration spec: AP remains the persisted source of
//! truth, while the on-screen representation is chosen by subtype and
//! lifecycle. This module models only the choice and stable identity; the
//! raster itself is produced by the PDFium actor from a send-safe snapshot.

use arc_pdf_core::{PageId, Rect};
use arc_pdf_engine::AnnotationSubtype;
use arc_pdf_render::ScaleBucket;

/// Stable identity for an annotation, independent of display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnnotationSelection {
    pub page: PageId,
    pub index: usize,
}

/// Send-safe snapshot used to request an annotation layer raster.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationLayerSnapshot {
    pub selection: AnnotationSelection,
    pub subtype: AnnotationSubtype,
    pub rect: Rect,
}

/// On-screen representation. Never inferred from geometry: the subtype is
/// the only source of truth, matching the Swift legacy-bug fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationRepresentation {
    /// AP raster from `FPDFAnnot_RenderToBitmap`; used for markup/stamp/widget.
    Bitmap,
    /// Native vector path from annotation geometry; used for ink and shapes.
    Vector,
}

impl AnnotationRepresentation {
    /// Subtype + lifecycle dispatch. A draft annotation is always vector so
    /// editing can use live geometry; committed markup uses its AP raster.
    pub fn for_subtype(subtype: AnnotationSubtype, draft: bool) -> Self {
        if draft {
            return Self::Vector;
        }
        match subtype {
            AnnotationSubtype::Ink
            | AnnotationSubtype::Square
            | AnnotationSubtype::Circle
            | AnnotationSubtype::Line
            | AnnotationSubtype::Polygon
            | AnnotationSubtype::PolyLine => Self::Vector,
            _ => Self::Bitmap,
        }
    }
}

/// Layer id for idempotent creation: same selection + scale must never create
/// two layers (Swift's intermittent missing-annotation bug).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnnotationLayerKey {
    pub selection: AnnotationSelection,
    pub scale_bucket: ScaleBucket,
}

impl AnnotationLayerKey {
    pub fn new(selection: AnnotationSelection, scale_bucket: ScaleBucket) -> Self {
        Self {
            selection,
            scale_bucket,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn representation_uses_subtype_not_geometry() {
        assert_eq!(
            AnnotationRepresentation::for_subtype(AnnotationSubtype::Square, false),
            AnnotationRepresentation::Vector
        );
        assert_eq!(
            AnnotationRepresentation::for_subtype(AnnotationSubtype::Ink, false),
            AnnotationRepresentation::Vector
        );
        assert_eq!(
            AnnotationRepresentation::for_subtype(AnnotationSubtype::Highlight, false),
            AnnotationRepresentation::Bitmap
        );
        assert_eq!(
            AnnotationRepresentation::for_subtype(AnnotationSubtype::Highlight, true),
            AnnotationRepresentation::Vector
        );
    }

    #[test]
    fn layer_key_is_stable_for_same_selection_and_scale() {
        let selection = AnnotationSelection {
            page: PageId(2),
            index: 5,
        };
        assert_eq!(
            AnnotationLayerKey::new(selection, ScaleBucket(3)),
            AnnotationLayerKey::new(selection, ScaleBucket(3))
        );
        assert_ne!(
            AnnotationLayerKey::new(selection, ScaleBucket(3)),
            AnnotationLayerKey::new(selection, ScaleBucket(4))
        );
    }

    #[test]
    fn bitmap_only_layers_exclude_ink_and_shapes() {
        // Ink and shapes are vector representations; the raster actor must not
        // be asked for their AP. Markup and widgets use the bitmap path.
        for subtype in [
            AnnotationSubtype::Ink,
            AnnotationSubtype::Square,
            AnnotationSubtype::Circle,
            AnnotationSubtype::Line,
            AnnotationSubtype::Polygon,
            AnnotationSubtype::PolyLine,
        ] {
            assert_eq!(
                AnnotationRepresentation::for_subtype(subtype, false),
                AnnotationRepresentation::Vector
            );
        }
        for subtype in [
            AnnotationSubtype::Highlight,
            AnnotationSubtype::Stamp,
            AnnotationSubtype::Widget,
            AnnotationSubtype::FreeText,
        ] {
            assert_eq!(
                AnnotationRepresentation::for_subtype(subtype, false),
                AnnotationRepresentation::Bitmap
            );
        }
    }
}
