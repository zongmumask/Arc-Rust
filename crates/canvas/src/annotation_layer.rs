//! Annotation presentation state for the P3 reader.
//!
//! Mirrors §5.6 of the migration spec: AP remains the persisted source of
//! truth, while the on-screen representation is chosen by subtype and
//! lifecycle. This module models only the choice and stable identity; the
//! raster itself is produced by the PDFium actor from a send-safe snapshot.

use arc_pdf_engine::{
    AnnotationSubtype, AnnotationVectorSnapshot, AppearancePath, PathOp, Rgb, VectorGeometry,
};
use arc_pdf_model::{PageId, Rect, Vec2};
use arc_pdf_render::ScaleBucket;
use gpui::{
    px, FillOptions, FillRule, LineCap, LineJoin, Path, PathBuilder, PathStyle, Pixels,
    StrokeOptions,
};

/// Stable identity for an annotation, independent of display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnnotationSelection {
    pub page: PageId,
    pub index: usize,
}

/// Send-safe snapshot used to request an annotation layer raster.
#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationLayerSnapshot {
    pub selection: AnnotationSelection,
    pub subtype: AnnotationSubtype,
    pub rect: Rect,
    /// Ink with alpha < 1 is a highlighter and must composite like markup.
    pub alpha: f32,
}

/// On-screen representation. Never inferred from geometry: the subtype is
/// the only source of truth, matching the Swift legacy-bug fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationRepresentation {
    /// AP raster from `FPDFAnnot_RenderToBitmap`; used for markup/stamp/widget.
    Bitmap,
    /// Native vector path from annotation geometry; used for ink and shapes.
    Vector,
}

/// Whether the annotation layer must let the page content show through.
/// Mirrors Swift `AnnotationLayer.usesMultiplyBlend`: markup annotations and
/// widgets are composited with multiply so text under a highlight stays
/// legible. The view paints these layers with `BlendMode::Multiply`.
pub fn uses_multiply_blend(subtype: AnnotationSubtype) -> bool {
    matches!(
        subtype,
        AnnotationSubtype::Highlight
            | AnnotationSubtype::Underline
            | AnnotationSubtype::Squiggly
            | AnnotationSubtype::Strikeout
            | AnnotationSubtype::Widget
    )
}

impl AnnotationRepresentation {
    /// Subtype + lifecycle dispatch. A draft annotation is always vector so
    /// editing can use live geometry; committed markup uses its AP raster.
    pub fn for_subtype(subtype: AnnotationSubtype, draft: bool) -> Self {
        if draft {
            return Self::Vector;
        }
        match subtype {
            AnnotationSubtype::Ink
            | AnnotationSubtype::Square
            | AnnotationSubtype::Circle
            | AnnotationSubtype::Line
            | AnnotationSubtype::Polygon
            | AnnotationSubtype::PolyLine => Self::Vector,
            _ => Self::Bitmap,
        }
    }
}

/// Layer id for idempotent creation: same selection + scale must never create
/// two layers (Swift's intermittent missing-annotation bug).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnnotationLayerKey {
    pub selection: AnnotationSelection,
    pub scale_bucket: ScaleBucket,
}

impl AnnotationLayerKey {
    pub fn new(selection: AnnotationSelection, scale_bucket: ScaleBucket) -> Self {
        Self {
            selection,
            scale_bucket,
        }
    }
}

/// A GPUI path and its paint colour, produced from a send-safe geometry snapshot.
#[derive(Clone)]
pub(crate) struct VectorPaintPath {
    pub path: Path,
    pub color: gpui::Rgba,
}

fn rgba(color: Rgb) -> gpui::Rgba {
    gpui::Rgba {
        r: color.r,
        g: color.g,
        b: color.b,
        a: 1.0,
    }
}

/// Annotation geometry is in PDF page space (bottom-left origin); the page
/// view is top-left. Flip once here so vector layers align with AP bitmaps.
fn map_point(
    value: Vec2,
    origin_x: f32,
    origin_y: f32,
    page_height: f32,
    zoom: f32,
    inset: f32,
) -> gpui::Point<Pixels> {
    gpui::point(
        px((value.x + origin_x) * zoom + inset),
        px((page_height - value.y + origin_y) * zoom),
    )
}

