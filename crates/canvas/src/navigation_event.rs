//! Cross-layer navigation events. Defined in `canvas` so the PDF view can
//! subscribe without depending on the navigation panel crate.

use arc_pdf_engine::AnnotationSubtype;
use arc_pdf_model::Rect;

pub enum NavigationEvent {
    SelectPage(usize),
    SelectPageWithOffset {
        page: usize,
        y: f32,
    },
    /// Select an annotation by its stable (page, index) identity. Ctrl/cmd
    /// click keeps the tool/session state intact; ordinary click selects and
    /// navigates, matching Swift's annotation list behaviour.
    SelectAnnotation {
        page: usize,
        index: usize,
        preserve_session: bool,
        subtype: AnnotationSubtype,
        rect: Rect,
    },
    ToggleLayer {
        index: usize,
        visible: bool,
    },
    SearchHighlight {
        page: usize,
        rect: Rect,
    },
}
