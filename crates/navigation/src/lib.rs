//! Left navigation panel: Swift `PDFNavigationPanelState` equivalent.

mod bookmark;
mod annotations;
mod layers;
mod outline;
mod panel;
mod search;
mod thumbnail;

pub use arc_pdf_canvas::NavigationEvent;
pub use panel::{NavigationPanel, NavigationPanelChanged, NavigationPanelState};
pub(crate) use panel::NavColors;
