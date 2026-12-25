use arc_pdf_model::Vec2 as PageVec2;
use egui::{Pos2, Rect, Vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageRotation {
    None,
    Cw90,
    Cw180,
    Cw270,
}

impl PageRotation {
    pub fn from_pdfium(raw: i32) -> Self {
        match raw.rem_euclid(4) {
            1 => Self::Cw90,
            2 => Self::Cw180,
            3 => Self::Cw270,
            _ => Self::None,
        }
    }

    pub fn swaps_axes(self) -> bool {
        matches!(self, Self::Cw90 | Self::Cw270)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageTransform {
    pub page_rect: Rect,
    pub display_size: Vec2,
    pub scale: f32,
    pub crop_offset: (f32, f32),
    pub rotation: PageRotation,
}

impl PageTransform {
    pub fn new(
        page_rect: Rect,
        display_size: Vec2,
        scale: f32,
        crop_offset: (f32, f32),
        rotation: PageRotation,
    ) -> Self {
        Self {
            page_rect,
            display_size,
            scale,
            crop_offset,
            rotation,
        }
    }

    pub fn view_rect(&self) -> Rect {
        let scale = self.scale.max(f32::EPSILON);
        self.page_rect
            .translate(Vec2::new(-self.crop_offset.0 * scale, self.crop_offset.1 * scale))
    }

    pub fn unrotated_size(&self) -> Vec2 {
        if self.rotation.swaps_axes() {
            Vec2::new(self.display_size.y, self.display_size.x)
        } else {
            self.display_size
        }
    }

    pub fn screen_to_display(&self, pos: Pos2) -> PageVec2 {
        let view = self.view_rect();
        let scale = self.scale.max(f32::EPSILON);
        PageVec2::new((pos.x - view.min.x) / scale, (pos.y - view.min.y) / scale)
    }

    pub fn display_to_screen(&self, point: PageVec2) -> Pos2 {
        let view = self.view_rect();
        let scale = self.scale.max(f32::EPSILON);
        Pos2::new(
            view.min.x + point.x * scale,
            view.min.y + point.y * scale,
        )
    }

    pub fn display_to_unrotated(&self, point: PageVec2) -> PageVec2 {
        let width = self.display_size.x;
        let height = self.display_size.y;
        match self.rotation {
            PageRotation::None => point,
            PageRotation::Cw90 => PageVec2::new(point.y, width - point.x),
            PageRotation::Cw180 => PageVec2::new(width - point.x, height - point.y),
            PageRotation::Cw270 => PageVec2::new(height - point.y, point.x),
        }
    }

    pub fn unrotated_to_display(&self, point: PageVec2) -> PageVec2 {
        let width = self.display_size.x;
        let height = self.display_size.y;
        match self.rotation {
            PageRotation::None => point,
            PageRotation::Cw90 => PageVec2::new(width - point.y, point.x),
            PageRotation::Cw180 => PageVec2::new(width - point.x, height - point.y),
            PageRotation::Cw270 => PageVec2::new(point.y, height - point.x),
        }
    }

    pub fn screen_to_unrotated(&self, pos: Pos2) -> PageVec2 {
        self.display_to_unrotated(self.screen_to_display(pos))
    }

    pub fn unrotated_to_screen(&self, point: PageVec2) -> Pos2 {
        self.display_to_screen(self.unrotated_to_display(point))
    }

    pub fn display_rect_to_screen(&self, rect: Rect) -> Rect {
        let min = self.display_to_screen(PageVec2::new(rect.min.x, rect.min.y));
        let max = self.display_to_screen(PageVec2::new(rect.max.x, rect.max.y));
        Rect::from_min_max(min, max)
    }

    pub fn unrotated_rect_to_screen(&self, rect: Rect) -> Rect {
        let min = self.unrotated_to_screen(PageVec2::new(rect.min.x, rect.min.y));
        let max = self.unrotated_to_screen(PageVec2::new(rect.max.x, rect.max.y));
        Rect::from_min_max(
            Pos2::new(min.x.min(max.x), min.y.min(max.y)),
            Pos2::new(min.x.max(max.x), min.y.max(max.y)),
        )
    }

    pub fn screen_rect_to_display(&self, rect: Rect) -> Rect {
        let min = self.screen_to_display(rect.min);
        let max = self.screen_to_display(rect.max);
        Rect::from_min_max(
            Pos2::new(min.x.min(max.x), min.y.min(max.y)),
            Pos2::new(min.x.max(max.x), min.y.max(max.y)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transform(scale: f32, rotation: PageRotation, crop_offset: (f32, f32)) -> PageTransform {
        PageTransform::new(
            Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(200.0 * scale, 300.0 * scale)),
            Vec2::new(200.0, 300.0),
            scale,
            crop_offset,
            rotation,
        )
    }

    #[test]
    fn display_and_screen_round_trip_at_50_100_200_percent() {
        for scale in [0.5, 1.0, 2.0] {
            let t = transform(scale, PageRotation::None, (0.0, 0.0));
            for point in [PageVec2::new(0.0, 0.0), PageVec2::new(37.5, 81.25), PageVec2::new(200.0, 300.0)] {
                let screen = t.display_to_screen(point);
                let back = t.screen_to_display(screen);
                assert!((back.x - point.x).abs() < 1e-3);
                assert!((back.y - point.y).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn crop_offset_shifts_view_rect_and_point_mapping() {
        let t = transform(2.0, PageRotation::None, (10.0, 20.0));
        let view = t.view_rect();
        assert!((view.min.x - (100.0 - 20.0)).abs() < 1e-4);
        assert!((view.min.y - (50.0 + 40.0)).abs() < 1e-4);
        let screen = t.display_to_screen(PageVec2::new(0.0, 0.0));
        assert!((screen.x - view.min.x).abs() < 1e-4);
        assert!((screen.y - view.min.y).abs() < 1e-4);
        assert_eq!(t.screen_to_display(screen), PageVec2::new(0.0, 0.0));
    }

    #[test]
    fn rotation_maps_display_corners_to_unrotated_corners() {
        let w = 200.0;
        let h = 300.0;
        let corners = [
            PageVec2::new(0.0, 0.0),
            PageVec2::new(w, 0.0),
            PageVec2::new(w, h),
            PageVec2::new(0.0, h),
        ];
        for rotation in [
            PageRotation::None,
            PageRotation::Cw90,
            PageRotation::Cw180,
            PageRotation::Cw270,
        ] {
            let t = PageTransform::new(
                Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h)),
                Vec2::new(w, h),
                1.0,
                (0.0, 0.0),
                rotation,
            );
            for corner in corners {
                let display = t.unrotated_to_display(corner);
                let back = t.display_to_unrotated(display);
                assert!((back.x - corner.x).abs() < 1e-4);
                assert!((back.y - corner.y).abs() < 1e-4);
                let screen = t.unrotated_to_screen(corner);
                let screen_back = t.screen_to_unrotated(screen);
                assert!((screen_back.x - corner.x).abs() < 1e-4);
                assert!((screen_back.y - corner.y).abs() < 1e-4);
            }
            assert!(display_corner_in_bounds(t, rotation));
        }
    }

    fn display_corner_in_bounds(t: PageTransform, rotation: PageRotation) -> bool {
        let corners = [
            PageVec2::new(0.0, 0.0),
            PageVec2::new(t.display_size.x, 0.0),
            PageVec2::new(t.display_size.x, t.display_size.y),
            PageVec2::new(0.0, t.display_size.y),
        ];
        corners.iter().all(|corner| {
            let unrotated = t.display_to_unrotated(*corner);
            let _ = rotation;
            let size = t.unrotated_size();
            unrotated.x >= -1e-3
                && unrotated.y >= -1e-3
                && unrotated.x <= size.x + 1e-3
                && unrotated.y <= size.y + 1e-3
        })
    }

    #[test]
    fn cw90_display_maps_top_left_to_unrotated_top_right() {
        let t = transform(1.0, PageRotation::Cw90, (0.0, 0.0));
        let display_top_left = PageVec2::new(0.0, 0.0);
        assert_eq!(t.display_to_unrotated(display_top_left), PageVec2::new(0.0, 200.0));
        let display_top_right = PageVec2::new(200.0, 0.0);
        assert_eq!(t.display_to_unrotated(display_top_right), PageVec2::new(0.0, 0.0));
    }

    #[test]
    fn screen_rect_mapping_handles_scale_and_zoom() {
        for scale in [0.5, 1.0, 2.0] {
            let t = transform(scale, PageRotation::None, (0.0, 0.0));
            let rect = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(30.0, 40.0));
            let screen = t.display_rect_to_screen(rect);
            assert!((screen.width() - 30.0 * scale).abs() < 1e-4);
            assert!((screen.height() - 40.0 * scale).abs() < 1e-4);
            let back = t.screen_rect_to_display(screen);
            assert!((back.min.x - rect.min.x).abs() < 1e-3);
            assert!((back.min.y - rect.min.y).abs() < 1e-3);
        }
    }
}
