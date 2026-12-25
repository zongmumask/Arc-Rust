use arc_pdf_model::{MarkupStyle, MarkupSubtype, PageId, Rect};
use arc_pdf_worker::{ActorError, PdfiumActor};
use egui::{Color32, Context, FontId, Pos2, Rect as EguiRect, TextureHandle, Ui, Vec2 as EguiVec2};
use futures::channel::oneshot;

use crate::pending_edit::{EditRequest, PendingEditQueue};

#[derive(Clone, Debug, PartialEq)]
pub enum OverlayAction {
    Lookup,
    Translate,
    WebSearch,
    Copy,
    FitPage,
    FitWidth,
    Print,
    ShowInFinder,
    Share,
    SinglePage,
    /// Link navigation (macOS `ReadToolController.handleLinkIfNeeded`).
    OpenUri(String),
    GoToDestination { page: usize, y: f32 },
}

const BUTTON_W: f32 = 30.0;
const BUTTON_H: f32 = 40.0;
const HOVER_SIZE: f32 = 30.0;
const ICON_SIZE: f32 = 20.0;
const MARGIN: f32 = 7.0;
const GAP: f32 = 2.0;
const PAD_X: f32 = 8.0;
const DIVIDER_MX: f32 = 8.0;
const PANEL_WIDTH: f32 = 7.0 * BUTTON_W + 6.0 * GAP + 1.0 + 2.0 * DIVIDER_MX + 2.0 * PAD_X;
const MARKUP_ANNOT_PANEL_H: f32 = BUTTON_H + 30.0;
const SWATCH_SIZE: f32 = 24.0;
const NOTE_ANNOT_PANEL_W: f32 = 272.0;
const NOTE_ANNOT_PANEL_H: f32 = 268.0;
const NOTE_SWATCH_SIZE: f32 = 22.0;
const NOTE_INPUT_W: f32 = 240.0;
const NOTE_INPUT_H: f32 = 180.0;
const ANNOT_COLORS: [(f32, f32, f32); 6] = [
    (1.0, 0xD5 as f32 / 255.0, 0x43 as f32 / 255.0),
    (1.0, 0x9A as f32 / 255.0, 0x2E as f32 / 255.0),
    (1.0, 0x60 as f32 / 255.0, 0x60 as f32 / 255.0),
    (0x80 as f32 / 255.0, 0xCD as f32 / 255.0, 0x3B as f32 / 255.0),
    (0xCA as f32 / 255.0, 0xAB as f32 / 255.0, 0xF9 as f32 / 255.0),
    (0x1C as f32 / 255.0, 0xC2 as f32 / 255.0, 1.0),
];

fn markup_panel_rect_with_height(bounds: EguiRect, vp: EguiRect, height: f32) -> EguiRect {
    let center_x = bounds.center().x;
    let left = (center_x - PANEL_WIDTH * 0.5)
        .max(vp.min.x + MARGIN)
        .min(vp.max.x - PANEL_WIDTH - MARGIN);
    let place_above = bounds.max.y + MARGIN + height > vp.max.y - 52.0;
    let top = if place_above {
        bounds.min.y - height - MARGIN
    } else {
        bounds.max.y + MARGIN
    };
    EguiRect::from_min_size(Pos2::new(left, top), EguiVec2::new(PANEL_WIDTH, height))
}

pub(crate) fn markup_panel_rect(bounds: EguiRect, vp: EguiRect) -> EguiRect {
    markup_panel_rect_with_height(bounds, vp, BUTTON_H)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationPanelStyle {
    Markup,
    Note,
    None,
}

fn annotation_panel_rect(
    bounds: EguiRect,
    vp: EguiRect,
    style: AnnotationPanelStyle,
) -> (EguiRect, bool) {
    let (width, height) = match style {
        AnnotationPanelStyle::Markup => (PANEL_WIDTH, MARKUP_ANNOT_PANEL_H),
        AnnotationPanelStyle::Note => (NOTE_ANNOT_PANEL_W, NOTE_ANNOT_PANEL_H),
        AnnotationPanelStyle::None => (0.0, 0.0),
    };
    let gap = if style == AnnotationPanelStyle::Note {
        28.0
    } else {
        MARGIN
    };
    let left = (bounds.center().x - width * 0.5)
        .max(vp.min.x + MARGIN)
        .min((vp.max.x - width - MARGIN).max(vp.min.x + MARGIN));
    let (place_above, top) = if style == AnnotationPanelStyle::Note {
        if bounds.min.y - gap - height >= vp.min.y + MARGIN {
            (true, bounds.min.y - gap - height)
        } else {
            (false, bounds.max.y + gap)
        }
    } else {
        let above = bounds.max.y + gap + height > vp.max.y - 52.0;
        let top = if above {
            bounds.min.y - gap - height
        } else {
            bounds.max.y + gap
        };
        (above, top)
    };
    (
        EguiRect::from_min_size(Pos2::new(left, top), EguiVec2::new(width, height)),
        place_above,
    )
}

fn annot_swatch_centers(panel: EguiRect) -> Vec<Pos2> {
    let row_left = panel.min.x + PAD_X;
    let row_width = PANEL_WIDTH - 2.0 * PAD_X;
    let step = (row_width - SWATCH_SIZE) / (ANNOT_COLORS.len() - 1) as f32;
    let y = panel.min.y + BUTTON_H + 5.0 + SWATCH_SIZE * 0.5;
    (0..ANNOT_COLORS.len())
        .map(|index| Pos2::new(row_left + SWATCH_SIZE * 0.5 + index as f32 * step, y))
        .collect()
}

fn author_name() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        std::process::Command::new("id")
            .arg("-F")
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Admin".to_owned())
    })
    .clone()
}

