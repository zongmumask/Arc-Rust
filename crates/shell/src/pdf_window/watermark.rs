//! Full watermark workspace ported from ArcPDF-macOS.
//!
//! The Tools grid's Watermark task opens an overlay workspace rather than the
//! batch window. This module owns its state, macOS-equivalent Format panel,
//! preset/manage popovers, live preview, and the actor commands that apply or
//! remove a logical watermark group.

use super::PdfWindow;
use crate::i18n::tr;
use crate::style::{menu_surface, small_shadow, TOOLBAR_HEIGHT};
use arc_pdf_model::{
    PageId, WatermarkColor, WatermarkContentType, WatermarkDefinition, WatermarkFont,
    WatermarkLayout, WatermarkSourceKind,
};
use arc_pdf_worker::{EditCommand, EditSnapshot, RenderGuard, WatermarkEdit};
use gpui::prelude::*;
use gpui::*;
use gpui::{InteractiveElement, StatefulInteractiveElement};
use image::codecs::png::PngEncoder;
use image::imageops::{resize, FilterType};
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const WM_ADD_SVG: &[u8] = include_bytes!("../../../../assets/svg/edit_watermark.svg");
const WM_MANAGE_SVG: &[u8] = include_bytes!("../../../../assets/svg/watermark_edit.svg");
const WM_EXIT_SVG: &[u8] = include_bytes!("../../../../assets/svg/pages_exit.svg");
const WM_INSPECTOR_WIDTH: Pixels = px(300.);
const WM_POPOVER_WIDTH: Pixels = px(300.);
const WM_FONT_LIST: [&str; 12] = [
    "Helvetica",
    "Helvetica-Bold",
    "Times-Roman",
    "Times-Bold",
    "Courier",
    "Courier-Bold",
    "Arial",
    "Arial-BoldMT",
    "Georgia",
    "Georgia-Bold",
    "PingFangSC-Regular",
    "PingFangSC-Semibold",
];
const WM_COLORS: [(f64, f64, f64); 8] = [
    (0.0, 0.0, 0.0),
    (0.5, 0.5, 0.5),
    (1.0, 1.0, 1.0),
    (0.85, 0.2, 0.2),
    (0.85, 0.62, 0.12),
    (0.2, 0.65, 0.3),
    (0.2, 0.4, 0.85),
    (0.55, 0.25, 0.75),
];

