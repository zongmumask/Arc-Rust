//! Annotation and comment operations.

mod annotation_edit;
mod markup;
mod snapshot;

pub use annotation_edit::*;
pub use markup::*;
pub use snapshot::annotation_snapshots;
pub use arc_pdfium::{
    Annotation, AnnotationSnapshot, AnnotationSubtype, AnnotationVectorSnapshot, AppearancePath,
    PathOp, Rgb, VectorGeometry,
};