fn paint_rainbow_circle(painter: &egui::Painter, center: Pos2, radius: f32) {
    let wedges = ANNOT_COLORS.len();
    let step = std::f32::consts::TAU / wedges as f32;
    for (index, (r, g, b)) in ANNOT_COLORS.iter().enumerate() {
        let start = index as f32 * step;
        let end = start + step + 0.04;
        let mut points = vec![center];
        for sample in 0..=4 {
            let angle = start + (end - start) * sample as f32 / 4.0;
            points.push(Pos2::new(
                center.x + angle.cos() * radius,
                center.y + angle.sin() * radius,
            ));
        }
        painter.add(egui::Shape::convex_polygon(
            points,
            Color32::from_rgb(
                (r * 255.0).round() as u8,
                (g * 255.0).round() as u8,
                (b * 255.0).round() as u8,
            ),
            egui::Stroke::NONE,
        ));
    }
}

const MARKUP_HIGHLIGHT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_highlight.svg");
const MARKUP_UNDERLINE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_underline.svg");
const MARKUP_SQUIGGLY_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_squiggly.svg");
const MARKUP_STRIKEOUT_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_strikeout.svg");
const MARKUP_NOTE_SVG: &[u8] = include_bytes!("../../../assets/svg/markup_note.svg");
const LOOKUP_SVG: &[u8] = include_bytes!("../../../assets/svg/lookup.svg");
const TRANSLATE_SVG: &[u8] = include_bytes!("../../../assets/svg/translate.svg");

const ICONS: [&[u8]; 7] = [
    MARKUP_HIGHLIGHT_SVG,
    MARKUP_UNDERLINE_SVG,
    MARKUP_SQUIGGLY_SVG,
    MARKUP_STRIKEOUT_SVG,
    MARKUP_NOTE_SVG,
    LOOKUP_SVG,
    TRANSLATE_SVG,
];

#[derive(Clone)]
struct MarkupPanel {
    bounds: EguiRect,
    page: usize,
    quads: Vec<Rect>,
    text: String,
    color: (f32, f32, f32),
}

#[derive(Clone)]
struct AnnotationPanel {
    page: usize,
    index: usize,
    style: AnnotationPanelStyle,
    contents: String,
    color: Color32,
}

pub struct OverlayState {
    context: Option<(Pos2, String, std::path::PathBuf)>,
    markup: Option<MarkupPanel>,
    panel_rect: Option<EguiRect>,
    icon_textures: Option<Vec<TextureHandle>>,
    icon_dark: Option<bool>,
    markup_created: Option<usize>,
    annotation: Option<AnnotationPanel>,
    annotation_rect: Option<EguiRect>,
    annotation_rx: Option<oneshot::Receiver<Result<Option<arc_pdf_model::AnnotationState>, ActorError>>>,
    annotation_pending_subtype: Option<arc_pdf_model::MarkupSubtype>,
    annotation_updated: Option<usize>,
    annotation_deleted: Option<usize>,
    trash_texture: Option<TextureHandle>,
    status: Option<String>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            context: None,
            markup: None,
            panel_rect: None,
            icon_textures: None,
            icon_dark: None,
            markup_created: None,
            annotation: None,
            annotation_rect: None,
            annotation_rx: None,
            annotation_pending_subtype: None,
            annotation_updated: None,
            annotation_deleted: None,
            trash_texture: None,
            status: None,
        }
    }
}

impl OverlayState {
    pub fn open_context(&mut self, pos: Pos2, text: String, path: std::path::PathBuf) {
        self.context = Some((pos, text, path));
    }

    pub fn open_annotation(
        &mut self,
        page: usize,
        index: usize,
        style: AnnotationPanelStyle,
        contents: String,
        color: Color32,
    ) {
        self.dismiss_markup();
        self.context = None;
        self.annotation = Some(AnnotationPanel {
            page,
            index,
            style,
            contents,
            color,
        });
    }

    pub fn dismiss_annotation(&mut self) {
        self.dismiss_annotation_panel();
        self.annotation_rx = None;
        self.annotation_pending_subtype = None;
    }

    fn dismiss_annotation_panel(&mut self) {
        self.annotation = None;
        self.annotation_rect = None;
    }

    fn trash_icon(&mut self, ctx: &Context) -> Option<TextureHandle> {
        if self.trash_texture.is_none() {
            let bytes = include_bytes!("../../../assets/svg/delete.svg");
            let options = resvg::usvg::Options::default();
            let image = egui_extras::image::load_svg_bytes_with_size(
                bytes,
                egui::SizeHint::Scale(1.0.into()),
                &options,
            )
            .ok()?;
            let [w, h] = image.resolution();
            let pixels = image
                .pixels()
                .iter()
                .map(|p| Color32::from_rgba_premultiplied(255, 255, 255, p.a()))
                .collect();
            let color_image = egui::ColorImage::new([w, h], pixels);
            self.trash_texture = Some(ctx.load_texture(
                "annotation-trash",
                color_image,
                egui::TextureOptions::LINEAR,
            ));
        }
        self.trash_texture.clone()
    }

    fn apply_annotation_edit(
        &mut self,
        actor: &PdfiumActor,
        annot: &AnnotationPanel,
        contents: String,
        color: Color32,
    ) {
        self.annotation_rx =
            Some(actor.annotation_state_at(PageId(annot.page as u32), annot.index));
        self.annotation = Some(AnnotationPanel {
            contents,
            color,
            ..annot.clone()
        });
    }