static NEXT_IMAGE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WatermarkMode {
    Create,
    Edit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageRangeMode {
    All,
    Current,
    Custom,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct WatermarkPreset {
    id: String,
    name: String,
    builtin: bool,
    definition: WatermarkDefinition,
}

#[derive(Clone, Debug, PartialEq)]
struct WatermarkApplication {
    definition: WatermarkDefinition,
    pages: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SliderField {
    Rotation,
    Opacity,
    Size,
    Spacing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopoverKind {
    Presets,
    Manage,
    Font,
    Range,
}

pub(super) struct WatermarkWorkspaceState {
    pub(super) active: bool,
    current_page: usize,
    current_id: String,
    mode: WatermarkMode,
    allows_save_template: bool,

    content_type: WatermarkContentType,
    source_kind: WatermarkSourceKind,
    text: String,
    font_name: String,
    font_size: f64,
    color: (f64, f64, f64),
    source_data: Option<Vec<u8>>,
    source_name: String,
    source_preview: Option<Vec<u8>>,

    layout: WatermarkLayout,
    anchor_index: usize,
    offset_x: f64,
    offset_y: f64,
    size_percent: f64,
    spacing_value: f64,
    rotation: f64,
    opacity_percent: f64,
    on_top: bool,
    flatten: bool,
    page_range: PageRangeMode,
    range_start: usize,
    range_end: usize,

    inspector_open: bool,
    popover: Option<PopoverKind>,
    preset_tab_image: bool,
    template_name_open: bool,
    template_name: String,
    error: Option<String>,

    applications: Vec<WatermarkApplication>,
    presets: Vec<WatermarkPreset>,
    preview_image: Option<Arc<Image>>,
    preview_size: Option<(f32, f32)>,
    text_focus: FocusHandle,
}

impl WatermarkWorkspaceState {
    pub(super) fn new(cx: &mut Context<PdfWindow>) -> Self {
        let mut state = Self {
            active: false,
            current_page: 0,
            current_id: new_id(),
            mode: WatermarkMode::Create,
            allows_save_template: false,
            content_type: WatermarkContentType::Text,
            source_kind: WatermarkSourceKind::Image,
            text: tr("watermark.sample").into_owned(),
            font_name: "Helvetica".to_string(),
            font_size: 8.0,
            color: (0.0, 0.0, 0.0),
            source_data: None,
            source_name: tr("watermark.preset.select").into_owned(),
            source_preview: None,
            layout: WatermarkLayout::Single,
            anchor_index: 4,
            offset_x: 0.0,
            offset_y: 0.0,
            size_percent: 100.0,
            spacing_value: 35.0,
            rotation: 0.0,
            opacity_percent: 30.0,
            on_top: true,
            flatten: false,
            page_range: PageRangeMode::All,
            range_start: 1,
            range_end: 1,
            inspector_open: false,
            popover: None,
            preset_tab_image: false,
            template_name_open: false,
            template_name: String::new(),
            error: None,
            applications: Vec::new(),
            presets: builtin_presets(),
            preview_image: None,
            preview_size: None,
            text_focus: cx.focus_handle(),
        };
        state.load_user_presets();
        state.reset_for_create();
        state
    }

    fn load_user_presets(&mut self) {
        let Some(path) = presets_path() else {
            return;
        };
        let Ok(bytes) = std::fs::read(path) else {
            return;
        };
        let Ok(user) = serde_json::from_slice::<Vec<WatermarkPreset>>(&bytes) else {
            return;
        };
        self.presets.extend(user.into_iter().map(|mut preset| {
            preset.builtin = false;
            preset
        }));
    }

    fn save_user_presets(&self) {
        let Some(path) = presets_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let user: Vec<_> = self
            .presets
            .iter()
            .filter(|p| !p.builtin)
            .cloned()
            .collect();
        if let Ok(bytes) = serde_json::to_vec_pretty(&user) {
            let _ = std::fs::write(path, bytes);
        }
    }

    fn reset_for_create(&mut self) {
        self.current_id = new_id();
        self.mode = WatermarkMode::Create;
        self.content_type = WatermarkContentType::Text;
        self.source_kind = WatermarkSourceKind::Image;
        self.text = tr("watermark.sample").into_owned();
        self.font_name = "Helvetica".to_string();
        self.font_size = 8.0;
        self.color = (0.0, 0.0, 0.0);
        self.source_data = None;
        self.source_preview = None;
        self.source_name = tr("watermark.preset.select").into_owned();
        self.layout = WatermarkLayout::Single;
        self.anchor_index = 4;
        self.offset_x = 0.0;
        self.offset_y = 0.0;
        self.size_percent = 100.0;
        self.spacing_value = 35.0;
        self.rotation = 0.0;
        self.opacity_percent = 30.0;
        self.on_top = true;
        self.flatten = false;
        self.page_range = PageRangeMode::All;
        self.error = None;
    }

    fn backfill(&mut self, definition: &WatermarkDefinition) {
        self.current_id = definition.id.clone();
        self.content_type = definition.content_type;
        self.source_kind = definition.source_kind.unwrap_or(WatermarkSourceKind::Image);
        self.text = definition.text.clone().unwrap_or_default();
        if let Some(font) = &definition.font {
            self.font_name = font.postscript_name.clone();
            self.font_size = (font.rel_size * 100.0).clamp(6.0, 200.0);
        }
        if let Some(color) = definition.color {
            self.color = (color.red, color.green, color.blue);
        }
        self.source_data = definition.source_data.clone();
        self.source_preview = self.source_data.as_deref().and_then(preview_png_for_source);
        self.layout = definition.layout;
        if self.layout == WatermarkLayout::Single {
            self.anchor_index = anchor_index(definition.anchor_x, definition.anchor_y);
        }
        self.offset_x = definition.offset_x;
        self.offset_y = definition.offset_y;
        self.size_percent = (definition.scale * 100.0).clamp(10.0, 300.0);
        self.spacing_value = (definition.spacing * 25.0).clamp(0.0, 300.0);
        self.rotation = definition.rotation;
        self.opacity_percent = definition.opacity * 100.0;
        self.on_top = definition.on_top;
        self.flatten = definition.flatten;
        self.error = None;
    }

    fn build_definition(&self) -> Option<WatermarkDefinition> {
        let scale = self.size_percent / 100.0;
        let anchor = anchor_from_index(self.anchor_index);
        let spacing = self.spacing_value / 25.0;
        let common = WatermarkDefinition {
            id: self.current_id.clone(),
            content_type: self.content_type,
            text: None,
            font: None,
            color: None,
            source_data: None,
            source_kind: None,
            layout: self.layout,
            rotation: self.rotation,
            opacity: (self.opacity_percent / 100.0).clamp(0.0, 1.0),
            scale,
            anchor_x: anchor.0,
            anchor_y: anchor.1,
            offset_x: self.offset_x,
            offset_y: self.offset_y,
            spacing,
            on_top: self.on_top,
            flatten: self.flatten,
        };
        match self.content_type {
            WatermarkContentType::Text => {
                let text = self.text.trim();
                if text.is_empty() {
                    return None;
                }
                Some(WatermarkDefinition {
                    text: Some(text.to_string()),
                    font: Some(WatermarkFont {
                        postscript_name: self.font_name.clone(),
                        rel_size: self.font_size / 100.0,
                        bold: self.font_name.contains("Bold"),
                        italic: self.font_name.contains("Oblique")
                            || self.font_name.contains("Italic"),
                    }),
                    color: Some(WatermarkColor {
                        red: self.color.0,
                        green: self.color.1,
                        blue: self.color.2,
                        alpha: 1.0,
                    }),
                    ..common
                })
            }
            WatermarkContentType::File => {
                let source = self.source_data.clone()?;
                Some(WatermarkDefinition {
                    source_data: Some(source),
                    source_kind: Some(self.source_kind),
                    ..common
                })
            }
        }
    }

    fn resolve_pages(&self, page_count: usize) -> Vec<usize> {
        match self.page_range {
            PageRangeMode::All => (0..page_count).collect(),
            PageRangeMode::Current => {
                if self.current_page < page_count {
                    vec![self.current_page]
                } else {
                    Vec::new()
                }
            }
            PageRangeMode::Custom => {
                let start = self.range_start.clamp(1, page_count.max(1));
                let end = self.range_end.clamp(1, page_count.max(1));
                if start > end {
                    return if self.current_page < page_count {
                        vec![self.current_page]
                    } else {
                        Vec::new()
                    };
                }
                (start - 1..end).collect()
            }
        }
    }
}

impl PdfWindow {
    pub(super) fn open_watermark_workspace(&mut self, cx: &mut Context<Self>) {
        if self.watermark.active {
            return;
        }
        self.close_tools_popover(cx);
        self.exit_pages_mode_if_needed(cx);
        self.watermark.active = true;
        self.watermark.current_page = self.reader.read(cx).current_page();
        self.watermark.range_start = self.watermark.current_page + 1;
        self.watermark.range_end = self.watermark.current_page + 1;
        self.watermark.inspector_open = false;
        self.watermark.popover = None;
        self.watermark.error = None;
        self.watermark.preview_image = None;
        self.watermark.preview_size = None;
        self.wm_refresh_applications(cx);
        self.wm_refresh_preview(cx);
        cx.notify();
    }

    pub(super) fn close_watermark_workspace(&mut self, cx: &mut Context<Self>) {
        self.watermark.active = false;
        self.watermark.inspector_open = false;
        self.watermark.popover = None;
        self.watermark.template_name_open = false;
        cx.notify();
    }

    fn wm_step_page(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.reader.read(cx).page_count();
        if count == 0 {
            return;
        }
        let next =
            (self.watermark.current_page as isize + delta).clamp(0, count as isize - 1) as usize;
        if next == self.watermark.current_page {
            return;
        }
        self.watermark.current_page = next;
        self.watermark.range_start = next + 1;
        self.watermark.range_end = next + 1;
        if self.watermark.mode == WatermarkMode::Edit {
            self.watermark.page_range = PageRangeMode::Current;
        }
        self.wm_refresh_preview(cx);
        cx.notify();
    }

    fn wm_set_field(&mut self, field: SliderField, value: f64, cx: &mut Context<Self>) {
        match field {
            SliderField::Rotation => self.watermark.rotation = value.clamp(-180.0, 180.0),
            SliderField::Opacity => self.watermark.opacity_percent = value.clamp(0.0, 100.0),
            SliderField::Size => {
                self.watermark.size_percent = value.clamp(10.0, 300.0);
                self.watermark.font_size =
                    (self.watermark.size_percent * 8.0 / 100.0).clamp(6.0, 200.0);
            }
            SliderField::Spacing => self.watermark.spacing_value = value.clamp(0.0, 300.0),
        }
        cx.notify();
    }

    fn wm_select_preset(&mut self, preset: WatermarkPreset, cx: &mut Context<Self>) {
        self.watermark.mode = WatermarkMode::Create;
        self.watermark.allows_save_template = false;
        self.watermark.backfill(&preset.definition);
        self.watermark.popover = None;
        self.watermark.inspector_open = true;
        cx.notify();
    }

    fn wm_select_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("watermark.preset.select").into_owned().into()),
            extensions: Some(vec![
                "png".into(),
                "jpg".into(),
                "jpeg".into(),
                "pdf".into(),
            ]),
        });
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else {
                return;
            };
            let Some(path) = paths.first() else {
                return;
            };
            let Ok(bytes) = std::fs::read(path) else {
                return;
            };
            let is_pdf = path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"));
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "watermark".to_string());
            update_wm(cx, &weak, |this: &mut PdfWindow, cx| {
                this.watermark.content_type = WatermarkContentType::File;
                this.watermark.source_kind = if is_pdf {
                    WatermarkSourceKind::Pdf
                } else {
                    WatermarkSourceKind::Image
                };
                this.watermark.source_data = Some(bytes.clone());
                this.watermark.source_name = name;
                this.watermark.source_preview = preview_png_for_source(&bytes);
                cx.notify();
            });
        })
        .detach();
    }

    fn wm_save_template(&mut self, cx: &mut Context<Self>) {
        let Some(definition) = self.watermark.build_definition() else {
            return;
        };
        let name = self.watermark.template_name.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.watermark.presets.push(WatermarkPreset {
            id: new_id(),
            name,
            builtin: false,
            definition,
        });
        self.watermark.save_user_presets();
        self.watermark.template_name_open = false;
        self.watermark.template_name.clear();
        cx.notify();
    }

    fn wm_delete_preset(&mut self, id: &str, cx: &mut Context<Self>) {
        self.watermark.presets.retain(|p| p.builtin || p.id != id);
        self.watermark.save_user_presets();
        cx.notify();
    }

    fn wm_refresh_preview(&mut self, cx: &mut Context<Self>) {
        let page = PageId(self.watermark.current_page as u32);
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(raster)) = actor.render_page(page, 2.0, RenderGuard::new(true)).await else {
                return;
            };
            let image = raster_to_image(raster);
            update_wm(cx, &weak, |this: &mut PdfWindow, cx| {
                this.watermark.preview_size = Some((raster_width(&image), raster_height(&image)));
                this.watermark.preview_image = Some(image);
                cx.notify();
            });
        })
        .detach();
    }

    fn wm_refresh_applications(&mut self, cx: &mut Context<Self>) {
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(snapshot)) = actor.edit_snapshot().await else {
                return;
            };
            update_wm(cx, &weak, |this: &mut PdfWindow, cx| {
                this.watermark.apply_snapshot(&snapshot, |index| {
                    let size = this.reader.read(cx).page_size(index);
                    size.map(|s| (s.width, s.height)).unwrap_or((612.0, 792.0))
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn wm_apply(&mut self, cx: &mut Context<Self>) {
        let Some(definition) = self.watermark.build_definition() else {
            self.watermark.error = Some(tr("watermark.text.placeholder").into_owned());
            cx.notify();
            return;
        };
        let page_count = self.reader.read(cx).page_count();
        let pages = self.watermark.resolve_pages(page_count);
        if pages.is_empty() {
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
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result: Result<(EditSnapshot, arc_pdf_model::ContentGeneration), String> = async {
                let id = actor
                    .begin_session(command.clone())
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                actor
                    .commit_session(id, command)
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                let snapshot = actor
                    .edit_snapshot()
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                let generation = snapshot.content_generation;
                Ok((snapshot, generation))
            }
            .await;
            update_wm(cx, &weak, |this: &mut PdfWindow, cx| {
                match result {
                    Ok((snapshot, generation)) => {
                        this.watermark.error = None;
                        this.watermark.apply_snapshot(&snapshot, |index| {
                            let size = this.reader.read(cx).page_size(index);
                            size.map(|s| (s.width, s.height)).unwrap_or((612.0, 792.0))
                        });
                        this.reader.update(cx, |reader, cx| {
                            reader.set_content_generation(generation, cx)
                        });
                        this.watermark.inspector_open = false;
                        this.refresh_history_status(cx);
                    }
                    Err(error) => this.watermark.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn wm_remove_group(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(app) = self
            .watermark
            .applications
            .iter()
            .find(|a| a.definition.id == id)
            .cloned()
        else {
            return;
        };
        let edits: Vec<_> = app
            .pages
            .iter()
            .map(|page| WatermarkEdit {
                page: PageId(*page as u32),
                definition: app.definition.clone(),
            })
            .collect();
        let command = EditCommand::RemoveWatermarkGroup(edits);
        let actor = self.actor.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result: Result<EditSnapshot, String> = async {
                let id = actor
                    .begin_session(command.clone())
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                actor
                    .commit_session(id, command)
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                actor
                    .edit_snapshot()
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())
            }
            .await;
            update_wm(cx, &weak, |this: &mut PdfWindow, cx| {
                match result {
                    Ok(snapshot) => {
                        this.watermark.apply_snapshot(&snapshot, |index| {
                            let size = this.reader.read(cx).page_size(index);
                            size.map(|s| (s.width, s.height)).unwrap_or((612.0, 792.0))
                        });
                        this.refresh_history_status(cx);
                    }
                    Err(error) => this.watermark.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn watermark_panel(
        &self,
        window: &mut Window,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.watermark.active {
            return None;
        }
        let viewport = window.viewport_size();
        let fg: Hsla = if dark {
            wm_color(0xF5F5F7)
        } else {
            wm_color(0x1D1D1F)
        };
        let muted: Hsla = if dark {
            wm_color(0x98989D)
        } else {
            wm_color(0x6E6E73)
        };
        let surface: Hsla = if dark {
            hsla(0., 0., 0.18, 1.)
        } else {
            wm_color(0xF7F7F7)
        };
        let border: Hsla = if dark {
            hsla(1., 0., 1., 0.14)
        } else {
            hsla(0., 0., 0., 0.12)
        };
        let accent: Hsla = wm_color(0x0A84FF);

        let inspector_w = if self.watermark.inspector_open {
            WM_INPECTOR_VISIBLE
        } else {
            px(0.)
        };
        let preview = self.watermark.preview_image.clone();
        let page_size = self.watermark.preview_size.unwrap_or((612.0, 792.0));
        let available_w = (viewport.width - inspector_w - px(80.))
            .max(px(120.))
            .as_f32();
        let available_h = (viewport.height - px(130.)).max(px(120.)).as_f32();
        let zoom = (available_w / page_size.0)
            .min(available_h / page_size.1)
            .max(0.1);
        let display_w = px(page_size.0 * zoom);
        let display_h = px(page_size.1 * zoom);
        let overlay_svg = self.watermark_overlay_svg(page_size, zoom);
        let page_count = self.reader.read(cx).page_count();
        let current = self.watermark.current_page + 1;

        let panel = div()
            .id("watermark-workspace")
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(pages_background(dark))
            .text_color(fg)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(TOOLBAR_HEIGHT)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .bg(surface)
                    .border_b_1()
                    .border_color(border)
                    .child(self.wm_tool_button(
                        "wm-add",
                        WM_ADD_SVG,
                        "watermark.add",
                        accent,
                        dark,
                        cx,
                    ))
                    .child(self.wm_tool_button(
                        "wm-manage",
                        WM_MANAGE_SVG,
                        "watermark.manage",
                        accent,
                        dark,
                        cx,
                    ))
                    .child(self.wm_tool_button(
                        "wm-exit",
                        WM_EXIT_SVG,
                        "pages.exit",
                        accent,
                        dark,
                        cx,
                    )),
            )
            .child(
                div()
                    .id("watermark-body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(12.))
                            .child(
                                div()
                                    .relative()
                                    .w(display_w)
                                    .h(display_h)
                                    .bg(wm_color(0xFFFFFF))
                                    .shadow(small_shadow())
                                    .when_some(preview, |d, image| {
                                        d.child(
                                            img(ImageSource::Image(image))
                                                .w_full()
                                                .h_full()
                                                .object_fit(ObjectFit::Fill),
                                        )
                                    })
                                    .child(svg().data(overlay_svg.as_bytes()).w_full().h_full()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(self.wm_nav_button(
                                        "wm-prev",
                                        "watermark.prevPage",
                                        "‹",
                                        -1,
                                        muted,
                                        cx,
                                    ))
                                    .child(div().text_size(px(12.)).text_color(muted).child(
                                        SharedString::from(format!("{current} / {page_count}")),
                                    ))
                                    .child(self.wm_nav_button(
                                        "wm-next",
                                        "watermark.nextPage",
                                        "›",
                                        1,
                                        muted,
                                        cx,
                                    )),
                            ),
                    )
                    .when(self.watermark.inspector_open, |body| {
                        body.child(
                            self.wm_format_panel(dark, fg, muted, surface, border, accent, cx),
                        )
                    })
                    .children(self.wm_preset_popover(dark, fg, muted, surface, border, cx))
                    .children(self.wm_manage_popover(dark, fg, muted, surface, border, cx))
                    .children(self.wm_font_menu(fg, surface, border, cx)),
            )
            .when_some(self.watermark.error.clone(), |panel, error| {
                panel.child(
                    div()
                        .absolute()
                        .top(px(52.))
                        .left(px(0.))
                        .right(px(0.))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(6.))
                                .bg(wm_color(0xB3261E))
                                .text_size(px(12.))
                                .text_color(wm_color(0xFFFFFF))
                                .child(error),
                        ),
                )
            });

        Some(panel.into_any_element())
    }

    fn wm_tool_button(
        &self,
        id: &'static str,
        icon: &[u8],
        label: &'static str,
        accent: Hsla,
        dark: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg: Hsla = if dark {
            wm_color(0xE7E7E7)
        } else {
            wm_color(0x1D1D1F)
        };
        let (open, action): (
            bool,
            fn(&mut PdfWindow, &mut Window, &mut Context<PdfWindow>),
        ) = match id {
            "wm-add" => (
                self.watermark.popover == Some(PopoverKind::Presets),
                |this, window, cx| this.wm_toggle_popover(PopoverKind::Presets, window, cx),
            ),
            "wm-manage" => (
                self.watermark.popover == Some(PopoverKind::Manage),
                |this, window, cx| this.wm_toggle_popover(PopoverKind::Manage, window, cx),
            ),
            _ => (false, |this, _, cx| this.close_watermark_workspace(cx)),
        };
        div()
            .id(id)
            .h(px(30.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(6.))
            .bg(if open {
                accent
            } else {
                hsla(0., 0., 0.5, 0.12)
            })
            .cursor_pointer()
            .hover(|d| d.bg(if open { accent } else { hsla(0., 0., 0.5, 0.2) }))
            .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
            .child(svg().data(icon).size(px(18.)).text_color(if open {
                wm_color(0xFFFFFF)
            } else {
                fg
            }))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(if open { wm_color(0xFFFFFF) } else { fg })
                    .child(tr(label).into_owned()),
            )
            .into_any_element()
    }

    fn wm_nav_button(
        &self,
        id: &'static str,
        _label: &str,
        glyph: &'static str,
        delta: isize,
        muted: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .w(px(28.))
            .h(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .border_1()
            .border_color(hsla(0., 0., 0.5, 0.2))
            .text_size(px(18.))
            .text_color(muted)
            .cursor_pointer()
            .hover(|d| d.bg(hsla(0., 0., 0.5, 0.12)))
            .on_click(cx.listener(move |this, _, _, cx| this.wm_step_page(delta, cx)))
            .child(glyph)
            .into_any_element()
    }

    fn wm_toggle_popover(
        &mut self,
        kind: PopoverKind,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.watermark.popover = if self.watermark.popover == Some(kind) {
            None
        } else {
            Some(kind)
        };
        cx.notify();
    }

    fn wm_preset_popover(
        &self,
        dark: bool,
        fg: Hsla,
        muted: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.watermark.popover != Some(PopoverKind::Presets) {
            return None;
        }
        let items: Vec<_> = self.watermark.presets.clone();
        let tab_image = self.watermark.preset_tab_image;
        let mut grid = div()
            .id("wm-preset-list")
            .w_full()
            .h(px(300.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(6.));
        let mut shown = 0;
        for preset in items {
            let image = preset.definition.content_type == WatermarkContentType::File;
            if image != tab_image {
                continue;
            }
            shown += 1;
            let id = preset.id.clone();
            let id_select = id.clone();
            let id_del = id.clone();
            let removable = !preset.builtin;
            grid = grid.child(
                div()
                    .id(SharedString::from(format!("wm-preset-{id}")))
                    .w_full()
                    .min_h(px(46.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border)
                    .cursor_pointer()
                    .hover(|d| d.bg(hsla(0., 0., 0.5, 0.1)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(preset) = this
                            .watermark
                            .presets
                            .iter()
                            .find(|p| p.id == id_select)
                            .cloned()
                        {
                            this.wm_select_preset(preset, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(fg)
                                    .child(preset.name.clone()),
                            )
                            .child(
                                div().text_size(px(11.)).text_color(muted).child(
                                    preset
                                        .definition
                                        .text
                                        .clone()
                                        .unwrap_or_else(|| tr("watermark.image").into_owned()),
                                ),
                            ),
                    )
                    .when(removable, |row| {
                        row.child(
                            div()
                                .id(SharedString::from(format!("wm-preset-del-{id}")))
                                .text_size(px(11.))
                                .text_color(muted)
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.wm_delete_preset(&id_del, cx)
                                }))
                                .child(tr("watermark.template.delete").into_owned()),
                        )
                    }),
            );
        }
        if shown == 0 {
            grid = grid.child(
                div()
                    .py(px(16.))
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(tr("watermark.manage.empty").into_owned()),
            );
        }
        Some(
            menu_surface(
                div()
                    .id("wm-presets-popover")
                    .absolute()
                    .top(px(42.))
                    .left(px(12.))
                    .w(WM_POPOVER_WIDTH)
                    .p(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(self.wm_segmented(
                        "wm-preset-type",
                        &[
                            (tr("Watermark").into_owned().into(), false),
                            (tr("watermark.image").into_owned().into(), true),
                        ],
                        tab_image,
                        fg,
                        surface,
                        border,
                        cx,
                        Rc::new(
                            |this: &mut PdfWindow,
                             value: &bool,
                             _: &mut Window,
                             cx: &mut Context<PdfWindow>| {
                                let value = *value;
                                this.watermark.preset_tab_image = value;
                                cx.notify();
                            },
                        ),
                    ))
                    .child(grid)
                    .when(tab_image, |d| {
                        d.child(
                            div()
                                .id("wm-preset-select-file")
                                .h(px(32.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(border)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.wm_select_file(window, cx)
                                }))
                                .child(tr("watermark.preset.select").into_owned()),
                        )
                    })
                    .child(
                        div()
                            .id("wm-preset-new")
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(border)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.watermark.mode = WatermarkMode::Create;
                                this.watermark.allows_save_template = true;
                                this.watermark.reset_for_create();
                                this.watermark.allows_save_template = true;
                                this.watermark.inspector_open = true;
                                this.watermark.popover = None;
                                cx.notify();
                            }))
                            .child(tr("watermark.new").into_owned()),
                    ),
                dark,
                px(8.),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .into_any_element(),
        )
    }

    fn wm_manage_popover(
        &self,
        dark: bool,
        fg: Hsla,
        muted: Hsla,
        _surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.watermark.popover != Some(PopoverKind::Manage) {
            return None;
        }
        let mut list = div()
            .id("wm-manage-list")
            .w_full()
            .h(px(240.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(6.));
        if self.watermark.applications.is_empty() {
            list = list.child(
                div()
                    .py(px(20.))
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(tr("watermark.manage.empty").into_owned()),
            );
        }
        for app in &self.watermark.applications {
            let id = app.definition.id.clone();
            let label = app
                .definition
                .text
                .clone()
                .unwrap_or_else(|| tr("watermark.image").into_owned());
            let pages = app.pages.len();
            list = list.child(
                div()
                    .id(SharedString::from(format!("wm-manage-{id}")))
                    .w_full()
                    .min_h(px(44.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .hover(|d| d.bg(hsla(0., 0., 0.5, 0.1)))
                    .on_click(cx.listener(move |this, _, _, cx| this.wm_remove_group(&id, cx)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(13.)).text_color(fg).child(label))
                            .child(div().text_size(px(11.)).text_color(muted).child(
                                SharedString::from(
                                    tr("watermark.pagesCount").replace("%d", &pages.to_string()),
                                ),
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(wm_color(0xFF6B6B))
                            .child(tr("watermark.remove").into_owned()),
                    ),
            );
        }
        Some(
            menu_surface(
                div()
                    .id("wm-manage-popover")
                    .absolute()
                    .top(px(42.))
                    .left(px(12.))
                    .w(WM_POPOVER_WIDTH)
                    .p(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(tr("watermark.manage.deleteMessage").into_owned()),
                    )
                    .child(list),
                dark,
                px(8.),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .into_any_element(),
        )
    }

    fn wm_format_panel(
        &self,
        _dark: bool,
        fg: Hsla,
        muted: Hsla,
        surface: Hsla,
        border: Hsla,
        accent: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let wm = &self.watermark;
        let is_text = wm.content_type == WatermarkContentType::Text;
        let mut panel = div()
            .id("wm-format-panel")
            .w(WM_INSPECTOR_WIDTH)
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(12.))
            .bg(surface)
            .border_l_1()
            .border_color(border)
            .overflow_y_scroll()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        panel = panel.child(self.wm_segmented(
            "wm-type",
            &[
                (tr("Watermark").into_owned().into(), false),
                (tr("watermark.image").into_owned().into(), true),
            ],
            !is_text,
            fg,
            surface,
            border,
            cx,
            Rc::new(
                |this: &mut PdfWindow,
                 image: &bool,
                 _: &mut Window,
                 cx: &mut Context<PdfWindow>| {
                    let image = *image;
                    this.watermark.content_type = if image {
                        WatermarkContentType::File
                    } else {
                        WatermarkContentType::Text
                    };
                    cx.notify();
                },
            ),
        ));

        if is_text {
            panel = panel
                .child(self.wm_text_field(fg, surface, border, cx))
                .child(self.wm_row(
                    tr("watermark.settings"),
                    self.wm_font_button(fg, surface, border, cx),
                ))
                .child(self.wm_row(
                    tr("watermark.settings"),
                    self.wm_stepper(
                        "wm-font-size",
                        wm.font_size,
                        6.0,
                        200.0,
                        1.0,
                        fg,
                        surface,
                        border,
                        Rc::new(|this: &mut PdfWindow, delta, cx| {
                            this.watermark.font_size =
                                (this.watermark.font_size + delta).clamp(6.0, 200.0);
                            this.watermark.size_percent =
                                (this.watermark.font_size * 100.0 / 8.0).clamp(10.0, 300.0);
                            cx.notify();
                        }),
                        cx,
                    ),
                ))
                .child(self.wm_color_row(fg, muted, surface, border, cx));
        } else {
            panel = panel.child(
                div()
                    .id("wm-select-file")
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.wm_select_file(window, cx)))
                    .child(SharedString::from(wm.source_name.clone())),
            );
        }

        panel = panel.child(self.wm_segmented(
            "wm-layout",
            &[
                (tr("watermark.single").into_owned().into(), false),
                (tr("watermark.grid").into_owned().into(), true),
            ],
            wm.layout == WatermarkLayout::Grid,
            fg,
            surface,
            border,
            cx,
            Rc::new(
                |this: &mut PdfWindow, grid: &bool, _: &mut Window, cx: &mut Context<PdfWindow>| {
                    let grid = *grid;
                    this.watermark.layout = if grid {
                        WatermarkLayout::Grid
                    } else {
                        WatermarkLayout::Single
                    };
                    cx.notify();
                },
            ),
        ));

        if wm.layout == WatermarkLayout::Single {
            panel = panel
                .child(self.wm_position_grid(fg, muted, surface, border, cx))
                .child(self.wm_row(
                    tr("watermark.position"),
                    self.wm_stepper(
                        "wm-offset-x",
                        wm.offset_x,
                        0.0,
                        9999.0,
                        1.0,
                        fg,
                        surface,
                        border,
                        Rc::new(|this: &mut PdfWindow, delta, cx| {
                            this.watermark.offset_x =
                                (this.watermark.offset_x + delta).clamp(0.0, 9999.0);
                            cx.notify();
                        }),
                        cx,
                    ),
                ))
                .child(self.wm_row(
                    tr("watermark.position"),
                    self.wm_stepper(
                        "wm-offset-y",
                        wm.offset_y,
                        0.0,
                        9999.0,
                        1.0,
                        fg,
                        surface,
                        border,
                        Rc::new(|this: &mut PdfWindow, delta, cx| {
                            this.watermark.offset_y =
                                (this.watermark.offset_y + delta).clamp(0.0, 9999.0);
                            cx.notify();
                        }),
                        cx,
                    ),
                ));
        } else {
            panel = panel.child(self.wm_slider(
                "wm-spacing",
                tr("watermark.spacing"),
                wm.spacing_value / 300.0,
                SliderField::Spacing,
                format!("{}", wm.spacing_value as i32),
                fg,
                muted,
                accent,
                cx,
            ));
        }

        panel = panel
            .child(self.wm_slider(
                "wm-size",
                tr("watermark.settings"),
                (wm.size_percent - 10.0) / 290.0,
                SliderField::Size,
                format!("{}%", wm.size_percent as i32),
                fg,
                muted,
                accent,
                cx,
            ))
            .child(self.wm_segmented(
                "wm-layer",
                &[
                    (tr("watermark.layer.top").into_owned().into(), true),
                    (tr("watermark.layer.bottom").into_owned().into(), false),
                ],
                wm.on_top,
                fg,
                surface,
                border,
                cx,
                Rc::new(
                    |this: &mut PdfWindow,
                     top: &bool,
                     _: &mut Window,
                     cx: &mut Context<PdfWindow>| {
                        let top = *top;
                        this.watermark.on_top = top;
                        cx.notify();
                    },
                ),
            ))
            .child(self.wm_slider(
                "wm-rotate",
                tr("watermark.settings"),
                (wm.rotation + 180.0) / 360.0,
                SliderField::Rotation,
                format!("{}°", wm.rotation as i32),
                fg,
                muted,
                accent,
                cx,
            ))
            .child(self.wm_slider(
                "wm-opacity",
                tr("watermark.image"),
                wm.opacity_percent / 100.0,
                SliderField::Opacity,
                format!("{}%", wm.opacity_percent as i32),
                fg,
                muted,
                accent,
                cx,
            ))
            .child(self.wm_range_button(fg, surface, border, cx))
            .child(self.wm_checkbox("wm-flatten", tr("watermark.flatten"), wm.flatten, muted, cx))
            .child(div().flex_1().min_h(px(4.)))
            .when(wm.allows_save_template, |panel| {
                panel.child(
                    div()
                        .id("wm-save-template")
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(border)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.watermark.template_name_open = true;
                            this.watermark.template_name = this.watermark.text.clone();
                            cx.notify();
                        }))
                        .child(tr("watermark.saveAsTemplate").into_owned()),
                )
            })
            .child(
                div()
                    .id("wm-apply")
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(accent)
                    .text_color(wm_color(0xFFFFFF))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.wm_apply(cx)))
                    .child(tr("watermark.apply").into_owned()),
            );

        if wm.template_name_open {
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(self.wm_text_field_with(
                        "wm-template-name",
                        &wm.template_name.clone(),
                        fg,
                        surface,
                        border,
                        cx,
                        |this, event, _, cx| {
                            match event.keystroke.key.as_str() {
                                "backspace" => {
                                    this.watermark.template_name.pop();
                                }
                                "escape" => {
                                    this.watermark.template_name_open = false;
                                }
                                key => {
                                    if key.chars().count() == 1 {
                                        if let Some(ch) = &event.keystroke.key_char {
                                            this.watermark.template_name.push_str(ch);
                                        }
                                    }
                                }
                            }
                            cx.notify();
                        },
                    ))
                    .child(
                        div()
                            .id("wm-template-save")
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .bg(accent)
                            .text_color(wm_color(0xFFFFFF))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.wm_save_template(cx)))
                            .child(tr("watermark.saveAsTemplate").into_owned()),
                    ),
            );
        }

        panel.into_any_element()
    }

    fn wm_row(&self, label: impl Into<SharedString>, value: AnyElement) -> AnyElement {
        div()
            .w_full()
            .h(px(30.))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(wm_color(0x8E8E93))
                    .child(label.into()),
            )
            .child(value)
            .into_any_element()
    }

    fn wm_segmented<T: Clone + PartialEq + 'static>(
        &self,
        id: &'static str,
        options: &[(SharedString, T)],
        selected: T,
        fg: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
        on_change: Rc<dyn Fn(&mut Self, &T, &mut Window, &mut Context<Self>)>,
    ) -> AnyElement {
        let mut row = div()
            .id(id)
            .w_full()
            .h(px(28.))
            .flex()
            .items_center()
            .rounded(px(7.))
            .border_1()
            .border_color(border)
            .bg(surface);
        for (index, (label, value)) in options.iter().enumerate() {
            let active = *value == selected;
            let value = value.clone();
            let listener = on_change.clone();
            let option_id: SharedString = format!("{id}-{index}").into();
            row = row.child(
                div()
                    .id(option_id)
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .bg(if active {
                        hsla(0.58, 0.9, 0.5, 0.28)
                    } else {
                        hsla(0., 0., 0., 0.)
                    })
                    .text_size(px(12.))
                    .text_color(if active { fg } else { wm_color(0x8E8E93) })
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, window, cx| listener(this, &value, window, cx)),
                    )
                    .child(label.clone()),
            );
        }
        row.into_any_element()
    }

    fn wm_text_field(
        &self,
        fg: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = self.watermark.text.clone();
        let focus = self.watermark.text_focus.clone();
        let focus_click = focus.clone();
        div()
            .id("wm-text-field")
            .w_full()
            .min_h(px(44.))
            .rounded(px(6.))
            .border_1()
            .border_color(border)
            .bg(surface)
            .p(px(8.))
            .track_focus(&focus)
            .on_click(cx.listener(move |_, _, window, cx| {
                window.focus(&focus_click, cx);
                cx.notify();
            }))
            .text_size(px(13.))
            .text_color(fg)
            .child(if text.is_empty() {
                tr("watermark.text.placeholder").into_owned()
            } else {
                text
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "backspace" => {
                        this.watermark.text.pop();
                    }
                    "delete" => {
                        this.watermark.text.clear();
                    }
                    key => {
                        if let Some(ch) = &event.keystroke.key_char {
                            if key.chars().count() == 1 {
                                this.watermark.text.push_str(ch);
                            }
                        }
                    }
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn wm_text_field_with(
        &self,
        id: &'static str,
        value: &str,
        fg: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
        on_key: impl Fn(&mut Self, &KeyDownEvent, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let focus = self.watermark.text_focus.clone();
        let focus_click = focus.clone();
        div()
            .id(id)
            .w_full()
            .h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .border_1()
            .border_color(border)
            .bg(surface)
            .track_focus(&focus)
            .on_click(cx.listener(move |_, _, window, cx| {
                window.focus(&focus_click, cx);
                cx.notify();
            }))
            .text_size(px(12.))
            .text_color(fg)
            .child(value.to_string())
            .on_key_down(cx.listener(on_key))
            .into_any_element()
    }

    fn wm_font_button(
        &self,
        fg: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let font = self.watermark.font_name.clone();
        div()
            .id("wm-font-button")
            .w(px(140.))
            .h(px(26.))
            .px(px(8.))
            .flex()
            .items_center()
            .justify_between()
            .rounded(px(6.))
            .border_1()
            .border_color(border)
            .bg(surface)
            .text_size(px(12.))
            .text_color(fg)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.watermark.popover = if this.watermark.popover == Some(PopoverKind::Font) {
                    None
                } else {
                    Some(PopoverKind::Font)
                };
                cx.notify();
            }))
            .child(font)
            .into_any_element()
    }

    fn wm_font_menu(
        &self,
        fg: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.watermark.popover != Some(PopoverKind::Font) {
            return None;
        }
        let mut list = div()
            .id("wm-font-list")
            .w_full()
            .max_h(px(220.))
            .overflow_y_scroll()
            .flex()
            .flex_col();
        for (index, font) in WM_FONT_LIST.iter().enumerate() {
            let value = font.to_string();
            list = list.child(
                div()
                    .id(SharedString::from(format!("wm-font-{index}")))
                    .h(px(26.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(|d| d.bg(hsla(0., 0., 0.5, 0.1)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.watermark.font_name = value.clone();
                        this.watermark.popover = None;
                        cx.notify();
                    }))
                    .child(*font),
            );
        }
        Some(
            menu_surface(
                div()
                    .id("wm-font-popover")
                    .absolute()
                    .right(px(12.))
                    .top(px(120.))
                    .w(px(210.))
                    .p(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .bg(surface)
                    .border_1()
                    .border_color(border)
                    .child(list),
                false,
                px(6.),
            )
            .into_any_element(),
        )
    }

    fn wm_color_row(
        &self,
        fg: Hsla,
        muted: Hsla,
        _surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut swatches = div().flex().items_center().gap(px(6.));
        for (index, color) in WM_COLORS.iter().enumerate() {
            let picked = (self.watermark.color.0 - color.0).abs() < 0.01
                && (self.watermark.color.1 - color.1).abs() < 0.01
                && (self.watermark.color.2 - color.2).abs() < 0.01;
            let c = *color;
            swatches = swatches.child(
                div()
                    .id(SharedString::from(format!("wm-color-{index}")))
                    .w(px(18.))
                    .h(px(18.))
                    .rounded(px(4.))
                    .border_2()
                    .border_color(if picked { wm_color(0x0A84FF) } else { border })
                    .bg(wm_hsla(c.0, c.1, c.2, 1.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.watermark.color = c;
                        cx.notify();
                    })),
            );
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(tr("watermark.color")),
            )
            .child(swatches)
            .child(div().text_size(px(11.)).text_color(fg).child(format!(
                "{:.2}, {:.2}, {:.2}",
                self.watermark.color.0, self.watermark.color.1, self.watermark.color.2
            )))
            .into_any_element()
    }

    fn wm_position_grid(
        &self,
        fg: Hsla,
        muted: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut grid = div().w(px(96.)).h(px(96.)).flex().flex_col();
        for row in 0..3 {
            let mut line = div().flex_1().flex();
            for col in 0..3 {
                let index = row * 3 + col;
                let active = self.watermark.anchor_index == index;
                line = line.child(
                    div()
                        .id(SharedString::from(format!("wm-anchor-{index}")))
                        .flex_1()
                        .m(px(2.))
                        .rounded(px(4.))
                        .bg(if active { wm_color(0x0A84FF) } else { surface })
                        .border_1()
                        .border_color(border)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.watermark.anchor_index = index;
                            cx.notify();
                        })),
                );
            }
            grid = grid.child(line);
        }
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(tr("watermark.position")),
            )
            .child(grid)
            .child(div().w(px(12.)))
            .text_color(fg)
            .into_any_element()
    }

    fn wm_stepper(
        &self,
        id: &'static str,
        value: f64,
        _min: f64,
        _max: f64,
        step: f64,
        fg: Hsla,
        surface: Hsla,
        border: Hsla,
        change: Rc<dyn Fn(&mut Self, f64, &mut Context<Self>)>,
        cx: &mut Context<Self>,
    ) -> AnyElement
