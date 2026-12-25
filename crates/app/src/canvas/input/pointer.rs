use egui::{Event, InputState, Modifiers, PointerButton, Pos2, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PointerBlock {
    #[default]
    None,
    Modal,
    Overlay,
    OtherArea,
    OtherWidget,
    OutsideViewport,
}

impl PointerBlock {
    pub fn is_blocked(self) -> bool {
        !matches!(self, Self::None)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerEdgeKind {
    Press,
    Release,
    Move,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerEdge {
    pub kind: PointerEdgeKind,
    pub pos: Pos2,
    pub button: Option<PointerButton>,
    pub modifiers: Modifiers,
    pub blocked: PointerBlock,
}

impl PointerEdge {
    pub fn is_primary(&self) -> bool {
        self.button == Some(PointerButton::Primary)
    }

    pub fn is_primary_press(&self) -> bool {
        self.kind == PointerEdgeKind::Press && self.is_primary()
    }

    pub fn is_primary_release(&self) -> bool {
        self.kind == PointerEdgeKind::Release && self.is_primary()
    }

    pub fn is_move(&self) -> bool {
        self.kind == PointerEdgeKind::Move
    }

    pub fn is_blocked(&self) -> bool {
        self.blocked.is_blocked()
    }
}

#[derive(Clone, Debug)]
pub struct PointerEnv {
    pub viewport: Rect,
    pub modal_open: bool,
    pub other_widget_drag: bool,
    pub overlay_rects: Vec<Rect>,
    pub other_area_rects: Vec<Rect>,
}

impl Default for PointerEnv {
    fn default() -> Self {
        Self {
            viewport: Rect::NOTHING,
            modal_open: false,
            other_widget_drag: false,
            overlay_rects: Vec::new(),
            other_area_rects: Vec::new(),
        }
    }
}

impl PointerEnv {
    pub fn block_at(&self, pos: Pos2) -> PointerBlock {
        if self.modal_open {
            return PointerBlock::Modal;
        }
        if self.overlay_rects.iter().any(|rect| rect.contains(pos)) {
            return PointerBlock::Overlay;
        }
        if self.other_area_rects.iter().any(|rect| rect.contains(pos)) {
            return PointerBlock::OtherArea;
        }
        if self.other_widget_drag {
            return PointerBlock::OtherWidget;
        }
        if !self.viewport.contains(pos) {
            return PointerBlock::OutsideViewport;
        }
        PointerBlock::None
    }
}

#[derive(Clone, Debug, Default)]
pub struct PagePointer {
    pub pos: Option<Pos2>,
    pub origin: Option<Pos2>,
    pub edges: Vec<PointerEdge>,
    pub released: Option<Pos2>,
    pub primary_down: bool,
    pub any_down: bool,
    pub blocked: PointerBlock,
}

impl PagePointer {
    pub fn from_egui(input: &InputState, env: &PointerEnv) -> Self {
        let mut edges = Vec::new();
        for event in &input.events {
            match event {
                Event::PointerMoved(pos) => edges.push(PointerEdge {
                    kind: PointerEdgeKind::Move,
                    pos: *pos,
                    button: None,
                    modifiers: Modifiers::NONE,
                    blocked: env.block_at(*pos),
                }),
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => edges.push(PointerEdge {
                    kind: if *pressed {
                        PointerEdgeKind::Press
                    } else {
                        PointerEdgeKind::Release
                    },
                    pos: *pos,
                    button: Some(*button),
                    modifiers: *modifiers,
                    blocked: env.block_at(*pos),
                }),
                _ => {}
            }
        }
        let pos = input.pointer.hover_pos().or_else(|| input.pointer.latest_pos());
        let origin = input
            .pointer
            .press_origin()
            .or_else(|| {
                edges
                    .iter()
                    .rev()
                    .find(|edge| edge.is_primary_press())
                    .map(|edge| edge.pos)
            });
        let released = edges
            .iter()
            .rev()
            .find(|edge| edge.is_primary_release())
            .map(|edge| edge.pos);
        let blocked = pos
            .map(|pos| env.block_at(pos))
            .unwrap_or(PointerBlock::None);
        Self {
            pos,
            origin,
            edges,
            released,
            primary_down: input.pointer.primary_down(),
            any_down: input.pointer.any_down(),
            blocked,
        }
    }

    pub fn from_edges(
        edges: Vec<PointerEdge>,
        pos: Option<Pos2>,
        origin: Option<Pos2>,
        released: Option<Pos2>,
        primary_down: bool,
        any_down: bool,
        blocked: PointerBlock,
    ) -> Self {
        Self {
            pos,
            origin,
            edges,
            released,
            primary_down,
            any_down,
            blocked,
        }
    }

    pub fn primary_presses(&self) -> impl Iterator<Item = &PointerEdge> {
        self.edges.iter().filter(|edge| edge.is_primary_press())
    }

    pub fn primary_releases(&self) -> impl Iterator<Item = &PointerEdge> {
        self.edges.iter().filter(|edge| edge.is_primary_release())
    }

    pub fn moves(&self) -> impl Iterator<Item = &PointerEdge> {
        self.edges.iter().filter(|edge| edge.is_move())
    }

    pub fn hover_pos(&self) -> Option<Pos2> {
        if self.blocked.is_blocked() {
            None
        } else {
            self.pos
        }
    }

    pub fn latest_edge_pos(&self) -> Option<Pos2> {
        self.edges.last().map(|edge| edge.pos).or(self.pos)
    }

    pub fn is_down(&self) -> bool {
        self.primary_down
    }

    pub fn press_edges_on_page<'a>(&'a self, rects: &'a [Rect]) -> impl Iterator<Item = &'a PointerEdge> {
        self.primary_presses()
            .filter(move |edge| !edge.is_blocked() && rects.iter().any(|rect| rect.contains(edge.pos)))
    }
}

pub fn click_within_threshold(press: Pos2, release: Pos2, threshold: f32) -> bool {
    (release - press).length() <= threshold
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Context, RawInput};

    fn pointer_with(events: Vec<Event>, env: &PointerEnv) -> PagePointer {
        let ctx = Context::default();
        let mut result = None;
        let mut output = ctx.run_ui(
            RawInput {
                screen_rect: Some(env.viewport),
                events,
                ..Default::default()
            },
            |ui| {
                ui.ctx().input(|input| {
                    result = Some(PagePointer::from_egui(input, env));
                });
            },
        );
        output.textures_delta.clear();
        result.expect("pointer")
    }

    fn press(pos: Pos2) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }
    }

    fn release(pos: Pos2) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn edges_keep_order_for_multiple_clicks_in_one_frame() {
        let env = PointerEnv {
            viewport: Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)),
            ..Default::default()
        };
        let pointer = pointer_with(
            vec![
                press(pos2(10.0, 10.0)),
                release(pos2(10.0, 10.0)),
                press(pos2(30.0, 30.0)),
                release(pos2(30.0, 30.0)),
            ],
            &env,
        );
        let kinds: Vec<_> = pointer
            .edges
            .iter()
            .map(|edge| (edge.kind, edge.pos))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (PointerEdgeKind::Press, pos2(10.0, 10.0)),
                (PointerEdgeKind::Release, pos2(10.0, 10.0)),
                (PointerEdgeKind::Press, pos2(30.0, 30.0)),
                (PointerEdgeKind::Release, pos2(30.0, 30.0)),
            ]
        );
        assert_eq!(pointer.released, Some(pos2(30.0, 30.0)));
        assert_eq!(pointer.origin, Some(pos2(30.0, 30.0)));
    }

    #[test]
    fn release_position_is_retained_when_outside_viewport_and_page() {
        let env = PointerEnv {
            viewport: Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)),
            ..Default::default()
        };
        let pointer = pointer_with(
            vec![
                press(pos2(10.0, 10.0)),
                Event::PointerMoved(pos2(150.0, 150.0)),
                release(pos2(150.0, 150.0)),
            ],
            &env,
        );
        assert_eq!(pointer.released, Some(pos2(150.0, 150.0)));
        assert_eq!(pointer.blocked, PointerBlock::OutsideViewport);
        let release_edge = pointer.primary_releases().next().expect("release edge");
        assert_eq!(release_edge.pos, pos2(150.0, 150.0));
        assert_eq!(release_edge.blocked, PointerBlock::OutsideViewport);
        let press_edge = pointer.primary_presses().next().expect("press edge");
        assert_eq!(press_edge.blocked, PointerBlock::None);
    }

    #[test]
    fn modal_overlay_other_widget_and_area_block_input() {
        let pos = pos2(50.0, 50.0);
        let env = PointerEnv {
            viewport: Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)),
            ..Default::default()
        };
        assert_eq!(env.block_at(pos), PointerBlock::None);
        assert_eq!(
            PointerEnv {
                modal_open: true,
                ..env.clone()
            }
            .block_at(pos),
            PointerBlock::Modal
        );
        assert_eq!(
            PointerEnv {
                overlay_rects: vec![Rect::from_min_size(pos2(40.0, 40.0), vec2(20.0, 20.0))],
                ..env.clone()
            }
            .block_at(pos),
            PointerBlock::Overlay
        );
        assert_eq!(
            PointerEnv {
                other_area_rects: vec![Rect::from_min_size(pos2(40.0, 40.0), vec2(20.0, 20.0))],
                ..env.clone()
            }
            .block_at(pos),
            PointerBlock::OtherArea
        );
        assert_eq!(
            PointerEnv {
                other_widget_drag: true,
                ..env.clone()
            }
            .block_at(pos),
            PointerBlock::OtherWidget
        );
    }

    #[test]
    fn blocked_pointer_has_no_hover_position() {
        let env = PointerEnv {
            viewport: Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)),
            modal_open: true,
            ..Default::default()
        };
        let pointer = pointer_with(vec![Event::PointerMoved(pos2(50.0, 50.0))], &env);
        assert_eq!(pointer.hover_pos(), None);
        assert_eq!(pointer.blocked, PointerBlock::Modal);
    }

    #[test]
    fn primary_press_filter_only_returns_primary_button() {
        let env = PointerEnv {
            viewport: Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)),
            ..Default::default()
        };
        let pointer = pointer_with(
            vec![
                Event::PointerButton {
                    pos: pos2(10.0, 10.0),
                    button: PointerButton::Secondary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                press(pos2(20.0, 20.0)),
            ],
            &env,
        );
        let presses: Vec<_> = pointer.primary_presses().collect();
        assert_eq!(presses.len(), 1);
        assert_eq!(presses[0].pos, pos2(20.0, 20.0));
    }
}
