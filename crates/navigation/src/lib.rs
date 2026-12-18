//! Left navigation panel: Swift `PDFNavigationPanelState` equivalent.

mod annotations;
mod bookmark;
mod layers;
mod outline;
mod panel;
mod search;
mod thumbnail;

pub use arc_pdf_canvas::NavigationEvent;
pub(crate) use panel::NavColors;
pub use panel::{NavigationPanel, NavigationPanelChanged, NavigationPanelState};