where {
        let up_id: SharedString = format!("{id}-up").into();
        let down_id: SharedString = format!("{id}-down").into();
        let up_change = change.clone();
        let down_change = change;
        div()
            .w(px(90.))
            .h(px(26.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .border_1()
            .border_color(border)
            .bg(surface)
            .child(
                div()
                    .flex_1()
                    .pl(px(8.))
                    .text_size(px(12.))
                    .text_color(fg)
                    .child(format!("{:.1}", value)),
            )
            .child(
                div()
                    .w(px(20.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .id(up_id)
                            .h(px(11.))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(8.))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| up_change(this, step, cx)))
                            .child("▲"),
                    )
                    .child(
                        div()
                            .id(down_id)
                            .h(px(11.))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(8.))
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |this, _, _, cx| down_change(this, -step, cx)),
                            )
                            .child("▼"),
                    ),
            )
            .into_any_element()
    }

    fn wm_slider(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        fraction: f64,
        field: SliderField,
        value: String,
        fg: Hsla,
        muted: Hsla,
        accent: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let width = 170.0f32;
        let f = fraction.clamp(0.0, 1.0) as f32;
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(label.into()),
                    )
                    .child(div().text_size(px(11.)).text_color(fg).child(value)),
            )
            .child(
                div()
                    .id(id)
                    .w(px(width))
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let pos = event.position.x.as_f32() / width;
                            let value = match field {
                                SliderField::Rotation => (pos.clamp(0.0, 1.0) * 360.0) - 180.0,
                                SliderField::Opacity => pos.clamp(0.0, 1.0) * 100.0,
                                SliderField::Size => 10.0 + pos.clamp(0.0, 1.0) * 290.0,
                                SliderField::Spacing => pos.clamp(0.0, 1.0) * 300.0,
                            };
                            this.wm_set_field(field, value as f64, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .h(px(5.))
                            .w_full()
                            .rounded(px(3.))
                            .bg(hsla(0., 0., 0.5, 0.18))
                            .child(div().h_full().w(px(width * f)).rounded(px(3.)).bg(accent)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(width * f - 6.0))
                            .top(px(4.))
                            .w(px(12.))
                            .h(px(12.))
                            .rounded_full()
                            .bg(wm_color(0xFFFFFF))
                            .border_1()
                            .border_color(hsla(0., 0., 0., 0.2)),
                    ),
            )
            .into_any_element()
    }

    fn wm_range_button(
        &self,
        fg: Hsla,
        surface: Hsla,
        border: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = match self.watermark.page_range {
            PageRangeMode::All => tr("watermark.allPagesInRange").into_owned(),
            PageRangeMode::Current => tr("watermark.currentPage").into_owned(),
            PageRangeMode::Custom => tr("watermark.customRange").into_owned(),
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .id("wm-range")
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border)
                    .bg(surface)
                    .text_size(px(12.))
                    .text_color(fg)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.watermark.popover =
                            if this.watermark.popover == Some(PopoverKind::Range) {
                                None
                            } else {
                                Some(PopoverKind::Range)
                            };
                        cx.notify();
                    }))
                    .child(label),
            )
            .when(self.watermark.popover == Some(PopoverKind::Range), |d| {
                d.child(
                    div()
                        .id("wm-range-menu")
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .id("wm-range-all")
                                .child(tr("watermark.allPagesInRange").into_owned())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.watermark.page_range = PageRangeMode::All;
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id("wm-range-current")
                                .child(tr("watermark.currentPage").into_owned())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.watermark.page_range = PageRangeMode::Current;
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .id("wm-range-custom")
                                .child(tr("watermark.customRange").into_owned())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.watermark.page_range = PageRangeMode::Custom;
                                    cx.notify();
                                })),
                        )
                        .when(self.watermark.page_range == PageRangeMode::Custom, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .id("wm-range-start-down")
                                            .w(px(20.))
                                            .h(px(20.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(4.))
                                            .bg(surface)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.watermark.range_start = this
                                                    .watermark
                                                    .range_start
                                                    .saturating_sub(1)
                                                    .max(1);
                                                cx.notify();
                                            }))
                                            .child("−"),
                                    )
                                    .child(format!("{}", self.watermark.range_start))
                                    .child(
                                        div()
                                            .id("wm-range-start-up")
                                            .w(px(20.))
                                            .h(px(20.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(4.))
                                            .bg(surface)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.watermark.range_start += 1;
                                                cx.notify();
                                            }))
                                            .child("+"),
                                    )
                                    .child("–")
                                    .child(
                                        div()
                                            .id("wm-range-end-down")
                                            .w(px(20.))
                                            .h(px(20.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(4.))
                                            .bg(surface)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.watermark.range_end = this
                                                    .watermark
                                                    .range_end
                                                    .saturating_sub(1)
                                                    .max(1);
                                                cx.notify();
                                            }))
                                            .child("−"),
                                    )
                                    .child(format!("{}", self.watermark.range_end))
                                    .child(
                                        div()
                                            .id("wm-range-end-up")
                                            .w(px(20.))
                                            .h(px(20.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(4.))
                                            .bg(surface)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.watermark.range_end += 1;
                                                cx.notify();
                                            }))
                                            .child("+"),
                                    ),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    fn wm_checkbox(
        &self,
        id: &'static str,
        label: impl Into<SharedString>,
        checked: bool,
        muted: Hsla,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .w_full()
            .h(px(26.))
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.watermark.flatten = !this.watermark.flatten;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(14.))
                    .h(px(14.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(if checked {
                        wm_color(0x0A84FF)
                    } else {
                        wm_color(0x8E8E93)
                    })
                    .bg(if checked {
                        wm_color(0x0A84FF)
                    } else {
                        hsla(0., 0., 0., 0.)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if checked { "✓" } else { "" }),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(muted)
                    .child(label.into()),
            )
            .into_any_element()
    }

    fn watermark_overlay_svg(&self, page_size: (f32, f32), zoom: f32) -> String {
        let Some(definition) = self.watermark.build_definition() else {
            return String::new();
        };
        let width = page_size.0 * zoom;
        let height = page_size.1 * zoom;
        let origins = layout_origins(&definition, page_size, zoom);
        let color = definition.color.as_ref();
        let (r, g, b) = color
            .map(|c| (c.red, c.green, c.blue))
            .unwrap_or((0.0, 0.0, 0.0));
        let opacity = definition.opacity.clamp(0.0, 1.0);
        let mut svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">");
        svg.push_str(&format!("<g opacity=\"{opacity}\">"));
        match definition.content_type {
            WatermarkContentType::Text => {
                let font_size = (page_size.0 * 0.08 * definition.scale as f32).max(8.0) * zoom;
                let family = xml_escape(
                    definition
                        .font
                        .as_ref()
                        .map(|f| f.postscript_name.as_str())
                        .unwrap_or("Helvetica"),
                );
                let text = xml_escape(definition.text.as_deref().unwrap_or(""));
                for (x, y) in origins {
                    let sx = x * zoom;
                    let sy = (page_size.1 - y) * zoom;
                    svg.push_str(&format!(
                        "<text x=\"{sx}\" y=\"{sy}\" fill=\"wm_color({},{},{})\" font-family=\"{family}\" font-size=\"{font_size}\" text-anchor=\"middle\" dominant-baseline=\"central\" transform=\"rotate({} {sx} {sy})\">{text}</text>",
                        (r * 255.0) as i32, (g * 255.0) as i32, (b * 255.0) as i32, -definition.rotation,
                    ));
                }
            }
            WatermarkContentType::File => {
                let Some(png) = self
                    .watermark
                    .source_preview
                    .as_deref()
                    .or(definition.source_data.as_deref())
                    .and_then(preview_png_for_source)
                else {
                    svg.push_str("</g></svg>");
                    return svg;
                };
                let Ok(decoded) = image::load_from_memory(&png) else {
                    svg.push_str("</g></svg>");
                    return svg;
                };
                let (iw, ih) = (decoded.width(), decoded.height());
                let tile_w = (page_size.0 * 0.15 * definition.scale as f32).max(8.0) * zoom;
                let tile_h = tile_w * ih as f32 / iw as f32;
                let href = format!(
                    "data:image/png;base64,{}",
                    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, png)
                );
                for (x, y) in origins {
                    let cx = x * zoom;
                    let cy = (page_size.1 - y) * zoom;
                    let left = cx - tile_w / 2.0;
                    let top = cy - tile_h / 2.0;
                    svg.push_str(&format!(
                        "<image href=\"{href}\" x=\"{left}\" y=\"{top}\" width=\"{tile_w}\" height=\"{tile_h}\" transform=\"rotate({} {cx} {cy})\"/>",
                        -definition.rotation,
                    ));
                }
            }
        }
        svg.push_str("</g></svg>");
        svg
    }
}

