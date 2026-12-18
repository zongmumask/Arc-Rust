use arc_pdf_model::{ContentGeneration, DocumentId, PageId, Rect, Size};

pub const TILE_SIZE_PT: f32 = 128.0;
pub const PREFETCH_VERTICAL_FACTOR: f32 = 0.8;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Viewport {
    pub visible: Rect,
}

impl Viewport {
    pub fn new(visible: Rect) -> Self {
        Self { visible }
    }

    /// The existing Swift implementation expands only vertically, by 0.8 of
    /// the visible height on each side (`DocumentView.preloadVerticalMargin`).
    pub fn prefetch(&self) -> Rect {
        let margin = self.visible.size.height * PREFETCH_VERTICAL_FACTOR;
        Rect::new(
            self.visible.origin.x,
            self.visible.origin.y - margin,
            self.visible.size.width,
            self.visible.size.height + margin * 2.0,
        )
    }

    pub fn is_visible(&self, rect: Rect) -> bool {
        self.visible.intersects(rect)
    }

    /// The same vertical expansion, clamped to the document's content bounds.
    /// macOS lets `insetBy` produce negative y / beyond-last-page rects and relies
    /// on frame intersection; clamping makes the intent explicit and keeps the
    /// geometry well defined at the top and bottom of a document.
    pub fn prefetch_bounded(&self, content_height: f32) -> Rect {
        let raw = self.prefetch();
        if content_height <= 0.0 {
            return Rect::new(raw.origin.x, 0.0, raw.size.width, 0.0);
        }
        let top = raw.origin.y.max(0.0);
        let raw_bottom = raw.origin.y + raw.size.height;
        let bottom = raw_bottom.min(content_height);
        Rect::new(
            raw.origin.x,
            top,
            raw.size.width,
            (bottom - top).max(0.0),
        )
    }

    pub fn is_in_prefetch(&self, rect: Rect) -> bool {
        self.prefetch().intersects(rect)
    }

    pub fn is_in_bounded_prefetch(&self, rect: Rect, content_height: f32) -> bool {
        self.prefetch_bounded(content_height).intersects(rect)
    }
}

/// Discrete pixel scale. Continuous zoom must be quantized before it enters a
/// cache key; otherwise every zoom frame invalidates all tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScaleBucket(pub i16);

impl ScaleBucket {
    /// Quarter-octave buckets: bucket = round(log2(scale) * 4).
    pub fn from_scale(scale: f32) -> Self {
        let s = scale.max(1e-6);
        let bucket = (s.log2() * 4.0).round() as i16;
        Self(bucket)
    }

    pub fn scale(self) -> f32 {
        2.0f32.powf(self.0 as f32 / 4.0)
    }

    pub fn lower(self, steps: i16) -> Self {
        Self(self.0 - steps)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileCoord {
    pub col: i32,
    pub row: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RenderRole {
    Preview,
    Tile,
    Thumbnail,
    Annotation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RenderFlags {
    pub annotations: bool,
    pub forms: bool,
    pub night: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RenderKey {
    pub document: DocumentId,
    pub page: PageId,
    pub role: RenderRole,
    pub tile: Option<TileCoord>,
    pub bucket: ScaleBucket,
    pub generation: ContentGeneration,
    pub flags: RenderFlags,
}

impl RenderKey {
    pub fn preview(
        document: DocumentId,
        page: PageId,
        bucket: ScaleBucket,
        generation: ContentGeneration,
        flags: RenderFlags,
    ) -> Self {
        Self {
            document,
            page,
            role: RenderRole::Preview,
            tile: None,
            bucket,
            generation,
            flags,
        }
    }

    pub fn tile(
        document: DocumentId,
        page: PageId,
        tile: TileCoord,
        bucket: ScaleBucket,
        generation: ContentGeneration,
        flags: RenderFlags,
    ) -> Self {
        Self {
            document,
            page,
            role: RenderRole::Tile,
            tile: Some(tile),
            bucket,
            generation,
            flags,
        }
    }
}

/// Higher variants are served first by [`PriorityRenderQueue`].
///
/// The mapping mirrors the two-band reader model:
/// * `VisibleTile`   - high resolution tile in the strict visible rect
/// * `Preview`       - low resolution whole page in the visible rect
/// * `Prefetch`      - preview or bounded tile prefetch in the fixed extended band
/// * `Thumbnail`     - off-screen/navigation work
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Thumbnail,
    Prefetch,
    Preview,
    VisibleTile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RequestToken(pub u64);

#[derive(Clone, Debug, PartialEq)]
pub struct RenderRequest {
    pub key: RenderKey,
    pub rect_pt: Rect,
    pub pixel_size: Size,
    pub priority: Priority,
    pub token: RequestToken,
}

pub struct TileGrid;

impl TileGrid {
    /// 128pt cells clipped to the page rectangle.
    pub fn visible_tiles(page_rect: Rect, viewport: &Viewport) -> Vec<(TileCoord, Rect)> {
        let visible = viewport.visible;
        let first_col = (visible.origin.x / TILE_SIZE_PT).floor() as i32;
        let last_col =
            ((visible.origin.x + visible.size.width - 1.0) / TILE_SIZE_PT).floor() as i32;
        let first_row = (visible.origin.y / TILE_SIZE_PT).floor() as i32;
        let last_row =
            ((visible.origin.y + visible.size.height - 1.0) / TILE_SIZE_PT).floor() as i32;

        let mut result = Vec::new();
        for row in first_row..=last_row {
            for col in first_col..=last_col {
                let cell = Rect::new(
                    col as f32 * TILE_SIZE_PT,
                    row as f32 * TILE_SIZE_PT,
                    TILE_SIZE_PT,
                    TILE_SIZE_PT,
                );
                if let Some(clipped) = intersect(page_rect, cell) {
                    result.push((TileCoord { col, row }, clipped));
                }
            }
        }
        result
    }

    pub fn pixel_size(rect: Rect, bucket: ScaleBucket) -> Size {
        let scale = bucket.scale();
        Size::new(
            (rect.size.width * scale).ceil(),
            (rect.size.height * scale).ceil(),
        )
    }
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let min_x = a.origin.x.max(b.origin.x);
    let min_y = a.origin.y.max(b.origin.y);
    let max_x = (a.origin.x + a.size.width).min(b.origin.x + b.size.width);
    let max_y = (a.origin.y + a.size.height).min(b.origin.y + b.size.height);
    if max_x <= min_x || max_y <= min_y {
        None
    } else {
        Some(Rect::new(min_x, min_y, max_x - min_x, max_y - min_y))
    }
}

