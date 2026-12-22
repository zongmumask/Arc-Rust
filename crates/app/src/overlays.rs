//! egui migration of the old floating overlays: right-click context menu,
//! anchored text-markup panel and annotation edit panel.

use arc_pdf_model::{MarkupStyle, MarkupSubtype, PageId, Rect};
use arc_pdf_worker::{ActorError, PdfiumActor};
use egui::{Color32, Context, FontId, Pos2, Rect as EguiRect, Ui, Vec2 as EguiVec2};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarkupTool {
    Highlight,
    Underline,
    Strikeout,
    Squiggly,
}

pub struct OverlayState {
    context: Option<(Pos2, String, std::path::PathBuf)>,
    markup: Option<(Pos2, usize, Rect, String)>,
    annotation: Option<(Pos2, usize, usize, String, Color32)>,
    annotation_rx: Option<oneshot::Receiver<Result<Option<arc_pdf_model::AnnotationState>, ActorError>>>,
    status: Option<String>,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            context: None,
            markup: None,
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

    pub fn open_markup(&mut self, pos: Pos2, page: usize, rect: Rect, text: String) {
        self.markup = Some((pos, page, rect, text));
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

        if let Some((pos, page, rect, text)) = self.markup.clone() {
            let panel = EguiRect::from_min_size(
                Pos2::new(pos.x - 80.0, pos.y - 40.0),
                EguiVec2::new(160.0, 32.0),
            );
            ui.painter().rect_filled(
                panel,
                8.0,
                if ui.visuals().dark_mode {
                    Color32::from_rgb(44, 44, 46)
                } else {
                    Color32::WHITE
                },
            );
            let tools = [
                (MarkupTool::Highlight, "H"),
                (MarkupTool::Underline, "U"),
                (MarkupTool::Strikeout, "S"),
                (MarkupTool::Squiggly, "W"),
            ];
            for (index, (tool, label)) in tools.iter().enumerate() {
                let button = EguiRect::from_min_size(
                    Pos2::new(panel.min.x + 4.0 + index as f32 * 38.0, panel.min.y + 4.0),
                    EguiVec2::splat(24.0),
                );
                let response = ui.interact(
                    button,
                    ui.make_persistent_id(("markup-panel", index)),
                    egui::Sense::click(),
                );
                ui.painter().rect_filled(
                    button,
                    5.0,
                    if response.hovered() {
                        Color32::from_black_alpha(30)
                    } else {
                        Color32::TRANSPARENT
                    },
                );
                ui.painter().text(
                    button.center(),
                    egui::Align2::CENTER_CENTER,
                    *label,
                    FontId::proportional(12.0),
                    ui.visuals().text_color(),
                );
                if response.clicked() {
                    let subtype = match tool {
                        MarkupTool::Highlight => MarkupSubtype::Highlight,
                        MarkupTool::Underline => MarkupSubtype::Underline,
                        MarkupTool::Strikeout => MarkupSubtype::Strikeout,
                        MarkupTool::Squiggly => MarkupSubtype::Squiggly,
                    };
                    let edit = arc_pdf_worker::MarkupEdit {
                        page: PageId(page as u32),
                        style: MarkupStyle {
                            subtype,
                            color: (0.98, 0.82, 0.25),
                        },
                        quads: vec![rect],
                    };
                    let _ = actor.create_markup(edit);
                    self.markup = None;
                }
            }
            let _ = text;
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