impl WatermarkWorkspaceState {
    fn apply_snapshot<F>(&mut self, snapshot: &arc_pdf_worker::EditSnapshot, page_size: F)
    where
        F: Fn(usize) -> (f32, f32),
    {
        self.applications.clear();
        for ((info, page), source) in snapshot
            .watermarks
            .iter()
            .zip(snapshot.watermark_pages.iter())
            .zip(snapshot.watermark_sources.iter())
        {
            let page_index = page.0 as usize;
            let (width, _) = page_size(page_index);
            let definition = definition_from_info(info, width, source.clone());
            if let Some(app) = self
                .applications
                .iter_mut()
                .find(|a| a.definition.id == definition.id)
            {
                if !app.pages.contains(&page_index) {
                    app.pages.push(page_index);
                }
            } else {
                self.applications.push(WatermarkApplication {
                    definition,
                    pages: vec![page_index],
                });
            }
        }
        for app in &mut self.applications {
            app.pages.sort_unstable();
        }
    }
}

const WM_INPECTOR_VISIBLE: Pixels = WM_INSPECTOR_WIDTH;

fn update_wm(
    cx: &mut AsyncApp,
    weak: &WeakEntity<PdfWindow>,
    update: impl FnOnce(&mut PdfWindow, &mut Context<PdfWindow>),
) {
    if let Some(window) = weak.upgrade() {
        cx.update_entity(&window, update);
    }
}

