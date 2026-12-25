use crate::{serial, wide, BitmapGuard, EngineError, Result};
use arc_pdf_model::{Rect, Vec2};
use arc_pdfium_ext as ext;
use arc_pdfium_sys as sys;
use std::marker::PhantomData;
use std::ptr::NonNull;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathOp {
    Move,
    Line,
    Curve,
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppearancePath {
    pub ops: Vec<PathOp>,
    pub points: Vec<Vec2>,
    pub has_fill: bool,
    pub fill: Option<Rgb>,
    pub has_stroke: bool,
    pub stroke: Option<Rgb>,
    pub line_width: f32,
    pub dash: Vec<f32>,
    pub dash_phase: f32,
    pub line_cap: i32,
    pub line_join: i32,
    pub miter_limit: f32,
    pub fill_type: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum VectorGeometry {
    Ink {
        strokes: Vec<Vec<Vec2>>,
        stroke: Option<Rgb>,
        line_width: f32,
    },
    Paths {
        bbox: Rect,
        paths: Vec<AppearancePath>,
    },
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnnotationVectorSnapshot {
    pub subtype: AnnotationSubtype,
    pub rect: Rect,
    pub geometry: VectorGeometry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationSubtype {
    Unknown,
    Text,
    Link,
    FreeText,
    Line,
    Square,
    Circle,
    Polygon,
    PolyLine,
    Highlight,
    Underline,
    Squiggly,
    Strikeout,
    Stamp,
    Caret,
    Ink,
    Popup,
    FileAttachment,
    Sound,
    Movie,
    Widget,
    Screen,
    PrinterMark,
    TrapNet,
    Watermark,
    ThreeD,
    RichMedia,
    XfaWidget,
    Redact,
}

pub const DISPLAYABLE_ANNOTATION_SUBTYPE_MASK: u32 = (1 << 1)   // Text
    | (1 << 4)  // Line
    | (1 << 5)  // Square
    | (1 << 6)  // Circle
    | (1 << 7)  // Polygon
    | (1 << 8)  // PolyLine
    | (1 << 9)  // Highlight
    | (1 << 10) // Underline
    | (1 << 11) // Squiggly
    | (1 << 12) // Strikeout
    | (1 << 13) // Stamp
    | (1 << 15); // Ink

impl AnnotationSubtype {
    pub fn from_raw(raw: i32) -> Self {
        match raw {
            1 => Self::Text,
            2 => Self::Link,
            3 => Self::FreeText,
            4 => Self::Line,
            5 => Self::Square,
            6 => Self::Circle,
            7 => Self::Polygon,
            8 => Self::PolyLine,
            9 => Self::Highlight,
            10 => Self::Underline,
            11 => Self::Squiggly,
            12 => Self::Strikeout,
            13 => Self::Stamp,
            14 => Self::Caret,
            15 => Self::Ink,
            16 => Self::Popup,
            17 => Self::FileAttachment,
            18 => Self::Sound,
            19 => Self::Movie,
            20 => Self::Widget,
            21 => Self::Screen,
            22 => Self::PrinterMark,
            23 => Self::TrapNet,
            24 => Self::Watermark,
            25 => Self::ThreeD,
            26 => Self::RichMedia,
            27 => Self::XfaWidget,
            28 => Self::Redact,
            _ => Self::Unknown,
        }
    }

    pub fn is_listed(self) -> bool {
        matches!(
            self,
            Self::Text
                | Self::Line
                | Self::Square
                | Self::Circle
                | Self::Polygon
                | Self::PolyLine
                | Self::Highlight
                | Self::Underline
                | Self::Squiggly
                | Self::Strikeout
                | Self::Stamp
                | Self::Ink
        )
    }

    pub fn as_raw(self) -> i32 {
        match self {
            Self::Unknown => 0,
            Self::Text => 1,
            Self::Link => 2,
            Self::FreeText => 3,
            Self::Line => 4,
            Self::Square => 5,
            Self::Circle => 6,
            Self::Polygon => 7,
            Self::PolyLine => 8,
            Self::Highlight => 9,
            Self::Underline => 10,
            Self::Squiggly => 11,
            Self::Strikeout => 12,
            Self::Stamp => 13,
            Self::Caret => 14,
            Self::Ink => 15,
            Self::Popup => 16,
            Self::FileAttachment => 17,
            Self::Sound => 18,
            Self::Movie => 19,
            Self::Widget => 20,
            Self::Screen => 21,
            Self::PrinterMark => 22,
            Self::TrapNet => 23,
            Self::Watermark => 24,
            Self::ThreeD => 25,
            Self::RichMedia => 26,
            Self::XfaWidget => 27,
            Self::Redact => 28,
        }
    }
}

pub struct Annotation<'page> {
    pub(crate) handle: NonNull<sys::fpdf_annotation_t__>,
    pub subtype: AnnotationSubtype,
    pub rect: Rect,
    _page: PhantomData<&'page ()>,
}

impl<'page> Annotation<'page> {
    pub fn load(handle: NonNull<sys::fpdf_annotation_t__>) -> Self {
        let subtype = serial::with_pdfium(|| unsafe {
            AnnotationSubtype::from_raw(sys::FPDFAnnot_GetSubtype(handle.as_ptr()))
        });
        let rect = serial::with_pdfium(|| unsafe {
            let mut r = sys::FS_RECTF {
                left: 0.0,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            };
            if sys::FPDFAnnot_GetRect(handle.as_ptr(), &mut r) == 0 {
                return Rect::default();
            }
            Rect::new(r.left, r.bottom, r.right - r.left, r.top - r.bottom)
        });
        Self {
            handle,
            subtype,
            rect,
            _page: PhantomData,
        }
    }

    pub fn string_value(&self, key: &str) -> Result<String> {
        let key = std::ffi::CString::new(key).map_err(|_| EngineError::new("invalid annot key"))?;
        let len = serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_GetStringValue(
                self.handle.as_ptr(),
                key.as_ptr(),
                std::ptr::null_mut(),
                0,
            )
        });
        if len == 0 {
            return Ok(String::new());
        }
        let mut units = vec![0u16; len as usize];
        serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_GetStringValue(
                self.handle.as_ptr(),
                key.as_ptr(),
                units.as_mut_ptr(),
                len,
            );
        });
        while units.last() == Some(&0) {
            units.pop();
        }
        Ok(String::from_utf16_lossy(&units))
    }

    pub fn set_string_value(&self, key: &str, value: &str) -> Result<()> {
        let key = std::ffi::CString::new(key).map_err(|_| EngineError::new("invalid annot key"))?;
        let wide = wide::to_pdfium(value);
        let ok = serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_SetStringValue(self.handle.as_ptr(), key.as_ptr(), wide.as_ptr())
        });
        if ok == 0 {
            return Err(EngineError::new("FPDFAnnot_SetStringValue failed"));
        }
        Ok(())
    }

    pub fn set_rect(&mut self, rect: Rect) -> Result<()> {
        let fs = sys::FS_RECTF {
            left: rect.origin.x,
            bottom: rect.origin.y,
            right: rect.origin.x + rect.size.width,
            top: rect.origin.y + rect.size.height,
        };
        let ok =
            serial::with_pdfium(|| unsafe { sys::FPDFAnnot_SetRect(self.handle.as_ptr(), &fs) });
        if ok == 0 {
            return Err(EngineError::new("FPDFAnnot_SetRect failed"));
        }
        self.rect = rect;
        Ok(())
    }

    pub fn color(&self, color_type: sys::FPDFANNOT_COLORTYPE) -> Option<(u32, u32, u32, u32)> {
        let mut r = 0;
        let mut g = 0;
        let mut b = 0;
        let mut a = 255;
        let ok = serial::with_pdfium(|| unsafe {
            ext::FPDFAnnot_GetColorFromDict(
                self.handle.as_ptr() as ext::FPDF_ANNOTATION,
                color_type,
                &mut r,
                &mut g,
                &mut b,
                &mut a,
            )
        });
        if ok != 0 {
            return Some((r, g, b, a));
        }
        let ok = serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_GetColor(
                self.handle.as_ptr(),
                color_type,
                &mut r,
                &mut g,
                &mut b,
                &mut a,
            )
        });
        if ok == 0 {
            None
        } else {
            Some((r, g, b, a))
        }
    }

    pub fn quad_count(&self) -> usize {
        serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_CountAttachmentPoints(self.handle.as_ptr())
        })
    }

    /// Blend mode from the normal appearance stream's ExtGState (`/BM`), used
    /// to mirror macOS `AnnotationLayer.usesMultiplyBlend`.
    pub fn appearance_blend_mode(&self) -> String {
        let len = serial::with_pdfium(|| unsafe {
            ext::FPDFAnnot_GetAppearanceBlendMode(
                self.handle.as_ptr() as ext::FPDF_ANNOTATION,
                ext::FPDF_ANNOT_APPEARANCEMODE_NORMAL as std::os::raw::c_int,
                std::ptr::null_mut(),
                0,
            )
        });
        if len <= 1 || len > 64 {
            return String::new();
        }
        let mut buffer = vec![0u8; len as usize];
        let written = serial::with_pdfium(|| unsafe {
            ext::FPDFAnnot_GetAppearanceBlendMode(
                self.handle.as_ptr() as ext::FPDF_ANNOTATION,
                ext::FPDF_ANNOT_APPEARANCEMODE_NORMAL as std::os::raw::c_int,
                buffer.as_mut_ptr() as *mut std::os::raw::c_void,
                len,
            )
        });
        if written == 0 {
            return String::new();
        }
        buffer.truncate((written as usize).saturating_sub(1));
        String::from_utf8_lossy(&buffer).into_owned()
    }

    /// Renders the annotation's normal appearance to a bitmap, strictly
    /// following macOS `AnnotationRenderer.render` (widget uses
    /// `FPDF_Widget_RenderToBitmap` via `FormHandler`).
    pub fn render_appearance(
        &self,
        page: &crate::Page<'_>,
        form: Option<&crate::FormHandler<'_>>,
        scale: f32,
    ) -> Result<crate::AnnotationAppearance> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(EngineError::new("annotation render scale must be positive"));
        }
        if self.subtype == AnnotationSubtype::Widget {
            let Some(form) = form else {
                return Err(EngineError::new("no form handler for widget annotation"));
            };
            return form.render_widget_appearance(page, self, scale);
        }

        let annot_rect = ext::FS_RECTF {
            left: self.rect.origin.x,
            bottom: self.rect.origin.y,
            right: self.rect.origin.x + self.rect.size.width,
            top: self.rect.origin.y + self.rect.size.height,
        };
        let mut ap_bbox = ext::FS_RECTF {
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        };
        let has_ap_bbox = serial::with_pdfium(|| unsafe {
            ext::FPDFAnnot_GetAppearanceBBox(
                self.handle.as_ptr() as ext::FPDF_ANNOTATION,
                ext::FPDF_ANNOT_APPEARANCEMODE_NORMAL as std::os::raw::c_int,
                &mut ap_bbox,
            )
        }) != 0;
        let ap_w = ap_bbox.right - ap_bbox.left;
        let ap_h = ap_bbox.top - ap_bbox.bottom;
        let rect_w = annot_rect.right - annot_rect.left;
        let rect_h = annot_rect.top - annot_rect.bottom;
        let ap_bbox_is_local = has_ap_bbox
            && ap_bbox.left.abs() < 0.01
            && ap_bbox.bottom.abs() < 0.01
            && (ap_w - rect_w).abs() < 0.01
            && (ap_h - rect_h).abs() < 0.01;

        if has_ap_bbox {
            const PAD: f32 = 1.5;
            ap_bbox.left -= PAD;
            ap_bbox.bottom -= PAD;
            ap_bbox.right += PAD;
            ap_bbox.top += PAD;
        }
        let bitmap_rect = if has_ap_bbox { ap_bbox } else { annot_rect };
        let bitmap_w_f = bitmap_rect.right - bitmap_rect.left;
        let bitmap_h_f = bitmap_rect.top - bitmap_rect.bottom;
        if bitmap_w_f <= 0.0 || bitmap_h_f <= 0.0 {
            return Err(EngineError::new("empty annotation appearance bbox"));
        }
        let width = (bitmap_w_f * scale).ceil() as usize;
        let height = (bitmap_h_f * scale).ceil() as usize;
        if width == 0 || height == 0 || width > 8192 || height > 8192 {
            return Err(EngineError::new("invalid annotation bitmap size"));
        }
        let actual_scale_x = width as f32 / bitmap_w_f;
        let actual_scale_y = height as f32 / bitmap_h_f;

        let mut pixels = vec![0u8; width * height * 4];
        let stride = (width * 4) as std::os::raw::c_int;
        let bitmap = serial::with_pdfium(|| unsafe {
            sys::FPDFBitmap_CreateEx(
                width as std::os::raw::c_int,
                height as std::os::raw::c_int,
                sys::FPDFBitmap_BGRA as std::os::raw::c_int,
                pixels.as_mut_ptr() as *mut std::os::raw::c_void,
                stride,
            )
        });
        if bitmap.is_null() {
            return Err(EngineError::new(
                "FPDFBitmap_CreateEx failed for annotation",
            ));
        }
        let _guard = BitmapGuard(bitmap);
        serial::with_pdfium(|| unsafe {
            sys::FPDFBitmap_FillRect(
                bitmap,
                0,
                0,
                width as std::os::raw::c_int,
                height as std::os::raw::c_int,
                0,
            );
        });

        let crop_offset = page.crop_box_offset();
        let page_height = page.size()?.height;
        let matrix = if has_ap_bbox && !ap_bbox_is_local {
            let render_y = page_height - bitmap_rect.bottom - bitmap_h_f;
            ext::FS_MATRIX {
                a: actual_scale_x,
                b: 0.0,
                c: 0.0,
                d: actual_scale_y,
                e: -(bitmap_rect.left - crop_offset.0) * actual_scale_x,
                f: -(render_y + crop_offset.1) * actual_scale_y,
            }
        } else {
            let page_coord_y = page_height - annot_rect.bottom - rect_h;
            ext::FS_MATRIX {
                a: actual_scale_x,
                b: 0.0,
                c: 0.0,
                d: actual_scale_y,
                e: -(annot_rect.left - crop_offset.0 + bitmap_rect.left) * actual_scale_x,
                f: -(page_coord_y + crop_offset.1 + bitmap_rect.bottom) * actual_scale_y,
            }
        };
        let ok = serial::with_pdfium(|| unsafe {
            ext::FPDFAnnot_RenderToBitmap(
                bitmap as ext::FPDF_BITMAP,
                page.handle.as_ptr() as ext::FPDF_PAGE,
                self.handle.as_ptr() as ext::FPDF_ANNOTATION,
                &matrix,
            )
        });
        if ok == 0 {
            return Err(EngineError::new("FPDFAnnot_RenderToBitmap failed"));
        }

        let content_offset = if has_ap_bbox && ap_bbox_is_local {
            (bitmap_rect.left, bitmap_rect.bottom)
        } else if has_ap_bbox {
            (
                bitmap_rect.left - annot_rect.left,
                bitmap_rect.bottom - annot_rect.bottom,
            )
        } else {
            (0.0, 0.0)
        };
        Ok(crate::AnnotationAppearance {
            raster: crate::Raster {
                width,
                height,
                stride,
                pixels,
            },
            content_offset,
            image_size: (bitmap_w_f, bitmap_h_f),
        })
    }

    pub fn vector_geometry(&self, page: &crate::Page<'_>) -> Result<AnnotationVectorSnapshot> {
        let geometry = match self.subtype {
            AnnotationSubtype::Ink => self.ink_geometry(),
            AnnotationSubtype::Square
            | AnnotationSubtype::Circle
            | AnnotationSubtype::Line
            | AnnotationSubtype::Polygon
            | AnnotationSubtype::PolyLine => self.appearance_geometry(page),
            _ => VectorGeometry::Empty,
        };
        Ok(AnnotationVectorSnapshot {
            subtype: self.subtype,
            rect: self.rect,
            geometry,
        })
    }

    fn ink_geometry(&self) -> VectorGeometry {
        let strokes = serial::with_pdfium(|| unsafe {
            let count = sys::FPDFAnnot_GetInkListCount(self.handle.as_ptr());
            let mut strokes = Vec::new();
            for index in 0..count {
                let len = sys::FPDFAnnot_GetInkListPath(
                    self.handle.as_ptr(),
                    index,
                    std::ptr::null_mut(),
                    0,
                );
                if len == 0 {
                    continue;
                }
                let mut buffer = vec![sys::FS_POINTF { x: 0.0, y: 0.0 }; len as usize];
                let written = sys::FPDFAnnot_GetInkListPath(
                    self.handle.as_ptr(),
                    index,
                    buffer.as_mut_ptr(),
                    len,
                );
                strokes.push(
                    buffer[..(written as usize).min(buffer.len())]
                        .iter()
                        .map(|point| Vec2::new(point.x, point.y))
                        .collect(),
                );
            }
            strokes
        });
        let (stroke, line_width) = self.vector_style();
        VectorGeometry::Ink {
            strokes,
            stroke,
            line_width,
        }
    }

    fn appearance_geometry(&self, page: &crate::Page<'_>) -> VectorGeometry {
        let raw = serial::with_pdfium(|| unsafe {
            ext::FPDFExt_ExtractShapeAppearance(
                self.handle.as_ptr() as ext::FPDF_ANNOTATION,
                page.document_handle() as ext::FPDF_DOCUMENT,
            )
        });
        if raw.is_null() {
            return self.key_geometry();
        }
        let geometry = serial::with_pdfium(|| unsafe { Self::copy_appearance(&*raw, self.rect) });
        serial::with_pdfium(|| unsafe { ext::FPDFExt_FreeShapeAppearance(raw) });
        geometry.unwrap_or_else(|| self.key_geometry())
    }

    unsafe fn copy_appearance(
        raw: &ext::FPDFExt_ShapeAppearance,
        rect: Rect,
    ) -> Option<VectorGeometry> {
        let bbox = Rect::new(
            raw.bbox_left,
            raw.bbox_bottom,
            raw.bbox_right - raw.bbox_left,
            raw.bbox_top - raw.bbox_bottom,
        );
        if bbox.size.width <= 0.0 || bbox.size.height <= 0.0 || raw.path_count <= 0 {
            return None;
        }
        let map = |point: Vec2| {
            Vec2::new(
                rect.origin.x + (point.x - bbox.origin.x) / bbox.size.width * rect.size.width,
                rect.origin.y + (point.y - bbox.origin.y) / bbox.size.height * rect.size.height,
            )
        };
        let mut paths = Vec::new();
        for index in 0..raw.path_count as usize {
            let source = &*raw.paths.add(index);
            let ops = std::slice::from_raw_parts(source.ops, source.op_count.max(0) as usize);
            let points =
                std::slice::from_raw_parts(source.points, source.point_count.max(0) as usize);
            let mut out_ops = Vec::with_capacity(ops.len());
            let mut out_points = Vec::new();
            let mut cursor = 0usize;
            for raw_op in ops {
                let raw_op = *raw_op as u32;
                let (op, take) = if raw_op == ext::FPDFExt_PathOp_Move {
                    (PathOp::Move, 1)
                } else if raw_op == ext::FPDFExt_PathOp_Line {
                    (PathOp::Line, 1)
                } else if raw_op == ext::FPDFExt_PathOp_Curve {
                    (PathOp::Curve, 3)
                } else {
                    (PathOp::Close, 0)
                };
                for _ in 0..take {
                    if let (Some(x), Some(y)) = (points.get(cursor), points.get(cursor + 1)) {
                        out_points.push(map(Vec2::new(*x, *y)));
                        cursor += 2;
                    }
                }
                out_ops.push(op);
            }
            let dash = if source.dash_count > 0 && !source.dash.is_null() {
                std::slice::from_raw_parts(source.dash, source.dash_count as usize).to_vec()
            } else {
                Vec::new()
            };
            paths.push(AppearancePath {
                ops: out_ops,
                points: out_points,
                has_fill: source.has_fill != 0,
                fill: (source.has_fill_color != 0).then_some(Rgb {
                    r: source.fill_r,
                    g: source.fill_g,
                    b: source.fill_b,
                }),
                has_stroke: source.has_stroke != 0,
                stroke: (source.has_stroke_color != 0).then_some(Rgb {
                    r: source.stroke_r,
                    g: source.stroke_g,
                    b: source.stroke_b,
                }),
                line_width: source.line_width,
                dash,
                dash_phase: source.dash_phase,
                line_cap: source.line_cap,
                line_join: source.line_join,
                miter_limit: source.miter_limit,
                fill_type: source.fill_type,
            });
        }
        Some(VectorGeometry::Paths { bbox, paths })
    }

    fn key_geometry(&self) -> VectorGeometry {
        let line = if self.subtype == AnnotationSubtype::Line {
            serial::with_pdfium(|| unsafe {
                let mut start = sys::FS_POINTF { x: 0.0, y: 0.0 };
                let mut end = sys::FS_POINTF { x: 0.0, y: 0.0 };
                if sys::FPDFAnnot_GetLine(self.handle.as_ptr(), &mut start, &mut end) != 0 {
                    Some((Vec2::new(start.x, start.y), Vec2::new(end.x, end.y)))
                } else {
                    None
                }
            })
        } else {
            None
        };
        let (start, end) = line.unwrap_or((
            Vec2::new(self.rect.origin.x, self.rect.origin.y),
            Vec2::new(
                self.rect.origin.x + self.rect.size.width,
                self.rect.origin.y + self.rect.size.height,
            ),
        ));
        let (stroke, line_width) = self.vector_style();
        VectorGeometry::Paths {
            bbox: self.rect,
            paths: vec![AppearancePath {
                ops: vec![PathOp::Move, PathOp::Line],
                points: vec![start, end],
                has_fill: false,
                fill: None,
                has_stroke: true,
                stroke,
                line_width,
                dash: Vec::new(),
                dash_phase: 0.0,
                line_cap: 1,
                line_join: 1,
                miter_limit: 4.0,
                fill_type: 1,
            }],
        }
    }

    fn vector_style(&self) -> (Option<Rgb>, f32) {
        let stroke = self
            .color(sys::FPDFANNOT_COLORTYPE_FPDFANNOT_COLORTYPE_Color)
            .map(|(r, g, b, _)| Rgb {
                r: r as f32 / 255.0,
                g: g as f32 / 255.0,
                b: b as f32 / 255.0,
            });
        let width = serial::with_pdfium(|| unsafe {
            let mut style = ext::FPDFExt_BorderStyle_FPDFExt_BorderStyle_Solid;
            let mut width = 1.0f32;
            let mut dash_count = 0i32;
            let mut line_cap = 1i32;
            let mut line_join = 1i32;
            ext::FPDFAnnot_GetBorderStyle(
                self.handle.as_ptr() as ext::FPDF_ANNOTATION,
                &mut style,
                &mut width,
                std::ptr::null_mut(),
                &mut dash_count,
                &mut line_cap,
                &mut line_join,
            );
            width
        });
        (stroke, width.max(0.5))
    }

    pub fn markup_text(&self, page: &crate::Page<'_>) -> String {
        let Ok(text_page) = page.text_page() else {
            return String::new();
        };
        let mut result = String::new();
        for index in 0..self.quad_count() {
            let Some(q) = self.quad(index) else { continue };
            let left = q[0].min(q[6]) as f64;
            let right = q[0].max(q[6]) as f64;
            let top = q[1].max(q[7]) as f64;
            let bottom = q[1].min(q[7]) as f64;
            let bounded = text_page.bounded_text(left, top, right, bottom);
            if !bounded.is_empty() {
                result.push_str(&bounded);
                continue;
            }
            let corners = [(q[0], q[1]), (q[2], q[3]), (q[4], q[5]), (q[6], q[7])];
            let mut low = usize::MAX;
            let mut high = 0usize;
            for (x, y) in corners {
                if let Some(index) = text_page.char_index_at(x as f64, y as f64, 4.0, 4.0) {
                    low = low.min(index);
                    high = high.max(index);
                }
            }
            if low <= high {
                result.push_str(&text_page.text(low, high - low + 1).unwrap_or_default());
            }
        }
        result
    }

    pub fn has_arrowhead(&self) -> bool {
        if self.subtype != AnnotationSubtype::Line {
            return false;
        }
        serial::with_pdfium(|| unsafe {
            let mut start = ext::FPDFExt_LineEnding_FPDFExt_LineEnding_None;
            let mut end = ext::FPDFExt_LineEnding_FPDFExt_LineEnding_None;
            if ext::FPDFAnnot_GetLineEndingStyle(
                self.handle.as_ptr() as ext::FPDF_ANNOTATION,
                &mut start,
                &mut end,
            ) == 0
            {
                return false;
            }
            let arrow = |style: ext::FPDFExt_LineEnding| {
                style == ext::FPDFExt_LineEnding_FPDFExt_LineEnding_OpenArrow
                    || style == ext::FPDFExt_LineEnding_FPDFExt_LineEnding_ClosedArrow
            };
            arrow(start) || arrow(end)
        })
    }

    pub fn quad(&self, index: usize) -> Option<[f32; 8]> {
        let mut q = sys::FS_QUADPOINTSF {
            x1: 0.0,
            y1: 0.0,
            x2: 0.0,
            y2: 0.0,
            x3: 0.0,
            y3: 0.0,
            x4: 0.0,
            y4: 0.0,
        };
        let ok = serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_GetAttachmentPoints(self.handle.as_ptr(), index, &mut q)
        });
        if ok == 0 {
            None
        } else {
            Some([q.x1, q.y1, q.x2, q.y2, q.x3, q.y3, q.x4, q.y4])
        }
    }
}
#[cfg(test)]
mod tests {
    use crate::*;
    use arc_pdfium_ext as ext;
    use std::ptr::NonNull;

