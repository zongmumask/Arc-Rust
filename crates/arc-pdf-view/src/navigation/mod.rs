//! Left navigation panel: Swift `PDFNavigationPanelController` equivalent.

mod bookmark;
mod annotations;
mod layers;
mod outline;
mod panel;
mod search;
mod thumbnail;

pub use panel::{NavigationEvent, NavigationPanel, NavigationPanelController};
pub(crate) use panel::NavColors;
