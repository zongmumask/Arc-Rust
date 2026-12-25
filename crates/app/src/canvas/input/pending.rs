use arc_pdf_model::Vec2 as PageVec2;
use arc_pdf_worker::ActorError;
use egui::{Pos2, Rect};
use futures::channel::oneshot;

use super::MARKUP_DRAG_THRESHOLD;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct HitRevision {
    pub document: u64,
    pub content: u64,
    pub annotations: u64,
}

impl HitRevision {
    pub fn matches(&self, other: &Self) -> bool {
        self.document == other.document
            && self.content == other.content
            && self.annotations == other.annotations
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HitToken {
    pub gesture_id: u64,
    pub request_id: u64,
    pub page: usize,
    pub revision: HitRevision,
}

impl HitToken {
    pub fn new(
        gesture_id: u64,
        request_id: u64,
        page: usize,
        revision: HitRevision,
    ) -> Self {
        Self {
            gesture_id,
            request_id,
            page,
            revision,
        }
    }

    pub fn is_current(&self, current: &Self) -> bool {
        self.gesture_id == current.gesture_id
            && self.request_id == current.request_id
            && self.page == current.page
            && self.revision.matches(&current.revision)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeferredReplay {
    pub page: usize,
    pub press: Pos2,
    pub press_page: PageVec2,
    pub page_rect: Rect,
    pub latest: Option<Pos2>,
    pub latest_page: Option<PageVec2>,
    pub released: Option<Pos2>,
    pub released_page: Option<PageVec2>,
    pub exceeded_threshold: bool,
    pub left_page: bool,
    pub word: bool,
    pub cancelled: bool,
    pub tool_switched: bool,
}

impl DeferredReplay {
    pub fn new(
        page: usize,
        press: Pos2,
        press_page: PageVec2,
        page_rect: Rect,
        word: bool,
    ) -> Self {
        Self {
            page,
            press,
            press_page,
            page_rect,
            latest: None,
            latest_page: None,
            released: None,
            released_page: None,
            exceeded_threshold: false,
            left_page: false,
            word,
            cancelled: false,
            tool_switched: false,
        }
    }

    fn update_threshold(&mut self, pos: Pos2) {
        if (pos - self.press).length() > MARKUP_DRAG_THRESHOLD {
            self.exceeded_threshold = true;
        }
    }

    pub fn on_move(&mut self, pos: Pos2, page_point: Option<PageVec2>, inside_page: bool) {
        if self.cancelled || self.released.is_some() {
            return;
        }
        self.latest = Some(pos);
        self.update_threshold(pos);
        if inside_page {
            if let Some(point) = page_point {
                self.latest_page = Some(point);
            }
        } else {
            self.left_page = true;
        }
    }

    pub fn on_release(&mut self, pos: Pos2, page_point: Option<PageVec2>, inside_page: bool) {
        if self.cancelled || self.released.is_some() {
            return;
        }
        self.released = Some(pos);
        self.update_threshold(pos);
        if inside_page {
            if let Some(point) = page_point {
                self.released_page = Some(point);
                if self.latest_page.is_none() {
                    self.latest_page = Some(point);
                }
            }
        } else {
            self.left_page = true;
        }
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
    }

    pub fn on_tool_switch(&mut self) {
        self.tool_switched = true;
        self.cancelled = true;
    }

    pub fn dragged(&self) -> bool {
        self.exceeded_threshold
    }

    pub fn released_before_hit(&self) -> bool {
        self.released.is_some()
    }

    pub fn replay_target(&self) -> Option<PageVec2> {
        self.released_page.or(self.latest_page)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReplayPlan {
    Discard,
    Finish,
    Click {
        page: usize,
        char_index: usize,
        word: bool,
    },
    Drag {
        page: usize,
        anchor_index: usize,
        head: PageVec2,
    },
    ApplyAnchor {
        page: usize,
        char_index: usize,
    },
}

#[derive(Clone, Debug)]
pub struct PendingGesture {
    pub token: HitToken,
    pub gesture: DeferredReplay,
    pub replayed: bool,
}

impl PendingGesture {
    pub fn new(token: HitToken, gesture: DeferredReplay) -> Self {
        Self {
            token,
            gesture,
            replayed: false,
        }
    }

    pub fn is_current(&self, current: &HitToken) -> bool {
        !self.replayed && !self.gesture.cancelled && self.token.is_current(current)
    }

    pub fn replay_plan(&mut self, hit: Option<usize>) -> ReplayPlan {
        if self.replayed {
            return ReplayPlan::Discard;
        }
        if self.gesture.cancelled || self.gesture.tool_switched {
            self.replayed = true;
            return ReplayPlan::Discard;
        }
        self.replayed = true;
        let page = self.token.page;
        let Some(index) = hit else {
            return if self.gesture.released_before_hit() {
                ReplayPlan::Finish
            } else {
                ReplayPlan::Discard
            };
        };
        if self.gesture.dragged() {
            if let Some(head) = self.gesture.replay_target() {
                return ReplayPlan::Drag {
                    page,
                    anchor_index: index,
                    head,
                };
            }
        }
        if self.gesture.released_before_hit() {
            ReplayPlan::Click {
                page,
                char_index: index,
                word: self.gesture.word,
            }
        } else {
            ReplayPlan::ApplyAnchor {
                page,
                char_index: index,
            }
        }
    }
}

pub struct PendingHit {
    pub pending: PendingGesture,
    pub rx: oneshot::Receiver<Result<Option<usize>, ActorError>>,
}

impl PendingHit {
    pub fn new(
        token: HitToken,
        gesture: DeferredReplay,
        rx: oneshot::Receiver<Result<Option<usize>, ActorError>>,
    ) -> Self {
        Self {
            pending: PendingGesture::new(token, gesture),
            rx,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    fn revision() -> HitRevision {
        HitRevision {
            document: 1,
            content: 2,
            annotations: 3,
        }
    }

    fn token(gesture_id: u64, request_id: u64) -> HitToken {
        HitToken::new(gesture_id, request_id, 0, revision())
    }

    fn page_rect() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0))
    }

    #[test]
    fn token_rejects_stale_gesture_request_page_and_revision() {
        let current = token(2, 5);
        assert!(token(2, 5).is_current(&current));
        assert!(!token(1, 5).is_current(&current));
        assert!(!token(2, 4).is_current(&current));
        assert!(!HitToken::new(2, 5, 1, revision()).is_current(&current));
        assert!(!HitToken::new(
            2,
            5,
            0,
            HitRevision {
                document: 1,
                content: 9,
                annotations: 3
            }
        )
        .is_current(&current));
        assert!(!HitToken::new(
            2,
            5,
            0,
            HitRevision {
                document: 1,
                content: 2,
                annotations: 9
            }
        )
        .is_current(&current));
    }

    #[test]
    fn late_click_replays_once_and_second_call_discards() {
        let mut gesture = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            false,
        );
        gesture.on_release(pos2(10.0, 10.0), Some(PageVec2::new(10.0, 10.0)), true);
        let mut pending = PendingGesture::new(token(1, 1), gesture);
        assert!(pending.is_current(&token(1, 1)));
        assert_eq!(
            pending.replay_plan(Some(4)),
            ReplayPlan::Click {
                page: 0,
                char_index: 4,
                word: false
            }
        );
        assert_eq!(pending.replay_plan(Some(4)), ReplayPlan::Discard);
        assert!(!pending.is_current(&token(1, 1)));
    }

    #[test]
    fn late_drag_replays_with_latest_head_after_release() {
        let mut gesture = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            false,
        );
        gesture.on_move(pos2(30.0, 10.0), Some(PageVec2::new(30.0, 10.0)), true);
        gesture.on_release(pos2(40.0, 10.0), Some(PageVec2::new(40.0, 10.0)), true);
        let mut pending = PendingGesture::new(token(1, 1), gesture);
        assert_eq!(
            pending.replay_plan(Some(2)),
            ReplayPlan::Drag {
                page: 0,
                anchor_index: 2,
                head: PageVec2::new(40.0, 10.0)
            }
        );
        assert_eq!(pending.replay_plan(Some(2)), ReplayPlan::Discard);
    }

    #[test]
    fn drag_still_down_returns_drag_plan_once() {
        let mut gesture = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            false,
        );
        gesture.on_move(pos2(20.0, 10.0), Some(PageVec2::new(20.0, 10.0)), true);
        let mut pending = PendingGesture::new(token(1, 1), gesture);
        assert_eq!(
            pending.replay_plan(Some(2)),
            ReplayPlan::Drag {
                page: 0,
                anchor_index: 2,
                head: PageVec2::new(20.0, 10.0)
            }
        );
        assert_eq!(pending.replay_plan(Some(2)), ReplayPlan::Discard);
    }

    #[test]
    fn pending_hit_before_release_applies_anchor_then_waits() {
        let gesture = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            false,
        );
        let mut pending = PendingGesture::new(token(1, 1), gesture);
        assert_eq!(
            pending.replay_plan(Some(7)),
            ReplayPlan::ApplyAnchor {
                page: 0,
                char_index: 7
            }
        );
        assert_eq!(pending.replay_plan(Some(7)), ReplayPlan::Discard);
    }

    #[test]
    fn double_click_gesture_carries_word_and_stale_first_hit_is_rejected() {
        let mut first = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            false,
        );
        first.on_release(pos2(10.0, 10.0), Some(PageVec2::new(10.0, 10.0)), true);
        let first = PendingGesture::new(token(1, 1), first);
        let mut second = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            true,
        );
        second.on_release(pos2(10.0, 10.0), Some(PageVec2::new(10.0, 10.0)), true);
        let mut second = PendingGesture::new(token(2, 2), second);
        assert!(!first.is_current(&token(2, 2)));
        assert_eq!(
            second.replay_plan(Some(3)),
            ReplayPlan::Click {
                page: 0,
                char_index: 3,
                word: true
            }
        );
    }

    #[test]
    fn tool_switch_and_cancel_discard_late_result() {
        let mut gesture = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            false,
        );
        gesture.on_tool_switch();
        let mut pending = PendingGesture::new(token(1, 1), gesture);
        assert!(!pending.is_current(&token(1, 1)));
        assert_eq!(pending.replay_plan(Some(1)), ReplayPlan::Discard);
        assert_eq!(pending.replay_plan(Some(1)), ReplayPlan::Discard);
    }

    #[test]
    fn release_outside_page_marks_left_page_and_finishes() {
        let mut gesture = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            false,
        );
        gesture.on_release(pos2(200.0, 200.0), None, false);
        assert!(gesture.left_page);
        let mut pending = PendingGesture::new(token(1, 1), gesture);
        assert_eq!(pending.replay_plan(None), ReplayPlan::Finish);
    }

    #[test]
    fn drag_outside_page_uses_last_inside_head_or_finishes() {
        let mut gesture = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            false,
        );
        gesture.on_move(pos2(50.0, 10.0), Some(PageVec2::new(50.0, 10.0)), true);
        gesture.on_release(pos2(150.0, 10.0), None, false);
        let mut pending = PendingGesture::new(token(1, 1), gesture);
        assert_eq!(
            pending.replay_plan(Some(1)),
            ReplayPlan::Drag {
                page: 0,
                anchor_index: 1,
                head: PageVec2::new(50.0, 10.0)
            }
        );
    }

    #[test]
    fn double_click_before_first_hit_returns_only_second_replays() {
        let first_gesture = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            false,
        );
        let mut first = PendingGesture::new(token(1, 1), first_gesture);
        let second_gesture = DeferredReplay::new(
            0,
            pos2(10.0, 10.0),
            PageVec2::new(10.0, 10.0),
            page_rect(),
            true,
        );
        let mut second = PendingGesture::new(token(2, 2), second_gesture);
        assert!(!first.is_current(&token(2, 2)));
        assert_eq!(first.replay_plan(Some(0)), ReplayPlan::ApplyAnchor { page: 0, char_index: 0 });
        assert_eq!(
            second.replay_plan(Some(0)),
            ReplayPlan::ApplyAnchor { page: 0, char_index: 0 }
        );
        assert_eq!(second.replay_plan(Some(0)), ReplayPlan::Discard);
    }
}