    #[test]
    fn annotation_render_appearance_produces_transparent_raster() {
        let runtime = crate::PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let doc = runtime.open_document(&fixture).expect("open fixture");
        let page = doc.page(arc_pdf_model::PageId(0)).expect("page");

        // Create an in-memory square annotation so the AP render path is
        // exercised regardless of the fixture's annotation set.
        let handle = serial::with_pdfium(|| unsafe {
            sys::FPDFPage_CreateAnnot(page.handle.as_ptr(), sys::FPDF_ANNOT_SQUARE as i32)
        });
        let handle = NonNull::new(handle).expect("create square annotation");
        let rect = arc_pdf_model::Rect::new(20.0, 20.0, 80.0, 40.0);
        let annot = Annotation::load(handle);
        let mut annot = annot;
        annot.set_rect(rect).expect("set annotation rect");
        annot
            .set_string_value("Contents", "P3 annotation layer")
            .expect("set annotation contents");

        let appearance = annot
            .render_appearance(&page, None, 2.0)
            .expect("render annotation appearance");
        let raster = appearance.raster;
        assert!(raster.width > 0 && raster.height > 0);
        assert_eq!(raster.pixels.len(), raster.width * raster.height * 4);
        // PDFium may legitimately produce a fully transparent AP for a newly
        // created annotation without a generated appearance stream. What we
        // verify here is the real FPDFAnnot_RenderToBitmap path and raster
        // shape; AP generation itself is a P3 follow-up seam.
        assert_eq!(raster.stride, (raster.width * 4) as i32);

        let vector = annot
            .vector_geometry(&page)
            .expect("snapshot vector geometry");
        assert_eq!(vector.subtype, AnnotationSubtype::Square);
        match vector.geometry {
            VectorGeometry::Paths { paths, .. } => {
                assert!(!paths.is_empty());
                assert!(paths[0].points.len() >= 2);
            }
            other => panic!("expected path geometry, got {other:?}"),
        }
    }

