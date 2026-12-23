//! egui migration of the old floating overlays: right-click context menu,
//! anchored text-markup panel and annotation edit panel.

use arc_pdf_model::{MarkupStyle, MarkupSubtype, PageId, Rect};
use arc_pdf_worker::{ActorError, PdfiumActor};
use egui::{Color32, Context, FontId, Pos2, Rect as EguiRect, TextureHandle, Ui, Vec2 as EguiVec2};
use futures::channel::oneshot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
}

/// GPUI `TextMarkupPanel` metrics (mirroring Arc-macOS `TextMarkupToolbarView`).
const BUTTON_W: f32 = 30.0;
const BUTTON_H: f32 = 40.0;
const HOVER_SIZE: f32 = 30.0;
const ICON_SIZE: f32 = 20.0;
const MARGIN: f32 = 7.0;
const GAP: f32 = 2.0;
const PAD_X: f32 = 8.0;
const DIVIDER_MX: f32 = 8.0;
/// 7 buttons (30) + 6 gaps (2) + divider (1 + 2*8) + 2 edge insets (8).
const PANEL_WIDTH: f32 = 7.0 * BUTTON_W + 6.0 * GAP + 1.0 + 2.0 * DIVIDER_MX + 2.0 * PAD_X;

/// GPUI `TextMarkupPanel::render` placement: centred on the selection bounds,
/// clamped inside the window, below the selection unless there is no room.
fn markup_panel_rect(bounds: EguiRect, vp: EguiRect) -> EguiRect {
    let center_x = bounds.center().x;
    let left = (center_x - PANEL_WIDTH * 0.5)
        .max(vp.min.x + MARGIN)
        .min(vp.max.x - PANEL_WIDTH - MARGIN);
    let place_above = bounds.max.y + MARGIN + BUTTON_H > vp.max.y - 52.0;
    let top = if place_above {
        bounds.min.y - BUTTON_H - MARGIN
    } else {
        bounds.max.y + MARGIN
    };
    EguiRect::from_min_size(Pos2::new(left, top), EguiVec2::new(PANEL_WIDTH, BUTTON_H))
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
    /// Screen-space bounding box of the selection (from `TextSelection::bounds()`).
    bounds: EguiRect,
    page: usize,
    /// All visual line boxes of the selection, in top-left page points.
    quads: Vec<Rect>,
    text: String,
}

