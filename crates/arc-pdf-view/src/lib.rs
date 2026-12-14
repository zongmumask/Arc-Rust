//! GPUI view layer: `PdfView` (layout, scroll, visibility) and `PageView`
//! (per-page preview/tiles). Rendering orchestration lives in arc-pdf-runtime.

mod annotation_layer;
mod navigation;
mod page_view;
mod pdf_view;
mod text_edit_session;
mod tool_state;
pub mod tooltip;

pub use annotation_layer::{AnnotationLayerKey, AnnotationLayerSnapshot, AnnotationRepresentation, AnnotationSelection};
pub use navigation::{NavigationEvent, NavigationPanel, NavigationPanelState};
pub use page_view::PageView;
pub use pdf_view::{
    AnnotationEdited, AnnotationPanelRequested, AnnotationSelected, AnnotationSelectionCleared,
    EditActionRequested, EditPhase, FillSignActionRequested, InkDragCommitted, PageFlightSource,
    PageResourcesReleased, PdfView, SelectionChanged, SelectionCommitted,
};
pub use text_edit_session::TextEditSession;
pub use tool_state::{ActiveSession, SwitchReceipt, ToolKind, ToolState, WorkMode};