    #[test]
    fn annotation_with_appearance_stream_renders_visible_pixels() {
        let runtime = crate::PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let doc = runtime.open_document(&fixture).expect("open fixture");
        let page = doc.page(arc_pdf_model::PageId(0)).expect("page");
        let handle = serial::with_pdfium(|| unsafe {
            sys::FPDFPage_CreateAnnot(page.handle.as_ptr(), sys::FPDF_ANNOT_SQUARE as i32)
        });
        let handle = NonNull::new(handle).expect("create square annotation");
        let mut annot = Annotation::load(handle);
        let rect = arc_pdf_model::Rect::new(20.0, 20.0, 80.0, 40.0);
        annot.set_rect(rect).expect("set rect");

        let ap = "q 1 0 0 rg 0 0 20 10 re f Q";
        let wide = wide::to_pdfium(ap);
        let ok = serial::with_pdfium(|| unsafe {
            ext::FPDFAnnot_SetAppearanceWithBBox(
                annot.handle.as_ptr() as ext::FPDF_ANNOTATION,
                sys::FPDF_ANNOT_APPEARANCEMODE_NORMAL as i32,
                rect.size.width,
                rect.size.height,
                wide.as_ptr() as ext::FPDF_WIDESTRING,
                std::ptr::null(),
            )
        });
        assert_ne!(ok, 0, "appearance stream must be accepted");

        let appearance = annot
            .render_appearance(&page, None, 2.0)
            .expect("render annotation AP");
        assert!(
            appearance
                .raster
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[3] > 0),
            "annotation with an appearance stream must produce visible pixels"
        );
    }

    #[test]
    fn created_annotation_survives_save_and_is_listed_as_snapshot() {
        let runtime = crate::PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let doc = runtime.open_document(&fixture).expect("open fixture");
        let page = doc.page(arc_pdf_model::PageId(0)).expect("page");
        let handle = serial::with_pdfium(|| unsafe {
            sys::FPDFPage_CreateAnnot(page.handle.as_ptr(), sys::FPDF_ANNOT_SQUARE as i32)
        });
        let handle = NonNull::new(handle).expect("create square annotation");
        let mut annot = Annotation::load(handle);
        annot
            .set_rect(arc_pdf_model::Rect::new(40.0, 640.0, 80.0, 30.0))
            .expect("set rect");
        annot
            .set_string_value("Contents", "visible annotation")
            .expect("set contents");
        serial::with_pdfium(|| unsafe {
            sys::FPDFAnnot_SetColor(
                annot.handle.as_ptr(),
                sys::FPDFANNOT_COLORTYPE_FPDFANNOT_COLORTYPE_Color,
                255,
                0,
                0,
                255,
            )
        });

        let dir = tempfile::tempdir().expect("temp dir");
        let saved = dir.path().join("with-annot.pdf");
        crate::save::save_document(&doc, &saved).expect("save document");
        let reopened = runtime.open_document(&saved).expect("reopen document");
        let page = reopened.page(arc_pdf_model::PageId(0)).expect("page");
        let annotations = page.annotations();
        assert!(
            annotations
                .iter()
                .any(|item| item.string_value("Contents").unwrap_or_default()
                    == "visible annotation"),
            "saved annotation must be readable so the view can build a layer"
        );
    }

    #[test]
    fn rendered_appearance_fills_the_padded_ap_frame() {
        let runtime = crate::PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let doc = runtime.open_document(&fixture).expect("open fixture");
        let page = doc.page(arc_pdf_model::PageId(0)).expect("page");
        let handle = serial::with_pdfium(|| unsafe {
            sys::FPDFPage_CreateAnnot(page.handle.as_ptr(), sys::FPDF_ANNOT_SQUARE as i32)
        });
        let handle = NonNull::new(handle).expect("create square annotation");
        let mut annot = Annotation::load(handle);
        let rect = arc_pdf_model::Rect::new(100.0, 600.0, 40.0, 20.0);
        annot.set_rect(rect).expect("set rect");
        let ap = "q 1 0 0 rg 0 0 40 20 re f Q";
        let wide = wide::to_pdfium(ap);
        let ok = serial::with_pdfium(|| unsafe {
            ext::FPDFAnnot_SetAppearanceWithBBox(
                annot.handle.as_ptr() as ext::FPDF_ANNOTATION,
                sys::FPDF_ANNOT_APPEARANCEMODE_NORMAL as i32,
                rect.size.width,
                rect.size.height,
                wide.as_ptr() as ext::FPDF_WIDESTRING,
                std::ptr::null(),
            )
        });
        assert_ne!(ok, 0);
        let appearance = annot.render_appearance(&page, None, 2.0).expect("render");
        let raster = appearance.raster;
        let mut min_x = usize::MAX;
        let mut min_y = usize::MAX;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        for y in 0..raster.height {
            for x in 0..raster.width {
                let p = &raster.pixels[(y * raster.width + x) * 4..(y * raster.width + x) * 4 + 4];
                if p[3] > 0 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        // The 1.5pt padding around the local BBox appears on every side at 2x.
        assert!((min_x as i32 - 3).abs() <= 1);
        assert!((min_y as i32 - 3).abs() <= 1);
        assert!((max_x as i32 - 82).abs() <= 1);
        assert!((max_y as i32 - 42).abs() <= 1);
    }

    #[test]
    fn ink_appearance_renders_flattened_crossing_strokes() {
        let runtime = crate::PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let doc = runtime.open_document(&fixture).expect("open fixture");
        let page = doc.page(arc_pdf_model::PageId(0)).expect("page");
        let handle = serial::with_pdfium(|| unsafe {
            sys::FPDFPage_CreateAnnot(page.handle.as_ptr(), sys::FPDF_ANNOT_INK as i32)
        });
        let handle = NonNull::new(handle).expect("create ink annotation");
        let mut annot = Annotation::load(handle);
        assert_eq!(annot.subtype, AnnotationSubtype::Ink);
        let rect = arc_pdf_model::Rect::new(100.0, 500.0, 60.0, 40.0);
        annot.set_rect(rect).expect("set rect");
        // Two crossing strokes in one flattened appearance stream.
        let ap = "q 0.3 0.8 0.3 rg 0.5 g 0 0 m 60 40 l S 0 40 m 60 0 l S Q";
        let wide = wide::to_pdfium(ap);
        let ok = serial::with_pdfium(|| unsafe {
            ext::FPDFAnnot_SetAppearanceWithBBox(
                annot.handle.as_ptr() as ext::FPDF_ANNOTATION,
                sys::FPDF_ANNOT_APPEARANCEMODE_NORMAL as i32,
                rect.size.width,
                rect.size.height,
                wide.as_ptr() as ext::FPDF_WIDESTRING,
                std::ptr::null(),
            )
        });
        assert_ne!(ok, 0);
        let appearance = annot.render_appearance(&page, None, 2.0).expect("render ink AP");
        assert!(appearance
            .raster
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] > 0));
    }

    #[test]
    fn markup_subtypes_have_no_vector_projection() {
        let runtime = crate::PdfiumRuntime::init();
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/smoke.pdf");
        let doc = runtime.open_document(&fixture).expect("open fixture");
        let page = doc.page(arc_pdf_model::PageId(0)).expect("page");
        let handle = serial::with_pdfium(|| unsafe {
            sys::FPDFPage_CreateAnnot(page.handle.as_ptr(), sys::FPDF_ANNOT_HIGHLIGHT as i32)
        });
        let handle = NonNull::new(handle).expect("create highlight annotation");
        let annot = Annotation::load(handle);
        let vector = annot
            .vector_geometry(&page)
            .expect("snapshot vector geometry");
        assert_eq!(vector.subtype, AnnotationSubtype::Highlight);
        assert_eq!(vector.geometry, VectorGeometry::Empty);
    }
}