    fn delete_annotation(&mut self, queue: &mut PendingEditQueue, annot: &AnnotationPanel) {
        queue.enqueue(EditRequest::RemoveAnnotation {
            page: PageId(annot.page as u32),
            index: annot.index,
        });
        self.dismiss_annotation();
        self.annotation_deleted = Some(annot.page);
    }

    pub fn open_markup(
        &mut self,
        bounds: EguiRect,
        page: usize,
        quads: Vec<Rect>,
        text: String,
        color: (f32, f32, f32),
    ) {
        self.dismiss_annotation();
        self.markup = Some(MarkupPanel {
            bounds,
            page,
            quads,
            text,
            color,
        });
    }

    pub fn dismiss_markup(&mut self) {
        self.markup = None;
        self.panel_rect = None;
    }

    pub fn dismiss_transient(&mut self) -> bool {
        let had_context = self.context.take().is_some();
        let had_markup = self.markup.is_some();
        let had_annotation = self.annotation.is_some() || self.annotation_rect.is_some();
        if had_markup {
            self.dismiss_markup();
        }
        if had_annotation {
            self.dismiss_annotation();
        }
        had_context || had_markup || had_annotation
    }

    pub fn markup_bounds(&self) -> Option<(usize, EguiRect)> {
        self.markup
            .as_ref()
            .map(|panel| (panel.page, panel.bounds))
    }

    #[cfg(test)]
    pub fn panel_rect(&self) -> Option<EguiRect> {
        self.panel_rect
    }

    #[cfg(test)]
    pub fn annotation_style(&self) -> Option<AnnotationPanelStyle> {
        self.annotation.as_ref().map(|panel| panel.style)
    }

    #[cfg(test)]
    pub fn annotation_panel_rect(&self) -> Option<EguiRect> {
        self.annotation_rect
    }

    pub fn covers(&self, pos: Pos2) -> bool {
        if let Some((menu_pos, _, _)) = &self.context {
            if EguiRect::from_min_size(*menu_pos, EguiVec2::new(240.0, 300.0)).contains(pos) {
                return true;
            }
        }
        self.panel_rect.is_some_and(|rect| rect.contains(pos))
            || self.annotation_rect.is_some_and(|rect| rect.contains(pos))
    }

    pub fn blocking_rects(&self) -> Vec<EguiRect> {
        let mut rects = Vec::new();
        if let Some((menu_pos, _, _)) = &self.context {
            rects.push(EguiRect::from_min_size(
                *menu_pos,
                EguiVec2::new(240.0, 300.0),
            ));
        }
        if let Some(rect) = self.panel_rect {
            rects.push(rect);
        }
        if let Some(rect) = self.annotation_rect {
            rects.push(rect);
        }
        rects
    }

    /// Currently open annotation editor, used to suppress the hover outline on
    /// the already-selected annotation (macOS `showHoverDashedOutline` guard).
    pub fn selected_annotation(&self) -> Option<(usize, usize)> {
        self.annotation
            .as_ref()
            .map(|panel| (panel.page, panel.index))
    }

    pub fn take_markup_created(&mut self) -> Option<usize> {
        self.markup_created.take()
    }

    pub fn annotation_contents(&self) -> String {
        self.annotation
            .as_ref()
            .map(|panel| panel.contents.clone())
            .unwrap_or_default()
    }

    pub fn take_annotation_updated(&mut self) -> Option<usize> {
        self.annotation_updated.take()
    }

    pub fn take_annotation_deleted(&mut self) -> Option<usize> {
        self.annotation_deleted.take()
    }

    fn icons(&mut self, ctx: &Context, dark: bool, fg: Color32) -> Option<&Vec<TextureHandle>> {
        if self.icon_textures.is_none() || self.icon_dark != Some(dark) {
            let options = resvg::usvg::Options::default();
            let mut textures = Vec::with_capacity(ICONS.len());
            for bytes in ICONS {
                let Ok(image) = egui_extras::image::load_svg_bytes_with_size(
                    bytes,
                    egui::SizeHint::Scale(2.0.into()),
                    &options,
                ) else {
                    return None;
                };
                // The SVG assets are monochrome black/white; GPUI renders them
                // with `text_color(icon_color)`. Tint the rasterised alpha mask.
                let [w, h] = image.resolution();
                let pixels = image
                    .pixels()
                    .iter()
                    .map(|p| Color32::from_rgba_premultiplied(fg.r(), fg.g(), fg.b(), p.a()))
                    .collect();
                let tinted = egui::ColorImage::new([w, h], pixels);
                textures.push(ctx.load_texture("markup-panel-icon", tinted, egui::TextureOptions::LINEAR));
            }
            self.icon_textures = Some(textures);
            self.icon_dark = Some(dark);
        }
        self.icon_textures.as_ref()
    }

