use arc_pdfium::{AnnotationSubtype, LinkTarget};
use egui::{CursorIcon, Pos2, Rect};

use super::pointer::{PagePointer, PointerBlock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Layer {
    Text = 0,
    Form = 1,
    Annotation = 2,
    Link = 3,
    Overlay = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageTool {
    Read,
    MarkupSelect,
    MarkupText,
    MarkupDraw,
    MarkupPoint,
    Eraser,
    Hand,
    FillSign,
    Edit,
}

impl PageTool {
    pub fn allows_read_hover(self) -> bool {
        matches!(self, Self::Read | Self::MarkupSelect)
    }

    pub fn allows_selection(self) -> bool {
        matches!(
            self,
            Self::Read
                | Self::MarkupSelect
                | Self::MarkupText
                | Self::MarkupPoint
                | Self::Eraser
                | Self::FillSign
        )
    }

    pub fn allows_link_click(self) -> bool {
        matches!(
            self,
            Self::Read
                | Self::MarkupSelect
                | Self::MarkupText
                | Self::MarkupPoint
                | Self::Eraser
        )
    }

    pub fn allows_annotation(self) -> bool {
        matches!(self, Self::Read | Self::MarkupSelect)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    Text {
        page: usize,
        char_index: Option<usize>,
    },
    Form {
        page: usize,
        field_name: String,
        field_type: i32,
        read_only: bool,
    },
    Annotation {
        page: usize,
        index: usize,
        subtype: AnnotationSubtype,
    },
    Link {
        page: usize,
        target: LinkTarget,
    },
    Overlay,
}

impl Owner {
    pub fn page(&self) -> Option<usize> {
        match self {
            Self::Text { page, .. }
            | Self::Form { page, .. }
            | Self::Annotation { page, .. }
            | Self::Link { page, .. } => Some(*page),
            Self::Overlay => None,
        }
    }

    fn rank(&self) -> (u8, usize, usize) {
        match self {
            Self::Text { page, char_index } => (0, *page, char_index.unwrap_or(0)),
            Self::Form { page, .. } => (1, *page, 0),
            Self::Annotation { page, index, .. } => (2, *page, *index),
            Self::Link { page, .. } => (3, *page, 0),
            Self::Overlay => (4, 0, 0),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HitShape {
    Rect(Rect),
    Rects(Vec<Rect>),
}

impl HitShape {
    pub fn contains(&self, pos: Pos2) -> bool {
        match self {
            Self::Rect(rect) => rect.contains(pos),
            Self::Rects(rects) => rects.iter().any(|rect| rect.contains(pos)),
        }
    }

    pub fn bounds(&self) -> Rect {
        match self {
            Self::Rect(rect) => *rect,
            Self::Rects(rects) => rects
                .iter()
                .copied()
                .reduce(|a, b| a.union(b))
                .unwrap_or(Rect::NOTHING),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub page: usize,
    pub layer: Layer,
    pub order: u32,
    pub owner: Owner,
    pub shape: HitShape,
    pub cursor: CursorIcon,
    pub draggable: bool,
}

impl Hit {
    pub fn rect(page: usize, layer: Layer, order: u32, owner: Owner, rect: Rect) -> Self {
        Self {
            page,
            layer,
            order,
            owner,
            shape: HitShape::Rect(rect),
            cursor: CursorIcon::Default,
            draggable: false,
        }
    }

    pub fn with_cursor(mut self, cursor: CursorIcon) -> Self {
        self.cursor = cursor;
        self
    }

    pub fn with_draggable(mut self, draggable: bool) -> Self {
        self.draggable = draggable;
        self
    }

    pub fn with_rects(mut self, rects: Vec<Rect>) -> Self {
        self.shape = if rects.len() == 1 {
            HitShape::Rect(rects[0])
        } else {
            HitShape::Rects(rects)
        };
        self
    }

    pub fn contains(&self, pos: Pos2) -> bool {
        self.shape.contains(pos)
    }

    pub fn allows(&self, tool: PageTool) -> bool {
        match self.layer {
            Layer::Link => tool.allows_link_click(),
            Layer::Annotation => tool.allows_annotation(),
            Layer::Form => tool.allows_selection(),
            Layer::Text => tool.allows_selection(),
            Layer::Overlay => false,
        }
    }

    fn rank(&self) -> (Layer, u32, (u8, usize, usize)) {
        (self.layer, self.order, self.owner.rank())
    }
}

#[derive(Clone, Debug, Default)]
pub struct PageRouter {
    hits: Vec<Hit>,
}

impl PageRouter {
    pub fn new() -> Self {
        Self { hits: Vec::new() }
    }

    pub fn add(&mut self, hit: Hit) {
        self.hits.push(hit);
    }

    pub fn extend(&mut self, hits: impl IntoIterator<Item = Hit>) {
        self.hits.extend(hits);
    }

    pub fn clear(&mut self) {
        self.hits.clear();
    }

    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    pub fn top(&self, pos: Pos2, tool: PageTool) -> Option<&Hit> {
        self.hits
            .iter()
            .filter(|hit| hit.allows(tool) && hit.contains(pos))
            .max_by_key(|hit| hit.rank())
    }

    pub fn top_with_extra(
        &self,
        pos: Pos2,
        tool: PageTool,
        extra: Option<Hit>,
    ) -> Option<Hit> {
        let extra = extra.filter(|hit| hit.allows(tool) && hit.contains(pos));
        match (self.top(pos, tool), extra) {
            (Some(base), Some(extra)) => {
                if extra.rank() >= base.rank() {
                    Some(extra)
                } else {
                    Some(base.clone())
                }
            }
            (Some(base), None) => Some(base.clone()),
            (None, Some(extra)) => Some(extra),
            (None, None) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageCursor {
    pub icon: CursorIcon,
    pub owner: Option<Owner>,
    pub captured: bool,
}

impl PageCursor {
    pub fn resolve(
        router: &PageRouter,
        pointer: &PagePointer,
        tool: PageTool,
        capture: Option<CursorIcon>,
        text_hover: Option<bool>,
        extra_text_hit: Option<Hit>,
    ) -> Self {
        if pointer.blocked != PointerBlock::None {
            return Self {
                icon: CursorIcon::Default,
                owner: None,
                captured: false,
            };
        }
        if let Some(icon) = capture {
            return Self {
                icon,
                owner: None,
                captured: true,
            };
        }
        let Some(pos) = pointer.pos else {
            return Self {
                icon: CursorIcon::Default,
                owner: None,
                captured: false,
            };
        };
        if let Some(hit) = router.top_with_extra(pos, tool, extra_text_hit) {
            if matches!(hit.owner, Owner::Text { .. }) {
                if text_hover == Some(false) {
                    return Self {
                        icon: CursorIcon::Default,
                        owner: None,
                        captured: false,
                    };
                }
                return Self {
                    icon: CursorIcon::Text,
                    owner: Some(hit.owner),
                    captured: false,
                };
            }
            return Self {
                icon: hit.cursor,
                owner: Some(hit.owner),
                captured: false,
            };
        }
        if text_hover == Some(true) && tool.allows_read_hover() {
            return Self {
                icon: CursorIcon::Text,
                owner: Some(Owner::Text {
                    page: 0,
                    char_index: None,
                }),
                captured: false,
            };
        }
        Self {
            icon: CursorIcon::Default,
            owner: None,
            captured: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    }

    fn link_hit(order: u32, area: Rect) -> Hit {
        Hit::rect(
            0,
            Layer::Link,
            order,
            Owner::Link {
                page: 0,
                target: LinkTarget::Uri("https://example.com".into()),
            },
            area,
        )
        .with_cursor(CursorIcon::PointingHand)
    }

    fn annotation_hit(order: u32, index: usize, area: Rect) -> Hit {
        Hit::rect(
            0,
            Layer::Annotation,
            order,
            Owner::Annotation {
                page: 0,
                index,
                subtype: AnnotationSubtype::Highlight,
            },
            area,
        )
    }

    fn text_hit(page: usize, char_index: usize, area: Rect) -> Hit {
        Hit::rect(
            page,
            Layer::Text,
            char_index as u32,
            Owner::Text {
                page,
                char_index: Some(char_index),
            },
            area,
        )
        .with_cursor(CursorIcon::Text)
    }

    #[test]
    fn layers_order_link_above_annotation_above_form_above_text() {
        let area = rect(0.0, 0.0, 20.0, 20.0);
        let mut router = PageRouter::new();
        router.add(text_hit(0, 1, area));
        router.add(Hit::rect(
            0,
            Layer::Form,
            0,
            Owner::Form {
                page: 0,
                field_name: "name".into(),
                field_type: 1,
                read_only: false,
            },
            area,
        ));
        router.add(annotation_hit(0, 0, area));
        router.add(link_hit(0, area));
        assert!(matches!(router.top(pos2(5.0, 5.0), PageTool::Read).unwrap().owner, Owner::Link { .. }));
        assert!(matches!(
            router.top(pos2(5.0, 5.0), PageTool::MarkupPoint).unwrap().owner,
            Owner::Link { .. }
        ));
        let mut form_over_text = PageRouter::new();
        form_over_text.add(text_hit(0, 1, area));
        form_over_text.add(Hit::rect(
            0,
            Layer::Form,
            0,
            Owner::Form {
                page: 0,
                field_name: "name".into(),
                field_type: 1,
                read_only: false,
            },
            area,
        ));
        assert!(matches!(
            form_over_text
                .top(pos2(5.0, 5.0), PageTool::MarkupPoint)
                .unwrap()
                .owner,
            Owner::Form { .. }
        ));
        let mut without_link = PageRouter::new();
        without_link.add(text_hit(0, 1, area));
        without_link.add(annotation_hit(0, 0, area));
        assert!(matches!(
            without_link.top(pos2(5.0, 5.0), PageTool::Read).unwrap().owner,
            Owner::Annotation { .. }
        ));
        let mut text_only = PageRouter::new();
        text_only.add(text_hit(0, 1, area));
        assert!(matches!(
            text_only.top(pos2(5.0, 5.0), PageTool::Read).unwrap().owner,
            Owner::Text { .. }
        ));
    }

    #[test]
    fn same_layer_uses_explicit_order_not_insertion_order() {
        let area = rect(0.0, 0.0, 20.0, 20.0);
        let mut forward = PageRouter::new();
        forward.add(annotation_hit(1, 0, area));
        forward.add(annotation_hit(5, 1, area));
        forward.add(annotation_hit(3, 2, area));
        let mut reverse = PageRouter::new();
        reverse.add(annotation_hit(3, 2, area));
        reverse.add(annotation_hit(1, 0, area));
        reverse.add(annotation_hit(5, 1, area));
        let a = forward.top(pos2(4.0, 4.0), PageTool::Read).unwrap();
        let b = reverse.top(pos2(4.0, 4.0), PageTool::Read).unwrap();
        assert_eq!(a.owner, b.owner);
        assert_eq!(a.order, 5);
    }

    #[test]
    fn top_respects_tool_filtering() {
        let area = rect(0.0, 0.0, 20.0, 20.0);
        let mut router = PageRouter::new();
        router.add(annotation_hit(0, 0, area));
        router.add(text_hit(0, 1, area));
        assert!(matches!(
            router.top(pos2(5.0, 5.0), PageTool::MarkupPoint).unwrap().owner,
            Owner::Text { .. }
        ));
        assert!(router.top(pos2(5.0, 5.0), PageTool::Hand).is_none());
        assert!(router.top(pos2(5.0, 5.0), PageTool::MarkupDraw).is_none());
        assert!(router.top(pos2(5.0, 5.0), PageTool::Edit).is_none());
    }

    #[test]
    fn top_returns_none_outside_all_shapes() {
        let mut router = PageRouter::new();
        router.add(annotation_hit(0, 0, rect(10.0, 10.0, 5.0, 5.0)));
        assert!(router.top(pos2(0.0, 0.0), PageTool::Read).is_none());
        assert!(router.top(pos2(12.0, 12.0), PageTool::Read).is_some());
    }

    #[test]
    fn cursor_and_press_use_the_same_top_hit() {
        let area = rect(10.0, 10.0, 30.0, 30.0);
        let mut router = PageRouter::new();
        router.add(text_hit(0, 1, area));
        router.add(annotation_hit(1, 7, area));
        let pointer = PagePointer::from_edges(
            Vec::new(),
            Some(pos2(20.0, 20.0)),
            None,
            None,
            false,
            false,
            PointerBlock::None,
        );
        let cursor = PageCursor::resolve(&router, &pointer, PageTool::Read, None, None, None);
        let press = router.top(pos2(20.0, 20.0), PageTool::Read).unwrap();
        assert_eq!(cursor.owner.as_ref(), Some(&press.owner));
        assert_eq!(cursor.icon, press.cursor);
    }

    #[test]
    fn cursor_capture_and_blocking_suppress_hover_ownership() {
        let area = rect(10.0, 10.0, 30.0, 30.0);
        let mut router = PageRouter::new();
        router.add(annotation_hit(0, 1, area).with_cursor(CursorIcon::Grab));
        let mut pointer = PagePointer::from_edges(
            Vec::new(),
            Some(pos2(20.0, 20.0)),
            None,
            None,
            false,
            false,
            PointerBlock::None,
        );
        let captured = PageCursor::resolve(
            &router,
            &pointer,
            PageTool::Read,
            Some(CursorIcon::Text),
            None,
            None,
        );
        assert!(captured.captured);
        assert_eq!(captured.icon, CursorIcon::Text);
        pointer.blocked = PointerBlock::Overlay;
        let blocked = PageCursor::resolve(
            &router,
            &pointer,
            PageTool::Read,
            Some(CursorIcon::Text),
            None,
            None,
        );
        assert_eq!(blocked.icon, CursorIcon::Default);
        assert!(!blocked.captured);
    }

    #[test]
    fn extra_text_hit_participates_in_same_ranking() {
        let area = rect(0.0, 0.0, 20.0, 20.0);
        let mut router = PageRouter::new();
        router.add(annotation_hit(0, 0, area));
        let extra = text_hit(0, 3, area);
        assert!(matches!(
            router
                .top_with_extra(pos2(5.0, 5.0), PageTool::Read, Some(extra.clone()))
                .unwrap()
                .owner,
            Owner::Annotation { .. }
        ));
        let empty = PageRouter::new();
        assert!(matches!(
            empty
                .top_with_extra(pos2(5.0, 5.0), PageTool::Read, Some(extra))
                .unwrap()
                .owner,
            Owner::Text { .. }
        ));
    }

    #[test]
    fn cursor_rejects_text_when_actor_disconfirms_candidate() {
        let area = rect(0.0, 0.0, 20.0, 20.0);
        let mut router = PageRouter::new();
        router.add(text_hit(0, 1, area));
        let pointer = PagePointer::from_edges(
            Vec::new(),
            Some(pos2(5.0, 5.0)),
            None,
            None,
            false,
            false,
            PointerBlock::None,
        );
        let cursor = PageCursor::resolve(
            &router,
            &pointer,
            PageTool::Read,
            None,
            Some(false),
            None,
        );
        assert_eq!(cursor.icon, CursorIcon::Default);
        let confirmed = PageCursor::resolve(
            &router,
            &pointer,
            PageTool::Read,
            None,
            Some(true),
            None,
        );
        assert_eq!(confirmed.icon, CursorIcon::Text);
    }
}