fn append_ops(
    builder: &mut PathBuilder,
    path: &AppearancePath,
    origin_x: f32,
    origin_y: f32,
    page_height: f32,
    zoom: f32,
    inset: f32,
) {
    let mut cursor = 0usize;
    for op in &path.ops {
        match op {
            PathOp::Move | PathOp::Line => {
                if let Some(p) = path.points.get(cursor) {
                    let mapped = map_point(*p, origin_x, origin_y, page_height, zoom, inset);
                    if *op == PathOp::Move {
                        builder.move_to(mapped);
                    } else {
                        builder.line_to(mapped);
                    }
                    cursor += 1;
                }
            }
            PathOp::Curve => {
                if let (Some(a), Some(b), Some(c)) = (
                    path.points.get(cursor),
                    path.points.get(cursor + 1),
                    path.points.get(cursor + 2),
                ) {
                    builder.cubic_bezier_to(
                        map_point(*c, origin_x, origin_y, page_height, zoom, inset),
                        map_point(*a, origin_x, origin_y, page_height, zoom, inset),
                        map_point(*b, origin_x, origin_y, page_height, zoom, inset),
                    );
                    cursor += 3;
                }
            }
            PathOp::Close => builder.close(),
        }
    }
}

/// Build native vector paint items for one committed annotation. The geometry
/// comes from the same dictionary/AP as the persisted appearance stream, so
/// screen and export stay in sync without re-rasterising on zoom (§5.6).
pub(crate) fn build_vector_paths(
    snapshot: &AnnotationVectorSnapshot,
    origin_x: f32,
    origin_y: f32,
    page_height: f32,
    zoom: f32,
    inset: f32,
) -> Vec<VectorPaintPath> {
    let mut out = Vec::new();
    match &snapshot.geometry {
        VectorGeometry::Ink {
            strokes,
            stroke,
            line_width,
        } => {
            let mut builder = PathBuilder::stroke(px((*line_width * zoom).max(0.5)));
            for stroke_points in strokes {
                for (index, p) in stroke_points.iter().enumerate() {
                    let mapped = map_point(*p, origin_x, origin_y, page_height, zoom, inset);
                    if index == 0 {
                        builder.move_to(mapped);
                    } else {
                        builder.line_to(mapped);
                    }
                }
            }
            if let (Ok(path), Some(color)) = (builder.build(), stroke) {
                out.push(VectorPaintPath {
                    path,
                    color: rgba(*color),
                });
            }
        }
        VectorGeometry::Paths { paths, .. } => {
            for path in paths {
                if path.has_fill {
                    let mut builder =
                        PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
                            fill_rule: if path.fill_type == 2 {
                                FillRule::EvenOdd
                            } else {
                                FillRule::NonZero
                            },
                        }));
                    append_ops(
                        &mut builder,
                        path,
                        origin_x,
                        origin_y,
                        page_height,
                        zoom,
                        inset,
                    );
                    if let (Ok(gpui_path), Some(color)) = (builder.build(), path.fill) {
                        out.push(VectorPaintPath {
                            path: gpui_path,
                            color: rgba(color),
                        });
                    }
                }
                if path.has_stroke {
                    let options = StrokeOptions {
                        line_width: (path.line_width * zoom).max(0.5),
                        line_cap: match path.line_cap {
                            0 => LineCap::Butt,
                            1 => LineCap::Round,
                            _ => LineCap::Square,
                        },
                        line_join: match path.line_join {
                            0 => LineJoin::Miter,
                            1 => LineJoin::Round,
                            _ => LineJoin::Bevel,
                        },
                        miter_limit: path.miter_limit.max(1.0),
                    };
                    let dash = path
                        .dash
                        .iter()
                        .map(|value| px(value * zoom))
                        .collect::<Vec<_>>();
                    let mut builder = PathBuilder::stroke(px(options.line_width))
                        .with_style(PathStyle::Stroke(options))
                        .dash_array(&dash);
                    append_ops(
                        &mut builder,
                        path,
                        origin_x,
                        origin_y,
                        page_height,
                        zoom,
                        inset,
                    );
                    if let (Ok(gpui_path), Some(color)) = (builder.build(), path.stroke) {
                        out.push(VectorPaintPath {
                            path: gpui_path,
                            color: rgba(color),
                        });
                    }
                }
            }
        }
        VectorGeometry::Empty => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn representation_uses_subtype_not_geometry() {
        assert_eq!(
            AnnotationRepresentation::for_subtype(AnnotationSubtype::Square, false),
            AnnotationRepresentation::Vector
        );
        assert_eq!(
            AnnotationRepresentation::for_subtype(AnnotationSubtype::Ink, false),
            AnnotationRepresentation::Vector
        );
        assert_eq!(
            AnnotationRepresentation::for_subtype(AnnotationSubtype::Highlight, false),
            AnnotationRepresentation::Bitmap
        );
        assert_eq!(
            AnnotationRepresentation::for_subtype(AnnotationSubtype::Highlight, true),
            AnnotationRepresentation::Vector
        );
    }

    #[test]
    fn layer_key_is_stable_for_same_selection_and_scale() {
        let selection = AnnotationSelection {
            page: PageId(2),
            index: 5,
        };
        assert_eq!(
            AnnotationLayerKey::new(selection, ScaleBucket(3)),
            AnnotationLayerKey::new(selection, ScaleBucket(3))
        );
        assert_ne!(
            AnnotationLayerKey::new(selection, ScaleBucket(3)),
            AnnotationLayerKey::new(selection, ScaleBucket(4))
        );
    }

    #[test]
    fn bitmap_only_layers_exclude_ink_and_shapes() {
        // Ink and shapes are vector representations; the raster actor must not
        // be asked for their AP. Markup and widgets use the bitmap path.
        for subtype in [
            AnnotationSubtype::Ink,
            AnnotationSubtype::Square,
            AnnotationSubtype::Circle,
            AnnotationSubtype::Line,
            AnnotationSubtype::Polygon,
            AnnotationSubtype::PolyLine,
        ] {
            assert_eq!(
                AnnotationRepresentation::for_subtype(subtype, false),
                AnnotationRepresentation::Vector
            );
        }
        for subtype in [
            AnnotationSubtype::Highlight,
            AnnotationSubtype::Stamp,
            AnnotationSubtype::Widget,
            AnnotationSubtype::FreeText,
        ] {
            assert_eq!(
                AnnotationRepresentation::for_subtype(subtype, false),
                AnnotationRepresentation::Bitmap
            );
        }
    }

    #[test]
    fn markup_and_widget_layers_request_multiply_blend() {
        for subtype in [
            AnnotationSubtype::Highlight,
            AnnotationSubtype::Underline,
            AnnotationSubtype::Squiggly,
            AnnotationSubtype::Strikeout,
            AnnotationSubtype::Widget,
        ] {
            assert!(uses_multiply_blend(subtype), "{subtype:?} must blend");
        }
        for subtype in [
            AnnotationSubtype::Ink,
            AnnotationSubtype::Square,
            AnnotationSubtype::Circle,
            AnnotationSubtype::Stamp,
            AnnotationSubtype::FreeText,
            AnnotationSubtype::Link,
        ] {
            assert!(!uses_multiply_blend(subtype), "{subtype:?} must not blend");
        }
    }

    #[test]
    fn vector_paths_are_built_from_ink_and_appearance_geometry() {
        let base = AnnotationVectorSnapshot {
            subtype: AnnotationSubtype::Ink,
            rect: Rect::new(10.0, 10.0, 40.0, 20.0),
            geometry: VectorGeometry::Ink {
                strokes: vec![vec![Vec2::new(10.0, 10.0), Vec2::new(50.0, 30.0)]],
                stroke: Some(Rgb {
                    r: 1.0,
                    g: 0.0,
                    b: 0.0,
                }),
                line_width: 2.0,
            },
        };
        assert_eq!(
            build_vector_paths(&base, 0.0, 0.0, 200.0, 2.0, 0.0).len(),
            1
        );

        let shape = AnnotationVectorSnapshot {
            subtype: AnnotationSubtype::Square,
            rect: Rect::new(10.0, 10.0, 40.0, 20.0),
            geometry: VectorGeometry::Paths {
                bbox: Rect::new(10.0, 10.0, 40.0, 20.0),
                paths: vec![AppearancePath {
                    ops: vec![PathOp::Move, PathOp::Line],
                    points: vec![Vec2::new(10.0, 10.0), Vec2::new(50.0, 30.0)],
                    has_fill: false,
                    fill: None,
                    has_stroke: true,
                    stroke: Some(Rgb {
                        r: 0.0,
                        g: 0.0,
                        b: 1.0,
                    }),
                    line_width: 1.0,
                    dash: Vec::new(),
                    dash_phase: 0.0,
                    line_cap: 1,
                    line_join: 1,
                    miter_limit: 4.0,
                    fill_type: 1,
                }],
            },
        };
        assert_eq!(
            build_vector_paths(&shape, 0.0, 0.0, 200.0, 2.0, 0.0).len(),
            1
        );
    }
}