pub struct OverlayState {
    context: Option<(Pos2, String, std::path::PathBuf)>,
    markup: Option<MarkupPanel>,
    icon_textures: Option<Vec<TextureHandle>>,
    icon_dark: Option<bool>,
    markup_created: bool,
    annotation: Option<(Pos2, usize, usize, String, Color32)>,
    annotation_rx: Option<oneshot::Receiver<Result<Option<arc_pdf_model::AnnotationState>, ActorError>>>,
    status: Option<String>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            context: None,
            markup: None,
            icon_textures: None,
            icon_dark: None,
            markup_created: false,
            annotation: None,
            annotation_rx: None,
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
        pos: Pos2,
        page: usize,
        index: usize,
        contents: String,
        color: Color32,
    ) {
        self.annotation = Some((pos, page, index, contents, color));
    }

    pub fn open_markup(&mut self, bounds: EguiRect, page: usize, quads: Vec<Rect>, text: String) {
        self.markup = Some(MarkupPanel {
            bounds,
            page,
            quads,
            text,
        });
    }

    pub fn dismiss_markup(&mut self) {
        self.markup = None;
    }

    pub fn take_markup_created(&mut self) -> bool {
        std::mem::take(&mut self.markup_created)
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

    pub fn poll(&mut self, ctx: &Context, actor: &PdfiumActor) {
        if let Some(mut rx) = self.annotation_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(Some(state)))) => {
                    if let Some((_, _, _, contents, color)) = &self.annotation {
                        let mut state = state;
                        state.contents = contents.clone();
                        state.color = (
                            f32::from(color.r()) / 255.0,
                            f32::from(color.g()) / 255.0,
                            f32::from(color.b()) / 255.0,
                        );
                        let _ = actor.update_annotation(state.page, state.index, state);
                    }
                    ctx.request_repaint();
                }
                Ok(Some(Ok(None))) => {}
                Ok(None) => self.annotation_rx = Some(rx),
                Ok(Some(Err(error))) => self.status = Some(error.to_string()),
                Err(_) => {}
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, actor: &PdfiumActor) -> Option<OverlayAction> {
        let mut action = None;
        if let Some((pos, text, path)) = self.context.clone() {
            let menu = EguiRect::from_min_size(
                pos,
                EguiVec2::new(240.0, 300.0),
            );
            ui.painter().rect_filled(
                menu,
                6.0,
                if ui.visuals().dark_mode {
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
                let response = ui.interact(
                    row,
                    ui.make_persistent_id(("context-menu", label.clone())),
                    egui::Sense::click(),
                );
                if response.hovered() {
                    ui.painter().rect_filled(row, 4.0, egui::Color32::from_black_alpha(20));
                }
                ui.painter().text(
                    Pos2::new(row.min.x + 8.0, row.center().y),
                    egui::Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.0),
                    ui.visuals().text_color(),
                );
                if response.clicked() {
                    action = item;
                    self.context = None;
                }
                y += 24.0;
            }
            let _ = path;
        }

        if let Some(panel_state) = self.markup.clone() {
            let dark = ui.visuals().dark_mode;
            let bg = if dark {
                Color32::from_rgba_premultiplied(36, 36, 36, 250)
            } else {
                Color32::from_rgba_premultiplied(255, 255, 255, 250)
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
            let vp = ui
                .input(|i| i.raw.screen_rect)
                .unwrap_or_else(|| EguiRect::from_min_size(Pos2::ZERO, ui.clip_rect().size()));
            let bounds = panel_state.bounds;

            let panel = markup_panel_rect(bounds, vp);

            let painter = ui.painter();
            painter.rect_filled(
                panel.translate(EguiVec2::new(0.0, 2.0)).expand(1.0),
                9.0,
                Color32::from_black_alpha(25),
            );
            painter.rect(
                panel,
                8.0,
                bg,
                egui::Stroke::new(1.0, border),
                egui::StrokeKind::Inside,
            );

            let icons = self.icons(ui.ctx(), dark, fg).cloned();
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
                let response = ui.interact(
                    button,
                    ui.make_persistent_id(("markup-panel-icon", index)),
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
                                    color: (0.98, 0.82, 0.25),
                                },
                                quads: panel_state.quads.clone(),
                            };
                            let _ = actor.create_markup(edit);
                            self.markup = None;
                            self.markup_created = true;
                        }
                        4 => {}
                        5 => action = Some(OverlayAction::Lookup),
                        6 => action = Some(OverlayAction::Translate),
                        _ => {}
                    }
                }
                x += BUTTON_W + GAP;
            }
            let _ = panel_state.text;
        }

        if let Some((pos, page, index, mut contents, mut color)) = self.annotation.clone() {
            let panel = EguiRect::from_min_size(
                pos,
                EguiVec2::new(240.0, 120.0),
            );
            egui::Window::new("Annotation")
                .current_pos(panel.min)
                .resizable(false)
                .collapsible(false)
                .show(ui.ctx(), |ui| {
                    ui.color_edit_button_srgba(&mut color);
                    ui.text_edit_multiline(&mut contents);
                    if ui.button("Apply").clicked() {
                        self.annotation_rx = Some(actor.annotation_state_at(PageId(page as u32), index));
                        self.annotation = Some((pos, page, index, contents, color));
                    }
                    if ui.button("Close").clicked() {
                        self.annotation = None;
                    }
                });
        }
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
}
