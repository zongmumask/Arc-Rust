#![allow(unused_imports, dead_code)]
mod hit_index;
mod pending;
mod pointer;
mod router;
mod transform;

pub use hit_index::{
    FormHitIndex, FormPageState, FormWidgetCandidate, PageHitIndex, PageTextIndex, ParityResult,
    TextIndexOutcome, TextIndexFallbackReason,
};
pub use pending::{
    DeferredReplay, HitRevision, HitToken, PendingGesture, PendingHit, ReplayPlan,
};
pub use pointer::{
    click_within_threshold, PagePointer, PointerBlock, PointerEdge, PointerEdgeKind, PointerEnv,
};
pub use router::{
    Hit, HitShape, Layer, Owner, PageCursor, PageRouter, PageTool,
};
pub use transform::{PageRotation, PageTransform};

use arc_pdf_model::Vec2 as PageVec2;
use egui::Pos2;

pub const MARKUP_DRAG_THRESHOLD: f32 = 3.0;
pub const SELECTION_SAMPLE_DISTANCE: f32 = 5.0;
pub const TEXT_HIT_TOLERANCE: f32 = 6.0;
pub const CLICK_DISTANCE_THRESHOLD: f32 = 6.0;

pub fn markup_drag_exceeded(press: Pos2, current: Pos2) -> bool {
    (current - press).length() > MARKUP_DRAG_THRESHOLD
}

pub fn markup_drag_threshold_page_points(scale: f32) -> f32 {
    MARKUP_DRAG_THRESHOLD / scale.max(f32::EPSILON)
}

pub fn selection_sample_reached(last: PageVec2, head: PageVec2) -> bool {
    (head.x - last.x).hypot(head.y - last.y) >= SELECTION_SAMPLE_DISTANCE
}

pub fn selection_sample_screen_distance(scale: f32) -> f32 {
    SELECTION_SAMPLE_DISTANCE * scale
}

pub fn text_hit_tolerance_screen(scale: f32) -> f32 {
    TEXT_HIT_TOLERANCE * scale
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    #[test]
    fn markup_drag_threshold_is_screen_logical_points_at_all_zooms() {
        for scale in [0.5, 1.0, 2.0] {
            let press = pos2(100.0, 100.0);
            let below = pos2(100.0 + MARKUP_DRAG_THRESHOLD * 0.99, 100.0);
            let above = pos2(100.0 + MARKUP_DRAG_THRESHOLD * 1.01, 100.0);
            assert!(!markup_drag_exceeded(press, below));
            assert!(markup_drag_exceeded(press, above));
            assert!((markup_drag_threshold_page_points(scale) * scale - MARKUP_DRAG_THRESHOLD).abs() < 1e-4);
        }
        assert_eq!(markup_drag_threshold_page_points(0.5), 6.0);
        assert_eq!(markup_drag_threshold_page_points(1.0), 3.0);
        assert_eq!(markup_drag_threshold_page_points(2.0), 1.5);
    }

    #[test]
    fn selection_sampling_distance_is_page_points_and_scales_on_screen() {
        let last = PageVec2::new(10.0, 10.0);
        let below = PageVec2::new(10.0 + SELECTION_SAMPLE_DISTANCE * 0.99, 10.0);
        let at = PageVec2::new(10.0 + SELECTION_SAMPLE_DISTANCE, 10.0);
        assert!(!selection_sample_reached(last, below));
        assert!(selection_sample_reached(last, at));
        assert_eq!(selection_sample_screen_distance(0.5), 2.5);
        assert_eq!(selection_sample_screen_distance(1.0), 5.0);
        assert_eq!(selection_sample_screen_distance(2.0), 10.0);
    }

    #[test]
    fn text_hit_tolerance_stays_pdfium_user_space_and_scales_on_screen() {
        assert_eq!(TEXT_HIT_TOLERANCE, 6.0);
        assert_eq!(text_hit_tolerance_screen(0.5), 3.0);
        assert_eq!(text_hit_tolerance_screen(1.0), 6.0);
        assert_eq!(text_hit_tolerance_screen(2.0), 12.0);
    }

    #[test]
    fn selection_click_threshold_is_screen_points() {
        for scale in [0.5, 1.0, 2.0] {
            let press = pos2(20.0, 20.0);
            let _ = scale;
            assert!(pointer::click_within_threshold(
                press,
                pos2(24.0, 20.0),
                6.0
            ));
            assert!(!pointer::click_within_threshold(
                press,
                pos2(30.0, 20.0),
                6.0
            ));
        }
    }

    #[test]
    fn screen_and_page_threshold_helpers_are_finite_for_zero_scale() {
        assert!(markup_drag_threshold_page_points(0.0).is_finite());
        assert!(selection_sample_reached(
            PageVec2::new(0.0, 0.0),
            PageVec2::new(3.0, 4.0)
        ));
        let _ = vec2(0.0, 0.0);
    }
}
