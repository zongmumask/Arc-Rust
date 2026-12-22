//! egui migration of the old GPUI watermark workspace.

use arc_pdf_model::{PageId, Size, WatermarkDefinition, WatermarkFont, WatermarkLayout};
use arc_pdf_worker::{ActorError, EditCommand, PdfiumActor, WatermarkEdit};
use egui::{Color32, Context, FontId, Pos2, Rect, Ui, Vec2};
use futures::channel::oneshot;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum PageRange {
    All,
    Current,
    Custom,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Preset {
    id: String,
    name: String,
    definition: WatermarkDefinition,
    page_range: PageRange,
    custom_pages: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionPhase {
    Begin,
}

pub struct WatermarkState {
    pub active: bool,
    text: String,
    font_name: String,
    font_size: f64,
    color: Color32,
    opacity: f64,
    scale: f64,
    rotation: f64,
    layout: WatermarkLayout,
    anchor_x: f64,
    anchor_y: f64,
    on_top: bool,
    flatten: bool,
    page_range: PageRange,
    custom_pages: String,
    presets: Vec<Preset>,
    applications: Vec<(String, String)>,
    error: Option<String>,
    status: Option<String>,
    pending: Option<(SessionPhase, u64, oneshot::Receiver<Result<u64, ActorError>>)>,
    pending_command: Option<EditCommand>,
    commit_rx: Option<oneshot::Receiver<Result<bool, ActorError>>>,
    snapshot_rx: Option<oneshot::Receiver<Result<arc_pdf_worker::EditSnapshot, ActorError>>>,
    current_page: usize,
    page_count: usize,
    document_id: String,
}

impl Default for WatermarkState {
    fn default() -> Self {
        let mut state = Self {
            active: false,
            text: "Confidential".to_owned(),
            font_name: "Helvetica".to_owned(),
            font_size: 48.0,
            color: Color32::from_rgb(220, 40, 40),
            opacity: 0.25,
            scale: 1.0,
            rotation: -45.0,
            layout: WatermarkLayout::Grid,
            anchor_x: 0.5,
            anchor_y: 0.5,
            on_top: true,
            flatten: false,
            page_range: PageRange::All,
            custom_pages: String::new(),
            presets: Vec::new(),
            applications: Vec::new(),
            error: None,
            status: None,
            pending: None,
            pending_command: None,
            commit_rx: None,
            snapshot_rx: None,
            current_page: 0,
            page_count: 0,
            document_id: String::new(),
        };
        state.load_presets();
        state
    }
}

impl WatermarkState {
    fn presets_path() -> Option<PathBuf> {
        let home = std::env::var("HOME").ok()?;
        Some(PathBuf::from(home).join("Library/Application Support/Arc PDF/watermark_presets.json"))
    }

    fn load_presets(&mut self) {
        let Some(path) = Self::presets_path() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        if let Ok(presets) = serde_json::from_str::<Vec<Preset>>(&text) {
            self.presets = presets;
        }
    }

    fn save_presets(&self) {
        let Some(path) = Self::presets_path() else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        let _ = std::fs::create_dir_all(parent);
        if let Ok(text) = serde_json::to_string_pretty(&self.presets) {
            let _ = std::fs::write(path, text);
        }
    }

    pub fn open(&mut self, current_page: usize, page_count: usize, document_id: String) {
        self.active = true;
        self.current_page = current_page;
        self.page_count = page_count;
        self.document_id = document_id;
        self.error = None;
    }

    pub fn close(&mut self) {
        self.active = false;
    }

    fn definition(&self) -> Option<WatermarkDefinition> {
        let text = self.text.trim();
        if text.is_empty() {
            return None;
        }
        Some(WatermarkDefinition {
            id: format!("wm-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos()),
            content_type: arc_pdf_model::WatermarkContentType::Text,
            text: Some(text.to_owned()),
            font: Some(WatermarkFont {
                postscript_name: self.font_name.clone(),
                rel_size: self.font_size / 100.0,
                bold: self.font_name.contains("Bold"),
                italic: self.font_name.contains("Italic") || self.font_name.contains("Oblique"),
            }),
            color: Some(arc_pdf_model::WatermarkColor {
                red: f64::from(self.color.r()) / 255.0,
                green: f64::from(self.color.g()) / 255.0,
                blue: f64::from(self.color.b()) / 255.0,
                alpha: 1.0,
            }),
            source_data: None,
            source_kind: None,
            layout: self.layout,
            rotation: self.rotation,
            opacity: self.opacity.clamp(0.0, 1.0),
            scale: self.scale,
            anchor_x: self.anchor_x,
            anchor_y: self.anchor_y,
            offset_x: 0.0,
            offset_y: 0.0,
            spacing: 1.0,
            on_top: self.on_top,
            flatten: self.flatten,
        })
    }

    fn pages(&self) -> Vec<usize> {
        match self.page_range {
            PageRange::All => (0..self.page_count).collect(),
            PageRange::Current => {
                if self.current_page < self.page_count {
                    vec![self.current_page]
                } else {
                    Vec::new()
                }
            }
            PageRange::Custom => self
                .custom_pages
                .split(|c| c == ',' || c == ' ' || c == '-')
                .filter_map(|part| part.trim().parse::<usize>().ok())
                .map(|page| page.saturating_sub(1))
                .filter(|page| *page < self.page_count)
                .collect(),
        }
    }

    pub fn apply(&mut self, actor: &PdfiumActor) {
        let Some(definition) = self.definition() else {
            self.error = Some("Enter watermark text".to_owned());
            return;
        };
        let pages = self.pages();
        if pages.is_empty() {
            self.error = Some("No pages selected".to_owned());
            return;
        }
        let edits: Vec<_> = pages
            .iter()
            .map(|page| WatermarkEdit {
                page: PageId(*page as u32),
                definition: definition.clone(),
            })
            .collect();
        let command = EditCommand::AddWatermarkGroup(edits);
        let rx = actor.begin_session(command.clone());
        self.pending_command = Some(command);
        self.pending = Some((SessionPhase::Begin, 0, rx));
        self.error = None;
        self.status = Some("Applying watermark…".to_owned());
    }

    pub fn poll(
        &mut self,
        ctx: &Context,
        actor: &PdfiumActor,
        reader: Option<&mut crate::canvas::ReaderState>,
    ) -> Option<String> {
        let mut status = None;
        if let Some((phase, id, mut rx)) = self.pending.take() {
            match rx.try_recv() {
                Ok(Some(Ok(session_id))) => match phase {
                    SessionPhase::Begin => {
                        let command = self.pending_command.take().unwrap_or(EditCommand::AddWatermarkGroup(Vec::new()));
                        self.commit_rx = Some(actor.commit_session(session_id, command));
                    }
                },
                Ok(Some(Err(error))) => self.error = Some(error.to_string()),
                Ok(None) => self.pending = Some((phase, id, rx)),
                Err(_) => {}
            }
        }
        if let Some(mut rx) = self.commit_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(_))) => {
                    self.snapshot_rx = Some(actor.edit_snapshot());
                }
                Ok(Some(Err(error))) => self.error = Some(error.to_string()),
                Ok(None) => self.commit_rx = Some(rx),
                Err(_) => {}
            }
        }
        if let Some(mut rx) = self.snapshot_rx.take() {
            match rx.try_recv() {
                Ok(Some(Ok(snapshot))) => {
                    let generation = snapshot.content_generation.0;
                    if let Some(reader) = reader {
                        reader.apply_edit_generation(generation);
                    }
                    self.applications.clear();
                    for guid in snapshot.watermark_guids {
                        self.applications.push((guid.clone(), guid));
                    }
                    self.status = Some("Watermark applied".to_owned());
                    self.error = None;
                    status = Some("Watermark applied".to_owned());
                }
                Ok(Some(Err(error))) => self.error = Some(error.to_string()),
                Ok(None) => self.snapshot_rx = Some(rx),
                Err(_) => {}
            }
        }
        if status.is_some() {
            ctx.request_repaint();
        }
        status
    }

    pub fn ui(&mut self, ui: &mut Ui, page_sizes: &[Size]) -> bool {
        let mut apply = false;
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, ui.visuals().panel_fill);

        ui.horizontal(|ui| {
            if ui.button("Close").clicked() {
                self.active = false;
            }
            ui.label(egui::RichText::new("Watermark").size(16.0).strong());
            ui.add_space(ui.available_width().max(0.0));
            if ui.button("Apply").clicked() {
                apply = true;
            }
        });

        let columns = Rect::from_min_max(
            Pos2::new(rect.min.x, rect.min.y + 34.0),
            rect.max,
        );
        let left = Rect::from_min_size(columns.min, Vec2::new(160.0, columns.height()));
        let right = Rect::from_min_max(
            Pos2::new(columns.max.x - 280.0, columns.min.y),
            columns.max,
        );
        let center = Rect::from_min_max(
            Pos2::new(left.max.x, columns.min.y),
            Pos2::new(right.min.x, columns.max.y),
        );

        ui.scope_builder(
            egui::UiBuilder::new().max_rect(left).layout(egui::Layout::top_down(egui::Align::LEFT)),
            |ui| {
                ui.label("Presets");
                for preset in &self.presets {
                    if ui.button(&preset.name).clicked() {
                        self.font_name = preset.definition.font.as_ref().map(|f| f.postscript_name.clone()).unwrap_or_default();
                        self.text = preset.definition.text.clone().unwrap_or_default();
                    }
                }
                if ui.button("Save as preset").clicked() {
                    if let Some(definition) = self.definition() {
                        self.presets.push(Preset {
                            id: definition.id.clone(),
                            name: self.text.clone(),
                            definition,
                            page_range: self.page_range,
                            custom_pages: self.custom_pages.clone(),
                        });
                        self.save_presets();
                    }
                }
            },
        );

        ui.scope_builder(
            egui::UiBuilder::new().max_rect(center).layout(egui::Layout::top_down(egui::Align::LEFT)),
            |ui| {
                ui.add_space(24.0);
                ui.horizontal_centered(|ui| {
                    ui.label(
                        egui::RichText::new(&self.text)
                            .size(self.font_size.max(12.0) as f32)
                            .color(self.color),
                    );
                });
                if let Some(first) = page_sizes.first() {
                    ui.label(format!("Page {:.0} × {:.0} pt", first.width, first.height));
                }
                if let Some(error) = &self.error {
                    ui.colored_label(Color32::RED, error);
                }
            },
        );

        ui.scope_builder(
            egui::UiBuilder::new().max_rect(right).layout(egui::Layout::top_down(egui::Align::LEFT)),
            |ui| {
                ui.label("Text");
                ui.text_edit_singleline(&mut self.text);
                ui.label("Font");
                ui.text_edit_singleline(&mut self.font_name);
                ui.horizontal(|ui| {
                    ui.label("Size");
                    ui.add(egui::DragValue::new(&mut self.font_size).range(6.0..=200.0));
                });
                ui.horizontal(|ui| {
                    ui.label("Opacity");
                    ui.add(egui::Slider::new(&mut self.opacity, 0.0..=1.0));
                });
                ui.horizontal(|ui| {
                    ui.label("Scale");
                    ui.add(egui::Slider::new(&mut self.scale, 0.1..=4.0));
                });
                ui.horizontal(|ui| {
                    ui.label("Rotation");
                    ui.add(egui::Slider::new(&mut self.rotation, -180.0..=180.0));
                });
                ui.horizontal(|ui| {
                    ui.label("Layout");
                    ui.selectable_value(&mut self.layout, WatermarkLayout::Single, "Single");
                    ui.selectable_value(&mut self.layout, WatermarkLayout::Grid, "Grid");
                });
                ui.horizontal(|ui| {
                    ui.label("Pages");
                    ui.selectable_value(&mut self.page_range, PageRange::All, "All");
                    ui.selectable_value(&mut self.page_range, PageRange::Current, "Current");
                    ui.selectable_value(&mut self.page_range, PageRange::Custom, "Custom");
                });
                if self.page_range == PageRange::Custom {
                    ui.text_edit_singleline(&mut self.custom_pages);
                }
                ui.checkbox(&mut self.on_top, "On top");
                ui.checkbox(&mut self.flatten, "Flatten");
                ui.color_edit_button_srgba(&mut self.color);
            },
        );

        let _ = FontId::proportional(12.0);
        apply
    }
}