    pub fn poll(
        &mut self,
        ctx: &Context,
        actor: &PdfiumActor,
        queue: &mut PendingEditQueue,
    ) {
        let _ = actor;
        if let Some(mut rx) = self.annotation_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(Some(state)))) => {
                    if let Some(panel) = &self.annotation {
                        let mut state = state;
                        state.contents = panel.contents.clone();
                        state.color = (
                            f32::from(panel.color.r()) / 255.0,
                            f32::from(panel.color.g()) / 255.0,
                            f32::from(panel.color.b()) / 255.0,
                        );
                        if let Some(subtype) = self.annotation_pending_subtype.take() {
                            state.subtype_raw = subtype.as_raw();
                        }
                        queue.enqueue(EditRequest::UpdateAnnotation {
                            page: state.page,
                            index: state.index,
                            state,
                        });
                        self.annotation_updated = Some(panel.page);
                    }
                    ctx.request_repaint();
                }
                Ok(Some(Ok(None))) => {}
                Ok(None) => self.annotation_rx = Some(rx),
                Ok(Some(Err(error))) => self.status = Some(error.to_string()),
                Err(_) => {}
            }
        }
        queue.flush(actor);
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        actor: &PdfiumActor,
        queue: &mut PendingEditQueue,
        bounds: Option<EguiRect>,
        annotation_bounds: Option<EguiRect>,
        blur_source: impl Fn(Pos2) -> Option<(egui::TextureId, EguiRect)>,
        target_format: crate::paint::TextureFormat,
    ) -> Option<OverlayAction> {
        let mut action = None;
        let layer_id = egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("selection_overlays"),
        );
        let mut overlay_ui = ui.new_child(
            egui::UiBuilder::new()
                .layer_id(layer_id)
                .max_rect(ui.clip_rect()),
        );
        if let Some((pos, text, path)) = self.context.clone() {
            let menu = EguiRect::from_min_size(
                pos,
                EguiVec2::new(240.0, 300.0),
            );
            overlay_ui.painter().rect_filled(
                menu,
                6.0,
                if overlay_ui.visuals().dark_mode {
                    Color32::from_rgb(44, 44, 46)
                } else {
                    Color32::WHITE
                },
            );
            let mut y = menu.min.y + 6.0;
            let items: Vec<(Option<OverlayAction>, String)> = {
                let mut items = Vec::new();
                if !text.is_empty() {
                    let word: String = text.chars().take(20).collect();
                    items.push((Some(OverlayAction::Lookup), format!("Look Up “{word}”")));
                    items.push((Some(OverlayAction::Translate), format!("Translate “{word}”")));
                    items.push((Some(OverlayAction::WebSearch), "Search with Google".to_owned()));
                    items.push((Some(OverlayAction::Copy), "Copy".to_owned()));
                }
                items.push((Some(OverlayAction::SinglePage), "Single Page Continuous".to_owned()));
                items.push((Some(OverlayAction::FitPage), "Fit Page".to_owned()));
                items.push((Some(OverlayAction::FitWidth), "Fit Width".to_owned()));
                items.push((Some(OverlayAction::Print), "Print".to_owned()));
                items.push((Some(OverlayAction::ShowInFinder), "Show in Finder".to_owned()));
                items.push((Some(OverlayAction::Share), "Share".to_owned()));
                items
            };
            for (item, label) in items {
                let row = EguiRect::from_min_size(
                    Pos2::new(menu.min.x + 4.0, y),
                    EguiVec2::new(menu.width() - 8.0, 24.0),
                );
                let response = overlay_ui.interact(
                    row,
                    egui::Id::unique(("context-menu", label.clone())),
                    egui::Sense::click(),
                );
                if response.hovered() {
                    overlay_ui
                        .painter()
                        .rect_filled(row, 4.0, egui::Color32::from_black_alpha(20));
                }
                overlay_ui.painter().text(
                    Pos2::new(row.min.x + 8.0, row.center().y),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.0),
                    overlay_ui.visuals().text_color(),
                );
                if response.clicked() {
                    action = item;
                    self.context = None;
                }
                y += 24.0;
            }
            let _ = path;
        }

        if self.markup.is_some() && bounds.is_none() {
            self.dismiss_markup();
        }
        if let (Some(panel_state), Some(bounds)) = (self.markup.clone(), bounds) {
            let dark = overlay_ui.visuals().dark_mode;
            let bg = if dark {
                Color32::from_rgba_unmultiplied(58, 58, 60, 194)
            } else {
                Color32::from_rgba_unmultiplied(250, 250, 250, 184)
            };
            let fg = if dark {
                Color32::from_rgb(0xE7, 0xE7, 0xE7)
            } else {
                Color32::from_rgb(0x1D, 0x1D, 0x1F)
            };
            let border = if dark {
                Color32::from_rgba_unmultiplied(255, 255, 255, 36)
            } else {
                Color32::from_rgba_unmultiplied(0, 0, 0, 31)
            };
            let hover = Color32::from_rgba_unmultiplied(46, 166, 245, 46);
            let vp = overlay_ui
                .input(|i| i.raw.screen_rect)
                .unwrap_or_else(|| EguiRect::from_min_size(Pos2::ZERO, overlay_ui.clip_rect().size()));

            let panel = markup_panel_rect(bounds, vp);
            self.panel_rect = Some(panel);

            if let Some((texture_id, source_rect)) = blur_source(panel.center()) {
                crate::paint::cache_blur_source(texture_id);
                crate::paint::paint_backdrop_blur(
                    &mut overlay_ui,
                    panel,
                    source_rect,
                    8.0,
                    bg,
                    1.0,
                    target_format,
                    0.0,
                );
            } else {
                overlay_ui.painter().rect_filled(panel, 8.0, bg);
            }
            let painter = overlay_ui.painter();

            let icons = self.icons(overlay_ui.ctx(), dark, fg).cloned();
            let mut x = panel.min.x + PAD_X;
            for index in 0..ICONS.len() {
                if index == 5 {
                    // Divider between markup tools and lookup/translate.
                    x += DIVIDER_MX;
                    let divider = EguiRect::from_min_size(
                        Pos2::new(x, panel.center().y - 6.0),
                        EguiVec2::new(1.0, 12.0),
                    );
                    painter.rect_filled(divider, 0.0, border);
                    x += 1.0 + DIVIDER_MX;
                }
                let button = EguiRect::from_min_size(
                    Pos2::new(x, panel.min.y),
                    EguiVec2::new(BUTTON_W, BUTTON_H),
                );
                let response = overlay_ui.interact(
                    button,
                    egui::Id::unique(("markup-panel-icon", index)),
                    egui::Sense::click(),
                );
                if response.hovered() {
                    let hover_rect = EguiRect::from_min_size(
                        Pos2::new(button.min.x, button.min.y + (BUTTON_H - HOVER_SIZE) * 0.5),
                        EguiVec2::new(HOVER_SIZE, HOVER_SIZE),
                    );
                    painter.rect_filled(hover_rect, 6.0, hover);
                }
                if let Some(textures) = icons.as_ref() {
                    let icon = EguiRect::from_center_size(
                        button.center(),
                        EguiVec2::splat(ICON_SIZE),
                    );
                    painter.image(
                        textures[index].id(),
                        icon,
                        EguiRect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                if response.clicked() {
                    match index {
                        0..=3 => {
                            let subtype = match index {
                                0 => MarkupSubtype::Highlight,
                                1 => MarkupSubtype::Underline,
                                2 => MarkupSubtype::Squiggly,
                                3 => MarkupSubtype::Strikeout,
                                _ => unreachable!(),
                            };
                            let edit = arc_pdf_worker::MarkupEdit {
                                page: PageId(panel_state.page as u32),
                                style: MarkupStyle {
                                    subtype,
                                    color: panel_state.color,
                                },
                                quads: panel_state.quads.clone(),
                            };
                            queue.enqueue(EditRequest::Markup(edit));
                            self.dismiss_markup();
                            self.markup_created = Some(panel_state.page);
                        }
                        4 => {
                            if let Some(quad) = panel_state.quads.first() {
                                let edit = arc_pdf_model::AnnotationEdit {
                                    page: PageId(panel_state.page as u32),
                                    kind: arc_pdf_model::AnnotationKind::TextNote,
                                    rect: Rect::new(
                                        quad.origin.x + quad.size.width,
                                        quad.origin.y,
                                        20.0,
                                        20.0,
                                    ),
                                    points: Vec::new(),
                                    color: (1.0, 0.84, 0.0),
                                    opacity: 1.0,
                                    line_width: 1.0,
                                    contents: panel_state.text.clone(),
                                };
                                queue.enqueue(EditRequest::Annotation(edit));
                                self.dismiss_markup();
                                self.markup_created = Some(panel_state.page);
                            }
                        }
                        5 => {
                            self.dismiss_markup();
                            action = Some(OverlayAction::Lookup);
                        }
                        6 => {
                            self.dismiss_markup();
                            action = Some(OverlayAction::Translate);
                        }
                        _ => {}
                    }
                }
                x += BUTTON_W + GAP;
            }
            let _ = panel_state.text;
        }

        if self.annotation.is_some() && annotation_bounds.is_none() {
            self.dismiss_annotation();
        }
        if let (Some(annot), Some(annot_bounds)) = (self.annotation.clone(), annotation_bounds) {
            let dark = overlay_ui.visuals().dark_mode;
            let vp = overlay_ui.input(|i| i.raw.screen_rect).unwrap_or_else(|| {
                EguiRect::from_min_size(Pos2::ZERO, overlay_ui.clip_rect().size())
            });
            let (panel, _) = annotation_panel_rect(annot_bounds, vp, annot.style);
            self.annotation_rect = (annot.style != AnnotationPanelStyle::None).then_some(panel);

            let pointer = overlay_ui.input(|i| i.pointer.latest_pos());
            let outside = overlay_ui.input(|i| i.pointer.primary_pressed())
                && pointer.is_some_and(|pos| !panel.contains(pos) && !annot_bounds.contains(pos));
            let dismiss = overlay_ui.input(|i| i.key_pressed(egui::Key::Escape)) || outside;
            if dismiss && annot.style != AnnotationPanelStyle::Note {
                self.dismiss_annotation();
            } else if annot.style != AnnotationPanelStyle::None {
                let mut contents = annot.contents.clone();
                let mut color = annot.color;
                match annot.style {
                    AnnotationPanelStyle::Markup => {
                        let bg = if dark {
                            Color32::from_rgba_unmultiplied(58, 58, 60, 194)
                        } else {
                            Color32::from_rgba_unmultiplied(250, 250, 250, 184)
                        };
                        if let Some((texture_id, source_rect)) = blur_source(panel.center()) {
                            crate::paint::cache_blur_source(texture_id);
                            crate::paint::paint_backdrop_blur(
                                &mut overlay_ui,
                                panel,
                                source_rect,
                                12.0,
                                bg,
                                1.0,
                                target_format,
                                0.24,
                            );
                        } else {
                            overlay_ui.painter().rect_filled(panel, 12.0, bg);
                        }
                        let fg = if dark {
                            Color32::from_rgb(0xE7, 0xE7, 0xE7)
                        } else {
                            Color32::from_rgb(0x1D, 0x1D, 0x1F)
                        };
                        let border = if dark {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 36)
                        } else {
                            Color32::from_rgba_unmultiplied(0, 0, 0, 31)
                        };
                        let hover = Color32::from_rgba_unmultiplied(46, 166, 245, 46);
                        let icons = self.icons(overlay_ui.ctx(), dark, fg).cloned();
                        let painter = overlay_ui.painter();
                        let mut x = panel.min.x + PAD_X;
                        for index in 0..ICONS.len() {
                            if index == 5 {
                                x += DIVIDER_MX;
                                let divider = EguiRect::from_min_size(
                                    Pos2::new(x, panel.min.y + 10.0),
                                    EguiVec2::new(1.0, BUTTON_H - 20.0),
                                );
                                painter.rect_filled(divider, 0.0, border);
                                x += 1.0 + DIVIDER_MX;
                            }
                            let button = EguiRect::from_min_size(
                                Pos2::new(x, panel.min.y),
                                EguiVec2::new(BUTTON_W, BUTTON_H),
                            );
                            let response = overlay_ui.interact(
                                button,
                                egui::Id::unique(("annotation-markup-icon", index)),
                                egui::Sense::click(),
                            );
                            if response.hovered() {
                                let hover_rect = EguiRect::from_min_size(
                                    Pos2::new(
                                        button.min.x,
                                        button.min.y + (BUTTON_H - HOVER_SIZE) * 0.5,
                                    ),
                                    EguiVec2::new(HOVER_SIZE, HOVER_SIZE),
                                );
                                painter.rect_filled(hover_rect, 6.0, hover);
                            }
                            if let Some(textures) = icons.as_ref() {
                                let icon = EguiRect::from_center_size(
                                    button.center(),
                                    EguiVec2::splat(ICON_SIZE),
                                );
                                painter.image(
                                    textures[index].id(),
                                    icon,
                                    EguiRect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            }
                            if response.clicked() {
                                match index {
                                    0..=3 => {
                                        let subtype = match index {
                                            0 => MarkupSubtype::Highlight,
                                            1 => MarkupSubtype::Underline,
                                            2 => MarkupSubtype::Squiggly,
                                            3 => MarkupSubtype::Strikeout,
                                            _ => unreachable!(),
                                        };
                                        self.annotation_pending_subtype = Some(subtype);
                                        self.apply_annotation_edit(
                                            actor,
                                            &annot,
                                            contents.clone(),
                                            color,
                                        );
                                    }
                                    4 => {
                                        self.annotation =
                                            Some(AnnotationPanel { style: AnnotationPanelStyle::Note, ..annot.clone() });
                                    }
                                    5 => action = Some(OverlayAction::Lookup),
                                    6 => action = Some(OverlayAction::Translate),
                                    _ => {}
                                }
                            }
                            x += BUTTON_W + GAP;
                        }

                        for (index, ((r, g, b), center)) in ANNOT_COLORS
                            .iter()
                            .zip(annot_swatch_centers(panel))
                            .enumerate()
                        {
                            let swatch = EguiRect::from_center_size(
                                center,
                                EguiVec2::splat(SWATCH_SIZE),
                            );
                            let swatch_color = Color32::from_rgb(
                                (r * 255.0).round() as u8,
                                (g * 255.0).round() as u8,
                                (b * 255.0).round() as u8,
                            );
                            let response = overlay_ui.interact(
                                swatch,
                                egui::Id::unique(("annotation-markup-swatch", index)),
                                egui::Sense::click(),
                            );
                            painter.circle_filled(center, SWATCH_SIZE * 0.5, swatch_color);
                            if response.clicked() {
                                self.apply_annotation_edit(
                                    actor,
                                    &annot,
                                    contents.clone(),
                                    swatch_color,
                                );
                            }
                        }
                    }
                    AnnotationPanelStyle::Note => {
                        let card = color;
                        for (expand, alpha) in [(7.0, 10u8), (4.0, 16u8), (1.0, 20u8)] {
                            overlay_ui.painter().rect_filled(
                                panel
                                    .expand(expand)
                                    .translate(EguiVec2::new(0.0, 2.0)),
                                10.0,
                                Color32::from_black_alpha(alpha),
                            );
                        }
                        overlay_ui.painter().rect_filled(panel, 10.0, card);

                        let row_y = panel.min.y + 6.0 + NOTE_SWATCH_SIZE * 0.5;
                        let row_left = panel.min.x + 12.0;
                        let row_width = NOTE_ANNOT_PANEL_W - 24.0;
                        let step = (row_width - NOTE_SWATCH_SIZE) / ANNOT_COLORS.len() as f32;
                        let mut custom_color = false;
                        for (index, (r, g, b)) in ANNOT_COLORS.iter().enumerate() {
                            let center = Pos2::new(
                                row_left + NOTE_SWATCH_SIZE * 0.5 + index as f32 * step,
                                row_y,
                            );
                            let swatch_color = Color32::from_rgb(
                                (r * 255.0).round() as u8,
                                (g * 255.0).round() as u8,
                                (b * 255.0).round() as u8,
                            );
                            if swatch_color == color {
                                overlay_ui.painter().circle_stroke(
                                    center,
                                    NOTE_SWATCH_SIZE * 0.5 + 2.0,
                                    egui::Stroke::new(2.0, Color32::WHITE),
                                );
                            }
                            overlay_ui
                                .painter()
                                .circle_filled(center, NOTE_SWATCH_SIZE * 0.5, swatch_color);
                            let hit = EguiRect::from_center_size(
                                center,
                                EguiVec2::splat(NOTE_SWATCH_SIZE + 4.0),
                            );
                            if overlay_ui
                                .interact(
                                    hit,
                                    egui::Id::unique(("note-color", index)),
                                    egui::Sense::click(),
                                )
                                .clicked()
                            {
                                color = swatch_color;
                                self.apply_annotation_edit(
                                    actor,
                                    &annot,
                                    contents.clone(),
                                    swatch_color,
                                );
                            }
                        }
                        let custom_center = Pos2::new(
                            row_left + NOTE_SWATCH_SIZE * 0.5 + ANNOT_COLORS.len() as f32 * step,
                            row_y,
                        );
                        paint_rainbow_circle(
                            overlay_ui.painter(),
                            custom_center,
                            NOTE_SWATCH_SIZE * 0.5,
                        );
                        let custom_hit = EguiRect::from_center_size(
                            custom_center,
                            EguiVec2::splat(NOTE_SWATCH_SIZE + 4.0),
                        );
                        if overlay_ui
                            .interact(
                                custom_hit,
                                egui::Id::unique("note-custom-color"),
                                egui::Sense::click(),
                            )
                            .clicked()
                        {
                            custom_color = true;
                        }
                        if custom_color {
                            let mut picker_color = color;
                            overlay_ui.scope_builder(
                                egui::UiBuilder::new().max_rect(EguiRect::from_min_size(
                                    Pos2::new(panel.min.x + 12.0, panel.min.y + 36.0),
                                    EguiVec2::new(60.0, 26.0),
                                )),
                                |ui| {
                                    if ui.color_edit_button_srgba(&mut picker_color).changed() {
                                        color = picker_color;
                                    }
                                },
                            );
                        }

                        let input = EguiRect::from_min_size(
                            Pos2::new(panel.min.x + 16.0, panel.min.y + 52.0),
                            EguiVec2::new(NOTE_INPUT_W, NOTE_INPUT_H),
                        );
                        overlay_ui.painter().rect_filled(input, 6.0, Color32::WHITE);
                        overlay_ui.painter().text(
                            Pos2::new(input.min.x + 10.0, input.min.y + 20.0),
                            egui::Align2::LEFT_CENTER,
                            author_name(),
                            FontId::proportional(13.0),
                            Color32::from_rgb(0x1E, 0x1E, 0x1E),
                        );
                        overlay_ui.painter().line_segment(
                            [
                                Pos2::new(input.min.x + 10.0, input.min.y + 33.0),
                                Pos2::new(input.max.x - 10.0, input.min.y + 33.0),
                            ],
                            egui::Stroke::new(0.5, Color32::from_rgb(0xD0, 0xD0, 0xD0)),
                        );
                        overlay_ui.scope_builder(
                            egui::UiBuilder::new().max_rect(EguiRect::from_min_max(
                                Pos2::new(input.min.x + 10.0, input.min.y + 42.0),
                                Pos2::new(input.max.x - 10.0, input.max.y - 10.0),
                            )),
                            |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut contents)
                                        .frame(egui::Frame::NONE)
                                        .text_color(Color32::from_rgb(0x1E, 0x1E, 0x1E))
                                        .font(FontId::proportional(13.0))
                                        .desired_width(f32::INFINITY)
                                        .desired_rows(8),
                                );
                            },
                        );
                        let trash = EguiRect::from_min_size(
                            Pos2::new(input.max.x - 18.0, input.max.y + 10.0),
                            EguiVec2::splat(18.0),
                        );
                        if let Some(texture) = self.trash_icon(overlay_ui.ctx()) {
                            overlay_ui.painter().image(
                                texture.id(),
                                trash,
                                EguiRect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }
                        if overlay_ui
                            .interact(
                                trash,
                                egui::Id::unique("note-trash"),
                                egui::Sense::click(),
                            )
                            .clicked()
                        {
                            self.delete_annotation(queue, &annot);
                        }
                        if dismiss {
                            if contents != annot.contents && !contents.is_empty() {
                                self.apply_annotation_edit(actor, &annot, contents, color);
                            }
                            self.dismiss_annotation_panel();
                        }
                    }
                    AnnotationPanelStyle::None => {}
                }
            }
        }
        queue.flush(actor);
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_panel_centres_below_selection_and_flips_near_bottom() {
        let vp = EguiRect::from_min_size(Pos2::ZERO, EguiVec2::new(1440.0, 780.0));
        let bounds = EguiRect::from_min_size(Pos2::new(400.0, 200.0), EguiVec2::new(200.0, 20.0));
        let panel = markup_panel_rect(bounds, vp);
        assert!((panel.width() - PANEL_WIDTH).abs() < 1e-3);
        assert!((panel.height() - BUTTON_H).abs() < 1e-3);
        assert!((panel.min.x - (500.0 - PANEL_WIDTH * 0.5)).abs() < 1e-3);
        assert!((panel.min.y - (bounds.max.y + MARGIN)).abs() < 1e-3);

        let low = EguiRect::from_min_size(Pos2::new(400.0, 700.0), EguiVec2::new(200.0, 20.0));
        let flipped = markup_panel_rect(low, vp);
        assert!((flipped.max.y - (low.min.y - MARGIN)).abs() < 1e-3);

        let near_left = EguiRect::from_min_size(Pos2::new(10.0, 200.0), EguiVec2::new(20.0, 20.0));
        assert!((markup_panel_rect(near_left, vp).min.x - MARGIN).abs() < 1e-3);
        let near_right = EguiRect::from_min_size(Pos2::new(1400.0, 200.0), EguiVec2::new(20.0, 20.0));
        assert!((markup_panel_rect(near_right, vp).max.x - (vp.max.x - MARGIN)).abs() < 1e-3);
    }

    #[test]
    fn note_panel_matches_macos_layout() {
        let bounds = EguiRect::from_min_size(Pos2::new(400.0, 600.0), EguiVec2::new(20.0, 20.0));
        let vp = EguiRect::from_min_size(Pos2::ZERO, EguiVec2::new(1000.0, 800.0));
        let (panel, above) = annotation_panel_rect(bounds, vp, AnnotationPanelStyle::Note);
        assert!(above);
        assert!((panel.width() - 272.0).abs() < 1e-3);
        assert!((panel.height() - 268.0).abs() < 1e-3);
        assert!((panel.max.y + 28.0 - bounds.min.y).abs() < 1e-3);
        assert_eq!(ANNOT_COLORS.len(), 6);
        assert!((ANNOT_COLORS[0].0 - 1.0).abs() < 1e-3);
        assert!((ANNOT_COLORS[0].1 - 0xD5 as f32 / 255.0).abs() < 1e-3);
        assert!((ANNOT_COLORS[5].2 - 1.0).abs() < 1e-3);
    }

    #[test]
    fn annotation_color_row_aligns_with_toolbar_row() {
        let bounds = EguiRect::from_min_size(Pos2::new(300.0, 300.0), EguiVec2::new(100.0, 20.0));
        let vp = EguiRect::from_min_size(Pos2::ZERO, EguiVec2::new(1000.0, 800.0));
        let (panel, _) = annotation_panel_rect(bounds, vp, AnnotationPanelStyle::Markup);
        let centers = annot_swatch_centers(panel);
        assert_eq!(centers.len(), 6);
        assert!((centers[0].x - SWATCH_SIZE * 0.5 - (panel.min.x + PAD_X)).abs() < 1e-3);
        assert!((centers[5].x + SWATCH_SIZE * 0.5 - (panel.max.x - PAD_X)).abs() < 1e-3);
        let step = centers[1].x - centers[0].x;
        for pair in centers.windows(2) {
            assert!((pair[1].x - pair[0].x - step).abs() < 1e-3);
        }
    }

    #[test]
    fn markup_panel_click_creates_highlight() {
        use egui::{Event, PointerButton, RawInput};

        let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/smoke.pdf");
        let actor = arc_pdf_worker::PdfiumActor::spawn_thread();
        let info = futures::executor::block_on(actor.open(&fixture))
            .expect("actor open")
            .expect("document info");
        let mut overlays = OverlayState::default();
        let bounds = EguiRect::from_min_size(Pos2::new(300.0, 200.0), EguiVec2::new(100.0, 20.0));
        let color = (0.2, 0.4, 0.8);
        overlays.open_markup(
            bounds,
            0,
            vec![arc_pdf_model::Rect::new(10.0, 10.0, 100.0, 20.0)],
            "hello".into(),
            color,
        );
        let ctx = Context::default();
        let screen = EguiRect::from_min_size(Pos2::ZERO, EguiVec2::new(900.0, 900.0));
        let panel = markup_panel_rect(bounds, screen);
        let center = Pos2::new(panel.min.x + PAD_X + BUTTON_W * 0.5, panel.center().y);
        let _ = info;

        let mut input = RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        input.events = vec![Event::PointerMoved(center)];
        let mut output = ctx.run_ui(input, |ui| {
            overlays.ui(ui, &actor, &mut PendingEditQueue::new(), Some(bounds), None, |_| None, crate::paint::TextureFormat::Rgba8Unorm);
        });
        output.textures_delta.clear();

        let mut input = RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        input.events = vec![Event::PointerButton {
            pos: center,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        }];
        let mut output = ctx.run_ui(input, |ui| {
            overlays.ui(ui, &actor, &mut PendingEditQueue::new(), Some(bounds), None, |_| None, crate::paint::TextureFormat::Rgba8Unorm);
        });
        output.textures_delta.clear();

        let mut input = RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        input.events = vec![Event::PointerButton {
            pos: center,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }];
        let mut output = ctx.run_ui(input, |ui| {
            overlays.ui(ui, &actor, &mut PendingEditQueue::new(), Some(bounds), None, |_| None, crate::paint::TextureFormat::Rgba8Unorm);
        });
        output.textures_delta.clear();

        assert!(
            overlays.take_markup_created().is_some(),
            "highlight click should dismiss the panel"
        );
        let annotations = futures::executor::block_on(actor.annotations())
            .expect("annotations")
            .expect("ok");
        let highlight = annotations
            .iter()
            .find(|annot| annot.subtype == arc_pdfium::AnnotationSubtype::Highlight)
            .expect("highlight created");
        let actual = [highlight.color.0, highlight.color.1, highlight.color.2];
        let expected = [color.0, color.1, color.2];
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!(
                (actual - expected).abs() < 1.0 / 255.0 + 1e-3,
                "created highlight must use the toolbar color: {:?} != {:?}",
                highlight.color,
                color
            );
        }
    }

    #[test]
    fn dismiss_transient_clears_context_markup_and_annotation() {
        let mut overlays = OverlayState::default();
        assert!(!overlays.dismiss_transient());
        overlays.open_context(
            Pos2::new(10.0, 10.0),
            "text".into(),
            std::path::PathBuf::from("sample.pdf"),
        );
        assert!(overlays.covers(Pos2::new(20.0, 20.0)));
        assert!(overlays.dismiss_transient());
        assert!(!overlays.covers(Pos2::new(20.0, 20.0)));
        assert!(!overlays.dismiss_transient());

        let bounds = EguiRect::from_min_size(Pos2::new(300.0, 200.0), EguiVec2::new(100.0, 20.0));
        overlays.open_markup(
            bounds,
            0,
            vec![arc_pdf_model::Rect::new(10.0, 10.0, 100.0, 20.0)],
            "hello".into(),
            crate::workmode_toolbar::DEFAULT_MARKUP_COLOR,
        );
        assert!(overlays.markup_bounds().is_some());
        assert!(overlays.dismiss_transient());
        assert!(overlays.markup_bounds().is_none());

        overlays.open_annotation(
            0,
            0,
            AnnotationPanelStyle::Markup,
            String::new(),
            Color32::WHITE,
        );
        assert!(overlays.selected_annotation().is_some());
        assert!(overlays.dismiss_transient());
        assert!(overlays.selected_annotation().is_none());
        assert!(!overlays.dismiss_transient());
    }
}