fn wm_color(value: u32) -> Hsla {
    gpui::rgb(value).into()
}

fn wm_hsla(h: f64, s: f64, l: f64, a: f64) -> Hsla {
    hsla(h as f32, s as f32, l as f32, a as f32)
}

fn pages_background(dark: bool) -> Hsla {
    if dark {
        wm_color(0x1C1C1E)
    } else {
        wm_color(0xF7F7F7)
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn presets_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    Some(
        PathBuf::from(home)
            .join("Library/Application Support/ArcPDF")
            .join("watermark_presets.json"),
    )
}

fn builtin_presets() -> Vec<WatermarkPreset> {
    let presets = [
        ("Confidential", "Confidential", (0.85, 0.2, 0.2)),
        ("Draft", "Draft", (0.5, 0.5, 0.5)),
        ("Do Not Copy", "Do Not Copy", (0.85, 0.2, 0.2)),
        ("For Review", "For Review", (0.2, 0.4, 0.85)),
    ];
    presets
        .into_iter()
        .map(|(name, text, color)| WatermarkPreset {
            id: new_id(),
            name: name.to_string(),
            builtin: true,
            definition: WatermarkDefinition {
                id: new_id(),
                content_type: WatermarkContentType::Text,
                text: Some(text.to_string()),
                font: None,
                color: Some(WatermarkColor {
                    red: color.0,
                    green: color.1,
                    blue: color.2,
                    alpha: 1.0,
                }),
                source_data: None,
                source_kind: None,
                layout: WatermarkLayout::Grid,
                rotation: -45.0,
                opacity: 0.4,
                scale: 0.5,
                anchor_x: 0.5,
                anchor_y: 0.5,
                offset_x: 0.0,
                offset_y: 0.0,
                spacing: 1.4,
                on_top: true,
                flatten: false,
            },
        })
        .collect()
}

fn anchor_from_index(index: usize) -> (f64, f64) {
    let index = index.clamp(0, 8);
    let row = index / 3;
    let col = index % 3;
    ((col as f64 + 0.5) / 3.0, 1.0 - (row as f64 + 0.5) / 3.0)
}

fn anchor_index(x: f64, y: f64) -> usize {
    let col = (x * 3.0 - 0.5).round().clamp(0.0, 2.0) as usize;
    let row = ((1.0 - y) * 3.0 - 0.5).round().clamp(0.0, 2.0) as usize;
    row * 3 + col
}

fn odd_count(step: f32, dim: f32) -> i32 {
    if step <= 0.0 || dim <= 0.0 {
        return 1;
    }
    let mut n = (dim / step).ceil() as i32;
    if n < 1 {
        n = 1;
    }
    if n % 2 == 0 {
        n += 1;
    }
    n.max(1)
}

fn layout_origins(
    definition: &WatermarkDefinition,
    page_size: (f32, f32),
    _zoom: f32,
) -> Vec<(f32, f32)> {
    match definition.layout {
        WatermarkLayout::Single => vec![(
            page_size.0 * definition.anchor_x as f32 + definition.offset_x as f32,
            page_size.1 * definition.anchor_y as f32 + definition.offset_y as f32,
        )],
        WatermarkLayout::Grid => {
            let size = if definition.content_type == WatermarkContentType::File {
                (page_size.0 * 0.15 * definition.scale as f32).max(8.0)
            } else {
                (page_size.0 * 0.08 * definition.scale as f32).max(8.0)
            };
            let step = size * 4.0 * definition.spacing.max(0.1) as f32;
            let cols = odd_count(step, page_size.0);
            let rows = odd_count(step, page_size.1);
            let start_x = (page_size.0 - cols as f32 * step) / 2.0;
            let start_y = (page_size.1 - rows as f32 * step) / 2.0;
            let mut origins = Vec::new();
            for r in 0..rows {
                for c in 0..cols {
                    origins.push((
                        start_x + (c as f32 + 0.5) * step,
                        start_y + (r as f32 + 0.5) * step,
                    ));
                }
            }
            origins
        }
    }
}

fn definition_from_info(
    info: &arc_pdf_engine::WatermarkInfo,
    page_width: f32,
    source: Option<Vec<u8>>,
) -> WatermarkDefinition {
    let is_grid = info.tiles_x > 1 || info.tiles_y > 1;
    let scale = if info.is_image {
        if page_width > 0.0 {
            info.width_pt / (page_width * 0.15)
        } else {
            1.0
        }
    } else if page_width > 0.0 {
        info.font_size / (page_width * 0.08)
    } else {
        1.0
    };
    WatermarkDefinition {
        id: info.guid.clone(),
        content_type: if info.is_image {
            WatermarkContentType::File
        } else {
            WatermarkContentType::Text
        },
        text: if info.text.is_empty() {
            None
        } else {
            Some(info.text.clone())
        },
        font: if info.is_image {
            None
        } else {
            Some(WatermarkFont {
                postscript_name: if info.font_name.is_empty() {
                    "Helvetica".to_string()
                } else {
                    info.font_name.clone()
                },
                rel_size: (info.font_size / (page_width.max(1.0) * 0.08)).clamp(0.06, 2.0) as f64,
                bold: info.font_name.contains("Bold"),
                italic: info.font_name.contains("Oblique") || info.font_name.contains("Italic"),
            })
        },
        color: Some(WatermarkColor {
            red: info.red as f64,
            green: info.green as f64,
            blue: info.blue as f64,
            alpha: 1.0,
        }),
        source_data: if info.is_image { source } else { None },
        source_kind: if info.is_image {
            Some(WatermarkSourceKind::Image)
        } else {
            None
        },
        layout: if is_grid {
            WatermarkLayout::Grid
        } else {
            WatermarkLayout::Single
        },
        rotation: info.rotation_deg as f64,
        opacity: info.opacity as f64,
        scale: scale as f64,
        anchor_x: 0.5,
        anchor_y: 0.5,
        offset_x: 0.0,
        offset_y: 0.0,
        spacing: if is_grid { 1.4 } else { 4.0 },
        on_top: true,
        flatten: false,
    }
}

fn preview_png_for_source(data: &[u8]) -> Option<Vec<u8>> {
    let raster = if data.starts_with(b"%PDF") {
        let dir = std::env::temp_dir().join(format!("arc-watermark-{}", new_id()));
        let path = dir.with_extension("pdf");
        std::fs::write(&path, data).ok()?;
        let raster = arc_pdf_worker::render_thumbnail(&path, PageId(0), 1024, 1024);
        let _ = std::fs::remove_file(path);
        raster?
    } else {
        let decoded = image::load_from_memory(data).ok()?;
        let rgba = decoded.to_rgba8();
        let longest = rgba.width().max(rgba.height()) as f64;
        let fitted = if longest > 1024.0 {
            let scale = 1024.0 / longest;
            resize(
                &rgba,
                (rgba.width() as f64 * scale) as u32,
                (rgba.height() as f64 * scale) as u32,
                FilterType::Lanczos3,
            )
        } else {
            rgba
        };
        let mut bgra = Vec::with_capacity(fitted.as_raw().len());
        for px in fitted.pixels() {
            bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
        return encode_png(bgra, fitted.width() as usize, fitted.height() as usize);
    };
    let mut rgba = Vec::with_capacity(raster.pixels.len());
    for chunk in raster.pixels.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[chunk[2], chunk[1], chunk[0], chunk[3]]);
    }
    encode_png(rgba, raster.width, raster.height)
}

fn encode_png(rgba: Vec<u8>, width: usize, height: usize) -> Option<Vec<u8>> {
    let source = RgbaImage::from_raw(width as u32, height as u32, rgba)?;
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            source.as_raw(),
            width as u32,
            height as u32,
            ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(bytes)
}

fn raster_to_image(raster: arc_pdf_engine::Raster) -> Arc<Image> {
    let width = raster.width;
    let height = raster.height;
    let mut pixels = raster.pixels;
    for chunk in pixels.as_chunks_mut::<4>().0 {
        chunk.swap(0, 2);
    }
    let mut bytes = Vec::new();
    if PngEncoder::new(&mut bytes)
        .write_image(
            &pixels,
            width as u32,
            height as u32,
            ExtendedColorType::Rgba8,
        )
        .is_ok()
    {
        Arc::new(Image {
            format: ImageFormat::Png,
            bytes,
            id: NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed),
        })
    } else {
        Arc::new(Image {
            format: ImageFormat::Png,
            bytes: Vec::new(),
            id: NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed),
        })
    }
}

fn raster_width(image: &Arc<Image>) -> f32 {
    image::load_from_memory(&image.bytes)
        .map(|img| img.width() as f32)
        .unwrap_or(612.0)
}

fn raster_height(image: &Arc<Image>) -> f32 {
    image::load_from_memory(&image.bytes)
        .map(|img| img.height() as f32)
        .unwrap_or(792.0)
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
